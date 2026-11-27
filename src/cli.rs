//! Command line interface definition.

use std::path::PathBuf;

use clap::Parser;

/// Command line arguments of `decompile_luajit`.
#[derive(Debug, Parser)]
#[command(
    name = "decompile_luajit",
    version,
    about = "Batch decompile LuaJIT bytecode files with luajit-decompiler-v2"
)]
pub struct Cli {
    /// Directory that is scanned recursively for .lua files
    #[arg(value_name = "INPUT_DIR")]
    pub input_dir: PathBuf,

    /// Directory where decompiled files are written
    #[arg(value_name = "OUTPUT_DIR")]
    pub output_dir: PathBuf,

    /// Overwrite output files that already exist
    #[arg(short = 'f', long)]
    pub force: bool,

    /// Print the executed command line and error details for every file
    #[arg(short = 'v', long, conflicts_with = "quiet")]
    pub verbose: bool,

    /// Only print fatal errors and the final summary
    #[arg(short = 'q', long)]
    pub quiet: bool,
}
