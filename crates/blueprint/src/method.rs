//! Resolve reusable instructions and wiring into ordinary future tasks.
//!
//! The caller supplies one consistent view of the local library. A nested call
//! exposes only its named outputs. Each use connects directly to their producers,
//! so waiting for a result has the same meaning as in a hand-authored task batch.
#![deny(clippy::arithmetic_side_effects)]

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

use serde::{Deserialize, Serialize};

use crate::{
    MAX_TASK_BATCH_ACTIONS, MAX_TASK_TEXT_BYTES, MAX_WORKFLOW_INPUTS, NewTask, TaskDefinition,
    TaskDefinitionError, TaskExecution, TaskId, TaskInputBinding, TaskInputValue, TaskTool,
    WorkflowLimits,
    task::{MAX_TASK_OUTPUTS, validate_name},
    validate_task_set,
};

const MAX_DEPTH: usize = 8;
const MAX_REFERENCES: usize = 256;
const MAX_BYTES: usize = 1_048_576;

/// A method's typed text parameters differ in when a value is needed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ParameterKind {
    /// The daemon requires a text value before activating this use.
    Text,
    /// A named workflow input can remain outstanding until a child needs it.
    LateText,
}

/// The child receives only explicitly named parameters from its caller.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodCall {
    /// A local name in the same scope as this method's tasks.
    pub alias: TaskId,
    /// Stable local library identity, resolved again at activation.
    pub method_id: String,
    /// Child parameter name to parent parameter name.
    pub bindings: BTreeMap<String, String>,
}

/// A public result name resolves to one ordinary task output.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodExport {
    /// Local task or call alias. Expansion replaces calls with qualified producer aliases.
    pub task: TaskId,
    /// Declared task output or a named export of that nested call.
    pub output: String,
}

/// Saved content, independent of the consumer's workflow and execution authority.
///
/// Local aliases reserve `:` for nested paths. For example, the `clock` call's
/// `read` task becomes `clock:read`. Outside that call a task requests a named
/// export of `clock` and declares its dependency predicate on `clock` itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodTemplate {
    /// A person-facing name that can change without invalidating references.
    pub name: String,
    /// A supplied input in a saved task names one of these parameters.
    pub parameters: BTreeMap<String, ParameterKind>,
    /// Named instruction fragments. Text alone never creates an evidence check.
    pub instructions: BTreeMap<String, String>,
    /// Ordinary tasks with request-local aliases and explicit dependency predicates.
    pub tasks: Vec<NewTask>,
    /// Fragments appended in order to the instructions of each named local task.
    pub apply_instructions: BTreeMap<TaskId, Vec<String>>,
    /// Nested procedures resolved in the same library snapshot.
    pub calls: Vec<MethodCall>,
    /// Public names for outputs of local tasks and nested calls.
    pub exports: BTreeMap<String, MethodExport>,
}

/// A complete prospective edit. Control still checks the current grant,
/// project choices, entry values and the workflow's remaining capacity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodExpansion {
    /// Qualified aliases in lexical order. The ordinary task owner allocates durable IDs.
    pub tasks: Vec<NewTask>,
    /// Wire downstream work to the real producer using the accepted alias map.
    pub exports: BTreeMap<String, MethodExport>,
    /// The exact content read for each distinct method in this use.
    pub sources: BTreeMap<String, MethodTemplate>,
    /// Digest of the parameter kinds and named output contracts at every call path.
    /// Editing the wording of an instruction leaves this unchanged.
    pub interface: String,
}

/// Check a proposed save using the candidate in place of its previous content.
/// The lookup must include the candidate itself and each referenced method.
///
/// # Errors
/// Refuses missing references, incompatible parameters, cycles, invalid task
/// contracts and expansions exceeding the same traversal limits as a use.
pub fn validate_template<'a>(
    id: &str,
    lookup: impl Fn(&str) -> Option<&'a MethodTemplate>,
) -> Result<(), TaskDefinitionError> {
    resolve(id, lookup, None).map(|_| ())
}

