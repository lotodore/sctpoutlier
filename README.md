# sctpoutlier

> [!TIP]
> **In order to reproduce an SCTP bug or to write a test for one, start with
> [sctpoutlier-cases](https://github.com/lotodore/sctpoutlier-cases).** It contains tests for
> usrsctp, dcsctp and WebRTC, and a guide for new ones. This repository is the generator
> behind them.

Compiles a test specification for the protocol SCTP into two small programs that reproduce a problem,
packet by packet. Supports different SCTP implementations.

- the **diagtool** (Rust) sends hand-made SCTP packets over UDP and can deviate from
  the protocol wherever the test needs it,
- the **testobject** is an ordinary application on top of the implementation under test:
  [usrsctp](https://github.com/sctplab/usrsctp) (C),
  [dcsctp](https://github.com/webrtc/dcsctp) (Rust) or cppdcsctp, which is our name for
  the [C++ version of dcsctp](https://webrtc.googlesource.com/src/+/refs/heads/main/net/dcsctp/)
  in WebRTC.

The generated code does not depend on sctpoutlier, so it can be posted in an issue.

## Install

Requires Rust.

```
cargo install --git https://github.com/lotodore/sctpoutlier sctpoutlier
```

This installs `cargo outlier`. It works in every directory that contains `testspecs/`, and
writes everything to `generated/`.

## Commands

[sctpoutlier-cases](https://github.com/lotodore/sctpoutlier-cases#write-your-own-test)
explains how to write a test for an SCTP bug. A specification is a text file,
`testspecs/<test>.ospec.txt`. Every test was made for one of the implementations, which is
named in the header. This example only sends one message:

```
sctpoutlier 2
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

`--testobj usrsctp`, `--testobj dcsctp` or `--testobj cppdcsctp` selects another
implementation, as a cross-check. Nothing is expected to be reproduced there.
`--usrsctp <prefix>`, `--dcsctp <directory>` and `--cppdcsctp <directory>` select another
version of an implementation. If the header of a specification names a version with the bug
(`affected`), `build` prints whether it has found the same one.

`cargo outlier check --all` checks that the code in `generated/testcode/` is exactly what
belongs to the specifications.

A specification for an older version of the language is converted automatically, without
changing the file. `cargo outlier unify <file>` overwrites the file with the converted and
formatted specification. If it already has the current version, it is only formatted.

## Use cppdcsctp

There is no package of the C++ version of dcsctp, so it has to be built first. The script
[build-cppdcsctp.sh](tools/build-cppdcsctp.sh) does this on Linux and macOS. It needs git
and a C++20 compiler, but no other file of this repository, so there is no need to clone
it. Please read the script before you run it. sctpoutlier does not run this script
automatically.

```
curl -fO https://raw.githubusercontent.com/lotodore/sctpoutlier/main/tools/build-cppdcsctp.sh
sh build-cppdcsctp.sh ~/cppdcsctp
```

Everything is written to `~/cppdcsctp`. `build` needs this directory, `run` does not:

```
cargo outlier build handshake --testobj cppdcsctp --cppdcsctp ~/cppdcsctp
cargo outlier run handshake --testobj cppdcsctp
```

Instead of `--cppdcsctp`, the environment variable `CPPDCSCTP_PREFIX` can contain the
directory. The script can also build another version of WebRTC, for example the one before
a fix, in a directory of its own:

```
sh build-cppdcsctp.sh ~/cppdcsctp-before-fix <commit ID>
```

## Check that everything works

In this repository:

```
cargo test                  # generator and generated code, needs no SCTP implementation
cargo run -- selftest       # builds and runs the self tests with dcsctp
```

Both only need Rust, no C code is compiled. Cargo downloads dcsctp the first time. As
always with Rust, the system has to have a linker, which is `cc` on macOS and Linux.
usrsctp and its headers are only needed for the same self test with usrsctp, and the
library from the section above for the one with cppdcsctp:

```
cargo run -- selftest --testobj usrsctp
cargo run -- selftest --testobj cppdcsctp --cppdcsctp ~/cppdcsctp
```

The specifications in `selftests/` do not contain a bug of an implementation. Their
results are known, so they remain useful when all bugs are fixed: the tests in
`selftests/reproduced/` always have to end with `REPRODUCED`, those in
`selftests/not_reproduced/` with `NOT REPRODUCED` and those in `selftests/error/` with
`ERROR`. The exit code is 0 if all results are as expected.

dcsctp and cppdcsctp skip the three tests with several paths, because they leave the
network to the application and know no addresses. A test is also skipped if the computer does not
have the addresses it needs. On macOS and FreeBSD, this is usually the case for
`multihoming`, which needs 127.0.0.2. The other tests for two paths use 127.0.0.1 and ::1
and run without any preparation.

## Limitations

A single computer only, several paths only with usrsctp, the diagtool is always the
client, and there are no loss models yet. The programs are tested on macOS and Linux,
IPv6 and several paths only on macOS. They also compile and link for FreeBSD, but have
never been run there.

## Authors

Lothar May and Claude Opus 5.6

## License

MIT OR Apache-2.0
