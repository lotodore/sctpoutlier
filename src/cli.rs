// SPDX-License-Identifier: MIT OR Apache-2.0

//! Parse the command line and keep the options used by the selected command.

use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use lexopt::prelude::*;

use crate::builder::Options;
use crate::input::Selection;
use crate::runner::Expect;
use crate::spec::Stack;

pub const USAGE: &str = include_str!("usage.txt");

pub enum Command {
    Help,
    Language,
    Selftest(Stack, Options),
    Files(Action, Selection),
}

/// An operation applied to each specification in turn.
pub enum Action {
    Check,
    Unify {
        dry_run: bool,
    },
    Generate(Option<Stack>),
    Build(Option<Stack>, Options),
    Run {
        stack: Option<Stack>,
        repeat: u32,
        expect: Expect,
    },
    Clean(Option<Stack>),
}

fn parse_repeat(text: &str) -> Result<u32> {
    const MAX_REPEAT: u32 = 100_000;
    text.parse()
        .ok()
        .filter(|count| (1..=MAX_REPEAT).contains(count))
        .with_context(|| {
            format!("--repeat: expected an integer from 1 to {MAX_REPEAT}, got `{text}`")
        })
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command> {
    // `cargo outlier check` starts `cargo-outlier outlier check`.
    let mut args = args.into_iter().peekable();
    args.next_if(|arg| arg == "outlier");
    let mut args = lexopt::Parser::from_args(args);
    let mut command = None;
    let mut files = Vec::new();
    let mut all = false;
    let mut options = Options::default();
    let mut repeat = 1;
    let mut expect = Expect::Reproduced;
    let mut stack = None;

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
            Short('h') | Long("help") => return Ok(Command::Help),
            Value(value) if command.is_none() => command = Some(value.string()?),
            Value(value) => files.push(PathBuf::from(value)),
            _ => return Err(arg.unexpected().into()),
        }
    }

    let usage = USAGE.trim_end();
    let Some(command) = command else {
        return Ok(Command::Help);
    };
    let action = match command.as_str() {
        "language" => return Ok(Command::Language),
        "selftest" => {
            ensure!(files.is_empty(), "selftest runs all tests\n\n{usage}");
            return Ok(Command::Selftest(stack.unwrap_or(Stack::Dcsctp), options));
        }
        "check" => Action::Check,
        "unify" => Action::Unify {
            dry_run: options.dry_run,
        },
        "generate" => Action::Generate(stack),
        "build" => Action::Build(stack, options),
        "run" => Action::Run {
            stack,
            repeat,
            expect,
        },
        "clean" => {
            ensure!(!options.dry_run, "clean does not support --dry-run");
            Action::Clean(stack)
        }
        _ => bail!("unknown command `{command}`\n\n{usage}"),
    };

    let selection = if all {
        ensure!(files.is_empty(), "choose either specific files or --all");
        Selection::All
    } else {
        ensure!(
            !files.is_empty(),
            "{command} needs a specification file or --all\n\n{usage}"
        );
        Selection::Paths(files)
    };
    Ok(Command::Files(action, selection))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_accepts_both_limits() {
        assert_eq!(parse_repeat("1").unwrap(), 1);
        assert_eq!(parse_repeat("100000").unwrap(), 100_000);
    }

    #[test]
    fn cargo_run_preserves_options_and_defers_file_discovery() {
        let args = [
            "outlier",
            "run",
            "--all",
            "--repeat",
            "3",
            "--expect",
            "fixed",
            "--testobj",
            "usrsctp",
        ];
        assert!(matches!(
            parse(args.map(OsString::from)).unwrap(),
            Command::Files(
                Action::Run {
                    stack: Some(Stack::Usrsctp),
                    repeat: 3,
                    expect: Expect::Fixed
                },
                Selection::All
            )
        ));
    }
}
