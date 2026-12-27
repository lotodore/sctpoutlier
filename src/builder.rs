// SPDX-License-Identifier: MIT OR Apache-2.0

//! Writes the generated code to disk, builds the two programs of a test and collects the
//! files for a gist. The calls of the compilers and of cargo are the same as without this
//! program, and every call is printed.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

use crate::LoadedSpec;
use crate::converter::lines;
use crate::formatter::format as format_spec;
use crate::generator::{File, generate as generate_files, locked_dcsctp_release};
use crate::spec::{Addresses, DSL_VERSION, Stack, Version};

const TESTSPECS: &str = "testspecs";
const SPEC_SUFFIX: &str = ".ospec.txt";
const GENERATED: &str = "generated";
/// What `tools/build-cppdcsctp.sh` creates.
const CPPDCSCTP_LIB: &str = "lib/libcppdcsctp.a";

pub struct Options {
    pub usrsctp: Option<PathBuf>,
    /// Source code to use instead of the version in `Cargo.toml`.
    pub dcsctp: Option<PathBuf>,
    pub cppdcsctp: Option<PathBuf>,
    pub dry_run: bool,
    /// Warnings of the compilers in the code of a test are errors.
    pub deny_warnings: bool,
}

/// A test for one stack, and where its files are.
pub struct Test {
    loaded: LoadedSpec,
    spec_file: PathBuf,
    pub stack: Stack,
    /// Contains `testcode`, `crosscheck`, `testbin`, `testlog` and `gist`.
    root: PathBuf,
}

impl Test {
    /// Loads a test from `testspecs`, by default for the stack it was made for.
    pub fn load(name: &str, stack: Option<Stack>) -> Result<Self> {
        Self::load_file(&spec_file(name), stack, Path::new(GENERATED))
    }

    /// Loads a test for every stack it can run with.
    pub fn load_variants(name: &str) -> Result<Vec<Self>> {
        let stacks = supported_stacks(&spec_file(name))?;
        let variants = stacks.into_iter().map(|s| Self::load(name, Some(s)));
        variants.collect()
    }

    pub fn load_file(spec_file: &Path, stack: Option<Stack>, root: &Path) -> Result<Self> {
        let loaded = LoadedSpec::load(spec_file)?;
        let stack = stack.unwrap_or(loaded.spec.stack);
        ensure!(
            loaded.spec.supports(stack),
            "{} uses two addresses, which {stack} does not support",
            loaded.spec.name
        );
        Ok(Self {
            stack,
            loaded,
            spec_file: spec_file.to_path_buf(),
            root: root.to_path_buf(),
        })
    }

    pub fn name(&self) -> &str {
        &self.loaded.spec.name
    }

    pub fn addresses(&self) -> Addresses {
        self.loaded.spec.addresses
    }

    fn dir(&self, kind: &str) -> PathBuf {
        self.root.join(kind).join(self.stack.to_string())
    }

    /// Whether the test runs with a different stack than the one it was made for.
    fn is_cross_check(&self) -> bool {
        self.stack != self.loaded.spec.stack
    }

    /// Directory of the code. `testcode` only contains what belongs to the bug, that
    /// is the variant for the stack in the header of the specification.
    fn code(&self) -> PathBuf {
        let kind = match self.is_cross_check() {
            true => "crosscheck",
            false => "testcode",
        };
        self.dir(kind).join(self.name())
    }

    /// Path of the diagtool or the testobject.
    pub fn program(&self, side: &str) -> PathBuf {
        self.dir("testbin").join(format!("{}-{side}", self.name()))
    }

    /// Build directory of cargo. Every test needs its own one: cargo cannot tell the
    /// packages of the tests apart, because they have the same name.
    fn cargo_target(&self) -> PathBuf {
        self.dir("testbin").join(format!("{}-target", self.name()))
    }

    /// Path of the log that is kept for one kind of result.
    pub fn log_file(&self, result: &str) -> PathBuf {
        let file = format!("{}-{result}.log", self.name());
        self.dir("testlog").join(file)
    }

