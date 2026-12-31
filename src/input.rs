// SPDX-License-Identifier: MIT OR Apache-2.0

//! Finds and reads test specifications. The parser, test ID and generator all
//! use the same version of a file, even when it needs conversion.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

use crate::spec::{DSL_VERSION, Spec};
use crate::{converter, formatter};

pub const TESTSPECS: &str = "testspecs";
const SPEC_SUFFIX: &str = ".ospec.txt";
const SPECS: &str = "https://github.com/lotodore/sctpoutlier-specs";
/// How much of the hash the generated code contains.
const HASH_DIGITS: usize = 8;

pub struct LoadedSpec {
    pub spec: Spec,
    /// The text of the file. After a conversion, it is what `unify` would save.
    pub text: String,
    /// Whether conversion or formatting changed the file contents.
    pub changed: bool,
    sha256: String,
    /// The version of the language in the file, if it is not the current one.
    pub converted_from: Option<u32>,
}

impl LoadedSpec {
    pub fn load(path: &Path) -> Result<Self> {
        Self::read(path, false)
    }

    pub fn for_unify(path: &Path) -> Result<Self> {
        Self::read(path, true)
    }

    /// Convert older versions on every command. Only `unify` also formats current files.
    fn read(path: &Path, unify: bool) -> Result<Self> {
        let input =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let converted_from = converter::old_version(&input);
        let lines = match converted_from {
            Some(version) => {
                converter::convert(&input, version).with_context(|| path.display().to_string())?
            }
            None => converter::lines(&input),
        };
        let spec = Spec::parse_lines(&lines).with_context(|| match converted_from {
            Some(version) => format!(
                "{}: converted from version {version} to {DSL_VERSION}",
                path.display()
            ),
            None => path.display().to_string(),
        })?;
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let expected = format!("{}{SPEC_SUFFIX}", spec.name);
        ensure!(
            file == expected,
            "{}: the file name must be `{expected}`",
            path.display()
        );
        spec.print_warnings(path);
        let formatted = (unify || converted_from.is_some()).then(|| formatter::format(&lines));
        let changed = formatted.as_ref().is_some_and(|text| text != &input);
        let text = formatted.unwrap_or(input);
        // Verify changed text and use its spelling for quotes in the generated code.
        let spec = if changed {
            let after = Spec::parse(&text).with_context(|| path.display().to_string())?;
            ensure!(
                after == spec,
                "{}: formatting would change the meaning, this is a mistake in sctpoutlier",
                path.display()
            );
            after
        } else {
            spec
        };
        let sha256 = Sha256::digest(&text)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok(Self {
            spec,
            text,
            changed,
            sha256,
            converted_from,
        })
    }

    /// Connects the generated code with the exact text of the specification.
    pub fn id(&self) -> String {
        format!("{} {}", self.spec.name, &self.sha256[..HASH_DIGITS])
    }

    pub fn print_conversion(&self, path: &Path) {
        if let Some(version) = self.converted_from {
            println!(
                "note     {} has been converted from version {version} to {DSL_VERSION}, `cargo outlier unify` saves this",
                path.display()
            );
        }
    }
}

/// Checks one file without comparing its generated code.
pub fn check(path: &Path) -> Result<()> {
    let loaded = LoadedSpec::load(path)?;
    println!(
        "ok       {}  test {}, {} statements",
        path.display(),
        loaded.spec.name,
        loaded.spec.statements().count()
    );
    loaded.print_conversion(path);
    let of = match loaded.converted_from {
        Some(_) => " (of the converted text)",
        None => "",
    };
    println!("sha256   {}{of}", loaded.sha256);
    Ok(())
}

/// Keep the first occurrence of each input in command-line order.
pub fn deduplicate(names: &mut Vec<String>, by_path: bool) {
    if names.len() < 2 {
        return;
    }
    let mut inputs = HashSet::new();
    names.retain(|name| {
        let path = Path::new(name);
        let key = if by_path {
            path.canonicalize().unwrap_or_else(|_| path.to_owned())
        } else {
            path.to_owned()
        };
        inputs.insert(key)
    });
}

/// The specifications in the current directory (an empty path) or in another one.
fn testspecs_in(dir: &Path) -> Result<PathBuf> {
    let testspecs = dir.join(TESTSPECS);
    ensure!(
        testspecs.is_dir(),
        "there is no directory `{TESTSPECS}` here. SCTP tests, and how to write one: {SPECS}"
    );
    Ok(testspecs)
}

pub fn spec_file(name: &str) -> Result<PathBuf> {
    Ok(testspecs_in(Path::new(""))?.join(format!("{name}{SPEC_SUFFIX}")))
}

/// The names of all tests in `testspecs`.
pub fn all_tests() -> Result<Vec<String>> {
    let files = all_spec_files(Path::new(""))?;
    let names = files.iter().filter_map(|f| f.file_name()?.to_str());
    let names = names.filter_map(|name| name.strip_suffix(SPEC_SUFFIX));
    Ok(names.map(str::to_owned).collect())
}

pub fn all_spec_files(root: &Path) -> Result<Vec<PathBuf>> {
    spec_files(&testspecs_in(root)?)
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
