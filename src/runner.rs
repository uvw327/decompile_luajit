//! Turns scanned files into jobs and processes them one by one.
//!
//! Plain Lua source files are copied verbatim; only LuaJIT bytecode is handed
//! to the decompiler. The decompiler never writes to the final target: it
//! writes into a unique temporary directory next to it (`OUTPUT_FILE.tmp/`),
//! and the produced file is only renamed into place after a successful exit.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::decompiler::Decompiler;
use crate::detect::{self, FileKind};
use crate::scanner::SourceFile;
use crate::stats::FileStatus;

/// One file to decompile: source, mirrored destination and display path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileJob {
    /// Path relative to the input root (used for reporting).
    pub rel: PathBuf,
    /// Source file handed to the decompiler.
    pub src: PathBuf,
    /// Final destination of the decompiled file.
    pub dst: PathBuf,
}

/// Result of processing a single file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOutcome {
    pub status: FileStatus,
    /// Command line that was executed, if any (verbose logging).
    pub command: Option<String>,
    /// Failure reason, present for failed files; note for copied files.
    pub detail: Option<String>,
    /// True when the source was plain Lua text copied instead of decompiled.
    /// Copied files still count as [`FileStatus::Success`].
    pub copied: bool,
}

impl FileOutcome {
    fn skipped() -> Self {
        Self {
            status: FileStatus::Skipped,
            command: None,
            detail: None,
            copied: false,
        }
    }

    fn failed(command: Option<String>, detail: String) -> Self {
        Self {
            status: FileStatus::Failed,
            command,
            detail: Some(detail),
            copied: false,
        }
    }

    fn success(command: String) -> Self {
        Self {
            status: FileStatus::Success,
            command: Some(command),
            detail: None,
            copied: false,
        }
    }

    fn copied() -> Self {
        Self {
            status: FileStatus::Success,
            command: None,
            detail: Some(String::from(
                "copied Lua source text (not LuaJIT bytecode, decompiler not required)",
            )),
            copied: true,
        }
    }

    /// Status label shown in the progress line. Copied sources get their own
    /// label so the default output tells bytecode and source apart.
    pub fn label(&self) -> &'static str {
        if self.copied {
            "COPIED"
        } else {
            self.status.label()
        }
    }
}

/// Maps every scanned file onto its mirrored destination inside `output_root`.
pub fn build_jobs(files: &[SourceFile], output_root: &Path) -> Vec<FileJob> {
    files
        .iter()
        .map(|file| FileJob {
            rel: file.rel.clone(),
            src: file.path.clone(),
            dst: output_root.join(&file.rel),
        })
        .collect()
}

/// Unique temporary path next to `dst`, so the final rename stays on the
/// same file system: `Client.lua` -> `Client.lua.<pid>.tmp`.
///
/// The path is used as a *directory* that is handed to the decompiler with
/// `-o`, because `luajit-decompiler-v2` expects an output directory and
/// writes `<dir>/<input file name>` into it.
pub fn temp_path_for(dst: &Path, pid: u32) -> PathBuf {
    let mut name = dst
        .file_name()
        .map(OsStr::to_os_string)
        .unwrap_or_else(|| OsString::from("output"));
    name.push(format!(".{pid}.tmp"));
    dst.with_file_name(name)
}

/// Processes one file. Never aborts the batch: every problem becomes
/// [`FileStatus::Failed`] with a reason instead.
pub fn process_file(
    job: &FileJob,
    force: bool,
    pid: u32,
    decompiler: &dyn Decompiler,
) -> FileOutcome {
    if !force && job.dst.exists() {
        return FileOutcome::skipped();
    }

    // Classification happens before any output directory is created, so files
    // that cannot be read or classified never leave empty directories behind.
    match detect::detect(&job.src) {
        Ok(FileKind::LuaJitBytecode) => decompile_file(job, pid, decompiler),
        Ok(FileKind::LuaSource) => copy_file(job, pid),
        Ok(FileKind::UnknownBinary) => FileOutcome::failed(
            None,
            String::from(
                "not LuaJIT bytecode and not Lua source text (binary content detected); refusing to copy it",
            ),
        ),
        Err(err) => FileOutcome::failed(
            None,
            format!("failed to inspect source file {}: {err}", job.src.display()),
        ),
    }
}

