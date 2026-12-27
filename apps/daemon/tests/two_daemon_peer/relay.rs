//! Withhold a real acceptance until the originating process has exited.
//! Only the configured loopback peer receives the original authorization.

use super::{DecodeLimits, ProtocolEnvelope, RUN_OBSERVATION_TIMEOUT, TestResult, decode_envelope};
use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::Response,
};
use milkdrift_peer_protocol::{
    InvocationAcceptance, InvocationLookup, MAX_PEER_DOCUMENT_BYTES, PeerExecutionId,
    ServingInvocationRequest, encode_envelope,
};
use std::{
    net::Ipv4Addr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use url::Url;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Recovery {
    Hot,
    Interrupted,
    #[cfg(target_os = "linux")]
    Redirect,
    ChangedDigest,
    MissingArtifact,
}

pub(super) struct Accepted {
    pub(super) request: ServingInvocationRequest,
    pub(super) execution: PeerExecutionId,
}

struct Link {
    scenario: Recovery,
    target: Url,
    http: reqwest::Client,
    receipt: mpsc::Sender<Accepted>,
    submissions: AtomicUsize,
    lookups: AtomicUsize,
}

pub(super) struct Relay {
    pub(super) endpoint: Url,
    link: Arc<Link>,
    receipts: mpsc::Receiver<Accepted>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Relay {
    pub(super) async fn start(scenario: Recovery, target: &TcpListener) -> TestResult<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let endpoint = Url::parse(&format!("http://{}/", listener.local_addr()?))?;
        let (receipt, receipts) = mpsc::channel(1);
        let link = Arc::new(Link {
            scenario,
            target: Url::parse(&format!("http://{}/", target.local_addr()?))?,
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()?,
            receipt,
            submissions: AtomicUsize::new(0),
            lookups: AtomicUsize::new(0),
        });
        let app = Router::new()
            .fallback(forward)
            .with_state(Arc::clone(&link));
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    if stopped.await.is_err() {
                        tracing::debug!("interrupted peer fixture exited");
                    }
                })
                .await
        });
        Ok(Self {
            endpoint,
            link,
            receipts,
            stop,
            task,
        })
    }

    pub(super) async fn acceptance(&mut self) -> TestResult<Accepted> {
        tokio::time::timeout(RUN_OBSERVATION_TIMEOUT, self.receipts.recv())
            .await?
            .ok_or_else(|| "serving daemon did not accept the measurement".into())
    }

    pub(super) fn origin_exited(&mut self) {
        self.receipts.close();
    }

    pub(super) fn lookups(&self) -> usize {
        self.link.lookups.load(Ordering::SeqCst)
    }

    pub(super) async fn stop(self) -> TestResult {
        if self.drain().await? != 1 {
            return Err("peer relay did not receive a submission".into());
        }
        Ok(())
    }

    pub(super) async fn drain(self) -> TestResult<usize> {
        super::stop_listener(self.stop, self.task, Duration::from_secs(12)).await?;
        let count = self.link.submissions.load(Ordering::SeqCst);
        if count > 1 {
            return Err(format!("peer relay received {count} submissions").into());
        }
        Ok(count)
    }
}

async fn forward(
    State(link): State<Arc<Link>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, StatusCode> {
    let submit = method == Method::POST && uri.path() == "/peer/v1/invocations";
    let lookup = method == Method::GET && uri.path().starts_with("/peer/v1/requests/");
    if submit && link.submissions.fetch_add(1, Ordering::SeqCst) != 0 {
        return Err(StatusCode::CONFLICT);
    }
    let attempt = if lookup {
        link.lookups.fetch_add(1, Ordering::SeqCst) + 1
    } else {
        0
    };
    if link.scenario == Recovery::Interrupted {
        match attempt {
            2 => return Err(StatusCode::FORBIDDEN),
            3 => return Err(StatusCode::SERVICE_UNAVAILABLE),
            _ => {}
        }
    }
    // Keep the old result unavailable through the automatic recovery window.
    // A reviewer can then request the actual serving evidence on the same link.
    #[cfg(target_os = "linux")]
    if link.scenario == Recovery::Redirect && (1..=3).contains(&attempt) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    if link.scenario == Recovery::MissingArtifact && uri.path().ends_with("/artifact") {
        return Err(StatusCode::NOT_FOUND);
    }

    let mut target = link.target.clone();
    target.set_path(uri.path());
    target.set_query(uri.query());
    let mut request = link.http.request(method, target).body(body.clone());
    for key in [header::AUTHORIZATION, header::CONTENT_TYPE] {
        if let Some(value) = headers.get(&key) {
            request = request.header(key, value);
        }
    }
    let upstream = request.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    let status = upstream.status();
    let mut response = Response::builder().status(status);
    for (name, value) in upstream.headers() {
        if name == header::CONTENT_TYPE || name.as_str().starts_with("x-milkdrift-") {
            response = response.header(name, value);
        }
    }
    let mut bytes = to_bytes(
        Body::from_stream(upstream.bytes_stream()),
        MAX_PEER_DOCUMENT_BYTES,
    )
    .await
    .map_err(|_| StatusCode::BAD_GATEWAY)?;
    if submit && status.is_success() {
        let request: ProtocolEnvelope<ServingInvocationRequest> =
            decode_envelope(&body, DecodeLimits::default()).map_err(|_| StatusCode::BAD_REQUEST)?;
        let reply: ProtocolEnvelope<InvocationAcceptance> =
            decode_envelope(&bytes, DecodeLimits::default())
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
        reply
            .message
            .validate_for(&request.message)
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        let InvocationAcceptance::Accepted {
            execution,
            replayed: false,
            ..
        } = reply.message
        else {
            return Err(StatusCode::BAD_GATEWAY);
        };
        link.receipt
            .try_send(Accepted {
                request: request.message,
                execution,
            })
            .map_err(|_| StatusCode::CONFLICT)?;
        // The parent closes this receiver only after reaping the child. No acceptance
        // or execution ID reaches the origin before its durable store is reopened.
        tokio::time::timeout(RUN_OBSERVATION_TIMEOUT, link.receipt.closed())
            .await
            .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?;
        return Err(StatusCode::BAD_GATEWAY);
    }
    if lookup
        && status.is_success()
        && attempt == 1
        && matches!(
            link.scenario,
            Recovery::Interrupted | Recovery::ChangedDigest
        )
    {
        let mut reply: ProtocolEnvelope<InvocationLookup> =
            decode_envelope(&bytes, DecodeLimits::default())
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
        let InvocationLookup::Known {
            request_id,
            request_digest,
            ..
        } = &mut reply.message
        else {
            return Err(StatusCode::BAD_GATEWAY);
        };
        if link.scenario == Recovery::Interrupted {
            // A lookup can race an earlier submission still reaching the host.
            reply.message = InvocationLookup::NotAccepted {
                request_id: request_id.clone(),
            };
        } else {
            *request_digest = format!("b3_{}", blake3::hash(b"different peer request"));
        }
        bytes = encode_envelope(&reply)
            .map_err(|_| StatusCode::BAD_GATEWAY)?
            .into();
    }
    response
        .body(Body::from(bytes))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
