// SPDX-License-Identifier: MIT OR Apache-2.0

//! Runs a test repeatedly and counts the results. Every run starts both programs
//! anew, so that no run can influence a later one.

use std::fmt::{self, Write as _};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::str::FromStr;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

use crate::builder::{Test, remove_logs};

/// Printed by the diagtool as soon as the testobject may be started.
const DIAGTOOL_IS_READY: &str = "waiting for the testobject";
/// How long the diagtool may take to notice that the testobject has failed.
const GRACE_PERIOD: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    Reproduced,
    Fixed,
}

impl FromStr for Expect {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        match text {
            "reproduced" => Ok(Self::Reproduced),
            "fixed" => Ok(Self::Fixed),
            _ => Err("expected `reproduced` or `fixed`".into()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Reproduced,
    NotReproduced,
    Error,
}

/// The form that is used in names of files.
impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad(match self {
            Self::Reproduced => "reproduced",
            Self::NotReproduced => "not-reproduced",
            Self::Error => "error",
        })
    }
}

/// Runs the test and prints the summary. Stops at the first error, because it
/// would most likely occur in every further run. Returns the exit code.
pub fn run(test: &Test, repeat: u32, expect: Expect) -> Result<u8> {
    for path in ["diagtool", "testobject"].map(|side| test.program(side)) {
        ensure!(
            path.is_file(),
            "{} is missing, run `cargo outlier build {}` first",
            path.display(),
            test.arguments()
        );
    }
    remove_logs(test)?;

    let (mut runs, mut reproduced, mut not_reproduced, mut errors) = (0, 0, 0, 0_u32);
    let mut first_reproduced = None;
    while runs < repeat && errors == 0 {
        runs += 1;
        let (outcome, log) = run_once(test)?;
        let counter = match outcome {
            Outcome::Reproduced => &mut reproduced,
            Outcome::NotReproduced => &mut not_reproduced,
            Outcome::Error => &mut errors,
        };
        *counter += 1;
        if *counter == 1 {
            if outcome == Outcome::Reproduced {
                first_reproduced = Some(runs);
            }
            if repeat == 1 || outcome == Outcome::Error {
                print!("{log}");
            }
            let path = test.log_file(&outcome.to_string());
            keep_log(&path, &log)?;
            println!("log of run {runs}: {}", path.display());
        }
    }

    let first = first_reproduced.map_or_else(|| "-".to_owned(), |run| run.to_string());
    println!(
        "RESULT test={} testobj={} runs={runs} reproduced={reproduced} \
         not_reproduced={not_reproduced} error={errors} first={first}",
        test.name(),
        test.stack
    );
    Ok(match (errors, expect) {
        (1.., _) => 2,
        (0, Expect::Reproduced) => u8::from(reproduced == 0),
        (0, Expect::Fixed) => u8::from(reproduced > 0),
    })
}

pub fn keep_log(path: &Path, log: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, log).with_context(|| format!("cannot write {}", path.display()))
}

/// A program that is ended when it is no longer needed.
struct Process(Child);

impl Process {
    fn start(command: &mut Command) -> Result<Self> {
        let child = command
            .spawn()
            .with_context(|| format!("cannot start {}", command.get_program().display()))?;
        Ok(Self(child))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Fails if the program has already ended, which is fine.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs both programs once. Returns the outcome and the log of the diagtool.
pub fn run_once(test: &Test) -> Result<(Outcome, String)> {
    let mut diagtool = Command::new(test.program("diagtool"));
    let mut diagtool = Process::start(diagtool.stdout(Stdio::piped()))?;
    let stdout = diagtool
        .0
        .stdout
        .take()
        .context("the diagtool has no output")?;
    let mut stdout = BufReader::new(stdout);
    let mut log = String::new();
    let mut line = String::new();
    while !line.starts_with(DIAGTOOL_IS_READY) {
        line.clear();
        if stdout.read_line(&mut line)? == 0 {
            return Ok((Outcome::Error, log));
        }
        log.push_str(&line);
    }

    let mut testobject = Process::start(&mut Command::new(test.program("testobject")))?;
    let reader = thread::spawn(move || {
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).map(|_| rest)
    });
    let failure = wait_for_diagtool(&mut diagtool.0, &mut testobject.0)?;
    let status = diagtool.0.wait()?;
    match reader.join() {
        Ok(rest) => log.push_str(&rest?),
        Err(_) => bail!("cannot read the output of the diagtool"),
    }

    let outcome = match (failure, status.code()) {
        (Some(failure), _) => {
            writeln!(log, "RESULT: ERROR, {failure}")?;
            Outcome::Error
        }
        (None, Some(0)) => Outcome::Reproduced,
        (None, Some(1)) => Outcome::NotReproduced,
        (None, _) => Outcome::Error,
    };
    Ok((outcome, log))
}

/// Waits until the diagtool has ended. If the testobject fails before it has connected,
/// the diagtool would wait forever. It is ended then and the reason is returned.
fn wait_for_diagtool(diagtool: &mut Child, testobject: &mut Child) -> Result<Option<String>> {
    let mut testobject_failed = None;
    while diagtool.try_wait()?.is_none() {
        match (testobject_failed, testobject.try_wait()?) {
            (None, Some(status)) if !status.success() => testobject_failed = Some(Instant::now()),
            (Some(time), Some(status)) if time.elapsed() > GRACE_PERIOD => {
                diagtool.kill()?;
                return Ok(Some(format!("the testobject could not be run ({status})")));
            }
            _ => {}
        }
        thread::sleep(POLL_INTERVAL);
    }
    Ok(None)
}
