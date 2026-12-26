// SPDX-License-Identifier: MIT OR Apache-2.0

//! `cargo outlier …`: checks test specifications, generates the code of the tests,
//! builds and runs them.

mod builder;
mod generator;
mod runner;
mod selftest;
mod spec;

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use lexopt::prelude::*;
use sha2::{Digest, Sha256};

use builder::Test;
use spec::{Spec, Stack};

const USAGE: &str = "\
Usage: cargo outlier <command>

  language                      describe the language of the specifications
  check <file.ospec.txt>...     check a specification and print its hash
  check --all                   check all specifications in testspecs/, and that the code
                                in generated/testcode/ is exactly what belongs to them
  generate <test>... | --all    generate the code of a test
  build <test>... | --all       build diagtool and testobject of a test, and generate
                                the code if there is none yet
        --usrsctp <prefix>      location of usrsctp
        --dcsctp <directory>    source code of dcsctp to use instead of the version
                                from crates.io
        --cppdcsctp <directory> location of cppdcsctp, see tools/build-cppdcsctp.sh
        --dry-run               only print the commands
  run <test>... | --all         run a test that has been built
        --repeat <n>            number of runs, default 1
        --expect reproduced     exit code 0 if the bug occurs at least once (default)
        --expect fixed          exit code 0 if the bug does not occur
  clean <test>...               delete programs and logs of a test, also those of
                                the cross-checks
  gist <test>                   collect the files to publish, without uploading them
  selftest                      check sctpoutlier itself, in its own directory. Uses
                                dcsctp, which needs no C or C++ compiler, or the
                                implementation selected with --testobj
        --usrsctp <prefix>      location of usrsctp
        --dcsctp <directory>    source code of dcsctp
        --cppdcsctp <directory> location of cppdcsctp

  --testobj usrsctp|dcsctp|cppdcsctp
                                implementation in the testobject. dcsctp is written in
                                Rust, cppdcsctp is the C++ implementation of WebRTC.
                                Without this option, generate, build, run and gist use
                                the one in the header of the specification

Exit codes: 0 expectation met, 1 expectation not met, 2 error";

/// How much of the hash the generated code contains.
const HASH_DIGITS: usize = 8;

const LANGUAGE: &str = include_str!("../LANGUAGE.md");

struct LoadedSpec {
    spec: Spec,
    sha256: String,
}

impl LoadedSpec {
    fn load(path: &Path) -> Result<Self> {
        let text =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let spec = Spec::parse(&text).with_context(|| path.display().to_string())?;
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        ensure!(
            file == format!("{}.ospec.txt", spec.name),
            "{}: the file name must be `{}.ospec.txt`",
            path.display(),
            spec.name
        );
        let sha256 = Sha256::digest(&text)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok(Self { spec, sha256 })
    }

    /// Connects the generated code with the exact text of the specification.
    fn id(&self) -> String {
        format!("{} {}", self.spec.name, &self.sha256[..HASH_DIGITS])
    }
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
    let mut command = None;
    let mut names = Vec::new();
    let mut all = false;
    let mut options = builder::Options {
        usrsctp: None,
        dcsctp: None,
        cppdcsctp: None,
        dry_run: false,
        deny_warnings: false,
    };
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
            Long("repeat") => repeat = args.value()?.parse()?,
            Long("expect") => expect = args.value()?.parse()?,
            Short('h') | Long("help") => {
                println!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            Value(value) if command.is_none() => command = Some(value.string()?),
            Value(value) => names.push(value.string()?),
            _ => return Err(arg.unexpected().into()),
        }
    }

    match command.as_deref() {
        Some("language") => print!("{LANGUAGE}"),
        Some("check") if all => builder::check_all(Path::new("."))?,
        Some("check") => {
            ensure!(!names.is_empty(), "check needs a file\n\n{USAGE}");
            for name in &names {
                let LoadedSpec { spec, sha256 } = LoadedSpec::load(Path::new(name))?;
                println!(
                    "ok       {name}  test {}, {} statements",
                    spec.name,
                    spec.statements().count()
                );
                println!("sha256   {sha256}");
            }
        }
        Some(command @ ("generate" | "build")) => {
            if all {
                names = builder::all_tests()?;
            }
            ensure!(
                !names.is_empty(),
                "{command} needs the name of a test\n\n{USAGE}"
            );
            for name in &names {
                let test = Test::load(name, stack)?;
                match command {
                    "build" => builder::build(&test, &options)?,
                    _ => builder::generate(&test)?,
                }
            }
        }
        Some("gist") => {
            let [name] = &names[..] else {
                bail!("gist needs the name of exactly one test\n\n{USAGE}");
            };
            builder::gist(&Test::load(name, stack)?)?;
        }
        Some("run") => {
            if all {
                names = builder::all_tests()?;
            }
            ensure!(!names.is_empty(), "run needs the name of a test\n\n{USAGE}");
            ensure!(repeat > 0, "--repeat must be at least 1");
            let mut worst = 0;
            for name in &names {
                let code = runner::run(&Test::load(name, stack)?, repeat, expect)?;
                worst = worst.max(code);
            }
            return Ok(ExitCode::from(worst));
        }
        Some("clean") => {
            for name in &names {
                let tests = match stack {
                    Some(_) => vec![Test::load(name, stack)?],
                    None => Test::load_variants(name)?,
                };
                for test in &tests {
                    builder::clean(test)?;
                }
            }
        }
        Some("selftest") => {
            ensure!(names.is_empty(), "selftest runs all tests\n\n{USAGE}");
            // The self test only needs a C or C++ compiler if such a stack is selected.
            let stack = stack.unwrap_or(Stack::Dcsctp);
            ensure!(
                stack == Stack::Usrsctp || options.usrsctp.is_none(),
                "selftest only uses --usrsctp together with --testobj usrsctp"
            );
            ensure!(
                stack == Stack::Cppdcsctp || options.cppdcsctp.is_none(),
                "selftest only uses --cppdcsctp together with --testobj cppdcsctp"
            );
            options.deny_warnings = true;
            return selftest::run(stack, &options);
        }
        Some(other) => bail!("unknown command `{other}`\n\n{USAGE}"),
        None => println!("{USAGE}"),
    }
    Ok(ExitCode::SUCCESS)
}
