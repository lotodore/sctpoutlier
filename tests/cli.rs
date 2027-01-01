// SPDX-License-Identifier: MIT OR Apache-2.0

//! Check the command line, including the destination and frequency of diagnostics.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

const UNDELIVERED: &str = include_str!("../selftests/reproduced/undelivered.ospec.txt");
const DEFERRED_RESET: &str = include_str!("../selftests/reproduced/deferred_reset.ospec.txt");

fn invoke(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cargo-outlier"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn outlier(dir: &Path, args: &[&str]) -> (String, String) {
    let output = invoke(dir, args);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{args:?}: {stderr}");
    (String::from_utf8(output.stdout).unwrap(), stderr)
}

fn outlier_error(dir: &Path, args: &[&str]) -> String {
    let output = invoke(dir, args);
    assert_eq!(output.status.code(), Some(2), "{args:?}");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn files_can_have_any_name_and_location() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("drafts")).unwrap();
    let file = "drafts/first try";
    let path = dir.join(file);
    let unformatted = UNDELIVERED.replace('\n', "  \n");
    fs::write(&path, &unformatted).unwrap();
    let absolute = path.to_str().unwrap();
    let (checked, _) = outlier(dir, &["check", file, absolute]);
    assert_eq!(checked.matches("test undelivered,").count(), 1);
    outlier(dir, &["unify", absolute]);
    assert_eq!(fs::read_to_string(&path).unwrap(), UNDELIVERED);

    let (generated, _) = outlier(dir, &["generate", file, absolute]);
    assert_eq!(generated.matches("id \"undelivered ").count(), 1);
    let code = dir.join("generated/testcode/dcsctp/undelivered/diagtool.rs");
    assert!(code.is_file());
    fs::write(&code, "").unwrap();
    let (build, warnings) = outlier(dir, &["build", "--dry-run", file, absolute]);
    assert_eq!(build.matches("--manifest-path").count(), 1);
    assert!(warnings.contains("cargo outlier generate 'drafts/first try'"));
    let error = outlier_error(dir, &["run", file, "--testobj", "usrsctp"]);
    assert!(error.contains("cargo outlier build 'drafts/first try' --testobj usrsctp"));

    fs::write(&path, unformatted).unwrap();
    let (saved, _) = outlier(dir, &["unify", file]);
    assert!(saved.contains("cargo outlier generate 'drafts/first try'"));
    outlier(dir, &["clean", file]);
    assert!(code.is_file() && path.is_file());
}

#[test]
fn a_test_name_is_only_used_if_it_is_a_file() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("testspecs")).unwrap();
    fs::write(dir.join("testspecs/undelivered.ospec.txt"), UNDELIVERED).unwrap();
    for command in ["check", "unify", "generate", "build", "run", "clean"] {
        let error = outlier_error(dir, &[command, "undelivered"]);
        assert!(
            error.contains("undelivered") && error.contains("file name"),
            "{error}"
        );
    }

    fs::write(dir.join("undelivered"), DEFERRED_RESET).unwrap();
    let (build, _) = outlier(dir, &["build", "--dry-run", "undelivered"]);
    assert!(build.contains("generated/testcode/dcsctp/deferred_reset/Cargo.toml"));
    assert!(!dir.join("generated/testcode/dcsctp/undelivered").exists());
}

#[test]
fn all_discovers_files_by_suffix_and_uses_their_headers() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let specs = dir.join("testspecs");
    fs::create_dir_all(specs.join("nested")).unwrap();
    fs::write(dir.join("outside.ospec.txt"), "not a specification").unwrap();
    fs::write(specs.join("nested/skip.ospec.txt"), "not a specification").unwrap();
    fs::write(specs.join(".draft.ospec.txt"), "draft").unwrap();
    fs::write(specs.join("other.ospec.txt"), UNDELIVERED).unwrap();
    fs::write(specs.join("ignored.txt"), "not a specification").unwrap();
    outlier(dir, &["check", "testspecs/other.ospec.txt"]);
    assert!(outlier_error(dir, &["check", "--all"]).contains("generated/testcode/"));
    outlier(dir, &["unify", "--all"]);
    outlier(dir, &["generate", "--all"]);
    outlier(dir, &["check", "--all"]);
    let (build, _) = outlier(dir, &["build", "--all", "--dry-run"]);
    assert!(build.contains("generated/testcode/dcsctp/undelivered/Cargo.toml"));
    let error = outlier_error(dir, &["run", "--all"]);
    assert!(error.contains("cargo outlier build testspecs/other.ospec.txt"));

    let bin = dir.join("generated/testbin/dcsctp");
    fs::create_dir_all(&bin).unwrap();
    let program = bin.join("undelivered-diagtool");
    fs::write(&program, "").unwrap();
    let error = outlier_error(dir, &["clean", "--all", "other"]);
    assert!(error.contains("files or --all"));
    let error = outlier_error(dir, &["clean", "--all", "--dry-run"]);
    assert!(error.contains("--dry-run"));
    assert!(program.is_file());
    outlier(dir, &["clean", "--all"]);
    assert!(!program.exists());
}

