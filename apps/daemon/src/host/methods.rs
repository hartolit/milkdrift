//! Shared content lives on one daemon. Consumers authorize a use against their own workflow.
mod automatic;
mod commands;
mod mapping;
mod uses;
use super::{DaemonHost, Owner, PublicFailure, read_model};
use crate::auth::ActorSession;
pub(super) use automatic::AutomaticUses;
use milkdrift_authority::{AuthorityOperation, RequestedResourceFacts};
use milkdrift_control_protocol::{
    ErrorCode,
    methods::{MethodCommandRequest, MethodPageDto, MethodSelectionDto},
};
use milkdrift_persistence::method::{MethodCatalog, MethodStore};

pub(crate) enum MethodRequest {
    List,
    Read(String),
    Uses(Option<String>, Option<String>),
    Preview(Box<MethodSelectionDto>),
    Command(Box<MethodCommandRequest>, Vec<u8>),
    Receipt(String),
}
impl DaemonHost {
    pub(crate) async fn method_request(
        &self,
        session: ActorSession,
        expected: Option<String>,
        request: MethodRequest,
    ) -> Result<serde_json::Value, PublicFailure> {
        if matches!(&request, MethodRequest::Command(..)) && !self.accepting_mutations() {
            return Err(PublicFailure::new(
                ErrorCode::Unavailable,
                "daemon is draining",
                true,
            ));
        }
        self.dispatch(false, move |owner| {
            owner.check_daemon_identity(expected.as_deref())?;
            if owner.recovery_controls {
                return Err(PublicFailure::new(
                    ErrorCode::Unavailable,
                    "Methods are unavailable in recovery mode",
                    false,
                ));
            }
            owner.workflow()?;
            owner.authorize(
                &session,
                AuthorityOperation::UseMethod,
                RequestedResourceFacts::empty(),
                "method-use",
            )?;
            match request {
                MethodRequest::List => serde_json::to_value(MethodPageDto {
                    items: owner
                        .methods()?
                        .templates
                        .values()
                        .map(|record| mapping::summary(&session, record))
                        .collect(),
                }),
                MethodRequest::Read(id) => {
                    let catalog = owner.methods()?;
                    let record = catalog
                        .templates
                        .get(&id)
                        .ok_or_else(read_model::not_found)?;
                    serde_json::to_value(mapping::source(&session, record)?)
                }
                MethodRequest::Uses(workflow, method) => {
                    serde_json::to_value(owner.method_uses(&session, workflow, method)?)
                }
                MethodRequest::Preview(selection) => {
                    let selection =
                        mapping::selection(&session, *selection, "preview".to_owned(), 1)?;
                    let preview = owner
                        .workflow()?
                        .task_control
                        .preview_method(&session.context, &owner.methods()?, selection)
                        .map_err(read_model::public_control)?;
                    serde_json::to_value(mapping::preview(&session, &preview)?)
                }
                MethodRequest::Command(request, canonical) => {
                    serde_json::to_value(owner.method_command(&session, *request, &canonical)?)
                }
                MethodRequest::Receipt(key) => serde_json::to_value(
                    owner
                        .method_receipt(&session, &key, None)?
                        .ok_or_else(read_model::not_found)?,
                ),
            }
            .map_err(|_| read_model::internal())
        })
        .await
    }
}
impl Owner {
    fn methods(&self) -> Result<MethodCatalog, PublicFailure> {
        self.store
            .method_catalog()
            .map_err(read_model::public_persistence)
    }
}
