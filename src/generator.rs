// SPDX-License-Identifier: MIT OR Apache-2.0

//! Turns a test specification into the code of the test. The result only depends
//! on the specification and the common files, so it can be created again at any
//! time and compared with what is on disk.
//!
//! The code is written for people who want to read it before they run it, see
//! CODEGEN.md for the rules.

mod base;
mod cppdcsctp;
mod dcsctp;
mod readme;
mod usrsctp;

pub use dcsctp::locked_release as locked_dcsctp_release;

use std::collections::BTreeSet;
use std::mem;
use std::time::Duration;

use crate::spec::{
    Action, Addresses, Comparison, Extension, Observation, Paragraphs, ResetResult, Sack, Spec,
    Stack, Time,
};

/// Reduced to what a test needs, see `base`.
const DIAGTOOL_BASE: &str = include_str!("../base/diagtool_base.rs");

/// Where comments are wrapped.
const LINE_WIDTH: usize = 80;
/// Where rustfmt wraps code.
const RUST_CODE_WIDTH: usize = 100;
/// Width of the arguments of a call, if there are several of them.
const RUST_ARGUMENTS_WIDTH: usize = 60;

const COPYRIGHT_HOLDER: &str = "Lothar May";

/// How the generated files explain where they come from.
const SPEC_HINT: &str = "Generated from a test specification. Its lines are quoted with \"SPEC:\", \
                         the text below explains them.";

pub struct File {
    pub name: &'static str,
    pub content: String,
}

/// Returns all files of a test for one stack. `id` is the name of the test and the
/// start of the hash of its specification.
pub fn generate(spec: &Spec, stack: Stack, id: &str) -> Vec<File> {
    let diagtool = diagtool(spec, stack, id);
    let mut files = vec![
        ("README.md", readme::readme(spec, stack)),
        (
            "diagtool_base.rs",
            base::rust(DIAGTOOL_BASE, spec, &diagtool),
        ),
        ("diagtool.rs", diagtool),
    ];
    files.extend(match stack {
        Stack::Usrsctp => usrsctp::files(spec, id),
        Stack::Dcsctp => dcsctp::files(spec, id),
        Stack::Cppdcsctp => cppdcsctp::files(spec, id),
    });
    let files = files.into_iter();
    files
        .map(|(name, content)| File { name, content })
        .collect()
}

/// A piece of code and the comment above it.
#[derive(Default)]
struct Block {
    /// Lines of the specification.
    quotes: Vec<String>,
    explanation: Paragraphs,
    code: Vec<String>,
    /// Whether this happens as soon as a message has been abandoned.
    after_abandonment: bool,
}

/// Collects the blocks of a file. Statements without code of their own are
/// quoted together with the next ones.
#[derive(Default)]
struct Blocks {
    done: Vec<Block>,
    current: Block,
}

impl Blocks {
    /// Ends the current block if it contains code.
    fn end_step(&mut self) {
        if !self.current.code.is_empty() {
            self.done.push(mem::take(&mut self.current));
        }
    }
}

