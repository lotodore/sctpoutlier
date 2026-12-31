// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

const HEADER: &str = "sctpoutlier 2\ntest demo\ntitle Demo\ntestobj dcsctp\n\n";
const SETUP: &str = "setup testobj role=server\n\
                         setup testobj sctp.rto=20ms\n\
                         setup testobj sctp.heartbeat=5*sctp.rto\n\
                         setup diagtool sctp.init ext=reconfig streams=3\n\
                         connect diagtool\n";

fn parse(body: &str) -> Result<Spec> {
    Spec::parse(&format!("{HEADER}{SETUP}{body}"))
}

fn error(body: &str) -> String {
    format!("{:#}", parse(body).unwrap_err())
}

#[test]
fn parses_items_and_comments() {
    let (_, (items, comment)) =
        line("  wait diagtool sctp.sack cum_tsn >= old.tsn  # comment").unwrap();
    assert_eq!(items.len(), 4);
    assert_eq!(
        items[3],
        Item::Field {
            key: "cum_tsn",
            op: ">=",
            value: "old.tsn"
        }
    );
    assert_eq!(comment, Some(" comment"));
    assert_eq!(
        line("# only a comment").unwrap().1,
        (vec![], Some(" only a comment"))
    );
    assert_eq!(line("").unwrap().1, (vec![], None));
}

#[test]
fn separates_description_steps_and_explanations() {
    let text = format!(
        "{HEADER}# What the\n# test shows.\n#\n# More.\n\n# Ignored.\n\n# Setup.\n{SETUP}\n\
             # First.\nsend diagtool sctp.data sid=0 as a   # trailing\n# Second.\n\
             send diagtool sctp.data sid=0 as b\n"
    );
    let spec = Spec::parse(&text).unwrap();
    assert_eq!(spec.description, ["What the test shows.", "More."]);
    let explanations: Vec<_> = spec.steps.iter().map(|s| s.explanation.join("|")).collect();
    assert_eq!(explanations, ["Setup.", "First.", "Second."]);
    let statement = &spec.steps[1].statements[0];
    assert_eq!(statement.source, "send diagtool sctp.data sid=0 as a");
    assert_eq!(statement.comment.as_deref(), Some("trailing"));
}

#[test]
fn defaults_to_one_stream_on_both_sides() {
    let explicit = format!("{HEADER}{SETUP}").replace("streams=3", "streams=1");
    let implicit = explicit.replace(" streams=1", "");
    let body = "hold diagtool sctp.data sid=0 as lost\n\
                send diagtool sctp.data sid=0 as next\n\
                send diagtool sctp.reconfig out_reset sids=0 last_tsn=next.tsn as reset\n\
                send testobj sctp.message sid=0 as answer\n\
                flood testobj sctp.message sid=0 as data until=done\nsync done\n";
    let short = body.replace(" sid=0", "").replace(" sids=0", "");
    let actions = |text: String| {
        Spec::parse(&text)
            .unwrap()
            .statements()
            .map(|s| s.action.clone())
            .collect::<Vec<_>>()
    };
    let expected = actions(format!("{explicit}{body}"));
    assert_eq!(actions(format!("{implicit}{short}")), expected);
    assert_eq!(actions(format!("{explicit}{short}")), expected);
    assert_eq!(actions(format!("{implicit}{body}")), expected);
    assert!(Spec::parse(&implicit.replace(" ext=reconfig", "")).is_ok());
    for streams in ["0", "65536", "1 streams=1"] {
        assert!(
            Spec::parse(&explicit.replace("streams=1", &format!("streams={streams}"))).is_err()
        );
    }
    for field in ["sid=1", "sids=1", "sid=65536", "sid=bad"] {
        let key = if field.starts_with("sids") {
            "sids=0"
        } else {
            "sid=0"
        };
        let invalid = body.replace(key, field);
        let err = Spec::parse(&format!("{implicit}{invalid}")).unwrap_err();
        assert!(format!("{err:#}").contains("0 to 0"));
    }
    for statement in [
        "send diagtool sctp.data as a",
        "hold diagtool sctp.data as a",
        "send testobj sctp.message as a",
        "flood testobj sctp.message as a until=done",
        "send diagtool sctp.data sid=0 as a\nsend diagtool sctp.reconfig out_reset last_tsn=a.tsn as r",
    ] {
        assert!(error(statement).contains("0 to 2"), "{statement}");
    }
}

#[test]
fn comparisons_are_only_for_measured_counts() {
    use Comparison::*;
    let status = "sync s\ncheck testobj sctp.status unack";
    let repeated = "send testobj sctp.message sid=0 as a\n\
                    wait diagtool sctp.data of=a rtx>=12\n\
                    observe diagtool until=sctp.heartbeat\ncheck diagtool sctp.data rtx";
    for (op, count) in [
        ("=", Eq(12)),
        ("!=", Ne(12)),
        ("<", Lt(12)),
        ("<=", Le(12)),
        (">", Gt(12)),
        (">=", Ge(12)),
    ] {
        let last = |text: String| {
            parse(&text)
                .unwrap()
                .statements()
                .last()
                .unwrap()
                .action
                .clone()
        };
        assert_eq!(
            last(format!("{status} {op} 12 # x")),
            Action::CheckUnacknowledged(count)
        );
        assert_eq!(
            last(format!("{repeated}{op}12 of=a # x")),
            Action::CheckRetransmissions {
                name: "a".into(),
                count
            }
        );
        if op != "=" {
            assert!(parse(&format!("send diagtool sctp.data sid{op}1 as a")).is_err());
        }
    }
    for value in ["-1", "bad", "18446744073709551616"] {
        assert!(parse(&format!("{status}={value} # x")).is_err());
        assert!(parse(&format!("{repeated}={value} of=a # x")).is_err());
    }
    assert!(parse(&format!("{status}=1 unack<=2 # x")).is_err());
    assert!(parse(&format!("{repeated}=1 rtx<=2 of=a # x")).is_err());
}

