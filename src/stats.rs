//! Processing statuses and batch statistics.

use std::path::PathBuf;

/// Classification of a single file after processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    /// Decompiled successfully.
    Success,
    /// Any failure: directory creation, process start, exit code, missing
    /// output, final file commit.
    Failed,
    /// Skipped because the output already exists and `--force` was not given.
    Skipped,
}

impl FileStatus {
    /// Fixed-width label used in the per-file progress lines.
    pub fn label(self) -> &'static str {
        match self {
            FileStatus::Success => "OK",
            FileStatus::Failed => "FAILED",
            FileStatus::Skipped => "SKIPPED",
        }
    }
}

/// A failed file with its relative path and failure reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub rel: PathBuf,
    pub detail: Option<String>,
}

/// Aggregated counters of one batch run.
///
/// Invariant: `total == success + failed + skipped`.
/// `copied` is a subset of `success`: those files were plain Lua source and
/// were copied instead of decompiled.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub total: usize,
    pub success: usize,
    /// Of the successful files, those copied as plain source.
    pub copied: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl Summary {
    pub fn record(&mut self, status: FileStatus) {
        self.total += 1;
        match status {
            FileStatus::Success => self.success += 1,
            FileStatus::Failed => self.failed += 1,
            FileStatus::Skipped => self.skipped += 1,
        }
    }

    /// Counts one success that was a plain-source copy.
    pub fn record_copied(&mut self) {
        self.copied += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_fixed_width() {
        assert_eq!(FileStatus::Success.label(), "OK");
        assert_eq!(FileStatus::Failed.label(), "FAILED");
        assert_eq!(FileStatus::Skipped.label(), "SKIPPED");
        assert_eq!(FileStatus::Success.label().len(), 2);
        assert_eq!(FileStatus::Failed.label().len(), 6);
        assert_eq!(FileStatus::Skipped.label().len(), 7);
    }

    #[test]
    fn counts_every_status_and_keeps_total_invariant() {
        let mut summary = Summary::default();
        summary.record(FileStatus::Success);
        summary.record(FileStatus::Success);
        summary.record(FileStatus::Failed);
        summary.record(FileStatus::Skipped);
        summary.record(FileStatus::Failed);

        assert_eq!(summary.total, 5);
        assert_eq!(summary.success, 2);
        assert_eq!(summary.failed, 2);
        assert_eq!(summary.skipped, 1);
        assert_eq!(
            summary.total,
            summary.success + summary.failed + summary.skipped
        );
    }

    #[test]
    fn copied_successes_are_counted_separately() {
        let mut summary = Summary::default();
        summary.record(FileStatus::Success);
        summary.record_copied();
        summary.record(FileStatus::Success);
        summary.record(FileStatus::Failed);

        assert_eq!(summary.total, 3);
        assert_eq!(summary.success, 2);
        assert_eq!(summary.copied, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(
            summary.total,
            summary.success + summary.failed + summary.skipped
        );
        assert!(summary.copied <= summary.success);
    }

    #[test]
    fn empty_summary_is_all_zero() {
        let summary = Summary::default();
        assert_eq!(summary.total, 0);
        assert_eq!(summary.success + summary.failed + summary.skipped, 0);
    }
}
