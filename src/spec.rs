// SPDX-License-Identifier: MIT OR Apache-2.0

//! Parser for test specifications (`*.ospec.txt`).
//!
//! nom handles the syntax of a single line. `Spec::parse` turns the lines into
//! typed actions and checks what they mean: known commands and fields, order,
//! named values. It only accepts what the generator can turn into code.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::mem;
use std::num::NonZeroU32;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use nom::branch::alt;
use nom::bytes::complete::{tag, take_while1};
use nom::character::complete::{space0, space1};
use nom::combinator::{all_consuming, map, opt, rest};
use nom::multi::separated_list1;
use nom::sequence::{delimited, pair, preceded, separated_pair, terminated};
use nom::{IResult, Parser};

use crate::converter::{Line, lines};

pub const DSL_VERSION: u32 = 2;

/// Maximum number of runs per test, both in the header and on the command line.
const MAX_REPEAT: u32 = 100_000;
/// Names become identifiers and message texts. The limit keeps lines short.
const MAX_NAME_LENGTH: usize = 20;
/// More streams in one reset would not fit into one line of the generated code.
const MAX_RESET_STREAMS: usize = 4;
/// Largest text of a message in bytes. With all headers, also those of IPv6, the packet
/// is then not longer than the usual 1500 bytes.
const MAX_MESSAGE_SIZE: u16 = 1400;
/// Largest text of a message of the testobject in bytes. Every implementation accepts it
/// without a change of its options, and splits it into fragments.
const MAX_FRAGMENTED_SIZE: u64 = 64 * 1024;
/// Every SCTP receiver has to accept this many bytes, see RFC 9260.
const MIN_RECEIVE_BUFFER: u64 = 1500;
/// The limit for the streams also applies to messages that are dropped.
const MAX_DROPPED_MESSAGES: usize = 2;
/// How long the diagtool waits for each thing a test needs. The generated code contains
/// the same value as `TIMEOUT`.
const TIMEOUT: Duration = Duration::from_secs(10);
const MISSING_ROLE: &str = "`setup testobj role=server` is missing";
const CHECK_AFTER_OBSERVATION: &str = "`observe` needs a `check` directly below it that depends on what was observed. For anything that has to happen, use `wait`";
const SEND_AFTER_ABANDONMENT: &str = "`wait testobj sctp.send_failed` needs a `send testobj sctp.message` without `count`, `max_rtx` and `max_lifetime` directly below it";
/// Names that already have a meaning in the generated Rust code.
const RESERVED_NAMES: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "status", "struct", "super", "test", "trait", "true", "try",
    "type", "typeof", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// SCTP implementation a testobject can be based on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stack {
    Usrsctp,
    /// The Rust implementation.
    Dcsctp,
    /// The C++ implementation in WebRTC.
    Cppdcsctp,
}

impl Stack {
    pub const ALL: [Self; 3] = [Self::Usrsctp, Self::Dcsctp, Self::Cppdcsctp];
}

impl fmt::Display for Stack {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad(match self {
            Self::Usrsctp => "usrsctp",
            Self::Dcsctp => "dcsctp",
            Self::Cppdcsctp => "cppdcsctp",
        })
    }
}

impl FromStr for Stack {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let stack = Self::ALL.into_iter().find(|s| s.to_string() == text);
        stack.ok_or_else(|| {
            format!("unknown implementation `{text}`, expected `usrsctp`, `dcsctp` or `cppdcsctp`")
        })
    }
}

/// The local addresses of a test. Both sides use the same ones, path n connects the
/// n-th addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Addresses {
    #[default]
    Ipv4,
    TwoIpv4,
    Ipv6,
    Ipv4AndIpv6,
}

impl Addresses {
    pub fn list(self) -> &'static [&'static str] {
        match self {
            Self::Ipv4 => &["127.0.0.1"],
            Self::TwoIpv4 => &["127.0.0.1", "127.0.0.2"],
            Self::Ipv6 => &["::1"],
            Self::Ipv4AndIpv6 => &["127.0.0.1", "::1"],
        }
    }

    fn parse(key: &str, value: &str) -> Result<Self> {
        match value {
            "2" => Ok(Self::TwoIpv4),
            "ipv6" => Ok(Self::Ipv6),
            "ipv4,ipv6" => Ok(Self::Ipv4AndIpv6),
            _ => bail!(
                "`{key}` can only be `2` (127.0.0.1 and 127.0.0.2), `ipv4,ipv6` (127.0.0.1 and ::1) or `ipv6` (::1)"
            ),
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Spec {
    pub name: String,
    pub title: String,
    pub authors: Option<String>,
    pub link: Option<String>,
    /// A version of `stack` with the bug.
    affected: Option<Version>,
    // For external scripts only. Keep these in the comparison before and after `unify`.
    fixed: Option<Version>,
    flags: Vec<Flag>,
    repeat: Option<NonZeroU32>,
    /// The stack of the default testobject, the one the test was made for. The test
    /// can also be run with a different one.
    pub stack: Stack,
    pub addresses: Addresses,
    /// What the test shows, for the head of the files.
    pub description: Paragraphs,
    pub steps: Vec<Step>,
}

/// A version of an implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Version {
    /// The number of a release, such as `0.9.5.0`.
    Release(String),
    /// A complete git commit ID. A server does not accept a shortened one.
    Commit(String),
}

impl Version {
    fn parse(text: &str, stack: Stack) -> Result<Self> {
        let is_hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
        if text.len() == 40 && text.chars().all(is_hex) {
            return Ok(Self::Commit(text.to_owned()));
        }
        ensure!(
            stack != Stack::Cppdcsctp,
            "expected a commit ID of WebRTC with 40 digits, there are no releases"
        );
        let is_number = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
        ensure!(
            text.contains('.') && text.split('.').all(is_number),
            "expected a release such as `0.1.18` or a commit ID with 40 digits"
        );
        Ok(Self::Release(text.to_owned()))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Release(number) => write!(f, "{number}"),
            Self::Commit(id) => write!(f, "commit {id}"),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Flag {
    Race,
}

fn parse_flags(text: &str) -> Result<Vec<Flag>> {
    ensure!(!text.is_empty(), "`flags` needs at least one flag");
    let mut flags = Vec::new();
    for name in text.split_ascii_whitespace() {
        let flag = match name {
            "race" => Flag::Race,
            _ => bail!("unknown flag `{name}`, expected `race`"),
        };
        ensure!(!flags.contains(&flag), "flag `{name}` occurs twice");
        flags.push(flag);
    }
    Ok(flags)
}

pub fn parse_repeat(text: &str) -> Result<NonZeroU32> {
    text.parse::<NonZeroU32>()
        .ok()
        .filter(|count| count.get() <= MAX_REPEAT)
        .with_context(|| format!("expected an integer from 1 to {MAX_REPEAT}, got `{text}`"))
}

/// Text of a comment, one string per paragraph and without line breaks.
pub type Paragraphs = Vec<String>;

/// Statements that belong together, because no empty line or comment separates
/// them.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    /// The comment directly above the statements.
    pub explanation: Paragraphs,
    pub statements: Vec<Statement>,
}

#[derive(Debug)]
pub struct Statement {
    /// Source line for diagnostics. A conversion can insert or remove lines.
    pub line: usize,
    /// The line without its comment, to be quoted in the generated code.
    pub source: String,
    /// The comment at the end of the line.
    pub comment: Option<String>,
    /// Whether packets are logged during this statement.
    pub log: bool,
    pub action: Action,
}

/// Formatting can change the line number and spacing without changing the meaning.
impl PartialEq for Statement {
    fn eq(&self, other: &Self) -> bool {
        (&self.comment, self.log, &self.action) == (&other.comment, other.log, &other.action)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    // setup testobj
    /// The testobject waits for the association, the diagtool establishes it.
    BeServer,
    EnableStreamReset,
    /// One value for the initial, the smallest and the largest timeout.
    SetRto(Duration),
    /// How long the testobject sends nothing before it checks the path.
    SetHeartbeat(Time),
    DisableNagle,
    SetSendBuffer(Size),
    SetReceiveBuffer(Size),
    SetAddresses(Addresses),
    /// Fragments of several messages may alternate (RFC 8260).
    EnableInterleaving,
    // setup diagtool
    SetInit {
        streams: u16,
        extensions: Vec<Extension>,
        addresses: Addresses,
    },
    // diagtool
    Connect,
    SendData {
        name: String,
        sid: u16,
        /// `None` if the message is unordered.
        ssn: Option<u16>,
        /// Length of the text in bytes. `None` if the text is just the name.
        size: Option<u16>,
        hold: bool,
        /// Paths are counted from 1.
        path: usize,
    },
    Release {
        name: String,
        path: usize,
    },
    ResetStreams {
        name: String,
        sids: Vec<u16>,
        last: String,
    },
    SetSack(Sack),
    /// Acknowledge everything up to this message of the testobject, but nothing after it.
    SendSack(String),
    /// Wait until the FORWARD-TSN that skips the named message has arrived.
    WaitSkipped(String),
    /// Treat the first transmission of these messages of the testobject as lost.
    Drop(Vec<String>),
    /// Treat everything that arrives on this path as lost.
    StopPath(usize),
    ResumePath(usize),
    ShutDown,
    WaitAbort,
    /// Wait until the named message has been acknowledged.
    WaitSack(String),
    /// Wait until the named message has been reported as received, also after a gap.
    WaitSackOf(String),
    WaitResetResult {
        reset: String,
        expected: Option<ResetResult>,
    },
    /// Wait for a message of the testobject, or for its retransmissions.
    WaitMessage {
        name: String,
        retransmissions: Option<u32>,
        /// `None` if it may arrive on any path.
        path: Option<usize>,
    },
    // testobj
    Send {
        name: String,
        sid: u16,
        count: Option<u32>,
        each_acknowledged: bool,
        /// Length of the text. `None` if the text is just the name.
        size: Option<Size>,
        /// `None` if the messages are never abandoned.
        limit: Option<Limit>,
    },
    Flood {
        name: String,
        sid: u16,
        until: String,
    },
    WaitAcknowledged,
    /// Wait until the stack reports that it has abandoned a message.
    WaitAbandoned,
    WaitDelivery(String),
    // both
    /// Go on receiving and answering packets, and let the conditions below decide with
    /// what has happened.
    Observe(Observation),
    Sync(String),
    // Conditions that have to be true for the bug to count as reproduced.
    CheckResetResult {
        reset: String,
        expected: ResetResult,
    },
    /// The application has not received the message.
    CheckNotDelivered(String),
    /// The message has not been sent.
    CheckNotSent(String),
    CheckRetransmissions {
        name: String,
        count: Comparison,
    },
    CheckUnacknowledged(Comparison),
    /// The FORWARD-TSN that skips the message does not contain its SSN.
    CheckSkippedSsn(String),
    /// No FORWARD-TSN that skips the message has arrived.
    CheckNotSkipped(String),
    /// No SACK has arrived since this message, the last thing the diagtool has sent.
    CheckNotAnswered(String),
    /// The testobject has crashed.
    CheckCrash,
}

/// A comparison of a measured count with a nonnegative integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    Eq(u64),
    Ne(u64),
    Lt(u64),
    Le(u64),
    Gt(u64),
    Ge(u64),
}

/// When an observation ends, unless the conditions below it are certain earlier.
#[derive(Debug, Clone, PartialEq)]
pub enum Observation {
    /// When this time has passed.
    For(Time),
    /// After the next HEARTBEAT on every path, or after the second one on the given path.
    Heartbeat { path: Option<usize> },
    /// When this message of the testobject arrives.
    Message(String),
    /// When the application has received this message of the diagtool.
    Delivery(String),
    /// When the association has ended for the testobject.
    End,
}

/// An extension of SCTP the diagtool announces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Extension {
    Reconfig,
    ForwardTsn,
    /// Message interleaving. The testobject sends I-DATA instead of DATA.
    IData,
}

/// When a message is abandoned (partial reliability).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Limit {
    /// Instead of being retransmitted more often than this.
    Retransmissions(u16),
    /// When this time has passed since the application sent it.
    Lifetime(Time),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Sack {
    Never,
    Immediately,
    After(Time),
    AfterRetransmission,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResetResult {
    Performed,
    InProgress,
}

/// A duration, fixed or derived from the retransmission timeout (RTO).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Time {
    Fixed(Duration),
    RtoMultipliedBy(u32),
    RtoDividedBy(u32),
}

/// A number of bytes, in the unit of the specification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub number: u32,
    /// How often to multiply by 1024: 0 for bytes, 1 for `K`, 2 for `M`.
    pub kilo: usize,
}

impl Size {
    fn bytes(self) -> u64 {
        u64::from(self.number) << (10 * self.kilo)
    }
}

impl Action {
    pub fn is_setup(&self) -> bool {
        matches!(
            self,
            Self::BeServer
                | Self::EnableStreamReset
                | Self::SetRto(_)
                | Self::SetHeartbeat(_)
                | Self::DisableNagle
                | Self::SetSendBuffer(_)
                | Self::SetReceiveBuffer(_)
                | Self::SetAddresses(_)
                | Self::EnableInterleaving
                | Self::SetInit { .. }
        )
    }

    pub fn is_check(&self) -> bool {
        matches!(
            self,
            Self::CheckResetResult { .. }
                | Self::CheckNotDelivered(_)
                | Self::CheckNotSent(_)
                | Self::CheckRetransmissions { .. }
                | Self::CheckUnacknowledged(_)
                | Self::CheckSkippedSsn(_)
                | Self::CheckNotSkipped(_)
                | Self::CheckNotAnswered(_)
                | Self::CheckCrash
        )
    }

    /// Whether this is a condition that depends on the `observe` above it.
    pub fn needs_observation(&self) -> bool {
        matches!(
            self,
            Self::CheckNotDelivered(_)
                | Self::CheckNotSent(_)
                | Self::CheckRetransmissions { .. }
                | Self::CheckNotSkipped(_)
                | Self::CheckNotAnswered(_)
                | Self::CheckCrash
        )
    }

    /// Whether the testobject has to do something for this statement.
    pub fn concerns_testobject(&self) -> bool {
        match self {
            Self::SetInit { .. } => false,
            Self::Send { .. }
            | Self::Flood { .. }
            | Self::WaitAcknowledged
            | Self::WaitAbandoned
            | Self::WaitDelivery(_)
            | Self::Observe(Observation::Delivery(_) | Observation::End)
            | Self::Sync(_)
            | Self::CheckUnacknowledged(_) => true,
            other => other.is_setup(),
        }
    }

    /// Whether this can only be read in the code of the testobject.
    pub fn is_testobject_setup(&self) -> bool {
        self.is_setup() && self.concerns_testobject()
    }
}

/// One element of a line: a plain word or a comparison such as `sid=1`. The
/// operator may be surrounded by spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item<'a> {
    Word(&'a str),
    Field {
        key: &'a str,
        op: &'a str,
        value: &'a str,
    },
}

fn word(input: &str) -> IResult<&str, &str> {
    take_while1(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.').parse(input)
}

fn item(input: &str) -> IResult<&str, Item<'_>> {
    // Longer operators first, otherwise `<=` would be read as `<`.
    let op = alt((
        tag("!="),
        tag("<="),
        tag(">="),
        tag("="),
        tag("<"),
        tag(">"),
    ));
    let value = take_while1(|c: char| !c.is_whitespace() && !"#=<>!".contains(c));
    map(
        pair(word, opt(pair(delimited(space0, op, space0), value))),
        |(key, tail)| match tail {
            Some((op, value)) => Item::Field { key, op, value },
            None => Item::Word(key),
        },
    )
    .parse(input)
}

/// Parses one line into its items and its comment. Both may be missing.
pub fn line(input: &str) -> IResult<&str, (Vec<Item<'_>>, Option<&str>)> {
    all_consuming(pair(
        terminated(
            preceded(
                space0,
                map(
                    opt(separated_list1(space1, item)),
                    Option::unwrap_or_default,
                ),
            ),
            space0,
        ),
        opt(preceded(tag("#"), rest)),
    ))
    .parse(input)
}

