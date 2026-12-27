//! Keep the listeners and installation alive across the intentional origin
//! crash. An assertion in the journey must still leave a way to inspect them.
use super::{BinaryDaemon, Provider, Relay, TempDir, TestResult, investigation, observation};
use crate::RunningDaemon;
use std::panic::{AssertUnwindSafe, catch_unwind};

// ChildOwner retries an unconfirmed exit on drop and can panic if that
// also fails. Report the failure and still shut down the other hosts.
fn stop_original(stop: impl FnOnce() -> TestResult) -> TestResult {
    catch_unwind(AssertUnwindSafe(stop)).unwrap_or_else(|_| {
        Err("original daemon exit unconfirmed after child cleanup panicked".into())
    })
}

pub(super) struct Services {
    pub(super) relay: Relay,
    pub(super) provider: Option<Provider>,
    pub(super) first: Option<BinaryDaemon>,
    pub(super) resumed: Option<RunningDaemon>,
    pub(super) server: Option<RunningDaemon>,
    pub(super) fixture: Option<RunningDaemon>,
    pub(super) installation: Option<investigation::Installation>,
}

impl Services {
    pub(super) fn new(relay: Relay) -> Self {
        Self {
            relay,
            provider: None,
            first: None,
            resumed: None,
            server: None,
            fixture: None,
            installation: None,
        }
    }

    pub(super) async fn shutdown(mut self, origin: &TempDir, completed: bool) -> TestResult {
        let mut errors = Vec::new();
        let mut check = |name: &str, result: TestResult| {
            if let Err(error) = result {
                errors.push(format!("{name}: {error}"));
            } else {
                observation::report(format_args!("{name} confirmed"));
            }
        };
        // Never start a new daemon just for cleanup. If restart failed, the
        // operator must assess the retained store and any outstanding holds.
        if let Some(installation) = self.installation {
            let endpoint = self
                .resumed
                .as_ref()
                .map(|d| &d.endpoint)
                .or_else(|| self.first.as_ref().map(|d| &d.endpoint));
            let removed = match endpoint {
                Some(endpoint) => installation.remove(origin, endpoint).await,
                None => Err("origin unavailable, installation state unconfirmed".into()),
            };
            check("managed removal", removed);
        }
        if let Some(first) = self.first.take() {
            check("original daemon exit", stop_original(|| first.stop()));
        }
        if let Some(resumed) = self.resumed {
            check("restarted daemon exit", resumed.stop().await);
        }
        self.relay.origin_exited();
        check(
            "relay exit",
            if completed {
                self.relay.stop().await
            } else {
                self.relay.drain().await.map(|_| ())
            },
        );
        if let Some(server) = self.server {
            check("serving daemon exit", server.stop().await);
        }
        if let Some(fixture) = self.fixture {
            check("measurement daemon exit", fixture.stop().await);
        }
        if let Some(provider) = self.provider {
            check("provider exit", provider.finish().await);
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join(", ").into())
        }
    }
}

#[test]
fn an_unconfirmed_exit_fails_without_unwinding_the_remaining_shutdown() {
    let result = stop_original(|| std::panic::resume_unwind(Box::new("unconfirmed exit")));
    assert!(matches!(result, Err(error) if error.to_string().contains("unconfirmed")));
}

#[tokio::test]
async fn missing_peer_submission_still_drains_the_serving_daemon() -> TestResult {
    use super::{Ipv4Addr, Recovery, TcpListener, start_plan};
    let root = TempDir::new()?;
    let serving = TempDir::new()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let address = listener.local_addr()?;
    let mut services = Services::new(Relay::start(Recovery::Redirect, &listener).await?);
    let config = crate::configuration(&serving, "peer-a", "peer-b", &services.relay.endpoint)?;
    services.server = Some(start_plan(config, listener).await?);
    let failure = services.shutdown(&root, true).await;
    assert!(
        matches!(failure, Err(error) if error.to_string().contains("did not receive a submission"))
    );
    let _reopened = TcpListener::bind(address).await?;
    Ok(())
}
