# Smoke test of the association setup and shutdown

dcsctp accepts an association, receives one message and shuts the association
down properly.

## What the test programs do and do not do

- They only use 127.0.0.1. The SCTP packets are sent over UDP, ports 9899 and 9900.
- They communicate over a TCP connection, port 9898, to coordinate the test execution.
- They do not read or write files and they do not start other programs.
- The diagtool needs nothing except the Rust standard library. The testobject also
  needs dcsctp and the crates listed in `Cargo.lock`. The files listed below contain
  no `unsafe` code, which the compiler checks.

## Files

The test consists of two small programs that run against each other. Start
reading with `diagtool.rs`.

| File | Content |
|---|---|
| `diagtool.rs` | the test, step by step: sends hand-made SCTP packets over UDP and decides about the result |
| `testobject.rs` | what the application on top of dcsctp does |
| `diagtool_base.rs`, `testobject_base.rs` | common code |
| `Cargo.toml`, `Cargo.lock` | the versions of dcsctp and of the crates it needs, identical in all tests |

## Build and run

Requires Rust. Cargo downloads dcsctp and the crates it needs from crates.io.

```
rustc --edition 2024 -O -o diagtool diagtool.rs
cargo build --release --locked

./diagtool                     # in the first terminal
./target/release/testobject    # in the second terminal
```

## Result

The diagtool prints all packets and all reports of the testobject. There is no bug
to reproduce, so the last line is `RESULT: NOT REPRODUCED` (exit code 1) if
everything has worked. Otherwise, it is `RESULT: ERROR, <reason>` (exit code 2).

## Origin

These programs were written by an AI, Claude by Anthropic,
following a concept that Lothar May worked out together with Claude.

License: MIT OR Apache-2.0
