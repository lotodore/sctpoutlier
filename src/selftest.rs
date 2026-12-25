// SPDX-License-Identifier: MIT OR Apache-2.0

//! Checks the whole chain, from the specification to the result of a run. The
//! specifications in `selftests` do not contain a bug of a stack, so their results
//! stay the same when bugs are fixed. The tests in `testspecs` only have to run
//! without an error, whether they reproduce something or not.

use std::fs;
use std::net::UdpSocket;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Result, ensure};

use crate::builder::{self, Options, Test, spec_files};
use crate::runner::{self, Outcome};
use crate::spec::Stack;

/// Every directory contains the specifications with the same expected result.
const SELFTESTS: [(&str, Outcome); 3] = [
    ("selftests/reproduced", Outcome::Reproduced),
    ("selftests/not_reproduced", Outcome::NotReproduced),
    ("selftests/error", Outcome::Error),
];
const TESTSPECS: &str = "testspecs";
/// Code and programs are always created anew, separate from those of the tests.
const ROOT: &str = "generated/selftest";

/// Runs everything once with one stack. The exit code is 0 if all results are as
/// expected.
pub fn run(stack: Stack, options: &Options) -> Result<ExitCode> {
    ensure!(!options.dry_run, "selftest does not support --dry-run");
    let mut table = Vec::new();
    let (mut failures, mut skipped) = (0, 0);
    let mut skip = |name: &str, reason: &str| {
        skipped += 1;
        format!("SKIPPED {stack:<8} {name:<21} {reason}")
    };
    let (tests, unsupported) = all_selftests(stack)?;
    // First the code of all tests, as with `generate --all` and `build --all`.
    for (test, _) in &tests {
        builder::generate(test)?;
    }
    for (test, expected) in tests {
        if let Some(address) = missing_address(&test) {
            let reason = format!("{address} is missing, see the README of the test");
            table.push(skip(test.name(), &reason));
            continue;
        }
        builder::build(&test, options)?;
        builder::remove_logs(&test)?;
        let (outcome, log) = runner::run_once(&test)?;
        let passed = match expected {
            Some(expected) => outcome == expected,
            None => outcome != Outcome::Error,
        };
        let path = test.log_file(&outcome.to_string());
        runner::keep_log(&path, &log)?;
        let expected = expected.map_or("no error".to_owned(), |e| e.to_string());
        let mut line = format!(
            "{:<7} {stack:<8} {:<21} {outcome:<15} expected: {expected}",
            if passed { "ok" } else { "FAILED" },
            test.name(),
        );
        if !passed {
            failures += 1;
            line.push_str(&format!(", see {}", path.display()));
        }
        table.push(line);
    }
    for test in unsupported {
        let reason = format!("needs --testobj {}", test.stack);
        table.push(skip(test.name(), &reason));
    }
    println!("\n{}", table.join("\n"));
    println!(
        "SELFTEST tests={} failed={failures} skipped={skipped}",
        table.len()
    );
    Ok(ExitCode::from(u8::from(failures > 0)))
}

/// The first address of a test that this computer does not have. 127.0.0.2 is only there
/// if somebody has added it, and some containers have no IPv6.
fn missing_address(test: &Test) -> Option<&'static str> {
    // Linux can also bind to 127.0.0.2 if nobody has added it, but usrsctp cannot use it.
    let linux_addresses = fs::read_to_string("/proc/net/fib_trie").ok();
    let mut addresses = test.addresses().list().iter().copied();
    addresses.find(|address| {
        let is_listed = |list: &String| address.contains(':') || lists_address(list, address);
        UdpSocket::bind((*address, 0)).is_err() || !linux_addresses.as_ref().is_none_or(is_listed)
    })
}

/// Finds an IPv4 address in `/proc/net/fib_trie`.
fn lists_address(list: &str, address: &str) -> bool {
    list.lines()
        .any(|line| line.trim_start().strip_prefix("|-- ") == Some(address))
}

/// A test and its expected result. `None` stands for any result except an error.
type Expectation = (Test, Option<Outcome>);

/// All tests that can run with one stack, and those that need the one in their header.
fn all_selftests(stack: Stack) -> Result<(Vec<Expectation>, Vec<Test>)> {
    let (mut tests, mut unsupported) = (Vec::new(), Vec::new());
    let dirs = SELFTESTS.map(|(dir, expected)| (dir, Some(expected)));
    for (dir, expected) in dirs.into_iter().chain([(TESTSPECS, None)]) {
        for file in spec_files(Path::new(dir))? {
            let load = |stack| Test::load_file(&file, stack, Path::new(ROOT));
            if builder::supported_stacks(&file)?.contains(&stack) {
                tests.push((load(Some(stack))?, expected));
            } else {
                unsupported.push(load(None)?);
            }
        }
    }
    Ok((tests, unsupported))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_addresses_of_linux() {
        let list = "\
           |-- 127.0.0.0
              /8 host LOCAL
           |-- 127.0.0.1
              /32 host LOCAL
";
        assert!(lists_address(list, "127.0.0.1"));
        assert!(!lists_address(list, "127.0.0.2"));
    }

    /// Running the self tests needs an SCTP stack. This at least finds mistakes in the
    /// specifications, and a directory without any.
    #[test]
    fn all_specifications_are_valid() {
        for stack in Stack::ALL {
            let (tests, _) = all_selftests(stack).unwrap();
            for (_, expected) in SELFTESTS {
                assert!(tests.iter().any(|(_, e)| *e == Some(expected)));
            }
        }
    }
}
