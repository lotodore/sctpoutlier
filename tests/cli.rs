// SPDX-License-Identifier: MIT OR Apache-2.0

//! Check the command line, including the destination and frequency of diagnostics.

use std::fs;
use std::path::Path;
use std::process::Command;

fn outlier(dir: &Path, args: &[&str]) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-outlier"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{args:?}: {stderr}");
    (String::from_utf8(output.stdout).unwrap(), stderr)
}

#[test]
fn warns_once_for_a_test_without_checks() {
    let file = "selftests/not_reproduced/handshake.ospec.txt";
    let (stdout, stderr) = outlier(Path::new("."), &["check", file, file]);
    assert_eq!(stdout.matches("sha256").count(), 1);
    assert!(!stdout.contains("warning"));
    assert_eq!(stderr.matches("warning:").count(), 1);
    assert!(stderr.contains(file) && stderr.contains("NOT REPRODUCED"));
}

#[test]
fn repeat_rejects_invalid_counts_before_loading_tests() {
    for value in ["0", "100001", "-1", "1.5", "4294967296"] {
        let output = Command::new(env!("CARGO_BIN_EXE_cargo-outlier"))
            .args(["run", "demo", "--repeat", value])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains("--repeat") && error.contains("1 to 100000"),
            "{error}"
        );
        assert!(error.contains(&format!("`{value}`")), "{error}");
    }
}

#[test]
fn unify_preserves_optional_metadata_and_check_hashes_the_whole_file() {
    use sha2::{Digest, Sha256};

    let dir = std::env::temp_dir().join(format!("sctpoutlier-metadata-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = "demo.ospec.txt";
    let expected = "sctpoutlier 2\ntest    demo\ntitle   Demo\n\
                    fixed   1.2.3\nflags   race\nrepeat  50\ntestobj usrsctp\n\n\
                    setup   testobj   role=server\nsetup   diagtool  sctp.init\nconnect diagtool\n";
    let input = expected.replace("   ", " ").replace("  ", " ");
    fs::write(dir.join(file), input).unwrap();
    for _ in 0..2 {
        outlier(&dir, &["unify", file]);
        assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), expected);
    }
    let (stdout, _) = outlier(&dir, &["check", file]);
    assert!(stdout.contains(&format!("sha256   {:x}", Sha256::digest(expected))));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn warns_on_original_lines_and_quotes_unexplained_conditions() {
    let dir = std::env::temp_dir().join(format!("sctpoutlier-cli-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::create_dir(dir.join("testspecs")).unwrap();
    let file = "testspecs/demo.ospec.txt";
    let input = "sctpoutlier 1\ntest demo\ntitle Demo\ntestobj dcsctp\n\
                 setup testobj role=server\nsetup testobj sctp.heartbeat=1s\n\
                 setup diagtool sctp.init streams=1\nconnect diagtool\n\
                 send testobj sctp.message sid=0 as a\nwait diagtool sctp.data of=a\n\
                 check diagtool sctp.data rtx of=a before sctp.heartbeat # retransmitted\n\
                 check diagtool sctp.data rtx=1 of=a before sctp.heartbeat\n\
                 check diagtool sctp.data rtx<=2 of=a before sctp.heartbeat #   \n";
    fs::write(dir.join(file), input).unwrap();
    let (formatted, dry) = outlier(&dir, &["unify", "--dry-run", file]);
    assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), input);
    assert!(formatted.contains("observe diagtool  until=sctp.heartbeat"));
    assert!(formatted.contains("rtx=1 of=a\n"));
    assert!(!formatted.contains("warning"));
    let (_, saved) = outlier(&dir, &["unify", file]);
    assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), formatted);
    for stderr in [dry, saved] {
        assert_eq!(stderr.matches("warning:").count(), 2);
        for line in [12, 13] {
            assert!(
                stderr.contains(&format!("warning: {file}:{line}:")),
                "{stderr}"
            );
        }
    }

    let (_, warnings) = outlier(&dir, &["generate", "demo"]);
    assert_eq!(warnings.matches("warning:").count(), 2);
    let code = fs::read_to_string(dir.join("generated/testcode/dcsctp/demo/diagtool.rs")).unwrap();
    assert!(code.contains("// 1. Retransmitted.\n"));
    assert!(code.contains("// 2. check   diagtool  sctp.data rtx=1 of=a\n"));
    assert!(code.contains("// 3. check   diagtool  sctp.data rtx<=2 of=a\n"));
    assert!(code.contains("if a_retransmitted && a_rtx_eq_1 && a_rtx_le_2 {"));
    let (_, warnings) = outlier(&dir, &["clean", "demo"]);
    assert_eq!(warnings.matches("warning:").count(), 2);
    fs::remove_dir_all(dir).unwrap();
}