#[test]
fn counts_the_ssn_per_stream() {
    let spec = parse(
        "send diagtool sctp.data sid=1 as a\nsend diagtool sctp.data sid=1 as b\n\
             send diagtool sctp.data sid=2 as c\n\
             send diagtool sctp.reconfig out_reset sids=1 last_tsn=b.tsn as r\n\
             send diagtool sctp.data sid=1 as d\nsend diagtool sctp.data sid=1 ssn=7 as e\n\
             send diagtool sctp.data sid=1 unordered=on as g\n\
             send diagtool sctp.data sid=1 as f\n",
    )
    .unwrap();
    let numbers: Vec<_> = spec
        .statements()
        .filter_map(|s| match s.action {
            Action::SendData { ssn, .. } => Some(ssn),
            _ => None,
        })
        .collect();
    let ordered = |ssn| Some(ssn);
    assert_eq!(numbers[..5], [0, 1, 0, 0, 7].map(ordered));
    assert_eq!(numbers[5..], [None, Some(8)]);

    let unordered = "send diagtool sctp.data sid=1 as a unordered";
    assert!(error(&format!("{unordered}=on ssn=1")).contains("has no `ssn`"));
    assert!(error(&format!("{unordered}=off")).contains("can only be `on`"));
}

#[test]
fn reports_errors_with_line_numbers() {
    assert!(
        error("send diagtool sctp.dta sid=1")
            .contains("line 11: the diagtool cannot `send` `sctp.dta`")
    );
    assert!(
            error("\nsend diagtool sctp.data sid=1 sdi=1 as a")
                .contains("line 12: `sctp.data` has no field `sdi`, only `log`, `sid`, `ssn`, `unordered`, `size`, `path`")
        );
    assert!(error("send diagtool sctp.data sid=").contains("line 11: syntax error"));
    assert!(error("send diagtool sctp.data as a").contains("`sctp.data` needs `sid=…`"));
    assert!(error("send diagtool sctp.data sid=1").contains("needs a name"));
    assert!(error("send diagtool sctp.data sid=3 as a").contains("stream 3 does not exist"));
    assert!(error("send diagtool sctp.data sid=1 as Old").contains("not a valid name"));
    assert!(error("send diagtool sctp.data sid=1 as loop").contains("reserved"));
    assert!(error("send sctp.data sid=1").contains("expected `diagtool` or `testobj`"));
    assert!(error("throw diagtool sctp.data").contains("does not know the verb `throw`"));
    assert!(error("flood diagtool sctp.data").contains("does not know the verb `flood`"));
    assert!(error("send testobj sctp.data").contains("cannot `send` `sctp.data`"));
    assert!(error("wait diagtool sctp.sack cum_tsn>=x.tsn").contains("`x.tsn` is not the TSN"));
    assert!(error("wait diagtool sctp.sack cum_tsn=x.tsn").contains("`cum_tsn` needs `>=`"));
}

#[test]
fn checks_the_order_of_setup_and_actions() {
    assert!(error("setup testobj sctp.nodelay=on").contains("must be above `connect`"));
    let missing = |text: &str| format!("{:#}", Spec::parse(text).unwrap_err());
    let twice = "setup testobj role=server\nsetup testobj sctp.nodelay=on\n\
                     setup testobj sctp.nodelay=on";
    assert!(missing(&format!("{HEADER}{twice}")).contains("`sctp.nodelay` is already set"));
    assert!(missing(HEADER).contains("`connect diagtool` is missing"));
    assert!(missing(&format!("{HEADER}connect diagtool")).contains("role=server` is missing"));
    let late = format!("{HEADER}setup testobj sctp.nodelay=on\nsetup testobj role=server");
    assert!(missing(&late).contains("must be first"));
    assert!(missing(&late.replace("server", "client")).contains("must be first"));
    assert!(missing(&format!("{HEADER}setup testobj role=client")).contains("only be `server`"));
    assert!(missing(&format!("{HEADER}setup testobj server")).contains("<setting>=<value>"));
    assert!(missing(&format!("{HEADER}sync a")).contains("must come first"));
}

#[test]
fn a_message_can_be_held_back_until_the_end() {
    let hold = "hold diagtool sctp.data sid=0 as a\n";
    parse(hold).unwrap();
    let observe = "observe diagtool for=1s\n";
    let check = "check testobj no sctp.message of=a # x\n";
    let error = error(&format!("{hold}{observe}{check}"));
    assert!(error.contains("`a` is not a message the diagtool has sent"));
}

#[test]
fn knows_the_stack() {
    assert_eq!(parse("").unwrap().stack, Stack::Dcsctp);
    let other = format!("{HEADER}{SETUP}").replace("dcsctp", "usrsctp");
    assert_eq!(Spec::parse(&other).unwrap().stack, Stack::Usrsctp);
    let other = format!("{HEADER}{SETUP}").replace("dcsctp", "cppdcsctp");
    assert_eq!(Spec::parse(&other).unwrap().stack, Stack::Cppdcsctp);
    let error = |header: String| {
        let error = Spec::parse(&format!("{header}{SETUP}")).unwrap_err();
        format!("{error:#}")
    };
    let unknown = error(HEADER.replace("dcsctp", "lksctp"));
    assert!(unknown.contains("unknown implementation `lksctp`"));
    let missing = error(HEADER.replace("testobj dcsctp\n", ""));
    assert!(missing.contains("must end with `testobj usrsctp`"));
}

#[test]
fn knows_the_authors() {
    let parse = |authors: &str| {
        let header = HEADER.replace("testobj", &format!("{authors}testobj"));
        Spec::parse(&format!("{header}{SETUP}"))
    };
    assert_eq!(parse("").unwrap().authors, None);
    let spec = parse("authors Jane Doe and Claude Opus 5.6\n").unwrap();
    assert_eq!(
        spec.authors.as_deref(),
        Some("Jane Doe and Claude Opus 5.6")
    );
    assert!(parse("authors \n").is_err());
}

#[test]
fn knows_the_affected_version() {
    let parse = |version: &str, stack: &str| {
        let header = format!("affected {version}\ntestobj {stack}\n");
        let header = HEADER.replace("testobj dcsctp\n", &header);
        Spec::parse(&format!("{header}{SETUP}")).map_err(|error| format!("{error:#}"))
    };
    let commit = "47da144588680d084d8b3774320d5ac791fbf2be";
    for stack in Stack::ALL {
        let spec = parse(commit, &stack.to_string()).unwrap();
        let expected = Version::Commit(commit.to_owned());
        assert_eq!(spec.affected(stack), Some(&expected));
        let others = Stack::ALL.into_iter().filter(|other| *other != stack);
        assert!(
            others
                .into_iter()
                .all(|other| spec.affected(other).is_none())
        );
    }
    let spec = parse("0.9.5.0", "usrsctp").unwrap();
    let expected = Version::Release("0.9.5.0".to_owned());
    assert_eq!(spec.affected(Stack::Usrsctp), Some(&expected));
    for wrong in ["", "47da144", "master", "v0.1.18", "0.1.", "118"] {
        let error = parse(wrong, "dcsctp").unwrap_err();
        assert!(error.contains("expected a release"), "{wrong}: {error}");
    }
    let error = parse("0.1.18", "cppdcsctp").unwrap_err();
    assert!(error.contains("there are no releases"), "{error}");
}

