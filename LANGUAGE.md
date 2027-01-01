# Test specifications

The language of the files `testspecs/<test>.ospec.txt`. `cargo outlier check <file>` checks
one of them, `cargo outlier language` prints this text.

## Structure

```
sctpoutlier 2
test    usrsctp_issue760
title   usrsctp delivers messages from before a stream reset after it
authors Lothar May and Claude Opus 5.6
link    https://github.com/sctplab/usrsctp/issues/760
testobj usrsctp

# What the test shows, in a few sentences. This text becomes the head of the
# generated files and of the README.

setup   testobj   role=server
setup   diagtool  sctp.init streams=3
connect diagtool

# Explains the lines directly below it.
send    diagtool  sctp.data sid=2 as old
observe testobj   until=sctp.ended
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
- **Authors.** `authors`, directly below `title`, is optional and names who wrote the
  specification, also an AI and its model: `authors <name> and <model>`. The README names
  them, and the diagtool prints them in its first line, together with the copyright of
  sctpoutlier. Without `authors`, this line only contains the copyright.
- **Affected version.** `affected`, between `link` and `testobj`, is optional and names a
  version of this implementation with the bug, usually the commit directly before the fix:
  a release (`affected 0.9.5.0`) or a complete commit ID with 40 digits. For `cppdcsctp`,
  only a commit ID of WebRTC is possible. The README names the version. For dcsctp and
  cppdcsctp, its commands also download it if it is not the one used by default. `build`
  compares it with the version it has found, as far as this is known. This is only
  information and never an error. A cross-check ignores `affected`.
- **Metadata for external scripts.** The optional fields `fixed`, `flags` and `repeat`
  go immediately before `testobj`. Use each at most once, in the order shown.
  If present, `affected` precedes all three.

  ```
  affected 1.2.2
  fixed    1.2.3
  flags    race
  repeat   50
  testobj  usrsctp
  ```

  - `fixed` names a version that includes the fix. It follows the same format
    rules as `affected`. For `cppdcsctp`, use a full WebRTC commit ID.
  - `flags` lists one or more distinct flags separated by spaces. The only flag
    currently defined is `race` for a race condition.
  - `repeat` specifies the number of runs per test. Both `repeat` and `--repeat`
    accept integers from 1 to 100000.

  `cargo outlier check` validates these three fields and `unify` preserves them.
  External scripts decide which versions and run counts to use. The tool never
  downloads the `fixed` version or checks whether it contains the fix.

  With the header above, `cargo outlier run` still runs the test once. To run it
  50 times, pass `--repeat 50`. The hash covers the entire specification,
  including the header.
- **Actors.** `diagtool` and `testobj` work through their own lines from top to
  bottom, independently of each other. They only wait for each other at a `sync`.
  There is exactly one of each. `testobj2`, `diagtool2` and so on are reserved for
  later, a specification cannot use them as a name.
- **Version.** The number in `sctpoutlier 2` changes only if an existing specification would
  become invalid or get a different meaning. New statements and fields do not change it.
  An older specification is converted automatically each time it is used. This happens only
  in memory, the file stays as it is. The hash is the one of the converted specification.
  `cargo outlier unify <file>` overwrites the file with the converted and formatted
  specification. If the file already has the current version, it is only formatted. What
  cannot be converted with the same meaning is an error.
- **Values.** `as old` names a message or a stream reset. The name is also the text
  that is sent, unless `size` makes it longer. `old.tsn` is the TSN of the message, or of
  its last fragment. `reset1.seq` is the request number of the stream reset.
- **Times.** A number with a unit (`20ms`, `1s`), or derived from the retransmission
  timeout (`sctp.rto`, `5*sctp.rto`, `sctp.rto/2`), which has to be set above. A test
  should need only one number, and the rest should follow from it.
- **Timeout.** As soon as the testobject has started, the diagtool waits at most 10s for
  each thing the test needs, such as a packet or a report of the testobject. If it does
  not come, the run ends with an error. The timeout is the same for all tests.
- **Characters.** Only printable ASCII characters. The names of messages, stream resets and
  sync points start with a lower case letter, followed by lower case letters, digits and
  `_`. They have at most 20 characters.

## Statements

**Streams.** Every test needs `setup diagtool sctp.init`. The default is `streams=1`
(one stream in each direction). Valid values range from 1 to 65535. For example,
`setup diagtool sctp.init ext=reconfig` enables resets on a single stream.

With one stream, you can leave out `sid=0` on either side, also in `hold` and `flood`.
A reset then defaults to `sids=0`. With more than one stream, specify `sid` or the reset
list `sids` wherever the table shows it. Stream IDs start at 0 and end at `streams - 1`.

| Statement | Meaning |
|---|---|
| `setup testobj role=server` | always the first `setup testobj` line: the testobject waits for the association |
| `setup testobj sctp.enable_stream_reset=on` | accept stream resets. dcsctp always does |
| `setup testobj sctp.rto=<time>` | retransmission timeout (RTO), used as initial value, minimum and maximum |
| `setup testobj sctp.heartbeat=<time>` | send a HEARTBEAT after this time without sending anything else |
| `setup testobj sctp.nodelay=on` | no Nagle algorithm. dcsctp has none |
| `setup testobj sctp.interleaving=on` | enable [message interleaving](#message-interleaving) (RFC 8260). Requires `idata` in `ext` |
| `setup testobj sctp.sndbuf=2M` | size of the send buffer in bytes, `K` or `M` |
| `setup testobj sctp.rcvbuf=5K` | size of the receive buffer, written in the same way, at least 1500 bytes. Without it, the default of the implementation |
| `setup testobj sctp.addrs=2\|ipv4,ipv6\|ipv6` | set the [addresses](#addresses) of the testobject. The default is one IPv4 address. Only usrsctp supports two addresses |
| `setup diagtool sctp.init [streams=<n>] [ext=<name>,…] [addrs=…]` | contents of the INIT. The default is `streams=1` (one stream in each direction). The extensions are `reconfig` (stream resets), `forward_tsn` (abandoned messages) and `idata` (message interleaving). `addrs` has the same values as `sctp.addrs`, two addresses are announced |
| `connect diagtool` | establish the association. All `setup` lines are above it |
| `send diagtool sctp.data [sid=<n>] [ssn=<n>\|unordered=on] [size=<n>] as <name> [path=<n>]` | send a DATA chunk. For `ssn`, see [Sequence numbers](#sequence-numbers). For `size`, see [Size of a message](#size-of-a-message). |
| `hold diagtool sctp.data [sid=<n>] [ssn=<n>\|unordered=on] [size=<n>] as <name>` | assign the TSN of a message, but do not send it yet. Without a `release` afterwards, it stays lost |
| `release diagtool <name> [path=<n>]` | send a message that was held back |
| `send diagtool sctp.reconfig out_reset [sids=<n>,…] last_tsn=<name>.tsn as <reset>` | reset outgoing streams. `last_tsn` can also be a message that is still held back |
| `stop diagtool sctp.sack` | do not acknowledge anything from now on |
| `delay diagtool sctp.sack by=<time>` | acknowledge new data later from now on. For the sender, this is like a slower network and raises its RTO |
| `delay diagtool sctp.sack until=rtx` | from now on, only acknowledge data that has been retransmitted. This is like a lost first packet, but does not depend on a time |
| `resume diagtool sctp.sack` | acknowledge immediately again, including what has arrived in the meantime. Only below `stop` or `delay`, because every test starts like this |
| `send diagtool sctp.sack cum_tsn=<name>.tsn` | send [a single SACK](#a-single-sack) acknowledging all data up to and including this message. Requires `stop diagtool sctp.sack` first |
| `drop diagtool sctp.data of=<name>[,<name>]` | treat the first transmission of these messages of the testobject as lost. The acknowledgements report the gap |
| `stop diagtool path=<n>` | the path fails: everything that arrives there from now on is lost |
| `resume diagtool path=<n>` | the path works again |
| `close diagtool sctp.shutdown` | end the association with SHUTDOWN instead of ABORT |
| `wait diagtool sctp.sack cum_tsn>=<name>.tsn` | wait until a SACK acknowledges everything up to this message |
| `wait diagtool sctp.sack of=<name>` | wait until a SACK reports this message as received, even if an earlier one is missing |
| `wait diagtool sctp.reconfig_resp req=<reset>.seq [result=performed\|in_progress]` | wait for the answer to a stream reset, any other result is an error |
| `wait diagtool sctp.data of=<name> [rtx>=<n>]` | wait for a message, with all of its fragments, or for its retransmissions |
| `wait diagtool sctp.data of=<name> path=<n>` | wait until a message arrives on this path, no matter whether it is a retransmission |
| `wait diagtool sctp.abort` | wait for an ABORT |
| `wait diagtool sctp.forward_tsn of=<name>` | wait until a FORWARD-TSN skips a message with `max_rtx` or `max_lifetime` |
| `observe diagtool until=sctp.heartbeat [path=<n>]` | observe until the testobject sends a HEARTBEAT, so it was idle |
| `observe diagtool until=sctp.data of=<name>` | observe until this message arrives at the diagtool |
| `observe diagtool for=<time>` | observe for this time |
| `send testobj sctp.message [sid=<n>] [size=<n>] [count=<n> [each=sctp.dry]] as <name>` | send messages, with `each=sctp.dry` one after the other has been acknowledged. `size` is possible in the next two lines as well |
| `send testobj sctp.message [sid=<n>] max_rtx=<n> [count=<n>] as <name>` | send messages that are abandoned instead of being retransmitted more often than this (partial reliability) |
| `send testobj sctp.message [sid=<n>] max_lifetime=<time> [count=<n>] as <name>` | send messages that are abandoned when this time has passed since the application sent them (partial reliability) |
| `flood testobj sctp.message [sid=<n>] as <name> until=<sync>` | send without a break until the diagtool arrives at this sync point further down. The testobject cannot do anything else until then |
| `wait testobj sctp.dry` | wait until everything has been acknowledged |
| `wait testobj sctp.message of=<name>` | wait until the application has received a message. From here on, the testobject only reports messages and cannot send anything else |
| `wait testobj sctp.send_failed` | wait until the implementation has reported that it has abandoned a message |
| `observe testobj until=sctp.message of=<name>` | observe until the application has received this message |
| `observe testobj until=sctp.ended` | observe until the association has ended |
| `sync <name>` | both sides wait for each other |

`log=off` at the end of a `diagtool` or `sync` line switches the packet log off
during this line. It is not possible for `setup` and `check`.

## Conditions

All `check` lines have to be true for the bug to count as reproduced. If a test
has no `check`, `cargo outlier` warns you. Every run that completes normally
then reports `NOT REPRODUCED`.

Explain each condition in a comment at the end of its `check` line. If the
comment is missing or empty, `cargo outlier` warns you and the condition still
counts. Where `diagtool.rs` decides the result, it quotes the `check` line in
place of the missing explanation. `unify` does not add a comment.

A `check` never waits. It evaluates what has happened up to its line. The second column says
which line is needed above it, see the next section.

For `rtx` and `unack`, replace `<op>` with `=`, `!=`, `<`, `<=`, `>` or `>=` and `<n>` with a
nonnegative integer. These operators compare counts. The rules for stream IDs, paths,
names and sequence numbers stay the same.

| Condition | Needs | True if |
|---|---|---|
| `check diagtool no sctp.data of=<name>` | `observe diagtool until=sctp.heartbeat` | the message was not sent |
| `check diagtool no sctp.data rtx of=<name>` | `observe diagtool until=sctp.heartbeat` | the message was not retransmitted |
| `check diagtool sctp.data rtx[<op><n>] of=<name>` | `observe diagtool until=sctp.heartbeat` | the number of retransmissions matches the comparison |
| `check diagtool no sctp.forward_tsn of=<name>` | `observe diagtool for=<time>` | the implementation under test has not skipped the abandoned message, although there was time for it |
| `check diagtool no sctp.sack` | `observe diagtool for=<time>` | the last message of the diagtool was not answered with a SACK |
| `check testobj no sctp.message of=<name>` | `observe testobj until=…` or `observe diagtool for=<time>` | the application has not received the message |
| `check testobj crash` | any `observe` | the testobject has crashed |
| `check diagtool sctp.reconfig_resp req=<reset>.seq result=performed\|in_progress` | `wait diagtool sctp.reconfig_resp` without `result` | the stream reset was answered like this |
| `check diagtool sctp.forward_tsn of=<name> ssn!=<name>.ssn` | `wait diagtool sctp.forward_tsn` | the implementation under test has skipped the abandoned message, but has not reported its sequence number (SSN) |
| `check testobj sctp.status unack<op><n>` | `sync` | the implementation under test reports unacknowledged data |

## Wait or observe

- **`wait`** is for something that has to happen, with and without the bug. If it does not
  come, the run ends with an error. It may have happened before this line: with `of=<name>`,
  everything since the start of the test counts. For `cum_tsn>=`, the answer to a stream
  reset and an ABORT, it is everything since the diagtool last sent a message or a stream
  reset.
- **`observe`** is for something that may or may not happen, because exactly this shows whether
  the bug has occurred. The `check` lines directly below it evaluate what was observed. Every
  `check` with `no` needs an `observe`.

```
wait    diagtool  sctp.data of=lost             # has to arrive in any case
observe diagtool  until=sctp.heartbeat
check   diagtool  no sctp.data rtx of=lost   # the message was not retransmitted
```

**The end of `observe`.** `observe` ends with the event behind `until=` or when the time behind
`for=` is over. It ends earlier as soon as the results of all `check` lines below it are
certain. In the example, a retransmission ends it immediately, because `no sctp.data rtx` can
no longer become true. If the event behind `until=` does not come and the results are not
certain either, the run ends with an error after the timeout.

- Each `observe` belongs to the `check` lines directly below it. There can be several of
  them. The conditions about `sctp.reconfig_resp` and `ssn!=` are also possible there, but
  at least one line has to depend on `observe`.
- The same condition is only possible once, `check diagtool no sctp.sack` once for each
  message.
- If the testobject ends unexpectedly in the meantime, for example because the association
  has ended, the run ends with an error. The exceptions are `until=sctp.ended` and
  `check testobj crash`.

**Until a HEARTBEAT.** An SCTP implementation sends a HEARTBEAT if it has not sent anything
for the time set with `sctp.heartbeat`. If it comes, the implementation was idle. This needs
`setup testobj sctp.heartbeat`, with a longer time than a correct retransmission takes.
`5*sctp.rto` has proven itself. Only a HEARTBEAT that arrives after the start of `observe`
counts.

`check diagtool no sctp.data` without `rtx` requires a `sync` directly above `observe`, after
the line that sends the message.

**Counting retransmissions.** Before checking `rtx`, wait for the message with
`wait diagtool sctp.data of=<name>`. The original transmission counts as zero.
All retransmissions count, including those before `observe`. For a fragmented message,
count retransmissions of the first fragment.

- In `wait`, only `rtx>=<n>` with a positive number is allowed. Use it for retransmissions
  that have to happen for the test to continue.
- In `check`, plain `rtx` means `rtx>=1`. The form `no sctp.data rtx` means `rtx=0`.
- Before checking `rtx>=n` for `n` greater than 1, wait for at least `n - 1` retransmissions.
  This puts the HEARTBEAT after the expected retransmissions. For example, both `rtx>=2`
  and `rtx>1` require a prior wait for at least one retransmission.

```
wait    diagtool  sctp.data of=lost rtx>=1
observe diagtool  until=sctp.heartbeat
check   diagtool  sctp.data rtx=2 of=lost   # The message was retransmitted exactly twice.
```

With `rtx>=2`, the second retransmission settles the question. With `rtx=2`, the diagtool
has to keep watching. A third retransmission makes the condition false immediately.
Only the HEARTBEAT can confirm that there were exactly two.

**Until a message or the end of the association.** `check testobj no sctp.message` needs one
of these lines:

- `observe testobj until=sctp.message of=<name>`, if a message that was sent later is
  delivered with and without the bug. It must not be able to overtake the missing one in a
  correct implementation.
- `observe testobj until=sctp.ended`, if the bug ends the association. Without the bug, the
  message is delivered, and this ends `observe`.
- `observe diagtool for=<time>`, if there is no such event.

From this condition on, the testobject only reports messages and cannot send anything else.

**For a certain time.** Use this only if there is no event that is certain to come later:

```
wait    diagtool  sctp.data of=lost
observe diagtool  for=sctp.rto/2
check   diagtool  no sctp.forward_tsn of=lost   # the peer was not told in time to skip it
```

- The time must not be a guess. It has to be much longer than a correct implementation needs.
  If the expected event only comes too late because of the bug, for example when the RTO
  expires, the time has to be much shorter than this. A run with the bug takes the whole time.
- The time starts when the test arrives at this line. `check diagtool no sctp.forward_tsn`
  therefore requires `wait diagtool sctp.data of=<name>` above `observe`.
- `check testobj no sctp.message` needs a `sync` above `observe` if the testobject has sent
  something or waited before. Otherwise it might not report messages yet.
- `check diagtool no sctp.sack` counts from the moment when the message was sent, so a fast
  answer is not missed.
- The time is at least 1ms and at most as long as the timeout. During a `flood`, `for=` is
  not possible.

## Details

### Unanswered messages

`check diagtool no sctp.sack` refers to the last message the diagtool has sent with
`send` or `release`.

```
hold    diagtool  sctp.data sid=0 as missing
send    diagtool  sctp.data sid=0 as before
wait    diagtool  sctp.sack of=before
send    diagtool  sctp.data sid=0 as last
observe diagtool  for=2*sctp.rto
check   diagtool  no sctp.sack   # the last message was not answered
```

- Every SACK counts, no matter what it reports. An implementation also has to answer a message
  that it discards, and such a message is not in the SACK.
- For the same reason, a late SACK for an earlier message would count as the answer. If the
  implementation accepts the earlier message, wait for its SACK with `of=<name>` before the
  next one is sent. `cum_tsn>=` is not sufficient while a message is missing, because the
  cumulative TSN does not change then.
- An implementation may wait up to 500ms before it acknowledges a single message. The usual
  value is 200ms, and the time behind `for=` has to be longer. While a message is missing, it
  should answer at once.
- After a stream reset or a SHUTDOWN of the diagtool, the condition is only possible again
  below the next message.
- With two paths, both of them have to work from the message to the condition. Otherwise the
  SACK could be lost.

### FORWARD-TSN

The two conditions have different requirements for the message.

- With `ssn!=`, it has to be the only one with `max_rtx` or `max_lifetime` and must be sent
  once, without `count=`: a FORWARD-TSN may skip several messages, but only contains the last
  sequence number of each stream.
- With `no`, it needs `max_rtx=0`, without `count=`, and has to be in `drop`. Any other message
  could be acknowledged, and then no FORWARD-TSN is needed. Further messages of the test can
  have limits too. A FORWARD-TSN that only skips earlier messages does not count.

### The last line

If you use either of these conditions, put it last.

- `check testobj sctp.status` must come directly after `sync` to fix the time of the reading.
- `check testobj crash`, because the testobject is gone.

```
sync    measured
check   testobj   sctp.status unack=0   # All DATA chunks are acknowledged.
```

`unack` is the count reported by the implementation. A fragmented message can account
for several DATA chunks. In dcsctp the count can also include chunks still waiting to
be sent.

### Crashes

`check testobj crash` works with every `observe`. Without the bug, the event behind
`until=` ends it. This has to be an event that every correct implementation reaches, and only
after the point where the bug causes the crash:

| Without the bug, the implementation under test | Suitable line |
|---|---|
| sends another message | `observe diagtool until=sctp.data of=<name>` |
| delivers another message | `observe testobj until=sctp.message of=<name>` |
| ends the association, for example with an ABORT | `observe testobj until=sctp.ended` |
| does nothing special | `observe diagtool until=sctp.heartbeat` |

- A crash during `wait` or `sync` is an error, so `observe` has to start before the crash.
- `until=sctp.ended` ends when the application learns about the end of the association. A crash
  after that is not noticed.
- No other condition that depends on `observe` can be below the same `observe`.

In a test with `check testobj crash`, the testobject reports to the diagtool
before it ends on its own. If the control connection closes without such a report, it has
crashed. A failed function call in the testobject is therefore an error of the test, not
a crash. In all other tests, any unexpected end of the testobject is an error.

### Sequence numbers

The diagtool counts messages separately on each stream. The stream sequence number
(SSN) starts at 0 and is reset to 0 after a stream reset.

- `ssn=` sets the number of this message. Subsequent ordered messages count from there.
- `unordered=on` sends an unordered message. The receiver delivers it without waiting for
  others of the stream. It has a TSN, but no SSN, and does not count for the next ones.

### Size of a message

`size` is the length of the text in bytes. The text starts with the
name and is filled up with dots, so `of=<name>` still finds the message. `size` cannot be
less than the length of the name. A message of the diagtool has at most 1400 bytes, so that it
fits into one packet. The testobject can send messages of up to 64K, split into
[fragments](#fragments) if needed.

- In a test with `size`, the packet log shows `"fill1" length=1000` instead of the dots, and
  the testobject reports the length as well. A message with another length does not count as
  received.
- With `size` for a message of the diagtool or with `sctp.rcvbuf`, the packet log also shows
  the free space in the receive buffer that the testobject announces (`a_rwnd`).

### Fragments

The implementation under test splits a message that does not fit into one packet.

```
setup   testobj   sctp.nodelay=on
send    testobj   sctp.message sid=0 size=6000 as large
wait    diagtool  sctp.data of=large
```

- The diagtool finds the fragments that belong together. `wait diagtool sctp.data of=<name>`
  waits for all of them, and `<name>.tsn` is the TSN of the last one. The same applies to
  `wait diagtool sctp.forward_tsn of=<name>`.
- `rtx`, `no sctp.data` and `observe diagtool until=sctp.data` are about the first fragment.
- Without `sctp.nodelay=on`, usrsctp keeps the last fragment until everything before it has been
  acknowledged, because it does not fill a packet.
- Below `stop diagtool sctp.sack`, only as much arrives as fits into the congestion window. A
  larger message is never complete there, so do not wait for it.
- `drop` and `path` cannot name such a message.

### Message interleaving

With interleaving, the sender can send fragments on other streams between the fragments
of a long message. Otherwise, all fragments of a message have consecutive TSNs.

```
setup   testobj   sctp.interleaving=on
setup   diagtool  sctp.init ext=forward_tsn,idata streams=4
```

- Each of the two lines needs the other one, because both sides have to support it.
- The testobject then sends I-DATA instead of DATA and I-FORWARD-TSN instead of FORWARD-TSN. In
  a specification, they are still called `sctp.data` and `sctp.forward_tsn`. The packet log
  shows their real names, the number of the message (MID) and of the fragment (FSN).
- Only the testobject can send messages. The diagtool does not know how to send I-DATA.
- There is no SSN, so `ssn!=` is not possible.

### Delaying SACKs

Both forms of `delay` apply to subsequent packets until another
`delay`, `stop` or `resume` changes the rule. The self test `acknowledged` uses both.
First it waits for retransmitted data before acknowledging it. Then it delays each
acknowledgement by a quarter of the configured RTO.

```
delay   diagtool  sctp.sack until=rtx
send    testobj   sctp.message count=3 each=sctp.dry as repeated
sync    all_repeated

