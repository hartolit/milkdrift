//! Workflow authority is checked again by the owner after transport authentication.
use super::{ApiError, AppState, authenticate, owner_error, protocol_error, success};
use crate::host::MethodRequest;
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::Response,
};
use serde::Deserialize;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Uses {
    workflow_id: Option<String>,
    method_id: Option<String>,
}
async fn execute(
    state: &AppState,
    headers: &HeaderMap,
    request: MethodRequest,
) -> Result<Response, ApiError> {
    let (id, session) = authenticate(state, headers)?;
    let expected = super::tasks::expected_daemon(headers, &id)?;
    let value = state
        .host
        .method_request(session, expected, request)
        .await
        .map_err(|e| owner_error(e, id.clone()))?;
    success(id, value)
}
pub(super) async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    execute(&state, &headers, MethodRequest::List).await
}
pub(super) async fn read(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    execute(&state, &headers, MethodRequest::Read(id)).await
}
pub(super) async fn uses(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<Uses>,
) -> Result<Response, ApiError> {
    execute(
        &state,
        &headers,
        MethodRequest::Uses(q.workflow_id, q.method_id),
    )
    .await
}
pub(super) async fn preview(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let selection = milkdrift_control_protocol::decode_json(&body)
        .map_err(|e| protocol_error(e, "method-preview".into()))?;
    execute(&state, &headers, MethodRequest::Preview(selection)).await
}
pub(super) async fn command(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request = milkdrift_control_protocol::decode_json(&body)
        .map_err(|e| protocol_error(e, "method-command".into()))?;
    let canonical = super::tasks::canonical_request(&body, "method-command")?;
    execute(&state, &headers, MethodRequest::Command(request, canonical)).await
}
pub(super) async fn receipt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Response, ApiError> {
    execute(&state, &headers, MethodRequest::Receipt(key)).await
}
