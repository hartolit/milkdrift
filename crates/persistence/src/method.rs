//! A template is shared until activation. Only a workflow commit can consume its use.
use crate::PersistenceError;
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::{
    DependencyPredicate, TaskId, TaskInputBinding, WorkflowId,
    method::{MethodExport, MethodTemplate},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Maximum templates in a library snapshot.
pub const MAX_METHODS: usize = 128;
/// Maximum uses still awaiting a decision.
pub const MAX_METHOD_USES: usize = 128;
/// A reviewer needs a complete, stable menu. Reject excess offers before queuing them.
pub const MAX_REVIEW_METHODS: usize = 8;
/// Pending row keys and encoded values must fit one bounded queue inspection response.
pub const MAX_METHOD_QUEUE_BYTES: usize = 524_288;
/// Encoded bound on one consistent library and waiting-use snapshot.
pub const MAX_METHOD_CATALOG_BYTES: usize = 8_388_608;
/// Ordinary receipt slots. A waiting use holds one until activation or withdrawal.
pub const MAX_METHOD_OPERATIONS: usize = 4096;
/// Ordinary receipts, retained origins, account and withdrawal reservations.
pub const MAX_METHOD_HISTORY_BYTES: u64 = 67_108_864;
/// The request key can contain 512 bytes of quotes. Escaping doubles that
/// part of the command. The rest holds a 128-byte use ID, a version and
/// the fixed JSON fields. Longer documents cannot spend the reservation.
pub const MAX_METHOD_WITHDRAWAL_REQUEST_BYTES: usize = 1_280;
/// Space per waiting use. In storage, each canonical byte needs at most
/// four bytes in a JSON array. Another 5 KiB covers the receipt key,
/// actor, workflow, escaped command ID, counters, envelope and closure.
/// Up to [`MAX_METHOD_USES`] uses already waiting at adoption have this
/// allowance outside ordinary history. New uses cannot take their place.
pub const METHOD_WITHDRAWAL_BYTES: u64 = 10_240;

/// Owner-editable source. Generation changes even when only instructions change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodRecord {
    /// Stable daemon-local method identity.
    pub id: String,
    /// Only this actor can edit the shared source.
    pub owner: ActorRef,
    /// Revision chosen in the activation snapshot.
    pub generation: u64,
    /// Typed reusable content, without grants.
    pub template: MethodTemplate,
    /// Reviewed executor generation for each directly defined task.
    pub generations: BTreeMap<TaskId, u64>,
}

/// A pending request has no executable child or independent allowance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodUse {
    /// Stable use and activation request identity.
    pub id: String,
    /// Sole workflow charged for this copy.
    pub workflow: WorkflowId,
    /// Consumer whose authority must still apply at activation.
    pub actor: ActorRef,
    /// Incremented by each replacement or parameter repair.
    pub version: u64,
    /// Exact current actor grant required at activation.
    pub grant_digest: String,
    /// Stable root, resolved again at activation.
    pub method_id: String,
    /// Entry and late inputs supplied by this consumer.
    pub bindings: BTreeMap<String, TaskInputBinding>,
    /// Retained workflow tasks and required terminal outcomes.
    pub prerequisites: BTreeMap<TaskId, DependencyPredicate>,
    /// Reason this consumer wants this work.
    pub purpose: String,
    /// Digest of the expected parameter and publication contracts.
    pub interface: String,
    /// Digest of reviewed execution choices and effects, excluding editable instructions.
    pub envelope: String,
    /// Reviewed direction version. Zero means no direction has been set.
    pub direction: u64,
    /// Authorizes the daemon to try activation when prerequisites settle.
    pub automatic: bool,
    /// Explicit alternative to automatic activation. Only this model reviewing
    /// the current workflow objective can commission the waiting use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
}

/// One consistent read guards every nested lookup.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodCatalog {
    /// Compare this revision at the transaction boundary.
    pub revision: u64,
    /// Current templates by stable identity.
    pub templates: BTreeMap<String, MethodRecord>,
    /// Outstanding uses by stable identity.
    pub queued: BTreeMap<String, MethodUse>,
}

/// An actor-local acceptance for a library or queue change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodOperation {
    /// Authenticated caller.
    pub actor: ActorRef,
    /// Original request ID.
    pub key: String,
    /// Exact public request before resolution.
    pub canonical_request: Vec<u8>,
    /// Changed method or use.
    pub id: String,
    /// Accepted generation or last version removed.
    pub generation: u64,
    /// Present for a workflow use.
    pub workflow: Option<WorkflowId>,
    /// Workflow state reviewed for a queue mutation.
    pub workflow_generation: Option<u64>,
}

/// A single guarded edit. Activation belongs to the workflow transaction.
#[derive(Clone, Debug)]
pub enum MethodMutation {
    /// Create or revise one template.
    Save(MethodRecord),
    /// Remove an unreferenced source.
    Delete(String),
    /// Queue, repair or replace a use.
    Queue(MethodUse),
    /// Release a queued reference and its source pins.
    Withdraw(String),
}

/// Immutable provenance retained while any expanded task can still be inspected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodActivation {
    /// Catalog revision used to resolve every nested reference.
    pub revision: u64,
    /// Accepted workflow generation.
    pub generation: u64,
    /// Consumed use, with the original purpose and limits.
    pub selection: MethodUse,
    /// Selected immutable content by method ID.
    pub sources: BTreeMap<String, MethodRecord>,
    /// Local alias to workflow-assigned task identity.
    pub aliases: BTreeMap<TaskId, TaskId>,
    /// Named outputs rewritten to real accepted tasks.
    pub exports: BTreeMap<String, MethodExport>,
    /// Actor-local workflow receipt key.
    pub receipt_key: String,
}

/// A daemon-local library never schedules tasks or moves grants between workflows.
pub trait MethodStore: Send + Sync {
    /// Read all current sources and waiting uses under the same revision.
    /// # Errors
    /// Returns integrity, bound or storage failures.
    fn method_catalog(&self) -> Result<MethodCatalog, PersistenceError>;
    /// Look up the actor's exact change before consulting the current catalog.
    /// # Errors
    /// Returns invalid key, integrity or storage failures.
    fn method_operation(
        &self,
        actor: &ActorRef,
        key: &str,
    ) -> Result<Option<MethodOperation>, PersistenceError>;
    /// Commit the catalog mutation, references and exact response together.
    /// Keep a withdrawal slot and [`METHOD_WITHDRAWAL_BYTES`] for each
    /// waiting use through repairs and failed activation attempts.
    /// # Errors
    /// Refuses stale revisions, protected references, invalid graphs and capacity exhaustion.
    fn mutate_method(
        &self,
        revision: u64,
        request: MethodOperation,
        mutation: MethodMutation,
    ) -> Result<MethodOperation, PersistenceError>;
    /// Read a retained task's immutable source snapshot.
    /// # Errors
    /// Returns storage or inconsistent origin failures.
    fn method_origin(
        &self,
        workflow: &WorkflowId,
        task: &TaskId,
    ) -> Result<Option<MethodActivation>, PersistenceError>;
}
