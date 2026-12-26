# Test specifications

The language of the files `testspecs/<test>.ospec.txt`. `cargo outlier check <file>` checks
one of them, `cargo outlier language` prints this text.

## Structure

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
- **Names.** The file has the same name as the test. By convention, a test about an
  implementation starts with its name, because numbers are only unique within one
  project: `usrsctp_issue<number>` for an issue, `usrsctp_pr<number>` for a pull
  request, `usrsctp_<short name>` for anything else, and the same with `dcsctp` and
  `cppdcsctp`. Nothing checks this. `link` is optional and can be any link.
- **Steps.** Lines without an empty line or a comment between them form a step. The
  comment directly above a step is copied into the code as its explanation. Write
  it for somebody who does not know SCTP well: what happens and why it is needed.
- **Description.** The first comment block, followed by an empty line. Say honestly
  if something is an observation and not a confirmed bug.
- Other comments are only for readers of the specification.
- **Implementation.** The header ends with `testobj` and the implementation the test was
  made for: `usrsctp` (C), `dcsctp` (Rust crate) or `cppdcsctp` (the C++ version of dcsctp
  in WebRTC). `--testobj` replaces it when the test is built and run. The explanations are
  about this implementation. The generator nevertheless creates the code for all
  implementations. The README and the heads of the code files say that the other ones are
  only a cross-check. What is said about dcsctp below applies to both versions of it.
- **Affected version.** `affected`, between `link` and `testobj`, is optional and names a
  version of this implementation with the bug, usually the commit directly before the fix:
  a release (`affected 0.9.5.0`) or a complete commit ID with 40 digits. For `cppdcsctp`,
  only a commit ID of WebRTC is possible. The README names the version. For dcsctp and
  cppdcsctp, its commands also download it if it is not the one used by default. `build`
  compares it with the version it has found, as far as this is known. This is only
  information and never an error. A cross-check ignores `affected`.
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
- **Timeout.** As soon as the testobject has started, the diagtool waits at most 10s for
  each thing the test needs, such as a packet or a report of the testobject. If it does
  not come, the run ends with an error. The timeout is the same for all tests.
- Only printable ASCII characters, names of at most 20 characters.

## Statements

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
| `send diagtool sctp.data sid=<n> [ssn=<n>\|unordered=on] as <name> [path=<n>]` | send a message, see below |
| `hold diagtool sctp.data sid=<n> [ssn=<n>\|unordered=on] as <name>` | assign the TSN of a message, but do not send it yet |
| `release diagtool <name> [path=<n>]` | send a message that was held back |
| `send diagtool sctp.reconfig out_reset sids=<n>,… last_tsn=<name>.tsn as <reset>` | reset outgoing streams. `last_tsn` can also be a message that is still held back |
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
| `send testobj sctp.message sid=<n> max_lifetime=<time> [count=<n>] as <name>` | send messages that are abandoned when this time has passed since the application sent them (partial reliability) |
| `flood testobj sctp.message sid=<n> as <name> until=<sync>` | send without a break until the diagtool arrives at the sync point |
| `wait testobj sctp.dry` | wait until everything has been acknowledged |
| `wait testobj sctp.message of=<name> [or sctp.ended]` | wait until the application has received a message, or until the association has ended |
| `wait testobj sctp.send_failed` | wait until the implementation has reported that it has abandoned a message |
| `sync <name>` | both sides wait for each other |

`log=off` at the end of a `diagtool` or `sync` line switches the packet log off
during this line. It is not possible for `setup` and `check`.

## Conditions

All `check` lines have to be true for the bug to count as reproduced. Each needs a
comment, which is quoted at the place where the generated code decides. A test
without `check` always ends with `NOT REPRODUCED`.

| Condition | True if |
|---|---|
| `check diagtool sctp.reconfig_resp req=<reset>.seq result=performed\|in_progress` | the stream reset was answered like this |
| `check diagtool no sctp.data of=<name> before sctp.heartbeat [path=<n>]` | a HEARTBEAT comes first, not the message |
| `check diagtool no sctp.data rtx of=<name> before sctp.heartbeat [path=<n>]` | a HEARTBEAT comes first, not a retransmission of the message |
| `check diagtool sctp.data rtx[>=<n>] of=<name> before sctp.heartbeat [path=<n>]` | the opposite: a retransmission of the message comes first, not a HEARTBEAT. With a number, the message has to be retransmitted at least this often |
| `check diagtool sctp.forward_tsn of=<name> ssn!=<name>.ssn` | the implementation under test has skipped the abandoned message, but has not reported its sequence number (SSN) |
| `check diagtool sctp.forward_tsn of=<name> delay>=<time>` | the implementation under test has skipped the abandoned message, but not until this time after its first transmission |
| `check testobj no sctp.message of=<name>` | the application has not received the message |
| `check testobj sctp.status unack>=1` | the implementation under test reports unacknowledged data |
| `check testobj crash before sctp.data of=<name>` | the testobject has crashed, the message has not arrived |

**Something that does not happen.** A test cannot wait for it, and a fixed time would
only be a guess. An SCTP implementation sends a HEARTBEAT if it has not sent anything
for the time set with `sctp.heartbeat`. If the HEARTBEAT comes first, it was idle. This
needs `setup testobj sctp.heartbeat`, with a longer time than a correct retransmission
takes. `5*sctp.rto` has proven itself. If neither of them comes, the run ends with an
error.