/// Resolve a use against one snapshot. Bind each parameter to inline text or
/// a required workflow input. Only the daemon can check whether a supplied
/// value exists and whether it is text at the required time.
///
/// The root counts toward depth eight and 256 visits. Each visit charges
/// its serialized source again, even if a sibling used the same method.
/// Bindings, sources, generated tasks and rewritten exports share 1 MiB.
/// A use must produce one ordinary batch of at most 32 tasks.
///
/// # Errors
/// Returns no partial batch if validation fails or any limit is exceeded.
pub fn expand<'a>(
    id: &str,
    lookup: impl Fn(&str) -> Option<&'a MethodTemplate>,
    bindings: &BTreeMap<String, TaskInputBinding>,
) -> Result<MethodExpansion, TaskDefinitionError> {
    resolve(id, lookup, Some(bindings))
}

fn invalid(message: impl Into<String>) -> TaskDefinitionError {
    TaskDefinitionError(message.into())
}

type Exports = BTreeMap<String, MethodExport>;
type Arguments<'a, 'b> = BTreeMap<&'a str, &'b TaskInputBinding>;

fn resolve<'a>(
    id: &str,
    lookup: impl Fn(&str) -> Option<&'a MethodTemplate>,
    bindings: Option<&BTreeMap<String, TaskInputBinding>>,
) -> Result<MethodExpansion, TaskDefinitionError> {
    let mut traversal = Traversal {
        lookup,
        sources: BTreeMap::new(),
        ancestors: BTreeSet::new(),
        visits_left: MAX_REFERENCES,
        tasks_left: MAX_TASK_BATCH_ACTIONS,
        bytes: Bytes(MAX_BYTES),
        definitions: BTreeMap::new(),
        contracts: BTreeMap::new(),
    };
    let root = traversal.enter(id)?;
    let placeholders;
    let bindings = if let Some(bindings) = bindings {
        traversal.bytes.charge(bindings)?;
        for name in bindings.keys() {
            validate_name(name)?;
        }
        bindings
    } else {
        // Saving checks every occurrence, including those in nested tasks.
        // Leave the actual workflow name and its text to the consumer.
        placeholders = root
            .parameters
            .keys()
            .map(|name| {
                (
                    name.clone(),
                    TaskInputBinding::Supplied {
                        name: name.clone(),
                        optional: false,
                    },
                )
            })
            .collect();
        &placeholders
    };
    check_parameters(root, bindings)?;
    let mut arguments = BTreeMap::new();
    for (name, binding) in bindings {
        match binding {
            TaskInputBinding::Inline {
                value: value @ TaskInputValue::Text { .. },
            } => value.validate()?,
            TaskInputBinding::Supplied {
                name,
                optional: false,
            } => validate_name(name)?,
            _ => {
                return Err(invalid(format!(
                    "bind parameter {name} to text or a required supplied input"
                )));
            }
        }
        arguments.insert(name.as_str(), binding);
    }
    let exports = traversal.visit(id, root, None, &arguments)?;
    if traversal.definitions.is_empty() {
        return Err(invalid("a method use must produce at least one task"));
    }
    validate_task_set(
        &traversal.definitions,
        &WorkflowLimits::default(),
        |_, _| None,
    )?;
    Ok(MethodExpansion {
        tasks: traversal
            .definitions
            .into_iter()
            .map(|(alias, definition)| NewTask { alias, definition })
            .collect(),
        exports,
        sources: traversal
            .sources
            .into_iter()
            .map(|(id, source)| (id, source.clone()))
            .collect(),
        interface: digest(&traversal.contracts)?,
    })
}

fn check_parameters<T>(
    source: &MethodTemplate,
    bindings: &BTreeMap<String, T>,
) -> Result<(), TaskDefinitionError> {
    if let Some(name) = source
        .parameters
        .keys()
        .find(|name| !bindings.contains_key(*name))
    {
        return Err(invalid(format!(
            "missing binding for parameter {name} in {}",
            source.name
        )));
    }
    if let Some(name) = bindings
        .keys()
        .find(|name| !source.parameters.contains_key(*name))
    {
        return Err(invalid(format!(
            "unknown parameter {name} in {}",
            source.name
        )));
    }
    Ok(())
}

fn digest(value: &impl Serialize) -> Result<String, TaskDefinitionError> {
    let mut hasher = blake3::Hasher::new();
    serde_json::to_writer(&mut hasher, value).map_err(|error| invalid(error.to_string()))?;
    Ok(format!("b3_{}", hasher.finalize()))
}

