//! The pinned worker contract determines which project commands the model may request.
use milkdrift_capability::{BoundedJson, ContractError, SchemaContract, SchemaId};

const WORKER: &str = "milkdrift.managed.worker";
const TEMPORARY: u32 = 3;

/// Input contract for an installed managed worker. Only images approved for
/// temporary builds accept the optional command field. Other images retain
/// the same schema and descriptor identity as before.
///
/// # Errors
/// Returns the contract error if the fixed identity or schema is invalid.
pub fn worker_input_schema(temporary_builds: bool) -> Result<SchemaContract, ContractError> {
    SchemaContract::new(
        SchemaId::new(WORKER)?,
        if temporary_builds { TEMPORARY } else { 2 },
        BoundedJson::new(serde_json::json!({"type":"object"}))?,
    )
}

pub(crate) fn temporary_builds(input: &SchemaContract) -> bool {
    input.id().as_str() == WORKER && input.version() == TEMPORARY
}
