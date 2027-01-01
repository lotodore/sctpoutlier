// SPDX-License-Identifier: MIT OR Apache-2.0

//! `cargo outlier …`: checks test specifications, generates the code of the tests,
//! builds and runs them.

mod builder;
mod converter;
mod formatter;
mod generator;
mod input;
mod runner;
mod selftest;
mod spec;

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use lexopt::prelude::*;

use builder::Test;
use spec::Stack;

const LANGUAGE: &str = include_str!("../LANGUAGE.md");

fn parse_repeat(text: &str) -> Result<u32> {
    const MAX_REPEAT: u32 = 100_000;
    text.parse()
        .ok()
        .filter(|count| (1..=MAX_REPEAT).contains(count))
        .with_context(|| {
            format!("--repeat: expected an integer from 1 to {MAX_REPEAT}, got `{text}`")
        })
}

fn main() -> ExitCode {
    match execute() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::from(2)
        }
    }
}

fn execute() -> Result<ExitCode> {
    let usage = include_str!("usage.txt").trim_end();
    let mut command = None;
    let mut names = Vec::new();
    let mut all = false;
    let mut options = builder::Options::default();
    let mut repeat = 1;
    let mut expect = runner::Expect::Reproduced;
    let mut stack = None;

    // `cargo outlier check` starts `cargo-outlier outlier check`.
    let args = env::args_os().skip(1);
    let is_name = |(i, arg): &(usize, OsString)| *i == 0 && arg == "outlier";
    let args = args.enumerate().skip_while(is_name).map(|(_, arg)| arg);
    let mut args = lexopt::Parser::from_args(args);
    while let Some(arg) = args.next()? {
        match arg {
            Long("all") => all = true,
            Long("dry-run") => options.dry_run = true,
            Long("usrsctp") => options.usrsctp = Some(PathBuf::from(args.value()?)),
            Long("dcsctp") => options.dcsctp = Some(PathBuf::from(args.value()?)),
            Long("cppdcsctp") => options.cppdcsctp = Some(PathBuf::from(args.value()?)),
            Long("testobj") => stack = Some(args.value()?.parse::<Stack>()?),
            Long("repeat") => repeat = parse_repeat(&args.value()?.string()?)?,
            Long("expect") => expect = args.value()?.parse()?,
            Short('h') | Long("help") => {
                println!("{usage}");
                return Ok(ExitCode::SUCCESS);
            }
            Value(value) if command.is_none() => command = Some(value.string()?),
            Value(value) => names.push(value.string()?),
            _ => return Err(arg.unexpected().into()),
        }
    }

    let command = command.as_deref();
    if all && matches!(command, Some("generate" | "build" | "run")) {
        names = input::all_tests()?;
    } else {
        input::deduplicate(&mut names, matches!(command, Some("check" | "unify")));
    }
    match command {
        Some("language") => print!("{LANGUAGE}"),
        Some("check") if all => builder::check_all(Path::new("."))?,
        Some("check") => {
            ensure!(!names.is_empty(), "check needs a file\n\n{usage}");
            for name in &names {
                input::check(Path::new(name))?;
            }
        }
        Some("unify") => {
            let files = match all {
                true => input::all_spec_files(Path::new(""))?,
                false => names.into_iter().map(PathBuf::from).collect(),
            };
            ensure!(!files.is_empty(), "unify needs a file\n\n{usage}");
            for file in &files {
                builder::unify(file, options.dry_run)?;
            }
        }
        Some(command @ ("generate" | "build")) => {
            ensure!(
                !names.is_empty(),
                "{command} needs the name of a test\n\n{usage}"
            );
            for name in &names {
                let test = Test::load(name, stack)?;
                match command {
                    "build" => builder::build(&test, &options)?,
                    _ => builder::generate(&test)?,
                }
            }
        }
        Some("run") => {
            ensure!(!names.is_empty(), "run needs the name of a test\n\n{usage}");
            let mut worst = 0;
            for name in &names {
                let code = runner::run(&Test::load(name, stack)?, repeat, expect)?;
                worst = worst.max(code);
            }
            return Ok(ExitCode::from(worst));
        }
        Some("clean") => {
            for name in &names {
                builder::clean(name, stack)?;
            }
        }
        Some("selftest") => {
            ensure!(names.is_empty(), "selftest runs all tests\n\n{usage}");
            return selftest::run(stack.unwrap_or(Stack::Dcsctp), options);
        }
        Some(other) => bail!("unknown command `{other}`\n\n{usage}"),
        None => println!("{usage}"),
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_accepts_both_limits() {
        assert_eq!(parse_repeat("1").unwrap(), 1);
        assert_eq!(parse_repeat("100000").unwrap(), 100_000);
    }
}
