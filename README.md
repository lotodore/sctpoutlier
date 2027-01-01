# sctpoutlier

> [!TIP]
> **In order to reproduce an SCTP bug or to write a test for one, start with
> [sctpoutlier-specs](https://github.com/lotodore/sctpoutlier-specs).** It contains tests for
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

This installs `cargo outlier`. `outlier` outputs code, programs and logs to `generated/`.

## Run an example

**A missing message on an ordered stream delays delivery**

This self-test sends message `#1` and skips message `#0`.

Save [undelivered.ospec.txt](selftests/reproduced/undelivered.ospec.txt) to the current
directory and run the following commands.

```sh
cargo outlier check undelivered.ospec.txt
cargo outlier build undelivered.ospec.txt
cargo outlier run undelivered.ospec.txt
```

Look for `RESULT: REPRODUCED`. The sender receives a selective acknowledgement (`SACK`),
but the application reads no message during the next second. On an ordered stream,
SCTP implementations are expected to hold message `#1` while they wait for message `#0`.

## Commands

In order to [write your own test](https://github.com/lotodore/sctpoutlier-specs#write-your-own-test),
save the specification under any file name in any directory. Pass one or more paths
to `check`, `unify`, `generate`, `build`, `run` or `clean`. For a file called
`draft.ospec.txt`, use `cargo outlier check draft.ospec.txt` and
`cargo outlier build draft.ospec.txt`.

All six commands also accept `--all` in place of file paths. For example,
`cargo outlier build --all` builds the tests specified by `testspecs/*.ospec.txt`.
Run it from the directory containing `testspecs/`. With `--all`, the commands process
files in file name order and skip subdirectories and names starting with a dot.
In order to check a hidden draft, pass its path explicitly, for example
`cargo outlier check testspecs/.draft.ospec.txt`.

`cargo outlier check <file>` checks the specification and prints its SHA-256 hash.
`cargo outlier check --all` checks the specifications and compares `generated/testcode/`
with what `cargo outlier generate --all` would produce. It reports missing or changed
files and test directories that no longer belong to any specification.

The `test` and `testobj` lines in the file specify the test name and SCTP implementation.
`generate` outputs the code for that test. `build` generates any missing code and builds
both programs. Use the same working directory for `build`, `run` and `clean` so they
share the same `generated/` directory.

`cargo outlier language` prints the [language reference](LANGUAGE.md).
[CODEGEN.md](CODEGEN.md) explains how to add a statement or an implementation.

`run` starts both programs once by default. Use `--repeat <n>` to run each test
1 to 100000 times, for example `--repeat 100` for a race condition. Each run starts
fresh processes. The first error ends the series. The summary counts each result.
`generated/testlog/` keeps the first log for each outcome.

By default, `run` exits with code 0 if the test reports `REPRODUCED` at least once.
With `--expect fixed`, it exits with code 0 if every run reports `NOT REPRODUCED`.
An unmet expectation gives exit code 1. An error always gives exit code 2.

`--testobj usrsctp`, `--testobj dcsctp` or `--testobj cppdcsctp` selects another
implementation for a cross-check. A bug specific to one implementation should disappear
on the others. The self-test above expects `REPRODUCED` on all three.

`--usrsctp <prefix>`, `--dcsctp <directory>` and `--cppdcsctp <directory>` select another
version of an implementation. If the header of a specification names a version with the bug
(`affected`), `build` prints whether it has found the same one.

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
cargo outlier build undelivered.ospec.txt --testobj cppdcsctp --cppdcsctp ~/cppdcsctp
cargo outlier run undelivered.ospec.txt --testobj cppdcsctp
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
cargo test
cargo run -- selftest
```

`cargo test` checks the generator and the generated code and needs no SCTP implementation.
`selftest` builds and runs the self tests with dcsctp. Both only need Rust, no C code is compiled. Cargo downloads dcsctp the first time. As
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
