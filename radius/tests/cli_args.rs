use std::process::{Command, Output, Stdio};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_radius2"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn help_and_version_need_no_target() {
    let short = run(&["-h"]);
    assert!(short.status.success());
    assert_eq!(short.stdout, run(&["--help"]).stdout);
    let version = run(&["--version"]);
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        concat!("radius2 ", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn invalid_arguments_fail_before_launch() {
    for args in [
        &[][..],
        &["--unknown"],
        &["--path"],
        &["--solve", "-p", "missing"],
        &["--solve", "-j", "--json"],
        &["--solve", "--solver-timeout-ms=bad"],
        &["--solve", "-s", "foo", "-j"],
        &["--solve", "-S", "rax", "0"],
        &["--solve", "-s", "foo", "8", "-s", "bar"],
        &["--solve", "--", "extra"],
    ] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty());
        assert!(out.stderr.starts_with(b"error:"));
    }
}

#[test]
fn attached_values_and_grouped_flags_run_the_same_fixture() {
    let out = run(&["-j12", "-p../tests/hello", "--address=0x1149", "-b0x1163"]);
    assert!(out.status.success(), "{:?}", out);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["stdout"], "hello\n\n");
    assert_eq!(json["stderr"], "");
}

#[test]
fn invalid_solver_inputs_return_errors_before_native_construction() {
    for args in [
        &["-s", "x", "0"][..],
        &["-s", "x", "8", "-s", "x", "8"],
        &["-S", "rax", "A", "3"],
    ] {
        let out = run(&[&["-p../tests/hello"][..], args].concat());
        assert_eq!(out.status.code(), Some(1), "{args:?}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("radius2: "),
            "{:?}",
            out
        );
    }
}
