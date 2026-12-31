// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

#[test]
fn finds_the_addresses_of_linux() {
    let list = "\
           |-- 127.0.0.0
              /8 host LOCAL
           |-- 127.0.0.1
              /32 host LOCAL
";
    assert!(lists_address(list, "127.0.0.1"));
    assert!(!lists_address(list, "127.0.0.2"));
}

/// Running the self tests needs an SCTP stack. This at least finds mistakes in the
/// specifications, and a directory without any.
#[test]
fn all_specifications_are_valid() {
    for stack in Stack::ALL {
        let (tests, _) = all_selftests(stack).unwrap();
        for (_, expected) in SELFTESTS {
            assert!(tests.iter().any(|(_, e)| *e == expected));
        }
    }
}
