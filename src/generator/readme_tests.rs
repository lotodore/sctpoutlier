// SPDX-License-Identifier: MIT OR Apache-2.0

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