#[test]
fn reserves_the_names_of_further_actors() {
    assert!(error("wait testobj2 sctp.dry").contains("`testobj2` is reserved"));
    assert!(error("wait diagtool2 sctp.abort").contains("`diagtool2` is reserved"));
    for name in ["testobj", "testobj2", "diagtool", "diagtool12"] {
        let send = format!("send diagtool sctp.data sid=0 as {name}");
        assert!(error(&send).contains("is reserved"), "{name}");
    }
    parse("send diagtool sctp.data sid=0 as testobject").unwrap();
}

#[test]
fn checks_paths() {
    let two = format!("{HEADER}{SETUP}")
        .replace("testobj dcsctp", "testobj usrsctp")
        .replace("streams=3", "streams=3 addrs=2")
        .replace(
            "setup diagtool",
            "setup testobj sctp.addrs=2\nsetup diagtool",
        );
    let parse_two = |body: &str| Spec::parse(&format!("{two}{body}"));
    let error_two = |body: &str| format!("{:#}", parse_two(body).unwrap_err());
    let spec = parse_two(
        "send diagtool sctp.data sid=0 as a\nsend diagtool sctp.data sid=0 as b path=2\n\
             send testobj sctp.message sid=0 as c\nstop diagtool path=1\n\
             wait diagtool sctp.data of=c path=2\nresume diagtool path=1\n\
             close diagtool sctp.shutdown\n",
    )
    .unwrap();
    assert!(spec.supports(Stack::Usrsctp) && !spec.supports(Stack::Dcsctp));
    let paths = spec.statements().filter_map(|s| match s.action {
        Action::SendData { path, .. } => Some(path),
        _ => None,
    });
    assert_eq!(paths.collect::<Vec<_>>(), [1, 2]);

    let send = "send diagtool sctp.data sid=0 as a";
    assert!(error(&format!("{send} path=2")).contains("`path` needs two addresses"));
    assert!(error("stop diagtool path=1").contains("`path` needs two addresses"));
    assert!(error_two(&format!("{send} path=3")).contains("path 3 does not exist"));
    assert!(error_two("hold diagtool sctp.data sid=0 as a path=2").contains("no field `path`"));
    assert!(error_two("resume diagtool path=1").contains("needs `stop diagtool path=1`"));
    assert!(error_two("stop diagtool path=1\nstop diagtool path=2").contains("has to work"));
    let stopped = format!("stop diagtool path=1\n{send}");
    assert!(error_two(&stopped).contains("path 1 does not work here"));
    parse_two(&format!("{stopped} path=2")).unwrap();
    let message = "send testobj sctp.message sid=0 as m\n";
    let wait = format!("{message}wait diagtool sctp.data of=m rtx>=1 path=2");
    assert!(error_two(&wait).contains("cannot be combined"));

    let observe = "observe diagtool until=sctp.heartbeat";
    let check = "check diagtool no sctp.data of=m # not sent";
    let observed = |start: &str, path: &str| -> Result<Option<usize>> {
        let spec = parse_two(&format!("{start}{message}sync a\n{observe}{path}\n{check}"))?;
        let observed = spec.statements().find_map(|s| match s.action {
            Action::Observe(Observation::Heartbeat { path }) => Some(path),
            _ => None,
        });
        Ok(observed.unwrap())
    };
    assert_eq!(observed("", "").unwrap(), None);
    assert_eq!(observed("", " path=2").unwrap(), Some(2));
    let stopped = "stop diagtool path=1\nsync stopped\n";
    assert_eq!(observed(stopped, "").unwrap(), None);
    assert_eq!(observed(stopped, " path=2").unwrap(), Some(2));
    assert!(observed(stopped, " path=1").is_err());
    let one = format!("{message}sync a\n{observe} path=1\n{check}");
    assert!(error(&one).contains("needs two addresses"));

    // The testobject must not be faster than the diagtool.
    for change in [
        "stop diagtool sctp.sack",
        "drop diagtool sctp.data of=m",
        "stop diagtool path=1",
    ] {
        let text = format!("{change}\n{message}");
        assert!(error_two(&text).contains("a `sync` is needed"));
        parse_two(&format!("{change}\nsync a\n{message}")).unwrap();
    }
    parse(&format!("stop diagtool sctp.sack\n{message}")).unwrap();

    let error = |text: &str| format!("{:#}", Spec::parse(text).unwrap_err());
    assert!(error(&two.replace(" addrs=2", "")).contains("need the same value"));
    let mixed = two.replace(" addrs=2", " addrs=ipv4,ipv6");
    assert!(error(&mixed).contains("need the same value"));
    let mixed = two.replace("addrs=2", "addrs=ipv4,ipv6");
    let spec = Spec::parse(&format!("{mixed}{send} path=2")).unwrap();
    assert_eq!(spec.addresses.list(), ["127.0.0.1", "::1"]);
    assert!(!spec.supports(Stack::Dcsctp));
    let ipv6 = two.replace("addrs=2", "addrs=ipv6");
    assert!(Spec::parse(&ipv6).unwrap().supports(Stack::Dcsctp));
    assert!(error(&format!("{ipv6}{send} path=1")).contains("needs two addresses"));
    assert!(error(&two.replace("addrs=2", "addrs=ipv6,ipv4")).contains("can only be `2`"));
    assert!(error(&two.replace("usrsctp", "dcsctp")).contains("dcsctp does not support"));
    assert!(error(&two.replace("sctp.addrs=2", "sctp.addrs=3")).contains("can only be `2`"));
}

#[test]
fn checks_log() {
    parse("stop diagtool sctp.sack log=off\nsync a log=on").unwrap();
    assert!(error("stop diagtool sctp.sack log=no").contains("`log` must be `on` or `off`"));
    assert!(error("wait testobj sctp.dry log=off").contains("has no field `log`"));
}

