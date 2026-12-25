# Smoke test of an association with two paths

Both sides have two addresses. usrsctp accepts messages on both paths, and it
uses the second path when the first one fails.

## What the test programs do and do not do

- They only use 127.0.0.1 and 127.0.0.2. The SCTP packets are sent over UDP, ports
  9899 and 9900. The second address has to be added first and lasts until the next restart:
  `sudo ifconfig lo0 alias 127.0.0.2 up` on macOS and FreeBSD,
  `sudo ip addr add 127.0.0.2/8 dev lo` on Linux.
- In this test, usrsctp has to open its UDP port 9900 itself. It is then open on all
  network interfaces while the testobject is running, but the testobject only accepts
  associations at the addresses above.
- They communicate over a TCP connection, port 9898, to coordinate the test execution.
- They do not read or write files and they do not start other programs.
- They need nothing except the Rust standard library, usrsctp and pthread. The Rust
  part contains NO `unsafe` code (verified by the compiler).

## Files

The test consists of two small programs that run against each other. Start
reading with `diagtool.rs`.

| File | Content |
|---|---|
| `diagtool.rs` | the test, step by step: sends hand-made SCTP packets over UDP and decides about the result |
| `testobject.c` | what the application on top of usrsctp does |
| `diagtool_base.rs`, `testobject_base.c`, `testobject_base.h` | common code |

## Build and run

Requires Rust, a C compiler and an installed usrsctp.

```
rustc --edition 2024 -O -o diagtool diagtool.rs
cc -O2 -o testobject testobject.c testobject_base.c -lusrsctp -lpthread

./diagtool      # in the first terminal
./testobject    # in the second terminal
```

With Homebrew on Apple silicon, add `-I/opt/homebrew/include
-L/opt/homebrew/lib` to the `cc` command.

## Result

The diagtool prints all packets and all reports of the testobject. There is no bug
to reproduce, so the last line is `RESULT: NOT REPRODUCED` (exit code 1) if
everything has worked. Otherwise, it is `RESULT: ERROR, <reason>` (exit code 2).

## Origin

These programs were written by an AI, Claude by Anthropic,
following a concept that Lothar May worked out together with Claude.

License: MIT OR Apache-2.0
