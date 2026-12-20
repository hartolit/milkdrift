//! Protect work already admitted when the operator reduces a ceiling.
//! A new command has to fit each allowance it would increase. Releasing
//! one kind of pressure never buys room in another.

use crate::PersistenceError;
use serde::{Deserialize, Serialize};

/// Space for current work across workflow generations. The same dimensions
/// describe one workflow's claim, total usage and the operator's ceilings.
/// The default is an empty claim. Use [Self::DEFAULT_LIMITS] for a new host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowLoad {
    /// Live tasks, pending response sources and workflow waits.
    pub rows: u64,
    /// Dependencies and correction links, including satisfied edges.
    pub edges: u64,
    /// Predicate, binding, publication, review and outstanding obligation slots.
    pub checks: u64,
    /// Future or unsettled executions, including pending releases in store totals.
    pub reservations: u64,
    /// Conservative space for active definitions, execution and control records.
    /// Retained history and exact receipt limits still apply independently.
    pub bytes: u64,
}

impl WorkflowLoad {
    /// Starting aggregate limits. A workflow also has its own live task ceiling.
    pub const DEFAULT_LIMITS: Self = Self {
        rows: 65_536,
        edges: 1_048_576,
        checks: 2_097_152,
        reservations: 65_536,
        bytes: 32 * 1024 * 1024 * 1024,
    };

    /// A terminal attempt can still need its frozen dispatch for executor cleanup.
    pub const RELEASE_BYTES: u64 = 131_072;

    const MAXIMUM: Self = Self {
        rows: 1 << 20,
        edges: 1 << 28,
        checks: 1 << 30,
        reservations: 1 << 20,
        bytes: 1 << 40,
    };

    fn dimensions(self) -> [(&'static str, u64); 5] {
        [
            ("workflow.active.rows", self.rows),
            ("workflow.active.edges", self.edges),
            ("workflow.active.checks", self.checks),
            ("workflow.active.reservations", self.reservations),
            ("workflow.active.bytes", self.bytes),
        ]
    }

    /// Check an operator's ceilings before opening the store.
    ///
    /// # Errors
    /// Refuses a zero or excessive ceiling, naming the affected dimension.
    pub fn validate_limits(self) -> Result<(), PersistenceError> {
        for ((location, value), (_, maximum)) in self
            .dimensions()
            .into_iter()
            .zip(Self::MAXIMUM.dimensions())
        {
            if !(1..=maximum).contains(&value) {
                return Err(PersistenceError::Bounds {
                    location,
                    reason: format!("configured limit must be between 1 and {maximum}"),
                });
            }
        }
        Ok(())
    }

    /// Check a proposed aggregate against the previous charges. Pass an
    /// empty previous claim to check the whole inventory during adoption.
    ///
    /// # Errors
    /// Refuses growth above any ceiling, including when a different charge falls.
    pub fn require_room(self, prior: Self, limits: Self) -> Result<(), PersistenceError> {
        limits.validate_limits()?;
        for (((location, next), (_, previous)), (_, limit)) in self
            .dimensions()
            .into_iter()
            .zip(prior.dimensions())
            .zip(limits.dimensions())
        {
            if next > limit && next > previous {
                return Err(PersistenceError::Bounds {
                    location,
                    reason: format!(
                        "active work would exceed the limit of {limit}. Narrow the change or wait for outstanding work to settle"
                    ),
                });
            }
        }
        Ok(())
    }

    /// Combine disjoint charges, returning `None` if any counter overflows.
    #[must_use]
    pub fn checked_add(self, other: Self) -> Option<Self> {
        Some(Self {
            rows: self.rows.checked_add(other.rows)?,
            edges: self.edges.checked_add(other.edges)?,
            checks: self.checks.checked_add(other.checks)?,
            reservations: self.reservations.checked_add(other.reservations)?,
            bytes: self.bytes.checked_add(other.bytes)?,
        })
    }

    /// Release a previous charge, returning `None` if it was never fully covered.
    #[must_use]
    pub fn checked_sub(self, other: Self) -> Option<Self> {
        Some(Self {
            rows: self.rows.checked_sub(other.rows)?,
            edges: self.edges.checked_sub(other.edges)?,
            checks: self.checks.checked_sub(other.checks)?,
            reservations: self.reservations.checked_sub(other.reservations)?,
            bytes: self.bytes.checked_sub(other.bytes)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{PersistenceError, WorkflowLoad};

    #[test]
    fn falling_bytes_do_not_make_extra_edges_fit() -> Result<(), PersistenceError> {
        let limits = WorkflowLoad::DEFAULT_LIMITS;
        let prior = WorkflowLoad {
            bytes: u64::MAX,
            ..limits
        };
        let next = WorkflowLoad {
            edges: limits.edges + 1,
            bytes: 0,
            ..limits
        };
        assert!(matches!(
            next.require_room(prior, limits),
            Err(PersistenceError::Bounds {
                location: "workflow.active.edges",
                ..
            })
        ));
        prior.require_room(prior, limits)?;
        limits.require_room(prior, limits)?;
        assert!(prior.checked_add(limits).is_none());
        assert!(prior.checked_sub(next).is_none());
        assert_eq!(prior.checked_sub(prior), Some(WorkflowLoad::default()));
        Ok(())
    }

    #[test]
    fn ceilings_are_finite_and_complete() -> Result<(), PersistenceError> {
        WorkflowLoad::DEFAULT_LIMITS.validate_limits()?;
        WorkflowLoad::MAXIMUM.validate_limits()?;
        for invalid in [0, u64::MAX] {
            let limits = WorkflowLoad {
                reservations: invalid,
                ..WorkflowLoad::DEFAULT_LIMITS
            };
            assert!(matches!(
                limits.validate_limits(),
                Err(PersistenceError::Bounds {
                    location: "workflow.active.reservations",
                    ..
                })
            ));
        }
        Ok(())
    }
}
