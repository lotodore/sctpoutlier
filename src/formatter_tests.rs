// SPDX-License-Identifier: MIT OR Apache-2.0

use std::fs;
use std::path::Path;

use super::*;
use crate::builder::spec_files;
use crate::converter::lines;

fn format_text(text: &str) -> String {
    format(&lines(text)).unwrap().1
}

#[test]
fn creates_columns() {
    let text = "sctpoutlier   2\n\
                    test  demo\n\
                    title A  title  \n\
                    authors  Jane Doe\n\
                    affected 0.1.18\n\
                    testobj dcsctp\n\n\n\
                    #  What the test shows. \n\n\
                    setup testobj role = server\n\
                    setup diagtool sctp.init ext=reconfig,forward_tsn streams=1#streams\n  \
                    connect    diagtool # connect\n\
                    # Explanation.\n\
                    send testobj sctp.message   sid=0 as a\n\
                    sync a_very_long_name log=off\n\n\
                    \
                    check testobj sctp.status unack >= 1 # x\n\n\n";
    let expected = "\
sctpoutlier 2
test     demo
title    A  title
authors  Jane Doe
affected 0.1.18
testobj  dcsctp

#  What the test shows.

setup   testobj   role=server
setup   diagtool  sctp.init ext=reconfig,forward_tsn streams=1   # streams
connect diagtool                                                 # connect
# Explanation.
send    testobj   sctp.message sid=0 as a
sync    a_very_long_name log=off

check   testobj   sctp.status unack>=1   # x
";
    assert_eq!(format_text(text), expected);
    assert_eq!(format_text(expected), expected);
}

#[test]
fn the_own_specifications_are_formatted() {
    for dir in [
        "testdata",
        "selftests/reproduced",
        "selftests/not_reproduced",
        "selftests/error",
    ] {
        for file in spec_files(Path::new(dir)).unwrap() {
            let text = fs::read_to_string(&file).unwrap();
            assert_eq!(format_text(&text), text, "{}", file.display());
        }
    }
}

#[test]
fn keeps_implicit_streams_and_formats_comparisons() {
    let source = "sctpoutlier 2\ntest short\ntitle Short\ntestobj dcsctp\n\
                  setup testobj role=server\nsetup diagtool sctp.init\nconnect diagtool\n\
                  send testobj sctp.message as a\nsync measured\n\
                  check testobj sctp.status unack != 10 # x\n";
    let formatted = format_text(source);
    assert!(formatted.contains("sctp.init\n"));
    assert!(formatted.contains("sctp.message as a\n"));
    assert!(formatted.contains("unack!=10"));
    assert_eq!(format_text(&formatted), formatted);
}
