use std::process::Command;

#[test]
fn readme_matches_cli_help() {
    let output = Command::new(env!("CARGO_BIN_EXE_radius2"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    let help = help
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    let readme = include_str!("../README.md");
    let (before, section) = readme.split_once("### radius2 CLI tool").unwrap();
    let (intro, section) = section.split_once("```\n").unwrap();
    let (current, after) = section.split_once("\n```").unwrap();
    if std::env::var("UPDATE_RADIUS_HELP").as_deref() == Ok("1") {
        std::fs::write(
            "README.md",
            format!("{before}### radius2 CLI tool{intro}```\n{help}\n```{after}"),
        )
        .unwrap();
    } else {
        assert_eq!(
            current, help,
            "Refresh with UPDATE_RADIUS_HELP=1 cargo test -p radius2 --test cli_help"
        );
    }
}