/// Parses a line of the header: a keyword and the rest of the line as text.
pub fn header<'a>(keyword: &str, input: &'a str) -> Option<&'a str> {
    let mut header = separated_pair(tag::<_, _, nom::error::Error<&str>>(keyword), space1, rest);
    let (_, (_, text)) = header.parse(input).ok()?;
    Some(text.trim())
}

impl Spec {
    pub fn parse(text: &str) -> Result<Self> {
        Self::parse_lines(&lines(text))
    }

    /// Error messages contain the number that belongs to a line, not its position.
    pub fn parse_lines(lines: &[Line]) -> Result<Self> {
        check_characters(lines)?;
        let mut lines = lines.iter().peekable();
        let mut next_header = |keyword: &str| {
            let line = *lines.peek()?;
            let value = header(keyword, &line.text)?;
            lines.next();
            Some((line.number, value))
        };

        let (_, version) = next_header("sctpoutlier")
            .with_context(|| format!("line 1: expected `sctpoutlier {DSL_VERSION}`"))?;
        ensure!(
            !version.parse::<u32>().is_ok_and(|v| v > DSL_VERSION),
            "DSL version {version} is not supported, only up to {DSL_VERSION}. It needs a newer sctpoutlier"
        );
        ensure!(
            version.parse() == Ok(DSL_VERSION),
            "DSL version {version} is not supported, expected {DSL_VERSION}"
        );
        let (_, name) = next_header("test").context("line 2: expected `test <name>`")?;
        ensure!(
            word(name).is_ok_and(|(rest, _)| rest.is_empty()) && !name.contains('.'),
            "`{name}` is not a valid name"
        );
        let (_, title) = next_header("title").context("line 3: expected `title <text>`")?;
        ensure!(!title.is_empty(), "the title is empty");
        let authors = next_header("authors").map(|(_, text)| text);
        ensure!(authors != Some(""), "`authors` is empty");
        let link = next_header("link").map(|(_, text)| text);
        let affected = next_header("affected");
        let fixed = next_header("fixed");
        let flags = next_header("flags")
            .map(|(line, text)| parse_flags(text).with_context(|| format!("line {line}")))
            .transpose()?
            .unwrap_or_default();
        let repeat = next_header("repeat")
            .map(|(line, text)| {
                parse_repeat(text).with_context(|| format!("line {line}: `repeat`"))
            })
            .transpose()?;
        let Some((_, stack)) = next_header("testobj") else {
            if let Some(Line { number, text }) = lines.peek() {
                let key = text.split(' ').next().unwrap_or_default();
                if matches!(key, "affected" | "fixed" | "flags" | "repeat") {
                    ensure!(text != key, "line {number}: `{key}` needs a value");
                    bail!(
                        "line {number}: `{key}` is repeated or out of order. Use `affected`, `fixed`, `flags` and `repeat` at most once in this order"
                    );
                }
            }
            bail!(
                "the header must end with `testobj usrsctp`, `testobj dcsctp` or `testobj cppdcsctp`"
            );
        };
        let stack = Stack::from_str(stack).map_err(anyhow::Error::msg)?;
        let version = |key: &str, value: Option<(usize, &str)>| {
            value
                .map(|(line, text)| {
                    Version::parse(text, stack)
                        .with_context(|| format!("line {line}: `{key} {text}`"))
                })
                .transpose()
        };
        let affected = version("affected", affected)?;
        let fixed = version("fixed", fixed)?;

        let mut description = Paragraphs::new();
        let mut steps = Vec::new();
        let mut step = Step::default();
        let mut comment = Vec::new();
        let mut state = State::default();
        for Line { number, text: raw } in lines {
            let Ok((_, (items, trailing))) = line(raw) else {
                bail!("line {number}: syntax error in `{}`", raw.trim());
            };
            if items.is_empty() {
                // An empty line or a comment ends the step.
                if !step.statements.is_empty() {
                    steps.push(mem::take(&mut step));
                }
                match trailing {
                    Some(text) => comment.push(text.trim()),
                    None if description.is_empty() && steps.is_empty() => {
                        description = paragraphs(&mem::take(&mut comment));
                    }
                    // Not directly above a statement, only meant for readers of
                    // the specification.
                    None => comment.clear(),
                }
                continue;
            }
            if step.statements.is_empty() {
                step.explanation = paragraphs(&mem::take(&mut comment));
            }
            let source = match trailing {
                Some(text) => &raw[..raw.len() - text.len() - 1],
                None => raw.as_str(),
            };
            let (action, log) = state
                .statement(&items)
                .with_context(|| format!("line {number}"))?;
            let comment = trailing.map(str::trim).filter(|text| !text.is_empty());
            step.statements.push(Statement {
                line: *number,
                source: source.trim().to_owned(),
                comment: comment.map(str::to_owned),
                log,
                action,
            });
        }
        if !step.statements.is_empty() {
            steps.push(step);
        }
        state.finish()?;

        let spec = Self {
            name: name.to_owned(),
            title: title.to_owned(),
            authors: authors.map(str::to_owned),
            link: link.map(str::to_owned),
            affected,
            fixed,
            flags,
            repeat,
            stack,
            addresses: state.addresses,
            description,
            steps,
        };
        ensure!(
            spec.supports(stack),
            "{stack} does not support two addresses"
        );
        Ok(spec)
    }

    pub fn statements(&self) -> impl Iterator<Item = &Statement> {
        self.steps.iter().flat_map(|step| &step.statements)
    }

    /// Call once before formatting, while the line numbers still refer to the input file.
    pub fn print_warnings(&self, path: &Path) {
        let file = path.display();
        let mut checks = self.statements().filter(|s| s.action.is_check()).peekable();
        if checks.peek().is_none() {
            eprintln!(
                "warning: {file}: no check statement. A completed run always reports NOT REPRODUCED."
            );
        }
        for check in checks {
            if check.comment.is_none() {
                eprintln!(
                    "warning: {file}:{}: add a comment explaining what this check means",
                    check.line
                );
            }
        }
    }

    /// The version with the bug, `None` for a cross-check: there is no bug to be found.
    pub fn affected(&self, stack: Stack) -> Option<&Version> {
        self.affected.as_ref().filter(|_| stack == self.stack)
    }

    /// Whether the test can run with this stack. dcsctp, both in Rust and in C++, leaves the
    /// network to the application and does not know any addresses, so it cannot use several
    /// paths.
    pub fn supports(&self, stack: Stack) -> bool {
        stack == Stack::Usrsctp || self.addresses.list().len() == 1
    }
}

/// The text is copied into comments of the generated code. It must neither end
/// them nor contain anything invisible.
pub fn check_characters(lines: &[Line]) -> Result<()> {
    for Line { number, text } in lines {
        ensure!(
            !text.contains("*/") && !text.contains("/*"),
            "line {number}: `/*` and `*/` are not allowed"
        );
        ensure!(
            text.chars().all(|c| c == ' ' || c.is_ascii_graphic()),
            "line {number}: only printable ASCII characters and spaces are allowed"
        );
    }
    Ok(())
}

/// Joins the lines of a comment. Empty lines separate paragraphs.
fn paragraphs(lines: &[&str]) -> Paragraphs {
    lines
        .split(|line| line.is_empty())
        .filter(|lines| !lines.is_empty())
        .map(|lines| lines.join(" "))
        .collect()
}

/// The items of one statement. Every item has to be taken, so that nothing
/// remains unnoticed.
struct Args<'a> {
    command: &'a str,
    items: Vec<Item<'a>>,
    /// The fields the statement could have, for the error message.
    known: Vec<String>,
}

impl<'a> Args<'a> {
    /// The first item says what the verb is about, such as `sctp.data`.
    fn new(items: &[Item<'a>]) -> Result<Self> {
        let [Item::Word(command), items @ ..] = items else {
            bail!("the statement is incomplete, a word such as `sctp.data` is missing");
        };
        Ok(Self::of_verb(command, items))
    }

    /// For verbs that stand alone, such as `sync`.
    fn of_verb(command: &'a str, items: &[Item<'a>]) -> Self {
        let items = items.to_vec();
        let known = Vec::new();
        Self {
            command,
            items,
            known,
        }
    }

    /// Takes a plain word if it is there.
    fn word(&mut self, word: &str) -> bool {
        let position = self.items.iter().position(|i| *i == Item::Word(word));
        position.map(|p| self.items.remove(p)).is_some()
    }

    /// Takes a word and the one after it, such as `as old`.
    fn word_pair(&mut self, first: &str) -> Option<&'a str> {
        let position = self.items.iter().position(|i| *i == Item::Word(first))?;
        let Some(Item::Word(second)) = self.items.get(position + 1).copied() else {
            return None;
        };
        self.items.drain(position..position + 2);
        Some(second)
    }

    /// Takes a field together with its operator.
    fn field(&mut self, key: &str) -> Option<(&'a str, &'a str)> {
        self.known.push(key.to_owned());
        let index = self
            .items
            .iter()
            .position(|item| matches!(item, Item::Field { key: k, .. } if *k == key))?;
        match self.items.remove(index) {
            Item::Field { op, value, .. } => Some((op, value)),
            _ => None,
        }
    }

    fn optional_with(&mut self, key: &str, wanted_op: &str) -> Result<Option<&'a str>> {
        let Some((op, value)) = self.field(key) else {
            return Ok(None);
        };
        ensure!(op == wanted_op, "`{key}` needs `{wanted_op}`");
        Ok(Some(value))
    }

    /// Only measured counts allow all six operators.
    fn comparison(&mut self, key: &str) -> Result<Option<Comparison>> {
        let Some((op, value)) = self.field(key) else {
            return Ok(None);
        };
        let n = number(key, value)?;
        Ok(Some(match op {
            "=" => Comparison::Eq(n),
            "!=" => Comparison::Ne(n),
            "<" => Comparison::Lt(n),
            "<=" => Comparison::Le(n),
            ">" => Comparison::Gt(n),
            ">=" => Comparison::Ge(n),
            _ => bail!("unknown comparison `{op}`"),
        }))
    }

    fn optional(&mut self, key: &str) -> Result<Option<&'a str>> {
        self.optional_with(key, "=")
    }

    fn required_with(&mut self, key: &str, op: &str) -> Result<&'a str> {
        let value = self.optional_with(key, op)?;
        value.with_context(|| format!("`{}` needs `{key}{op}…`", self.command))
    }

    fn required(&mut self, key: &str) -> Result<&'a str> {
        self.required_with(key, "=")
    }

    /// Fails if there is something the command does not know.
    fn finish(self) -> Result<()> {
        match self.items.first() {
            None => Ok(()),
            Some(Item::Word(word)) => bail!("`{}` does not know `{word}`", self.command),
            Some(Item::Field { key, .. }) => {
                let known = match self.known.is_empty() {
                    true => String::new(),
                    false => format!(", only `{}`", self.known.join("`, `")),
                };
                bail!("`{}` has no field `{key}`{known}", self.command)
            }
        }
    }
}

/// What a name stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Named {
    /// Message of the diagtool.
    Data { sent: bool },
    Reset {
        /// Whether the answer is available for a `check`.
        result: bool,
    },
    /// Message of the testobject.
    Message {
        /// Whether the diagtool knows the TSN, because it has waited for it.
        received: bool,
    },
}

/// What has been specified so far.
#[derive(Default)]
struct State {
    names: HashMap<String, Named>,
    syncs: HashSet<String>,
    /// Sync point that ends the last flood, but has not been reached yet.
    open_sync: Option<String>,
    /// Options of the testobject that are already set.
    options: HashSet<String>,
    /// Retransmission timeout of the testobject, 0 if it is not set.
    rto: Duration,
    /// Number of streams, `None` before `setup diagtool sctp.init`.
    streams: Option<u16>,
    /// Extensions the diagtool announces.
    extensions: Vec<Extension>,
    /// Addresses of the diagtool.
    addresses: Addresses,
    /// Addresses of the testobject. They have to be the same.
    testobject_addresses: Addresses,
    stopped_path: Option<usize>,
    /// Whether SACKs have been stopped or delayed.
    sack_changed: bool,
    /// Whether SACKs are stopped at the moment.
    sack_stopped: bool,
    /// How many retransmissions of a message of the testobject the diagtool has waited
    /// for.
    retransmitted: HashMap<String, u32>,
    /// Messages of the testobject that are dropped. They are sent later.
    dropped: Vec<String>,
    /// Names of the messages with `max_rtx` or `max_lifetime`, and how many of them
    /// are sent.
    unreliable: Vec<(String, u32)>,
    /// Messages of the testobject with `size`. They can consist of several fragments.
    sized: HashSet<String>,
    /// Messages whose FORWARD-TSN the diagtool has waited for.
    awaited_skips: HashSet<String>,
    /// Name of the message whose SSN in the FORWARD-TSN is checked.
    skipped: Option<String>,
    /// Names of the single messages with `max_rtx=0`.
    never_retransmitted: HashSet<String>,
    /// Whether the testobject waits for an abandoned message. usrsctp hands all
    /// messages and events to a callback then, so that nothing else can wait.
    waits_for_abandonment: bool,
    /// Whether the statement before this one was this wait.
    after_abandonment: bool,
    /// Whether the testobject waits for anything else.
    receives: bool,
    connected: bool,
    /// Next SSN of every stream used so far.
    next_ssn: HashMap<u16, u16>,
    /// All messages of the diagtool, in the order in which they are sent.
    sent: Vec<String>,
    /// The message the diagtool has sent last. `None` if it was something else.
    last_sent: Option<String>,
    /// Whether what the testobject has answered since then may have been lost.
    answer_may_be_lost: bool,
    /// The testobject only reports messages from now on.
    only_receives: bool,
    /// Whether the statement before this one was a sync point.
    after_sync: bool,
    /// The `observe` directly above this statement, with only conditions between them.
    observation: Option<Observation>,
    /// Whether no condition depends on it yet.
    unused_observation: bool,
    /// Whether it was directly below a sync point.
    observed_after_sync: bool,
    /// Whether the testobject may still have to do something before it reports messages.
    testobject_busy: bool,
    /// Whether the diagtool has changed since the last sync point how it treats
    /// what it receives.
    changed_since_sync: bool,
    /// All conditions so far.
    checks: Vec<Action>,
    /// The testobject has ended, because it has answered the last question or
    /// because it may have crashed.
    ended: bool,
}

