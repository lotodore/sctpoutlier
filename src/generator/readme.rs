// SPDX-License-Identifier: MIT OR Apache-2.0

//! The README of a test. All of its text is in `base/README_test.md`, which also
//! explains the placeholders and the cases.

use super::{LINE_WIDTH, dcsctp, has_checks, wrap_paragraphs};
use crate::spec::{Addresses, Spec, Stack, Version};

const TEMPLATE: &str = include_str!("../../base/README_test.md");

pub fn readme(spec: &Spec, stack: Stack) -> String {
    render(TEMPLATE, spec, stack)
}

/// Fills in the template. A mistake in it is a bug of the generator, so it panics
/// instead of returning an error.
fn render(template: &str, spec: &Spec, stack: Stack) -> String {
    let mut text = String::new();
    // Whether the text between "if" and "end" appears, `None` outside of it.
    let mut block = None;
    let mut lines = template.lines();
    while let Some(line) = lines.next() {
        if !line.starts_with("<!--") {
            if block != Some(false) {
                text.push_str(&fill_in(line, spec, stack));
                text.push('\n');
            }
            continue;
        }
        let mut comment = line.to_owned();
        while !comment.ends_with("-->") {
            comment.push_str(lines.next().expect("a comment does not end"));
        }
        let comment = comment.trim_start_matches("<!--").trim_end_matches("-->");
        let comment = comment.trim();
        if let Some(cases) = comment.strip_prefix("if ") {
            assert!(block.is_none(), "`if {cases}` is inside another `if`");
            // Looks at all cases, so that an unknown one is always noticed.
            let applying = cases.split(',').filter(|c| applies(c.trim(), spec, stack));
            block = Some(applying.count() > 0);
        } else if comment == "end" {
            assert!(block.is_some(), "`end` without `if`");
            block = None;
        }
    }
    assert!(block.is_none(), "`if` without `end`");
    text
}

/// The version to download, if it is not the one that is used by default.
fn other_version(spec: &Spec, stack: Stack) -> Option<String> {
    match (stack, spec.affected(stack)?) {
        // Has to be installed anyway.
        (Stack::Usrsctp, _) => None,
        (_, Version::Release(number)) if number == dcsctp::locked_release() => None,
        // The name of its git tag.
        (_, Version::Release(number)) => Some(format!("v{number}")),
        (_, Version::Commit(id)) => Some(id.clone()),
    }
}

fn applies(case: &str, spec: &Spec, stack: Stack) -> bool {
    let default_version = other_version(spec, stack).is_none();
    match case {
        "authors" => spec.authors.is_some(),
        "link" => spec.link.is_some(),
        "affected" => spec.affected(stack).is_some(),
        "cross-check" => stack != spec.stack,
        "usrsctp" => stack == Stack::Usrsctp,
        "dcsctp" => stack == Stack::Dcsctp,
        "cppdcsctp" => stack == Stack::Cppdcsctp,
        "dcsctp-default" => stack == Stack::Dcsctp && default_version,
        "dcsctp-other" => stack == Stack::Dcsctp && !default_version,
        "cppdcsctp-default" => stack == Stack::Cppdcsctp && default_version,
        "cppdcsctp-other" => stack == Stack::Cppdcsctp && !default_version,
        "ipv4" => spec.addresses == Addresses::Ipv4,
        "two-ipv4" => spec.addresses == Addresses::TwoIpv4,
        "ipv6" => spec.addresses == Addresses::Ipv6,
        "ipv4-and-ipv6" => spec.addresses == Addresses::Ipv4AndIpv6,
        "usrsctp-opens-port" => stack == Stack::Usrsctp && spec.addresses != Addresses::default(),
        "bug" => has_checks(spec),
        "no-bug" => !has_checks(spec),
        _ => panic!("unknown case `{case}`"),
    }
}

fn affected(spec: &Spec, stack: Stack) -> String {
    // The commits of cppdcsctp are those of WebRTC.
    let project = match stack {
        Stack::Cppdcsctp => "WebRTC".to_owned(),
        _ => stack.to_string(),
    };
    let version = spec.affected(stack);
    version.map_or_else(String::new, |version| format!("{project} {version}"))
}

/// Replaces the placeholders of a line. What is filled in is not searched again,
/// because a title or a description may contain braces.
fn fill_in(line: &str, spec: &Spec, stack: Stack) -> String {
    let mut text = String::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('{') {
        let (name, after) = after.split_once('}').expect("a placeholder does not end");
        text.push_str(before);
        text.push_str(&match name {
            "title" => spec.title.clone(),
            "authors" => spec.authors.clone().unwrap_or_default(),
            "link" => spec.link.clone().unwrap_or_default(),
            "description" => wrap_paragraphs(&spec.description, LINE_WIDTH).join("\n"),
            "test" => spec.name.clone(),
            "stack" => stack.to_string(),
            "made_for" => spec.stack.to_string(),
            "affected" => affected(spec, stack),
            "other_version" => other_version(spec, stack).unwrap_or_default(),
            _ => panic!("unknown placeholder `{{{name}}}`"),
        });
        rest = after;
    }
    text + rest
}

#[cfg(test)]
#[path = "readme_tests.rs"]
mod tests;
