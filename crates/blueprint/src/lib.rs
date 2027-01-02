//! Define immutable ordinary task content and validate future dependency changes.
//!
//! Task inputs are explicit bindings. Missing supplied values keep accepted work queued;
//! invalid references and cycles refuse the entire edit before persistence. Runtime owns
//! start freezing, execution and results; clients share these contracts without scheduling.

mod identity;
pub mod method;
mod project;
mod task;
mod task_project;
pub use project::{ProjectEnvironment, ProjectSettings, ProjectToolAssistant};
pub use task_project::{TaskExecution, TaskProjectAccess, TaskProjectBinding, TaskProjectFolder};

pub use identity::{IdentityError, NodeId, RevisionId, TaskId, WorkflowId};
pub use task::{
    DEFAULT_WORKFLOW_TASKS, DependencyPredicate, MAX_CORRECTION_REDIRECTS, MAX_LIVE_WORKFLOW_TASKS,
    MAX_TASK_BATCH_ACTIONS, MAX_TASK_DEFINITION_BYTES, MAX_TASK_INPUTS, MAX_TASK_OUTPUT_BYTES,
    MAX_TASK_TEXT_BYTES, MAX_WORKFLOW_INPUT_NAME_BYTES, MAX_WORKFLOW_INPUTS, NewTask,
    ProtectedCheck, TaskActionPolicy, TaskBatch, TaskBindingRedirect, TaskChange, TaskDefinition,
    TaskDefinitionError, TaskInputBinding, TaskInputValue, TaskOutputDeclaration, TaskPathAccess,
    TaskTool, WorkflowAccount, WorkflowCreate, WorkflowDecision, WorkflowGrant, WorkflowLimits,
    WorkflowOperation, WorkflowRenewal, validate_task_additions, validate_task_edits,
    validate_task_set,
};
