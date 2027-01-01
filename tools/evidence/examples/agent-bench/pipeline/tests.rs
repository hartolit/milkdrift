mod parse;
mod report;

#[test]
fn rows_are_validated_in_file_order() {
    assert_eq!(
        parse::rows("a:-3\r\nb:2\n"),
        Some(vec![("a".to_string(), -3), ("b".to_string(), 2)])
    );
    for malformed in [":1", "a:no", "a:5:6", "a a:1", "a:", "Ω:1"] {
        assert_eq!(parse::rows(malformed), None, "{malformed}");
    }
}

#[test]
fn aggregate_and_sort() {
    assert_eq!(
        report::render("z:2\na:1\nz:-3\n\nA:0\n"),
        Some("A=0\na=1\nz=-1\n".to_string())
    );
    assert_eq!(report::render(""), Some(String::new()));
}

#[test]
fn reject_incomplete_reports() {
    assert_eq!(report::render("a:2\ncorrupt\n"), None);
    assert_eq!(report::render("w:9223372036854775807\nw:1\n"), None);
}
