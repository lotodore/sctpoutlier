# sctpoutlier

Turns a short description of a problem of an SCTP implementation into two small programs
that reproduce it, packet by packet:

- the **diagtool** (Rust) sends hand-made SCTP packets over UDP and can deviate from
  the protocol wherever the test needs it,
- the **testobject** is an ordinary application on top of the implementation under test:
  [usrsctp](https://github.com/sctplab/usrsctp) (C) or
  [dcsctp](https://github.com/webrtc/dcsctp) (Rust).

The generated code is meant to be read before it is run. It does not depend on
sctpoutlier, so it can be posted in an issue.

**Examples:** [sctpoutlier-cases](https://github.com/lotodore/sctpoutlier-cases) contains the
specifications of real problems and the code that was generated from them. Start there to
reproduce one of them.

## Install

Requires Rust.

```
cargo install --git https://github.com/lotodore/sctpoutlier sctpoutlier
```

This installs `cargo outlier`. It works in every directory that contains `testspecs/`, and
writes everything to `generated/`.

## Write a test

A specification is a text file, `testspecs/<test>.ospec.txt`. Every test was made for
one of the two implementations, which is named in the header:

```
sctpoutlier 1
test    handshake
title   Smoke test of the association setup and shutdown
testobj dcsctp

# The testobject accepts an association, receives one message and shuts the
# association down properly.

setup   testobj   role=server

setup   diagtool  sctp.init streams=1
connect diagtool

send    diagtool  sctp.data sid=0 as hello
wait    testobj   sctp.message of=hello

# End the association in the regular way, a handshake of three packets.
close   diagtool  sctp.shutdown
```

```
cargo outlier language                                # describes the language
cargo outlier check testspecs/handshake.ospec.txt     # finds mistakes
cargo outlier build handshake                         # generates the code and builds it
cargo outlier run handshake --repeat 100
```

[LANGUAGE.md](LANGUAGE.md) contains the same description of the language.
[CODEGEN.md](CODEGEN.md) contains the rules for the generated code and explains how to
add a statement or an implementation.

`run` starts new processes for every run and prints a summary. The first error ends the
series, because it would most likely occur in every further run. The logs of the first
reproduced run, the first run without the bug and the error are kept in
`generated/testlog/`. The exit code is 0 if the bug has occurred at least once, or with
`--expect fixed` if it has never occurred. It is 1 if the expectation was not met and 2
after an error.

`--testobj usrsctp` or `--testobj dcsctp` selects the other implementation, as a
cross-check. Nothing is expected to be reproduced there. `--usrsctp <prefix>` and
`--dcsctp <directory>` select another version of an implementation.

`cargo outlier check --all` checks that the code in `generated/testcode/` is exactly what
belongs to the specifications. `cargo outlier gist <test>` copies the files of a test to
`generated/gist/`, ready to be published. It does not upload anything.

## Check that everything works

In this repository:

```
cargo test                  # generator and generated code, needs no SCTP implementation
cargo run -- selftest       # builds and runs the self tests with dcsctp
```

Both only need Rust, no C code is compiled. Cargo downloads dcsctp the first time. As
always with Rust, the system has to have a linker, which is `cc` on macOS and Linux.
usrsctp and its headers are only needed for the same self test with usrsctp:

```
cargo run -- selftest --testobj usrsctp
```

The specifications in `selftests/` do not contain a bug of an implementation. Their
results are known, so they remain useful when all bugs are fixed: the tests in
`selftests/reproduced/` always have to end with `REPRODUCED`, those in
`selftests/not_reproduced/` with `NOT REPRODUCED` and those in `selftests/error/` with
`ERROR`. The exit code is 0 if all results are as expected.

dcsctp skips the three tests with several paths, because it leaves the network to the
application and knows no addresses. A test is also skipped if the computer does not
have the addresses it needs. On macOS and FreeBSD, this is usually the case for
`multihoming`, which needs 127.0.0.2. The other tests for two paths use 127.0.0.1 and ::1
and run without any preparation.

## Limitations

A single computer only, several paths only with usrsctp, the diagtool is always the
client, and there are no loss models yet. The programs are tested on macOS and Linux,
IPv6 and several paths only on macOS. They also compile and link for FreeBSD, but have
never been run there.

## Origin

These programs were written by an AI, Claude by Anthropic,
following a concept that Lothar May worked out together with Claude.

## License

MIT OR Apache-2.0