delay   diagtool  sctp.sack by=sctp.rto/4
send    testobj   sctp.message count=3 each=sctp.dry as delayed
sync    all_delayed
resume  diagtool  sctp.sack
```

To hold back a single outgoing message and send it later, use `hold` and `release`.

### A single SACK

`send diagtool sctp.sack` is like a SACK that was sent earlier and arrives
late. After it, the sender only knows that a part of its messages has arrived:

```
stop    diagtool  sctp.sack
sync    silent
send    testobj   sctp.message sid=0 as first
send    testobj   sctp.message sid=0 as second
wait    diagtool  sctp.data of=second
wait    diagtool  sctp.data of=first
send    diagtool  sctp.sack cum_tsn=first.tsn
```

- The message has to be from the testobject, and `wait diagtool sctp.data of=<name>` is required
  above, because only what has arrived can be acknowledged.
- The SACK reports no gaps, although more has arrived. The testobject can therefore retransmit
  what comes after this message.
- `stop` stays in effect. A `resume` further down acknowledges the rest.

### A full receive buffer

Messages stay in the buffer as long as an earlier one on their stream is missing.

```
setup   testobj   sctp.rcvbuf=5K
hold    diagtool  sctp.data sid=0 as lost
send    diagtool  sctp.data sid=0 size=1400 as fill1
```

- The implementations count differently. dcsctp and cppdcsctp only use 90 % of the buffer.
  usrsctp also counts its own administrative data, about 250 bytes for each message, and
  announces at least 4096 bytes, even if `sctp.rcvbuf` is smaller.
- The diagtool ignores the announced space and sends everything. What the implementation does
  not accept is lost, because the diagtool never retransmits.
- When the buffer is full, dcsctp 0.1.18 also discards the message that is missing. A test in
  which it still has to arrive must leave some space.

### Lost and abandoned messages

`max_rtx` and `max_lifetime` need `ext=forward_tsn`. A message can only have one of them.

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

### Addresses

Both sides use the same addresses. Set `sctp.addrs` and `addrs` to the same value.

| Value | Path 1 | Path 2 | Available |
|---|---|---|---|
| none | 127.0.0.1 | | everywhere |
| `ipv6` | ::1 | | everywhere, unless IPv6 is switched off |
| `ipv4,ipv6` | 127.0.0.1 | ::1 | everywhere, unless IPv6 is switched off |
| `2` | 127.0.0.1 | 127.0.0.2 | only after 127.0.0.2 has been added |

Use `ipv4,ipv6` for two paths, unless both of them have to use IPv4. 127.0.0.2 has to be
added again after every restart of the computer, also on Linux. The README of the test
contains the command. The control connection always uses 127.0.0.1.

### Several paths

Path 1 connects the first address on each side. Path 2 connects the second addresses.

- `path` needs two addresses. Without it, the diagtool sends on path 1 and accepts
  messages on every path.
- `connect diagtool` also waits until the testobject has checked path 2 with a HEARTBEAT.
  The testobject does not use the path before that.
- Only one path can be stopped. Until it works again, nothing can be sent there, and no `wait`
  or `observe` can name it. `sctp.reconfig` and `sctp.shutdown` need path 1.
- A `wait` cannot have both `rtx` and `path`.
- An implementation may acknowledge on any path, so `wait diagtool sctp.sack` has no
  `path`.
- Below `stop diagtool`, `delay` or `drop`, the next `send testobj` or `flood testobj`
  needs a `sync` in between. While `connect diagtool` waits for path 2, the testobject can
  already send.
- `observe diagtool until=sctp.heartbeat` ends with a HEARTBEAT on *every* path, because each
  path has its own ones. The one on the path that was used last comes a whole interval after
  the message. HEARTBEATs on a stopped path count as well, although they are lost.
- With `path`, it ends with the *second* HEARTBEAT on this path instead. The first one may
  already have been due when the message was sent on the other path.
- In both cases, the message in `check` counts on every path that works.
- Packets of different paths can overtake each other, as in a real network.

Check that a correct implementation, no matter how it was fixed, does not fulfill the
conditions. It is best if they are about the consequence for the application, and not about
an intermediate step that another fix might change.
