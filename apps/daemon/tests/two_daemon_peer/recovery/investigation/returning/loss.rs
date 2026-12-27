//! A single HTTP/1.1 exchange between a disposable client and the origin binary.
//! Only the relay sees the original acceptance. Recovery uses the submitted key.

use super::{
    ClientError, ControlClient, Ipv4Addr, OWNER_TOKEN, TcpListener, TestResult, Url, control_client,
};
use milkdrift_control_protocol::{MAX_DOCUMENT_BYTES, ResponseEnvelope, decode_json};
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

const HEADER_BYTES: usize = 8192;

pub(super) async fn after_acceptance<T: DeserializeOwned>(
    endpoint: &Url,
    route: &str,
    request: &impl Serialize,
    submit: impl AsyncFnOnce(&ControlClient) -> Result<T, ClientError>,
) -> TestResult<T> {
    if endpoint.scheme() != "http" || endpoint.host() != Some(url::Host::Ipv4(Ipv4Addr::LOCALHOST))
    {
        return Err("expected the loopback origin".into());
    }
    let port = endpoint.port().ok_or("missing origin port")?;
    let expected = serde_json::to_vec(request)?;
    if expected.len() > MAX_DOCUMENT_BYTES {
        return Err("oversized fixture request".into());
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let relay = Url::parse(&format!("http://{}/", listener.local_addr()?))?;
    let client = control_client(&relay, OWNER_TOKEN)?;

    // Both futures stay in this scope. A failure or timeout drops the sockets
    // without leaving a background listener or a detached forwarding task.
    timeout(Duration::from_secs(15), async {
        let mut sending = std::pin::pin!(submit(&client));
        let accepted = tokio::select! {
            outcome = forward(&listener, port, route, &expected) => outcome?,
            _ = &mut sending => return Err("submission ended before the daemon accepted it".into()),
        };
        tokio::select! {
            biased;
            _ = listener.accept() => Err("the client retried a lost mutation".into()),
            outcome = &mut sending => match outcome {
                Err(ClientError::Transport(_)) => Ok(accepted),
                _ => Err("expected transport loss after successful acceptance".into()),
            }
        }
    })
    .await?
}

async fn forward<T: DeserializeOwned>(
    listener: &TcpListener,
    port: u16,
    route: &str,
    expected: &[u8],
) -> TestResult<T> {
    let (client, _) = listener.accept().await?;
    let mut incoming = BufReader::new(client);
    let mut header = String::new();
    let mut bounded = (&mut incoming).take(u64::try_from(HEADER_BYTES)?);
    while !header.ends_with("\r\n\r\n") {
        if bounded.read_line(&mut header).await? == 0 {
            return Err("incomplete or oversized submission header".into());
        }
    }
    let mut lines = header.lines();
    if lines.next() != Some(format!("POST {route} HTTP/1.1").as_str()) {
        return Err("unexpected submission route".into());
    }
    let mut length = None;
    for line in lines.take_while(|line| !line.is_empty()) {
        let (key, value) = line.split_once(':').ok_or("invalid submission header")?;
        if key.eq_ignore_ascii_case("transfer-encoding") || key.eq_ignore_ascii_case("connection") {
            return Err("unexpected submission framing".into());
        }
        if key.eq_ignore_ascii_case("content-length")
            && length.replace(value.trim().parse::<usize>()?).is_some()
        {
            return Err("multiple submission lengths".into());
        }
    }
    if length != Some(expected.len()) {
        return Err("unexpected submission length".into());
    }
    let mut body = vec![0; expected.len()];
    incoming.read_exact(&mut body).await?;
    if body != expected || !incoming.buffer().is_empty() {
        return Err("expected just the original submission".into());
    }

    // Keep the client's authorization, protocol and exact request bytes. A
    // closing connection lets us bound the entire response through EOF.
    let mut daemon = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    let header = header.replacen("\r\n\r\n", "\r\nConnection: close\r\n\r\n", 1);
    daemon.write_all(header.as_bytes()).await?;
    daemon.write_all(&body).await?;
    let mut response = String::new();
    daemon
        .take(u64::try_from(HEADER_BYTES + MAX_DOCUMENT_BYTES + 1)?)
        .read_to_string(&mut response)
        .await?;
    let (status, json) = response
        .split_once("\r\n\r\n")
        .ok_or("incomplete daemon reply")?;
    if status.len() + 4 > HEADER_BYTES || !status.starts_with("HTTP/1.1 2") {
        return Err("expected a successful daemon reply within the header bound".into());
    }
    let receipt: ResponseEnvelope<T> = decode_json(json.as_bytes())?;
    receipt.protocol.negotiate()?;
    // No status, headers or body reach the submitting client.
    drop(incoming);
    Ok(receipt.value)
}
