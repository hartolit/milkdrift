use milkdrift_capability::InvocationId;
use milkdrift_capability::managed::{ManagedBinding, ManagedBlocker, ManagedName};
use milkdrift_peer_protocol::PeerExecutionId;
use serde::{Deserialize, Serialize};

/// The existing owner of an accepted operation. This link is not another execution ledger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ManagedExecution {
    /// One task runtime's immutable accepted start.
    Task {
        /// Owning workflow.
        workflow: milkdrift_blueprint::WorkflowId,
        /// Exact task identity.
        task: milkdrift_blueprint::TaskId,
        /// Adapter invocation identity.
        invocation: InvocationId,
        /// First frozen-start acceptance generation.
        accepted_generation: u64,
    },
    /// One entered process step in a model task. The parent's native path claim
    /// covers the conversation, including every call to the worker.
    TaskTool {
        /// Owning workflow.
        workflow: milkdrift_blueprint::WorkflowId,
        /// Task whose bounded step account records the call.
        task: milkdrift_blueprint::TaskId,
        /// Frozen invocation of the model task.
        parent_invocation: InvocationId,
        /// Executor-facing identity derived from the parent and call position.
        invocation: InvocationId,
        /// One-based tool position, including file calls and excluding provider turns.
        call: u32,
    },
    /// One durable direct or delegated serving acceptance.
    Serving {
        /// Serving operation.
        execution: PeerExecutionId,
        /// Rewritten serving invocation identity.
        invocation: InvocationId,
    },
}

impl ManagedExecution {
    /// Exact executor-facing correlation identity.
    #[must_use]
    pub const fn invocation(&self) -> &InvocationId {
        match self {
            Self::Task { invocation, .. }
            | Self::TaskTool { invocation, .. }
            | Self::Serving { invocation, .. } => invocation,
        }
    }
    /// Stable use key derived from the accepted invocation, without PID or lease reuse.
    #[must_use]
    fn use_id(&self) -> String {
        managed_use_id(self.invocation())
    }

    fn validate_selection(&self, binding: &ManagedBinding) -> Result<(), crate::PersistenceError> {
        binding
            .validate()
            .map_err(|error| crate::PersistenceError::InvalidDocument(error.to_string()))?;
        if let Self::TaskTool {
            parent_invocation,
            invocation,
            call,
            ..
        } = self
            && (*call == 0 || &task_tool_invocation(parent_invocation, *call)? != invocation)
        {
            return Err(crate::PersistenceError::InvalidDocument(
                "invalid managed tool identity".into(),
            ));
        }
        Ok(())
    }
}

/// Correlate a process request with the step committed by its parent. The host
/// also uses a provisional position while sizing a tool before any call.
///
/// # Errors
/// Returns an error if the derived identifier violates the invocation contract.
pub fn task_tool_invocation(
    parent: &InvocationId,
    call: u32,
) -> Result<InvocationId, crate::PersistenceError> {
    let digest = blake3::hash(format!("{parent}:{call}").as_bytes());
    InvocationId::new(format!("tool:{digest}"))
        .map_err(|error| crate::PersistenceError::InvalidDocument(error.to_string()))
}

/// Identical derivation at durable acceptance and adapter entry.
#[must_use]
pub fn managed_use_id(invocation: &InvocationId) -> String {
    blake3::hash(format!("milkdrift.managed-use.v1:{}", invocation.as_str()).as_bytes())
        .to_hex()
        .to_string()
}

/// Physical use status, separate from whether an operation returned a terminal result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ManagedUsePhase {
    /// Accepted but no external entry intent has committed.
    Reserved {},
    /// Durable entry intent; platform creation may or may not have happened.
    Entered {
        /// Exact intended task/supervisor identity.
        physical_identity: String,
    },
    /// Authorized reclamation excludes late entry before any physical fence is attempted.
    Fencing {
        /// Exact intended task identity retained across interrupted resolution.
        physical_identity: String,
    },
    /// Adapter proved the writer stopped; its lifetime hold is still retained until settlement.
    Quiescent {
        /// Verified physical evidence.
        evidence: QuiescenceEvidence,
    },
}

/// Bound proof from an enforcing adapter, never from a caller's cancellation acknowledgement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum QuiescenceEvidence {
    /// An enforcing adapter inspected the exact entered physical process or service.
    PhysicalStop {
        /// Exact physical identity from entry intent.
        physical_identity: String,
        /// Digest of inspected identity/absence and supervisor state.
        observation_digest: String,
        /// Fencing ended resource use without establishing the prior operation outcome.
        disrupted: bool,
    },
}

