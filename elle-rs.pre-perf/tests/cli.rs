//! CLI smoke tests (FR-CLI-01..07).

use std::io::Write;
use std::process::{Command, Stdio};

fn run(args: &[&str], input: &str) -> (String, String, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_elle"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn elle");
    child.stdin.as_mut().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    (String::from_utf8_lossy(&out.stdout).to_string(),
     String::from_utf8_lossy(&out.stderr).to_string(),
     out.status.code().unwrap_or(-1))
}

#[test]
fn quiet_expression_evaluation() {
    let (out, err, code) = run(&["-q"], "1+1\n2+3*4\nexit 0\n");
    assert_eq!(code, 0, "stderr={}", err);
    assert_eq!(out.lines().collect::<Vec<_>>(), vec!["2", "14"]);
}

#[test]
fn vector_arithmetic() {
    let (out, _, _) = run(&["-q"], "1 2 3 + 10 20 30\nexit 0\n");
    assert_eq!(out.trim(), "11 22 33");
}

#[test]
fn parse_and_eval() {
    let (out, _, _) = run(&["-q"], ".q.eval .q.parse \"1+2+3\"\nexit 0\n");
    assert_eq!(out.trim(), "6");
}

#[test]
fn missing_script_reports_error() {
    let (_, err, code) = run(&["-q", "no-such-script.q"], "");
    assert_eq!(code, 1);
    assert!(err.contains("No such file or directory"));
}

#[test]
fn port_conflict() {
    let (_, err, code) = run(&["-q", "-port", "5000", "-s"], "");
    assert_eq!(code, 1);
    assert!(err.contains("-port precludes -s -T"));
}
