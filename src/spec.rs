// SPDX-License-Identifier: MIT OR Apache-2.0

//! Parser for test specifications (`*.ospec.txt`).
//!
//! nom handles the syntax of a single line. `Spec::parse` turns the lines into
//! typed actions and checks what they mean: known commands and fields, order,
//! named values. It only accepts what the generator can turn into code.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::mem;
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
            "`affected {text}`: expected a commit ID of WebRTC with 40 digits, there are no releases"
        );
        let is_number = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
        ensure!(
            text.contains('.') && text.split('.').all(is_number),
            "`affected {text}`: expected a release such as `0.1.18` or a commit ID with 40 digits"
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
    /// The line without its comment, to be quoted in the generated code.
    pub source: String,
    /// The comment at the end of the line.
    pub comment: Option<String>,
    /// Whether packets are logged during this statement.
    pub log: bool,
    pub action: Action,
}

/// Two statements are the same if they have the same meaning. The spaces in `source` do
/// not matter.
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
            let line = lines.next_if(|line| header(keyword, &line.text).is_some())?;
            header(keyword, &line.text)
        };

        let version = next_header("sctpoutlier")
            .with_context(|| format!("line 1: expected `sctpoutlier {DSL_VERSION}`"))?;
        ensure!(
            !version.parse::<u32>().is_ok_and(|v| v > DSL_VERSION),
            "DSL version {version} is not supported, only up to {DSL_VERSION}. It needs a newer sctpoutlier"
        );
        ensure!(
            version.parse() == Ok(DSL_VERSION),
            "DSL version {version} is not supported, expected {DSL_VERSION}"
        );
        let name = next_header("test").context("line 2: expected `test <name>`")?;
        ensure!(
            word(name).is_ok_and(|(rest, _)| rest.is_empty()) && !name.contains('.'),
            "`{name}` is not a valid name"
        );
        let title = next_header("title").context("line 3: expected `title <text>`")?;
        ensure!(!title.is_empty(), "the title is empty");
        let authors = next_header("authors");
        ensure!(authors != Some(""), "`authors` is empty");
        let link = next_header("link");
        let affected = next_header("affected");
        let stack = next_header("testobj").context(
            "the header must end with `testobj usrsctp`, `testobj dcsctp` or `testobj cppdcsctp`",
        )?;
        let stack = Stack::from_str(stack).map_err(anyhow::Error::msg)?;
        let affected = affected.map(|text| Version::parse(text, stack));
        let affected = affected.transpose()?;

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
            let comment = trailing.map(|text| text.trim().to_owned());
            ensure!(
                !action.is_check() || comment.as_ref().is_some_and(|text| !text.is_empty()),
                "line {number}: `check` needs a comment that says what the condition means"
            );
            step.statements.push(Statement {
                source: source.trim().to_owned(),
                comment,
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
#[path = "spec_tests.rs"]
mod tests;