/// Decompiles one bytecode file through a temporary directory and commits the
/// produced file. Directories created for a failed file are removed again.
fn decompile_file(job: &FileJob, pid: u32, decompiler: &dyn Decompiler) -> FileOutcome {
    let created = match create_parent_dirs(job) {
        Ok(created) => created,
        Err(outcome) => return outcome,
    };
    let outcome = run_decompiler(job, pid, decompiler);
    if outcome.status != FileStatus::Success {
        remove_created_dirs(&created);
    }
    outcome
}

fn run_decompiler(job: &FileJob, pid: u32, decompiler: &dyn Decompiler) -> FileOutcome {
    // The decompiler receives the temporary directory with `-o` and writes
    // `<temp>/<input file name>` into it.
    let temp = temp_path_for(&job.dst, pid);
    let command = decompiler.command_line(&job.src, &temp);

    if let Some(err) = remove_if_exists(&temp) {
        return FileOutcome::failed(
            Some(command),
            format!(
                "failed to remove stale temporary path {}: {err}",
                temp.display()
            ),
        );
    }
    if let Err(err) = fs::create_dir_all(&temp) {
        return FileOutcome::failed(
            Some(command),
            format!(
                "failed to create temporary directory {}: {err}",
                temp.display()
            ),
        );
    }

    match decompiler.decompile(&job.src, &temp) {
        Err(err) => fail_and_cleanup(&temp, Some(command), err.to_string()),
        Ok(_) => match produced_file(&temp, job) {
            Some(produced) => commit(job, &produced, &temp, Some(command)),
            None => fail_and_cleanup(
                &temp,
                Some(command),
                String::from("decompiler exited with code 0 but produced no output file"),
            ),
        },
    }
}

/// Copies a plain Lua source file to its mirrored destination.
///
/// The copy is written to a unique temporary file first, so an interrupted
/// copy never leaves a truncated file that looks like a successful result.
fn copy_file(job: &FileJob, pid: u32) -> FileOutcome {
    let created = match create_parent_dirs(job) {
        Ok(created) => created,
        Err(outcome) => return outcome,
    };
    let outcome = run_copy(job, pid);
    if outcome.status != FileStatus::Success {
        remove_created_dirs(&created);
    }
    outcome
}

fn run_copy(job: &FileJob, pid: u32) -> FileOutcome {
    let temp = temp_path_for(&job.dst, pid);
    if let Some(err) = remove_if_exists(&temp) {
        return FileOutcome::failed(
            None,
            format!(
                "failed to remove stale temporary path {}: {err}",
                temp.display()
            ),
        );
    }
    if let Err(err) = fs::copy(&job.src, &temp) {
        let _ = remove_if_exists(&temp);
        return FileOutcome::failed(
            None,
            format!(
                "failed to copy {} to {}: {err}",
                job.src.display(),
                temp.display()
            ),
        );
    }
    match commit(job, &temp, &temp, None) {
        outcome if outcome.status == FileStatus::Success => FileOutcome::copied(),
        outcome => outcome,
    }
}

/// Ensures the parent directory of the destination exists.
///
/// Returns the directories that had to be created, ordered from the topmost
/// to the deepest, so a failed file can remove exactly those again.
fn create_parent_dirs(job: &FileJob) -> Result<Vec<PathBuf>, FileOutcome> {
    let parent = job.dst.parent().unwrap_or_else(|| Path::new(""));
    let mut missing = Vec::new();
    let mut current = Some(parent);
    while let Some(dir) = current {
        if dir.as_os_str().is_empty() || dir.exists() {
            break;
        }
        missing.push(dir.to_path_buf());
        current = dir.parent();
    }
    if let Err(err) = fs::create_dir_all(parent) {
        return Err(FileOutcome::failed(
            None,
            format!(
                "failed to create output directory {}: {err}",
                parent.display()
            ),
        ));
    }
    missing.reverse();
    Ok(missing)
}

