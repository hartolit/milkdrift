mod intervals;
use intervals::overlaps;

#[test]
fn empty_and_backwards() {
    assert!(!overlaps((7, 7), (0, 10)));
    assert!(!overlaps((0, 10), (6, 4)));
}

#[test]
fn touching() {
    assert!(!overlaps((1, 3), (3, 5)));
    assert!(!overlaps((3, 5), (1, 3)));
}

#[test]
fn nested_and_inside() {
    assert!(overlaps((5, 6), (0, u32::MAX)));
    assert!(overlaps((5, 9), (8, 11)));
    assert!(overlaps((5, 9), (5, 9)));
}
