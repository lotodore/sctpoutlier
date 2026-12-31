// SPDX-License-Identifier: MIT OR Apache-2.0

//! Converts specifications from older versions of the language to the current one, the
//! only one that the parser knows.
//!
//! There is one converter for every step from a version to the next. Older files pass
//! through several of them. Only the final result is parsed.

mod v1_to_v2;

use anyhow::{Context, Result};

use crate::spec::{DSL_VERSION, check_characters};

/// A line of a specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The number of the line in the file, for error messages. A line that has been
    /// inserted has the number of the one it was made from.
    pub number: usize,
    pub text: String,
}

/// Converts the lines of a specification to the next version, except for the first line.
type Converter = fn(Vec<Line>) -> Result<Vec<Line>>;

/// The first one converts from version 1 to 2, and so on. A new version of the language
/// does not compile without a converter.
const CONVERTERS: [Converter; DSL_VERSION as usize - 1] = [v1_to_v2::convert];

pub fn lines(text: &str) -> Vec<Line> {
    let lines = text.lines().zip(1..);
    lines
        .map(|(text, number)| Line {
            number,
            text: text.to_owned(),
        })
        .collect()
}

/// The version of a specification if it has to be converted. Anything else that is wrong
/// with the first line is left to the parser.
pub fn old_version(text: &str) -> Option<u32> {
    let (keyword, version) = text.lines().next()?.split_once(' ')?;
    let version = version.trim().parse().ok()?;
    (keyword == "sctpoutlier" && (1..DSL_VERSION).contains(&version)).then_some(version)
}

/// Converts a specification of an older version to the current one.
pub fn convert(text: &str, version: u32) -> Result<Vec<Line>> {
    let mut lines = lines(text);
    check_characters(&lines)?;
    for (converter, from) in CONVERTERS.iter().zip(1..).skip(version as usize - 1) {
        lines = converter(lines)
            .with_context(|| format!("cannot convert version {from} to {}", from + 1))?;
        lines[0].text = format!("sctpoutlier {}", from + 1);
    }
    Ok(lines)
}

#[cfg(test)]
#[path = "converter_tests.rs"]
mod tests;