/// Splits a text into lines of at most `width` characters.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.len() + 1 + word.len() > width {
            lines.push(mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Wraps all paragraphs, with an empty line between them.
fn wrap_paragraphs(paragraphs: &[String], width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in paragraphs {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.extend(wrap(paragraph, width));
    }
    lines
}

/// The comment above a block: the quoted lines, then the explanation.
fn comment(quotes: &[String], explanation: &[String], width: usize) -> Vec<String> {
    let mut lines: Vec<_> = quotes.iter().map(|line| format!("SPEC: {line}")).collect();
    if !lines.is_empty() && !explanation.is_empty() {
        lines.push(String::new());
    }
    lines.extend(wrap_paragraphs(explanation, width));
    lines
}

/// Adds a prefix to every line, without spaces at the end of empty ones.
fn prefixed(prefix: &str, lines: &[String]) -> String {
    let mut text = String::new();
    for line in lines {
        text.push_str(format!("{prefix} {line}").trim_end());
        text.push('\n');
    }
    text
}

/// Makes a sentence out of a comment. The names of the stacks stay lower case.
fn sentence(text: &str) -> String {
    let is_name = Stack::ALL.iter().any(|s| text.starts_with(&s.to_string()));
    let mut chars = text.chars();
    let first = chars.next().map(|c| match is_name {
        true => c,
        false => c.to_ascii_uppercase(),
    });
    let end = if text.ends_with('.') { "" } else { "." };
    first.into_iter().chain(chars).collect::<String>() + end
}

/// The title and the link, as the first paragraph of a file.
fn subject(spec: &Spec) -> Vec<String> {
    match &spec.link {
        Some(link) => {
            let mut lines = wrap(&format!("{}:", spec.title), LINE_WIDTH - 4);
            lines.push(link.clone());
            lines
        }
        None => wrap(&sentence(&spec.title), LINE_WIDTH - 4),
    }
}

fn has_checks(spec: &Spec) -> bool {
    spec.statements().any(|s| s.action.is_check())
}

/// Explains why the text of a test may talk about a different stack than the one
/// it runs against.
fn cross_check(spec: &Spec, stack: Stack) -> Option<String> {
    let made_for = spec.stack;
    (stack != made_for).then(|| {
        format!(
            "The test was made for {made_for}, and the explanations are about {made_for}. This \
             variant runs the same test against {stack} instead, to cross-check it with a \
             different implementation."
        )
    })
}

// ---------------------------------------------------------------- diagtool.rs

/// What the Rust code needs besides the test itself.
#[derive(Default)]
struct RustParts {
    imports: BTreeSet<&'static str>,
    /// Names of variables that are read later.
    used: BTreeSet<String>,
    /// Messages of the testobject whose TSN is known.
    known_tsns: BTreeSet<String>,
    /// Messages of the diagtool with `size`, whose text is longer than their name.
    filled_up: BTreeSet<String>,
    /// Variables and meanings of the conditions.
    conditions: Vec<(String, Vec<String>)>,
    performed: bool,
    in_progress: bool,
    /// Whether a fixed duration occurs.
    duration: bool,
    rto: Option<Duration>,
    needs_rto: bool,
    shut_down: bool,
}

/// The first line that the diagtool prints. The copyright is the one of sctpoutlier, a
/// test by somebody else does not change it.
fn copyright(spec: &Spec) -> String {
    let copyright = format!("sctpoutlier, Copyright (c) 2026 {COPYRIGHT_HOLDER}");
    let Some(authors) = &spec.authors else {
        return copyright;
    };
    let others = authors.strip_prefix(COPYRIGHT_HOLDER);
    match others.and_then(|others| others.strip_prefix(" and ")) {
        Some(others) => format!("{copyright}, written with {others}"),
        None if others == Some("") => copyright,
        None => format!("{copyright}, test by {authors}"),
    }
}

/// A Rust format string that prints exactly this text.
fn format_string(text: &str) -> String {
    format!("{text:?}").replace('{', "{{").replace('}', "}}")
}

fn diagtool(spec: &Spec, stack: Stack, id: &str) -> String {
    let mut parts = RustParts::default();
    parts.imports.extend(["Diagtool", "Outcome"]);
    parts.used = used_variables(spec);
    let blocks = diagtool_blocks(spec, &mut parts);

    let mut text = String::from("// SPDX-License-Identifier: MIT OR Apache-2.0\n\n");
    text.push_str(&prefixed("//!", &diagtool_header(spec, stack)));
    text.push_str(
        "\n#![forbid(unsafe_code)]\n\n\
         mod diagtool_base;\n",
    );
    let imports: Vec<_> = parts.imports.iter().copied().collect();
    text.push_str(&format!(
        "use diagtool_base::{{{}}};\nuse std::process::ExitCode;\n",
        imports.join(", ")
    ));
    if parts.duration || parts.needs_rto {
        text.push_str("use std::time::Duration;\n");
    }
    text.push_str(&format!(
        "\n/// Name of the test and start of the SHA-256 of its specification.\n\
         const TEST_ID: &str = \"{id}\";\n"
    ));
    if parts.performed || parts.in_progress {
        text.push_str("\n// Result codes in the answer to a stream reset, see RFC 6525.\n");
        if parts.performed {
            text.push_str("const PERFORMED: u32 = 1;\n");
        }
        if parts.in_progress {
            text.push_str("const IN_PROGRESS: u32 = 6;\n");
        }
    }
    if parts.needs_rto
        && let Some(rto) = parts.rto
    {
        text.push_str(&format!(
            "\n/// Retransmission timeout (RTO) of the testobject.\n\
             const RTO: Duration = {};\n",
            rust_duration(rto)
        ));
    }
    if parts.shut_down {
        text.push_str(
            "\n// Chunk types of the shutdown, see RFC 9260.\n\
             const SHUTDOWN: u8 = 7;\n\
             const SHUTDOWN_ACK: u8 = 8;\n\
             const SHUTDOWN_COMPLETE: u8 = 14;\n",
        );
    }
    text.push_str(&format!(
        "\n/// Runs the test below and prints its result.\n\
         fn main() -> ExitCode {{\n    println!({});\n    diagtool_base::run(TEST_ID, test)\n}}\n\n\
         /// The test, step by step.\n\
         fn test(diagtool: &mut Diagtool) -> Result<Outcome, String> {{\n",
        format_string(&copyright(spec))
    ));
    for block in &blocks {
        let lines = comment(&block.quotes, &block.explanation, LINE_WIDTH - 7);
        text.push_str(&prefixed("    //", &lines));
        for line in &block.code {
            text.push_str(&format!("    {line}\n"));
        }
        text.push('\n');
    }
    text.push_str(&decision(&parts.conditions));
    text.push_str("}\n");
    if parts.shut_down {
        text.push_str(SHUT_DOWN_FUNCTION);
    }
    text
}

const SHUT_DOWN_FUNCTION: &str = r#"
/// Ends the association with SHUTDOWN instead of the usual ABORT.
fn shut_down(diagtool: &mut Diagtool) -> Result<(), String> {
    let received_up_to = diagtool.peer_cum_tsn.to_be_bytes().to_vec();
    diagtool.send(&[&Chunk::new(SHUTDOWN, received_up_to)])?;
    diagtool.wait_chunk("SHUTDOWN-ACK", |c| c.kind == SHUTDOWN_ACK)?;
    diagtool.send(&[&Chunk::new(SHUTDOWN_COMPLETE, vec![])])
}
"#;

fn diagtool_header(spec: &Spec, stack: Stack) -> Vec<String> {
    let role = if has_checks(spec) {
        "This program, the diagtool, sends the SCTP packets and decides whether the bug was \
         reproduced. Start it first, then the testobject."
    } else {
        "This program, the diagtool, sends the SCTP packets and checks the answers. Start it \
         first, then the testobject. There is no bug to reproduce, so the expected result is NOT \
         REPRODUCED."
    };
    let mut paragraphs = spec.description.clone();
    paragraphs.extend(cross_check(spec, stack));
    paragraphs.extend([role.to_owned(), SPEC_HINT.to_owned()]);
    let mut lines = subject(spec);
    lines.push(String::new());
    lines.extend(wrap_paragraphs(&paragraphs, LINE_WIDTH - 4));
    lines
}

/// Finds the variables that are read, so that no unused ones are generated.
fn used_variables(spec: &Spec) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    for statement in spec.statements() {
        match &statement.action {
            // Only matters for a message that is held back, it may never be sent.
            Action::Release { name, .. }
            | Action::WaitSack(name)
            | Action::ResetStreams { last: name, .. } => used.insert(name.clone()),
            Action::WaitResetResult { reset, .. } => used.insert(reset.clone()),
            Action::CheckResetResult { reset, .. } => used.insert(format!("{reset}_result")),
            Action::WaitMessage {
                name,
                retransmissions: Some(_),
                ..
            }
            | Action::WaitSkipped(name)
            | Action::SendSack(name)
            | Action::CheckRetransmissions { name, .. }
            | Action::CheckSkippedSsn(name)
            | Action::CheckNotSkipped(name) => used.insert(format!("{name}_tsn")),
            _ => false,
        };
    }
    used
}

