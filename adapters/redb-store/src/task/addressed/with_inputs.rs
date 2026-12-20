//! Physical 26 keeps accepted bindings, including superseded values, at their
//! original addresses. A new cutover would lose the links to those commands.

use crate::{
    error,
    schema::TASK_INPUTS,
    task::{add, validate_input_row},
};
use milkdrift_persistence::PersistenceError;
use redb::{ReadTransaction, ReadableTable, ReadableTableMetadata};

#[cfg(test)]
mod tests;

pub(super) fn inventory(read: &ReadTransaction) -> Result<(u64, u64), PersistenceError> {
    let rows = read.open_table(TASK_INPUTS).map_err(error::redb)?;
    let mut history = 0;
    for row in rows.iter().map_err(error::redb)? {
        let (key, bytes) = row.map_err(error::redb)?;
        validate_input_row(read, key.value(), bytes.value())?;
        history = add(
            history,
            add(key.value().len() as u64, bytes.value().len() as u64)?,
        )?;
    }
    Ok((rows.len().map_err(error::redb)?, history))
}
