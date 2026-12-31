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
mod tests {
    use super::*;

    fn spec() -> Spec {
        let text = "sctpoutlier 2\ntest small\ntitle Small {test}\ntestobj dcsctp\n\
                    setup testobj role=server\nsetup diagtool sctp.init streams=1\n\
                    connect diagtool\n";
        Spec::parse(text).unwrap()
    }

    #[test]
    fn fills_in_the_template() {
        let template = "<!-- two\nlines -->\n# {title}\n<!-- if link, usrsctp -->\n{test} with {stack}\n\
                        <!-- end -->\n<!-- if bug -->\na bug\n<!-- end -->\nmade for {made_for}\n";
        let head = "# Small {test}\n";
        let end = "made for dcsctp\n";
        let text = render(template, &spec(), Stack::Usrsctp);
        assert_eq!(text, format!("{head}small with usrsctp\n{end}"));
        let text = render(template, &spec(), Stack::Dcsctp);
        assert_eq!(text, format!("{head}{end}"));
    }

    #[test]
    fn only_usrsctp_opens_its_port_itself() {
        let text = include_str!("../../selftests/not_reproduced/ipv6.ospec.txt");
        let spec = Spec::parse(text).unwrap();
        let opens_port = |stack| readme(&spec, stack).contains("has to open its UDP port");
        assert!(opens_port(Stack::Usrsctp));
        assert!(!opens_port(Stack::Dcsctp));
    }

    #[test]
    fn names_the_authors() {
        let mut spec = spec();
        assert!(!readme(&spec, Stack::Dcsctp).contains("Authors"));
        spec.authors = Some("Jane Doe".to_owned());
        assert!(readme(&spec, Stack::Dcsctp).contains("\n## Authors\n\nJane Doe\n\nGenerated "));
    }

    #[test]
    fn names_the_specification() {
        // Not a link, which would be broken if the directory is passed on alone.
        let text = readme(&spec(), Stack::Dcsctp);
        assert!(text.contains(" from\n`testspecs/small.ospec.txt`. "));
        assert!(!text.contains("../"));
    }

    #[test]
    fn names_the_affected_version() {
        let commit = "47da144588680d084d8b3774320d5ac791fbf2be";
        let readme = |version: &str, made_for: Stack, stack| {
            let text = format!(
                "sctpoutlier 2\ntest small\ntitle Small\naffected {version}\ntestobj {made_for}\n\
                 setup testobj role=server\nsetup diagtool sctp.init streams=1\n\
                 connect diagtool\n"
            );
            super::readme(&Spec::parse(&text).unwrap(), stack)
        };
        let text = readme("0.9.5.0", Stack::Usrsctp, Stack::Usrsctp);
        assert!(text.contains("\nusrsctp 0.9.5.0.\n"));
        let text = readme(commit, Stack::Cppdcsctp, Stack::Cppdcsctp);
        assert!(text.contains(&format!("\nWebRTC commit {commit}.\n")));
        assert!(text.contains(&format!("\nsh build-cppdcsctp.sh ~/cppdcsctp {commit}\n")));
        let text = readme(commit, Stack::Dcsctp, Stack::Dcsctp);
        assert!(text.contains(&format!("\ngit -C dcsctp checkout {commit}\n")));
        let text = readme("0.1.19", Stack::Dcsctp, Stack::Dcsctp);
        assert!(text.contains("\ngit -C dcsctp checkout v0.1.19\n"));
        let text = readme(dcsctp::locked_release(), Stack::Dcsctp, Stack::Dcsctp);
        assert!(text.contains("\ncargo build --release --locked\n"));
        // Cargo builds both programs.
        assert!(text.contains("\n./target/release/diagtool\n"));
        assert!(!text.contains("rustc"));
        // A cross-check uses the default version and does not expect the bug.
        let text = readme(commit, Stack::Cppdcsctp, Stack::Dcsctp);
        assert!(text.contains("\ncargo build --release --locked\n"));
        assert!(!text.contains(commit));
    }

    /// An interactive zsh does not know comments, and a second program in the same block
    /// would wait for the first one.
    #[test]
    fn commands_can_be_pasted() {
        for stack in [Stack::Usrsctp, Stack::Dcsctp, Stack::Cppdcsctp] {
            let text = readme(&spec(), stack);
            let blocks: Vec<&str> = text.split("```\n").skip(1).step_by(2).collect();
            assert!(blocks.iter().all(|block| !block.contains(" # ")));
            let programs = blocks.iter().filter(|block| block.starts_with("./"));
            assert!(programs.clone().all(|block| block.lines().count() == 1));
            assert_eq!(programs.count(), 2);
        }
    }

    #[test]
    #[should_panic(expected = "unknown case `ipv5`")]
    fn notices_an_unknown_case() {
        render(
            "<!-- if dcsctp, ipv5 -->\n<!-- end -->\n",
            &spec(),
            Stack::Dcsctp,
        );
    }

    #[test]
    #[should_panic(expected = "unknown placeholder `{name}`")]
    fn notices_an_unknown_placeholder() {
        render("{name}\n", &spec(), Stack::Dcsctp);
    }

    #[test]
    #[should_panic(expected = "`if` without `end`")]
    fn notices_a_missing_end() {
        render("<!-- if dcsctp -->\ntext\n", &spec(), Stack::Dcsctp);
    }
}
