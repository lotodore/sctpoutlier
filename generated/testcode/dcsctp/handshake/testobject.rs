// SPDX-License-Identifier: MIT OR Apache-2.0

//! Smoke test of the association setup and shutdown.
//!
//! This program, the testobject, is a small application on top of dcsctp. It
//! reports to the diagtool what the application sees. Start the diagtool first,
//! then this program. The test is explained in diagtool.rs.
//!
//! Generated from a test specification. Its lines are quoted with "SPEC:", the
//! text below explains them.

#![forbid(unsafe_code)]

mod testobject_base;
use dcsctp::api::Options;
use testobject_base::Testobject;

/// Name of the test and start of the SHA-256 of its specification.
const TEST_ID: &str = "handshake 585d7fd0";

/// The test from the point of view of the application.
fn main() -> Result<(), String> {
    // SPEC: setup   testobj   role=server
    let options = Options::default();

    // Wait until the diagtool has established the association.
    let mut testobject = Testobject::start(TEST_ID, &options)?;

    // SPEC: wait    testobj   sctp.message of=hello
    //
    // Report every message until the association ends.
    testobject.report_messages();

    Ok(())
}