    /// The arguments of `cargo outlier` that select this test.
    pub fn arguments(&self) -> String {
        match self.is_cross_check() {
            true => format!("{} --testobj {}", self.name(), self.stack),
            false => self.name().to_owned(),
        }
    }

    /// Returns the code that belongs to the specification.
    fn expected_files(&self) -> Vec<File> {
        generate_files(&self.loaded.spec, self.stack, &self.loaded.id())
    }

    fn print_id(&self) {
        let (file, id) = (self.spec_file.display(), self.loaded.id());
        println!("spec     {file}  id \"{id}\"");
        self.loaded.print_conversion(&self.spec_file);
    }

    /// Prints whether the bug can be expected in the version that was found. Both answers
    /// are fine, because a test is also built with the fix.
    fn print_affected(&self, found: &Found) {
        if let Some(affected) = self.loaded.spec.affected(self.stack) {
            println!("affected {affected}, {}", found.compare(affected));
        }
    }
}

fn spec_file(name: &str) -> PathBuf {
    Path::new(TESTSPECS).join(format!("{name}{SPEC_SUFFIX}"))
}

/// The stacks a test can run with.
pub fn supported_stacks(spec_file: &Path) -> Result<Vec<Stack>> {
    let spec = LoadedSpec::load(spec_file)?.spec;
    let stacks = Stack::ALL.into_iter();
    Ok(stacks.filter(|stack| spec.supports(*stack)).collect())
}

/// The names of all tests in `testspecs`.
pub fn all_tests() -> Result<Vec<String>> {
    tests_in(Path::new(TESTSPECS))
}

pub fn all_spec_files() -> Result<Vec<PathBuf>> {
    spec_files(Path::new(TESTSPECS))
}

fn tests_in(dir: &Path) -> Result<Vec<String>> {
    let files = spec_files(dir)?;
    let names = files.iter().filter_map(|f| f.file_name()?.to_str());
    let names = names.filter_map(|name| name.strip_suffix(SPEC_SUFFIX));
    Ok(names.map(str::to_owned).collect())
}

