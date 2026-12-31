// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

/// A test that runs with every stack.
const SPEC: &str = "selftests/reproduced/deferred_reset.ospec.txt";

fn temp_dir(name: &str) -> PathBuf {
    env::temp_dir().join(format!("sctpoutlier-{name}-{}", std::process::id()))
}

#[test]
fn rejects_a_stack_without_multihoming() {
    let file = Path::new("selftests/not_reproduced/multihoming.ospec.txt");
    let error = Test::load_file(file, Some(Stack::Dcsctp), Path::new(GENERATED))
        .err()
        .unwrap();
    assert!(error.to_string().contains("dcsctp does not support"));
}

#[test]
fn finds_code_that_does_not_belong_to_a_specification() {
    let dir = temp_dir("check");
    let specs = dir.join(TESTSPECS);
    fs::create_dir_all(&specs).unwrap();
    let file = specs.join("deferred_reset.ospec.txt");
    fs::copy(SPEC, &file).unwrap();
    let test = Test::load_file(&file, None, &dir.join(GENERATED)).unwrap();
    let error = check_all(&specs).unwrap_err().to_string();
    assert!(error.contains(SPECS), "{error}");
    assert!(check_all(&dir).is_err());
    generate(&test).unwrap();
    check_all(&dir).unwrap();

    let other = test.code().with_file_name("removed");
    fs::create_dir(&other).unwrap();
    let error = check_all(&dir).unwrap_err().to_string();
    assert!(error.contains("does not belong"), "{error}");
    fs::remove_dir(&other).unwrap();

    fs::write(test.code().join("diagtool.rs"), "").unwrap();
    let error = check_all(&dir).unwrap_err().to_string();
    assert!(error.contains("diagtool.rs is not what"), "{error}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn unify_saves_what_is_used_without_it() {
    let dir = temp_dir("unify");
    let specs = dir.join(TESTSPECS);
    fs::create_dir_all(&specs).unwrap();
    let file = specs.join("delivery.ospec.txt");
    fs::copy("testdata/v1/selftests/delivery.ospec.txt", &file).unwrap();
    let root = dir.join(GENERATED);
    let old = Test::load_file(&file, None, &root).unwrap();
    assert_eq!(old.loaded.converted_from, Some(1));
    generate(&old).unwrap();
    check_all(&dir).unwrap();

    let before = fs::read_to_string(&file).unwrap();
    unify(&file, true).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
    unify(&file, false).unwrap();
    let after = fs::read_to_string(&file).unwrap();
    assert_eq!(after, old.loaded.text);

    // The code still belongs to the specification.
    let new = Test::load_file(&file, None, &root).unwrap();
    assert_eq!(new.loaded.converted_from, None);
    assert_eq!(new.loaded.id(), old.loaded.id());
    check_all(&dir).unwrap();
    unify(&file, false).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), after);

    fs::write(&file, after.replace('\n', "  \r\n")).unwrap();
    unify(&file, false).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), after);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn build_creates_the_code_of_a_cross_check() {
    let root = temp_dir("build");
    fs::create_dir_all(&root).unwrap();
    let file = root.join("deferred_reset.ospec.txt");
    let text = fs::read_to_string(SPEC).unwrap();
    fs::write(&file, text.replace("testobj dcsctp\n", "testobj usrsctp\n")).unwrap();
    let test = Test::load_file(&file, Some(Stack::Dcsctp), &root).unwrap();
    assert!(test.code().starts_with(root.join("crosscheck")));
    let options = Options {
        usrsctp: None,
        dcsctp: None,
        cppdcsctp: None,
        dry_run: true,
        deny_warnings: false,
    };
    build(&test, &options).unwrap();
    let changed = changed_files(&test.code(), &test.expected_files()).unwrap();
    assert!(changed.is_empty(), "{changed:?}");
    clean(&test).unwrap();
    assert!(!test.code().exists());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn compares_the_version_with_the_affected_one() {
    let found = |release: Option<&str>, commit: Option<&str>, edited| Found {
        release: release.map(str::to_owned),
        commit: commit.map(str::to_owned),
        edited,
    };
    let release = Version::Release("0.1.18".to_owned());
    let commit = Version::Commit("47da".to_owned());
    let installed = found(Some("0.1.18"), None, false);
    assert_eq!(installed.compare(&release), "found the same version number");
    assert_eq!(
        installed.compare(&commit),
        "found 0.1.18, its commit is unknown"
    );
    let edited = found(None, Some("47da"), true);
    assert_eq!(edited.compare(&commit), "found the same commit, but edited");
    assert_eq!(
        found(None, Some("b253"), false).compare(&commit),
        "found b253"
    );
    assert_eq!(
        found(Some("0.1.19"), None, false).compare(&release),
        "found 0.1.19"
    );
    let unknown = Found::default().compare(&release);
    assert_eq!(unknown, "the version found is unknown");
}

#[test]
fn finds_the_release_of_usrsctp() {
    let prefix = temp_dir("release");
    assert!(Found::usrsctp(&prefix).release.is_none());
    let dir = prefix.join("lib/pkgconfig");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("usrsctp.pc"), "Name: usrsctp\nVersion: 0.9.5.0\n").unwrap();
    assert_eq!(Found::usrsctp(&prefix).release.unwrap(), "0.9.5.0");
    fs::remove_dir_all(&prefix).unwrap();
}

#[test]
fn only_plain_text_is_published() {
    for dir in [
        "testdata",
        "selftests/reproduced",
        "selftests/not_reproduced",
    ] {
        for file in spec_files(Path::new(dir)).unwrap() {
            for stack in supported_stacks(&file).unwrap() {
                let test = Test::load_file(&file, Some(stack), Path::new(GENERATED)).unwrap();
                for file in test.expected_files() {
                    check_plain_text(&file.content).unwrap();
                }
            }
        }
    }
    for hidden in ["\u{202e}", "\u{200b}", "\0", "\u{1b}[2K", "\r"] {
        assert!(check_plain_text(hidden).is_err(), "{hidden:?}");
    }
}