impl State {
    /// Turns a line into an action. Also returns whether it is logged.
    ///
    /// Every line starts with a verb. The second word says who acts, unless the
    /// verb concerns both sides.
    fn statement(&mut self, items: &[Item]) -> Result<(Action, bool)> {
        ensure!(
            !self.ended,
            "`check testobj sctp.status` and `check testobj crash` must be the last statement of the test"
        );
        let mut log = true;
        let had_waited = self.waits_for_abandonment;
        let action = match items {
            [Item::Word("sync"), rest @ ..] => {
                self.need_association()?;
                self.sync(rest, &mut log)?
            }
            [
                Item::Word(verb),
                Item::Word(actor @ ("testobj" | "diagtool")),
                rest @ ..,
            ] => {
                match *verb {
                    "setup" => ensure!(!self.connected, "`setup` must be above `connect`"),
                    "connect" => {}
                    _ => self.need_association()?,
                }
                match (*verb, *actor) {
                    ("setup", "testobj") => self.setup_testobject(rest)?,
                    ("setup", _) => self.setup_diagtool(rest)?,
                    ("check", "testobj") => self.check_testobject(rest)?,
                    ("check", _) => self.check_diagtool(rest)?,
                    (verb, "testobj") => self.testobject(verb, rest)?,
                    (verb, _) => self.diagtool(verb, rest, &mut log)?,
                }
            }
            [Item::Word(_), Item::Word(actor), ..] if is_future_actor(actor) => {
                bail!(
                    "`{actor}` is reserved, there can only be one `testobj` and one `diagtool` yet"
                )
            }
            [Item::Word(verb), ..] => {
                bail!("expected `diagtool` or `testobj` after the verb, `{verb} diagtool …`")
            }
            _ => bail!("a statement starts with a verb, such as `send`"),
        };
        if let Some(sync) = &self.open_sync
            && action.concerns_testobject()
        {
            ensure!(
                matches!(action, Action::Flood { .. }),
                "the testobject is busy until `sync {sync}`"
            );
        }
        // With two addresses, `connect diagtool` still waits for the second path when
        // the testobject can already send.
        if self.paths() > 1 {
            ensure!(
                !self.changed_since_sync
                    || !matches!(action, Action::Send { .. } | Action::Flood { .. }),
                "with two addresses, a `sync` is needed between `stop`, `delay` or `drop` and this line, otherwise the message could arrive too early"
            );
        }
        match &action {
            Action::SendData {
                name, hold: false, ..
            }
            | Action::Release { name, .. } => {
                self.last_sent = Some(name.clone());
                self.answer_may_be_lost = self.stopped_path.is_some();
            }
            Action::ResetStreams { .. } | Action::ShutDown => self.last_sent = None,
            Action::StopPath(_) => self.answer_may_be_lost = true,
            _ => {}
        }
        match action {
            Action::Sync(_) => self.changed_since_sync = false,
            Action::StopPath(_) | Action::Drop(_) => self.changed_since_sync = true,
            Action::SetSack(ref sack) if *sack != Sack::Immediately => {
                self.changed_since_sync = true;
            }
            _ => {}
        }
        self.after_sync = matches!(action, Action::Sync(_));
        if mem::take(&mut self.after_abandonment) {
            let sends_once = matches!(
                action,
                Action::Send {
                    count: None,
                    limit: None,
                    ..
                }
            );
            ensure!(sends_once, SEND_AFTER_ABANDONMENT);
        } else if had_waited {
            ensure!(
                !action.concerns_testobject(),
                "the testobject can only send one message after `wait testobj sctp.send_failed`"
            );
        }
        self.after_abandonment = action == Action::WaitAbandoned;
        if action.needs_observation() {
            self.unused_observation = false;
        }
        if action.is_check() {
            ensure!(
                !self.checks.contains(&action),
                "the same condition is already checked above"
            );
            self.checks.push(action.clone());
        } else {
            ensure!(!self.unused_observation, CHECK_AFTER_OBSERVATION);
            self.observation = match &action {
                Action::Observe(observation) => Some(observation.clone()),
                _ => None,
            };
            self.unused_observation = self.observation.is_some();
        }
        match action {
            Action::Sync(_)
            | Action::WaitDelivery(_)
            | Action::Observe(Observation::Delivery(_) | Observation::End) => {
                self.testobject_busy = false;
            }
            _ if action.is_setup() => {}
            _ => self.testobject_busy |= action.concerns_testobject(),
        }
        Ok((action, log))
    }

    /// Checks what can only be known at the end.
    fn finish(&self) -> Result<()> {
        ensure!(self.connected, "`connect diagtool` is missing");
        if let Some(sync) = &self.open_sync {
            bail!("`until={sync}` needs a `sync {sync}` further down");
        }
        for name in &self.dropped {
            self.message(name)?;
        }
        ensure!(!self.after_abandonment, SEND_AFTER_ABANDONMENT);
        // One FORWARD-TSN can skip several messages, but only contains the last SSN.
        if let Some(name) = &self.skipped {
            ensure!(
                self.unreliable == [(name.clone(), 1)],
                "`check diagtool sctp.forward_tsn of={name}` needs exactly one message with `max_rtx` or `max_lifetime`, `{name}`"
            );
        }
        ensure!(!self.unused_observation, CHECK_AFTER_OBSERVATION);
        Ok(())
    }

    /// Number of paths. Every path has one address on both sides.
    fn paths(&self) -> usize {
        self.addresses.list().len()
    }

    /// Whether the testobject sends I-DATA instead of DATA.
    fn interleaves(&self) -> bool {
        self.extensions.contains(&Extension::IData)
    }

    fn need_association(&self) -> Result<()> {
        ensure!(self.connected, "`connect diagtool` must come first");
        Ok(())
    }

    fn setup_testobject(&mut self, items: &[Item]) -> Result<Action> {
        let [Item::Field { key, op, value }] = items else {
            bail!("expected `setup testobj <setting>=<value>`");
        };
        ensure!(*op == "=", "`{key}` needs `=`");
        ensure!(
            *key == "role" || self.options.contains("role"),
            "`setup testobj role=server` must be first"
        );
        let action = match *key {
            "role" => {
                ensure!(*value == "server", "`role` can only be `server`");
                Action::BeServer
            }
            "sctp.rto" => {
                self.rto = duration(key, value)?;
                Action::SetRto(self.rto)
            }
            "sctp.heartbeat" => Action::SetHeartbeat(self.time(key, value)?),
            "sctp.sndbuf" => Action::SetSendBuffer(size(key, value)?),
            "sctp.rcvbuf" => {
                let size = size(key, value)?;
                ensure!(
                    size.bytes() >= MIN_RECEIVE_BUFFER,
                    "`{key}` must be at least {MIN_RECEIVE_BUFFER} bytes, which every SCTP receiver has to support"
                );
                Action::SetReceiveBuffer(size)
            }
            "sctp.addrs" => {
                self.testobject_addresses = Addresses::parse(key, value)?;
                Action::SetAddresses(self.testobject_addresses)
            }
            "sctp.enable_stream_reset" | "sctp.nodelay" | "sctp.interleaving" => {
                ensure!(*value == "on", "`{key}` can only be `on`");
                match *key {
                    "sctp.nodelay" => Action::DisableNagle,
                    "sctp.interleaving" => Action::EnableInterleaving,
                    _ => Action::EnableStreamReset,
                }
            }
            _ => bail!("unknown setting `{key}`"),
        };
        ensure!(
            self.options.insert(key.to_string()),
            "`{key}` is already set"
        );
        Ok(action)
    }

    fn setup_diagtool(&mut self, items: &[Item]) -> Result<Action> {
        let mut args = Args::new(items)?;
        ensure!(
            args.command == "sctp.init",
            "unknown setting `{}`",
            args.command
        );
        ensure!(self.streams.is_none(), "`sctp.init` is already set");
        let streams = number("streams", args.optional("streams")?.unwrap_or("1"))?;
        ensure!(streams > 0, "`streams` must be at least 1");
        let mut extensions = Vec::new();
        for name in args.optional("ext")?.into_iter().flat_map(|e| e.split(',')) {
            let extension = match name {
                "reconfig" => Extension::Reconfig,
                "forward_tsn" => Extension::ForwardTsn,
                "idata" => Extension::IData,
                other => bail!("unknown extension `{other}`"),
            };
            ensure!(
                !extensions.contains(&extension),
                "extension `{name}` occurs twice"
            );
            extensions.push(extension);
        }
        if let Some(value) = args.optional("addrs")? {
            self.addresses = Addresses::parse("addrs", value)?;
        }
        args.finish()?;
        self.streams = Some(streams);
        self.extensions.clone_from(&extensions);
        Ok(Action::SetInit {
            streams,
            extensions,
            addresses: self.addresses,
        })
    }

    fn sync(&mut self, items: &[Item], log: &mut bool) -> Result<Action> {
        let [Item::Word(name), rest @ ..] = items else {
            bail!("expected `sync <name>`");
        };
        check_name(name)?;
        let mut args = Args::of_verb("sync", rest);
        *log = log_field(&mut args)?;
        args.finish()?;
        ensure!(
            !self.only_receives,
            "the testobject only reports messages after `wait testobj sctp.message` or `check testobj no sctp.message`"
        );
        ensure!(
            self.syncs.insert((*name).to_owned()),
            "sync point `{name}` already exists"
        );
        self.open_sync.take_if(|sync| sync == name);
        Ok(Action::Sync((*name).to_owned()))
    }

    /// Everything the diagtool does except `setup` and `check`.
    fn diagtool(&mut self, verb: &str, items: &[Item], log: &mut bool) -> Result<Action> {
        let mut args = match verb {
            "connect" | "release" | "observe" => Args::of_verb(verb, items),
            // stop diagtool path=1
            "stop" | "resume" if matches!(items, [Item::Field { key: "path", .. }, ..]) => {
                Args::of_verb("path", items)
            }
            "send" | "hold" | "stop" | "resume" | "delay" | "drop" | "close" | "wait" => {
                Args::new(items)?
            }
            _ => bail!("the diagtool does not know the verb `{verb}`"),
        };
        *log = log_field(&mut args)?;
        let action = match (verb, args.command) {
            ("connect", _) => {
                ensure!(!self.connected, "the association already exists");
                ensure!(self.options.contains("role"), MISSING_ROLE);
                ensure!(
                    self.streams.is_some(),
                    "`setup diagtool sctp.init` is missing"
                );
                ensure!(
                    self.addresses == self.testobject_addresses,
                    "`setup testobj sctp.addrs` and `addrs` at `setup diagtool sctp.init` need the same value"
                );
                // The testobject only uses interleaving if both sides support it.
                ensure!(
                    self.options.contains("sctp.interleaving") == self.interleaves(),
                    "`setup testobj sctp.interleaving=on` and `idata` in `ext` at `setup diagtool sctp.init` need each other"
                );
                self.connected = true;
                Action::Connect
            }
            ("observe", _) => {
                self.observed_after_sync = self.after_sync;
                Action::Observe(self.diagtool_observation(&mut args)?)
            }
            ("send" | "hold", "sctp.data") => {
                ensure!(
                    !self.interleaves(),
                    "with `sctp.interleaving=on`, only the testobject can send messages, because the diagtool does not know how to send I-DATA"
                );
                let name = self.new_name(&mut args)?;
                let sid = self.message_stream(&mut args)?;
                let ssn = match (args.optional("ssn")?, args.optional("unordered")?) {
                    (None, Some("on")) => None,
                    (Some(_), Some("on")) => {
                        bail!("an unordered message has no `ssn`")
                    }
                    (_, Some(_)) => bail!("`unordered` can only be `on`"),
                    (Some(ssn), None) => Some(number("ssn", ssn)?),
                    (None, None) => Some(*self.next_ssn.entry(sid).or_default()),
                };
                if let Some(ssn) = ssn {
                    self.next_ssn.insert(sid, ssn.wrapping_add(1));
                }
                let size = match args.optional("size")? {
                    Some(value) => Some(message_size(value, &name)?),
                    None => None,
                };
                let hold = verb == "hold";
                // A held message gets its path when it is released.
                let path = if hold {
                    1
                } else {
                    self.path_to_send(&mut args)?
                };
                self.define(&name, Named::Data { sent: !hold });
                if !hold {
                    self.sent.push(name.clone());
                }
                Action::SendData {
                    name,
                    sid,
                    ssn,
                    size,
                    hold,
                    path,
                }
            }
            ("release", _) => {
                let path = self.path_to_send(&mut args)?;
                let [Item::Word(name)] = args.items[..] else {
                    bail!("`release` expects the name of a held message");
                };
                args.items.clear();
                ensure!(
                    self.names.get(name) == Some(&Named::Data { sent: false }),
                    "`{name}` is not the name of a held message"
                );
                self.names
                    .insert(name.to_owned(), Named::Data { sent: true });
                self.sent.push(name.to_owned());
                let name = name.to_owned();
                Action::Release { name, path }
            }
            ("send", "sctp.reconfig") => {
                ensure!(args.word("out_reset"), "`sctp.reconfig` needs `out_reset`");
                self.need_path(1)?;
                let name = self.new_name(&mut args)?;
                let mut sids = Vec::new();
                for sid in self.stream_field(&mut args, "sids")?.split(',') {
                    sids.push(self.stream(sid)?);
                }
                ensure!(
                    sids.len() <= MAX_RESET_STREAMS,
                    "`sids` can contain at most {MAX_RESET_STREAMS} streams"
                );
                let last = self.data_reference(args.required("last_tsn")?)?;
                for sid in &sids {
                    self.next_ssn.insert(*sid, 0);
                }
                self.define(&name, Named::Reset { result: false });
                Action::ResetStreams { name, sids, last }
            }
            ("stop" | "delay", "sctp.sack") => {
                ensure!(
                    self.dropped.is_empty(),
                    "`{verb} diagtool sctp.sack` cannot be combined with `drop`"
                );
                self.sack_changed = true;
                self.sack_stopped = verb == "stop";
                Action::SetSack(if verb == "stop" {
                    Sack::Never
                } else {
                    match (args.optional("by")?, args.optional("until")?) {
                        (Some(time), None) => Sack::After(self.time("by", time)?),
                        (None, Some("rtx")) => Sack::AfterRetransmission,
                        _ => bail!("`delay diagtool sctp.sack` needs `by=<time>` or `until=rtx`"),
                    }
                })
            }
            ("resume", "sctp.sack") => {
                ensure!(
                    self.sack_changed,
                    "`resume diagtool sctp.sack` needs `stop` or `delay` above it"
                );
                self.sack_stopped = false;
                Action::SetSack(Sack::Immediately)
            }
            ("send", "sctp.sack") => {
                ensure!(
                    self.sack_stopped,
                    "`send diagtool sctp.sack` needs `stop diagtool sctp.sack` above it, otherwise everything is acknowledged anyway"
                );
                Action::SendSack(self.message_reference(args.required("cum_tsn")?)?)
            }
            ("drop", "sctp.data") => Action::Drop(self.dropped_messages(args.required("of")?)?),
            ("stop", "path") => {
                let path = self.path(args.required("path")?)?;
                ensure!(self.stopped_path.is_none(), "one path has to work");
                self.stopped_path = Some(path);
                Action::StopPath(path)
            }
            ("resume", "path") => {
                let path = self.path(args.required("path")?)?;
                ensure!(
                    self.stopped_path.take() == Some(path),
                    "`resume diagtool path={path}` needs `stop diagtool path={path}` above it"
                );
                Action::ResumePath(path)
            }
            ("close", "sctp.shutdown") => {
                self.need_path(1)?;
                Action::ShutDown
            }
            ("wait", _) => self.diagtool_wait(&mut args)?,
            (verb, other) => bail!("the diagtool cannot `{verb}` `{other}`"),
        };
        args.finish()?;
        Ok(action)
    }

    /// When `observe diagtool` ends.
    fn diagtool_observation(&self, args: &mut Args) -> Result<Observation> {
        Ok(match (args.optional("for")?, args.optional("until")?) {
            (Some(time), None) => {
                // The messages of a flood could keep the diagtool busy without an end.
                if let Some(sync) = &self.open_sync {
                    bail!("`observe diagtool for={time}` must be below `sync {sync}`");
                }
                let time = self.time("for", time)?;
                let duration = self.duration_of(time);
                ensure!(
                    duration.as_millis() > 0 && duration <= TIMEOUT,
                    "`for` must be at least 1ms and at most {}s, like the timeout",
                    TIMEOUT.as_secs()
                );
                Observation::For(time)
            }
            (None, Some("sctp.heartbeat")) => {
                ensure!(
                    self.options.contains("sctp.heartbeat"),
                    "`until=sctp.heartbeat` needs `setup testobj sctp.heartbeat`"
                );
                let path = args.optional("path")?;
                let path = path.map(|path| self.path(path)).transpose()?;
                if let Some(path) = path {
                    self.need_path(path)?;
                }
                Observation::Heartbeat { path }
            }
            (None, Some("sctp.data")) => Observation::Message(self.message(args.required("of")?)?),
            _ => bail!(
                "`observe diagtool` needs `for=<time>`, `until=sctp.heartbeat` or `until=sctp.data of=<name>`"
            ),
        })
    }