#[test]
fn checks_sync_points() {
    parse("flood testobj sctp.message sid=0 as x until=a\nsync a\n").unwrap();
    assert!(error("flood testobj sctp.message sid=0 as x until=a").contains("needs a `sync a`"));
    assert!(
        error("sync a\nflood testobj sctp.message sid=0 as x until=a").contains("already passed")
    );
    assert!(
        error("flood testobj sctp.message sid=0 as x until=a\nsync b\nsync a")
            .contains("busy until `sync a`")
    );
    assert!(error("sync a\nsync a").contains("line 12: sync point `a` already exists"));
    assert!(
        error("send diagtool sctp.data sid=0 as a\nwait testobj sctp.message of=a\nsync a")
            .contains("only reports messages")
    );
}

#[test]
fn checks_durations_and_sizes() {
    assert!(error("delay diagtool sctp.sack by=10").contains("`by` must be a duration"));
    assert!(error("delay diagtool sctp.sack by=10").contains("`sctp.rto`"));
    parse("delay diagtool sctp.sack by=sctp.rto/2").unwrap();
    for rto in ["sctp.rto", "1*sctp.rto"] {
        let spec = parse(&format!("delay diagtool sctp.sack by={rto}")).unwrap();
        let last = spec.statements().last().unwrap();
        let same = Action::SetSack(Sack::After(Time::RtoMultipliedBy(1)));
        assert_eq!(last.action, same);
    }
    assert!(error("delay diagtool sctp.sack by=sctp.rto/0").contains("must not contain 0"));
    assert!(error("delay diagtool sctp.sack by=x*sctp.rto").contains("must be a number"));
    for value in ["sctp.rto", "2*sctp.rto"] {
        let early = format!("setup testobj role=server\nsetup testobj sctp.heartbeat={value}");
        let early = Spec::parse(&format!("{HEADER}{early}")).unwrap_err();
        assert!(format!("{early:#}").contains("needs `setup testobj sctp.rto` above it"));
    }
    let itself = "setup testobj role=server\nsetup testobj sctp.rto=sctp.rto";
    let itself = Spec::parse(&format!("{HEADER}{itself}")).unwrap_err();
    assert!(format!("{itself:#}").ends_with("must be a duration such as `10ms` or `1s`"));
    let bytes = |text| size("x", text).map(|s| (s.number, s.kilo)).ok();
    assert_eq!(bytes("4096"), Some((4096, 0)));
    assert_eq!(bytes("2M"), Some((2, 2)));
    assert_eq!(bytes("2048M"), None);
    assert_eq!(bytes("big"), None);
}

#[test]
fn checks_the_size_of_the_receive_buffer() {
    let setup = |value| {
        let line = format!("setup testobj role=server\nsetup testobj sctp.rcvbuf={value}\n");
        let rest = "setup diagtool sctp.init streams=1\nconnect diagtool\n";
        Spec::parse(&format!("{HEADER}{line}{rest}"))
    };
    setup("1500").unwrap();
    setup("5K").unwrap();
    for value in ["1499", "1K", "0"] {
        let error = format!("{:#}", setup(value).unwrap_err());
        assert!(error.contains("line 7: `sctp.rcvbuf` must be at least 1500 bytes"));
    }
}

#[test]
fn checks_the_size_of_a_message() {
    let spec = parse(
        "hold diagtool sctp.data sid=1 as lost\n\
             send diagtool sctp.data sid=1 size=1400 as largest\n\
             send diagtool sctp.data sid=1 unordered=on size=8 as smallest\n\
             release diagtool lost\n",
    )
    .unwrap();
    let sizes: Vec<_> = spec
        .statements()
        .filter_map(|s| match s.action {
            Action::SendData { size, .. } => Some(size),
            _ => None,
        })
        .collect();
    assert_eq!(sizes, [None, Some(1400), Some(8)]);

    let size = |size| {
        error(&format!(
            "send diagtool sctp.data sid=1 size={size} as fill"
        ))
    };
    assert!(size("3").contains("must be at least 4, because the text starts with `fill`"));
    assert!(size("1401").contains("can be at most 1400"));
    assert!(size("1K").contains("`size` must be a number"));
    assert!(size("70000").contains("`size` must be a number"));
}

#[test]
fn checks_the_size_of_a_message_with_fragments() {
    let send = |fields| format!("send testobj sctp.message sid=1 {fields} as large\n");
    let sizes = ["size=5", "size=6000 max_rtx=0", "size=64K count=2"].map(|fields| {
        let setup = SETUP.replace("ext=reconfig", "ext=forward_tsn");
        let spec = Spec::parse(&format!("{HEADER}{setup}{}", send(fields))).unwrap();
        let action = spec.statements().last().unwrap().action.clone();
        match action {
            Action::Send { size, .. } => size.unwrap().bytes(),
            _ => panic!("no message"),
        }
    });
    assert_eq!(sizes, [5, 6000, 65536]);
    let size = |size| error(&send(size));
    assert!(size("size=4").contains("must be at least 5, because the text starts with `large`"));
    assert!(size("size=65537").contains("can be at most 64K"));
    assert!(size("size=1M").contains("can be at most 64K"));
    let drop = format!("drop diagtool sctp.data of=large\n{}", send("size=6000"));
    assert!(error(&drop).contains("`drop` cannot be combined"));
}

#[test]
fn checks_a_single_sack() {
    let start = "stop diagtool sctp.sack\nsend testobj sctp.message sid=1 as a\n";
    let wait = "wait diagtool sctp.data of=a\n";
    let sack = "send diagtool sctp.sack cum_tsn=a.tsn\n";
    let spec = parse(&format!("{start}{wait}{sack}{sack}")).unwrap();
    let action = &spec.statements().last().unwrap().action;
    assert_eq!(*action, Action::SendSack("a".to_owned()));

    assert!(error(&format!("{start}{sack}")).contains("`wait diagtool sctp.data of=a` must"));
    let needs_stop = "needs `stop diagtool sctp.sack` above it";
    for mode in [
        "resume diagtool sctp.sack",
        "delay diagtool sctp.sack by=1ms",
    ] {
        assert!(error(&format!("{start}{wait}{mode}\n{sack}")).contains(needs_stop));
    }
    let without_stop = "send testobj sctp.message sid=1 as a\n";
    assert!(error(&format!("{without_stop}{wait}{sack}")).contains(needs_stop));
    for value in ["a", "b.tsn", "own.tsn"] {
        let own = "send diagtool sctp.data sid=0 as own\n";
        let sack = format!("send diagtool sctp.sack cum_tsn={value}\n");
        let error = error(&format!("{start}{wait}{own}{sack}"));
        assert!(error.contains(&format!("`{value}` is not the TSN of a message")));
    }
}

