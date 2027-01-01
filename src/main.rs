// SPDX-License-Identifier: MIT OR Apache-2.0

//! `cargo outlier …`: checks test specifications, generates the code of the tests,
//! builds and runs them.

mod builder;
mod cli;
mod converter;
mod formatter;
mod generator;
mod input;
mod runner;
mod selftest;
mod spec;

use std::env;
use std::path::Path;
use std::process::ExitCode;

use anyhow::Result;

use builder::Test;
use cli::{Action, Command};
use input::Selection;

fn main() -> ExitCode {
    match cli::parse(env::args_os().skip(1)).and_then(execute) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::from(2)
        }
    }
}

fn execute(command: Command) -> Result<ExitCode> {
    match command {
        Command::Help => print!("{}", cli::USAGE),
        Command::Language => print!("{}", include_str!("../LANGUAGE.md")),
        Command::Selftest(stack, options) => return selftest::run(stack, options),
        Command::Files(Action::Check, Selection::All) => builder::check_all(Path::new(""))?,
        Command::Files(action, selection) => return execute_files(action, selection),
    }
    Ok(ExitCode::SUCCESS)
}

fn execute_files(action: Action, selection: Selection) -> Result<ExitCode> {
    let mut worst = 0;
    for file in &selection.resolve()? {
        match action {
            Action::Check => input::check(file)?,
            Action::Unify { dry_run } => builder::unify(file, dry_run)?,
            Action::Generate(stack) => builder::generate(&Test::load(file, stack)?)?,
            Action::Build(stack, ref options) => {
                builder::build(&Test::load(file, stack)?, options)?
            }
            Action::Run {
                stack,
                repeat,
                expect,
            } => {
                let code = runner::run(&Test::load(file, stack)?, repeat, expect)?;
                worst = worst.max(code);
            }
            Action::Clean(stack) => builder::clean(file, stack)?,
        }
    }
    Ok(ExitCode::from(worst))
}
