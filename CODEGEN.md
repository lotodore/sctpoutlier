# Code generation

`cargo outlier generate <test>` turns `testspecs/<test>.ospec.txt` into the files
in `generated/testcode/<stack>/<test>/`, for the stack in its header. No AI is
involved, the same specification always results in the same code.

With `--testobj`, `generate` and `build` write the code for a different stack, a
cross-check. It is in `generated/crosscheck/` and not part of the repository.

| Source | Task |
|---|---|
| `src/spec.rs` | reads a specification, turns every line into a typed action and rejects what does not make sense |
| `src/generator.rs` | common part: `diagtool.rs` and the order of the steps in the testobject |
| `src/generator/readme.rs` | `README.md`, fills in the template `base/README_test.md` |
| `src/generator/usrsctp.rs` | `testobject.c` |
| `src/generator/dcsctp.rs` | `testobject.rs` |
| `src/generator/base.rs` | reduces the common files to what the test needs |
| `base/` | templates of the common files: the diagtool, and one directory per stack; also the template of the README |

`usrsctp_issue760` is the simplest example with a bug, `usrsctp_pr780` the one for
sync points and load.

## Writing a specification

```
sctpoutlier 1
test    usrsctp_issue760
title   usrsctp delivers messages from before a stream reset after it
link    https://github.com/sctplab/usrsctp/issues/760
testobj usrsctp

# What the test shows, in a few sentences. This text becomes the head of the
# generated files and of the README.

setup   testobj   role=server
setup   diagtool  sctp.init streams=3
connect diagtool

# Explains the lines directly below it.
send    diagtool  sctp.data sid=2 as old
wait    testobj   sctp.message of=old or sctp.ended

check   testobj   no sctp.message of=old     # what this condition means
```

- **Word order.** The first word is always a verb, and it says what happens. The
  fields only add details, such as how often or until when. The second word is
  `diagtool` or `testobj` if the verb refers to exactly one of them. `sync` concerns
  both and names neither. What the verb is about comes last.
- **Prefix.** Everything that only makes sense for SCTP starts with `sctp.`. Words
  without this prefix could be used for a different protocol in the same way.
  Parameters such as `sid=` belong to the `sctp.` word of their line and are not
  marked again.
- **Chunks and messages.** The diagtool works with packets, so it sends and expects
  `sctp.data`. The testobject is an application, so it sends and receives an
  `sctp.message`.
- **Names.** The file has the same name as the test. By convention, a test about a
  stack starts with the name of the stack, because numbers are only unique within one
  project: `usrsctp_issue<number>` for an issue, `usrsctp_pr<number>` for a pull
  request, `usrsctp_<short name>` for anything else, and the same with `dcsctp`.
  Nothing checks this. `link` is optional and can be any link.
- **Steps.** Lines without an empty line or a comment between them form a step. The
  comment directly above a step is copied into the code as its explanation. Write
  it for somebody who does not know SCTP well: what happens and why it is needed.
- **Description.** The first comment block, followed by an empty line. Say honestly
  if something is an observation and not a confirmed bug.
- Other comments are only for readers of the specification.
- **Stack.** The header ends with `testobj usrsctp` or `testobj dcsctp`: the stack the
  test was made for. `--testobj` replaces it when the test is built and run. The
  explanations are about this stack. The generator nevertheless creates the code for
  all stacks. The README and the heads of the code files say that the other ones are
  only a cross-check.
- **Actors.** `diagtool` and `testobj` work through their own lines from top to
  bottom, independently of each other. They only wait for each other at a `sync`.
  There is exactly one of each. `testobj2`, `diagtool2` and so on are reserved for
  later, a specification cannot use them as a name.
- **Version.** `sctpoutlier 1` changes only if an existing specification would get a
  different meaning. New statements and fields do not change it.
- **Values.** `as old` names a message or a stream reset. The name is also the text
  that is sent. `old.tsn` is the TSN of the message, `reset1.seq` the request
  number of the stream reset.
- **Times.** A number with a unit (`20ms`, `1s`), or derived from the retransmission
  timeout (`5*sctp.rto`, `sctp.rto/2`), which has to be set above. A test should
  need only one number, and the rest should follow from it.
- Only printable ASCII characters, names of at most 20 characters.

### Statements