- Without `rtx`, a `sync` directly above is required, after the line that sends the
  message. Only a HEARTBEAT after this point counts.
- With `rtx`, `wait diagtool sctp.data of=<name>` is required above. Only a HEARTBEAT after
  the first transmission of the message counts.
- `check diagtool sctp.data rtx` is for a retransmission that must not happen. If every
  correct implementation retransmits the message, use `wait diagtool sctp.data of=<name>
  rtx>=1` instead, which ends with an error if nothing comes.
- `rtx>=2` is for a message that has to be retransmitted once, but not again. This needs two
  lines: `wait diagtool sctp.data of=<name> rtx>=1` waits for the correct retransmission, and
  below it, `check` with `rtx>=2` decides whether another one follows. Only a HEARTBEAT after
  the correct retransmission counts. The number in `wait` is always one less than in `check`:
  if two retransmissions are correct, it is `rtx>=2` in `wait` and `rtx>=3` in `check`.
  `rtx` without a number is the same as `rtx>=1`.
- `check testobj no sctp.message of=<name>` requires a `wait testobj` above: for the
  same message `or sctp.ended`, or for a message that was sent later.
- `check diagtool sctp.forward_tsn` waits until a FORWARD-TSN skips the message. If none
  comes, the run ends with an error.
- With `ssn!=`, the message has to be the only one with `max_rtx` or `max_lifetime` and must
  be sent once, without `count=`: a FORWARD-TSN may skip several messages, but only contains
  the last sequence number of each stream.
- With `delay>=`, the message must have `max_rtx` or `max_lifetime` and be sent once, without
  `count=`. Unlike with `ssn!=`, further messages of the test can have one of these limits
  too. The time starts when the first transmission arrives at the diagtool, even if `drop`
  treats it as lost.
  - Use a message from `drop`. Otherwise it could be acknowledged and never abandoned, and
    the condition would use the FORWARD-TSN of a later message.
  - Derive the time from `sctp.rto`, for example `delay>=sctp.rto/2`, with an RTO that makes
    it much longer than the delay of a correct implementation. It has to be shorter than the
    timeout (see "Timeout" above).
  - It cannot be combined with `delay diagtool sctp.sack by=<time>`.
- `check testobj sctp.status` is the last line and needs a `sync` directly above it,
  so that the moment of the question is defined.
- `check testobj crash` is the last line as well, because nothing can follow a crash.
  The message has to be one that every correct implementation sends.

**Crashes.** In a test with `check testobj crash`, the testobject reports to the diagtool
before it ends on its own. If the control connection closes without such a report, it has
crashed. A failed function call in the testobject is therefore an error of the test, not
a crash. In all other tests, any unexpected end of the testobject is an error.

**Sequence numbers.** The diagtool counts the messages on every stream itself, starting with
SSN 0, and again after a reset of the stream.

- `ssn=` sets the number of this message, the next ones continue from there.
- `unordered=on` sends an unordered message. The receiver delivers it without waiting for
  others of the stream. It has a TSN, but no SSN, and does not count for the next ones.

**The association ends too early.** `wait testobj sctp.message` without `or sctp.ended` then
ends the run with an error. With it, the test goes on and the conditions decide. Use it only
if the end of the association is a possible effect of the bug.

**Lost and abandoned messages.** `max_rtx` and `max_lifetime` need `ext=forward_tsn`. A
message can only have one of them.

- `max_lifetime` is at least 1ms and less than one hour. An implementation does not react at
  the moment when the time is over, but when it would send or retransmit the message. With a
  shorter time than the RTO, a lost message is therefore never retransmitted. If the
  message has not been sent at all by then, for example because of the Nagle algorithm, it
  never arrives.
- `drop` has to be above the line that sends the messages, once per test and with at most
  two names. Only the first transmission is dropped, a retransmission is accepted. It
  cannot be combined with `stop` or `delay`.
- `wait testobj sctp.send_failed` has to be below a message with `max_rtx` or `max_lifetime`,
  once per test. Directly below it, the testobject sends exactly one message, without
  `count`, `max_rtx` and `max_lifetime`. This is the last thing it does.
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
ones.

- `path` needs two addresses. Without it, the diagtool sends on path 1 and accepts
  messages on every path.
- `connect diagtool` also waits until the testobject has checked path 2 with a HEARTBEAT.
  The testobject does not use the path before that.
- Only one path can be stopped. `sctp.reconfig` and `sctp.shutdown` need path 1.
- An implementation may acknowledge on any path, so `wait diagtool sctp.sack` has no
  `path`.
- Below `stop diagtool`, `delay` or `drop`, the next `send testobj` needs a `sync` in
  between. While `connect diagtool` waits for path 2, the testobject can already send.
- `before sctp.heartbeat` waits for a HEARTBEAT on *every* path, because each path has
  its own ones. The one on the path that was used last comes a whole interval after the
  message. HEARTBEATs on a stopped path count as well, although they are lost.
- With `path`, it waits for the *second* HEARTBEAT on this path instead. The first one
  may already have been due when the message was sent on the other path.
- In both cases, the message itself counts on every path that works.
- Packets of different paths can overtake each other, as in a real network.

Check that a correct implementation, no matter how it was fixed, does not fulfill the
conditions.