#[test]
fn checks_interleaving() {
    let parse = |option: &str, ext: &str, body: &str| {
        let setup = SETUP.replace("role=server\n", &format!("role=server\n{option}"));
        let setup = setup.replace("ext=reconfig", ext);
        Spec::parse(&format!("{HEADER}{setup}{body}"))
    };
    let on = "setup testobj sctp.interleaving=on\n";
    assert!(parse(on, "ext=forward_tsn,idata", "").is_ok());
    for (option, ext) in [(on, "ext=forward_tsn"), ("", "ext=idata")] {
        let error = format!("{:#}", parse(option, ext, "").unwrap_err());
        assert!(error.contains("need each other"));
    }
    let error = |body| {
        let error = parse(on, "ext=forward_tsn,idata", body).unwrap_err();
        format!("{error:#}")
    };
    assert!(error("send diagtool sctp.data sid=0 as a").contains("only the testobject can"));
    let skip = "send testobj sctp.message sid=0 max_rtx=0 as a\n\
                    wait diagtool sctp.forward_tsn of=a\n\
                    check diagtool sctp.forward_tsn of=a ssn!=a.ssn # x";
    assert!(error(skip).contains("messages have no SSN"));
    let off = "setup testobj sctp.interleaving=off\n";
    let off = parse(off, "ext=idata", "").unwrap_err();
    assert!(format!("{off:#}").contains("can only be `on`"));
}

#[test]
fn checks_acknowledgements() {
    let modes = "stop diagtool sctp.sack\nresume diagtool sctp.sack\n\
                     delay diagtool sctp.sack by=10ms\ndelay diagtool sctp.sack until=rtx\n";
    let spec = parse(modes).unwrap();
    let modes: Vec<_> = spec
        .statements()
        .filter_map(|s| match &s.action {
            Action::SetSack(sack) => Some(sack.clone()),
            _ => None,
        })
        .collect();
    let delay = Time::Fixed(Duration::from_millis(10));
    assert_eq!(
        modes,
        [
            Sack::Never,
            Sack::Immediately,
            Sack::After(delay),
            Sack::AfterRetransmission
        ]
    );
    assert!(error("resume diagtool sctp.sack").contains("needs `stop` or `delay` above"));
    assert!(error("stop diagtool sctp.sack by=10ms").contains("has no field `by`"));
    for fields in ["", " until=dry", " by=10ms until=rtx"] {
        let delay = format!("delay diagtool sctp.sack{fields}");
        assert!(error(&delay).contains("needs `by=<time>` or `until=rtx`"));
    }
    assert!(error("set diagtool sctp.sack off").contains("does not know the verb `set`"));
}

#[test]
fn checks_whether_a_message_is_answered() {
    let send = "send diagtool sctp.data sid=0 as a\n";
    let observe = "observe diagtool for=sctp.rto\n";
    let check = "check diagtool no sctp.sack # x\n";
    let wait = "wait diagtool sctp.sack of=a\n";
    let next = "hold diagtool sctp.data sid=0 as b\nrelease diagtool b\n";
    // The same condition about a different message.
    let body = format!("{send}{wait}{observe}{check}{next}{observe}{check}");
    let spec = parse(&body).unwrap();
    let actions: Vec<_> = spec.statements().map(|s| &s.action).collect();
    assert!(actions.contains(&&Action::WaitSackOf("a".into())));
    assert!(actions.contains(&&Action::CheckNotAnswered("a".into())));
    assert_eq!(actions.last(), Some(&&Action::CheckNotAnswered("b".into())));
    assert!(error(&format!("{send}{observe}{check}{check}")).contains("already checked"));

    assert!(error(&format!("{send}{check}")).contains("directly above this check"));
    let heartbeat = "observe diagtool until=sctp.heartbeat\n";
    let until = error(&format!("{send}{heartbeat}{check}"));
    assert!(until.contains("`observe diagtool for=<time>` must be directly above"));
    assert!(
        error(&format!(
            "{send}{observe}check diagtool no sctp.sack of=a # x"
        ))
        .contains("`of`")
    );

    // Something else was sent last, or nothing at all.
    let reset = "send diagtool sctp.reconfig out_reset sids=0 last_tsn=a.tsn as r\n";
    let close = "close diagtool sctp.shutdown\n";
    for before in ["", &format!("{send}{reset}"), &format!("{send}{close}")] {
        let error = error(&format!("{before}{observe}{check}"));
        assert!(error.contains("about the last message"), "{error}");
    }
    // A message that is held back does not count.
    let hold = "hold diagtool sctp.data sid=1 as c\n";
    let spec = parse(&format!("{send}{hold}{observe}{check}release diagtool c\n")).unwrap();
    let answered = Action::CheckNotAnswered("a".into());
    assert!(spec.statements().any(|s| s.action == answered));

    // The message has to be sent, and there is only one way to name it.
    let held = "hold diagtool sctp.data sid=0 as a\nwait diagtool sctp.sack of=a\n";
    assert!(error(held).contains("`a` is not a message the diagtool has sent"));
    for fields in ["", " of=a cum_tsn>=a.tsn"] {
        let error = error(&format!("{send}wait diagtool sctp.sack{fields}"));
        assert!(error.contains("needs `of=<name>` or `cum_tsn>=<name>.tsn`"));
    }

    // A SACK can arrive on the path that does not work.
    let setup = "sctpoutlier 2\ntest demo\ntitle Demo\ntestobj usrsctp\n\n\
                     setup testobj role=server\nsetup testobj sctp.addrs=2\n\
                     setup diagtool sctp.init streams=1 addrs=2\nconnect diagtool\n";
    let observe = observe.replace("sctp.rto", "1s");
    let send = send.replace("as a", "as a path=2");
    let parse = |body: String| Spec::parse(&format!("{setup}{body}{observe}{check}"));
    let [stop, resume] = ["stop", "resume"].map(|verb| format!("{verb} diagtool path=1\n"));
    parse(send.clone()).unwrap();
    parse(format!("{stop}{resume}{send}")).unwrap();
    for body in [
        format!("{stop}{send}"),
        format!("{send}{stop}"),
        format!("{stop}{send}{resume}"),
    ] {
        let error = format!("{:#}", parse(body).unwrap_err());
        assert!(error.contains("could be lost"), "{error}");
    }
}