/// A lifetime hold and zero or more exclusive editing claims acquired coherently.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::manual_non_exhaustive,
    reason = "The schema 3 installation checksum covers the literal parent null tested on stopped copies. No supported store can assign a parent."
)]
pub struct ManagedUse {
    /// Stable exact accepted invocation key.
    pub id: String,
    /// Existing authoritative execution link.
    pub execution: ManagedExecution,
    /// Exact frozen generation and complete resource set.
    pub binding: ManagedBinding,
    /// Monotonic claim generation. Fencing invalidates earlier entry and stop evidence.
    pub claim: u64,
    /// Every writable resource in the frozen binding, in selection order.
    pub editing: Vec<ManagedName>,
    /// The owning execution committed final entry; only its no-entry refusal may release an unentered reservation.
    pub entry_committed: bool,
    /// Owning execution settled or became terminal; resource uncertainty may still be retained.
    pub execution_terminal: bool,
    /// Physical use state.
    pub phase: ManagedUsePhase,
    parent: (),
}

fn editors(binding: &ManagedBinding) -> impl Iterator<Item = &ManagedName> {
    binding
        .resources
        .iter()
        .filter(|r| r.mutation)
        .map(|r| &r.resource)
}

impl ManagedUse {
    /// Prepare a hold with all editing claims from the selected generation.
    /// The accepting transaction must still check conflicts before committing it.
    ///
    /// # Errors
    /// Refuses invalid dependencies or a tool call with a different invocation identity.
    pub fn reserve(
        execution: ManagedExecution,
        binding: ManagedBinding,
    ) -> Result<Self, crate::PersistenceError> {
        execution.validate_selection(&binding)?;
        Ok(Self {
            id: execution.use_id(),
            execution,
            editing: editors(&binding).cloned().collect(),
            binding,
            claim: 1,
            entry_committed: false,
            execution_terminal: false,
            phase: ManagedUsePhase::Reserved {},
            parent: (),
        })
    }

    /// Validate the exact accepted identity, finite claims and physical evidence.
    ///
    /// # Errors
    /// Refuses invalid binding or execution identity, zero claims, missing or unexpected
    /// editing resources, and malformed physical identity or stop-evidence digest.
    pub(super) fn validate(&self) -> Result<(), crate::PersistenceError> {
        let invalid = || crate::PersistenceError::InvalidDocument("invalid managed use".to_owned());
        self.execution.validate_selection(&self.binding)?;
        if self.id != self.execution.use_id()
            || self.claim == 0
            || self.editing.iter().ne(editors(&self.binding))
        {
            return Err(invalid());
        }
        let evidence = match &self.phase {
            ManagedUsePhase::Reserved {} => None,
            ManagedUsePhase::Entered { physical_identity }
            | ManagedUsePhase::Fencing { physical_identity } => {
                if physical_identity.is_empty() || physical_identity.len() > 4096 {
                    return Err(invalid());
                }
                None
            }
            ManagedUsePhase::Quiescent { evidence } => Some(evidence),
        };
        if let Some(QuiescenceEvidence::PhysicalStop {
            physical_identity,
            observation_digest,
            ..
        }) = evidence
            && (physical_identity.is_empty()
                || physical_identity.len() > 4096
                || !milkdrift_contracts::is_canonical_blake3_digest(observation_digest))
        {
            return Err(invalid());
        }
        Ok(())
    }

    /// Bounded blocker projection used by ordinary authorized inspection.
    #[must_use]
    pub(super) fn view(&self) -> ManagedBlocker {
        ManagedBlocker {
            use_id: self.id.clone(),
            execution: match &self.execution {
                ManagedExecution::Task { workflow, task, .. } => {
                    format!("workflow:{workflow}/task:{task}")
                }
                ManagedExecution::TaskTool {
                    workflow,
                    task,
                    call,
                    ..
                } => {
                    format!("workflow:{workflow}/task:{task}/tool:{call}")
                }
                ManagedExecution::Serving { execution, .. } => format!("serving:{execution}"),
            },
            generation: self.binding.generation,
            claim: self.claim,
            editing: self.editing.clone(),
            state: match self.phase {
                ManagedUsePhase::Reserved {} => "reserved",
                ManagedUsePhase::Entered { .. } => "entered",
                ManagedUsePhase::Fencing { .. } => "fencing",
                ManagedUsePhase::Quiescent { .. } => "quiescent",
            }
            .to_owned(),
        }
    }
}
