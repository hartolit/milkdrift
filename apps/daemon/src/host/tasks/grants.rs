//! Only the owner and an independent reviewer see the execution basis.
//! An offer is a view of one configured grant, never an effective change.
use super::{PublicFailure, failure, runtime_failure};
use crate::host::WorkflowServices;
use milkdrift_blueprint::WorkflowGrant;
use milkdrift_control_protocol::tasks::WorkflowGrantDto;
use milkdrift_runtime::TaskWindow;

pub(super) fn review(
    services: &WorkflowServices,
    record: &TaskWindow,
    owner: bool,
    can_renew: bool,
) -> Result<(Option<WorkflowGrantDto>, Option<WorkflowGrantDto>), PublicFailure> {
    let basis = &record.execution_authority;
    let active = (owner || can_renew).then(|| WorkflowGrantDto {
        grant_id: basis.grant().to_string(),
        grant_revision: basis.grant_revision().to_string(),
        grant_digest: basis.grant_digest().to_string(),
        revocation_generation: basis.revocation_generation().to_string(),
    });
    if !can_renew {
        return Ok((active, None));
    }
    let Some(issued) = services
        .issued_grants
        .iter()
        .find(|grant| grant.actor() == basis.actor())
    else {
        return Ok((active, None));
    };
    if issued.identity() == basis.grant() && issued.revision() <= basis.grant_revision() {
        return Ok((active, None));
    }
    let grant = WorkflowGrant {
        grant_id: issued.identity().to_string(),
        grant_revision: issued.revision().to_string(),
        grant_digest: issued.digest().map_err(failure)?.to_string(),
        revocation_generation: issued.revocation_generation().to_string(),
    };
    let allowed = services
        .tasks
        .can_bind_execution_grant(record, &grant)
        .map_err(runtime_failure)?;
    Ok((
        active,
        allowed.then_some(WorkflowGrantDto {
            grant_id: grant.grant_id,
            grant_revision: grant.grant_revision,
            grant_digest: grant.grant_digest,
            revocation_generation: grant.revocation_generation,
        }),
    ))
}
