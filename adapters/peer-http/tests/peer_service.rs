//! Durable peer service behavior grouped by owned protocol boundary.

#[path = "peer_service/artifact_transfer.rs"]
mod artifact_transfer;
#[path = "peer_service/lifecycle.rs"]
mod lifecycle;
#[path = "peer_service/recovery.rs"]
mod recovery;
#[path = "peer_service/storage.rs"]
mod storage;
#[path = "peer_service/support.rs"]
mod support;

#[path = "peer_service/direct.rs"]
mod direct;
#[path = "peer_service/faults.rs"]
mod faults;
#[path = "peer_service/preparation.rs"]
mod preparation;