/// All specifications in a directory, sorted by name.
pub fn spec_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let path = entry?.path();
        if path.to_string_lossy().ends_with(SPEC_SUFFIX) {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Checks that `testcode` contains every test exactly once, for the stack in its header,
/// and that it is what the generator creates. This also finds the code of a test that was
/// renamed or removed.
pub fn check_all(dir: &Path) -> Result<()> {
    let root = dir.join(GENERATED);
    let mut expected = Vec::new();
    for file in spec_files(&dir.join(TESTSPECS))? {
        let test = Test::load_file(&file, None, &root)?;
        let changed = changed_files(&test.code(), &test.expected_files())?;
        ensure!(
            changed.is_empty(),
            "{} is not what `cargo outlier generate {}` creates",
            changed[0].display(),
            test.arguments()
        );
        println!("ok       {}  id \"{}\"", file.display(), test.loaded.id());
        test.loaded.print_conversion(&file);
        expected.push(test.code());
    }
    for stack in Stack::ALL {
        let codes = root.join("testcode").join(stack.to_string());
        if !codes.is_dir() {
            continue;
        }
        for code in fs::read_dir(&codes)? {
            let code = code?.path();
            ensure!(
                expected.contains(&code),
                "{} does not belong to any test",
                code.display()
            );
        }
    }
    Ok(())
}

/// Converts a specification to the current version if necessary, and formats it. The code
/// of the test is not generated again.
pub fn unify(file: &Path, dry_run: bool) -> Result<()> {
    let loaded = LoadedSpec::load(file)?;
    let (_, text) =
        format_spec(&lines(&loaded.text)).with_context(|| file.display().to_string())?;
    if dry_run {
        // Only the specification itself goes to the standard output.
        eprintln!("spec     {}", file.display());
        print!("{text}");
        return Ok(());
    }
    if loaded.converted_from.is_none() && text == loaded.text {
        println!("ok       {}", file.display());
        return Ok(());
    }
    write(file, &text)?;
    if let Some(version) = loaded.converted_from {
        println!("done     converted from version {version} to {DSL_VERSION}");
    }

    let Some(dir) = file.parent().filter(|dir| dir.ends_with(TESTSPECS)) else {
        return Ok(());
    };
    let test = Test::load_file(file, None, &dir.with_file_name(GENERATED))?;
    let changed = changed_files(&test.code(), &test.expected_files());
    if test.code().is_dir() && !changed.is_ok_and(|files| files.is_empty()) {
        println!(
            "note     the code has to be generated again: `cargo outlier generate {}`",
            test.arguments()
        );
    }
    Ok(())
}

/// Writes the code of a test.
pub fn generate(test: &Test) -> Result<()> {
    test.print_id();
    let code = test.code();
    fs::create_dir_all(&code).with_context(|| format!("cannot create {}", code.display()))?;
    for file in test.expected_files() {
        write(&code.join(file.name), &file.content)?;
    }
    println!("done     {}", code.display());
    Ok(())
}

fn write(path: &Path, content: &str) -> Result<()> {
    fs::write(path, content).with_context(|| format!("cannot write {}", path.display()))?;
    println!("{:>5} lines  {}", content.lines().count(), path.display());
    Ok(())
}

/// Builds the programs of a test. Generates the code first if there is none yet.
pub fn build(test: &Test, options: &Options) -> Result<()> {
    let code = test.code();
    let arguments = test.arguments();
    if code.is_dir() {
        test.print_id();
    } else {
        generate(test)?;
    }
    // Only a warning, so that the code can be changed by hand for experiments.
    for path in changed_files(&code, &test.expected_files())? {
        eprintln!(
            "warning: {} is not what `cargo outlier generate {arguments}` creates",
            path.display()
        );
    }

    let diagtool = test.program("diagtool");
    let testobject = test.program("testobject");
    if !options.dry_run {
        fs::create_dir_all(test.dir("testbin"))?;
        // Remove first: macOS kills a signed binary that is overwritten in place.
        remove_if_present(&diagtool)?;
        remove_if_present(&testobject)?;
    }
    // With dcsctp, cargo is needed anyway and builds both programs.
    if test.stack != Stack::Dcsctp {
        let mut call = rust_call(&code, &diagtool);
        if options.deny_warnings {
            call.args(["-D", "warnings"]);
        }
        run("rust", &mut call, options.dry_run)?;
    }
    match test.stack {
        Stack::Usrsctp => {
            let prefix = find_usrsctp(options.usrsctp.as_deref())?;
            println!("usrsctp  {}", prefix.display());
            test.print_affected(&Found::usrsctp(&prefix));
            let mut call = c_call(&code, &prefix, &testobject);
            if options.deny_warnings {
                call.arg("-Werror");
            }
            run("c", &mut call, options.dry_run)?;
        }
        Stack::Dcsctp => {
            let target = test.cargo_target();
            let dir = options.dcsctp.as_deref().map(find_dcsctp).transpose()?;
            if let Some(dir) = &dir {
                println!("dcsctp   {}", dir.display());
            }
            test.print_affected(&Found::dcsctp(dir.as_deref()));
            // Only `cargo rustc` accepts arguments for the compiler, and only for one program
            // at a time. Otherwise it does the same.
            let calls: &[&[&str]] = match options.deny_warnings {
                true => &[
                    &["rustc", "--bin", "diagtool"],
                    &["rustc", "--bin", "testobject"],
                ],
                false => &[&["build"]],
            };
            for command in calls {
                let mut call = cargo_call(command, &code, &target);
                if let Some(dir) = &dir {
                    // Unlike a `[patch]`, this leaves `Cargo.toml` and `Cargo.lock` alone.
                    call.arg("--config").arg(format!("paths=[{dir:?}]"));
                }
                if options.deny_warnings {
                    // Only for the two programs, not for the crates.
                    call.args(["--", "-D", "warnings"]);
                }
                run("cargo", &mut call, options.dry_run)?;
            }
            if !options.dry_run {
                for (name, program) in [("diagtool", &diagtool), ("testobject", &testobject)] {
                    let built = target.join("release").join(name);
                    fs::copy(&built, program)
                        .with_context(|| format!("cannot copy {}", built.display()))?;
                }
            }
        }
        Stack::Cppdcsctp => {
            let prefix = find_cppdcsctp(options.cppdcsctp.as_deref())?;
            println!("cppdcsctp {}", prefix.display());
            test.print_affected(&Found::git(&prefix.join("src/webrtc")));
            let mut call = cpp_call(&code, &prefix, &testobject);
            if options.deny_warnings {
                call.arg("-Werror");
            }
            run("c++", &mut call, options.dry_run)?;
        }
    }

    if !options.dry_run {
        println!("done     {}, {}", diagtool.display(), testobject.display());
    }
    Ok(())
}

/// Deletes programs and logs, and the code of a cross-check.
pub fn clean(test: &Test) -> Result<()> {
    for side in ["diagtool", "testobject"] {
        remove_if_present(&test.program(side))?;
    }
    let target = test.cargo_target();
    if target.exists() {
        fs::remove_dir_all(&target)
            .with_context(|| format!("cannot remove {}", target.display()))?;
    }
    if test.is_cross_check() && test.code().exists() {
        fs::remove_dir_all(test.code())
            .with_context(|| format!("cannot remove {}", test.code().display()))?;
    }
    remove_logs(test)
}

pub fn remove_logs(test: &Test) -> Result<()> {
    for result in ["reproduced", "not-reproduced", "error"] {
        remove_if_present(&test.log_file(result))?;
    }
    Ok(())
}

fn remove_if_present(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path).with_context(|| format!("cannot remove {}", path.display()))?;
    }
    Ok(())
}