    fn diagtool_wait(&mut self, args: &mut Args) -> Result<Action> {
        Ok(match args.command {
            "sctp.abort" => Action::WaitAbort,
            "sctp.sack" => match (args.optional("of")?, args.optional_with("cum_tsn", ">=")?) {
                (Some(name), None) => Action::WaitSackOf(self.sent_data(name)?),
                (None, Some(tsn)) => Action::WaitSack(self.data_reference(tsn)?),
                _ => bail!("`wait diagtool sctp.sack` needs `of=<name>` or `cum_tsn>=<name>.tsn`"),
            },
            "sctp.reconfig_resp" => {
                let reset = self.reset_reference(args.required("req")?)?;
                let expected = args.optional("result")?.map(reset_result).transpose()?;
                if expected.is_none() {
                    let known = Named::Reset { result: true };
                    self.names.insert(reset.clone(), known);
                }
                Action::WaitResetResult { reset, expected }
            }
            "sctp.data" => {
                let name = self.message(args.required("of")?)?;
                let retransmissions = match args.optional_with("rtx", ">=")? {
                    Some(times) => Some(number("rtx", times)?),
                    None => None,
                };
                ensure!(retransmissions != Some(0), "`rtx` must be at least 1");
                let path = args.optional("path")?;
                let path = path.map(|path| self.path(path)).transpose()?;
                if let Some(path) = path {
                    ensure!(
                        retransmissions.is_none(),
                        "`rtx` and `path` cannot be combined"
                    );
                    // Its fragments could arrive on different paths.
                    ensure!(
                        !self.sized.contains(&name),
                        "`path` cannot be combined with a message that has a `size`"
                    );
                    self.need_path(path)?;
                }
                self.names
                    .insert(name.clone(), Named::Message { received: true });
                if let Some(times) = retransmissions {
                    let awaited = self.retransmitted.entry(name.clone()).or_default();
                    *awaited = times.max(*awaited);
                }
                Action::WaitMessage {
                    name,
                    retransmissions,
                    path,
                }
            }
            "sctp.forward_tsn" => {
                let name = self.message(args.required("of")?)?;
                ensure!(
                    self.unreliable.iter().any(|(other, _)| *other == name),
                    "`{name}` needs `max_rtx` or `max_lifetime`, otherwise it is never abandoned"
                );
                self.names
                    .insert(name.clone(), Named::Message { received: true });
                self.awaited_skips.insert(name.clone());
                Action::WaitSkipped(name)
            }
            other => bail!("cannot wait for `{other}`"),
        })
    }

    /// Everything the testobject does except `setup` and `check`.
    fn testobject(&mut self, verb: &str, items: &[Item]) -> Result<Action> {
        let mut args = match verb {
            "send" | "flood" | "wait" => Args::new(items)?,
            "observe" => Args::of_verb(verb, items),
            _ => bail!("the testobject does not know the verb `{verb}`"),
        };
        let action = match (verb, args.command) {
            ("send", "sctp.message") => {
                self.testobject_is_free()?;
                let name = self.new_name(&mut args)?;
                let sid = self.message_stream(&mut args)?;
                let limit = self.limit(&mut args)?;
                let size = match args.optional("size")? {
                    Some(value) => Some(self.fragmented_size(value, &name)?),
                    None => None,
                };
                let count = match args.optional("count")? {
                    Some(count) => Some(number("count", count)?),
                    None => None,
                };
                let each_acknowledged = match args.optional("each")? {
                    None => false,
                    Some("sctp.dry") => true,
                    Some(_) => bail!("`each` can only be `sctp.dry`"),
                };
                ensure!(
                    count.is_some() || !each_acknowledged,
                    "`each` needs `count`"
                );
                self.receives |= each_acknowledged;
                if limit == Some(Limit::Retransmissions(0)) && count.is_none() {
                    self.never_retransmitted.insert(name.clone());
                }
                if limit.is_some() {
                    self.unreliable.push((name.clone(), count.unwrap_or(1)));
                }
                if size.is_some() {
                    self.sized.insert(name.clone());
                }
                self.define(&name, Named::Message { received: false });
                Action::Send {
                    name,
                    sid,
                    count,
                    each_acknowledged,
                    size,
                    limit,
                }
            }
            ("flood", "sctp.message") => {
                self.testobject_is_free()?;
                let name = self.new_name(&mut args)?;
                let sid = self.message_stream(&mut args)?;
                let until = args.required("until")?.to_owned();
                if let Some(sync) = &self.open_sync {
                    bail!("the testobject is busy until `sync {sync}`");
                }
                ensure!(
                    !self.syncs.contains(&until),
                    "sync point `{until}` has already passed"
                );
                self.open_sync = Some(until.clone());
                self.define(&name, Named::Message { received: false });
                Action::Flood { name, sid, until }
            }
            ("wait", "sctp.dry") => {
                self.testobject_is_free()?;
                self.receives = true;
                Action::WaitAcknowledged
            }
            ("wait", "sctp.send_failed") => {
                self.testobject_is_free()?;
                ensure!(
                    !self.unreliable.is_empty(),
                    "`wait testobj sctp.send_failed` needs a message with `max_rtx` or `max_lifetime` above it"
                );
                ensure!(
                    !self.receives,
                    "`wait testobj sctp.send_failed` cannot be combined with another `wait testobj` or `each=sctp.dry`"
                );
                self.waits_for_abandonment = true;
                Action::WaitAbandoned
            }
            ("wait", "sctp.message") => {
                let name = self.sent_data(args.required("of")?)?;
                self.only_receives = true;
                self.receives = true;
                Action::WaitDelivery(name)
            }
            ("observe", _) => {
                let observation = match args.optional("until")? {
                    Some("sctp.ended") => Observation::End,
                    Some("sctp.message") => {
                        Observation::Delivery(self.sent_data(args.required("of")?)?)
                    }
                    _ => bail!(
                        "`observe testobj` needs `until=sctp.ended` or `until=sctp.message of=<name>`"
                    ),
                };
                self.only_receives = true;
                self.receives = true;
                Action::Observe(observation)
            }
            (verb, other) => bail!("the testobject cannot `{verb}` `{other}`"),
        };
        args.finish()?;
        Ok(action)
    }

    /// Takes `max_rtx` or `max_lifetime`.
    fn limit(&self, args: &mut Args) -> Result<Option<Limit>> {
        let (key, limit) = match (args.optional("max_rtx")?, args.optional("max_lifetime")?) {
            (None, None) => return Ok(None),
            (Some(times), None) => {
                let times = number("max_rtx", times)?;
                ("max_rtx", Limit::Retransmissions(times))
            }
            (None, Some(time)) => ("max_lifetime", Limit::Lifetime(self.lifetime(time)?)),
            // usrsctp only accepts one of them per message.
            _ => bail!("`max_rtx` and `max_lifetime` cannot be combined"),
        };
        // Without this extension, no message can be abandoned.
        ensure!(
            self.extensions.contains(&Extension::ForwardTsn),
            "`{key}` needs `ext=forward_tsn` at `setup diagtool sctp.init`"
        );
        Ok(Some(limit))
    }

    /// The value of `size` for a message of the testobject.
    fn fragmented_size(&self, value: &str, name: &str) -> Result<Size> {
        let size = size("size", value)?;
        check_minimum_size(size.bytes(), name)?;
        ensure!(
            size.bytes() <= MAX_FRAGMENTED_SIZE,
            "`size` can be at most 64K for a message of the testobject"
        );
        // Only the first fragment contains the name.
        ensure!(
            !self.dropped.iter().any(|dropped| dropped == name),
            "`drop` cannot be combined with a message that has a `size`"
        );
        Ok(size)
    }

    /// The value of `max_lifetime`. usrsctp and cppdcsctp count whole milliseconds, so
    /// a shorter time would become 0.
    fn lifetime(&self, value: &str) -> Result<Time> {
        let time = self.time("max_lifetime", value)?;
        let duration = self.duration_of(time);
        ensure!(
            duration.as_millis() > 0 && duration.as_secs() < 3600,
            "`max_lifetime` must be at least 1ms and less than one hour"
        );
        Ok(time)
    }

    fn duration_of(&self, time: Time) -> Duration {
        match time {
            Time::Fixed(duration) => duration,
            Time::RtoMultipliedBy(factor) => self.rto.saturating_mul(factor),
            Time::RtoDividedBy(divisor) => self.rto / divisor,
        }
    }

    /// The names in `drop diagtool sctp.data of=…`. They are defined further down,
    /// otherwise the messages could have been acknowledged already.
    fn dropped_messages(&mut self, names: &str) -> Result<Vec<String>> {
        ensure!(
            !self.sack_changed,
            "`drop` cannot be combined with `stop` or `delay diagtool sctp.sack`"
        );
        ensure!(
            self.dropped.is_empty(),
            "there is already a `drop`, it can contain several messages: `of=a,b`"
        );
        let names: Vec<_> = names.split(',').map(str::to_owned).collect();
        ensure!(
            names.len() <= MAX_DROPPED_MESSAGES,
            "`drop` can contain at most {MAX_DROPPED_MESSAGES} messages"
        );
        for name in &names {
            check_name(name)?;
            ensure!(
                !self.names.contains_key(name),
                "`drop` must be above the line that sends `{name}`"
            );
        }
        self.dropped.clone_from(&names);
        Ok(names)
    }

    /// A condition the diagtool can evaluate from the packets it receives.
    fn check_diagtool(&mut self, items: &[Item]) -> Result<Action> {
        // check diagtool no sctp.data rtx of=last
        if let [Item::Word("no"), rest @ ..] = items {
            let mut args = Args::new(rest)?;
            // check diagtool no sctp.forward_tsn of=abandoned
            if args.command == "sctp.forward_tsn" {
                let name = self.message(args.required("of")?)?;
                args.finish()?;
                return self.check_not_skipped(name);
            }
            // check diagtool no sctp.sack
            if args.command == "sctp.sack" {
                args.finish()?;
                return self.check_not_answered();
            }
            ensure!(
                args.command == "sctp.data",
                "expected `no sctp.data`, `no sctp.forward_tsn` or `no sctp.sack`"
            );
            ensure!(
                args.field("rtx").is_none(),
                "`no sctp.data` only knows `rtx` without a number"
            );
            return self.check_sent(args, false);
        }
        let mut args = Args::new(items)?;
        // check diagtool sctp.data rtx of=limited
        if args.command == "sctp.data" {
            return self.check_sent(args, true);
        }
        // check diagtool sctp.forward_tsn of=abandoned ssn!=abandoned.ssn
        if args.command == "sctp.forward_tsn" {
            let name = self.message(args.required("of")?)?;
            ensure!(
                args.required_with("ssn", "!=")?.strip_suffix(".ssn") == Some(&name),
                "`ssn` can only be compared with `{name}.ssn`"
            );
            args.finish()?;
            ensure!(
                !self.interleaves(),
                "with `sctp.interleaving=on`, messages have no SSN"
            );
            ensure!(
                self.awaited_skips.contains(&name),
                "`wait diagtool sctp.forward_tsn of={name}` must be above this check"
            );
            ensure!(
                self.skipped.replace(name.clone()).is_none(),
                "`sctp.forward_tsn` can only be checked once"
            );
            return Ok(Action::CheckSkippedSsn(name));
        }
        // check diagtool sctp.reconfig_resp req=reset2.seq result=performed
        ensure!(
            args.command == "sctp.reconfig_resp",
            "expected `no sctp.data`, `no sctp.sack`, `sctp.data rtx`, `sctp.forward_tsn` or `sctp.reconfig_resp`"
        );
        let reset = self.reset_reference(args.required("req")?)?;
        ensure!(
            self.names[&reset] == Named::Reset { result: true },
            "`wait diagtool sctp.reconfig_resp req={reset}.seq` must be above this check"
        );
        let expected = reset_result(args.required("result")?)?;
        args.finish()?;
        Ok(Action::CheckResetResult { reset, expected })
    }

    /// Whether the FORWARD-TSN for a message is missing. Without the rules about the
    /// message, it could be missing because it is not needed.
    fn check_not_skipped(&self, name: String) -> Result<Action> {
        ensure!(
            self.dropped.contains(&name) && self.never_retransmitted.contains(&name),
            "`{name}` needs `max_rtx=0` without `count` and must be in `drop`, otherwise it could be acknowledged instead of abandoned"
        );
        ensure!(
            self.names[&name] == Named::Message { received: true },
            "`wait diagtool sctp.data of={name}` must be above `observe`, so that the time starts with the message"
        );
        ensure!(
            matches!(self.observation, Some(Observation::For(_))),
            "`observe diagtool for=<time>` must be directly above this check"
        );
        Ok(Action::CheckNotSkipped(name))
    }

    /// Whether the last message of the diagtool has not been answered with a SACK.
    fn check_not_answered(&self) -> Result<Action> {
        let name = self.last_sent.clone().context(
            "`no sctp.sack` is about the last message of the diagtool, so nothing else can be sent after it",
        )?;
        ensure!(
            !self.answer_may_be_lost,
            "the SACK for `{name}` could be lost, because of `stop diagtool path`"
        );
        ensure!(
            matches!(self.observation, Some(Observation::For(_))),
            "`observe diagtool for=<time>` must be directly above this check"
        );
        Ok(Action::CheckNotAnswered(name))
    }

    /// A comparison of retransmissions, or the absence of data or retransmissions.
    fn check_sent(&self, mut args: Args, positive: bool) -> Result<Action> {
        let name = self.message(args.required("of")?)?;
        ensure!(
            matches!(self.observation, Some(Observation::Heartbeat { .. })),
            "`observe diagtool until=sctp.heartbeat` must be directly above this check"
        );
        let count = if positive {
            args.comparison("rtx")?
                .or_else(|| args.word("rtx").then_some(Comparison::Ge(1)))
        } else {
            args.word("rtx").then_some(Comparison::Eq(0))
        };
        let action = if let Some(count) = count {
            ensure!(
                self.names[&name] == Named::Message { received: true },
                "`wait diagtool sctp.data of={name}` must be above this check"
            );
            // For a lower bound, wait for the expected retransmissions first.
            // Otherwise a HEARTBEAT could end the observation too early.
            let before = match count {
                Comparison::Ge(n) => n.saturating_sub(1),
                Comparison::Gt(n) => n,
                _ => 0,
            };
            ensure!(
                before <= u64::from(u32::MAX),
                "the required `wait` would exceed the maximum retransmission count of {}",
                u32::MAX
            );
            let awaited = self.retransmitted.get(&name).copied().unwrap_or(0);
            ensure!(
                u64::from(awaited) >= before,
                "`wait diagtool sctp.data of={name} rtx>={before}` must be above this check"
            );
            Action::CheckRetransmissions { name, count }
        } else {
            ensure!(
                !positive,
                "`check diagtool sctp.data` needs `rtx`. If the message has to arrive, use `wait diagtool sctp.data of={name}`"
            );
            // An earlier HEARTBEAT would say nothing about this message.
            ensure!(
                self.observed_after_sync,
                "`observe` needs a `sync` directly above it for this check, so that the time is defined"
            );
            Action::CheckNotSent(name)
        };
        args.finish()?;
        Ok(action)
    }

