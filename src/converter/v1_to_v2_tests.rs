// SPDX-License-Identifier: MIT OR Apache-2.0

use std::fs;
use std::path::Path;

use super::*;
use crate::converter::lines;

fn convert_text(text: &str) -> Result<String> {
    let lines = convert(lines(text))?.into_iter();
    Ok(lines.map(|line| line.text + "\n").collect())
}

fn error(text: &str) -> String {
    convert_text(text).unwrap_err().to_string()
}

/// The columns are the job of the formatter, which may change later.
fn without_columns(text: &str) -> Vec<String> {
    let words = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ");
    text.lines().skip(1).map(words).collect()
}

/// These files never change, even if there are newer versions.
#[test]
fn converts_the_files_of_version_1() {
    for dir in ["", "selftests"] {
        for file in fs::read_dir(Path::new("testdata/v1").join(dir)).unwrap() {
            let file = file.unwrap().path();
            if file.is_dir() {
                continue;
            }
            let expected = Path::new("testdata/v1/converted").join(dir);
            let expected = expected.join(file.file_name().unwrap());
            let expected = fs::read_to_string(expected).unwrap();
            let converted = convert_text(&fs::read_to_string(&file).unwrap()).unwrap();
            assert_eq!(
                without_columns(&converted),
                without_columns(&expected),
                "{}",
                file.display()
            );
        }
    }
}

#[test]
fn conditions_share_an_observation() {
    let converted = convert_text(
        "check diagtool no sctp.data rtx of=a before sctp.heartbeat path = 1 # a\n\
             check diagtool sctp.data before sctp.heartbeat rtx >= 2 path=1 of=b # b\n\
             check diagtool no sctp.data rtx of=c before sctp.heartbeat # c\n\
             sync next\n\
             check diagtool no sctp.data of=d before sctp.heartbeat # d\n",
    );
    let expected = "observe diagtool until=sctp.heartbeat path=1\n\
                        check diagtool no sctp.data rtx of=a   # a\n\
                        check diagtool sctp.data rtx>=2 of=b   # b\n\
                        observe diagtool until=sctp.heartbeat\n\
                        check diagtool no sctp.data rtx of=c   # c\n\
                        sync next\n\
                        observe diagtool until=sctp.heartbeat\n\
                        check diagtool no sctp.data of=d   # d\n";
    assert_eq!(converted.unwrap(), expected);
}

#[test]
fn observes_the_delivery_of_a_later_message() {
    // "b" is held back and sent last, so "c" is not later than "b".
    let send = "hold diagtool sctp.data sid=0 as b\nsend diagtool sctp.data sid=1 as a\n\
                    send diagtool sctp.data sid=1 as c\nrelease diagtool b\n";
    let check = "check testobj no sctp.message of=a # a\n\
                     check testobj no sctp.message of=c # c\n";
    let checked = "check testobj no sctp.message of=a   # a\n\
                       check testobj no sctp.message of=c   # c\n";
    let observe = "observe testobj until=sctp.message of=b";

    let wait = "wait testobj sctp.message of=b # wait\n\n";
    let converted = convert_text(&format!("{send}{wait}{check}")).unwrap();
    assert_eq!(converted, format!("{send}{observe}   # wait\n{checked}"));

    // Something else is in between, so the wait remains.
    let wait = "wait testobj sctp.message of=b\nsync next\n";
    let converted = convert_text(&format!("{send}{wait}{check}")).unwrap();
    assert_eq!(converted, format!("{send}{wait}{observe}\n{checked}"));

    // Only the wait for "b" is of any use for "c".
    let wait = "wait testobj sctp.message of=b\nwait testobj sctp.message of=c\n";
    let converted = convert_text(&format!("{send}{wait}{check}")).unwrap();
    let expected = "wait testobj sctp.message of=b\n\
                        observe testobj until=sctp.message of=c\n\
                        check testobj no sctp.message of=a   # a\n\
                        observe testobj until=sctp.message of=b\n\
                        check testobj no sctp.message of=c   # c\n";
    assert_eq!(converted, format!("{send}{expected}"));
}

#[test]
fn waits_for_a_forward_tsn_above_an_observation() {
    let converted = convert_text(
        "# Explanation.\nwait testobj sctp.message of=a or sctp.ended\n\n\
             check diagtool sctp.forward_tsn of=b ssn!=b.ssn # b\n\
             check testobj no sctp.message of=a # a\n",
    );
    let expected = "# Explanation.\nwait diagtool sctp.forward_tsn of=b\n\
                        observe testobj until=sctp.ended\n\
                        check diagtool sctp.forward_tsn of=b ssn!=b.ssn   # b\n\
                        check testobj no sctp.message of=a   # a\n";
    assert_eq!(converted.unwrap(), expected);
}

#[test]
fn does_not_guess() {
    let wait = "sync a\nwait testobj sctp.message of=a or sctp.ended\n";
    let needs = "line 2: `or sctp.ended` needs `check testobj no sctp.message of=a`";
    assert!(error(wait).starts_with(needs));
    assert!(error(&format!("{wait}sync b\n")).starts_with(needs));
    let other = "check testobj no sctp.message of=b # b\n";
    assert!(error(&format!("{wait}{other}")).starts_with("line 3: `b` cannot be checked"));
    let heartbeat = "check diagtool no sctp.data rtx of=c before sctp.heartbeat # c\n";
    assert!(error(&format!("{wait}{heartbeat}")).starts_with("line 3: this condition"));
    let delay = "check diagtool sctp.forward_tsn of=a delay >= 1s # a\n";
    assert!(error(delay).contains("line 1: `delay>=` was never"));
}

#[test]
fn leaves_everything_else_unchanged() {
    let text = "title   A `check … before sctp.heartbeat`\n\
                    link    https://example.org/#check diagtool before sctp.heartbeat\n\n\
                    # check testobj crash before sctp.data of=a\n\
                    send  diagtool  sctp.data  sid = 0 as a     # x\n\n\n\
                    check   testobj   sctp.status unack>=1   # y\n";
    let expected = text.replace("check   testobj   sctp", "check testobj sctp");
    assert_eq!(convert_text(text).unwrap(), expected);
}
