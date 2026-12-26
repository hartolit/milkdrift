//! A reviewer can select a newly issued owner grant. Its absolute limits
//! replace the former ceiling while every prior charge stays in the account.
use super::{TaskRuntime, TaskWindow, WorkflowRecord};
use crate::RuntimeError;
use milkdrift_authority::{
    AuthorityBudget, AuthorityDecisionSnapshot, AuthorityExecutionProvenance, AuthorityOperation,
    BoundaryTimeMillis, DecisionId, ExecutionAuthorityBasis, GrantDigest, GrantId,
    RequestedResourceFacts,
};
use milkdrift_blueprint::WorkflowGrant;
use milkdrift_persistence::TimestampMillis;

pub(super) fn reference(basis: &ExecutionAuthorityBasis) -> WorkflowGrant {
    WorkflowGrant {
        grant_id: basis.grant().to_string(),
        grant_revision: basis.grant_revision().to_string(),
        grant_digest: basis.grant_digest().to_string(),
        revocation_generation: basis.revocation_generation().to_string(),
    }
}

fn invalid(message: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::InvalidCommand(message.to_string())
}

fn decimal(text: &str) -> Result<u64, RuntimeError> {
    text.parse::<u64>()
        .ok()
        .filter(|number| number.to_string() == text)
        .ok_or_else(|| invalid("grant counters must use canonical unsigned decimal text"))
}

impl TaskRuntime {
    /// Tests the configured owner's grant against this read without binding it.
    /// The caller checks independent reviewer scope before disclosing the offer.
    /// Admission evaluates the exact selection again under the workflow guard.
    ///
    /// # Errors
    /// Returns clock and evaluator failures. A stale, denied or insufficient
    /// grant is unavailable to the reviewer.
    pub fn can_bind_execution_grant(
        &self,
        work: &TaskWindow,
        offer: &WorkflowGrant,
    ) -> Result<bool, RuntimeError> {
        let spent = AuthorityBudget {
            concurrency: Some(work.header.activity.active_starts.max(1)),
            ..work.committed_allowance
        };
        match self.evaluate_grant(
            &work.execution_authority,
            offer,
            spent,
            work.header.generation,
            self.clock.now()?,
        ) {
            Ok(_) => Ok(true),
            Err(RuntimeError::InvalidCommand(_) | RuntimeError::AuthorizationDenied { .. }) => {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn bind_execution_grant(
        &self,
        work: &mut WorkflowRecord,
        offer: &WorkflowGrant,
        now: TimestampMillis,
    ) -> Result<WorkflowGrant, RuntimeError> {
        let prior = &work.execution_authority;
        let active = u32::try_from(super::active_starts(work)?).map_err(invalid)?;
        let spent = AuthorityBudget {
            concurrency: Some(active.max(1)),
            ..work.committed_allowance
        };
        let decision = self.evaluate_grant(prior, offer, spent, work.generation, now)?;
        let previous = reference(prior);
        let next = ExecutionAuthorityBasis::from_start_decision(
            &decision,
            work.id.clone(),
            prior.root_run().clone(),
            prior.lineage_revision().clone(),
        )?;
        work.authority_generation = Some(
            work.generation
                .checked_add(1)
                .ok_or_else(|| invalid("workflow generation exhausted"))?,
        );
        work.execution_authority = next;
        work.allowance = decision.evaluated_budget();
        Ok(previous)
    }

    fn evaluate_grant(
        &self,
        basis: &ExecutionAuthorityBasis,
        offer: &WorkflowGrant,
        spent: AuthorityBudget,
        generation: u64,
        now: TimestampMillis,
    ) -> Result<AuthorityDecisionSnapshot, RuntimeError> {
        let grant = GrantId::new(offer.grant_id.clone()).map_err(invalid)?;
        let revision = decimal(&offer.grant_revision)?;
        let revocation = decimal(&offer.revocation_generation)?;
        if revision == 0
            || (&grant == basis.grant()
                && (revision <= basis.grant_revision()
                    || revocation < basis.revocation_generation()))
        {
            return Err(invalid("binding requires a newly issued execution grant"));
        }
        let identity = serde_json::to_vec(&(basis.digest(), generation, offer))?;
        let mut request = basis.request(
            DecisionId::new(format!("task_binding_{}", blake3::hash(&identity)))?,
            AuthorityOperation::StartRun,
            RequestedResourceFacts::empty(),
            spent,
            BoundaryTimeMillis::new(now.get()),
            AuthorityExecutionProvenance::default(),
        )?;
        request.grant = grant;
        request.grant_revision = revision;
        request.grant_digest = GrantDigest::new(offer.grant_digest.clone()).map_err(invalid)?;
        request.revocation_generation = revocation;
        let decision = self.authority.evaluate(&request)?;
        if decision.request() != &request || !decision.is_allowed() {
            return Err(RuntimeError::AuthorizationDenied {
                decision: decision.digest().to_owned(),
                reasons: decision.reason_codes().to_vec(),
            });
        }
        let ceiling = decision.evaluated_budget();
        if ceiling.invocations.unwrap_or(0) == 0 || !spent.fits_within(ceiling) {
            return Err(invalid(
                "replacement grant must cover cumulative spending and occupied slots",
            ));
        }
        Ok(decision)
    }
}
