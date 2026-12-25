# sctpoutlier

Reproduces known problems of SCTP stacks, packet by packet. Every test consists of
two small programs that run against each other:

- the **diagtool** (Rust) sends hand-made SCTP packets over UDP and can deviate from
  the protocol wherever the test needs it,
- the **testobject** is an ordinary application on top of the stack under test:
  [usrsctp](https://github.com/sctplab/usrsctp) (C) or
  [dcsctp](https://github.com/webrtc/dcsctp) (Rust).

Every test was made for one of the two stacks, and its name starts with this stack.
The other stack runs the same test as a cross-check, nothing is expected to be
reproduced there.

## What the test programs do and do not do

- They only use 127.0.0.1. The SCTP packets are sent over UDP, ports 9899 and 9900.
  The only exceptions are `multihoming`, see its README, and the self tests for IPv6,
  which also use the local address ::1.
- They communicate over a TCP connection, port 9898, to coordinate the test execution.
- They do not read or write files and they do not start other programs.
- They need nothing except the Rust standard library and the stack under test, for
  usrsctp also pthread, for dcsctp also the crates it depends on. The Rust code in
  this repository contains NO `unsafe`.

## Files

The code of a test is meant to be read before it is run. It is in
`generated/testcode/<stack>/<test>/`. For usrsctp, it consists of six files:

| File | Content |
|---|---|
| `README.md` | what the test shows, how to build and run it |
| `diagtool.rs` | the test, step by step, and the decision whether the bug was reproduced |
| `testobject.c` | what the application on top of usrsctp does |
| `diagtool_base.rs`, `testobject_base.c`, `testobject_base.h` | common code |

Start with `diagtool.rs`. For dcsctp, the testobject consists of `testobject.rs`,
`testobject_base.rs`, `Cargo.toml` and `Cargo.lock`.

## Run a test

Requires Rust, a C compiler and an installed usrsctp.

```
cd generated/testcode/usrsctp/usrsctp_issue760
rustc --edition 2024 -O -o diagtool diagtool.rs
cc -O2 -o testobject testobject.c testobject_base.c -lusrsctp -lpthread

./diagtool      # in the first terminal
./testobject    # in the second terminal
```

With Homebrew on Apple silicon, add `-I/opt/homebrew/include
-L/opt/homebrew/lib` to the `cc` command. The README of every test for dcsctp
contains the commands for dcsctp.

The diagtool prints all packets and all reports of the testobject. The last line
is the result:

| Last line | Exit code | Meaning |
|---|---|---|
| `RESULT: REPRODUCED` | 0 | the problem has occurred |
| `RESULT: NOT REPRODUCED` | 1 | the test is complete, the problem has not occurred |
| `RESULT: ERROR, <reason>` | 2 | the run says nothing about the problem |

The testobject ends together with the association. If the diagtool fails before
there is one, end the testobject with Ctrl+C.

## Tests

| Test | Purpose |
|---|---|
| `handshake` | Smoke test without a bug: setup, one message, shutdown. Always ends with `NOT REPRODUCED` |
| `multihoming` | Smoke test without a bug for two paths, one of them fails. Only for usrsctp, needs the address 127.0.0.2. Always ends with `NOT REPRODUCED` |
| `usrsctp_issue760` | [usrsctp issue #760](https://github.com/sctplab/usrsctp/issues/760): messages from before a stream reset are delivered after it |
| `usrsctp_pr780` | [usrsctp pull request #780](https://github.com/sctplab/usrsctp/pull/780): the sender falls silent although data is unacknowledged |
| `dcsctp_pr187` | [dcsctp pull request #187](https://github.com/webrtc/dcsctp/pull/187): dcsctp reports the wrong sequence number for an abandoned message |

`usrsctp_pr780` is a race. It is not reproduced in every run, and the rate depends
on the computer.

## Repeat a test

The helper program `cargo outlier` is not needed to reproduce a bug. It builds
both programs with the commands from above and runs them repeatedly:

```
cargo outlier build usrsctp_issue760
cargo outlier run usrsctp_issue760 --repeat 100
```

```
RESULT test=usrsctp_issue760 testobj=usrsctp runs=100 reproduced=100 not_reproduced=0 error=0 first=1
```

Every run starts new processes. The first error ends the series, because it would
most likely occur in every further run. The logs of the first reproduced run, the
first run without the bug and the error are kept in `generated/testlog/`.

The exit code is 0 if the bug has occurred at least once. With `--expect fixed`
it is 0 if the bug has never occurred. It is 1 if the expectation was not met and
2 after an error.

Without `--testobj`, both commands use the stack the test was made for. `--testobj
dcsctp` selects the variant for dcsctp:

```
cargo outlier build usrsctp_issue760 --testobj dcsctp
cargo outlier run usrsctp_issue760 --testobj dcsctp --repeat 100 --expect fixed
```

### Another version of the stack

`build` and `selftest` accept the location of another version:

- `--usrsctp <prefix>`: where usrsctp is installed, the directory that contains
  `include/usrsctp.h`.
- `--dcsctp <directory>`: a checkout of dcsctp. Without it, Cargo uses the version in
  `Cargo.lock`. This version, 0.1.18, still contains the bug of `dcsctp_pr187`.

```
git clone https://github.com/webrtc/dcsctp ../dcsctp
cargo outlier build dcsctp_pr187 --dcsctp ../dcsctp
cargo outlier run dcsctp_pr187 --repeat 100 --expect fixed
```

## Check that everything works

```
cargo test                # generator and generated code, needs no SCTP stack
cargo outlier selftest    # builds and runs the tests with dcsctp
```

Both only need Rust, no C code is compiled. Cargo downloads dcsctp the first time. As
always with Rust, the system has to have a linker, which is `cc` on macOS and Linux.
usrsctp and its headers are only needed for the same self test with usrsctp:

```
cargo outlier selftest --testobj usrsctp
```

The specifications in `selftests/` do not contain a bug of a stack. Their results are
known, so they remain useful when all bugs are fixed: the tests in
`selftests/reproduced/` always have to end with `REPRODUCED`, those in
`selftests/not_reproduced/` with `NOT REPRODUCED` and those in `selftests/error/`
with `ERROR`. The tests in `testspecs/` run once and only have to end without an
error. The exit code is 0 if all results are as expected.

dcsctp skips the four tests with IPv6 or several paths, because it leaves the network to
the application and knows no addresses. A test is also skipped if the computer does not
have the addresses it needs. On macOS and FreeBSD, this is usually the case for
`multihoming`. The self tests for two paths use 127.0.0.1 and ::1 and run without any
preparation.

## Test specifications

The code of a test is generated from a specification in `testspecs/`:

```
# check it and print its hash
cargo outlier check testspecs/usrsctp_issue760.ospec.txt

# write its code, or use --all for every test
cargo outlier generate usrsctp_issue760
```

Comments that start with `SPEC:` quote the specification, and the first eight
digits of its hash are part of the code. `build` warns if the code is not what
`generate` would write. [CODEGEN.md](CODEGEN.md) describes the language of the
specifications, the rules for the generated code and how to add a new test.

## Publish a test

`cargo outlier gist usrsctp_issue760` copies the six files and the specification to
`generated/gist/usrsctp/usrsctp_issue760/`, ready to be published as a gist. It
refuses code that was changed by hand and anything that is not plain ASCII text. It
does not upload anything.

## Limitations

A single computer only, IPv6 and several paths only with usrsctp, the diagtool is always
the client, and there are no loss models yet. The programs are tested on macOS and
Linux, IPv6 and several paths only on macOS. They also compile and link for FreeBSD, but
have never been run there.

## Origin

These programs were written by an AI, Claude by Anthropic,
following a concept that Lothar May worked out together with Claude.

## License

MIT OR Apache-2.0
