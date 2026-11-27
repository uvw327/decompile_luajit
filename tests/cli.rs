//! CLI level checks: help, version, argument conflicts, missing tool.

use std::path::PathBuf;
use std::process::{Command, Output};

use tempfile::TempDir;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_decompile_luajit")
}

fn run(args: &[&str], path: Option<PathBuf>) -> Output {
    let mut command = Command::new(binary());
    command.args(args);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    command.output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn help_works_without_directories() {
    let output = run(&["--help"], None);
    assert!(output.status.success(), "--help must exit with 0");
    let text = stdout(&output);
    assert!(text.contains("Usage: decompile_luajit"), "{text}");
    assert!(text.contains("<INPUT_DIR>"), "{text}");
    assert!(text.contains("<OUTPUT_DIR>"), "{text}");
    assert!(text.contains("--force"), "{text}");
    assert!(text.contains("--verbose"), "{text}");
    assert!(text.contains("--quiet"), "{text}");
    assert!(text.contains("-V, --version"), "{text}");
}

#[test]
fn short_help_works() {
    let output = run(&["-h"], None);
    assert!(output.status.success());
    assert!(stdout(&output).contains("Usage: decompile_luajit"));
}

#[test]
fn version_works() {
    let output = run(&["--version"], None);
    assert!(output.status.success(), "--version must exit with 0");
    assert_eq!(
        stdout(&output).trim(),
        format!("decompile_luajit {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn short_version_works() {
    let output = run(&["-V"], None);
    assert!(output.status.success());
    assert!(stdout(&output).starts_with("decompile_luajit "));
}

#[test]
fn quiet_and_verbose_conflict() {
    let tmp = TempDir::new().unwrap();
    let input = tmp.path().join("in");
    let output_dir = tmp.path().join("out");
    let output = run(
        &[
            "--quiet",
            "--verbose",
            input.to_str().unwrap(),
            output_dir.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(output.status.code(), Some(2), "clap usage error expected");
    assert!(
        stderr(&output).contains("cannot be used with"),
        "{:?}",
        output.stderr
    );
}

#[test]
fn missing_directories_are_usage_errors() {
    let output = run(&[], None);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("required"));
}

#[test]
fn missing_decompiler_reports_clear_error() {
    let tmp = TempDir::new().unwrap();
    // an empty directory as PATH guarantees the tool is not found
    let empty = tmp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let input = tmp.path().join("in");
    let output_dir = tmp.path().join("out");

    let output = run(
        &[input.to_str().unwrap(), output_dir.to_str().unwrap()],
        Some(empty),
    );

    assert_eq!(
        output.status.code(),
        Some(1),
        "missing tool must be a fatal error"
    );
    let err = stderr(&output);
    assert!(
        err.contains("Error: luajit-decompiler-v2 was not found in PATH."),
        "{err}"
    );
    assert!(
        err.contains("Please install luajit-decompiler-v2 and ensure it is available in PATH."),
        "{err}"
    );
    assert!(
        !input.exists() || input.read_dir().unwrap().next().is_none(),
        "nothing must be created before the tool check succeeds"
    );
}
