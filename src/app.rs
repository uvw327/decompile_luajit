//! Batch orchestration: locate tool, scan, process, report, exit code.

use std::io::Write as _;
use std::process;

use anyhow::{Result, anyhow};

use crate::cli::Cli;
use crate::decompiler::{ExternalDecompiler, SystemRunner};
use crate::locator;
use crate::report;
use crate::runner;
use crate::scanner;
use crate::stats::{Failure, FileStatus, Summary};

/// Fatal error shown when the decompiler cannot be located in `PATH`.
const MISSING_TOOL: &str = "luajit-decompiler-v2 was not found in PATH.\n\nPlease install luajit-decompiler-v2 and ensure it is available in PATH.";

/// Runs the whole batch and returns the process exit code:
/// `0` when every file succeeded or was skipped, `1` otherwise.
pub fn run(cli: &Cli) -> Result<i32> {
    // The external tool must be present before anything else happens.
    let tool = locator::find_decompiler().ok_or_else(|| anyhow!(MISSING_TOOL))?;
    let layout = scanner::resolve_layout(&cli.input_dir, &cli.output_dir)?;

    if !cli.quiet {
        print!(
            "{}",
            report::header_text(&layout.input_root, &layout.output_root, locator::TOOL_NAME)
        );
        if cli.verbose {
            print!("{}", report::decompiler_path_text(&tool));
        }
    }

    let scan = scanner::scan(&layout.input_root, layout.exclude_rel.as_deref());
    if !cli.quiet {
        print!("{}", report::found_text(scan.files.len()));
    }
    // Scan errors are reported separately from per-file decompile failures.
    for message in &scan.errors {
        eprint!("{}", report::warning_text(message));
    }

    let jobs = runner::build_jobs(&scan.files, &layout.output_root);
    if !cli.quiet {
        print!("{}", report::processing_text());
    }

    let decompiler = ExternalDecompiler::new(tool, SystemRunner);
    let pid = process::id();
    let mut summary = Summary::default();
    let mut failures: Vec<Failure> = Vec::new();
    let total = jobs.len();

    for (index, job) in jobs.iter().enumerate() {
        let outcome = runner::process_file(job, cli.force, pid, &decompiler);
        summary.record(outcome.status);
        if outcome.copied {
            summary.record_copied();
        }
        if outcome.status == FileStatus::Failed {
            failures.push(Failure {
                rel: job.rel.clone(),
                detail: outcome.detail.clone(),
            });
        }
        if !cli.quiet {
            print!(
                "{}",
                report::file_result_text(index + 1, total, &job.rel, &outcome, cli.verbose)
            );
            let _ = std::io::stdout().flush();
        }
    }

    print!("{}", report::summary_text(&summary, &failures, cli.quiet));

    let has_errors = summary.failed > 0 || !scan.errors.is_empty();
    Ok(if has_errors { 1 } else { 0 })
}
