use std::{
    io::Write,
    process::{Command, Stdio},
};
fn run(args: &[&str], input: &str, expected: Option<&str>) {
    let mut child = Command::new("./nightwatch")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    if let Some(text) = expected {
        assert!(result.status.success());
        assert!(result.stderr.is_empty());
        assert_eq!(String::from_utf8_lossy(&result.stdout), text);
    } else {
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
        assert!(!result.stderr.is_empty());
    }
}
const NIGHT: &str = include_str!("tonight.csv");
#[test]
fn no_gap() {
    run(&[], NIGHT, Some("score 27\nB C D\n"));
}
#[test]
fn gap() {
    run(&["5"], NIGHT, Some("score 25\nA D\n"));
}
#[test]
fn none() {
    run(&["0"], "# weather\n", Some("score 0\n\n"));
}
#[test]
fn rejects_bad_args() {
    for arg in ["oops", "-1", "1441"] {
        run(&[arg], "", None);
    }
    run(&["0", "1"], "", None);
}
#[test]
fn rejects_bad_input() {
    run(&[], "a,0,5,8\na,6,9,10", None);
}
#[test]
fn ties() {
    run(
        &[],
        "L,60,80,7\nV,10,60,8\nX,10,80,15",
        Some("score 15\nX\n"),
    );
}