#[test]
fn checks_dropped_messages() {
    let drop = "drop diagtool sctp.data of=a,b\n";
    let send = "send testobj sctp.message sid=0 as a\nsend testobj sctp.message sid=0 as b\n";
    let spec = parse(&format!("{drop}{send}")).unwrap();
    let names = ["a", "b"].map(str::to_owned).to_vec();
    assert!(
        spec.statements()
            .any(|s| s.action == Action::Drop(names.clone()))
    );

    assert!(error(drop).contains("is not a message of the testobject"));
    assert!(error(&format!("{send}{drop}")).contains("above the line that sends `a`"));
    assert!(error("drop diagtool sctp.data of=a,b,c").contains("at most 2"));
    assert!(error("drop diagtool sctp.data").contains("needs `of=…`"));
    assert!(error(&format!("{drop}drop diagtool sctp.data of=c")).contains("already a `drop`"));
    for sack in [
        "stop diagtool sctp.sack\n",
        "delay diagtool sctp.sack until=rtx\n",
    ] {
        assert!(error(&format!("{drop}{sack}")).contains("cannot be combined with `drop`"));
        assert!(error(&format!("{sack}{drop}")).contains("cannot be combined with `stop`"));
    }
}

#[test]
fn checks_conditions() {
    let body = "send diagtool sctp.data sid=1 as a\n\
                    send diagtool sctp.reconfig out_reset sids=1 last_tsn=a.tsn as r\n\
                    wait diagtool sctp.reconfig_resp req=r.seq\n\
                    send testobj sctp.message sid=0 as m\nwait diagtool sctp.data of=m\nsync s\n";
    for condition in [
        "check diagtool sctp.reconfig_resp req=r.seq result=performed # x",
        "check diagtool sctp.reconfig_resp req=r.seq result = in_progress # x",
        "check testobj sctp.status unack>=1 # x",
        "observe diagtool until=sctp.heartbeat\ncheck diagtool no sctp.data rtx of=m # x",
        "observe diagtool until=sctp.heartbeat\ncheck diagtool sctp.data rtx of=m # x",
        "wait diagtool sctp.data of=m rtx>=1\nobserve diagtool until=sctp.heartbeat\n\
             check diagtool sctp.data rtx>=2 of=m # x",
        "observe diagtool until=sctp.heartbeat\ncheck diagtool no sctp.data of=m # x",
        "observe testobj until=sctp.ended\ncheck testobj no sctp.message of=a # x",
        "send diagtool sctp.data sid=0 as b\nobserve testobj until=sctp.message of=b\n\
             check testobj no sctp.message of=a # x",
    ] {
        parse(&format!("{body}{condition}\n")).unwrap();
    }
    let error = |condition: &str| error(&format!("{body}{condition}"));
    let result = "check diagtool sctp.reconfig_resp req=r.seq result";
    assert!(error(&format!("{result}=performed")).contains("needs a comment"));
    assert!(error(&format!("{result}=done # x")).contains("unknown result `done`"));
    assert!(
        error("check diagtool sctp.reconfig_resp req=a.seq result=performed # x")
            .contains("is not the number of a stream reset")
    );
    let observe = "observe diagtool until=sctp.heartbeat\n";
    for check in ["no sctp.data of=m", "sctp.data rtx of=m"] {
        assert!(error(&format!("check diagtool {check} # x")).contains("directly above this"));
    }
    let retransmitted = |rtx: &str| format!("{observe}check diagtool sctp.data {rtx} of=m # x");
    assert!(error("wait diagtool sctp.data of=m rtx>=0").contains("must be at least 1"));
    assert!(error("wait diagtool sctp.data of=m rtx=2").contains("`rtx` needs `>=`"));
    assert!(error(&retransmitted("rtx>1")).contains("of=m rtx>=1"));
    assert!(error(&retransmitted("rtx rtx>=1")).contains("does not know `rtx`"));
    // Every retransmission before the last one has to be awaited.
    for (above, times) in [("", 2), ("wait diagtool sctp.data of=m rtx>=1\n", 3)] {
        let check = format!("{above}{}", retransmitted(&format!("rtx>={times}")));
        let missing = format!("of=m rtx>={}` must be above", times - 1);
        assert!(error(&check).contains(&missing));
    }
    assert!(
        error(&retransmitted("rtx>=2").replace("check diagtool", "check diagtool no"))
            .contains("only knows `rtx` without a number")
    );
    // Without a number, it is the same as with 1.
    let last_action = |rtx: &str| {
        let spec = parse(&format!("{body}{}\n", retransmitted(rtx))).unwrap();
        format!("{:?}", spec.statements().last().unwrap().action)
    };
    assert_eq!(last_action("rtx"), last_action("rtx>=1"));
    assert!(error(&retransmitted("")).contains("needs `rtx`"));
    let other = "send testobj sctp.message sid=0 as n\n";
    let check = retransmitted("rtx").replace("of=m", "of=n");
    assert!(
        error(&format!("{other}{check}")).contains("`wait diagtool sctp.data of=n` must be above")
    );
    let not_sent = format!("{observe}check diagtool no sctp.data of=m # x");
    assert!(error(&not_sent.replace("of=m", "of=a")).contains("not a message of the testobject"));
    assert!(
        error(&format!("stop diagtool sctp.sack\n{not_sent}"))
            .contains("needs a `sync` directly above")
    );
    assert!(error("check testobj sctp.status unack>=1 # x\nsync t").contains("must be the last"));
    assert!(
        error("stop diagtool sctp.sack\ncheck testobj sctp.status unack>=1 # x")
            .contains("needs a `sync` directly above")
    );
}