| Statement | Meaning |
|---|---|
| `setup testobj role=server` | always the first `setup testobj` line: the testobject waits for the association |
| `setup testobj sctp.enable_stream_reset=on` | accept stream resets. dcsctp always does |
| `setup testobj sctp.rto=<time>` | retransmission timeout (RTO), used as initial value, minimum and maximum |
| `setup testobj sctp.heartbeat=<time>` | send a HEARTBEAT after this time without sending anything else |
| `setup testobj sctp.nodelay=on` | no Nagle algorithm. dcsctp has none |
| `setup testobj sctp.sndbuf=2M` | size of the send buffer in bytes, `K` or `M` |
| `setup testobj sctp.addrs=2\|ipv4,ipv6\|ipv6` | addresses of the testobject, see below. Without it, one IPv4 address. Two addresses are only possible with usrsctp |
| `setup diagtool sctp.init streams=<n> [ext=<name>,…] [addrs=…]` | contents of the INIT. The extensions are `reconfig` (stream resets) and `forward_tsn` (abandoned messages). `addrs` has the same values as `sctp.addrs`, two addresses are announced |
| `connect diagtool` | establish the association |
| `send diagtool sctp.data sid=<n> [ssn=<n>] as <name> [path=<n>]` | send a message |
| `hold diagtool sctp.data sid=<n> [ssn=<n>] as <name>` | assign the TSN of a message, but do not send it yet |
| `release diagtool <name> [path=<n>]` | send a message that was held back |
| `send diagtool sctp.reconfig out_reset sids=<n>,… last_tsn=<name>.tsn as <reset>` | reset outgoing streams |
| `stop diagtool sctp.sack` | do not acknowledge anything from now on |
| `delay diagtool sctp.sack by=<time>` | acknowledge new data later from now on |
| `delay diagtool sctp.sack until=rtx` | from now on, only acknowledge data that has been retransmitted |
| `resume diagtool sctp.sack` | acknowledge immediately again, including what has arrived in the meantime. This is also how every test starts |
| `drop diagtool sctp.data of=<name>[,<name>]` | treat the first transmission of these messages of the testobject as lost. The acknowledgements report the gap |
| `stop diagtool path=<n>` | the path fails: everything that arrives there from now on is lost |
| `resume diagtool path=<n>` | the path works again |
| `close diagtool sctp.shutdown` | end the association with SHUTDOWN instead of ABORT |
| `wait diagtool sctp.sack cum_tsn>=<name>.tsn` | wait for an acknowledgement |
| `wait diagtool sctp.reconfig_resp req=<reset>.seq [result=performed\|in_progress]` | wait for the answer to a stream reset, any other result is an error |
| `wait diagtool sctp.data of=<name> [rtx>=<n>]` | wait for a message or for its retransmissions |
| `wait diagtool sctp.data of=<name> path=<n>` | wait until a message arrives on this path, no matter whether it is a retransmission |
| `wait diagtool sctp.abort` | wait for an ABORT |
| `send testobj sctp.message sid=<n> [count=<n> [each=sctp.dry]] as <name>` | send messages, with `each=sctp.dry` one after the other has been acknowledged |
| `send testobj sctp.message sid=<n> max_rtx=<n> [count=<n>] as <name>` | send messages that are abandoned instead of being retransmitted more often than this (partial reliability) |
| `flood testobj sctp.message sid=<n> as <name> until=<sync>` | send without a break until the diagtool arrives at the sync point |
| `wait testobj sctp.dry` | wait until everything has been acknowledged |
| `wait testobj sctp.message of=<name> [or sctp.ended]` | wait until the application has received a message, or until the association has ended |
| `wait testobj sctp.send_failed` | wait until the stack has reported that it has abandoned a message |
| `sync <name>` | both sides wait for each other |

`log=off` at the end of a `diagtool` or `sync` line switches the packet log off
during this line. It is not possible for `setup` and `check`.

### Conditions

All `check` lines have to be true for the bug to count as reproduced. Each needs a
comment, which is quoted at the place where the generated code decides. A test
without `check` always ends with `NOT REPRODUCED`.

| Condition | True if |
|---|---|
| `check diagtool sctp.reconfig_resp req=<reset>.seq result=performed\|in_progress` | the stream reset was answered like this |
| `check diagtool no sctp.data of=<name> before sctp.heartbeat [path=<n>]` | a HEARTBEAT comes first, not the message |
| `check diagtool no sctp.data rtx of=<name> before sctp.heartbeat [path=<n>]` | a HEARTBEAT comes first, not a retransmission of the message |
| `check diagtool sctp.forward_tsn of=<name> ssn!=<name>.ssn` | the stack under test has skipped the abandoned message, but has not reported its sequence number (SSN) |
| `check testobj no sctp.message of=<name>` | the application has not received the message |
| `check testobj sctp.status unack>=1` | the stack under test reports unacknowledged data |
| `check testobj crash before sctp.data of=<name>` | the testobject has crashed, the message has not arrived |