fn diagtool_blocks(spec: &Spec, parts: &mut RustParts) -> Vec<Block> {
    let mut blocks = Blocks::default();
    let mut init = Init::default();
    let mut verbose = true;
    let actions: Vec<_> = spec.statements().map(|s| &s.action).collect();
    let mut following = actions.iter().copied();
    for step in &spec.steps {
        let mut explained = false;
        for statement in &step.statements {
            following.next();
            if let Action::SetRto(rto) = statement.action {
                parts.rto = Some(rto);
            }
            if statement.action.is_testobject_setup() {
                continue;
            }
            if !explained {
                blocks.current.explanation.extend(step.explanation.clone());
                explained = true;
            }
            blocks.current.quotes.push(statement.source.clone());
            if let Action::SetInit {
                streams,
                extensions,
                addresses,
            } = &statement.action
            {
                init = (*streams, extensions, *addresses);
            }
            let code = match &statement.action {
                Action::Observe(observation) => {
                    let checks = following.clone().take_while(|action| action.is_check());
                    observe(observation, checks, parts)
                }
                action => diagtool_code(action, init, parts),
            };
            if code.is_empty() {
                continue;
            }
            if statement.log != verbose {
                verbose = statement.log;
                let line = format!("diagtool.verbose = {verbose};");
                blocks.current.code.push(line);
            }
            blocks.current.code.extend(code);
            if statement.action.is_check() {
                let meaning = match &statement.comment {
                    Some(comment) => wrap(&sentence(comment), LINE_WIDTH - 10),
                    None => vec![statement.source.clone()],
                };
                let variable = condition_name(&statement.action);
                parts.conditions.push((variable, meaning));
            }
        }
        blocks.end_step();
    }
    // Statements at the end that only concern the testobject.
    if !blocks.current.quotes.is_empty() {
        blocks.done.push(blocks.current);
    }
    blocks.done
}

/// The number of streams, the extensions and the addresses the diagtool announces.
type Init<'a> = (u16, &'a [Extension], Addresses);