/// Finds files that differ from what the generator creates.
fn changed_files(code: &Path, expected: &[File]) -> Result<Vec<PathBuf>> {
    let mut changed = Vec::new();
    for file in expected {
        let path = code.join(file.name);
        let content = fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
        if content != file.content.as_bytes() {
            changed.push(path);
        }
    }
    Ok(changed)
}

/// Collects the files that are published for a test, and nothing else. They are
/// not uploaded.
pub fn gist(test: &Test) -> Result<()> {
    if let Some(version) = test.loaded.converted_from {
        // The hash in the code would not be the one of the published file.
        let file = test.spec_file.display();
        bail!(
            "{file} still has version {version} of the language, `cargo outlier unify {file}` converts it to {DSL_VERSION}"
        );
    }
    test.print_id();
    let expected = test.expected_files();
    let changed = changed_files(&test.code(), &expected)?;
    ensure!(
        changed.is_empty(),
        "{} is not what `cargo outlier generate {}` creates",
        changed[0].display(),
        test.arguments()
    );
    let mut files = vec![(
        format!("{}{SPEC_SUFFIX}", test.name()),
        test.loaded.text.clone(),
    )];
    files.extend(expected.into_iter().map(|f| (f.name.to_owned(), f.content)));
    files.sort();
    for (file, content) in &files {
        check_plain_text(content).with_context(|| file.clone())?;
    }

    let gist = test.dir("gist").join(test.name());
    fs::create_dir_all(&gist).with_context(|| format!("cannot create {}", gist.display()))?;
    for (file, _) in &files {
        remove_if_present(&gist.join(file))?;
    }
    if let Some(entry) = fs::read_dir(&gist)?.next() {
        bail!(
            "{} does not belong to the gist, please remove it",
            entry?.path().display()
        );
    }
    for (file, content) in &files {
        write(&gist.join(file), content)?;
    }
    println!("done     {}, nothing has been uploaded", gist.display());
    Ok(())
}

/// Makes sure that everything in a file is visible to its readers.
fn check_plain_text(content: &str) -> Result<()> {
    let unwanted = |c: &char| !(c.is_ascii_graphic() || " \n\t".contains(*c));
    match content.chars().find(unwanted) {
        Some(c) => bail!("contains the character {c:?}, only plain ASCII text is allowed"),
        None => Ok(()),
    }
}