// Count encoded bytes as serde writes them. Building a full JSON buffer and
// inspecting its size afterwards could exceed the remaining allowance.
#[derive(Clone, Copy)]
struct Bytes(usize);

impl Bytes {
    fn charge(&mut self, value: &impl Serialize) -> Result<(), TaskDefinitionError> {
        serde_json::to_writer(self, value).map_err(|error| invalid(error.to_string()))
    }

    // Reserve room on a temporary counter before copying a task. A parameter
    // placeholder disappears in the copy, so charge only its replacement.
    // Traversal debits the complete rewritten task from the shared balance.
    fn reserve_task(&mut self, task: &NewTask) -> Result<(), TaskDefinitionError> {
        for binding in task.definition.inputs.values() {
            if matches!(binding, TaskInputBinding::Supplied { .. }) {
                let placeholder =
                    serde_json::to_vec(binding).map_err(|error| invalid(error.to_string()))?;
                self.0 = self
                    .0
                    .checked_add(placeholder.len())
                    .ok_or_else(|| invalid("method size overflow"))?;
            }
        }
        self.charge(task)
    }
}

impl io::Write for Bytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| io::Error::other("combined method content exceeds 1 MiB"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Traversal<'a, F> {
    lookup: F,
    sources: BTreeMap<String, &'a MethodTemplate>,
    ancestors: BTreeSet<String>,
    visits_left: usize,
    tasks_left: usize,
    bytes: Bytes,
    definitions: BTreeMap<TaskId, TaskDefinition>,
    contracts: BTreeMap<String, String>,
}

impl<'a, F: Fn(&str) -> Option<&'a MethodTemplate>> Traversal<'a, F> {
    fn enter(&mut self, id: &str) -> Result<&'a MethodTemplate, TaskDefinitionError> {
        if self.ancestors.len() >= MAX_DEPTH {
            return Err(invalid("nested methods exceed depth 8"));
        }
        self.visits_left = self
            .visits_left
            .checked_sub(1)
            .ok_or_else(|| invalid("method traversal exceeds 256 references"))?;
        if id.len() > 128 || TaskId::new(id).is_err() {
            return Err(invalid("invalid local method identity"));
        }
        if !self.ancestors.insert(id.to_owned()) {
            return Err(invalid(format!("method reference cycle through {id}")));
        }
        let source = if let Some(&known) = self.sources.get(id) {
            known
        } else {
            (self.lookup)(id).ok_or_else(|| invalid(format!("method {id} is unavailable")))?
        };
        if source.calls.len() > self.visits_left {
            return Err(invalid("method traversal exceeds 256 references"));
        }
        self.tasks_left = self
            .tasks_left
            .checked_sub(source.tasks.len())
            .ok_or_else(|| invalid("method expansion exceeds 32 tasks"))?;
        self.bytes.charge(source)?;
        self.sources.entry(id.to_owned()).or_insert(source);
        source.validate_names()?;
        Ok(source)
    }

    fn visit(
        &mut self,
        id: &str,
        source: &'a MethodTemplate,
        path: Option<&TaskId>,
        arguments: &Arguments<'_, '_>,
    ) -> Result<Exports, TaskDefinitionError> {
        let mut scope = Scope::new(source, path)?;
        for call in &source.calls {
            let child = self.enter(&call.method_id)?;
            check_parameters(child, &call.bindings)?;
            let mut forwarded = BTreeMap::new();
            for (name, parent) in &call.bindings {
                let binding = arguments.get(parent.as_str()).ok_or_else(|| {
                    invalid(format!(
                        "unknown parameter {parent} passed to {}",
                        call.alias
                    ))
                })?;
                if child.parameters.get(name) != source.parameters.get(parent) {
                    return Err(invalid(format!(
                        "parameter {name} in {} has a different kind from {parent}",
                        call.alias
                    )));
                }
                forwarded.insert(name.as_str(), *binding);
            }
            let alias = qualify(path, &call.alias)?;
            let exports = self.visit(&call.method_id, child, Some(&alias), &forwarded)?;
            scope.calls.insert(&call.alias, exports);
        }
        for task in &source.tasks {
            let alias = scope.task(&task.alias)?;
            let definition = scope.rewrite(source, task, arguments, self.bytes)?;
            let generated = NewTask { alias, definition };
            self.bytes.charge(&generated)?;
            self.definitions
                .insert(generated.alias, generated.definition);
        }
        let mut exports = BTreeMap::new();
        let mut contracts = BTreeMap::new();
        for (name, target) in &source.exports {
            let export = scope.output(&target.task, &target.output)?;
            let declaration = self
                .definitions
                .get(&export.task)
                .and_then(|task| task.outputs.get(&export.output))
                .ok_or_else(|| invalid(format!("export {name} requires a declared task output")))?;
            self.bytes.charge(&(name, &export))?;
            contracts.insert(name, declaration);
            exports.insert(name.clone(), export);
        }
        self.contracts.insert(
            path.map_or_else(String::new, ToString::to_string),
            digest(&(&source.parameters, contracts))?,
        );
        self.ancestors.remove(id);
        Ok(exports)
    }
}

