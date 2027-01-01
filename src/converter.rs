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
mod tests {
    use std::path::Path;

    use super::*;
    use crate::input::{LoadedSpec, get_spec_files};
    use crate::spec::Spec;

    #[test]
    fn recognizes_old_versions() {
        assert_eq!(old_version("sctpoutlier 1\ntest demo\n"), Some(1));
        assert_eq!(old_version("sctpoutlier   1 \n"), Some(1));
        for other in ["2", "3", "0", "-1", "1.0", "x", ""] {
            assert_eq!(old_version(&format!("sctpoutlier {other}\n")), None);
        }
        assert_eq!(old_version("outlier 1\n"), None);
        assert_eq!(old_version(""), None);
    }

    /// Every old file has to be valid in the current version, whichever that is.
    #[test]
    fn converts_all_old_files_to_the_current_version() {
        for version in 1..DSL_VERSION {
            let dir = format!("testdata/v{version}");
            let dir = Path::new(&dir);
            let mut files = get_spec_files(dir).unwrap();
            files.extend(get_spec_files(&dir.join("selftests")).unwrap());
            assert!(!files.is_empty());
            for file in files {
                let loaded = LoadedSpec::load(&file).unwrap_or_else(|e| panic!("{e:#}"));
                assert_eq!(loaded.converted_from, Some(version), "{}", file.display());
            }
        }
    }

    #[test]
    fn diagnostics_use_the_line_in_the_original_file() {
        // Two lines are inserted above the mistake.
        let text = "sctpoutlier 1\ntest demo\ntitle Demo\ntestobj dcsctp\n\n\
                    setup testobj role=server\nsetup testobj sctp.heartbeat=1s\n\
                    setup diagtool sctp.init streams=1\nconnect diagtool\n\
                    send testobj sctp.message sid=0 as a\nwait diagtool sctp.data of=a\n\
                    check diagtool sctp.data rtx of=a before sctp.heartbeat # x\n\
                    wait diagtool sctp.data of=a rtx>=1\n\
                    check diagtool sctp.data rtx>=2 of=a before sctp.heartbeat # y\n\
                    wait diagtool sctp.dta of=a\n";
        let error = format!(
            "{:#}",
            Spec::parse_lines(&convert(text, 1).unwrap()).unwrap_err()
        );
        assert!(error.starts_with("line 15: "), "{error}");
        // The second check needs a warning on line 14, even after both insertions.
        let text = text.replace("sctp.dta", "sctp.data").replace(" # y", "");
        let spec = Spec::parse_lines(&convert(&text, 1).unwrap()).unwrap();
        let check = spec
            .statements()
            .find(|s| s.action.is_check() && s.comment.is_none())
            .unwrap();
        assert_eq!(check.line, 14);
        assert!(convert("sctpoutlier 1\n# \t", 1).is_err());
    }
}