    /// A condition about what the application or the stack reports.
    fn check_testobject(&mut self, items: &[Item]) -> Result<Action> {
        // check testobj no sctp.message of=fresh
        if let [Item::Word("no"), rest @ ..] = items {
            let mut args = Args::new(rest)?;
            ensure!(args.command == "sctp.message", "expected `no sctp.message`");
            let name = args.required("of")?;
            args.finish()?;
            let name = self.sent_data(name)?;
            match &self.observation {
                Some(Observation::End) => {}
                Some(Observation::Delivery(last)) => {
                    // Messages sent earlier would have been reported earlier.
                    let mut earlier = self.sent.iter().take_while(|sent| *sent != last);
                    ensure!(
                        earlier.any(|sent| *sent == name),
                        "`{name}` must be sent before `{last}`, otherwise it could still be on its way"
                    );
                }
                // Otherwise the message could be missing because nothing reports it.
                Some(Observation::For(_)) => ensure!(
                    !self.testobject_busy,
                    "a `sync` is needed between the last line of the testobject and `observe`, so that it reports messages"
                ),
                _ => bail!(
                    "`observe testobj until=sctp.ended`, `observe testobj until=sctp.message of=<name>` or `observe diagtool for=<time>` must be directly above this check"
                ),
            }
            self.only_receives = true;
            return Ok(Action::CheckNotDelivered(name));
        }
        // check testobj crash
        if let [Item::Word("crash"), rest @ ..] = items {
            Args::of_verb("crash", rest).finish()?;
            ensure!(
                self.observation.is_some(),
                "`observe` must be directly above this check"
            );
            // The end of the testobject would be an error for the other conditions.
            ensure!(
                self.unused_observation,
                "`check testobj crash` cannot share its `observe` with a condition that depends on it as well"
            );
            self.ended = true;
            return Ok(Action::CheckCrash);
        }
        // check testobj sctp.status unack>=1
        let mut args = Args::new(items)?;
        ensure!(
            args.command == "sctp.status",
            "expected `no sctp.message`, `sctp.status` or `crash`"
        );
        self.testobject_is_free()?;
        ensure!(
            self.after_sync,
            "this check needs a `sync` directly above it, so that the time is defined"
        );
        let count = args
            .comparison("unack")?
            .context("`sctp.status` needs a comparison of `unack`")?;
        args.finish()?;
        self.ended = true;
        Ok(Action::CheckUnacknowledged(count))
    }

    fn testobject_is_free(&self) -> Result<()> {
        ensure!(
            !self.only_receives,
            "the testobject only reports messages after `wait testobj sctp.message` or `check testobj no sctp.message`"
        );
        Ok(())
    }

    /// Takes the name after `as`.
    fn new_name(&self, args: &mut Args) -> Result<String> {
        let name = args
            .word_pair("as")
            .with_context(|| format!("`{}` needs a name: `as <name>`", args.command))?;
        check_name(name)?;
        ensure!(
            !self.names.contains_key(name),
            "name `{name}` is already in use"
        );
        Ok(name.to_owned())
    }

    fn define(&mut self, name: &str, named: Named) {
        self.names.insert(name.to_owned(), named);
    }

    /// Returns the name in a value such as `last.tsn`.
    fn data_reference(&self, value: &str) -> Result<String> {
        let name = value.strip_suffix(".tsn").unwrap_or_default();
        ensure!(
            matches!(self.names.get(name), Some(Named::Data { .. })),
            "`{value}` is not the TSN of a message of the diagtool"
        );
        Ok(name.to_owned())
    }

    /// Returns the name in a value such as `first.tsn`, for a message of the testobject.
    fn message_reference(&self, value: &str) -> Result<String> {
        let name = value.strip_suffix(".tsn").unwrap_or_default();
        ensure!(
            matches!(self.names.get(name), Some(Named::Message { .. })),
            "`{value}` is not the TSN of a message of the testobject"
        );
        ensure!(
            self.names[name] == Named::Message { received: true },
            "`wait diagtool sctp.data of={name}` must be above this line, only what has arrived can be acknowledged"
        );
        Ok(name.to_owned())
    }

    /// Returns the name in a value such as `reset1.seq`.
    fn reset_reference(&self, value: &str) -> Result<String> {
        let name = value.strip_suffix(".seq").unwrap_or_default();
        ensure!(
            matches!(self.names.get(name), Some(Named::Reset { .. })),
            "`{value}` is not the number of a stream reset"
        );
        Ok(name.to_owned())
    }

    fn sent_data(&self, name: &str) -> Result<String> {
        ensure!(
            self.names.get(name) == Some(&Named::Data { sent: true }),
            "`{name}` is not a message the diagtool has sent"
        );
        Ok(name.to_owned())
    }

    fn message(&self, name: &str) -> Result<String> {
        ensure!(
            matches!(self.names.get(name), Some(Named::Message { .. })),
            "`{name}` is not a message of the testobject"
        );
        Ok(name.to_owned())
    }

    /// Only a single stream makes the choice implicit, also for the reset list.
    fn stream_field<'a>(&self, args: &mut Args<'a>, key: &str) -> Result<&'a str> {
        match (args.optional(key)?, self.streams) {
            (Some(value), _) => Ok(value),
            (None, Some(1)) => Ok("0"),
            (None, Some(n)) => bail!(
                "`{}` needs `{key}=…` (stream IDs 0 to {})",
                args.command,
                n - 1
            ),
            (None, None) => bail!("`setup diagtool sctp.init` is missing"),
        }
    }

    fn message_stream(&self, args: &mut Args) -> Result<u16> {
        self.stream(self.stream_field(args, "sid")?)
    }

    fn stream(&self, value: &str) -> Result<u16> {
        let streams = self
            .streams
            .context("`setup diagtool sctp.init` is missing")?;
        let sid = value.parse::<u16>().ok().filter(|&sid| sid < streams);
        sid.with_context(|| {
            format!(
                "stream {value} does not exist, valid IDs are 0 to {}",
                streams - 1
            )
        })
    }

    /// The number of a path. Path n connects the n-th addresses of both sides.
    fn path(&self, value: &str) -> Result<usize> {
        ensure!(
            self.paths() > 1,
            "`path` needs two addresses, `addrs=2` or `addrs=ipv4,ipv6` at `setup diagtool sctp.init`"
        );
        let path = number("path", value)?;
        ensure!(
            (1..=self.paths()).contains(&path),
            "path {path} does not exist, only 1 and 2"
        );
        Ok(path)
    }

    /// Takes `path`, by default the first one. Nothing can be sent on a stopped path.
    fn path_to_send(&self, args: &mut Args) -> Result<usize> {
        let path = args.optional("path")?;
        let path = path.map_or(Ok(1), |path| self.path(path))?;
        self.need_path(path)?;
        Ok(path)
    }

    fn need_path(&self, path: usize) -> Result<()> {
        ensure!(
            self.stopped_path != Some(path),
            "path {path} does not work here, because of `stop diagtool path={path}`"
        );
        Ok(())
    }

    /// A duration such as `1s`, or one derived from the RTO: `sctp.rto`, `5*sctp.rto`,
    /// `sctp.rto/2`.
    fn time(&self, key: &str, value: &str) -> Result<Time> {
        let (number_text, time): (_, fn(u32) -> Time) = if value == "sctp.rto" {
            ("1", Time::RtoMultipliedBy)
        } else if let Some(factor) = value.strip_suffix("*sctp.rto") {
            (factor, Time::RtoMultipliedBy)
        } else if let Some(divisor) = value.strip_prefix("sctp.rto/") {
            (divisor, Time::RtoDividedBy)
        } else {
            let fixed = duration(key, value).ok();
            return fixed.map(Time::Fixed).with_context(|| {
                format!(
                    "`{key}` must be a duration such as `10ms`, `1s`, `sctp.rto` or `sctp.rto/2`"
                )
            });
        };
        ensure!(
            self.options.contains("sctp.rto"),
            "`{value}` needs `setup testobj sctp.rto` above it"
        );
        let number = number(key, number_text)?;
        ensure!(number > 0, "`{value}` must not contain 0");
        Ok(time(number))
    }
}

/// Takes `log=on|off`. Returns true if it is missing.
fn log_field(args: &mut Args) -> Result<bool> {
    match args.optional("log")? {
        None | Some("on") => Ok(true),
        Some("off") => Ok(false),
        Some(_) => bail!("`log` must be `on` or `off`"),
    }
}

/// Whether this could be the name of an actor in a test with several testobjects
/// or diagtools. There is none yet. Such names cannot be used for anything else, so
/// that they can be added without changing the meaning of any specification.
fn is_future_actor(name: &str) -> bool {
    ["testobj", "diagtool"].iter().any(|actor| {
        let suffix = name.strip_prefix(actor);
        suffix.is_some_and(|suffix| suffix.chars().all(|c| c.is_ascii_digit()))
    })
}

/// Names are used as identifiers, so they follow the rules of Rust.
fn check_name(name: &str) -> Result<()> {
    let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    ensure!(
        valid,
        "`{name}` is not a valid name, use lower case letters, digits and `_`"
    );
    ensure!(
        name.len() <= MAX_NAME_LENGTH,
        "`{name}` is longer than {MAX_NAME_LENGTH} characters"
    );
    // `last` leads to variables such as `last_tsn`.
    let reserved = name.ends_with("_tsn") || name.ends_with("_result") || is_future_actor(name);
    ensure!(
        !reserved && !RESERVED_NAMES.contains(&name),
        "`{name}` is reserved"
    );
    Ok(())
}

fn reset_result(value: &str) -> Result<ResetResult> {
    match value {
        "performed" => Ok(ResetResult::Performed),
        "in_progress" => Ok(ResetResult::InProgress),
        _ => bail!("unknown result `{value}`, expected `performed` or `in_progress`"),
    }
}

fn number<T: std::str::FromStr>(key: &str, value: &str) -> Result<T> {
    value
        .parse()
        .ok()
        .with_context(|| format!("`{key}` must be a number, not `{value}`"))
}

fn duration(key: &str, value: &str) -> Result<Duration> {
    let parsed = if let Some(number) = value.strip_suffix("ms") {
        number.parse().map(Duration::from_millis)
    } else {
        value
            .strip_suffix('s')
            .unwrap_or_default()
            .parse()
            .map(Duration::from_secs)
    };
    parsed
        .ok()
        .filter(|time| time.as_secs() < 3600)
        .with_context(|| format!("`{key}` must be a duration such as `10ms` or `1s`"))
}

/// The length of a message whose text starts with its name.
fn message_size(value: &str, name: &str) -> Result<u16> {
    let size = number("size", value)?;
    check_minimum_size(u64::from(size), name)?;
    ensure!(
        size <= MAX_MESSAGE_SIZE,
        "`size` can be at most {MAX_MESSAGE_SIZE}, because the message has to fit into one packet"
    );
    Ok(size)
}

fn check_minimum_size(size: u64, name: &str) -> Result<()> {
    ensure!(
        size >= name.len() as u64,
        "`size` must be at least {}, because the text starts with `{name}`",
        name.len()
    );
    Ok(())
}

