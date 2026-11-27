//! Encapsulation of the external `luajit-decompiler-v2` process call.
//!
//! The process invocation is hidden behind the [`ProcessRunner`] and
//! [`Decompiler`] traits so unit tests never need the real decompiler.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Captured result of an external process invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Abstraction over running an external program.
pub trait ProcessRunner {
    fn run(&self, program: &Path, args: &[OsString]) -> io::Result<ProcessOutput>;
}

/// Real process runner built on `std::process::Command`.
///
/// Arguments are passed as a list, never through a shell, so paths containing
/// spaces or other special characters stay intact.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRunner;

impl ProcessRunner for SystemRunner {
    fn run(&self, program: &Path, args: &[OsString]) -> io::Result<ProcessOutput> {
        let output = Command::new(program).args(args).output()?;
        Ok(ProcessOutput {
            success: output.status.success(),
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Errors produced while decompiling a single file.
#[derive(Debug)]
pub enum DecompileError {
    /// The decompiler process could not be started at all.
    Start(io::Error),
    /// The decompiler ran but exited with a non-zero status.
    Exit {
        code: Option<i32>,
        stdout: String,
        stderr: String,
    },
}

impl std::fmt::Display for DecompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecompileError::Start(err) => write!(f, "failed to start decompiler: {err}"),
            DecompileError::Exit {
                code,
                stdout,
                stderr,
            } => {
                let headline = match code {
                    Some(code) => format!("decompiler exited with code {code}"),
                    None => String::from("decompiler terminated by signal"),
                };
                write!(f, "{headline}")?;
                let stderr = stderr.trim();
                if !stderr.is_empty() {
                    write!(f, "\nstderr: {stderr}")?;
                } else {
                    // some decompilers only report problems on stdout
                    let stdout = stdout.trim();
                    if !stdout.is_empty() {
                        write!(f, "\nstdout: {stdout}")?;
                    }
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for DecompileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DecompileError::Start(err) => Some(err),
            DecompileError::Exit { .. } => None,
        }
    }
}

/// A decompiler that turns `input` into `output`.
pub trait Decompiler {
    /// Human readable command line, used for verbose logging.
    fn command_line(&self, input: &Path, output: &Path) -> String;
    /// Runs the decompiler for `input`, writing the result into `output`.
    ///
    /// For the real tool `output` is the temporary output directory handed
    /// over with `-o`. Returns `Ok` only when the process exits with status 0.
    fn decompile(&self, input: &Path, output: &Path) -> Result<ProcessOutput, DecompileError>;
}

/// The real decompiler: `luajit-decompiler-v2 INPUT -o OUTPUT_DIR -s`.
///
/// `luajit-decompiler-v2` treats `-o` as an output *directory* and writes
/// `<dir>/<input file name>` into it, so `output` must be an existing
/// directory (the temporary directory managed by the runner).
pub struct ExternalDecompiler<R: ProcessRunner> {
    program: PathBuf,
    runner: R,
}

impl<R: ProcessRunner> ExternalDecompiler<R> {
    pub fn new(program: PathBuf, runner: R) -> Self {
        Self { program, runner }
    }

    /// Arguments exactly as required by the decompiler contract:
    /// `INPUT_FILE -o OUTPUT_DIR -s`.
    pub fn build_args(input: &Path, output: &Path) -> Vec<OsString> {
        vec![
            input.as_os_str().to_os_string(),
            OsString::from("-o"),
            output.as_os_str().to_os_string(),
            OsString::from("-s"),
        ]
    }
}

impl<R: ProcessRunner> Decompiler for ExternalDecompiler<R> {
    fn command_line(&self, input: &Path, output: &Path) -> String {
        let mut parts = vec![quote_arg(self.program.as_os_str())];
        parts.extend(
            Self::build_args(input, output)
                .iter()
                .map(|arg| quote_arg(arg)),
        );
        parts.join(" ")
    }

    fn decompile(&self, input: &Path, output: &Path) -> Result<ProcessOutput, DecompileError> {
        let args = Self::build_args(input, output);
        let result = self
            .runner
            .run(&self.program, &args)
            .map_err(DecompileError::Start)?;
        if !result.success {
            return Err(DecompileError::Exit {
                code: result.code,
                stdout: result.stdout,
                stderr: result.stderr,
            });
        }
        Ok(result)
    }
}

/// Quotes an argument for display purposes only.
fn quote_arg(arg: &OsStr) -> String {
    let text = arg.to_string_lossy();
    if text.contains(' ') || text.contains('\t') || text.contains('"') {
        format!("\"{}\"", text.replace('"', "\\\""))
    } else {
        text.into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;
    use std::ffi::OsString as Args;

    /// Reads the path that follows `-o`.
    fn output_from_args(args: &[OsString]) -> PathBuf {
        let index = args
            .iter()
            .position(|arg| arg == "-o")
            .expect("missing -o argument");
        PathBuf::from(&args[index + 1])
    }

    /// A runner that "succeeds" and creates the output file.
    struct WriteRunner;

    impl ProcessRunner for WriteRunner {
        fn run(&self, program: &Path, args: &[OsString]) -> io::Result<ProcessOutput> {
            fs_write(&output_from_args(args), program)?;
            Ok(ProcessOutput {
                success: true,
                code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    /// A runner that reports a non-zero exit status.
    struct FailRunner {
        code: i32,
        stderr: &'static str,
    }

    impl ProcessRunner for FailRunner {
        fn run(&self, _program: &Path, _args: &[OsString]) -> io::Result<ProcessOutput> {
            Ok(ProcessOutput {
                success: false,
                code: Some(self.code),
                stdout: String::new(),
                stderr: self.stderr.to_string(),
            })
        }
    }

    /// A runner that cannot even start the process.
    struct BrokenRunner;

    impl ProcessRunner for BrokenRunner {
        fn run(&self, _program: &Path, _args: &[OsString]) -> io::Result<ProcessOutput> {
            Err(io::Error::new(io::ErrorKind::NotFound, "no such program"))
        }
    }

    fn fs_write(path: &Path, program: &Path) -> io::Result<()> {
        std::fs::write(path, format!("decompiled by {}", program.display()))
    }

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn arguments_are_input_o_output_s() {
        let args = ExternalDecompiler::<WriteRunner>::build_args(
            Path::new("in file.lua"),
            Path::new("out file.lua"),
        );
        let expected: Vec<OsString> = vec![
            Args::from("in file.lua"),
            Args::from("-o"),
            Args::from("out file.lua"),
            Args::from("-s"),
        ];
        assert_eq!(args, expected);
    }

    #[test]
    fn successful_run_writes_the_output_file() {
        let tmp = tmp();
        let out = tmp.path().join("result.lua");
        let decompiler = ExternalDecompiler::new(PathBuf::from("fake-decompiler"), WriteRunner);
        let result = decompiler
            .decompile(Path::new("in.lua"), &out)
            .expect("expected success");
        assert!(result.success);
        assert!(out.is_file(), "output file must be created by the runner");
    }

    #[test]
    fn non_zero_exit_is_an_error_with_stderr() {
        let tmp = tmp();
        let decompiler = ExternalDecompiler::new(
            PathBuf::from("fake-decompiler"),
            FailRunner {
                code: 7,
                stderr: "kaboom\n",
            },
        );
        let err = decompiler
            .decompile(Path::new("in.lua"), &tmp.path().join("out.lua"))
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("code 7"), "{text}");
        assert!(text.contains("stderr: kaboom"), "{text}");
        match err {
            DecompileError::Exit { code, stderr, .. } => {
                assert_eq!(code, Some(7));
                assert_eq!(stderr, "kaboom\n");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn start_failure_is_wrapped() {
        let tmp = tmp();
        let decompiler = ExternalDecompiler::new(PathBuf::from("missing"), BrokenRunner);
        let err = decompiler
            .decompile(Path::new("in.lua"), &tmp.path().join("out.lua"))
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("failed to start decompiler"), "{text}");
        assert!(err.source().is_some());
    }

    #[test]
    fn command_line_quotes_paths_with_spaces() {
        let decompiler = ExternalDecompiler::new(
            PathBuf::from(r"C:\tools dir\luajit-decompiler-v2.exe"),
            WriteRunner,
        );
        let line = decompiler.command_line(
            Path::new(r"D:\in put\a.lua"),
            Path::new(r"D:\out put\a.lua.tmp"),
        );
        assert!(
            line.starts_with("\"C:\\tools dir\\luajit-decompiler-v2.exe\""),
            "{line}"
        );
        assert!(line.contains("\"D:\\in put\\a.lua\""), "{line}");
        assert!(line.contains("\"D:\\out put\\a.lua.tmp\""), "{line}");
        assert!(line.ends_with("-o \"D:\\out put\\a.lua.tmp\" -s"), "{line}");
    }

    #[cfg(windows)]
    #[test]
    fn system_runner_captures_output() {
        let out = SystemRunner
            .run(
                Path::new("cmd"),
                &["/C".to_string().into(), "echo hello".to_string().into()],
            )
            .unwrap();
        assert!(out.success);
        assert!(out.stdout.to_lowercase().contains("hello"));
    }

    #[cfg(unix)]
    #[test]
    fn system_runner_captures_output() {
        let out = SystemRunner
            .run(
                Path::new("/bin/sh"),
                &["-c".to_string().into(), "echo hello".to_string().into()],
            )
            .unwrap();
        assert!(out.success);
        assert!(out.stdout.contains("hello"));
    }
}
