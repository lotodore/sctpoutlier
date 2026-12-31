// SPDX-License-Identifier: MIT OR Apache-2.0

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use super::*;
use crate::builder::spec_files;

/// Almost every statement, with names as long as possible.
const EVERYTHING: &str = include_str!("../testdata/everything.ospec.txt");
/// The statements that cannot be combined with some of the others.
const ABANDONED: &str = include_str!("../testdata/abandoned.ospec.txt");
/// The statements for tests with two paths.
const PATHS: &str = include_str!("../testdata/paths.ospec.txt");
/// The statements about fragments and message interleaving.
const INTERLEAVING: &str = include_str!("../testdata/interleaving.ospec.txt");

fn content(text: &str, stack: Stack, name: &str) -> String {
    let spec = Spec::parse(text).unwrap();
    let mut files = generate(&spec, stack, "test 01234567").into_iter();
    files.find(|file| file.name == name).unwrap().content
}

#[test]
fn the_first_line_names_the_authors() {
    let line = |authors: &str| {
        let mut spec = Spec::parse(ABANDONED).unwrap();
        spec.authors = (!authors.is_empty()).then(|| authors.to_owned());
        copyright(&spec)
    };
    let copyright = "sctpoutlier, Copyright (c) 2026 Lothar May";
    assert_eq!(line(""), copyright);
    assert_eq!(line("Lothar May"), copyright);
    let expected = format!("{copyright}, written with Claude Opus 5.6");
    assert_eq!(line("Lothar May and Claude Opus 5.6"), expected);
    for authors in ["Jane Doe and Claude Opus 5.6", "Lothar Mayer"] {
        assert_eq!(line(authors), format!("{copyright}, test by {authors}"));
    }
    assert_eq!(format_string(r#"a "b" {c} \"#), r#""a \"b\" {{c}} \\""#);
}

/// Every specification there is, for every stack it can run with.
fn all_variants() -> Vec<(Spec, Stack)> {
    let small = "sctpoutlier 2\ntest small\ntitle Small\ntestobj dcsctp\nsetup testobj role=server\n\
                     setup diagtool sctp.init streams=1\nconnect diagtool\n";
    let mut texts = [EVERYTHING, ABANDONED, PATHS, INTERLEAVING, small]
        .map(str::to_owned)
        .to_vec();
    // Fragments and interleaving change the same parts of the diagtool as other statements.
    let interleaving = small
        .replace(
            "role=server",
            "role=server\nsetup testobj sctp.interleaving=on",
        )
        .replace("init", "init ext=forward_tsn,idata");
    let send = "send testobj sctp.message sid=0 max_rtx=1 as a\n";
    let fragments =
        "send testobj sctp.message sid=0 size=3000 as b\nwait diagtool sctp.data of=b\n";
    let retransmission = "wait diagtool sctp.data of=a rtx>=1\n\
                              wait diagtool sctp.forward_tsn of=a\n\
                              observe diagtool for=1ms\ncheck testobj crash # x\n";
    let single_sack = "stop diagtool sctp.sack\nwait diagtool sctp.data of=a\n\
                           send diagtool sctp.sack cum_tsn=a.tsn\n";
    for rest in [
        send.to_owned(),
        format!("drop diagtool sctp.data of=a\n{send}{retransmission}"),
        format!("drop diagtool sctp.data of=a\n{send}{fragments}{retransmission}"),
        format!("delay diagtool sctp.sack until=rtx\n{send}{retransmission}"),
        format!("{send}{single_sack}"),
    ] {
        texts.push(format!("{interleaving}{rest}"));
    }
    let filled_up =
        "send diagtool sctp.data sid=0 size=1000 as c\nwait testobj sctp.message of=c\n";
    texts.push(format!("{small}{fragments}{filled_up}"));
    texts.push(format!("{small}{send}{single_sack}").replace(" max_rtx=1", ""));
    texts.push(format!("{PATHS}{fragments}"));
    // Unsigned comparisons with zero must also compile with warnings as errors.
    let setup = small.replace(
        "setup diagtool sctp.init streams=1",
        "setup testobj sctp.heartbeat=1s\nsetup diagtool sctp.init",
    );
    let mut counts = format!(
        "{setup}send testobj sctp.message as x\nwait diagtool sctp.data of=x\nobserve diagtool until=sctp.heartbeat\n"
    );
    for op in ["=", "!=", "<", "<=", ">", ">="] {
        counts.push_str(&format!("check diagtool sctp.data rtx{op}0 of=x # x\n"));
    }
    counts.push_str("check diagtool sctp.data rtx<=18446744073709551615 of=x # x\n");
    texts.push(format!(
        "{counts}sync measured\ncheck testobj sctp.status unack>=0 # x\n"
    ));
    for dir in [
        "selftests/reproduced",
        "selftests/not_reproduced",
        "selftests/error",
    ] {
        for file in spec_files(Path::new(dir)).unwrap() {
            texts.push(std::fs::read_to_string(file).unwrap());
        }
    }
    let mut variants = Vec::new();
    for (text, stack) in texts.iter().flat_map(|t| Stack::ALL.map(|s| (t, s))) {
        let spec = Spec::parse(text).unwrap();
        if spec.supports(stack) {
            variants.push((spec, stack));
        }
    }
    variants
}

#[test]
fn rust_code_is_formatted() {
    for (spec, stack) in all_variants() {
        for file in generate(&spec, stack, "test 01234567") {
            if file.name.ends_with(".rs") {
                check_format(&file.content);
            }
        }
    }
}

/// The compiler finds everything in the diagtool that is missing or not used. The
/// testobjects need an SCTP stack, so the self test compiles them. Without cargo, this
/// also makes sure that the diagtool does not use dcsctp.
#[test]
fn diagtool_contains_only_what_it_needs() {
    let dir = std::env::temp_dir().join(format!("sctpoutlier-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut all_errors = String::new();
    for (spec, stack) in all_variants() {
        for file in generate(&spec, stack, "test 01234567") {
            std::fs::write(dir.join(file.name), file.content).unwrap();
        }
        let output = Command::new("rustc")
            .args(["--edition", "2024", "--emit", "metadata", "-D", "warnings"])
            .arg("--out-dir")
            .arg(&dir)
            .arg(dir.join("diagtool.rs"))
            .output()
            .unwrap();
        if !output.status.success() {
            let errors = String::from_utf8_lossy(&output.stderr);
            all_errors += &format!("{} with {stack}: {errors}\n", spec.name);
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(all_errors.is_empty(), "{all_errors}");
}

/// A comment must not mention a function that this test does not contain.
#[test]
fn comments_only_mention_what_exists() {
    for (spec, stack) in all_variants() {
        let files = generate(&spec, stack, "test 01234567");
        let code = |file: &&File| file.name.ends_with(".rs") || file.name.contains(".c");
        let code: Vec<_> = files.iter().filter(code).collect();
        let lines = || code.iter().flat_map(|file| file.content.lines());
        let names = base::names_in(lines());
        for line in lines().filter(|line| !line.contains("SPEC:")) {
            let comment = &line[base::without_comment(line).len()..];
            let quoted = comment.split('`').skip(1).step_by(2);
            let called = comment
                .split("()")
                .filter_map(|text| text.rsplit([' ', '`']).next());
            let called = called.take(comment.matches("()").count());
            for name in quoted.chain(called) {
                let name = name.rsplit("::").next().unwrap_or_default();
                let exists = names.contains(name) || names.contains(&format!(".{name}"));
                assert!(exists, "{} has no {name}: {line}", spec.name);
            }
        }
    }
}

/// Makes sure that rustfmt would not change the code.
fn check_format(code: &str) {
    let mut rustfmt = Command::new("rustfmt")
        .args(["--edition", "2024"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = rustfmt.stdin.take().unwrap();
    stdin.write_all(code.as_bytes()).unwrap();
    drop(stdin);
    // Not `--check`, because its exit code is 0 if the code comes from stdin.
    let output = rustfmt.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), code);
}

#[test]
fn a_message_that_is_never_sent_only_has_a_name_if_it_is_used() {
    let code = |rest: &str| {
        let text = format!(
            "sctpoutlier 2\ntest small\ntitle Small\ntestobj dcsctp\n\
                 setup testobj role=server\nsetup testobj sctp.enable_stream_reset=on\n\
                 setup diagtool sctp.init ext=reconfig streams=1\nconnect diagtool\n\
                 hold diagtool sctp.data sid=0 as lost\n{rest}"
        );
        content(&text, Stack::Dcsctp, "diagtool.rs")
    };
    let call = "diagtool.data(0, 0, \"lost\");\n";
    assert!(code("").contains(&format!("is never sent.\n    {call}")));
    for rest in [
        "release diagtool lost\n",
        "send diagtool sctp.reconfig out_reset sids=0 last_tsn=lost.tsn as reset\n",
    ] {
        let code = code(rest);
        assert!(code.contains(&format!("    let lost = {call}")));
        assert!(!code.contains("is never sent"));
    }
}

#[test]
fn every_statement_is_quoted() {
    for text in [EVERYTHING, ABANDONED, PATHS, INTERLEAVING] {
        let spec = Spec::parse(text).unwrap();
        for (stack, testobject) in [
            (Stack::Usrsctp, "testobject.c"),
            (Stack::Dcsctp, "testobject.rs"),
            (Stack::Cppdcsctp, "testobject.cc"),
        ] {
            if !spec.supports(stack) {
                continue;
            }
            let diagtool = content(text, stack, "diagtool.rs");
            let testobject = content(text, stack, testobject);
            for statement in spec.statements() {
                let quote = format!(" SPEC: {}", statement.source);
                let action = &statement.action;
                let concerns_testobject = action.concerns_testobject();
                assert_eq!(testobject.contains(&quote), concerns_testobject, "{quote}");
                assert_eq!(diagtool.contains(&quote), !action.is_testobject_setup());
            }
        }
    }
}

#[test]
fn says_when_the_stack_is_a_different_one() {
    let hint = "The test was made for dcsctp";
    for name in ["README.md", "diagtool.rs"] {
        assert!(!content(EVERYTHING, Stack::Dcsctp, name).contains(hint));
        assert!(content(EVERYTHING, Stack::Usrsctp, name).contains(hint));
    }
}

#[test]
fn wraps_text() {
    assert_eq!(wrap("one two  three", 7), ["one two", "three"]);
    assert_eq!(wrap("incomprehensible", 5), ["incomprehensible"]);
    assert_eq!(
        wrap_paragraphs(&["a".into(), "b".into()], 9),
        ["a", "", "b"]
    );
    assert_eq!(sentence("usrsctp is slow"), "usrsctp is slow.");
    assert_eq!(sentence("it is slow."), "It is slow.");
}

#[test]
fn a_comparison_and_its_early_exit_are_distinct() {
    use Comparison::*;
    for (count, expression, settled) in [
        (Eq(12), "n == 12", "n > 12"),
        (Ne(12), "n != 12", "n > 12"),
        (Lt(12), "n < 12", "n >= 12"),
        (Le(12), "n <= 12", "n > 12"),
        (Gt(12), "n > 12", "n > 12"),
        (Ge(12), "n >= 12", "n >= 12"),
    ] {
        assert_eq!(compare_count("n", count), expression);
        assert_eq!(compare_count("n", decided_at(count)), settled);
    }
}

#[test]
fn short_forms_keep_the_original_quotes() {
    let source = "sctpoutlier 2\ntest short\ntitle Short\ntestobj dcsctp\n\
                  setup testobj role=server\nsetup diagtool sctp.init\nconnect diagtool\n\
                  send testobj sctp.message as a\nsync measured\n\
                  check testobj sctp.status unack<=12 # x\n";
    let diagtool = content(source, Stack::Dcsctp, "diagtool.rs");
    assert!(diagtool.contains("SPEC: setup diagtool sctp.init\n"));
    assert!(diagtool.contains("diagtool.connect(1)?"));
    assert!(diagtool.contains("diagtool.unacknowledged()? <= 12"));
    for (stack, file) in [
        (Stack::Usrsctp, "testobject.c"),
        (Stack::Dcsctp, "testobject.rs"),
        (Stack::Cppdcsctp, "testobject.cc"),
    ] {
        let code = content(source, stack, file);
        assert!(code.contains("SPEC: send testobj sctp.message as a"));
        assert!(code.contains("report_status("));
    }
}