#[test]
fn checks_partial_reliability() {
    let parse = |body: &str| {
        let setup = SETUP.replace("ext=reconfig", "ext=reconfig,forward_tsn");
        Spec::parse(&format!("{HEADER}{setup}{body}"))
    };
    let error = |body: &str| format!("{:#}", parse(body).unwrap_err());
    let send = "send testobj sctp.message sid=0 max_rtx=0 as a\n";
    let wait = "wait testobj sctp.send_failed\n";
    let substitute = "send testobj sctp.message sid=0 as b\n";
    let crash = "observe diagtool until=sctp.data of=b\ncheck testobj crash # x\n";
    parse(&format!("{send}{wait}{substitute}{crash}")).unwrap();

    assert!(super::tests::error(send).contains("needs `ext=forward_tsn`"));
    assert!(error(wait).contains("`max_rtx` or `max_lifetime` above"));
    for below in [
        "",
        "sync s\n",
        "stop diagtool sctp.sack\n",
        wait,
        &substitute.replace("as b", "count=2 as b"),
        &substitute.replace("as b", "max_rtx=0 as b"),
        &substitute.replace("as b", "max_lifetime=1s as b"),
    ] {
        assert!(error(&format!("{send}{wait}{below}")).contains("directly below it"));
    }
    for later in ["sync s\n", "wait testobj sctp.dry\n", wait] {
        let body = format!("{send}{wait}{substitute}{later}");
        assert!(error(&body).contains("can only send one message after"));
    }
    for other in [
        "wait testobj sctp.dry\n",
        "send testobj sctp.message sid=0 count=2 each=sctp.dry as c\n",
    ] {
        assert!(error(&format!("{send}{other}{wait}")).contains("cannot be combined"));
    }

    assert!(error(&format!("{send}check testobj crash of=a # x")).contains("no field `of`"));
    assert!(error(&format!("{send}check testobj crash # x")).contains("directly above this"));
    let early = format!("{send}{}sync s", crash.replace("of=b", "of=a"));
    assert!(error(&early).contains("must be the last"));
    assert!(error(crash).contains("`b` is not a message of the testobject"));
}

#[test]
fn checks_the_lifetime_of_a_message() {
    let parse = |lifetime: &str| {
        let setup = SETUP.replace("ext=reconfig", "ext=forward_tsn");
        let send = format!("send testobj sctp.message sid=0 max_lifetime={lifetime} as a\n");
        let wait = "wait testobj sctp.send_failed\nsend testobj sctp.message sid=0 as b\n";
        Spec::parse(&format!("{HEADER}{setup}{send}{wait}"))
    };
    for (text, time) in [
        ("5ms", Time::Fixed(Duration::from_millis(5))),
        ("2*sctp.rto", Time::RtoMultipliedBy(2)),
        // The RTO is 20 ms.
        ("sctp.rto/20", Time::RtoDividedBy(20)),
    ] {
        let spec = parse(text).unwrap();
        let expected = Some(Limit::Lifetime(time));
        assert!(
            spec.statements()
                .any(|s| matches!(&s.action, Action::Send { limit, .. } if *limit == expected))
        );
    }
    let error = |lifetime: &str| format!("{:#}", parse(lifetime).unwrap_err());
    for wrong in [
        "0ms",
        "sctp.rto/21",
        "180000*sctp.rto",
        "4294967295*sctp.rto",
    ] {
        assert!(error(wrong).contains("at least 1ms and less than one hour"));
    }
    assert!(error("3").contains("must be a duration"));
    assert!(error("5ms max_rtx=1").contains("cannot be combined"));
    let send = "send testobj sctp.message sid=0 max_lifetime=5ms as a\n";
    assert!(super::tests::error(send).contains("`max_lifetime` needs `ext=forward_tsn`"));
}

#[test]
fn checks_the_ssn_of_a_skipped_message() {
    let parse = |body: &str| {
        let setup = SETUP.replace("ext=reconfig", "ext=forward_tsn");
        Spec::parse(&format!("{HEADER}{setup}{body}"))
    };
    let error = |body: &str| format!("{:#}", parse(body).unwrap_err());
    let send = "send testobj sctp.message sid=0 max_rtx=0 as a\n";
    let other = "send testobj sctp.message sid=0 as b\n";
    let wait = "wait diagtool sctp.forward_tsn of=a\n";
    let check = "check diagtool sctp.forward_tsn of=a ssn!=a.ssn # x\n";
    parse(&format!("{send}{other}{wait}{check}")).unwrap();

    assert!(error(&format!("{send}{check}")).contains(&format!("`{}` must be", wait.trim())));
    assert!(error(wait).contains("`a` is not a message of the testobject"));
    let reliable = send.replace("max_rtx=0 ", "");
    assert!(error(&format!("{reliable}{wait}")).contains("it is never abandoned"));
    assert!(error(check).contains("`a` is not a message of the testobject"));
    let same_ssn = check.replace("!=", "=");
    assert!(error(&format!("{send}{same_ssn}")).contains("`ssn` needs `!=`"));
    for wrong in ["b.ssn", "a.tsn", "0"] {
        let check = check.replace("a.ssn", wrong);
        assert!(error(&format!("{send}{other}{check}")).contains("compared with `a.ssn`"));
    }
    assert!(error(&format!("{send}{wait}{check}{check}")).contains("only be checked once"));
    for body in [
        format!(
            "{}{wait}{check}",
            send.replace("max_rtx=0", "max_rtx=0 count=2")
        ),
        format!("{send}{wait}{check}{}", send.replace("as a", "as b")),
        format!(
            "{send}{wait}{check}{}",
            send.replace("max_rtx=0 as a", "max_lifetime=1s as b")
        ),
    ] {
        assert!(error(&body).contains("needs exactly one message with `max_rtx`"));
    }
}

#[test]
fn the_timeout_is_the_same_everywhere() {
    let seconds = TIMEOUT.as_secs();
    let code = format!("const TIMEOUT: Duration = Duration::from_secs({seconds});");
    assert!(include_str!("../base/diagtool_base.rs").contains(&code));
    let text = format!("waits at most {seconds}s for\n");
    assert!(include_str!("../LANGUAGE.md").contains(&text));
}

