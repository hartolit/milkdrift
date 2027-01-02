//! A project can offer an inspection model independently of its tool environment.
use crate::{TaskExecution, TaskProjectAccess, TaskTool};
use milkdrift_capability::{CapabilityId, CapabilityRequirement, ContractError, OperationId};
use serde::{Deserialize, Serialize};

/// A configured tool location. Capability choices bind an exact advertised generation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProjectEnvironment {
    /// Native bounded file tools without an additional process tool.
    Host,
    /// An installed, bounded worker with the selected directory mounted at `/project`.
    Podman {
        /// Local generation-bound worker capability.
        capability: String,
        /// Worker operation, independent of lifecycle administration.
        operation: String,
        /// Exact approved installation generation.
        generation: u64,
    },
    /// A registered project-aware host process; this is trusted host execution.
    Process {
        /// Registered capability identity.
        capability: String,
        /// Registered bounded process operation.
        operation: String,
        /// Reviewed descriptor generation.
        generation: u64,
    },
}

/// Defaults resolved into immutable task content when a new submission is accepted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSettings {
    /// Where tools run, separate from the selected model or agent.
    pub environment: ProjectEnvironment,
    /// Explicit consent to mutation-capable tools, subject to current authority.
    pub allow_changes: bool,
    /// Optional model for a planner's read-only inspection step. This grants no access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_assistant: Option<ProjectToolAssistant>,
}

/// A project owner's reviewed model choice for inspection, never a fallback for other tasks.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectToolAssistant {
    /// Registered model on the owning daemon.
    pub capability: String,
    /// Descriptor revision reviewed alongside the project settings.
    pub generation: u64,
}

impl ProjectToolAssistant {
    /// Select only this model. Resolution still checks its generation and the caller's grant.
    ///
    /// # Errors
    /// Refuses a malformed capability name or missing generation.
    pub fn requirement(&self) -> Result<CapabilityRequirement, ContractError> {
        if self.generation == 0 {
            return Err(ContractError::InvalidContract(
                "Choose a current generation for the tool assistant.".into(),
            ));
        }
        Ok(
            CapabilityRequirement::new(OperationId::new("model.generate")?)
                .exact(CapabilityId::new(self.capability.clone())?),
        )
    }

    /// Request just native file reads for the reviewed project generation.
    /// The project worker's shell and write permission never flow to an inspection.
    #[must_use]
    pub fn inspection(&self, generation: u64) -> TaskExecution {
        TaskExecution::Explicit {
            expected_generation: generation,
            settings: ProjectSettings {
                environment: ProjectEnvironment::Host,
                allow_changes: false,
                tool_assistant: Some(self.clone()),
            },
            access: TaskProjectAccess::Read,
            tools: vec![TaskTool::ReadFile],
        }
    }
}
