//! A narrow public command path for installation metadata, shared by GUI and CLI.
use super::{ApiError, AppState, authenticate, owner_error, protocol_error, success};
use crate::host::DaemonMetadataRequest;
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::HeaderMap,
    response::Response,
};

async fn execute(
    state: &AppState,
    headers: &HeaderMap,
    operation: DaemonMetadataRequest,
) -> Result<Response, ApiError> {
    let (request_id, session) = authenticate(state, headers)?;
    let expected = super::tasks::expected_daemon(headers, &request_id)?;
    let value = state
        .host
        .daemon_metadata_request(session, expected, operation)
        .await
        .map_err(|error| owner_error(error, request_id.clone()))?;
    success(request_id, value)
}

pub(super) async fn read(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    execute(&state, &headers, DaemonMetadataRequest::Read).await
}

pub(super) async fn rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request = milkdrift_control_protocol::decode_json(&body)
        .map_err(|error| protocol_error(error, "daemon-rename".into()))?;
    let canonical_request = super::tasks::canonical_request(&body, "daemon-rename")?;
    execute(
        &state,
        &headers,
        DaemonMetadataRequest::Rename {
            request,
            canonical_request,
        },
    )
    .await
}

pub(super) async fn receipt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Response, ApiError> {
    execute(&state, &headers, DaemonMetadataRequest::Receipt(key)).await
}

pub(super) async fn increase_storage(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request = milkdrift_control_protocol::decode_json(&body)
        .map_err(|error| protocol_error(error, "workflow-capacity".into()))?;
    let canonical_request = super::tasks::canonical_request(&body, "workflow-capacity")?;
    execute(
        &state,
        &headers,
        DaemonMetadataRequest::IncreaseStorage {
            request,
            canonical_request,
        },
    )
    .await
}

pub(super) async fn storage_receipt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Response, ApiError> {
    execute(&state, &headers, DaemonMetadataRequest::StorageReceipt(key)).await
}

// A positional array cannot establish the operator's explicit choice
// between a named duration and disabling collection.
fn retention_body<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<(T, Vec<u8>), ApiError> {
    let canonical = super::tasks::canonical_request(body, "workflow-retention")?;
    if canonical.first() != Some(&b'{') {
        return Err(protocol_error(
            milkdrift_control_protocol::ProtocolError::InvalidJson(
                "retention requires a JSON object".into(),
            ),
            "workflow-retention".into(),
        ));
    }
    let request = milkdrift_control_protocol::decode_json(&canonical)
        .map_err(|error| protocol_error(error, "workflow-retention".into()))?;
    Ok((request, canonical))
}

pub(super) async fn preview_retention(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let (request, _) = retention_body(&body)?;
    execute(
        &state,
        &headers,
        DaemonMetadataRequest::PreviewRetention(request),
    )
    .await
}

pub(super) async fn set_retention(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let (request, canonical_request) = retention_body(&body)?;
    execute(
        &state,
        &headers,
        DaemonMetadataRequest::SetRetention {
            request,
            canonical_request,
        },
    )
    .await
}

pub(super) async fn retention_receipt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Response, ApiError> {
    execute(
        &state,
        &headers,
        DaemonMetadataRequest::RetentionReceipt(key),
    )
    .await
}