/// The Rust code of one statement. Empty if only the testobject has to act.
fn diagtool_code(action: &Action, init: Init, parts: &mut RustParts) -> Vec<String> {
    let used = |variable: &str| parts.used.contains(variable);
    let line = match action {
        Action::Connect => {
            let (streams, extensions, addresses) = init;
            let chunk_types = extensions.iter().map(|extension| match extension {
                Extension::Reconfig => "RE_CONFIG",
                Extension::ForwardTsn => "FORWARD_TSN",
                Extension::IData => "I_DATA",
            });
            let mut chunk_types: Vec<_> = chunk_types.collect();
            // RFC 8260 has a chunk of its own for each of the two.
            if ["I_DATA", "FORWARD_TSN"].map(|kind| chunk_types.contains(&kind)) == [true; 2] {
                chunk_types.push("I_FORWARD_TSN");
            }
            parts.imports.extend(&chunk_types);
            let chunk_types = chunk_types.join(", ");
            let call = match extensions {
                [] => format!("diagtool.connect({streams})?;"),
                _ => format!("diagtool.connect({streams}, &[{chunk_types}])?;"),
            };
            if addresses.list().len() == 1 {
                return vec![call];
            }
            let addresses = addresses.list().join("\", \"");
            return vec![format!("diagtool.addresses = &[\"{addresses}\"];"), call];
        }
        Action::SendData {
            name,
            sid,
            ssn,
            size,
            hold,
            path,
        } => {
            let text = match size {
                Some(size) => {
                    parts.imports.insert("filled_up");
                    parts.filled_up.insert(name.clone());
                    format!("&filled_up(\"{name}\", {size})")
                }
                None => format!("\"{name}\""),
            };
            let call = match ssn {
                Some(ssn) => format!("diagtool.data({sid}, {ssn}, {text});"),
                None => format!("diagtool.unordered_data({sid}, {text});"),
            };
            if *hold && !used(name) {
                let comment = format!("// \"{name}\" takes the next TSN, but it is never sent.");
                return vec![comment, call];
            }
            let mut code = assign(name, &call);
            if !hold {
                code.push(send(name, *path));
            }
            return code;
        }
        Action::Release { name, path } => send(name, *path),
        Action::ResetStreams { name, sids, last } => {
            let sids: Vec<_> = sids.iter().map(u16::to_string).collect();
            let sids = sids.join(", ");
            let call = format!("diagtool.send_stream_reset(&[{sids}], {last}.tsn())?;");
            return if used(name) {
                assign(name, &call)
            } else {
                vec![call]
            };
        }
        Action::SetSack(sack) => {
            parts.imports.insert("Sack");
            let mode = match sack {
                Sack::Never => "Never".to_owned(),
                Sack::Immediately => "Immediately".to_owned(),
                Sack::After(delay) => format!("After({})", rust_time(*delay, parts)),
                Sack::AfterRetransmission => "AfterRetransmission".to_owned(),
            };
            format!("diagtool.set_sack(Sack::{mode})?;")
        }
        Action::SendSack(name) => format!("diagtool.send_sack_up_to({name}_tsn)?;"),
        Action::Drop(names) => {
            let texts = names.join("\", \"");
            format!("diagtool.drop_first_transmission(&[\"{texts}\"]);")
        }
        Action::StopPath(path) => format!("diagtool.stop_path({path});"),
        Action::ResumePath(path) => format!("diagtool.resume_path({path});"),
        Action::ShutDown => {
            parts.shut_down = true;
            parts.imports.insert("Chunk");
            "shut_down(diagtool)?;".to_owned()
        }
        Action::WaitAbort => {
            parts.imports.insert("ABORT");
            "diagtool.wait_chunk(\"ABORT\", |c| c.kind == ABORT)?;".to_owned()
        }
        Action::WaitSack(name) => format!("diagtool.wait_sack({name}.tsn())?;"),
        Action::WaitSackOf(name) => format!("diagtool.wait_sack_of({name}.tsn())?;"),
        Action::WaitResetResult { reset, expected } => {
            let call = format!("diagtool.wait_stream_reset_result({reset})?");
            let variable = format!("{reset}_result");
            return match expected {
                Some(expected) => {
                    let constant = result_constant(*expected, parts);
                    vec![
                        format!("if {call} != {constant} {{"),
                        format!(
                            "    return Err(\"{reset} was not answered with {constant}\".into());"
                        ),
                        "}".to_owned(),
                    ]
                }
                None if used(&variable) => assign(&variable, &format!("{call};")),
                None => vec![format!("{call};")],
            };
        }
        Action::WaitMessage {
            name,
            retransmissions,
            path,
        } => {
            let variable = format!("{name}_tsn");
            let call = match path {
                Some(path) => format!("diagtool.wait_message_on({path}, \"{name}\")?;"),
                None => format!("diagtool.wait_message(\"{name}\")?;"),
            };
            let mut code = Vec::new();
            if !used(&variable) {
                code.push(call);
            } else if parts.known_tsns.insert(name.clone()) {
                code.extend(assign(&variable, &call));
            } else if path.is_some() {
                code.push(call);
            }
            if let Some(times) = retransmissions {
                code.push(format!(
                    "diagtool.wait_retransmissions({variable}, {times})?;"
                ));
            }
            return code;
        }
        Action::WaitSkipped(name) => {
            let mut code = Vec::new();
            if parts.known_tsns.insert(name.clone()) {
                let call = format!("diagtool.wait_message(\"{name}\")?;");
                code.extend(assign(&format!("{name}_tsn"), &call));
            }
            code.push(format!("diagtool.wait_forward_tsn({name}_tsn)?;"));
            return code;
        }
        Action::WaitDelivery(name) => {
            format!("diagtool.wait_delivery({})?;", sent_text(name, parts))
        }
        Action::Sync(name) => format!("diagtool.sync(\"{name}\")?;"),
        action if action.is_check() => return check_code(action, parts),
        _ => return Vec::new(),
    };
    vec![line]
}

fn send(name: &str, path: usize) -> String {
    match path {
        1 => format!("diagtool.send(&[&{name}])?;"),
        _ => format!("diagtool.send_on({path}, &[&{name}])?;"),
    }
}

/// The text of a message of the diagtool, as an argument.
fn sent_text(name: &str, parts: &RustParts) -> String {
    match parts.filled_up.contains(name) {
        true => format!("&{name}.message_text()"),
        false => format!("\"{name}\""),
    }
}

/// Lets the diagtool observe the testobject, until the conditions below are certain.
fn observe<'a>(
    observation: &Observation,
    checks: impl Iterator<Item = &'a Action>,
    parts: &mut RustParts,
) -> Vec<String> {
    let call = match observation {
        Observation::For(time) => format!("observe_for({}, ", rust_time(*time, parts)),
        Observation::Heartbeat { path: None } => "observe_until_heartbeat(".to_owned(),
        Observation::Heartbeat { path: Some(path) } => {
            format!("observe_until_second_heartbeat({path}, ")
        }
        Observation::Message(name) => format!("observe_until_message(\"{name}\", "),
        Observation::Delivery(name) => {
            format!("observe_until_delivery({}, ", sent_text(name, parts))
        }
        Observation::End => "observe_until_end(".to_owned(),
    };
    let events = checks.filter_map(|check| observed_event(check, parts));
    let events: Vec<_> = events.map(|event| format!("d.{event}")).collect();
    let line = format!("diagtool.{call}|d| {})?;", events.join(" && "));
    // Wrapped like rustfmt does it.
    let arguments = line.len() - line.find('(').unwrap_or_default() - "()?;".len();
    let fits = call.ends_with('(') || arguments <= RUST_ARGUMENTS_WIDTH;
    if fits && line.len() + 4 <= RUST_CODE_WIDTH - 2 {
        return vec![line];
    }
    let method = line.trim_start_matches("diagtool");
    if fits && method.len() + 8 < RUST_CODE_WIDTH {
        return vec!["diagtool".to_owned(), format!("    {method}")];
    }
    let mut code = vec![format!("diagtool.{call}|d| {{")];
    let condition = events.join(" && ");
    if condition.len() + 8 <= RUST_CODE_WIDTH {
        code.push(format!("    {condition}"));
    } else {
        code.push(format!("    {}", events[0]));
        code.extend(
            events[1..]
                .iter()
                .map(|event| format!("        && {event}")),
        );
    }
    code.push("})?;".to_owned());
    code
}

