// SPDX-License-Identifier: MIT OR Apache-2.0

//! Gives all specifications the same form: columns, spaces and empty lines. The words and
//! their order, and the text of the comments, remain as they are.

use anyhow::{Result, ensure};

use crate::converter::Line;
use crate::spec::{Item, Spec, header, line};

const HEADER_KEYWORDS: [&str; 7] = [
    "sctpoutlier",
    "test",
    "title",
    "authors",
    "link",
    "affected",
    "testobj",
];

/// Formats a valid specification. Returns its new text and what it means.
pub fn format(lines: &[Line]) -> Result<(Spec, String)> {
    let before = Spec::parse_lines(lines)?;
    let text = format_lines(lines);
    let after = Spec::parse(&text)?;
    ensure!(
        after == before,
        "formatting would change the meaning, this is a mistake in sctpoutlier"
    );
    Ok((after, text))
}

fn format_lines(lines: &[Line]) -> String {
    let mut lines = lines.iter().map(|line| line.text.trim()).peekable();
    let mut text = String::new();

    let mut header_lines = Vec::new();
    for keyword in HEADER_KEYWORDS {
        let content = lines.next_if(|line| header(keyword, line).is_some());
        header_lines.extend(content.and_then(|line| Some((keyword, header(keyword, line)?))));
    }
    let has_long_keyword = header_lines.iter().any(|(k, _)| *k == "affected");
    let width = if has_long_keyword { 9 } else { 8 };
    for (keyword, content) in header_lines {
        text.push_str(&match keyword {
            "sctpoutlier" => format!("{keyword} {content}\n"),
            _ => format!("{keyword:<width$}{content}\n"),
        });
    }

    // Comments at the end of the lines are aligned within a section, up to an empty line.
    let lines: Vec<_> = lines.collect();
    let sections = lines.split(|line| line.is_empty());
    let sections = sections.filter(|section| !section.is_empty());
    let sections: Vec<_> = sections.map(format_section).collect();
    if lines.first().is_some_and(|line| line.is_empty()) && !sections.is_empty() {
        text.push('\n');
    }
    text.push_str(&sections.join("\n"));
    text
}

fn format_section(lines: &[&str]) -> String {
    let lines: Vec<_> = lines.iter().map(|line| split(line)).collect();
    let with_comment = lines.iter().filter(|(_, comment)| comment.is_some());
    let widths = with_comment.map(|(statement, _)| statement.len());
    let width = widths.max().unwrap_or_default();
    let lines = lines.iter().map(|(statement, comment)| match comment {
        Some(comment) => {
            let text = format!("{statement:<width$}   # {comment}");
            format!("{}\n", text.trim_end())
        }
        None => format!("{statement}\n"),
    });
    lines.collect()
}

/// Splits a line into its statement in columns and the comment at its end. A line that
/// only consists of a comment stays as it is.
fn split(text: &str) -> (String, Option<&str>) {
    match line(text) {
        Ok((_, (items, comment))) if !items.is_empty() => {
            (statement(&items), comment.map(str::trim))
        }
        _ => (text.to_owned(), None),
    }
}

fn statement(items: &[Item]) -> String {
    let mut statement = String::new();
    for (index, item) in items.iter().enumerate() {
        statement.push_str(&match (index, item) {
            (0, Item::Word(verb)) => format!("{verb:<7} "),
            (1, Item::Word(actor @ ("diagtool" | "testobj"))) => format!("{actor:<9} "),
            (_, Item::Word(word)) => format!("{word} "),
            (_, Item::Field { key, op, value }) => format!("{key}{op}{value} "),
        });
    }
    statement.trim_end().to_owned()
}

#[cfg(test)]
#[path = "formatter_tests.rs"]
mod tests;