fn find_usrsctp(given: Option<&Path>) -> Result<PathBuf> {
    let has_header = |prefix: &Path| prefix.join("include/usrsctp.h").is_file();
    let given = given
        .map(Path::to_path_buf)
        .or_else(|| env::var_os("USRSCTP_PREFIX").map(PathBuf::from));
    if let Some(prefix) = given {
        ensure!(
            has_header(&prefix),
            "no include/usrsctp.h in {}",
            prefix.display()
        );
        return Ok(prefix);
    }
    ["/usr/local", "/opt/homebrew", "/usr"]
        .into_iter()
        .map(PathBuf::from)
        .find(|prefix| has_header(prefix))
        .context("usrsctp not found, pass its location with --usrsctp <prefix>")
}

/// What is known about the version of an implementation. Often, it is not much.
#[derive(Default)]
struct Found {
    release: Option<String>,
    commit: Option<String>,
    /// Whether files of the commit have been edited.
    edited: bool,
}

impl Found {
    /// An installed usrsctp only knows its release, and only if its own build system has
    /// installed it. Commits after a release still have the number of this release.
    fn usrsctp(prefix: &Path) -> Self {
        let multiarch = format!("lib/{}-linux-gnu", env::consts::ARCH);
        let dirs = ["lib", "lib64", "libdata", &multiarch];
        let files = dirs.map(|dir| prefix.join(dir).join("pkgconfig/usrsctp.pc"));
        let text = files.iter().find_map(|file| fs::read_to_string(file).ok());
        let release = text.as_deref().and_then(|text| {
            let mut lines = text.lines();
            lines.find_map(|line| line.strip_prefix("Version:"))
        });
        Self {
            release: release.map(|release| release.trim().to_owned()),
            ..Self::default()
        }
    }

    fn dcsctp(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else {
            return Self {
                release: Some(locked_dcsctp_release().to_owned()),
                ..Self::default()
            };
        };
        let text = fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
        let mut lines = text.lines();
        let release = lines.find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"'));
        Self {
            release: release.map(str::to_owned),
            ..Self::git(dir)
        }
    }

    fn git(dir: &Path) -> Self {
        // Without this check, git would also look in the directories above.
        if !dir.join(".git").exists() {
            return Self::default();
        }
        let git = |args: &[&str]| {
            let output = Command::new("git").arg("-C").arg(dir).args(args).output();
            let output = output.ok().filter(|output| output.status.success())?;
            Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        };
        Self {
            release: None,
            commit: git(&["rev-parse", "HEAD"]),
            edited: git(&["status", "--short"]).is_some_and(|files| !files.is_empty()),
        }
    }

    fn compare(&self, affected: &Version) -> String {
        let (affected, found, same) = match affected {
            Version::Release(number) => (number, &self.release, "found the same version number"),
            Version::Commit(id) => (id, &self.commit, "found the same commit"),
        };
        let edited = if self.edited { ", but edited" } else { "" };
        match (found, &self.release) {
            (Some(found), _) if found == affected => format!("{same}{edited}"),
            (Some(found), _) => format!("found {found}{edited}"),
            (None, Some(release)) => format!("found {release}, its commit is unknown"),
            (None, None) => "the version found is unknown".to_owned(),
        }
    }
}

/// Checks the directory, because cargo ignores one that does not contain dcsctp.
fn find_dcsctp(given: &Path) -> Result<PathBuf> {
    let manifest = given.join("Cargo.toml");
    let text = fs::read_to_string(&manifest)
        .with_context(|| format!("cannot read {}", manifest.display()))?;
    ensure!(
        text.lines().any(|line| line.trim() == "name = \"dcsctp\""),
        "{} does not belong to dcsctp",
        manifest.display()
    );
    let dir = given.canonicalize();
    dir.with_context(|| format!("cannot find {}", given.display()))
}

