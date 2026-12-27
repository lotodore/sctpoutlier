<!--
Template for the README.md of every generated test.

{title}, {authors}, {link}, {description}
                                from the test specification
{test}                          name of the test
{stack}                         implementation in the testobject, usrsctp, dcsctp or
                                cppdcsctp
{made_for}                      implementation the test was made for
{affected}                      implementation and version with the bug
{other_version}                 this version, if it has to be downloaded with git

Text between "if" and "end" only appears if one of the listed cases applies:

authors            the specification names its authors
link               the specification contains a link
affected           the specification names a version with the bug, not for a cross-check
cross-check        the implementation is not the one the test was made for
usrsctp, dcsctp, cppdcsctp
                   implementation in the testobject
dcsctp-default, cppdcsctp-default
                   the same, and the version that is used by default is fine
dcsctp-other, cppdcsctp-other
                   the same, but the bug needs {other_version}
ipv4               the test uses 127.0.0.1, true for most tests
two-ipv4           the test uses 127.0.0.1 and 127.0.0.2
ipv6               the test uses ::1
ipv4-and-ipv6      the test uses 127.0.0.1 and ::1
usrsctp-opens-port the implementation is usrsctp and not only 127.0.0.1 is used
bug, no-bug        the test has a condition or not

All comments, including this one, are missing in the generated files.
-->
# {title}

<!-- if link -->
{link}

<!-- end -->
{description}

<!-- if cross-check -->
The test was made for {made_for}, and the explanations are about {made_for}. This variant
runs the same test against {stack} instead, to cross-check it with a different
implementation. The expected result is NOT REPRODUCED.

<!-- end -->
## What the test programs do and do not do

<!-- if ipv4 -->
- They only use 127.0.0.1. The SCTP packets are sent over UDP, ports 9899 and 9900.
<!-- end -->
<!-- if two-ipv4 -->
- They only use 127.0.0.1 and 127.0.0.2. The SCTP packets are sent over UDP, ports
  9899 and 9900. The second address has to be added first and lasts until the next restart:
  `sudo ifconfig lo0 alias 127.0.0.2 up` on macOS and FreeBSD,
  `sudo ip addr add 127.0.0.2/8 dev lo` on Linux.
<!-- end -->
<!-- if ipv6 -->
- They only use the local IPv6 address ::1, and 127.0.0.1 for the TCP connection
  below. The SCTP packets are sent over UDP, ports 9899 and 9900. ::1 is missing if
  IPv6 is switched off, for example in some containers.
<!-- end -->
<!-- if ipv4-and-ipv6 -->
- They only use the local addresses 127.0.0.1 and ::1 (IPv6). The SCTP packets are
  sent over UDP, ports 9899 and 9900. ::1 is missing if IPv6 is switched off, for
  example in some containers.
<!-- end -->
<!-- if usrsctp-opens-port -->
- In this test, usrsctp has to open its UDP port 9900 itself. It is then open on all
  network interfaces while the testobject is running, but the testobject only accepts
  associations at the addresses above.
<!-- end -->
- They communicate over a TCP connection, port 9898, to coordinate the test execution.
- They do not read or write files and they do not start other programs.
<!-- if usrsctp -->
- They need nothing except the Rust standard library, usrsctp and pthread. The Rust
  part contains NO `unsafe` code (verified by the compiler).
<!-- end -->
<!-- if dcsctp -->
- The diagtool needs nothing except the Rust standard library. The testobject also
  needs dcsctp and the crates listed in `Cargo.lock`. The files listed below contain
  no `unsafe` code, which the compiler checks.
<!-- end -->
<!-- if cppdcsctp -->
- They need nothing except the Rust standard library, the C++ standard library, dcsctp
  and pthread. The Rust part contains NO `unsafe` code (verified by the compiler).
<!-- end -->

## Files

The test consists of two small programs that run against each other. Start
reading with `diagtool.rs`.

| File | Content |
|---|---|
| `diagtool.rs` | the test, step by step: sends hand-made SCTP packets over UDP and decides about the result |
<!-- if usrsctp -->
| `testobject.c` | what the application on top of usrsctp does |
| `diagtool_base.rs`, `testobject_base.c`, `testobject_base.h` | common code |
<!-- end -->
<!-- if dcsctp -->
| `testobject.rs` | what the application on top of dcsctp does |
| `diagtool_base.rs`, `testobject_base.rs` | common code |
| `Cargo.toml`, `Cargo.lock` | how to build both programs, and the versions of dcsctp and of the crates it needs, identical in all tests |
<!-- end -->
<!-- if cppdcsctp -->
| `testobject.cc` | what the application on top of dcsctp does |
| `diagtool_base.rs`, `testobject_base.cc`, `testobject_base.h` | common code |
<!-- end -->