impl MethodTemplate {
    fn validate_names(&self) -> Result<(), TaskDefinitionError> {
        if self.name.trim().is_empty() || self.name.len() > 256 {
            return Err(invalid(
                "method name must contain 1..=256 bytes of nonblank text",
            ));
        }
        if self.parameters.len() > MAX_WORKFLOW_INPUTS || self.exports.len() > MAX_TASK_OUTPUTS {
            return Err(invalid("method exceeds 256 parameters or 64 exports"));
        }
        for name in self.parameters.keys().chain(self.exports.keys()) {
            validate_name(name)?;
        }
        for (name, text) in &self.instructions {
            validate_name(name)?;
            if text.trim().is_empty() || text.len() > MAX_TASK_TEXT_BYTES {
                return Err(invalid(format!(
                    "instruction {name} is blank or exceeds 16 KiB"
                )));
            }
        }
        for call in &self.calls {
            for (child, parent) in &call.bindings {
                validate_name(child)?;
                validate_name(parent)?;
            }
        }
        for (task, names) in &self.apply_instructions {
            if !self.tasks.iter().any(|local| local.alias == *task) {
                return Err(invalid(format!(
                    "instruction target {task} must be a local task"
                )));
            }
            for name in names {
                validate_name(name)?;
            }
        }
        Ok(())
    }
}

fn qualify(path: Option<&TaskId>, alias: &TaskId) -> Result<TaskId, TaskDefinitionError> {
    match path {
        Some(path) => TaskId::new(format!("{path}:{alias}"))
            .map_err(|_| invalid("qualified method alias exceeds 128 bytes")),
        None => Ok(alias.clone()),
    }
}

struct Scope<'a> {
    tasks: BTreeMap<&'a TaskId, TaskId>,
    calls: BTreeMap<&'a TaskId, Exports>,
}

impl<'a> Scope<'a> {
    fn new(source: &'a MethodTemplate, path: Option<&TaskId>) -> Result<Self, TaskDefinitionError> {
        let mut aliases = BTreeSet::new();
        for alias in source
            .tasks
            .iter()
            .map(|task| &task.alias)
            .chain(source.calls.iter().map(|call| &call.alias))
        {
            if alias.as_str().contains(':') || !aliases.insert(alias) {
                return Err(invalid(
                    "local task and call aliases must be unique and cannot contain ':'",
                ));
            }
        }
        let tasks = source
            .tasks
            .iter()
            .map(|task| Ok((&task.alias, qualify(path, &task.alias)?)))
            .collect::<Result<_, TaskDefinitionError>>()?;
        Ok(Self {
            tasks,
            calls: BTreeMap::new(),
        })
    }

    fn task(&self, alias: &TaskId) -> Result<TaskId, TaskDefinitionError> {
        self.tasks.get(alias).cloned().ok_or_else(|| {
            invalid(format!(
                "{alias} must name a local task or be used with a named call export"
            ))
        })
    }

    fn output(&self, alias: &TaskId, output: &str) -> Result<MethodExport, TaskDefinitionError> {
        validate_name(output)?;
        if let Some(exports) = self.calls.get(alias) {
            return exports
                .get(output)
                .cloned()
                .ok_or_else(|| invalid(format!("call {alias} has no export {output}")));
        }
        Ok(MethodExport {
            task: self.task(alias)?,
            output: output.to_owned(),
        })
    }

