mod billing;

#[test]
fn slice_contract() {
    assert_eq!(billing::total(&[]), Some(0));
    assert_eq!(billing::total(&[(10, 3), (1, 6)]), Some(36));
}

#[test]
fn single_pass_source() {
    let lines = (1..=4).map(|p| (p, 2));
    assert_eq!(billing::sum_lines(lines), Some(20));
}

#[test]
fn checked_arithmetic() {
    let line = (u32::MAX, u32::MAX);
    assert_eq!(billing::sum_lines([line]), Some(18_446_744_065_119_617_025));
    assert_eq!(billing::sum_lines([line, line]), None);
    assert_eq!(billing::total(&[line, line]), None);
}