/// There is no usual place for this library. The script is never started from here, because
/// people should read it first.
fn find_cppdcsctp(given: Option<&Path>) -> Result<PathBuf> {
    let prefix = given
        .map(Path::to_path_buf)
        .or_else(|| env::var_os("CPPDCSCTP_PREFIX").map(PathBuf::from))
        .context(
            "the location of cppdcsctp is missing, pass it with --cppdcsctp <directory>. \
             This script downloads and builds it: \
             https://github.com/lotodore/sctpoutlier/blob/main/tools/build-cppdcsctp.sh",
        )?;
    for file in ["include/net/dcsctp/public/dcsctp_socket.h", CPPDCSCTP_LIB] {
        ensure!(
            prefix.join(file).is_file(),
            "no {file} in {}, it has to be built with build-cppdcsctp.sh",
            prefix.display()
        );
    }
    Ok(prefix)
}

fn rust_call(code: &Path, output: &Path) -> Command {
    let mut rustc = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()));
    rustc
        .args(["--edition", "2024", "-O", "-o"])
        .arg(output)
        .arg(code.join("diagtool.rs"));
    rustc
}

/// `--locked` makes sure that cargo uses exactly the versions in `Cargo.lock`.
fn cargo_call(command: &[&str], code: &Path, target: &Path) -> Command {
    let mut cargo = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo
        .args(command)
        .args(["--release", "--locked", "--manifest-path"])
        .arg(code.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(target);
    cargo
}

/// An option of a C or C++ compiler with a path directly after it.
fn flag(flag: &str, path: PathBuf) -> OsString {
    let mut arg = OsString::from(flag);
    arg.push(path);
    arg
}

fn c_call(code: &Path, prefix: &Path, output: &Path) -> Command {
    // Some Linux distributions install 64 bit libraries to `lib64`.
    let lib64 = prefix.join("lib64");
    let has_library = |dir: &Path| {
        let names = ["libusrsctp.so", "libusrsctp.a"];
        names.iter().any(|name| dir.join(name).exists())
    };
    let lib = match has_library(&lib64) {
        true => lib64,
        false => prefix.join("lib"),
    };
    let mut cc = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()));
    cc.args(["-O2", "-Wall", "-Wextra", "-o"])
        .arg(output)
        .args([code.join("testobject.c"), code.join("testobject_base.c")])
        .arg(flag("-I", prefix.join("include")))
        .arg(flag("-L", lib.clone()))
        .arg(flag("-Wl,-rpath,", lib))
        .args(["-lusrsctp", "-lpthread"]);
    cc
}

/// `-isystem` hides warnings about the headers of WebRTC, not those about the test.
fn cpp_call(code: &Path, prefix: &Path, output: &Path) -> Command {
    let mut cpp = Command::new(env::var_os("CXX").unwrap_or_else(|| "c++".into()));
    cpp.args(["-std=c++20", "-O2", "-Wall", "-Wextra", "-o"])
        .arg(output)
        .args([code.join("testobject.cc"), code.join("testobject_base.cc")])
        .arg("-isystem")
        .arg(prefix.join("include"))
        .arg(flag("-L", prefix.join("lib")))
        .args(["-lcppdcsctp", "-lpthread"]);
    if cfg!(target_os = "macos") {
        cpp.args(["-framework", "CoreFoundation"]);
    }
    cpp
}

fn run(label: &str, command: &mut Command, dry_run: bool) -> Result<()> {
    let mut text = command.get_program().to_string_lossy().into_owned();
    for arg in command.get_args() {
        text.push(' ');
        text.push_str(&arg.to_string_lossy());
    }
    println!("{label:<8} {text}");
    if dry_run {
        return Ok(());
    }
    let status = command
        .status()
        .with_context(|| format!("cannot start `{text}`"))?;
    if !status.success() {
        bail!("{label} build failed ({status})");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
        let error = gist(&old).unwrap_err().to_string();
        assert!(error.contains("still has version 1"), "{error}");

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
        gist(&new).unwrap();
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
}