**Something that does not happen.** A test cannot wait for it, and a fixed time
would only be a guess. An SCTP stack sends a HEARTBEAT if it has not sent anything
for the time set with `sctp.heartbeat`. If the HEARTBEAT comes first, it was idle.
This needs `setup testobj sctp.heartbeat`, with a longer time than a correct
retransmission takes. `5*sctp.rto` has proven itself. If neither of them comes, the
run ends with an error.

- Without `rtx`, a `sync` directly above is required, after the line that sends the
  message. Only a HEARTBEAT after this point counts.
- With `rtx`, `wait diagtool sctp.data of=<name>` is required above.
- `check testobj no sctp.message of=<name>` requires a `wait testobj` above: for the
  same message `or sctp.ended`, or for a message that was sent later.
- `check diagtool sctp.forward_tsn` waits until a FORWARD-TSN skips the message. The
  message has to be the only one with `max_rtx` and must be sent once, without `count=`:
  a FORWARD-TSN may skip several messages, but only contains the last sequence number of
  each stream.
- `check testobj sctp.status` is the last line and needs a `sync` directly above it,
  so that the moment of the question is defined.
- `check testobj crash` is the last line as well, because nothing can follow a crash.
  The message has to be one that every correct stack sends.

**Crashes.** In a test with `check testobj crash`, the testobject reports to the diagtool
before it ends on its own. If the control connection closes without such a report, it has
crashed. A failed function call in the testobject is therefore an error of the test, not
a crash. In all other tests, any unexpected end of the testobject is an error.

**Lost and abandoned messages.** `max_rtx` needs `ext=forward_tsn`.

- `drop` has to be above the line that sends the messages, once per test and with at most
  two names. Only the first transmission is dropped, a retransmission is accepted. It
  cannot be combined with `stop` or `delay`.
- `wait testobj sctp.send_failed` has to be below a message with `max_rtx`, once per test.
  Directly below it, the testobject sends exactly one message, without `count` and
  `max_rtx`. This is the last thing it does.
- With usrsctp, these two lines are in the function that usrsctp calls for every event. The
  application sends directly from there, while usrsctp is still busy with the abandoned
  message. usrsctp then hands over all messages this way, so this cannot be combined with
  another `wait testobj` or with `each=sctp.dry`.

**Addresses.** Both sides use the same addresses, so `sctp.addrs` and `addrs` need each
other and have the same value:

| Value | Path 1 | Path 2 | Available |
|---|---|---|---|
| none | 127.0.0.1 | | everywhere |
| `ipv6` | ::1 | | everywhere, unless IPv6 is switched off |
| `ipv4,ipv6` | 127.0.0.1 | ::1 | everywhere, unless IPv6 is switched off |
| `2` | 127.0.0.1 | 127.0.0.2 | macOS and FreeBSD need an additional address |

Use `ipv4,ipv6` for two paths, unless both of them have to use IPv4. The control
connection always uses 127.0.0.1.

**Several paths.** Path 1 connects the first addresses of both sides, path 2 the second
ones. `testspecs/multihoming.ospec.txt` is an example.

- `path` needs two addresses. Without it, the diagtool sends on path 1 and accepts
  messages on every path.
- `connect diagtool` also waits until the testobject has checked path 2 with a HEARTBEAT.
  The testobject does not use the path before that.
- Only one path can be stopped. `sctp.reconfig` and `sctp.shutdown` need path 1.
- A stack may acknowledge on any path, so `wait diagtool sctp.sack` has no `path`.
- Below `stop diagtool`, `delay` or `drop`, the next `send testobj` needs a `sync` in
  between. While `connect diagtool` waits for path 2, the testobject can already send.
- `before sctp.heartbeat` waits for a HEARTBEAT on *every* path, because each path has
  its own ones. The one on the path that was used last comes a whole interval after the
  message. HEARTBEATs on a stopped path count as well, although they are lost.
- With `path`, it waits for the *second* HEARTBEAT on this path instead. The first one
  may already have been due when the message was sent on the other path.
