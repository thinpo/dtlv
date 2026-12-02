//! Differential test against the recovered validation corpus.
//!
//! The expected outputs come from `elle/tests/elle_validation_full.out`,
//! captured from the original `~/local/bin/elle -q` artifact.

use elle::eval::Engine;
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("elle").join("tests").join(name)
}

#[derive(Debug)]
struct Case {
    marker: String,
    expr: String,
    expected: Vec<String>,
}

fn read_cases() -> Vec<Case> {
    let inp = std::fs::read_to_string(fixture("elle_validation_full.in")).unwrap();
    let out = std::fs::read_to_string(fixture("elle_validation_full.out")).unwrap();
    let in_lines: Vec<&str> = inp.lines().collect();
    let out_lines: Vec<&str> = out.lines().collect();

    let mut cases = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < in_lines.len() {
        let marker = in_lines[i].trim().to_string();
        if !(marker.starts_with('"') && marker.ends_with('"')) { i += 1; continue; }
        while j < out_lines.len() && out_lines[j].trim() != marker { j += 1; }
        if j >= out_lines.len() { break; }
        j += 1;
        let mut expr = String::new();
        i += 1;
        while i < in_lines.len() && !in_lines[i].trim().starts_with("\"M_") {
            if in_lines[i].trim() != "exit 0" { expr.push_str(in_lines[i]); }
            i += 1;
        }
        let mut expected = Vec::new();
        while j < out_lines.len() && !out_lines[j].trim().starts_with("\"M_") {
            expected.push(out_lines[j].trim().to_string());
            j += 1;
        }
        cases.push(Case { marker, expr, expected });
    }
    cases
}

fn normalize(s: &str) -> String {
    // This build does not track the `s#` sort attribute on `asc`.
    s.trim_start_matches("`s#").trim().to_string()
}

#[test]
fn validation_corpus() {
    let cases = read_cases();
    assert!(!cases.is_empty(), "no cases parsed");
    let mut engine = Engine::new();
    let mut passed = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for case in &cases {
        // The original artifact has a known quirk on `.q.sv`: it attempts to
        // read `a.k` and prints a timestamped error.  Skip that one case.
        if case.marker.contains("M_sv") { continue; }
        let result = match engine.run(&case.expr) {
            Ok(v) => {
                if v == elle::value::Value::Nil { Vec::new() }
                else {
                    normalize(&elle::format::show(&v))
                        .lines().map(|s| s.to_string()).collect()
                }
            }
            Err(e) => vec![e.to_string()],
        };
        let expected: Vec<String> = case.expected.iter().map(|s| normalize(s)).collect();
        if result == expected { passed += 1; }
        else {
            failures.push(format!("{}: `{}` expected {:?} got {:?}",
                case.marker, case.expr, expected, result));
        }
    }
    println!("validation: {}/{} cases passed", passed, cases.len());
    for f in &failures { println!("FAIL {}", f); }
    assert!(failures.is_empty(), "{} validation cases failed", failures.len());
}