## Build and run

<!-- if affected -->
The problem described above occurs with this version, others may already contain a fix:
{affected}.

<!-- end -->
<!-- if usrsctp -->
Requires Rust, a C compiler and an installed usrsctp.

Build the diagtool:

```
rustc --edition 2024 -O -o diagtool diagtool.rs
```

Build the testobject on Linux:

```
cc -O2 -o testobject testobject.c testobject_base.c -lusrsctp -lpthread
```

Or on macOS (Apple silicon), with usrsctp from Homebrew (`brew install libusrsctp`):

```
cc -O2 -o testobject testobject.c testobject_base.c -I/opt/homebrew/include -L/opt/homebrew/lib -lusrsctp -lpthread
```
<!-- end -->
<!-- if dcsctp-default -->
Requires Rust. Cargo downloads dcsctp and the crates it needs from crates.io.

Build both programs:

```
cargo build --release --locked
```
<!-- end -->
<!-- if dcsctp-other -->
Requires Rust and git. Cargo downloads the crates that dcsctp needs from crates.io, but
uses dcsctp itself from the directory created by git.

Download dcsctp and build both programs:

```
git clone https://github.com/webrtc/dcsctp
git -C dcsctp checkout {other_version}
cargo build --release --locked --config 'paths=["dcsctp"]'
```
<!-- end -->
<!-- if cppdcsctp -->
Requires Rust, git and a C++20 compiler.

The testobject needs dcsctp, the C++ SCTP implementation of WebRTC. There is no package
to install it. The script
[build-cppdcsctp.sh](https://github.com/lotodore/sctpoutlier/blob/main/tools/build-cppdcsctp.sh)
downloads and builds it in a directory of your choice, without root and without the build
system of WebRTC. This file is all you need from sctpoutlier. Please read it before you
run it:

```
curl -fO https://raw.githubusercontent.com/lotodore/sctpoutlier/main/tools/build-cppdcsctp.sh
<!-- end -->
<!-- if cppdcsctp-default -->
sh build-cppdcsctp.sh ~/cppdcsctp
<!-- end -->
<!-- if cppdcsctp-other -->
sh build-cppdcsctp.sh ~/cppdcsctp {other_version}
<!-- end -->
<!-- if cppdcsctp -->
```

Build the diagtool:

```
rustc --edition 2024 -O -o diagtool diagtool.rs
```

Build the testobject on Linux:

```
c++ -std=c++20 -O2 -o testobject testobject.cc testobject_base.cc \
    -isystem ~/cppdcsctp/include -L ~/cppdcsctp/lib -lcppdcsctp -lpthread
```

Or on macOS:

```
c++ -std=c++20 -O2 -o testobject testobject.cc testobject_base.cc \
    -isystem ~/cppdcsctp/include -L ~/cppdcsctp/lib -lcppdcsctp -lpthread \
    -framework CoreFoundation
```
<!-- end -->

Run the diagtool:

<!-- if usrsctp, cppdcsctp -->
```
./diagtool
```
<!-- end -->
<!-- if dcsctp -->
```
./target/release/diagtool
```
<!-- end -->

Then run the testobject in the same directory in a second terminal:

<!-- if usrsctp, cppdcsctp -->
```
./testobject
```
<!-- end -->
<!-- if dcsctp -->
```
./target/release/testobject
```
<!-- end -->

## Result

<!-- if bug -->
The diagtool prints all packets and all reports of the testobject. The last line
is the result:

| Last line | Exit code | Meaning |
|---|---|---|
| `RESULT: REPRODUCED` | 0 | the problem described above has occurred |
| `RESULT: NOT REPRODUCED` | 1 | the test is complete, the problem has not occurred |
| `RESULT: ERROR, <reason>` | 2 | the run says nothing about the problem |
<!-- end -->
<!-- if no-bug -->
The diagtool prints all packets and all reports of the testobject. There is no bug
to reproduce, so the last line is `RESULT: NOT REPRODUCED` (exit code 1) if
everything has worked. Otherwise, it is `RESULT: ERROR, <reason>` (exit code 2).
<!-- end -->

<!-- if authors -->
## Authors

{authors}

<!-- end -->
Generated by [sctpoutlier](https://github.com/lotodore/sctpoutlier) from
`testspecs/{test}.ospec.txt`. More SCTP tests, and how to write one:
[sctpoutlier-specs](https://github.com/lotodore/sctpoutlier-specs).

License: MIT OR Apache-2.0
