// SPDX-License-Identifier: MIT OR Apache-2.0

//! Smoke test of an association with two paths.
//!
//! Both sides have two addresses. usrsctp accepts messages on both paths, and
//! it uses the second path when the first one fails.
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
const TEST_ID: &str = "multihoming 86d5ce31";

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
    // SPEC: setup   diagtool  sctp.init streams=1 addrs=2
    // SPEC: connect diagtool
    diagtool.addresses = &["127.0.0.1", "127.0.0.2"];
    diagtool.connect(1)?;

    // SPEC: send    diagtool  sctp.data sid=0 as first
    // SPEC: send    diagtool  sctp.data sid=0 as second path=2
    // SPEC: wait    diagtool  sctp.sack cum_tsn>=second.tsn
    //
    // One message on each path.
    let first = diagtool.data(0, 0, "first");
    diagtool.send(&[&first])?;
    let second = diagtool.data(0, 1, "second");
    diagtool.send_on(2, &[&second])?;
    diagtool.wait_sack(second.tsn())?;

    // SPEC: send    testobj   sctp.message sid=0 as direct
    // SPEC: wait    diagtool  sctp.data of=direct path=1
    //
    // As long as the first path works, usrsctp uses it.
    diagtool.wait_message_on(1, "direct")?;

    // SPEC: stop    diagtool  path=1
    // SPEC: sync    path_failed
    // SPEC: send    testobj   sctp.message sid=0 as moved
    // SPEC: wait    diagtool  sctp.data of=moved path=2
    //
    // The first path fails. usrsctp still tries it first, but the
    // retransmission has to arrive on the second path.
    diagtool.stop_path(1);
    diagtool.sync("path_failed")?;
    diagtool.wait_message_on(2, "moved")?;

    // SPEC: resume  diagtool  path=1
    // SPEC: sync    path_works
    // SPEC: send    testobj   sctp.message sid=0 as back
    // SPEC: wait    diagtool  sctp.data of=back path=1
    //
    // The first path works again, and usrsctp returns to it.
    diagtool.resume_path(1);
    diagtool.sync("path_works")?;
    diagtool.wait_message_on(1, "back")?;

    // SPEC: wait    testobj   sctp.message of=second
    // SPEC: close   diagtool  sctp.shutdown
    //
    // The application has received the messages of both paths.
    diagtool.wait_delivery("second")?;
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
