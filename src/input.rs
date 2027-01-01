// SPDX-License-Identifier: MIT OR Apache-2.0

//! Finds and reads test specifications. The parser, test ID and generator all
//! use the same version of a file, even when it needs conversion.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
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

    pub fn load_for_unify(path: &Path) -> Result<Self> {
        Self::read(path, true)
    }

    /// Convert older versions on every command. Only `unify` also formats current files.
    fn read(path: &Path, unify: bool) -> Result<Self> {
        let input = match fs::read_to_string(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                bail!(
                    "{}: file not found. Please pass the file name of the test specification.",
                    path.display()
                )
            }
            result => result.with_context(|| format!("cannot read {}", path.display()))?,
        };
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

pub enum Selection {
    All,
    Paths(Vec<PathBuf>),
}

impl Selection {
    /// Keep the first spelling of each explicit path in command-line order.
    pub fn resolve(self) -> Result<Vec<PathBuf>> {
        let Self::Paths(mut files) = self else {
            let files = get_all_spec_files(Path::new(""))?;
            ensure!(!files.is_empty(), "no specifications found in {TESTSPECS}/");
            return Ok(files);
        };
        if files.len() > 1 {
            let mut seen = HashSet::new();
            files.retain(|path| seen.insert(path.canonicalize().unwrap_or_else(|_| path.clone())));
        }
        Ok(files)
    }
}

/// Only `--all` looks for specifications in `testspecs/`.
pub fn get_all_spec_files(root: &Path) -> Result<Vec<PathBuf>> {
    let testspecs = root.join(TESTSPECS);
    ensure!(
        testspecs.is_dir(),
        "there is no directory `{TESTSPECS}` here. SCTP tests, and how to write one: {SPECS}"
    );
    get_spec_files(&testspecs)
}

/// Specifications directly in a directory, sorted by name and excluding dotfiles.
pub fn get_spec_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name() else {
            continue;
        };
        let name = name.to_string_lossy();
        // Do not consider files which are hidden on some OS.
        if !name.starts_with('.') && name.ends_with(SPEC_SUFFIX) && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_spec_files_skips_dotfiles_and_sorts_visible_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        for name in [".draft.ospec.txt", ".ospec.txt", "._visible.ospec.txt"] {
            fs::write(dir.join(name), "draft").unwrap();
        }
        assert!(get_spec_files(dir).unwrap().is_empty());

        let nested = dir.join("nested.ospec.txt");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("skip.ospec.txt"), "").unwrap();
        let first = dir.join("first.ospec.txt");
        let visible = dir.join("visible.ospec.txt");
        fs::write(&visible, "").unwrap();
        fs::write(&first, "").unwrap();
        assert_eq!(get_spec_files(dir).unwrap(), [first, visible]);
    }
}
