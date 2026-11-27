//! `decompile_luajit` - batch decompiler for LuaJIT bytecode files.

mod app;
mod cli;
mod decompiler;
mod detect;
mod locator;
mod report;
mod runner;
mod scanner;
mod stats;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::Cli;

fn main() -> ExitCode {
    let cli = Cli::parse();
    match app::run(&cli) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => ExitCode::from(code as u8),
        Err(err) => {
            eprintln!("Error: {err:?}");
            ExitCode::FAILURE
        }
    }
}
