// SPDX-License-Identifier: MIT OR Apache-2.0

//! Smoke test of the association setup and shutdown.
//!
//! dcsctp accepts an association, receives one message and shuts the
//! association down properly.
//!
//! This program, the diagtool, sends the SCTP packets and checks the answers.
//! Start it first, then the testobject. There is no bug to reproduce, so the
//! expected result is NOT REPRODUCED.
//!
//! Generated from a test specification. Its lines are quoted with "SPEC:", the
//! text below explains them.

#![forbid(unsafe_code)]

mod diagtool_base;
use diagtool_base::{Chunk, Diagtool, Outcome};
use std::process::ExitCode;

/// Name of the test and start of the SHA-256 of its specification.
const TEST_ID: &str = "handshake 585d7fd0";

// Chunk types of the shutdown, see RFC 9260.
const SHUTDOWN: u8 = 7;
const SHUTDOWN_ACK: u8 = 8;
const SHUTDOWN_COMPLETE: u8 = 14;

/// Runs the test below and prints its result.
fn main() -> ExitCode {
    diagtool_base::run(TEST_ID, test)
}

/// The test, step by step.
fn test(diagtool: &mut Diagtool) -> Result<Outcome, String> {
    // SPEC: setup   diagtool  sctp.init streams=1
    // SPEC: connect diagtool
    diagtool.connect(1)?;

    // SPEC: send    diagtool  sctp.data sid=0 as hello
    // SPEC: wait    testobj   sctp.message of=hello
    let hello = diagtool.data(0, 0, "hello");
    diagtool.send(&[&hello])?;
    diagtool.wait_delivery("hello")?;

    // SPEC: close   diagtool  sctp.shutdown
    //
    // End the association in the regular way, a handshake of three packets.
    shut_down(diagtool)?;

    // The specification contains no check, because there is no bug to look for.
    // Arriving here means that everything has worked.
    Ok(Outcome::NotReproduced)
}

/// Ends the association with SHUTDOWN instead of the usual ABORT.
fn shut_down(diagtool: &mut Diagtool) -> Result<(), String> {
    let received_up_to = diagtool.peer_cum_tsn.to_be_bytes().to_vec();
    diagtool.send(&[&Chunk::new(SHUTDOWN, received_up_to)])?;
    diagtool.wait_chunk("SHUTDOWN-ACK", |c| c.kind == SHUTDOWN_ACK)?;
    diagtool.send(&[&Chunk::new(SHUTDOWN_COMPLETE, vec![])])
}