    fn rewrite(
        &self,
        source: &MethodTemplate,
        task: &NewTask,
        arguments: &Arguments<'_, '_>,
        mut remaining: Bytes,
    ) -> Result<TaskDefinition, TaskDefinitionError> {
        let original = &task.definition;
        validate_authored(original)?;
        remaining.reserve_task(task)?;
        let mut definition = original.clone();
        if let Some(names) = source.apply_instructions.get(&task.alias) {
            for name in names {
                let text = source
                    .instructions
                    .get(name)
                    .ok_or_else(|| invalid(format!("unknown instruction {name}")))?;
                remaining.charge(text)?;
                if definition
                    .instructions
                    .len()
                    .checked_add(2)
                    .and_then(|bytes| bytes.checked_add(text.len()))
                    .is_none_or(|bytes| bytes > MAX_TASK_TEXT_BYTES)
                {
                    return Err(invalid("combined method instructions exceed 16 KiB"));
                }
                definition.instructions.push_str("\n\n");
                definition.instructions.push_str(text);
            }
        }

        // A call can export outputs from several real tasks. Preserve its
        // predicate on each selected producer, never on a fictitious group.
        let mut producers = BTreeMap::<TaskId, BTreeSet<TaskId>>::new();
        for binding in definition.inputs.values_mut() {
            match binding {
                TaskInputBinding::Supplied { name, optional } => {
                    if *optional {
                        return Err(invalid(format!(
                            "parameter {name} must be a required input"
                        )));
                    }
                    let value = *arguments.get(name.as_str()).ok_or_else(|| {
                        invalid(format!(
                            "task {} references undeclared parameter {name}",
                            task.alias
                        ))
                    })?;
                    remaining.charge(value)?;
                    *binding = value.clone();
                }
                TaskInputBinding::TaskOutput { task, output, .. } => {
                    let export = self.output(task, output)?;
                    producers
                        .entry(task.clone())
                        .or_default()
                        .insert(export.task.clone());
                    *task = export.task;
                    *output = export.output;
                }
                TaskInputBinding::SettledOutcome { task } => *task = self.task(task)?,
                TaskInputBinding::Inline { .. } => {}
            }
        }
        definition.dependencies.clear();
        definition.dependency_predicates.clear();
        for (dependency, predicate) in &original.dependency_predicates {
            if let Some(tasks) = producers.remove(dependency) {
                for task in tasks {
                    definition.dependencies.insert(task.clone());
                    definition.dependency_predicates.insert(task, *predicate);
                }
            } else {
                let task = self.task(dependency)?;
                definition.dependencies.insert(task.clone());
                definition.dependency_predicates.insert(task, *predicate);
            }
        }
        definition.validate_supplied_inputs(&BTreeMap::new())?;
        Ok(definition)
    }
}

fn validate_authored(definition: &TaskDefinition) -> Result<(), TaskDefinitionError> {
    if definition.corrective_of.is_some() || definition.execution.binding().is_some() {
        return Err(invalid(
            "method tasks cannot assert a previous correction or accepted project binding",
        ));
    }
    let project_tools = match &definition.execution {
        TaskExecution::Explicit { tools, .. } => tools.as_slice(),
        _ => &[],
    };
    if definition.capability.exact_capability().is_none()
        || definition.tools.iter().chain(project_tools).any(|tool| {
            matches!(tool, TaskTool::Process { capability } if capability.exact_capability().is_none())
        })
    {
        return Err(invalid("select an exact capability for each method task and process tool"));
    }
    if !definition.has_explicit_predicates() {
        return Err(invalid(
            "declare the outcome predicate for each method task dependency",
        ));
    }
    for binding in definition.inputs.values() {
        if matches!(
            binding,
            TaskInputBinding::Inline {
                value: TaskInputValue::Artifact { .. }
                    | TaskInputValue::TextFile {
                        source_artifact: Some(_),
                        ..
                    }
            }
        ) {
            return Err(invalid(
                "a saved method cannot carry an artifact or upload reference",
            ));
        }
    }
    definition.validate()
}
