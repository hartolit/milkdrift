//! An active registration points to the exact receipt that established its
//! current settings. Removing it retires the identity and never touches files.
#![deny(clippy::arithmetic_side_effects)]

use crate::{
    RedbStore, error,
    fault::FaultPoint,
    json, native_paths,
    schema::{PROJECT_OPERATIONS, PROJECTS, TASK_HEADERS, WORKFLOW_PROJECTS},
};
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::{ProjectEnvironment, WorkflowId};
use milkdrift_persistence::{
    MAX_PROJECT_OPERATION_BYTES, MAX_PROJECT_OPERATIONS, MAX_PROJECTS, PersistenceError,
    ProjectMutation, ProjectOperation, ProjectRecord, ProjectStore, StorageFailureClass,
    WorkflowCommit,
};
use redb::{ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    id: String,
    receipt: String,
    removed: bool,
    workflows: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Association {
    workflow: WorkflowId,
    project: String,
    // Workflow creation owns its own receipt. A later grouping command
    // has a separate receipt that must remain recoverable.
    receipt: Option<String>,
}

type Table<'a> = redb::Table<'a, &'static str, &'static [u8]>;

impl ProjectStore for RedbStore {
    fn project(&self, id: &str) -> Result<Option<ProjectRecord>, PersistenceError> {
        identity(id)?;
        let read = self.database().begin_read().map_err(error::redb)?;
        current(&read, id)
    }

    fn projects(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> Result<Vec<ProjectRecord>, PersistenceError> {
        if !(1..=200).contains(&limit) {
            return Err(bounds("project page requires 1..=200 records"));
        }
        if let Some(after) = after {
            identity(after)?;
        }
        let read = self.database().begin_read().map_err(error::redb)?;
        let projects = read.open_table(PROJECTS).map_err(error::redb)?;
        let receipts = read.open_table(PROJECT_OPERATIONS).map_err(error::redb)?;
        let mut page = Vec::new();
        for row in projects.range(after.unwrap_or("")..).map_err(error::redb)? {
            let (key, value) = row.map_err(error::redb)?;
            if Some(key.value()) == after {
                continue;
            }
            let head = decode_head(key.value(), value.value())?;
            if !head.removed {
                page.push(head.record(&receipts)?);
                if page.len() == usize::from(limit) {
                    break;
                }
            }
        }
        Ok(page)
    }

    fn project_for_workflow(
        &self,
        workflow: &WorkflowId,
    ) -> Result<Option<ProjectRecord>, PersistenceError> {
        let read = self.database().begin_read().map_err(error::redb)?;
        let links = read.open_table(WORKFLOW_PROJECTS).map_err(error::redb)?;
        association(&links, workflow)?
            .map(|link| {
                current(&read, &link.project)?
                    .ok_or_else(|| error::corruption("workflow references absent project"))
            })
            .transpose()
    }

    fn project_operation(
        &self,
        actor: &ActorRef,
        key: &str,
    ) -> Result<Option<ProjectOperation>, PersistenceError> {
        let key = receipt_key(actor, key)?;
        let read = self.database().begin_read().map_err(error::redb)?;
        operation(
            &read.open_table(PROJECT_OPERATIONS).map_err(error::redb)?,
            &key,
        )
    }

    fn mutate_project(
        &self,
        request: ProjectOperation,
        mutation: ProjectMutation,
    ) -> Result<ProjectOperation, PersistenceError> {
        let key = receipt_key(&request.actor, &request.key)?;
        let write = self.database().begin_write().map_err(error::redb)?;
        let mut receipts = write.open_table(PROJECT_OPERATIONS).map_err(error::redb)?;
        if let Some(existing) = operation(&receipts, &key)? {
            if existing.canonical_request != request.canonical_request {
                return Err(PersistenceError::ProjectIdempotencyConflict {
                    actor: request.actor,
                    key: request.key,
                });
            }
            return Ok(existing);
        }
        validate_operation(&request)?;
        if receipts.len().map_err(error::redb)? >= MAX_PROJECT_OPERATIONS {
            return Err(exhausted(
                "project receipt capacity is full. Existing receipts remain available",
            ));
        }
        let mut projects = write.open_table(PROJECTS).map_err(error::redb)?;
        let (head, record, workflow) = match mutation {
            ProjectMutation::Attach(project) => {
                let head = attach(&projects, &receipts, &project, &key)?;
                (head, project, None)
            }
            ProjectMutation::Update {
                project,
                expected_generation,
            } => {
                let (mut head, prior) =
                    require(&projects, &receipts, &project.id, expected_generation)?;
                if prior.folder.requested != project.folder.requested
                    || prior.folder.physical != project.folder.physical
                    || prior.folder.identity != project.folder.identity
                    || expected_generation.checked_add(1) != Some(project.generation)
                {
                    return Err(bounds(
                        "an update must retain the pinned folder and advance its generation once",
                    ));
                }
                head.receipt.clone_from(&key);
                (head, project, None)
            }
            ProjectMutation::Remove {
                id,
                expected_generation,
            } => {
                let (mut head, project) = require(&projects, &receipts, &id, expected_generation)?;
                if head.workflows != 0 {
                    return Err(bounds(
                        "a project with retained workflows cannot be removed",
                    ));
                }
                head.receipt.clone_from(&key);
                head.removed = true;
                (head, project, None)
            }
            ProjectMutation::Associate {
                id,
                expected_generation,
                workflow,
            } => {
                let (mut head, project) = require(&projects, &receipts, &id, expected_generation)?;
                if write
                    .open_table(TASK_HEADERS)
                    .map_err(error::redb)?
                    .get(workflow.as_str())
                    .map_err(error::redb)?
                    .is_none()
                {
                    return Err(PersistenceError::NotFound {
                        entity: "workflow",
                        identity: workflow.to_string(),
                    });
                }
                head.associate(&write, &workflow, Some(key.clone()))?;
                (head, project, Some(workflow))
            }
        };
        if record != request.project || workflow != request.workflow {
            return Err(bounds("project result differs from the accepted mutation"));
        }
        head.save(&mut projects)?;
        let bytes = json::encode(&request, "project operation")?;
        receipts
            .insert(key.as_str(), bytes.as_slice())
            .map_err(error::redb)?;
        drop(projects);
        drop(receipts);
        self.faults.check(FaultPoint::BeforeCommandCommit)?;
        write.commit().map_err(error::redb)?;
        self.faults.check(FaultPoint::AfterCommandCommit)?;
        Ok(request)
    }
}

fn current(
    read: &redb::ReadTransaction,
    id: &str,
) -> Result<Option<ProjectRecord>, PersistenceError> {
    let projects = read.open_table(PROJECTS).map_err(error::redb)?;
    let Some(head) = active(&projects, id)? else {
        return Ok(None);
    };
    head.record(&read.open_table(PROJECT_OPERATIONS).map_err(error::redb)?)
        .map(Some)
}

fn active(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    id: &str,
) -> Result<Option<Head>, PersistenceError> {
    let Some(bytes) = table.get(id).map_err(error::redb)? else {
        return Ok(None);
    };
    let head = decode_head(id, bytes.value())?;
    Ok((!head.removed).then_some(head))
}

fn decode_head(id: &str, bytes: &[u8]) -> Result<Head, PersistenceError> {
    let head: Head = json::decode(bytes, "project head")?;
    if head.id != id || head.removed && head.workflows != 0 {
        return Err(error::corruption(
            "project key or removal disagrees with registration",
        ));
    }
    Ok(head)
}

fn require(
    projects: &Table<'_>,
    receipts: &Table<'_>,
    id: &str,
    expected: u64,
) -> Result<(Head, ProjectRecord), PersistenceError> {
    identity(id)?;
    let head = active(projects, id)?.ok_or_else(|| PersistenceError::NotFound {
        entity: "project",
        identity: id.into(),
    })?;
    let record = head.record(receipts)?;
    if record.generation != expected {
        return Err(PersistenceError::ProjectGenerationConflict {
            expected,
            actual: record.generation,
        });
    }
    Ok((head, record))
}

fn attach(
    projects: &Table<'_>,
    receipts: &Table<'_>,
    project: &ProjectRecord,
    key: &str,
) -> Result<Head, PersistenceError> {
    if project.generation != 1
        || projects
            .get(project.id.as_str())
            .map_err(error::redb)?
            .is_some()
    {
        return Err(bounds(
            "a new project requires an unused identity and generation one",
        ));
    }
    let mut remaining = MAX_PROJECTS;
    for row in projects.iter().map_err(error::redb)? {
        let (id, value) = row.map_err(error::redb)?;
        let head = decode_head(id.value(), value.value())?;
        if head.removed {
            continue;
        }
        let existing = head.record(receipts)?;
        if existing.folder.identity == project.folder.identity
            || existing.folder.physical == project.folder.physical
            || existing.folder.requested == project.folder.requested
        {
            return Err(bounds("this directory is already registered"));
        }
        remaining = remaining
            .checked_sub(1)
            .ok_or_else(|| error::corruption("too many active registrations"))?;
    }
    if remaining == 0 {
        return Err(exhausted("project registration capacity is full"));
    }
    Ok(Head {
        id: project.id.clone(),
        receipt: key.into(),
        removed: false,
        workflows: 0,
    })
}

impl Head {
    fn save(&self, projects: &mut Table<'_>) -> Result<(), PersistenceError> {
        let bytes = json::encode(self, "project head")?;
        projects
            .insert(self.id.as_str(), bytes.as_slice())
            .map_err(error::redb)?;
        Ok(())
    }

    fn record(
        &self,
        receipts: &impl ReadableTable<&'static str, &'static [u8]>,
    ) -> Result<ProjectRecord, PersistenceError> {
        let saved = operation(receipts, &self.receipt)?
            .filter(|op| op.project.id == self.id && op.workflow.is_none())
            .ok_or_else(|| error::corruption("project lost its original registration receipt"))?;
        Ok(saved.project)
    }

    fn associate(
        &mut self,
        write: &redb::WriteTransaction,
        workflow: &WorkflowId,
        receipt: Option<String>,
    ) -> Result<(), PersistenceError> {
        let mut links = write.open_table(WORKFLOW_PROJECTS).map_err(error::redb)?;
        if association(&links, workflow)?.is_some() {
            return Err(bounds("workflow already belongs to a project"));
        }
        let bytes = json::encode(
            &Association {
                workflow: workflow.clone(),
                project: self.id.clone(),
                receipt,
            },
            "workflow project",
        )?;
        links
            .insert(workflow.as_str(), bytes.as_slice())
            .map_err(error::redb)?;
        self.workflows = self
            .workflows
            .checked_add(1)
            .ok_or_else(|| bounds("project workflow count exhausted"))?;
        Ok(())
    }
}

fn association(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    workflow: &WorkflowId,
) -> Result<Option<Association>, PersistenceError> {
    table
        .get(workflow.as_str())
        .map_err(error::redb)?
        .map(|value| decode_link(workflow.as_str(), value.value()))
        .transpose()
}

fn decode_link(key: &str, bytes: &[u8]) -> Result<Association, PersistenceError> {
    let link: Association = json::decode(bytes, "workflow project")?;
    if link.workflow.as_str() != key {
        return Err(error::corruption(
            "project association refers to another workflow",
        ));
    }
    Ok(link)
}

// A workflow receipt wins over any later change of defaults. This runs only
// after exact replay and workflow generation checks, inside their transaction.
pub(crate) fn guard_workflow(
    write: &redb::WriteTransaction,
    commit: &WorkflowCommit,
) -> Result<(), PersistenceError> {
    let Some((id, generation)) = &commit.project_guard else {
        if commit.project_id.is_some() {
            return Err(bounds(
                "review the project generation before creating a workflow",
            ));
        }
        return Ok(());
    };
    let mut projects = write.open_table(PROJECTS).map_err(error::redb)?;
    let receipts = write.open_table(PROJECT_OPERATIONS).map_err(error::redb)?;
    let (mut head, _) = require(&projects, &receipts, id, *generation)?;
    let workflow = &commit.snapshot.workflow;
    if commit.expected_generation.is_none() {
        if commit.project_id.as_ref() != Some(id) {
            return Err(bounds("new workflow and reviewed project must match"));
        }
        head.associate(write, workflow, None)?;
        head.save(&mut projects)
    } else {
        let links = write.open_table(WORKFLOW_PROJECTS).map_err(error::redb)?;
        if commit.project_id.is_some()
            || association(&links, workflow)?.is_none_or(|link| link.project != *id)
        {
            return Err(bounds("an edit must use the workflow's registered project"));
        }
        Ok(())
    }
}

fn operation(
    table: &impl ReadableTable<&'static str, &'static [u8]>,
    key: &str,
) -> Result<Option<ProjectOperation>, PersistenceError> {
    table
        .get(key)
        .map_err(error::redb)?
        .map(|value| decode_operation(key, value.value()))
        .transpose()
}

fn decode_operation(key: &str, bytes: &[u8]) -> Result<ProjectOperation, PersistenceError> {
    let saved: ProjectOperation = json::decode(bytes, "project operation")?;
    validate_operation(&saved).map_err(|_| error::corruption("invalid project receipt"))?;
    if receipt_key(&saved.actor, &saved.key)? != key {
        return Err(error::corruption(
            "project receipt key differs from the accepted request",
        ));
    }
    Ok(saved)
}

fn validate_operation(request: &ProjectOperation) -> Result<(), PersistenceError> {
    let record = &request.project;
    identity(&record.id)?;
    if record.generation == 0
        || !native_paths::valid_root(&record.folder)
        || record.settings.allow_changes != record.folder.write
    {
        return Err(bounds(
            "project needs a pinned directory and matching write settings",
        ));
    }
    if let ProjectEnvironment::Process {
        capability,
        operation,
        generation,
    }
    | ProjectEnvironment::Podman {
        capability,
        operation,
        generation,
    } = &record.settings.environment
        && (*generation == 0
            || milkdrift_capability::CapabilityId::new(capability).is_err()
            || milkdrift_capability::OperationId::new(operation).is_err())
    {
        return Err(bounds(
            "project process requires a configured operation and generation",
        ));
    }
    if let ProjectEnvironment::Podman {
        capability,
        operation,
        generation,
    } = &record.settings.environment
    {
        worker_installation(capability, operation, *generation)?;
    }
    let result = serde_json::to_vec(&(record, &request.workflow))?;
    if request
        .canonical_request
        .len()
        .checked_add(result.len())
        .is_none_or(|size| size > MAX_PROJECT_OPERATION_BYTES)
    {
        return Err(bounds("canonical project request and result exceed 32 KiB"));
    }
    let value: serde_json::Value = serde_json::from_slice(&request.canonical_request)?;
    if serde_json::to_vec(&value)? != request.canonical_request {
        return Err(bounds("project request must be canonical JSON"));
    }
    Ok(())
}

pub(crate) fn worker_installation(
    capability: &str,
    operation: &str,
    generation: u64,
) -> Result<milkdrift_capability::managed::ManagedName, PersistenceError> {
    capability
        .strip_prefix("managed.")
        .and_then(|id| id.strip_suffix(".worker"))
        .filter(|_| generation != 0 && operation == "workspace.execute")
        .and_then(|name| milkdrift_capability::managed::ManagedName::new(name).ok())
        .ok_or_else(|| bounds("Podman project requires a managed workspace worker"))
}

fn receipt_key(actor: &ActorRef, key: &str) -> Result<String, PersistenceError> {
    identity(key)?;
    Ok(format!("{}:{actor}{key}", actor.as_str().len()))
}

fn identity(value: &str) -> Result<(), PersistenceError> {
    if value.is_empty()
        || value.len() > 512
        || matches!(value, "." | "..")
        || value.chars().any(char::is_control)
    {
        return Err(bounds(
            "project and request identities require 1–512 non-control bytes and cannot be dot segments",
        ));
    }
    Ok(())
}

fn bounds(reason: &str) -> PersistenceError {
    PersistenceError::Bounds {
        location: "project",
        reason: reason.into(),
    }
}

fn exhausted(message: &str) -> PersistenceError {
    PersistenceError::Storage {
        class: StorageFailureClass::ResourceExhausted,
        message: message.into(),
    }
}

// Only fresh association and workflow creation can increment a count. Check
// it against the durable links before allowing any removal after restart.
pub(crate) fn validate(
    read: &redb::ReadTransaction,
    physical: u64,
) -> Result<(), PersistenceError> {
    use std::collections::{BTreeMap, BTreeSet};

    let projects = read.open_table(PROJECTS).map_err(error::redb)?;
    let receipts = read.open_table(PROJECT_OPERATIONS).map_err(error::redb)?;
    let links = read.open_table(WORKFLOW_PROJECTS).map_err(error::redb)?;
    let workflows = read.open_table(TASK_HEADERS).map_err(error::redb)?;
    let count = receipts.len().map_err(error::redb)?;
    if count > MAX_PROJECT_OPERATIONS
        || projects.len().map_err(error::redb)? > count
        || links.len().map_err(error::redb)? > workflows.len().map_err(error::redb)?
    {
        return Err(error::corruption("project inventory exceeds its bounds"));
    }
    let mut heads = BTreeMap::new();
    let mut directories = BTreeSet::new();
    let mut requested = BTreeSet::new();
    let mut identities = BTreeSet::new();
    for row in projects.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let head = decode_head(key.value(), value.value())?;
        let record = head.record(&receipts)?;
        if !head.removed
            && (!directories.insert(record.folder.physical)
                || !requested.insert(record.folder.requested)
                || !identities.insert(record.folder.identity)
                || directories.len() as u64 > MAX_PROJECTS)
        {
            return Err(error::corruption(
                "duplicate directory or too many project registrations",
            ));
        }
        heads.insert(
            key.value().to_owned(),
            (head, record.generation, BTreeSet::new()),
        );
    }
    let mut groupings = 0u64;
    for row in links.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let link = decode_link(key.value(), value.value())?;
        if link.receipt.is_some() {
            groupings = groupings
                .checked_add(1)
                .ok_or_else(|| error::corruption("project grouping count overflow"))?;
        }
        let (head, _, _) = heads
            .get_mut(&link.project)
            .ok_or_else(|| error::corruption("workflow references absent project"))?;
        head.workflows = head
            .workflows
            .checked_sub(1)
            .ok_or_else(|| error::corruption("unexpected project association"))?;
        if workflows.get(key.value()).map_err(error::redb)?.is_none() {
            return Err(error::corruption("project refers to absent workflow"));
        }
    }
    for row in receipts.iter().map_err(error::redb)? {
        let (key, value) = row.map_err(error::redb)?;
        let saved = decode_operation(key.value(), value.value())?;
        if physical < 47
            && matches!(
                saved.project.settings.environment,
                ProjectEnvironment::Podman { .. }
            )
        {
            return Err(error::corruption(
                "unexpected historical Podman project registration",
            ));
        }
        let (head, latest, generations) = heads
            .get_mut(&saved.project.id)
            .ok_or_else(|| error::corruption("receipt refers to missing project history"))?;
        if saved.project.generation > *latest {
            return Err(error::corruption(
                "project receipt exceeds its registration generation",
            ));
        }
        if let Some(workflow) = &saved.workflow {
            if association(&links, workflow)?.is_none_or(|link| {
                link.project != saved.project.id || link.receipt.as_deref() != Some(key.value())
            }) {
                return Err(error::corruption(
                    "project receipt lost its workflow association",
                ));
            }
            groupings = groupings
                .checked_sub(1)
                .ok_or_else(|| error::corruption("unexpected project grouping receipt"))?;
            continue;
        }
        // Removal returns the last registration. Only attach and update
        // establish new generations.
        if head.removed && head.receipt == key.value() {
            continue;
        }
        if !generations.insert(saved.project.generation) {
            return Err(error::corruption("duplicate project generation"));
        }
    }
    if groupings != 0
        || heads.values().any(|(head, latest, generations)| {
            head.workflows != 0 || *latest != generations.len() as u64
        })
    {
        return Err(error::corruption("missing project association or receipt"));
    }
    Ok(())
}
