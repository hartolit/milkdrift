//! Loopback-only integration tests of ordinary tasks and retained independent serving.

#[path = "control_plane/active_limits.rs"]
mod active_limits;
#[path = "control_plane/binary.rs"]
mod binary;
#[path = "control_plane/capacity.rs"]
mod capacity;
#[path = "control_plane/controller_upgrade.rs"]
mod controller_upgrade;
#[path = "control_plane/diagnostics.rs"]
mod diagnostics;
#[path = "control_plane/direct.rs"]
mod direct;
#[path = "control_plane/direct_preparation.rs"]
mod direct_preparation;
#[path = "control_plane/direction.rs"]
mod direction;
#[path = "control_plane/independent_client.rs"]
mod independent_client;
#[path = "control_plane/metadata.rs"]
mod metadata;
#[path = "control_plane/methods.rs"]
mod methods;
#[path = "control_plane/model.rs"]
mod model;
#[path = "control_plane/operations.rs"]
mod operations;
#[path = "support/process.rs"]
mod process;
#[path = "control_plane/process_cleanup.rs"]
mod process_cleanup;
#[cfg(target_os = "linux")]
#[path = "control_plane/projects.rs"]
mod projects;
#[path = "control_plane/receipts.rs"]
mod receipts;
#[path = "control_plane/renewal.rs"]
mod renewal;
#[path = "control_plane/required_inputs.rs"]
mod required_inputs;
#[path = "control_plane/resources.rs"]
mod resources;
#[path = "control_plane/retention.rs"]
mod retention;
#[path = "control_plane/roles.rs"]
mod roles;
#[path = "control_plane/storage.rs"]
mod storage;
#[path = "control_plane/streams.rs"]
mod streams;
#[path = "control_plane/support.rs"]
mod support;
#[path = "control_plane/tasks.rs"]
mod tasks;