fn size(key: &str, value: &str) -> Result<Size> {
    let (digits, kilo) = match value.strip_suffix('K') {
        Some(digits) => (digits, 1),
        None => value.strip_suffix('M').map_or((value, 0), |d| (d, 2)),
    };
    digits
        .parse()
        .ok()
        // The option is a signed 32 bit number in C.
        .filter(|number: &u32| {
            let bytes = u64::from(*number) * 1024_u64.pow(kilo);
            i32::try_from(bytes).is_ok()
        })
        .map(|number| Size {
            number,
            kilo: kilo as usize,
        })
        .with_context(|| format!("`{key}` must be a size such as `4096`, `64K` or `2M`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "sctpoutlier 2\ntest demo\ntitle Demo\ntestobj dcsctp\n\n";
    const SETUP: &str = "setup testobj role=server\n\
                         setup testobj sctp.rto=20ms\n\
                         setup testobj sctp.heartbeat=5*sctp.rto\n\
                         setup diagtool sctp.init ext=reconfig streams=3\n\
                         connect diagtool\n";

    fn parse(body: &str) -> Result<Spec> {
        Spec::parse(&format!("{HEADER}{SETUP}{body}"))
    }

    fn error(body: &str) -> String {
        format!("{:#}", parse(body).unwrap_err())
    }

    #[test]
    fn parses_items_and_comments() {
        let (_, (items, comment)) =
            line("  wait diagtool sctp.sack cum_tsn >= old.tsn  # comment").unwrap();
        assert_eq!(items.len(), 4);
        assert_eq!(
            items[3],
            Item::Field {
                key: "cum_tsn",
                op: ">=",
                value: "old.tsn"
            }
        );
        assert_eq!(comment, Some(" comment"));
        assert_eq!(
            line("# only a comment").unwrap().1,
            (vec![], Some(" only a comment"))
        );
        assert_eq!(line("").unwrap().1, (vec![], None));
    }

    #[test]
    fn separates_description_steps_and_explanations() {
        let text = format!(
            "{HEADER}# What the\n# test shows.\n#\n# More.\n\n# Ignored.\n\n# Setup.\n{SETUP}\n\
             # First.\nsend diagtool sctp.data sid=0 as a   # trailing\n# Second.\n\
             send diagtool sctp.data sid=0 as b\n"
        );
        let spec = Spec::parse(&text).unwrap();
        assert_eq!(spec.description, ["What the test shows.", "More."]);
        let explanations: Vec<_> = spec.steps.iter().map(|s| s.explanation.join("|")).collect();
        assert_eq!(explanations, ["Setup.", "First.", "Second."]);
        let statement = &spec.steps[1].statements[0];
        assert_eq!(statement.source, "send diagtool sctp.data sid=0 as a");
        assert_eq!(statement.comment.as_deref(), Some("trailing"));
    }

    #[test]
    fn defaults_to_one_stream_on_both_sides() {
        let explicit = format!("{HEADER}{SETUP}").replace("streams=3", "streams=1");
        let implicit = explicit.replace(" streams=1", "");
        let body = "hold diagtool sctp.data sid=0 as lost\n\
                send diagtool sctp.data sid=0 as next\n\
                send diagtool sctp.reconfig out_reset sids=0 last_tsn=next.tsn as reset\n\
                send testobj sctp.message sid=0 as answer\n\
                flood testobj sctp.message sid=0 as data until=done\nsync done\n";
        let short = body.replace(" sid=0", "").replace(" sids=0", "");
        let actions = |text: String| {
            Spec::parse(&text)
                .unwrap()
                .statements()
                .map(|s| s.action.clone())
                .collect::<Vec<_>>()
        };
        let expected = actions(format!("{explicit}{body}"));
        assert_eq!(actions(format!("{implicit}{short}")), expected);
        assert_eq!(actions(format!("{explicit}{short}")), expected);
        assert_eq!(actions(format!("{implicit}{body}")), expected);
        assert!(Spec::parse(&implicit.replace(" ext=reconfig", "")).is_ok());
        for streams in ["0", "65536", "1 streams=1"] {
            assert!(
                Spec::parse(&explicit.replace("streams=1", &format!("streams={streams}"))).is_err()
            );
        }
        for field in ["sid=1", "sids=1", "sid=65536", "sid=bad"] {
            let key = if field.starts_with("sids") {
                "sids=0"
            } else {
                "sid=0"
            };
            let invalid = body.replace(key, field);
            let err = Spec::parse(&format!("{implicit}{invalid}")).unwrap_err();
            assert!(format!("{err:#}").contains("0 to 0"));
        }
        for statement in [
            "send diagtool sctp.data as a",
            "hold diagtool sctp.data as a",
            "send testobj sctp.message as a",
            "flood testobj sctp.message as a until=done",
            "send diagtool sctp.data sid=0 as a\nsend diagtool sctp.reconfig out_reset last_tsn=a.tsn as r",
        ] {
            assert!(error(statement).contains("0 to 2"), "{statement}");
        }
    }

    #[test]
    fn comparisons_are_only_for_measured_counts() {
        use Comparison::*;
        let status = "sync s\ncheck testobj sctp.status unack";
        let repeated = "send testobj sctp.message sid=0 as a\n\
                    wait diagtool sctp.data of=a rtx>=12\n\
                    observe diagtool until=sctp.heartbeat\ncheck diagtool sctp.data rtx";
        for (op, count) in [
            ("=", Eq(12)),
            ("!=", Ne(12)),
            ("<", Lt(12)),
            ("<=", Le(12)),
            (">", Gt(12)),
            (">=", Ge(12)),
        ] {
            let last = |text: String| {
                parse(&text)
                    .unwrap()
                    .statements()
                    .last()
                    .unwrap()
                    .action
                    .clone()
            };
            assert_eq!(
                last(format!("{status} {op} 12 # x")),
                Action::CheckUnacknowledged(count)
            );
            assert_eq!(
                last(format!("{repeated}{op}12 of=a # x")),
                Action::CheckRetransmissions {
                    name: "a".into(),
                    count
                }
            );
            if op != "=" {
                assert!(parse(&format!("send diagtool sctp.data sid{op}1 as a")).is_err());
            }
        }
        for value in ["-1", "bad", "18446744073709551616"] {
            assert!(parse(&format!("{status}={value} # x")).is_err());
            assert!(parse(&format!("{repeated}={value} of=a # x")).is_err());
        }
        assert!(parse(&format!("{status}=1 unack<=2 # x")).is_err());
        assert!(parse(&format!("{repeated}=1 rtx<=2 of=a # x")).is_err());
    }

    #[test]
    fn counts_the_ssn_per_stream() {
        let spec = parse(
            "send diagtool sctp.data sid=1 as a\nsend diagtool sctp.data sid=1 as b\n\
             send diagtool sctp.data sid=2 as c\n\
             send diagtool sctp.reconfig out_reset sids=1 last_tsn=b.tsn as r\n\
             send diagtool sctp.data sid=1 as d\nsend diagtool sctp.data sid=1 ssn=7 as e\n\
             send diagtool sctp.data sid=1 unordered=on as g\n\
             send diagtool sctp.data sid=1 as f\n",
        )
        .unwrap();
        let numbers: Vec<_> = spec
            .statements()
            .filter_map(|s| match s.action {
                Action::SendData { ssn, .. } => Some(ssn),
                _ => None,
            })
            .collect();
        let ordered = |ssn| Some(ssn);
        assert_eq!(numbers[..5], [0, 1, 0, 0, 7].map(ordered));
        assert_eq!(numbers[5..], [None, Some(8)]);

        let unordered = "send diagtool sctp.data sid=1 as a unordered";
        assert!(error(&format!("{unordered}=on ssn=1")).contains("has no `ssn`"));
        assert!(error(&format!("{unordered}=off")).contains("can only be `on`"));
    }

    #[test]
    fn reports_errors_with_line_numbers() {
        assert!(
            error("send diagtool sctp.dta sid=1")
                .contains("line 11: the diagtool cannot `send` `sctp.dta`")
        );
        assert!(
            error("\nsend diagtool sctp.data sid=1 sdi=1 as a")
                .contains("line 12: `sctp.data` has no field `sdi`, only `log`, `sid`, `ssn`, `unordered`, `size`, `path`")
        );
        assert!(error("send diagtool sctp.data sid=").contains("line 11: syntax error"));
        assert!(error("send diagtool sctp.data as a").contains("`sctp.data` needs `sid=…`"));
        assert!(error("send diagtool sctp.data sid=1").contains("needs a name"));
        assert!(error("send diagtool sctp.data sid=3 as a").contains("stream 3 does not exist"));
        assert!(error("send diagtool sctp.data sid=1 as Old").contains("not a valid name"));
        assert!(error("send diagtool sctp.data sid=1 as loop").contains("reserved"));
        assert!(error("send sctp.data sid=1").contains("expected `diagtool` or `testobj`"));
        assert!(error("throw diagtool sctp.data").contains("does not know the verb `throw`"));
        assert!(error("flood diagtool sctp.data").contains("does not know the verb `flood`"));
        assert!(error("send testobj sctp.data").contains("cannot `send` `sctp.data`"));
        assert!(error("wait diagtool sctp.sack cum_tsn>=x.tsn").contains("`x.tsn` is not the TSN"));
        assert!(error("wait diagtool sctp.sack cum_tsn=x.tsn").contains("`cum_tsn` needs `>=`"));
    }

    #[test]
    fn checks_the_order_of_setup_and_actions() {
        assert!(error("setup testobj sctp.nodelay=on").contains("must be above `connect`"));
        let missing = |text: &str| format!("{:#}", Spec::parse(text).unwrap_err());
        let twice = "setup testobj role=server\nsetup testobj sctp.nodelay=on\n\
                     setup testobj sctp.nodelay=on";
        assert!(missing(&format!("{HEADER}{twice}")).contains("`sctp.nodelay` is already set"));
        assert!(missing(HEADER).contains("`connect diagtool` is missing"));
        assert!(missing(&format!("{HEADER}connect diagtool")).contains("role=server` is missing"));
        let late = format!("{HEADER}setup testobj sctp.nodelay=on\nsetup testobj role=server");
        assert!(missing(&late).contains("must be first"));
        assert!(missing(&late.replace("server", "client")).contains("must be first"));
        assert!(
            missing(&format!("{HEADER}setup testobj role=client")).contains("only be `server`")
        );
        assert!(missing(&format!("{HEADER}setup testobj server")).contains("<setting>=<value>"));
        assert!(missing(&format!("{HEADER}sync a")).contains("must come first"));
    }

    #[test]
    fn a_message_can_be_held_back_until_the_end() {
        let hold = "hold diagtool sctp.data sid=0 as a\n";
        parse(hold).unwrap();
        let observe = "observe diagtool for=1s\n";
        let check = "check testobj no sctp.message of=a # x\n";
        let error = error(&format!("{hold}{observe}{check}"));
        assert!(error.contains("`a` is not a message the diagtool has sent"));
    }

    #[test]
    fn knows_the_stack() {
        assert_eq!(parse("").unwrap().stack, Stack::Dcsctp);
        let other = format!("{HEADER}{SETUP}").replace("dcsctp", "usrsctp");
        assert_eq!(Spec::parse(&other).unwrap().stack, Stack::Usrsctp);
        let other = format!("{HEADER}{SETUP}").replace("dcsctp", "cppdcsctp");
        assert_eq!(Spec::parse(&other).unwrap().stack, Stack::Cppdcsctp);
        let error = |header: String| {
            let error = Spec::parse(&format!("{header}{SETUP}")).unwrap_err();
            format!("{error:#}")
        };
        let unknown = error(HEADER.replace("dcsctp", "lksctp"));
        assert!(unknown.contains("unknown implementation `lksctp`"));
        let missing = error(HEADER.replace("testobj dcsctp\n", ""));
        assert!(missing.contains("must end with `testobj usrsctp`"));
    }

    #[test]
    fn knows_the_authors() {
        let parse = |authors: &str| {
            let header = HEADER.replace("testobj", &format!("{authors}testobj"));
            Spec::parse(&format!("{header}{SETUP}"))
        };
        assert_eq!(parse("").unwrap().authors, None);
        let spec = parse("authors Jane Doe and Claude Opus 5.6\n").unwrap();
        assert_eq!(
            spec.authors.as_deref(),
            Some("Jane Doe and Claude Opus 5.6")
        );
        assert!(parse("authors \n").is_err());
    }

    fn with_metadata(fields: &str, stack: Stack) -> Result<Spec, String> {
        let header = HEADER.replace("testobj dcsctp", &format!("{fields}testobj {stack}"));
        Spec::parse(&format!("{header}{SETUP}")).map_err(|error| format!("{error:#}"))
    }

    #[test]
    fn checks_affected_and_fixed_against_the_same_version_rules() {
        let commit = "47da144588680d084d8b3774320d5ac791fbf2be";
        let fix = "1234567890abcdef1234567890abcdef12345678";
        for stack in Stack::ALL {
            let spec = with_metadata(&format!("affected {commit}\nfixed {fix}\n"), stack).unwrap();
            let expected = Version::Commit(commit.to_owned());
            assert_eq!(spec.fixed, Some(Version::Commit(fix.to_owned())));
            assert_eq!(spec.affected(stack), Some(&expected));
            let others = Stack::ALL.into_iter().filter(|other| *other != stack);
            assert!(
                others
                    .into_iter()
                    .all(|other| spec.affected(other).is_none())
            );
        }
        let spec = with_metadata("affected 0.9.5.0\n", Stack::Usrsctp).unwrap();
        let expected = Version::Release("0.9.5.0".to_owned());
        assert_eq!(spec.affected(Stack::Usrsctp), Some(&expected));
        let upper = commit.to_uppercase();
        for field in ["affected", "fixed"] {
            for wrong in ["", "47da144", "master", "v0.1.18", "0.1.", "118", &upper] {
                let error =
                    with_metadata(&format!("{field} {wrong}\n"), Stack::Dcsctp).unwrap_err();
                assert!(error.contains("expected a release"), "{wrong}: {error}");
                assert!(error.contains(&format!("line 4: `{field} ")), "{error}");
            }
            let error = with_metadata(&format!("{field} 0.1.18\n"), Stack::Cppdcsctp).unwrap_err();
            assert!(error.contains("there are no releases"), "{error}");
        }
    }

    #[test]
    fn accepts_each_combination_of_optional_metadata() {
        for fixed in ["", "fixed 1.2.3\n"] {
            for flags in ["", "flags race\n"] {
                for count in [None, Some(1), Some(100), Some(100_000)] {
                    let repeat = count.map(|n| format!("repeat {n}\n")).unwrap_or_default();
                    let fields = format!("{fixed}{flags}{repeat}");
                    let spec = with_metadata(&fields, Stack::Usrsctp).unwrap();
                    let version = (!fixed.is_empty()).then(|| Version::Release("1.2.3".into()));
                    assert_eq!(spec.fixed, version);
                    assert_eq!(spec.flags.contains(&Flag::Race), !flags.is_empty());
                    assert_eq!(spec.repeat.map(NonZeroU32::get), count);
                }
            }
        }
    }

    #[test]
    fn rejects_invalid_metadata_on_the_offending_line() {
        for (fields, reason) in [
            ("flags", "needs a value"),
            ("flags   ", "at least one flag"),
            ("flags race  race", "occurs twice"),
            ("flags race unknown", "unknown flag `unknown`"),
            ("flags race,race", "unknown flag"),
            ("repeat", "needs a value"),
            ("repeat abc", "integer"),
            ("repeat 0", "1 to 100000"),
            ("repeat 100001", "1 to 100000"),
            ("repeat 4294967296", "1 to 100000"),
            ("repeat -1", "integer"),
            ("repeat 1.5", "integer"),
            ("repeat 1 2", "integer"),
        ] {
            let error = with_metadata(&format!("{fields}\n"), Stack::Dcsctp).unwrap_err();
            assert!(
                error.starts_with("line 4:") && error.contains(reason),
                "{error}"
            );
        }
        for field in ["fixed 1.2", "flags race", "repeat 2"] {
            let error = with_metadata(&format!("{field}\n{field}\n"), Stack::Dcsctp).unwrap_err();
            assert!(
                error.starts_with("line 5:") && error.contains("repeated"),
                "{error}"
            );
        }
        let error = with_metadata("repeat 2\nfixed 1.2\n", Stack::Dcsctp).unwrap_err();
        assert!(
            error.starts_with("line 5:") && error.contains("order"),
            "{error}"
        );
    }

    #[test]
    fn reserves_the_names_of_further_actors() {
        assert!(error("wait testobj2 sctp.dry").contains("`testobj2` is reserved"));
        assert!(error("wait diagtool2 sctp.abort").contains("`diagtool2` is reserved"));
        for name in ["testobj", "testobj2", "diagtool", "diagtool12"] {
            let send = format!("send diagtool sctp.data sid=0 as {name}");
            assert!(error(&send).contains("is reserved"), "{name}");
        }
        parse("send diagtool sctp.data sid=0 as testobject").unwrap();
    }

    #[test]
    fn checks_paths() {
        let two = format!("{HEADER}{SETUP}")
            .replace("testobj dcsctp", "testobj usrsctp")
            .replace("streams=3", "streams=3 addrs=2")
            .replace(
                "setup diagtool",
                "setup testobj sctp.addrs=2\nsetup diagtool",
            );
        let parse_two = |body: &str| Spec::parse(&format!("{two}{body}"));
        let error_two = |body: &str| format!("{:#}", parse_two(body).unwrap_err());
        let spec = parse_two(
            "send diagtool sctp.data sid=0 as a\nsend diagtool sctp.data sid=0 as b path=2\n\
             send testobj sctp.message sid=0 as c\nstop diagtool path=1\n\
             wait diagtool sctp.data of=c path=2\nresume diagtool path=1\n\
             close diagtool sctp.shutdown\n",
        )
        .unwrap();
        assert!(spec.supports(Stack::Usrsctp) && !spec.supports(Stack::Dcsctp));
        let paths = spec.statements().filter_map(|s| match s.action {
            Action::SendData { path, .. } => Some(path),
            _ => None,
        });
        assert_eq!(paths.collect::<Vec<_>>(), [1, 2]);

        let send = "send diagtool sctp.data sid=0 as a";
        assert!(error(&format!("{send} path=2")).contains("`path` needs two addresses"));
        assert!(error("stop diagtool path=1").contains("`path` needs two addresses"));
        assert!(error_two(&format!("{send} path=3")).contains("path 3 does not exist"));
        assert!(error_two("hold diagtool sctp.data sid=0 as a path=2").contains("no field `path`"));
        assert!(error_two("resume diagtool path=1").contains("needs `stop diagtool path=1`"));
        assert!(error_two("stop diagtool path=1\nstop diagtool path=2").contains("has to work"));
        let stopped = format!("stop diagtool path=1\n{send}");
        assert!(error_two(&stopped).contains("path 1 does not work here"));
        parse_two(&format!("{stopped} path=2")).unwrap();
        let message = "send testobj sctp.message sid=0 as m\n";
        let wait = format!("{message}wait diagtool sctp.data of=m rtx>=1 path=2");
        assert!(error_two(&wait).contains("cannot be combined"));

        let observe = "observe diagtool until=sctp.heartbeat";
        let check = "check diagtool no sctp.data of=m # not sent";
        let observed = |start: &str, path: &str| -> Result<Option<usize>> {
            let spec = parse_two(&format!("{start}{message}sync a\n{observe}{path}\n{check}"))?;
            let observed = spec.statements().find_map(|s| match s.action {
                Action::Observe(Observation::Heartbeat { path }) => Some(path),
                _ => None,
            });
            Ok(observed.unwrap())
        };
        assert_eq!(observed("", "").unwrap(), None);
        assert_eq!(observed("", " path=2").unwrap(), Some(2));
        let stopped = "stop diagtool path=1\nsync stopped\n";
        assert_eq!(observed(stopped, "").unwrap(), None);
        assert_eq!(observed(stopped, " path=2").unwrap(), Some(2));
        assert!(observed(stopped, " path=1").is_err());
        let one = format!("{message}sync a\n{observe} path=1\n{check}");
        assert!(error(&one).contains("needs two addresses"));

        // The testobject must not be faster than the diagtool.
        for change in [
            "stop diagtool sctp.sack",
            "drop diagtool sctp.data of=m",
            "stop diagtool path=1",
        ] {
            let text = format!("{change}\n{message}");
            assert!(error_two(&text).contains("a `sync` is needed"));
            parse_two(&format!("{change}\nsync a\n{message}")).unwrap();
        }
        parse(&format!("stop diagtool sctp.sack\n{message}")).unwrap();

        let error = |text: &str| format!("{:#}", Spec::parse(text).unwrap_err());
        assert!(error(&two.replace(" addrs=2", "")).contains("need the same value"));
        let mixed = two.replace(" addrs=2", " addrs=ipv4,ipv6");
        assert!(error(&mixed).contains("need the same value"));
        let mixed = two.replace("addrs=2", "addrs=ipv4,ipv6");
        let spec = Spec::parse(&format!("{mixed}{send} path=2")).unwrap();
        assert_eq!(spec.addresses.list(), ["127.0.0.1", "::1"]);
        assert!(!spec.supports(Stack::Dcsctp));
        let ipv6 = two.replace("addrs=2", "addrs=ipv6");
        assert!(Spec::parse(&ipv6).unwrap().supports(Stack::Dcsctp));
        assert!(error(&format!("{ipv6}{send} path=1")).contains("needs two addresses"));
        assert!(error(&two.replace("addrs=2", "addrs=ipv6,ipv4")).contains("can only be `2`"));
        assert!(error(&two.replace("usrsctp", "dcsctp")).contains("dcsctp does not support"));
        assert!(error(&two.replace("sctp.addrs=2", "sctp.addrs=3")).contains("can only be `2`"));
    }

    #[test]
    fn checks_log() {
        parse("stop diagtool sctp.sack log=off\nsync a log=on").unwrap();
        assert!(error("stop diagtool sctp.sack log=no").contains("`log` must be `on` or `off`"));
        assert!(error("wait testobj sctp.dry log=off").contains("has no field `log`"));
    }

    #[test]
    fn checks_sync_points() {
        parse("flood testobj sctp.message sid=0 as x until=a\nsync a\n").unwrap();
        assert!(
            error("flood testobj sctp.message sid=0 as x until=a").contains("needs a `sync a`")
        );
        assert!(
            error("sync a\nflood testobj sctp.message sid=0 as x until=a")
                .contains("already passed")
        );
        assert!(
            error("flood testobj sctp.message sid=0 as x until=a\nsync b\nsync a")
                .contains("busy until `sync a`")
        );
        assert!(error("sync a\nsync a").contains("line 12: sync point `a` already exists"));
        assert!(
            error("send diagtool sctp.data sid=0 as a\nwait testobj sctp.message of=a\nsync a")
                .contains("only reports messages")
        );
    }

    #[test]
    fn checks_durations_and_sizes() {
        assert!(error("delay diagtool sctp.sack by=10").contains("`by` must be a duration"));
        assert!(error("delay diagtool sctp.sack by=10").contains("`sctp.rto`"));
        parse("delay diagtool sctp.sack by=sctp.rto/2").unwrap();
        for rto in ["sctp.rto", "1*sctp.rto"] {
            let spec = parse(&format!("delay diagtool sctp.sack by={rto}")).unwrap();
            let last = spec.statements().last().unwrap();
            let same = Action::SetSack(Sack::After(Time::RtoMultipliedBy(1)));
            assert_eq!(last.action, same);
        }
        assert!(error("delay diagtool sctp.sack by=sctp.rto/0").contains("must not contain 0"));
        assert!(error("delay diagtool sctp.sack by=x*sctp.rto").contains("must be a number"));
        for value in ["sctp.rto", "2*sctp.rto"] {
            let early = format!("setup testobj role=server\nsetup testobj sctp.heartbeat={value}");
            let early = Spec::parse(&format!("{HEADER}{early}")).unwrap_err();
            assert!(format!("{early:#}").contains("needs `setup testobj sctp.rto` above it"));
        }
        let itself = "setup testobj role=server\nsetup testobj sctp.rto=sctp.rto";
        let itself = Spec::parse(&format!("{HEADER}{itself}")).unwrap_err();
        assert!(format!("{itself:#}").ends_with("must be a duration such as `10ms` or `1s`"));
        let bytes = |text| size("x", text).map(|s| (s.number, s.kilo)).ok();
        assert_eq!(bytes("4096"), Some((4096, 0)));
        assert_eq!(bytes("2M"), Some((2, 2)));
        assert_eq!(bytes("2048M"), None);
        assert_eq!(bytes("big"), None);
    }

    #[test]
    fn checks_the_size_of_the_receive_buffer() {
        let setup = |value| {
            let line = format!("setup testobj role=server\nsetup testobj sctp.rcvbuf={value}\n");
            let rest = "setup diagtool sctp.init streams=1\nconnect diagtool\n";
            Spec::parse(&format!("{HEADER}{line}{rest}"))
        };
        setup("1500").unwrap();
        setup("5K").unwrap();
        for value in ["1499", "1K", "0"] {
            let error = format!("{:#}", setup(value).unwrap_err());
            assert!(error.contains("line 7: `sctp.rcvbuf` must be at least 1500 bytes"));
        }
    }

    #[test]
    fn checks_the_size_of_a_message() {
        let spec = parse(
            "hold diagtool sctp.data sid=1 as lost\n\
             send diagtool sctp.data sid=1 size=1400 as largest\n\
             send diagtool sctp.data sid=1 unordered=on size=8 as smallest\n\
             release diagtool lost\n",
        )
        .unwrap();
        let sizes: Vec<_> = spec
            .statements()
            .filter_map(|s| match s.action {
                Action::SendData { size, .. } => Some(size),
                _ => None,
            })
            .collect();
        assert_eq!(sizes, [None, Some(1400), Some(8)]);

        let size = |size| {
            error(&format!(
                "send diagtool sctp.data sid=1 size={size} as fill"
            ))
        };
        assert!(size("3").contains("must be at least 4, because the text starts with `fill`"));
        assert!(size("1401").contains("can be at most 1400"));
        assert!(size("1K").contains("`size` must be a number"));
        assert!(size("70000").contains("`size` must be a number"));
    }

    #[test]
    fn checks_the_size_of_a_message_with_fragments() {
        let send = |fields| format!("send testobj sctp.message sid=1 {fields} as large\n");
        let sizes = ["size=5", "size=6000 max_rtx=0", "size=64K count=2"].map(|fields| {
            let setup = SETUP.replace("ext=reconfig", "ext=forward_tsn");
            let spec = Spec::parse(&format!("{HEADER}{setup}{}", send(fields))).unwrap();
            let action = spec.statements().last().unwrap().action.clone();
            match action {
                Action::Send { size, .. } => size.unwrap().bytes(),
                _ => panic!("no message"),
            }
        });
        assert_eq!(sizes, [5, 6000, 65536]);
        let size = |size| error(&send(size));
        assert!(
            size("size=4").contains("must be at least 5, because the text starts with `large`")
        );
        assert!(size("size=65537").contains("can be at most 64K"));
        assert!(size("size=1M").contains("can be at most 64K"));
        let drop = format!("drop diagtool sctp.data of=large\n{}", send("size=6000"));
        assert!(error(&drop).contains("`drop` cannot be combined"));
    }

    #[test]
    fn checks_a_single_sack() {
        let start = "stop diagtool sctp.sack\nsend testobj sctp.message sid=1 as a\n";
        let wait = "wait diagtool sctp.data of=a\n";
        let sack = "send diagtool sctp.sack cum_tsn=a.tsn\n";
        let spec = parse(&format!("{start}{wait}{sack}{sack}")).unwrap();
        let action = &spec.statements().last().unwrap().action;
        assert_eq!(*action, Action::SendSack("a".to_owned()));

        assert!(error(&format!("{start}{sack}")).contains("`wait diagtool sctp.data of=a` must"));
        let needs_stop = "needs `stop diagtool sctp.sack` above it";
        for mode in [
            "resume diagtool sctp.sack",
            "delay diagtool sctp.sack by=1ms",
        ] {
            assert!(error(&format!("{start}{wait}{mode}\n{sack}")).contains(needs_stop));
        }
        let without_stop = "send testobj sctp.message sid=1 as a\n";
        assert!(error(&format!("{without_stop}{wait}{sack}")).contains(needs_stop));
        for value in ["a", "b.tsn", "own.tsn"] {
            let own = "send diagtool sctp.data sid=0 as own\n";
            let sack = format!("send diagtool sctp.sack cum_tsn={value}\n");
            let error = error(&format!("{start}{wait}{own}{sack}"));
            assert!(error.contains(&format!("`{value}` is not the TSN of a message")));
        }
    }

    #[test]
    fn checks_interleaving() {
        let parse = |option: &str, ext: &str, body: &str| {
            let setup = SETUP.replace("role=server\n", &format!("role=server\n{option}"));
            let setup = setup.replace("ext=reconfig", ext);
            Spec::parse(&format!("{HEADER}{setup}{body}"))
        };
        let on = "setup testobj sctp.interleaving=on\n";
        assert!(parse(on, "ext=forward_tsn,idata", "").is_ok());
        for (option, ext) in [(on, "ext=forward_tsn"), ("", "ext=idata")] {
            let error = format!("{:#}", parse(option, ext, "").unwrap_err());
            assert!(error.contains("need each other"));
        }
        let error = |body| {
            let error = parse(on, "ext=forward_tsn,idata", body).unwrap_err();
            format!("{error:#}")
        };
        assert!(error("send diagtool sctp.data sid=0 as a").contains("only the testobject can"));
        let skip = "send testobj sctp.message sid=0 max_rtx=0 as a\n\
                    wait diagtool sctp.forward_tsn of=a\n\
                    check diagtool sctp.forward_tsn of=a ssn!=a.ssn # x";
        assert!(error(skip).contains("messages have no SSN"));
        let off = "setup testobj sctp.interleaving=off\n";
        let off = parse(off, "ext=idata", "").unwrap_err();
        assert!(format!("{off:#}").contains("can only be `on`"));
    }

    #[test]
    fn checks_acknowledgements() {
        let modes = "stop diagtool sctp.sack\nresume diagtool sctp.sack\n\
                     delay diagtool sctp.sack by=10ms\ndelay diagtool sctp.sack until=rtx\n";
        let spec = parse(modes).unwrap();
        let modes: Vec<_> = spec
            .statements()
            .filter_map(|s| match &s.action {
                Action::SetSack(sack) => Some(sack.clone()),
                _ => None,
            })
            .collect();
        let delay = Time::Fixed(Duration::from_millis(10));
        assert_eq!(
            modes,
            [
                Sack::Never,
                Sack::Immediately,
                Sack::After(delay),
                Sack::AfterRetransmission
            ]
        );
        assert!(error("resume diagtool sctp.sack").contains("needs `stop` or `delay` above"));
        assert!(error("stop diagtool sctp.sack by=10ms").contains("has no field `by`"));
        for fields in ["", " until=dry", " by=10ms until=rtx"] {
            let delay = format!("delay diagtool sctp.sack{fields}");
            assert!(error(&delay).contains("needs `by=<time>` or `until=rtx`"));
        }
        assert!(error("set diagtool sctp.sack off").contains("does not know the verb `set`"));
    }

    #[test]
    fn checks_whether_a_message_is_answered() {
        let send = "send diagtool sctp.data sid=0 as a\n";
        let observe = "observe diagtool for=sctp.rto\n";
        let check = "check diagtool no sctp.sack # x\n";
        let wait = "wait diagtool sctp.sack of=a\n";
        let next = "hold diagtool sctp.data sid=0 as b\nrelease diagtool b\n";
        // The same condition about a different message.
        let body = format!("{send}{wait}{observe}{check}{next}{observe}{check}");
        let spec = parse(&body).unwrap();
        let actions: Vec<_> = spec.statements().map(|s| &s.action).collect();
        assert!(actions.contains(&&Action::WaitSackOf("a".into())));
        assert!(actions.contains(&&Action::CheckNotAnswered("a".into())));
        assert_eq!(actions.last(), Some(&&Action::CheckNotAnswered("b".into())));
        assert!(error(&format!("{send}{observe}{check}{check}")).contains("already checked"));

        assert!(error(&format!("{send}{check}")).contains("directly above this check"));
        let heartbeat = "observe diagtool until=sctp.heartbeat\n";
        let until = error(&format!("{send}{heartbeat}{check}"));
        assert!(until.contains("`observe diagtool for=<time>` must be directly above"));
        assert!(
            error(&format!(
                "{send}{observe}check diagtool no sctp.sack of=a # x"
            ))
            .contains("`of`")
        );

        // Something else was sent last, or nothing at all.
        let reset = "send diagtool sctp.reconfig out_reset sids=0 last_tsn=a.tsn as r\n";
        let close = "close diagtool sctp.shutdown\n";
        for before in ["", &format!("{send}{reset}"), &format!("{send}{close}")] {
            let error = error(&format!("{before}{observe}{check}"));
            assert!(error.contains("about the last message"), "{error}");
        }
        // A message that is held back does not count.
        let hold = "hold diagtool sctp.data sid=1 as c\n";
        let spec = parse(&format!("{send}{hold}{observe}{check}release diagtool c\n")).unwrap();
        let answered = Action::CheckNotAnswered("a".into());
        assert!(spec.statements().any(|s| s.action == answered));

        // The message has to be sent, and there is only one way to name it.
        let held = "hold diagtool sctp.data sid=0 as a\nwait diagtool sctp.sack of=a\n";
        assert!(error(held).contains("`a` is not a message the diagtool has sent"));
        for fields in ["", " of=a cum_tsn>=a.tsn"] {
            let error = error(&format!("{send}wait diagtool sctp.sack{fields}"));
            assert!(error.contains("needs `of=<name>` or `cum_tsn>=<name>.tsn`"));
        }

        // A SACK can arrive on the path that does not work.
        let setup = "sctpoutlier 2\ntest demo\ntitle Demo\ntestobj usrsctp\n\n\
                     setup testobj role=server\nsetup testobj sctp.addrs=2\n\
                     setup diagtool sctp.init streams=1 addrs=2\nconnect diagtool\n";
        let observe = observe.replace("sctp.rto", "1s");
        let send = send.replace("as a", "as a path=2");
        let parse = |body: String| Spec::parse(&format!("{setup}{body}{observe}{check}"));
        let [stop, resume] = ["stop", "resume"].map(|verb| format!("{verb} diagtool path=1\n"));
        parse(send.clone()).unwrap();
        parse(format!("{stop}{resume}{send}")).unwrap();
        for body in [
            format!("{stop}{send}"),
            format!("{send}{stop}"),
            format!("{stop}{send}{resume}"),
        ] {
            let error = format!("{:#}", parse(body).unwrap_err());
            assert!(error.contains("could be lost"), "{error}");
        }
    }

    #[test]
    fn checks_dropped_messages() {
        let drop = "drop diagtool sctp.data of=a,b\n";
        let send = "send testobj sctp.message sid=0 as a\nsend testobj sctp.message sid=0 as b\n";
        let spec = parse(&format!("{drop}{send}")).unwrap();
        let names = ["a", "b"].map(str::to_owned).to_vec();
        assert!(
            spec.statements()
                .any(|s| s.action == Action::Drop(names.clone()))
        );

        assert!(error(drop).contains("is not a message of the testobject"));
        assert!(error(&format!("{send}{drop}")).contains("above the line that sends `a`"));
        assert!(error("drop diagtool sctp.data of=a,b,c").contains("at most 2"));
        assert!(error("drop diagtool sctp.data").contains("needs `of=…`"));
        assert!(error(&format!("{drop}drop diagtool sctp.data of=c")).contains("already a `drop`"));
        for sack in [
            "stop diagtool sctp.sack\n",
            "delay diagtool sctp.sack until=rtx\n",
        ] {
            assert!(error(&format!("{drop}{sack}")).contains("cannot be combined with `drop`"));
            assert!(error(&format!("{sack}{drop}")).contains("cannot be combined with `stop`"));
        }
    }

    #[test]
    fn checks_conditions() {
        let body = "send diagtool sctp.data sid=1 as a\n\
                    send diagtool sctp.reconfig out_reset sids=1 last_tsn=a.tsn as r\n\
                    wait diagtool sctp.reconfig_resp req=r.seq\n\
                    send testobj sctp.message sid=0 as m\nwait diagtool sctp.data of=m\nsync s\n";
        for condition in [
            "check diagtool sctp.reconfig_resp req=r.seq result=performed # x",
            "check diagtool sctp.reconfig_resp req=r.seq result = in_progress # x",
            "check testobj sctp.status unack>=1 # x",
            "observe diagtool until=sctp.heartbeat\ncheck diagtool no sctp.data rtx of=m # x",
            "observe diagtool until=sctp.heartbeat\ncheck diagtool sctp.data rtx of=m # x",
            "wait diagtool sctp.data of=m rtx>=1\nobserve diagtool until=sctp.heartbeat\n\
             check diagtool sctp.data rtx>=2 of=m # x",
            "observe diagtool until=sctp.heartbeat\ncheck diagtool no sctp.data of=m # x",
            "observe testobj until=sctp.ended\ncheck testobj no sctp.message of=a # x",
            "send diagtool sctp.data sid=0 as b\nobserve testobj until=sctp.message of=b\n\
             check testobj no sctp.message of=a # x",
        ] {
            parse(&format!("{body}{condition}\n")).unwrap();
        }
        let error = |condition: &str| error(&format!("{body}{condition}"));
        let result = "check diagtool sctp.reconfig_resp req=r.seq result";
        parse(&format!("{body}{result}=performed")).unwrap();
        assert!(error(&format!("{result}=done # x")).contains("unknown result `done`"));
        assert!(
            error("check diagtool sctp.reconfig_resp req=a.seq result=performed # x")
                .contains("is not the number of a stream reset")
        );
        let observe = "observe diagtool until=sctp.heartbeat\n";
        for check in ["no sctp.data of=m", "sctp.data rtx of=m"] {
            assert!(error(&format!("check diagtool {check} # x")).contains("directly above this"));
        }
        let retransmitted = |rtx: &str| format!("{observe}check diagtool sctp.data {rtx} of=m # x");
        assert!(error("wait diagtool sctp.data of=m rtx>=0").contains("must be at least 1"));
        assert!(error("wait diagtool sctp.data of=m rtx=2").contains("`rtx` needs `>=`"));
        assert!(error(&retransmitted("rtx>1")).contains("of=m rtx>=1"));
        assert!(error(&retransmitted("rtx rtx>=1")).contains("does not know `rtx`"));
        // Every retransmission before the last one has to be awaited.
        for (above, times) in [("", 2), ("wait diagtool sctp.data of=m rtx>=1\n", 3)] {
            let check = format!("{above}{}", retransmitted(&format!("rtx>={times}")));
            let missing = format!("of=m rtx>={}` must be above", times - 1);
            assert!(error(&check).contains(&missing));
        }
        assert!(
            error(&retransmitted("rtx>=2").replace("check diagtool", "check diagtool no"))
                .contains("only knows `rtx` without a number")
        );
        // Without a number, it is the same as with 1.
        let last_action = |rtx: &str| {
            let spec = parse(&format!("{body}{}\n", retransmitted(rtx))).unwrap();
            format!("{:?}", spec.statements().last().unwrap().action)
        };
        assert_eq!(last_action("rtx"), last_action("rtx>=1"));
        assert!(error(&retransmitted("")).contains("needs `rtx`"));
        let other = "send testobj sctp.message sid=0 as n\n";
        let check = retransmitted("rtx").replace("of=m", "of=n");
        assert!(
            error(&format!("{other}{check}"))
                .contains("`wait diagtool sctp.data of=n` must be above")
        );
        let not_sent = format!("{observe}check diagtool no sctp.data of=m # x");
        assert!(
            error(&not_sent.replace("of=m", "of=a")).contains("not a message of the testobject")
        );
        assert!(
            error(&format!("stop diagtool sctp.sack\n{not_sent}"))
                .contains("needs a `sync` directly above")
        );
        assert!(
            error("check testobj sctp.status unack>=1 # x\nsync t").contains("must be the last")
        );
        assert!(
            error("stop diagtool sctp.sack\ncheck testobj sctp.status unack>=1 # x")
                .contains("needs a `sync` directly above")
        );
    }

    #[test]
    fn checks_partial_reliability() {
        let parse = |body: &str| {
            let setup = SETUP.replace("ext=reconfig", "ext=reconfig,forward_tsn");
            Spec::parse(&format!("{HEADER}{setup}{body}"))
        };
        let error = |body: &str| format!("{:#}", parse(body).unwrap_err());
        let send = "send testobj sctp.message sid=0 max_rtx=0 as a\n";
        let wait = "wait testobj sctp.send_failed\n";
        let substitute = "send testobj sctp.message sid=0 as b\n";
        let crash = "observe diagtool until=sctp.data of=b\ncheck testobj crash # x\n";
        parse(&format!("{send}{wait}{substitute}{crash}")).unwrap();

        assert!(super::tests::error(send).contains("needs `ext=forward_tsn`"));
        assert!(error(wait).contains("`max_rtx` or `max_lifetime` above"));
        for below in [
            "",
            "sync s\n",
            "stop diagtool sctp.sack\n",
            wait,
            &substitute.replace("as b", "count=2 as b"),
            &substitute.replace("as b", "max_rtx=0 as b"),
            &substitute.replace("as b", "max_lifetime=1s as b"),
        ] {
            assert!(error(&format!("{send}{wait}{below}")).contains("directly below it"));
        }
        for later in ["sync s\n", "wait testobj sctp.dry\n", wait] {
            let body = format!("{send}{wait}{substitute}{later}");
            assert!(error(&body).contains("can only send one message after"));
        }
        for other in [
            "wait testobj sctp.dry\n",
            "send testobj sctp.message sid=0 count=2 each=sctp.dry as c\n",
        ] {
            assert!(error(&format!("{send}{other}{wait}")).contains("cannot be combined"));
        }

        assert!(error(&format!("{send}check testobj crash of=a # x")).contains("no field `of`"));
        assert!(error(&format!("{send}check testobj crash # x")).contains("directly above this"));
        let early = format!("{send}{}sync s", crash.replace("of=b", "of=a"));
        assert!(error(&early).contains("must be the last"));
        assert!(error(crash).contains("`b` is not a message of the testobject"));
    }

    #[test]
    fn checks_the_lifetime_of_a_message() {
        let parse = |lifetime: &str| {
            let setup = SETUP.replace("ext=reconfig", "ext=forward_tsn");
            let send = format!("send testobj sctp.message sid=0 max_lifetime={lifetime} as a\n");
            let wait = "wait testobj sctp.send_failed\nsend testobj sctp.message sid=0 as b\n";
            Spec::parse(&format!("{HEADER}{setup}{send}{wait}"))
        };
        for (text, time) in [
            ("5ms", Time::Fixed(Duration::from_millis(5))),
            ("2*sctp.rto", Time::RtoMultipliedBy(2)),
            // The RTO is 20 ms.
            ("sctp.rto/20", Time::RtoDividedBy(20)),
        ] {
            let spec = parse(text).unwrap();
            let expected = Some(Limit::Lifetime(time));
            assert!(
                spec.statements()
                    .any(|s| matches!(&s.action, Action::Send { limit, .. } if *limit == expected))
            );
        }
        let error = |lifetime: &str| format!("{:#}", parse(lifetime).unwrap_err());
        for wrong in [
            "0ms",
            "sctp.rto/21",
            "180000*sctp.rto",
            "4294967295*sctp.rto",
        ] {
            assert!(error(wrong).contains("at least 1ms and less than one hour"));
        }
        assert!(error("3").contains("must be a duration"));
        assert!(error("5ms max_rtx=1").contains("cannot be combined"));
        let send = "send testobj sctp.message sid=0 max_lifetime=5ms as a\n";
        assert!(super::tests::error(send).contains("`max_lifetime` needs `ext=forward_tsn`"));
    }

    #[test]
    fn checks_the_ssn_of_a_skipped_message() {
        let parse = |body: &str| {
            let setup = SETUP.replace("ext=reconfig", "ext=forward_tsn");
            Spec::parse(&format!("{HEADER}{setup}{body}"))
        };
        let error = |body: &str| format!("{:#}", parse(body).unwrap_err());
        let send = "send testobj sctp.message sid=0 max_rtx=0 as a\n";
        let other = "send testobj sctp.message sid=0 as b\n";
        let wait = "wait diagtool sctp.forward_tsn of=a\n";
        let check = "check diagtool sctp.forward_tsn of=a ssn!=a.ssn # x\n";
        parse(&format!("{send}{other}{wait}{check}")).unwrap();

        assert!(error(&format!("{send}{check}")).contains(&format!("`{}` must be", wait.trim())));
        assert!(error(wait).contains("`a` is not a message of the testobject"));
        let reliable = send.replace("max_rtx=0 ", "");
        assert!(error(&format!("{reliable}{wait}")).contains("it is never abandoned"));
        assert!(error(check).contains("`a` is not a message of the testobject"));
        let same_ssn = check.replace("!=", "=");
        assert!(error(&format!("{send}{same_ssn}")).contains("`ssn` needs `!=`"));
        for wrong in ["b.ssn", "a.tsn", "0"] {
            let check = check.replace("a.ssn", wrong);
            assert!(error(&format!("{send}{other}{check}")).contains("compared with `a.ssn`"));
        }
        assert!(error(&format!("{send}{wait}{check}{check}")).contains("only be checked once"));
        for body in [
            format!(
                "{}{wait}{check}",
                send.replace("max_rtx=0", "max_rtx=0 count=2")
            ),
            format!("{send}{wait}{check}{}", send.replace("as a", "as b")),
            format!(
                "{send}{wait}{check}{}",
                send.replace("max_rtx=0 as a", "max_lifetime=1s as b")
            ),
        ] {
            assert!(error(&body).contains("needs exactly one message with `max_rtx`"));
        }
    }

    #[test]
    fn the_timeout_is_the_same_everywhere() {
        let seconds = TIMEOUT.as_secs();
        let code = format!("const TIMEOUT: Duration = Duration::from_secs({seconds});");
        assert!(include_str!("../base/diagtool_base.rs").contains(&code));
        let text = format!("waits at most {seconds}s for\n");
        assert!(include_str!("../LANGUAGE.md").contains(&text));
    }

    #[test]
    fn checks_what_is_observed() {
        let parse = |body: &str| {
            let setup = SETUP.replace("ext=reconfig", "ext=forward_tsn");
            Spec::parse(&format!("{HEADER}{setup}{body}"))
        };
        let error = |body: &str| format!("{:#}", parse(body).unwrap_err());
        let observe = "observe diagtool for=sctp.rto/2\n";

        // A FORWARD-TSN
        let send = "drop diagtool sctp.data of=a,b\n\
                    send testobj sctp.message sid=0 max_rtx=0 as a\n\
                    send testobj sctp.message sid=0 max_rtx=0 as b\n";
        let wait = "wait diagtool sctp.data of=a\nwait diagtool sctp.data of=b\n";
        let check = "check diagtool no sctp.forward_tsn of=a # x\n";
        let both = format!("{check}{}", check.replace("of=a", "of=b"));
        let spec = parse(&format!("{send}{wait}{observe}{both}")).unwrap();
        let actions: Vec<_> = spec.statements().map(|s| &s.action).collect();
        assert!(actions.ends_with(&[
            &Action::Observe(Observation::For(Time::RtoDividedBy(2))),
            &Action::CheckNotSkipped("a".into()),
            &Action::CheckNotSkipped("b".into()),
        ]));
        assert!(error(&format!("{send}{wait}{check}")).contains("directly above this check"));
        assert!(error(&format!("{send}{observe}{check}")).contains("must be above `observe`"));
        for send in [
            send.replace("of=a,b", "of=b"),
            send.replace("max_rtx=0", "max_rtx=1"),
            send.replace("max_rtx=0", "max_lifetime=1s"),
            send.replace("max_rtx=0", "max_rtx=0 count=2"),
        ] {
            let error = error(&format!("{send}{wait}{observe}{check}"));
            assert!(error.contains("`a` needs `max_rtx=0`"), "{error}");
        }

        // A message of the diagtool
        let send = "send diagtool sctp.data sid=0 as a\n";
        let check = "check testobj no sctp.message of=a # x\n";
        let answer = "send testobj sctp.message sid=0 as b\n";
        parse(&format!("{send}{observe}{check}")).unwrap();
        parse(&format!("{answer}sync s\n{send}{observe}{check}")).unwrap();
        assert!(error(&format!("{send}{check}")).contains("directly above this check"));
        let received = format!("{send}wait testobj sctp.message of=a\n{check}");
        assert!(error(&received).contains("directly above this check"));
        let later = send.replace("as a", "as c");
        let until = "observe testobj until=sctp.message of=c\n";
        parse(&format!("{send}{later}{until}{check}")).unwrap();
        assert!(error(&format!("{later}{send}{until}{check}")).contains("sent before `c`"));
        let same = until.replace("of=c", "of=a");
        assert!(error(&format!("{send}{same}{check}")).contains("sent before `a`"));
        assert!(error(&format!("{answer}{send}{observe}{check}")).contains("`sync` is needed"));
        assert!(error(&format!("{send}{observe}{check}{answer}")).contains("only reports"));
        let hold = send.replace("send", "hold");
        assert!(error(&format!("{hold}{observe}{check}")).contains("has sent"));

        // Every condition needs an event that says something about it.
        let heartbeat = "observe diagtool until=sctp.heartbeat\n";
        assert!(error(&format!("{send}{heartbeat}{check}")).contains("directly above this check"));
        let sent = format!("{answer}sync s\n{observe}check diagtool no sctp.data of=b # x");
        assert!(error(&sent).contains("`observe diagtool until=sctp.heartbeat` must be"));
        let without = SETUP.replace("setup testobj sctp.heartbeat=5*sctp.rto\n", "");
        assert_ne!(without, SETUP);
        let without = Spec::parse(&format!("{HEADER}{without}{heartbeat}")).unwrap_err();
        assert!(format!("{without:#}").contains("needs `setup testobj sctp.heartbeat`"));

        assert!(error(&format!("{send}{observe}{check}{check}")).contains("already checked"));

        // A crash is possible at any time.
        let crash = "check testobj crash # x\n";
        let ended = "observe testobj until=sctp.ended\n";
        for observe in [observe, heartbeat, until, ended] {
            parse(&format!("{send}{later}{observe}{crash}")).unwrap();
        }
        assert!(error(&format!("{send}{crash}")).contains("directly above this check"));
        assert!(error(&format!("{send}{ended}{check}{crash}")).contains("cannot share"));

        // Nothing else can be below it.
        for next in ["", "sync s\n", observe, "close diagtool sctp.shutdown\n"] {
            assert!(error(&format!("{observe}{next}")).contains("directly below it"));
        }
        let reset = "send diagtool sctp.reconfig out_reset sids=0 last_tsn=a.tsn as r\n\
                     wait diagtool sctp.reconfig_resp req=r.seq\n";
        let result = "check diagtool sctp.reconfig_resp req=r.seq result=performed # x\n";
        assert!(error(&format!("{send}{reset}{observe}{result}")).contains("directly below it"));
        parse(&format!("{send}{reset}{observe}{result}{check}")).unwrap();
        for wrong in ["", " for=1s until=sctp.heartbeat", " until=sctp.ended"] {
            assert!(
                error(&format!("observe diagtool{wrong}")).contains("`observe diagtool` needs")
            );
        }
        for wrong in ["", " until=sctp.heartbeat"] {
            assert!(error(&format!("observe testobj{wrong}")).contains("`observe testobj` needs"));
        }
        let flood = "flood testobj sctp.message sid=0 as f until=s\n";
        assert!(error(&format!("{flood}{observe}")).contains("must be below `sync s`"));
        for wrong in ["0ms", "sctp.rto/21", "10001ms", "501*sctp.rto"] {
            let observe = observe.replace("sctp.rto/2", wrong);
            assert!(error(&format!("{send}{observe}{check}")).contains("at least 1ms"));
        }
    }

    #[test]
    fn checks_extensions() {
        let error = |ext: &str| {
            let setup = SETUP.replace("ext=reconfig", ext);
            format!(
                "{:#}",
                Spec::parse(&format!("{HEADER}{setup}")).unwrap_err()
            )
        };
        assert!(error("ext=reconfig,reconfig").contains("occurs twice"));
        assert!(error("ext=reconfig,").contains("unknown extension ``"));
    }

    #[test]
    fn rejects_other_versions_and_unsafe_text() {
        for (version, expected) in [("1", "expected 2"), ("3", "newer"), ("2.0", "expected 2")] {
            let other =
                format!("{HEADER}{SETUP}").replace("outlier 2", &format!("outlier {version}"));
            let error = format!("{:#}", Spec::parse(&other).unwrap_err());
            assert!(error.contains("is not supported") && error.contains(expected));
        }
        assert!(Spec::parse("test demo\n").is_err());
        assert!(error("# */ int x;").contains("not allowed"));
        assert!(error("# \u{202e}hidden").contains("only printable ASCII"));
    }
}