/// Removes the directories that were created for a failed file, deepest
/// first. Directories that are not empty (for example because a sibling was
/// processed successfully) stay in place.
fn remove_created_dirs(created: &[PathBuf]) {
    for dir in created.iter().rev() {
        let _ = fs::remove_dir(dir);
    }
}

/// The file the decompiler wrote into the temporary directory.
///
/// The decompiler derives the name from the input file; a single-file
/// fallback tolerates tools that normalise the name.
fn produced_file(temp: &Path, job: &FileJob) -> Option<PathBuf> {
    if let Some(name) = job.dst.file_name() {
        let expected = temp.join(name);
        if expected.is_file() {
            return Some(expected);
        }
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(temp)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    if entries.len() == 1 {
        entries.pop()
    } else {
        None
    }
}

/// Moves the produced file to its final location, replacing an existing
/// target (Windows `rename` fails when the destination exists), then removes
/// the temporary directory.
fn commit(job: &FileJob, produced: &Path, temp: &Path, command: Option<String>) -> FileOutcome {
    if job.dst.is_dir() {
        return fail_and_cleanup(
            temp,
            command,
            format!("output path is a directory: {}", job.dst.display()),
        );
    }
    if let Some(err) = remove_if_exists(&job.dst) {
        return fail_and_cleanup(
            temp,
            command,
            format!(
                "failed to overwrite existing output file {}: {err}",
                job.dst.display()
            ),
        );
    }
    if let Err(err) = fs::rename(produced, &job.dst) {
        return fail_and_cleanup(
            temp,
            command,
            format!("failed to commit output file {}: {err}", job.dst.display()),
        );
    }
    if let Some(err) = remove_if_exists(temp) {
        return FileOutcome::failed(
            command,
            format!(
                "output file {} was written, but the temporary directory {} could not be removed: {err}",
                job.dst.display(),
                temp.display()
            ),
        );
    }
    FileOutcome::success(command.unwrap_or_default())
}

/// Records a failure and removes the temporary path, reporting a cleanup
/// problem inside the failure reason when the removal itself fails.
fn fail_and_cleanup(temp: &Path, command: Option<String>, mut detail: String) -> FileOutcome {
    if let Some(err) = remove_if_exists(temp) {
        detail.push_str(&format!(
            "\ncleanup error: failed to remove temporary path {}: {err}",
            temp.display()
        ));
    }
    FileOutcome::failed(command, detail)
}

/// Removes `path` (a file or a whole directory tree) when it exists and
/// returns the error of a failed removal.
fn remove_if_exists(path: &Path) -> Option<io::Error> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => return Some(err),
    };
    let result = if metadata.file_type().is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    result.err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decompiler::{DecompileError, ProcessOutput};

    /// Behaviour of a fake decompiler.
    enum Behaviour {
        /// Exit 0 and create the output file.
        WriteOk,
        /// Exit 0 without creating any file.
        NoOutput,
        /// Exit non-zero with stderr text.
        Exit(i32, &'static str),
        /// The process cannot be started.
        StartError,
        /// Succeeds but writes a file with a custom name (fallback test).
        WriteOkNamed(&'static str),
    }

    struct FakeDecompiler {
        behaviour: Behaviour,
        calls: std::cell::Cell<usize>,
    }

    impl FakeDecompiler {
        fn new(behaviour: Behaviour) -> Self {
            Self {
                behaviour,
                calls: std::cell::Cell::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.get()
        }
    }

    impl Decompiler for FakeDecompiler {
        fn command_line(&self, input: &Path, output: &Path) -> String {
            format!("fake {} -> {}", input.display(), output.display())
        }

        fn decompile(&self, input: &Path, output: &Path) -> Result<ProcessOutput, DecompileError> {
            self.calls.set(self.calls.get() + 1);
            match self.behaviour {
                Behaviour::WriteOk => {
                    // mirrors the real tool: writes `<output dir>/<input name>`
                    assert!(
                        output.is_dir(),
                        "the decompiler must receive an existing temporary directory"
                    );
                    let target =
                        output.join(input.file_name().expect("input file must have a name"));
                    fs::write(target, format!("decompiled:{}", input.display()))
                        .map_err(DecompileError::Start)?;
                    Ok(ProcessOutput {
                        success: true,
                        code: Some(0),
                        stdout: String::new(),
                        stderr: String::new(),
                    })
                }
                Behaviour::WriteOkNamed(name) => {
                    fs::write(output.join(name), "renamed output")
                        .map_err(DecompileError::Start)?;
                    Ok(ProcessOutput {
                        success: true,
                        code: Some(0),
                        stdout: String::new(),
                        stderr: String::new(),
                    })
                }
                Behaviour::NoOutput => Ok(ProcessOutput {
                    success: true,
                    code: Some(0),
                    stdout: String::new(),
                    stderr: String::new(),
                }),
                Behaviour::Exit(code, stderr) => Err(DecompileError::Exit {
                    code: Some(code),
                    stdout: String::new(),
                    stderr: stderr.to_string(),
                }),
                Behaviour::StartError => Err(DecompileError::Start(std::io::Error::other(
                    "no such program",
                ))),
            }
        }
    }

    /// Builds a job and writes a LuaJIT bytecode source file for it.
    fn job(root: &Path, rel: &str) -> FileJob {
        let job = FileJob {
            rel: PathBuf::from(rel),
            src: root.join("src").join(rel),
            dst: root.join("out").join(rel),
        };
        write_source(&job.src, b"\x1bLJ\x02 bytecode");
        job
    }

    fn write_source(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn build_jobs_preserve_relative_structure() {
        let files = vec![
            SourceFile {
                path: PathBuf::from("in/a/One.lua"),
                rel: PathBuf::from("a/One.lua"),
            },
            SourceFile {
                path: PathBuf::from("in/b/Two.lua"),
                rel: PathBuf::from("b/Two.lua"),
            },
        ];
        let jobs = build_jobs(&files, Path::new("out"));
        assert_eq!(jobs[0].dst, Path::new("out").join("a/One.lua"));
        assert_eq!(jobs[1].dst, Path::new("out").join("b/Two.lua"));
        assert_eq!(jobs[0].src, PathBuf::from("in/a/One.lua"));
    }

    #[test]
    fn temp_path_stays_next_to_target_and_is_unique_per_pid() {
        let dst = Path::new("out").join("legacy").join("Client.lua");
        let temp = temp_path_for(&dst, 4242);
        assert_eq!(temp.parent(), dst.parent());
        assert_eq!(
            temp.file_name().unwrap().to_string_lossy(),
            "Client.lua.4242.tmp"
        );
        assert_ne!(temp_path_for(&dst, 4243), temp);
    }

    #[test]
    fn successful_file_is_committed_without_leftovers() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "legacy/Client.lua");
        let decompiler = FakeDecompiler::new(Behaviour::WriteOk);

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Success);
        assert!(outcome.detail.is_none());
        assert!(job.dst.is_file(), "final file must exist");
        assert_eq!(
            fs::read_to_string(&job.dst).unwrap(),
            format!("decompiled:{}", job.src.display())
        );
        assert_eq!(entries(job.dst.parent().unwrap()), vec!["Client.lua"]);
    }

    #[test]
    fn existing_output_is_skipped_without_force() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "Client.lua");
        fs::create_dir_all(job.dst.parent().unwrap()).unwrap();
        fs::write(&job.dst, "original").unwrap();
        let decompiler = FakeDecompiler::new(Behaviour::WriteOk);

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Skipped);
        assert_eq!(decompiler.calls(), 0, "decompiler must not run");
        assert_eq!(fs::read_to_string(&job.dst).unwrap(), "original");
    }

    #[test]
    fn force_overwrites_existing_output() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "Client.lua");
        fs::create_dir_all(job.dst.parent().unwrap()).unwrap();
        fs::write(&job.dst, "original").unwrap();
        let decompiler = FakeDecompiler::new(Behaviour::WriteOk);

        let outcome = process_file(&job, true, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Success);
        assert_eq!(decompiler.calls(), 1);
        assert!(
            fs::read_to_string(&job.dst)
                .unwrap()
                .starts_with("decompiled:")
        );
    }

    #[test]
    fn failed_file_leaves_no_output_and_no_temp() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "legacy/Sales.lua");
        let decompiler = FakeDecompiler::new(Behaviour::Exit(1, "bad bytecode\n"));

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        let detail = outcome.detail.unwrap();
        assert!(detail.contains("code 1"), "{detail}");
        assert!(detail.contains("stderr: bad bytecode"), "{detail}");
        assert!(
            !job.dst.exists(),
            "failed run must not create an official output"
        );
        assert!(
            !job.dst.parent().unwrap().exists(),
            "directories created for a failed file must be removed"
        );
    }

    #[test]
    fn failed_force_keeps_the_previous_output() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "Client.lua");
        fs::create_dir_all(job.dst.parent().unwrap()).unwrap();
        fs::write(&job.dst, "original").unwrap();
        let decompiler = FakeDecompiler::new(Behaviour::Exit(2, "boom"));

        let outcome = process_file(&job, true, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        assert_eq!(
            fs::read_to_string(&job.dst).unwrap(),
            "original",
            "the old output must survive a failed overwrite"
        );
        assert_eq!(entries(job.dst.parent().unwrap()), vec!["Client.lua"]);
    }

    #[test]
    fn exit_zero_without_output_file_is_a_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "Ghost.lua");
        let decompiler = FakeDecompiler::new(Behaviour::NoOutput);

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        assert!(outcome.detail.unwrap().contains("produced no output file"));
        assert!(!job.dst.exists());
    }

    #[test]
    fn start_error_is_a_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "Client.lua");
        let decompiler = FakeDecompiler::new(Behaviour::StartError);

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        assert!(
            outcome
                .detail
                .unwrap()
                .contains("failed to start decompiler")
        );
    }

    #[test]
    fn stale_temp_file_is_removed_before_running() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "Ghost.lua");
        let stale = temp_path_for(&job.dst, 111);
        fs::create_dir_all(stale.parent().unwrap()).unwrap();
        fs::write(&stale, "leftover").unwrap();

        let decompiler = FakeDecompiler::new(Behaviour::NoOutput);
        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        assert_eq!(
            entries(job.dst.parent().unwrap()).len(),
            0,
            "stale temporary file must not survive"
        );
    }

    #[test]
    fn stale_temp_directory_is_removed_before_running() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "Ghost.lua");
        let stale = temp_path_for(&job.dst, 111);
        fs::create_dir_all(&stale).unwrap();
        fs::write(stale.join("leftover.lua"), "leftover").unwrap();

        let decompiler = FakeDecompiler::new(Behaviour::WriteOk);
        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Success);
        assert_eq!(
            entries(job.dst.parent().unwrap()),
            vec!["Ghost.lua"],
            "stale temporary directory must not survive"
        );
        assert!(job.dst.is_file());
    }

    #[test]
    fn renamed_single_output_file_is_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "legacy/Client.lua");
        let decompiler = FakeDecompiler::new(Behaviour::WriteOkNamed("decompiled.lua"));

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Success);
        assert_eq!(
            fs::read_to_string(&job.dst).unwrap(),
            "renamed output",
            "the single file in the temporary directory is committed"
        );
        assert_eq!(entries(job.dst.parent().unwrap()), vec!["Client.lua"]);
    }

    #[test]
    fn uncreatable_output_directory_is_a_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "nested/Client.lua");
        // block the parent directory with a regular file
        fs::write(tmp.path().join("out"), "not a directory").unwrap();
        let decompiler = FakeDecompiler::new(Behaviour::WriteOk);

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        assert!(
            outcome
                .detail
                .unwrap()
                .contains("failed to create output directory")
        );
        assert_eq!(decompiler.calls(), 0);
    }

    #[test]
    fn plain_source_is_copied_without_running_the_decompiler() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "legacy/src/Util.lua");
        let source = b"-- plain lua\nlocal x = 1\n";
        write_source(&job.src, source);
        let decompiler = FakeDecompiler::new(Behaviour::Exit(1, "must not run"));

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Success);
        assert!(outcome.copied);
        assert_eq!(outcome.label(), "COPIED");
        assert_eq!(decompiler.calls(), 0, "source must not be decompiled");
        assert_eq!(fs::read(&job.dst).unwrap(), source);
        assert_eq!(entries(job.dst.parent().unwrap()), vec!["Util.lua"]);
    }

    #[test]
    fn copied_source_respects_skip_and_force() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "Util.lua");
        write_source(&job.src, b"new source");
        fs::create_dir_all(job.dst.parent().unwrap()).unwrap();
        fs::write(&job.dst, "old").unwrap();
        let decompiler = FakeDecompiler::new(Behaviour::StartError);

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Skipped);
        assert_eq!(fs::read_to_string(&job.dst).unwrap(), "old");

        let outcome = process_file(&job, true, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Success);
        assert!(outcome.copied);
        assert_eq!(fs::read_to_string(&job.dst).unwrap(), "new source");
        assert_eq!(decompiler.calls(), 0);
    }

    #[test]
    fn unknown_binary_is_a_failure_and_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "legacy/Bin.lua");
        // standard Lua 5.1 bytecode: neither LuaJIT bytecode nor source
        write_source(&job.src, b"\x1bLua\x51\x00\x01");
        let decompiler = FakeDecompiler::new(Behaviour::WriteOk);

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        assert!(outcome.detail.unwrap().contains("not LuaJIT bytecode"));
        assert_eq!(decompiler.calls(), 0);
        assert!(!job.dst.parent().unwrap().exists());
    }

    #[test]
    fn failed_file_removes_the_directories_it_created() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "legacy/deep/Sales.lua");
        let decompiler = FakeDecompiler::new(Behaviour::Exit(1, "boom"));

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        assert!(
            !job.dst.parent().unwrap().exists(),
            "empty directories created for a failed file must be pruned"
        );
    }

    #[test]
    fn failed_file_keeps_directories_that_already_existed() {
        let tmp = tempfile::tempdir().unwrap();
        let job = job(tmp.path(), "legacy/Sales.lua");
        fs::create_dir_all(job.dst.parent().unwrap()).unwrap();
        let decompiler = FakeDecompiler::new(Behaviour::Exit(1, "boom"));

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        assert!(
            job.dst.parent().unwrap().is_dir(),
            "pre-existing directories must stay"
        );
        assert!(entries(job.dst.parent().unwrap()).is_empty());
    }

    #[test]
    fn missing_source_is_a_failure_without_creating_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let job = FileJob {
            rel: PathBuf::from("Ghost.lua"),
            src: tmp.path().join("src/Ghost.lua"),
            dst: tmp.path().join("out/Ghost.lua"),
        };
        let decompiler = FakeDecompiler::new(Behaviour::WriteOk);

        let outcome = process_file(&job, false, 111, &decompiler);
        assert_eq!(outcome.status, FileStatus::Failed);
        assert!(
            outcome
                .detail
                .unwrap()
                .contains("failed to inspect source file")
        );
        assert!(!job.dst.parent().unwrap().exists());
    }
}