#[test]
fn hidden_specifications_require_an_explicit_path() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("testspecs")).unwrap();
    let file = "testspecs/.draft.ospec.txt";
    fs::write(dir.join(file), UNDELIVERED).unwrap();

    let (checked, _) = outlier(dir, &["check", file]);
    assert!(checked.contains("test undelivered,"));
    let (checked, _) = outlier(dir, &["check", "--all"]);
    assert!(checked.is_empty());
    for command in ["unify", "generate", "build", "run", "clean"] {
        let error = outlier_error(dir, &[command, "--all"]);
        assert!(
            error.contains("no specifications found"),
            "{command}: {error}"
        );
    }
}

#[test]
fn warns_once_for_a_test_without_checks() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let file = "selftests/not_reproduced/handshake.ospec.txt";
    let (stdout, stderr) = outlier(project, &["check", file, file]);
    assert_eq!(stdout.matches("sha256").count(), 1);
    assert!(!stdout.contains("warning"));
    assert_eq!(stderr.matches("warning:").count(), 1);
    assert!(stderr.contains(file) && stderr.contains("NOT REPRODUCED"));
}

#[test]
fn repeat_rejects_invalid_counts_before_loading_tests() {
    for value in ["0", "100001", "-1", "1.5", "4294967296"] {
        let error = outlier_error(Path::new("."), &["run", "demo", "--repeat", value]);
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

    let temp = tempdir().unwrap();
    let dir = temp.path();
    let file = "demo.ospec.txt";
    let expected = "sctpoutlier 2\ntest    demo\ntitle   Demo\n\
                    fixed   1.2.3\nflags   race\ntestobj usrsctp\n\n\
                    setup   testobj   role=server\nsetup   diagtool  sctp.init\nconnect diagtool\n";
    let input = expected.replace("   ", " ").replace("  ", " ");
    fs::write(dir.join(file), input).unwrap();
    for _ in 0..2 {
        outlier(dir, &["unify", file]);
        assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), expected);
    }
    let (stdout, _) = outlier(dir, &["check", file]);
    assert!(stdout.contains(&format!("sha256   {:x}", Sha256::digest(expected))));
}

#[test]
fn warns_on_original_lines_and_quotes_unexplained_conditions() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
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
    let (formatted, dry) = outlier(dir, &["unify", "--dry-run", file]);
    assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), input);
    assert!(formatted.contains("observe diagtool  until=sctp.heartbeat"));
    assert!(formatted.contains("rtx=1 of=a\n"));
    assert!(!formatted.contains("warning"));
    let (_, saved) = outlier(dir, &["unify", file]);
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

    let (_, warnings) = outlier(dir, &["generate", file]);
    assert_eq!(warnings.matches("warning:").count(), 2);
    let code = fs::read_to_string(dir.join("generated/testcode/dcsctp/demo/diagtool.rs")).unwrap();
    assert!(code.contains("// 1. Retransmitted.\n"));
    assert!(code.contains("// 2. check   diagtool  sctp.data rtx=1 of=a\n"));
    assert!(code.contains("// 3. check   diagtool  sctp.data rtx<=2 of=a\n"));
    assert!(code.contains("if a_retransmitted && a_rtx_eq_1 && a_rtx_le_2 {"));
    let (_, warnings) = outlier(dir, &["clean", file]);
    assert_eq!(warnings.matches("warning:").count(), 2);
}
