/// The caller can continue an exhausted selection on a later turn.
/// A ready value can itself report absence at the guarded generation.
#[derive(Debug, PartialEq)]
pub enum SchedulingRead<T> {
    /// The complete lookup or a bounded page, possibly empty.
    Ready(T),
    /// The next row would exceed this turn's allowance.
    Exhausted,
}

/// Remaining selection work in one scheduler turn. Every lookup shares
/// this allowance, including attempts invalidated by a concurrent write.
#[derive(Debug)]
pub struct SchedulingBudget {
    rows: usize,
    bytes: u64,
}

impl SchedulingBudget {
    /// Start a turn with these row and encoded byte allowances.
    #[must_use]
    pub const fn new(rows: usize, bytes: u64) -> Self {
        Self { rows, bytes }
    }

    /// Remaining logical rows, including task lookups and input bindings.
    #[must_use]
    pub const fn rows(&self) -> usize {
        self.rows
    }

    /// Remaining bytes for decoding and restoring the selected records.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Charge before reading the selected content. Refusal leaves both
    /// allowances unchanged, including when a single row is too large.
    #[must_use]
    pub fn charge(&mut self, rows: usize, bytes: u64) -> bool {
        let (Some(rows), Some(bytes)) =
            (self.rows.checked_sub(rows), self.bytes.checked_sub(bytes))
        else {
            return false;
        };
        self.rows = rows;
        self.bytes = bytes;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::SchedulingBudget;

    #[test]
    fn exhausting_either_allowance_is_atomic() {
        let mut budget = SchedulingBudget::new(2, 1024);
        assert!(budget.charge(1, 983));
        assert!(!budget.charge(1, 42));
        assert!(!budget.charge(2, 1));
        assert!(!budget.charge(usize::MAX, u64::MAX));
        assert_eq!((budget.rows(), budget.bytes()), (1, 41));
        assert!(budget.charge(1, 41));
        assert_eq!((budget.rows(), budget.bytes()), (0, 0));
        assert!(!budget.charge(1, 0));
        assert!(!budget.charge(0, 1));
    }
}
