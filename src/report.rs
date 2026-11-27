//! Rendering of all user facing output.

use std::path::Path;

use crate::runner::FileOutcome;
use crate::stats::{Failure, Summary};

/// Renders a path with forward slashes so the output looks identical on
/// Windows and Linux.
pub fn display_rel(rel: &Path) -> String {
    let text = rel.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

/// Banner printed at the start of a normal run.
pub fn header_text(input: &Path, output: &Path, tool_name: &str) -> String {
    format!(
        "LuaJIT Batch Decompiler\n\
         =======================\n\
         \n\
         Input directory : {}\n\
         Output directory: {}\n\
         Decompiler       : {}\n\
         \n",
        input.display(),
        output.display(),
        tool_name
    )
}

/// Resolved decompiler path, printed in verbose mode.
pub fn decompiler_path_text(path: &Path) -> String {
    format!("Decompiler path: {}\n\n", path.display())
}

pub fn found_text(count: usize) -> String {
    format!("Found {count} Lua files.\n")
}

pub fn processing_text() -> &'static str {
    "Processing...\n"
}

pub fn warning_text(message: &str) -> String {
    format!("warning: {message}\n")
}

/// One progress line, plus command/details when verbose is enabled.
pub fn file_result_text(
    index: usize,
    total: usize,
    rel: &Path,
    outcome: &FileOutcome,
    verbose: bool,
) -> String {
    let mut text = format!(
        "[{index}/{total}] {:<8}{}",
        outcome.label(),
        display_rel(rel)
    );
    text.push('\n');
    if verbose {
        if let Some(command) = &outcome.command {
            text.push_str(&format!("          command: {command}\n"));
        }
        if let Some(detail) = &outcome.detail {
            for line in detail.lines() {
                text.push_str(&format!("          {line}\n"));
            }
        }
    }
    text
}

/// Final statistics block, the failure list and the closing line.
pub fn summary_text(summary: &Summary, failures: &[Failure], quiet: bool) -> String {
    let mut text = String::from("\n");
    text.push_str(&summary_block(summary));
    if !failures.is_empty() && !quiet {
        text.push_str("\nFailed files:\n");
        for failure in failures {
            text.push_str(&format!("  {}\n", display_rel(&failure.rel)));
            if let Some(detail) = &failure.detail {
                for line in detail.lines() {
                    text.push_str(&format!("    {line}\n"));
                }
            }
        }
    }
    if !quiet {
        text.push_str("\nCompleted.\n");
    }
    text
}

fn summary_block(summary: &Summary) -> String {
    format!(
        "=======================\n\
         Summary\n\
         =======================\n\
         Total   : {}\n\
         Success : {}\n\
         Copied  : {}\n\
         Failed  : {}\n\
         Skipped : {}\n",
        summary.total, summary.success, summary.copied, summary.failed, summary.skipped
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::stats::FileStatus;

    fn outcome(status: FileStatus) -> FileOutcome {
        FileOutcome {
            status,
            command: Some("tool in.lua -o out.lua -s".to_string()),
            detail: Some("decompiler exited with code 1\nstderr: boom".to_string()),
            copied: false,
        }
    }

    #[test]
    fn display_rel_uses_forward_slashes() {
        assert_eq!(display_rel(Path::new("a/b/c.lua")), "a/b/c.lua");
        assert_eq!(
            display_rel(&PathBuf::from("a").join("b").join("c.lua")),
            "a/b/c.lua"
        );
    }

    #[test]
    fn header_shows_configured_directories() {
        let text = header_text(
            Path::new(r".\assets"),
            Path::new(r".\decompiled"),
            "luajit-decompiler-v2",
        );
        assert!(text.starts_with("LuaJIT Batch Decompiler\n=======================\n"));
        assert!(text.contains("Input directory : .\\assets"));
        assert!(text.contains("Output directory: .\\decompiled"));
        assert!(text.contains("Decompiler       : luajit-decompiler-v2"));
    }

    #[test]
    fn progress_line_has_fixed_status_column() {
        let text = file_result_text(
            1,
            125,
            Path::new("legacy/app/Client.lua"),
            &outcome(FileStatus::Success),
            false,
        );
        assert_eq!(text, "[1/125] OK      legacy/app/Client.lua\n");

        let text = file_result_text(
            3,
            125,
            Path::new("a/Sales.lua"),
            &outcome(FileStatus::Failed),
            false,
        );
        assert_eq!(text, "[3/125] FAILED  a/Sales.lua\n");

        let text = file_result_text(
            4,
            125,
            Path::new("a/Rhythm.lua"),
            &outcome(FileStatus::Skipped),
            false,
        );
        assert_eq!(text, "[4/125] SKIPPED a/Rhythm.lua\n");
    }

    #[test]
    fn verbose_line_adds_command_and_details() {
        let text = file_result_text(
            3,
            10,
            Path::new("a/Sales.lua"),
            &outcome(FileStatus::Failed),
            true,
        );
        assert!(text.starts_with("[3/10] FAILED  a/Sales.lua\n"));
        assert!(text.contains("          command: tool in.lua -o out.lua -s\n"));
        assert!(text.contains("          decompiler exited with code 1\n"));
        assert!(text.contains("          stderr: boom\n"));
    }

    #[test]
    fn copied_files_use_their_own_label() {
        let mut outcome = outcome(FileStatus::Success);
        outcome.copied = true;
        outcome.command = None;
        let text = file_result_text(1, 2, Path::new("a/Util.lua"), &outcome, true);
        assert!(text.starts_with("[1/2] COPIED  a/Util.lua\n"), "{text}");
    }

    #[test]
    fn summary_counts_match_the_invariant() {
        let mut summary = Summary::default();
        summary.record(FileStatus::Success);
        summary.record(FileStatus::Failed);
        summary.record(FileStatus::Skipped);

        let text = summary_text(&summary, &[], false);
        assert!(text.contains("Total   : 3"));
        assert!(text.contains("Success : 1"));
        assert!(text.contains("Copied  : 0"));
        assert!(text.contains("Failed  : 1"));
        assert!(text.contains("Skipped : 1"));
        assert!(text.contains("Completed."));
        assert!(!text.contains("Failed files:"), "no failures, no list");
    }

    #[test]
    fn summary_lists_failures_with_reasons() {
        let mut summary = Summary::default();
        summary.record(FileStatus::Failed);
        let failures = vec![Failure {
            rel: PathBuf::from("legacy/fishing/Sales.lua"),
            detail: Some("decompiler exited with code 1\nstderr: bad magic".to_string()),
        }];

        let text = summary_text(&summary, &failures, false);
        assert!(text.contains("Failed files:\n"));
        assert!(text.contains("  legacy/fishing/Sales.lua\n"));
        assert!(text.contains("    decompiler exited with code 1\n"));
        assert!(text.contains("    stderr: bad magic\n"));
        assert!(text.ends_with("Completed.\n"));
    }

    #[test]
    fn quiet_summary_only_contains_statistics() {
        let mut summary = Summary::default();
        summary.record(FileStatus::Failed);
        let failures = vec![Failure {
            rel: PathBuf::from("a.lua"),
            detail: Some("reason".to_string()),
        }];

        let text = summary_text(&summary, &failures, true);
        assert!(text.contains("Total   : 1"));
        assert!(text.contains("Failed  : 1"));
        assert!(!text.contains("Failed files:"));
        assert!(!text.contains("Completed."));
        assert!(!text.contains("Processing..."));
    }
}