#[test]
fn checks_what_is_observed() {
    let parse = |body: &str| {
        let setup = SETUP.replace("ext=reconfig", "ext=forward_tsn");
        Spec::parse(&format!("{HEADER}{setup}{body}"))
    };
    let error = |body: &str| format!("{:#}", parse(body).unwrap_err());
    let observe = "observe diagtool for=sctp.rto/2\n";

    // A FORWARD-TSN
    let send = "drop diagtool sctp.data of=a,b\n\
                    send testobj sctp.message sid=0 max_rtx=0 as a\n\
                    send testobj sctp.message sid=0 max_rtx=0 as b\n";
    let wait = "wait diagtool sctp.data of=a\nwait diagtool sctp.data of=b\n";
    let check = "check diagtool no sctp.forward_tsn of=a # x\n";
    let both = format!("{check}{}", check.replace("of=a", "of=b"));
    let spec = parse(&format!("{send}{wait}{observe}{both}")).unwrap();
    let actions: Vec<_> = spec.statements().map(|s| &s.action).collect();
    assert!(actions.ends_with(&[
        &Action::Observe(Observation::For(Time::RtoDividedBy(2))),
        &Action::CheckNotSkipped("a".into()),
        &Action::CheckNotSkipped("b".into()),
    ]));
    assert!(error(&format!("{send}{wait}{check}")).contains("directly above this check"));
    assert!(error(&format!("{send}{observe}{check}")).contains("must be above `observe`"));
    for send in [
        send.replace("of=a,b", "of=b"),
        send.replace("max_rtx=0", "max_rtx=1"),
        send.replace("max_rtx=0", "max_lifetime=1s"),
        send.replace("max_rtx=0", "max_rtx=0 count=2"),
    ] {
        let error = error(&format!("{send}{wait}{observe}{check}"));
        assert!(error.contains("`a` needs `max_rtx=0`"), "{error}");
    }

    // A message of the diagtool
    let send = "send diagtool sctp.data sid=0 as a\n";
    let check = "check testobj no sctp.message of=a # x\n";
    let answer = "send testobj sctp.message sid=0 as b\n";
    parse(&format!("{send}{observe}{check}")).unwrap();
    parse(&format!("{answer}sync s\n{send}{observe}{check}")).unwrap();
    assert!(error(&format!("{send}{check}")).contains("directly above this check"));
    let received = format!("{send}wait testobj sctp.message of=a\n{check}");
    assert!(error(&received).contains("directly above this check"));
    let later = send.replace("as a", "as c");
    let until = "observe testobj until=sctp.message of=c\n";
    parse(&format!("{send}{later}{until}{check}")).unwrap();
    assert!(error(&format!("{later}{send}{until}{check}")).contains("sent before `c`"));
    let same = until.replace("of=c", "of=a");
    assert!(error(&format!("{send}{same}{check}")).contains("sent before `a`"));
    assert!(error(&format!("{answer}{send}{observe}{check}")).contains("`sync` is needed"));
    assert!(error(&format!("{send}{observe}{check}{answer}")).contains("only reports"));
    let hold = send.replace("send", "hold");
    assert!(error(&format!("{hold}{observe}{check}")).contains("has sent"));

    // Every condition needs an event that says something about it.
    let heartbeat = "observe diagtool until=sctp.heartbeat\n";
    assert!(error(&format!("{send}{heartbeat}{check}")).contains("directly above this check"));
    let sent = format!("{answer}sync s\n{observe}check diagtool no sctp.data of=b # x");
    assert!(error(&sent).contains("`observe diagtool until=sctp.heartbeat` must be"));
    let without = SETUP.replace("setup testobj sctp.heartbeat=5*sctp.rto\n", "");
    assert_ne!(without, SETUP);
    let without = Spec::parse(&format!("{HEADER}{without}{heartbeat}")).unwrap_err();
    assert!(format!("{without:#}").contains("needs `setup testobj sctp.heartbeat`"));

    assert!(error(&format!("{send}{observe}{check}{check}")).contains("already checked"));

    // A crash is possible at any time.
    let crash = "check testobj crash # x\n";
    let ended = "observe testobj until=sctp.ended\n";
    for observe in [observe, heartbeat, until, ended] {
        parse(&format!("{send}{later}{observe}{crash}")).unwrap();
    }
    assert!(error(&format!("{send}{crash}")).contains("directly above this check"));
    assert!(error(&format!("{send}{ended}{check}{crash}")).contains("cannot share"));

    // Nothing else can be below it.
    for next in ["", "sync s\n", observe, "close diagtool sctp.shutdown\n"] {
        assert!(error(&format!("{observe}{next}")).contains("directly below it"));
    }
    let reset = "send diagtool sctp.reconfig out_reset sids=0 last_tsn=a.tsn as r\n\
                     wait diagtool sctp.reconfig_resp req=r.seq\n";
    let result = "check diagtool sctp.reconfig_resp req=r.seq result=performed # x\n";
    assert!(error(&format!("{send}{reset}{observe}{result}")).contains("directly below it"));
    parse(&format!("{send}{reset}{observe}{result}{check}")).unwrap();
    for wrong in ["", " for=1s until=sctp.heartbeat", " until=sctp.ended"] {
        assert!(error(&format!("observe diagtool{wrong}")).contains("`observe diagtool` needs"));
    }
    for wrong in ["", " until=sctp.heartbeat"] {
        assert!(error(&format!("observe testobj{wrong}")).contains("`observe testobj` needs"));
    }
    let flood = "flood testobj sctp.message sid=0 as f until=s\n";
    assert!(error(&format!("{flood}{observe}")).contains("must be below `sync s`"));
    for wrong in ["0ms", "sctp.rto/21", "10001ms", "501*sctp.rto"] {
        let observe = observe.replace("sctp.rto/2", wrong);
        assert!(error(&format!("{send}{observe}{check}")).contains("at least 1ms"));
    }
}

#[test]
fn checks_extensions() {
    let error = |ext: &str| {
        let setup = SETUP.replace("ext=reconfig", ext);
        format!(
            "{:#}",
            Spec::parse(&format!("{HEADER}{setup}")).unwrap_err()
        )
    };
    assert!(error("ext=reconfig,reconfig").contains("occurs twice"));
    assert!(error("ext=reconfig,").contains("unknown extension ``"));
}

#[test]
fn rejects_other_versions_and_unsafe_text() {
    for (version, expected) in [("1", "expected 2"), ("3", "newer"), ("2.0", "expected 2")] {
        let other = format!("{HEADER}{SETUP}").replace("outlier 2", &format!("outlier {version}"));
        let error = format!("{:#}", Spec::parse(&other).unwrap_err());
        assert!(error.contains("is not supported") && error.contains(expected));
    }
    assert!(Spec::parse("test demo\n").is_err());
    assert!(error("# */ int x;").contains("not allowed"));
    assert!(error("# \u{202e}hidden").contains("only printable ASCII"));
}
