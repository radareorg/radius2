use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn solve_timeout_applies_after_reset() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_radius2"))
        .args(["--solve", "--solver-timeout-ms", "0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let query = "(set-logic QF_BV) (check-sat)";
    writeln!(child.stdin.take().unwrap(), "{query} (reset) {query}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines: Vec<Value> = serde_json::Deserializer::from_slice(&output.stdout)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        lines,
        [json!({"status":"unknown"}), json!({"status":"unknown"})]
    );
}

#[test]
fn execution_reports_unknown_instead_of_an_empty_result() {
    let output = Command::new(env!("CARGO_BIN_EXE_radius2"))
        .args([
            "-p",
            "../tests/hello",
            "-a",
            "0x1149",
            "-b",
            "0x1163",
            "-j",
            "-P",
            "--solver-timeout-ms",
            "0",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"status":"unknown","reason":"solver_unknown"})
    );
}