- In both cases, the message itself counts on every path that works.
- Packets of different paths can overtake each other, as in a real network.

Check that a correct stack, no matter how it was fixed, does not fulfill the
conditions.

## Rules for the generated code

The code will be posted in public issues. People have to be able to read and
understand all of it before they run it. This is more important than anything
else, including the number of lines. The rules also apply to the files in `base/`.

- The code tells the test from top to bottom, in the order of the specification. The only
  exception is `wait testobj sctp.send_failed` with usrsctp, and `main()` refers to it.
- Every source file starts with its license, followed by a comment that says what
  the program does and that the diagtool has to be started first.
- A short comment above every function: what it does and, unless obvious, why.
- Every line of the specification is quoted with the prefix `SPEC: ` above the code
  that implements it, without its trailing comment. The explanation follows after
  an empty comment line. Lines that concern both sides are quoted in both files.
- The place where it is decided whether the bug was reproduced is marked, and the
  conditions are listed there.
- Every loop has its termination condition in the loop statement. No `for (;;)`,
  `while (true)` or `loop`.
- Buffer sizes and other numbers are named constants. The code checks explicitly
  that data fits, and never continues with truncated data.
- No fixed delays, wait for an event.
- Only local addresses: 127.0.0.1, and 127.0.0.2 or ::1 if the specification says so.
  No files, no environment variables, no other processes, no dependencies except the
  stack under test and pthread. No `unsafe` in Rust.
- The testobject only reports facts, the diagtool decides about the result.
- The common files of a test only contain what this test uses, see below.

## Common files

The files in `base/` are templates. `src/generator/base.rs` reduces them in two steps:

1. Lines between marks only appear if the case applies to the specification. Marks can
   be nested:

   ```
   //# if paths
   //# else
   //# end
   //# if not sync
   //# end
   ```

   `applies()` lists all cases. A mark is only needed for lines inside of something that
   the test uses otherwise.
2. Functions, constants, macros and imports that nothing uses are removed together with
   their comments. This needs no marks.

The generated files contain no marks. `cargo test` compiles the diagtool of every
specification, also of the self tests, and treats warnings as errors. It also checks that
no comment mentions a function that the test does not contain. The self test also treats
warnings as errors, for the testobjects as well.

## Adding a test

1. Write the specification. If the existing statements are sufficient, only
   `check`, `generate`, `build` and `run` remain.
2. Otherwise, add an `Action` in `src/spec.rs`, with everything that has to be
   checked. An error there is better than misleading code.
3. Add its code in `diagtool_code()` in `src/generator.rs` or in `testobject_code()`
   of every stack. One readable line that calls a function in `base/` is ideal.
   Surround lines in `base/` that other tests do not need with marks.
4. Add the statement to `testdata/everything.ospec.txt` and to the tables above. If it
   cannot be combined with the others there, `testdata/abandoned.ospec.txt` is an example
   of a separate file, for two paths there is `testdata/paths.ospec.txt`.
5. Read the generated code as if somebody else had posted it.
6. `cargo outlier generate --all` and `cargo test`. The tests make sure that the
   committed code is up to date and that rustfmt would not change it.
7. Run the test repeatedly, idle and on a busy computer, with and without a fix, and
   also with the other stack.
8. `cargo outlier selftest`, and once more with `--testobj usrsctp`. If a new statement
   can be tested without a bug, add it to a specification in `selftests/`.

## Self tests

The specifications in `selftests/` use the same language. The directory is the
expected result. A self test must have the same result with every correct SCTP stack,
and also with the known bugs. Its description says that it is not a bug.

The header says `testobj dcsctp`, so that no C compiler is needed. Only a test that
dcsctp cannot run, with several paths, says `testobj usrsctp`. The self test uses dcsctp
unless `--testobj` selects a different stack.

A test is skipped if the stack cannot run it, or if the computer does not have one of its
addresses. The table and the last line say so. Self tests for two paths therefore use `ipv4,ipv6`.

## Adding a stack

1. Add it to `Stack` in `src/spec.rs`.
2. Write its common files in `base/<stack>/` and a module in `src/generator/` with
   `testobject()` and `files()`. Add its case to `src/generator/readme.rs` and
   its texts to `base/README_test.md`.
3. Add how to build it in `build()` in `src/builder.rs`.
4. `cargo outlier selftest --testobj <stack>` shows whether the testobject works.