/// Rust expression for a comparison of an unsigned count.
fn compare_count(count: &str, comparison: Comparison) -> String {
    use Comparison::*;
    match comparison {
        // Avoid unused_comparisons at the limits of the unsigned range.
        Ge(0) => format!("{count}.cmp(&0).is_ge()"),
        Lt(0) => format!("{count}.cmp(&0).is_lt()"),
        Gt(u64::MAX) => format!("{count}.cmp(&u64::MAX).is_gt()"),
        Le(u64::MAX) => format!("{count}.cmp(&u64::MAX).is_le()"),
        Eq(n) => format!("{count} == {n}"),
        Ne(n) => format!("{count} != {n}"),
        Lt(n) => format!("{count} < {n}"),
        Le(n) => format!("{count} <= {n}"),
        Gt(n) => format!("{count} > {n}"),
        Ge(n) => format!("{count} >= {n}"),
    }
}

/// When the count can only increase, equality and inequality are settled only
/// after passing the requested value, or at the end of the observation.
fn decided_at(count: Comparison) -> Comparison {
    use Comparison::*;
    match count {
        Ge(n) | Lt(n) => Ge(n),
        Eq(n) | Ne(n) | Le(n) | Gt(n) => Gt(n),
    }
}

/// The event that settles a condition, as a call of the diagtool.
/// `None` if the condition does not depend on an observation.
fn observed_event(action: &Action, parts: &RustParts) -> Option<String> {
    Some(match action {
        Action::CheckNotDelivered(name) => format!("was_delivered({})", sent_text(name, parts)),
        Action::CheckNotSent(name) => format!("was_sent(\"{name}\")"),
        Action::CheckRetransmissions { name, count } => {
            compare_count(&format!("retransmissions({name}_tsn)"), decided_at(*count))
        }
        Action::CheckNotSkipped(name) => format!("was_skipped({name}_tsn)"),
        Action::CheckNotAnswered(_) => "was_answered_with_sack()".to_owned(),
        Action::CheckCrash => "has_crashed()".to_owned(),
        _ => return None,
    })
}

/// Evaluates one condition and stores the result in a variable.
fn check_code(action: &Action, parts: &mut RustParts) -> Vec<String> {
    let value = match action {
        Action::CheckResetResult { reset, expected } => {
            let constant = result_constant(*expected, parts);
            format!("{reset}_result == {constant};")
        }
        Action::CheckUnacknowledged(count) => {
            format!("{};", compare_count("diagtool.unacknowledged()?", *count))
        }
        Action::CheckRetransmissions { name, count } => {
            let actual = format!("diagtool.retransmissions({name}_tsn)");
            format!("{};", compare_count(&actual, *count))
        }
        Action::CheckSkippedSsn(name) => {
            format!("!diagtool.was_skipped_with_its_ssn({name}_tsn);")
        }
        Action::CheckCrash => {
            format!(
                "diagtool.{};",
                observed_event(action, parts).unwrap_or_default()
            )
        }
        // All others are true if something has not happened.
        _ => format!(
            "!diagtool.{};",
            observed_event(action, parts).unwrap_or_default()
        ),
    };
    assign(&condition_name(action), &value)
}

/// Name of the variable that holds the result of a condition.
fn condition_name(action: &Action) -> String {
    match action {
        Action::CheckResetResult { reset, expected } => match expected {
            ResetResult::Performed => format!("{reset}_performed"),
            ResetResult::InProgress => format!("{reset}_in_progress"),
        },
        Action::CheckNotDelivered(name) => format!("{name}_not_delivered"),
        Action::CheckNotSent(name) => format!("{name}_not_sent"),
        Action::CheckRetransmissions { name, count } => {
            use Comparison::*;
            match count {
                Eq(0) => format!("{name}_not_retransmitted"),
                Ge(1) => format!("{name}_retransmitted"),
                Eq(n) => format!("{name}_rtx_eq_{n}"),
                Ne(n) => format!("{name}_rtx_ne_{n}"),
                Lt(n) => format!("{name}_rtx_lt_{n}"),
                Le(n) => format!("{name}_rtx_le_{n}"),
                Gt(n) => format!("{name}_rtx_gt_{n}"),
                Ge(n) => format!("{name}_rtx_ge_{n}"),
            }
        }
        Action::CheckUnacknowledged(_) => "unack_matches".to_owned(),
        Action::CheckSkippedSsn(name) => format!("{name}_ssn_not_reported"),
        Action::CheckNotSkipped(name) => format!("{name}_not_skipped"),
        Action::CheckNotAnswered(name) => format!("{name}_not_answered"),
        Action::CheckCrash => "testobject_crashed".to_owned(),
        _ => String::new(),
    }
}

/// The end of the test: decides about the result.
fn decision(conditions: &[(String, Vec<String>)]) -> String {
    let count = match conditions.len() {
        0 => {
            return "    // The specification contains no check, because there is no bug to look for.\n    \
                    // Arriving here means that everything has worked.\n    \
                    Ok(Outcome::NotReproduced)\n"
                .to_owned();
        }
        1 => "This must be true:",
        2 => "Both must be true:",
        _ => "All of this must be true:",
    };
    let mut lines = vec![format!(
        "This decides whether the bug was reproduced. {count}"
    )];
    for (index, (_, meaning)) in conditions.iter().enumerate() {
        let mut number = format!("{}. ", index + 1);
        for line in meaning {
            lines.push(format!("{number}{line}"));
            number = "   ".to_owned();
        }
    }
    let variables: Vec<_> = conditions.iter().map(|(name, _)| name.as_str()).collect();
    let mut text = prefixed("    //", &lines);
    let one_line = format!("    if {} {{\n", variables.join(" && "));
    if one_line.len() <= RUST_CODE_WIDTH {
        text.push_str(&one_line);
    } else {
        text.push_str(&format!(
            "    if {}\n    {{\n",
            variables.join("\n        && ")
        ));
    }
    text.push_str(
        "        Ok(Outcome::Reproduced)\n    } else {\n        Ok(Outcome::NotReproduced)\n    }\n",
    );
    text
}

