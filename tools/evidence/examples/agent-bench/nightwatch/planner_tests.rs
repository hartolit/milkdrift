mod planner;
mod types;
use planner::plan;
use types::Slot;
fn slot(id: &str, start: u32, end: u32, score: u32) -> Slot {
    Slot {
        id: id.into(),
        start,
        end,
        score,
    }
}
fn check(slots: &[Slot], gap: u32, score: u64, ids: &[&str]) {
    let before = slots.to_vec();
    let result = plan(slots, gap);
    assert_eq!(result.0, score);
    assert_eq!(result.1, ids);
    assert_eq!(before, slots);
}
#[test]
fn empty() {
    check(&[], 0, 0, &[]);
}
#[test]
fn beats_greedy() {
    check(
        &[
            slot("C", 50, 90, 6),
            slot("A", 0, 100, 10),
            slot("B", 5, 50, 6),
        ],
        0,
        12,
        &["B", "C"],
    );
}
#[test]
fn calibration() {
    let slots = [
        slot("Q", 10, 40, 7),
        slot("S", 45, 70, 6),
        slot("A", 50, 60, 4),
    ];
    check(&slots, 5, 13, &["Q", "S"]);
    check(&slots, 6, 11, &["Q", "A"]);
    check(&slots, 31, 7, &["Q"]);
}
#[test]
fn fewer_pointings() {
    check(
        &[
            slot("Z", 0, 60, 8),
            slot("A", 0, 30, 4),
            slot("B", 30, 60, 4),
        ],
        0,
        8,
        &["Z"],
    );
}
#[test]
fn break_ties_by_full_sequence() {
    check(
        &[
            slot("X", 0, 10, 3),
            slot("C", 11, 15, 4),
            slot("B", 11, 20, 4),
        ],
        0,
        7,
        &["X", "B"],
    );
}
#[test]
fn late_id_matters_less() {
    check(
        &[
            slot("Z", 0, 2, 2),
            slot("A", 3, 6, 2),
            slot("M", 0, 4, 3),
            slot("Y", 5, 6, 1),
        ],
        0,
        4,
        &["M", "Y"],
    );
}
#[test]
fn large_scores() {
    check(
        &[slot("A", 0, 1, u32::MAX), slot("Z", 1, 2, 7)],
        0,
        4294967302,
        &["A", "Z"],
    );
}
