//! Only the model is controlled. Delivery, publication and later selection go through the daemon.
use super::super::{model::configuration_with_model, support::*};
use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use serde_json::{Value, json};
use tokio::{sync::Notify, task::JoinSet};

#[derive(Default)]
struct Signals {
    entered: Notify,
    release: Notify,
    reviewed: Notify,
}

async fn answer(
    State(events): State<Arc<Signals>>,
    Json(request): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let body = request.to_string();
    let reply = if body.contains("Confirm the incident") {
        events.entered.notify_one();
        events.release.notified().await;
        "Incident confirmed"
    } else if body.contains("Calibrate both clients") && body.contains("fixture-17") {
        "Clock offset 2 ms"
    } else if body.contains("Measure the left client") && body.contains("Clock offset 2 ms") {
        "Left 11 ms"
    } else if body.contains("Measure the right client") && body.contains("Clock offset 2 ms") {
        if body.contains("No right sample") {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        "Right 53 ms"
    } else if body.contains("Review both traces")
        && body.contains("Left 11 ms")
        && body.contains("Right 53 ms")
        && body.contains("Delayed refresh")
    {
        events.reviewed.notify_one();
        "Observed difference 42 ms"
    } else if body.contains("Explain the comparison") && body.contains("Observed difference 42 ms")
    {
        "Investigate the 42 ms difference"
    } else {
        return Err(StatusCode::BAD_REQUEST);
    };
    Ok(Json(json!({
        "id":"controlled", "model":"controlled-writer",
        "choices":[{"index":0,"message":{"role":"assistant","content":reply},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":20,"completion_tokens":10,"total_tokens":30}
    })))
}

pub(super) struct Fixture {
    pub(super) config: DaemonConfig,
    directory: TempDir,
    events: Arc<Signals>,
    server: JoinSet<std::io::Result<()>>,
}

impl Fixture {
    pub(super) async fn new() -> TestResult<Self> {
        Self::with_concurrency(2).await
    }

    pub(super) async fn with_concurrency(concurrency: u32) -> TestResult<Self> {
        let directory = TempDir::new()?;
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let mut config = configuration_with_model(&directory, listener.local_addr()?, concurrency)?;
        let owner = config.actors.first_mut().ok_or("missing owner")?;
        owner.preset = AuthorityPresetConfig::MethodOwner;
        owner.authority.resources.daemon.configuration = false;
        let authority = owner.authority.clone();
        let consumer = config.actors.get_mut(1).ok_or("missing consumer")?;
        consumer.preset = AuthorityPresetConfig::MethodUser;
        consumer.authority = authority;

        let events = Arc::new(Signals::default());
        let app = Router::new()
            .route("/v1/chat/completions", post(answer))
            .with_state(events.clone());
        let mut server = JoinSet::new();
        server.spawn(async move { axum::serve(listener, app).await });
        Ok(Self {
            config,
            directory,
            events,
            server,
        })
    }

    pub(super) async fn start(&self) -> TestResult<RunningDaemon> {
        start(
            self.config.clone().validate(self.directory.path())?,
            CONTROLLER_TOKEN,
        )
        .await
    }

    pub(super) async fn wait_for_entry(&self) -> TestResult {
        tokio::time::timeout(Duration::from_secs(15), self.events.entered.notified()).await?;
        Ok(())
    }

    // No polling by a client can account for the activation. The endpoint
    // releases the blocked call and waits for the real review request.
    pub(super) async fn unattended_review(&self) -> TestResult {
        self.events.release.notify_one();
        tokio::time::timeout(Duration::from_secs(15), self.events.reviewed.notified()).await?;
        Ok(())
    }

    pub(super) async fn stop(mut self, daemon: RunningDaemon) -> TestResult {
        daemon.stop().await?;
        self.server.abort_all();
        match self
            .server
            .join_next()
            .await
            .ok_or("provider handle absent")?
        {
            Err(error) if error.is_cancelled() => Ok(()),
            Err(error) => Err(error.into()),
            Ok(result) => Err(format!("provider exited early: {result:?}").into()),
        }
    }
}