/// A `let` statement, wrapped like rustfmt does it.
fn assign(variable: &str, value: &str) -> Vec<String> {
    let line = format!("let {variable} = {value}");
    // rustfmt wraps method calls with a question mark two characters earlier.
    let width = if value.ends_with("?;") {
        RUST_CODE_WIDTH - 2
    } else {
        RUST_CODE_WIDTH
    };
    if line.len() + 4 <= width {
        vec![line]
    } else {
        vec![format!("let {variable} ="), format!("    {value}")]
    }
}

fn result_constant(result: ResetResult, parts: &mut RustParts) -> &'static str {
    match result {
        ResetResult::Performed => {
            parts.performed = true;
            "PERFORMED"
        }
        ResetResult::InProgress => {
            parts.in_progress = true;
            "IN_PROGRESS"
        }
    }
}

fn rust_time(time: Time, parts: &mut RustParts) -> String {
    match time {
        Time::Fixed(duration) => {
            parts.duration = true;
            rust_duration(duration)
        }
        Time::RtoMultipliedBy(factor) => {
            parts.needs_rto = true;
            match factor {
                1 => "RTO".to_owned(),
                _ => format!("{factor} * RTO"),
            }
        }
        Time::RtoDividedBy(divisor) => {
            parts.needs_rto = true;
            format!("RTO / {divisor}")
        }
    }
}

fn rust_duration(duration: Duration) -> String {
    match duration.as_millis() {
        millis if millis > 0 && millis % 1000 == 0 => {
            format!("Duration::from_secs({})", millis / 1000)
        }
        millis => format!("Duration::from_millis({millis})"),
    }
}

// ----------------------------------------------------------------- testobject

/// The comment at the beginning of the testobject.
fn testobject_header(spec: &Spec, stack: Stack, width: usize) -> Vec<String> {
    let implementation = match stack {
        Stack::Cppdcsctp => "dcsctp, the C++ SCTP implementation of WebRTC".to_owned(),
        _ => stack.to_string(),
    };
    let mut paragraphs = vec![format!(
        "This program, the testobject, is a small application on top of {implementation}. It reports to \
         the diagtool what the application sees. Start the diagtool first, then this program. \
         The test is explained in diagtool.rs."
    )];
    paragraphs.extend(cross_check(spec, stack));
    paragraphs.push(SPEC_HINT.to_owned());
    let mut lines = subject(spec);
    lines.push(String::new());
    lines.extend(wrap_paragraphs(&paragraphs, width));
    lines
}

/// The steps of the testobject. `code` returns the code of one statement, `accept`
/// waits for the association and `report` reports all messages until it ends.
fn testobject_blocks(
    spec: &Spec,
    accept: &[&str],
    report: &str,
    mut code: impl FnMut(&Action) -> Vec<String>,
) -> Vec<Block> {
    let mut blocks = Blocks::default();
    let mut accepted = false;
    for step in &spec.steps {
        let mut explained = false;
        for statement in &step.statements {
            let action = &statement.action;
            if !accepted && !action.is_setup() {
                blocks.end_step();
                let explanation = "Wait until the diagtool has established the association.";
                blocks.current.explanation.push(explanation.to_owned());
                let accept = accept.iter().map(|&line| line.to_owned());
                blocks.current.code.extend(accept);
                blocks.end_step();
                accepted = true;
            }
            if !action.concerns_testobject() {
                continue;
            }
            if *action == Action::WaitAbandoned {
                blocks.end_step();
                blocks.current.after_abandonment = true;
            }
            if !explained {
                blocks.current.explanation.extend(step.explanation.clone());
                explained = true;
            }
            blocks.current.quotes.push(statement.source.clone());
            blocks.current.code.extend(code(action));
        }
        blocks.end_step();
    }
    if !ends_with_status(spec) {
        let explanation = "Report every message until the association ends.".to_owned();
        blocks.current.explanation.push(explanation);
        blocks.current.code.push(report.to_owned());
        blocks.end_step();
    }
    blocks.done
}

