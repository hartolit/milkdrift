mod reader;
mod types;
use reader::parse;
use types::Slot;
#[test]
fn trims_fields_and_preserves_input_order() {
    let result = parse("  # comment\n\n  v2 , 550, 1440, 5 \r\nA,0,20,1\n").unwrap();
    assert_eq!(
        result,
        vec![
            Slot {
                id: "v2".into(),
                start: 550,
                end: 1440,
                score: 5
            },
            Slot {
                id: "A".into(),
                start: 0,
                end: 20,
                score: 1
            }
        ]
    );
}
#[test]
fn allows_empty() {
    assert!(parse("  # none\n ").unwrap().is_empty());
}
#[test]
fn validates_columns() {
    for s in [
        "a,1,2,4,0",
        "a,1,3",
        ",1,2,3",
        "a,1,,3",
        "bad x,1,2,3",
        "a,0,3,-4",
        "T,2,3,4294967296",
    ] {
        assert!(parse(s).is_err(), "{s}");
    }
}
#[test]
fn rejects_impossible_slots() {
    for s in ["a,0,0,3", "a,3,2,3", "a,0,1441,2", "a,0,1440,0"] {
        assert!(parse(s).is_err(), "{s}");
    }
}
#[test]
fn duplicate_ids_are_case_sensitive() {
    assert!(parse("a,1,2,1\n a ,2,4,5").is_err());
    assert!(parse("a,1,2,1\nA,2,4,5").is_ok());
}
