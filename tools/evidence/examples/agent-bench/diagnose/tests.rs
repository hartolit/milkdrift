mod index;

const ENTRIES: &[(&str, &str)] = &[("  Red ", " Itch "), ("blue", "A"), ("BLUE", "B")];

#[test]
fn cached_id() {
    assert_eq!(index::find(ENTRIES, "red"), Some(" Itch "));
}

#[test]
fn pasted_id() {
    assert_eq!(index::find(ENTRIES, "  ReD\r\n"), Some(" Itch "));
}

#[test]
fn first_record() {
    assert_eq!(index::find(ENTRIES, "BLUE"), Some("A"));
    assert_eq!(index::find(ENTRIES, "absent"), None);
}