/// Whether the test is over for the testobject when it has reported its status.
fn ends_with_status(spec: &Spec) -> bool {
    let actions = spec.statements().map(|s| &s.action);
    let last = actions.filter(|a| a.concerns_testobject()).last();
    matches!(last, Some(Action::CheckUnacknowledged(_)))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::*;
    use crate::input::get_spec_files;

    /// Almost every statement, with names as long as possible.
    const EVERYTHING: &str = include_str!("../testdata/everything.ospec.txt");
    /// The statements that cannot be combined with some of the others.
    const ABANDONED: &str = include_str!("../testdata/abandoned.ospec.txt");
    /// The statements for tests with two paths.
    const PATHS: &str = include_str!("../testdata/paths.ospec.txt");
    /// The statements about fragments and message interleaving.
    const INTERLEAVING: &str = include_str!("../testdata/interleaving.ospec.txt");

    fn content(text: &str, stack: Stack, name: &str) -> String {
        let spec = Spec::parse(text).unwrap();
        let mut files = generate(&spec, stack, "test 01234567").into_iter();
        files.find(|file| file.name == name).unwrap().content
    }

    #[test]
    fn the_first_line_names_the_authors() {
        let line = |authors: &str| {
            let mut spec = Spec::parse(ABANDONED).unwrap();
            spec.authors = (!authors.is_empty()).then(|| authors.to_owned());
            copyright(&spec)
        };
        let copyright = "sctpoutlier, Copyright (c) 2026 Lothar May";
        assert_eq!(line(""), copyright);
        assert_eq!(line("Lothar May"), copyright);
        let expected = format!("{copyright}, written with Claude Opus 5.6");
        assert_eq!(line("Lothar May and Claude Opus 5.6"), expected);
        for authors in ["Jane Doe and Claude Opus 5.6", "Lothar Mayer"] {
            assert_eq!(line(authors), format!("{copyright}, test by {authors}"));
        }
        assert_eq!(format_string(r#"a "b" {c} \"#), r#""a \"b\" {{c}} \\""#);
    }

    /// Every specification there is, for every stack it can run with.
    fn for_each_variant(mut check: impl FnMut(&Spec, Stack)) {
        let small = "sctpoutlier 2\ntest small\ntitle Small\ntestobj dcsctp\nsetup testobj role=server\n\
                     setup diagtool sctp.init streams=1\nconnect diagtool\n";
        let mut texts = [EVERYTHING, ABANDONED, PATHS, INTERLEAVING, small]
            .map(str::to_owned)
            .to_vec();
        // Fragments and interleaving change the same parts of the diagtool as other statements.
        let interleaving = small
            .replace(
                "role=server",
                "role=server\nsetup testobj sctp.interleaving=on",
            )
            .replace("init", "init ext=forward_tsn,idata");
        let send = "send testobj sctp.message sid=0 max_rtx=1 as a\n";
        let fragments =
            "send testobj sctp.message sid=0 size=3000 as b\nwait diagtool sctp.data of=b\n";
        let retransmission = "wait diagtool sctp.data of=a rtx>=1\n\
                              wait diagtool sctp.forward_tsn of=a\n\
                              observe diagtool for=1ms\ncheck testobj crash # x\n";
        let single_sack = "stop diagtool sctp.sack\nwait diagtool sctp.data of=a\n\
                           send diagtool sctp.sack cum_tsn=a.tsn\n";
        for rest in [
            send.to_owned(),
            format!("drop diagtool sctp.data of=a\n{send}{retransmission}"),
            format!("drop diagtool sctp.data of=a\n{send}{fragments}{retransmission}"),
            format!("delay diagtool sctp.sack until=rtx\n{send}{retransmission}"),
            format!("{send}{single_sack}"),
        ] {
            texts.push(format!("{interleaving}{rest}"));
        }
        let filled_up =
            "send diagtool sctp.data sid=0 size=1000 as c\nwait testobj sctp.message of=c\n";
        texts.push(format!("{small}{fragments}{filled_up}"));
        texts.push(format!("{small}{send}{single_sack}").replace(" max_rtx=1", ""));
        texts.push(format!("{PATHS}{fragments}"));
        // Unsigned comparisons with zero must also compile with warnings as errors.
        let setup = small.replace(
            "setup diagtool sctp.init streams=1",
            "setup testobj sctp.heartbeat=1s\nsetup diagtool sctp.init",
        );
        let mut counts = format!(
            "{setup}send testobj sctp.message as x\nwait diagtool sctp.data of=x\nobserve diagtool until=sctp.heartbeat\n"
        );
        for op in ["=", "!=", "<", "<=", ">", ">="] {
            counts.push_str(&format!("check diagtool sctp.data rtx{op}0 of=x # x\n"));
        }
        counts.push_str("check diagtool sctp.data rtx<=18446744073709551615 of=x # x\n");
        texts.push(format!(
            "{counts}sync measured\ncheck testobj sctp.status unack>=0\n"
        ));
        for dir in [
            "selftests/reproduced",
            "selftests/not_reproduced",
            "selftests/error",
        ] {
            for file in get_spec_files(Path::new(dir)).unwrap() {
                texts.push(std::fs::read_to_string(file).unwrap());
            }
        }
        for text in texts {
            let spec = Spec::parse(&text).unwrap();
            for stack in Stack::ALL {
                if spec.supports(stack) {
                    check(&spec, stack);
                }
            }
        }
    }

    #[test]
    fn rust_code_is_formatted() {
        for_each_variant(|spec, stack| {
            for file in generate(spec, stack, "test 01234567") {
                if file.name.ends_with(".rs") {
                    check_format(&file.content);
                }
            }
        });
    }

    /// The compiler finds everything in the diagtool that is missing or not used. The
    /// testobjects need an SCTP stack, so the self test compiles them. Without cargo, this
    /// also makes sure that the diagtool does not use dcsctp.
    #[test]
    fn diagtool_contains_only_what_it_needs() {
        let dir = std::env::temp_dir().join(format!("sctpoutlier-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut all_errors = String::new();
        for_each_variant(|spec, stack| {
            for file in generate(spec, stack, "test 01234567") {
                std::fs::write(dir.join(file.name), file.content).unwrap();
            }
            let output = Command::new("rustc")
                .args(["--edition", "2024", "--emit", "metadata", "-D", "warnings"])
                .arg("--out-dir")
                .arg(&dir)
                .arg(dir.join("diagtool.rs"))
                .output()
                .unwrap();
            if !output.status.success() {
                let errors = String::from_utf8_lossy(&output.stderr);
                all_errors += &format!("{} with {stack}: {errors}\n", spec.name);
            }
        });
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(all_errors.is_empty(), "{all_errors}");
    }

    /// A comment must not mention a function that this test does not contain.
    #[test]
    fn comments_only_mention_what_exists() {
        for_each_variant(|spec, stack| {
            let files = generate(spec, stack, "test 01234567");
            let code = |file: &&File| file.name.ends_with(".rs") || file.name.contains(".c");
            let code: Vec<_> = files.iter().filter(code).collect();
            let lines = || code.iter().flat_map(|file| file.content.lines());
            let names = base::names_in(lines());
            for line in lines().filter(|line| !line.contains("SPEC:")) {
                let comment = &line[base::without_comment(line).len()..];
                let quoted = comment.split('`').skip(1).step_by(2);
                let called = comment
                    .split("()")
                    .filter_map(|text| text.rsplit([' ', '`']).next());
                let called = called.take(comment.matches("()").count());
                for name in quoted.chain(called) {
                    let name = name.rsplit("::").next().unwrap_or_default();
                    let exists = names.contains(name) || names.contains(&format!(".{name}"));
                    assert!(exists, "{} has no {name}: {line}", spec.name);
                }
            }
        });
    }

    /// Makes sure that rustfmt would not change the code.
    fn check_format(code: &str) {
        let mut rustfmt = Command::new("rustfmt")
            .args(["--edition", "2024"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = rustfmt.stdin.take().unwrap();
        stdin.write_all(code.as_bytes()).unwrap();
        drop(stdin);
        // Not `--check`, because its exit code is 0 if the code comes from stdin.
        let output = rustfmt.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), code);
    }

    #[test]
    fn a_message_that_is_never_sent_only_has_a_name_if_it_is_used() {
        let code = |rest: &str| {
            let text = format!(
                "sctpoutlier 2\ntest small\ntitle Small\ntestobj dcsctp\n\
                 setup testobj role=server\nsetup testobj sctp.enable_stream_reset=on\n\
                 setup diagtool sctp.init ext=reconfig streams=1\nconnect diagtool\n\
                 hold diagtool sctp.data sid=0 as lost\n{rest}"
            );
            content(&text, Stack::Dcsctp, "diagtool.rs")
        };
        let call = "diagtool.data(0, 0, \"lost\");\n";
        assert!(code("").contains(&format!("is never sent.\n    {call}")));
        for rest in [
            "release diagtool lost\n",
            "send diagtool sctp.reconfig out_reset sids=0 last_tsn=lost.tsn as reset\n",
        ] {
            let code = code(rest);
            assert!(code.contains(&format!("    let lost = {call}")));
            assert!(!code.contains("is never sent"));
        }
    }

    #[test]
    fn every_statement_is_quoted() {
        for text in [EVERYTHING, ABANDONED, PATHS, INTERLEAVING] {
            let spec = Spec::parse(text).unwrap();
            for (stack, testobject) in [
                (Stack::Usrsctp, "testobject.c"),
                (Stack::Dcsctp, "testobject.rs"),
                (Stack::Cppdcsctp, "testobject.cc"),
            ] {
                if !spec.supports(stack) {
                    continue;
                }
                let files = generate(&spec, stack, "test 01234567");
                let source = |name| &files.iter().find(|f| f.name == name).unwrap().content;
                let diagtool = source("diagtool.rs");
                let testobject = source(testobject);
                for statement in spec.statements() {
                    let quote = format!(" SPEC: {}", statement.source);
                    let action = &statement.action;
                    let concerns_testobject = action.concerns_testobject();
                    assert_eq!(testobject.contains(&quote), concerns_testobject, "{quote}");
                    assert_eq!(diagtool.contains(&quote), !action.is_testobject_setup());
                }
            }
        }
    }

    #[test]
    fn says_when_the_stack_is_a_different_one() {
        let hint = "The test was made for dcsctp";
        for name in ["README.md", "diagtool.rs"] {
            assert!(!content(EVERYTHING, Stack::Dcsctp, name).contains(hint));
            assert!(content(EVERYTHING, Stack::Usrsctp, name).contains(hint));
        }
    }

    #[test]
    fn wraps_text() {
        assert_eq!(wrap("one two  three", 7), ["one two", "three"]);
        assert_eq!(wrap("incomprehensible", 5), ["incomprehensible"]);
        assert_eq!(
            wrap_paragraphs(&["a".into(), "b".into()], 9),
            ["a", "", "b"]
        );
        assert_eq!(sentence("usrsctp is slow"), "usrsctp is slow.");
        assert_eq!(sentence("it is slow."), "It is slow.");
    }

    #[test]
    fn a_comparison_and_its_early_exit_are_distinct() {
        use Comparison::*;
        for (count, expression, settled) in [
            (Eq(12), "n == 12", "n > 12"),
            (Ne(12), "n != 12", "n > 12"),
            (Lt(12), "n < 12", "n >= 12"),
            (Le(12), "n <= 12", "n > 12"),
            (Gt(12), "n > 12", "n > 12"),
            (Ge(12), "n >= 12", "n >= 12"),
        ] {
            assert_eq!(compare_count("n", count), expression);
            assert_eq!(compare_count("n", decided_at(count)), settled);
        }
    }

    #[test]
    fn short_forms_keep_the_original_quotes() {
        let source = "sctpoutlier 2\ntest short\ntitle Short\ntestobj dcsctp\n\
                  setup testobj role=server\nsetup diagtool sctp.init\nconnect diagtool\n\
                  send testobj sctp.message as a\nsync measured\n\
                  check testobj sctp.status unack<=12 # x\n";
        let diagtool = content(source, Stack::Dcsctp, "diagtool.rs");
        assert!(diagtool.contains("SPEC: setup diagtool sctp.init\n"));
        assert!(diagtool.contains("diagtool.connect(1)?"));
        assert!(diagtool.contains("diagtool.unacknowledged()? <= 12"));
        for (stack, file) in [
            (Stack::Usrsctp, "testobject.c"),
            (Stack::Dcsctp, "testobject.rs"),
            (Stack::Cppdcsctp, "testobject.cc"),
        ] {
            let code = content(source, stack, file);
            assert!(code.contains("SPEC: send testobj sctp.message as a"));
            assert!(code.contains("report_status("));
        }
    }
}
