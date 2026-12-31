// SPDX-License-Identifier: MIT OR Apache-2.0

//! Converts version 1 of the language to version 2.
//!
//! In version 1, some conditions waited themselves (`check … before …`), and a `wait` could
//! end without the event (`… or sctp.ended`). In version 2, `observe` does this, and the
//! `check` lines below it only evaluate what has happened.
//!
//! This file only has to be changed if it contains a mistake. It works on the text of the
//! lines and does not use the parser, because the parser changes with the language.

use anyhow::{Result, bail};

use super::Line;

const UNTIL_END: &str = "observe testobj until=sctp.ended";

pub fn convert(lines: Vec<Line>) -> Result<Vec<Line>> {
    let mut converter = Converter::default();
    for line in lines {
        converter.convert(line)?;
    }
    converter.end_checks()?;
    Ok(converter.lines)
}

/// `wait testobj sctp.message of=<name> or sctp.ended`, which has become an `observe`.
struct WaitOrEnd {
    name: String,
    number: usize,
    is_checked: bool,
}

#[derive(Default)]
struct Converter {
    /// The result.
    lines: Vec<Line>,
    /// The messages of the diagtool in the order in which they are sent.
    sent: Vec<String>,
    /// The messages the testobject has waited for.
    delivered: Vec<String>,
    /// Index of the statement before this one, if it waits for the last of these messages.
    last_wait: Option<usize>,
    /// The `observe` for the next `check`, and its index.
    observation: Option<(String, usize)>,
    wait_or_end: Option<WaitOrEnd>,
}

impl Converter {
    fn convert(&mut self, line: Line) -> Result<()> {
        // No statement can contain this character.
        let (statement, comment) = match line.text.split_once('#') {
            Some((statement, comment)) => (statement, Some(comment.trim())),
            None => (line.text.as_str(), None),
        };
        let mut words = words(statement);
        let start: Vec<_> = words.iter().map(String::as_str).take(4).collect();
        match start[..] {
            [] => {}
            ["check", ..] => {
                self.remove_empty_lines();
                self.prepare_check(&mut words, line.number)?;
                self.last_wait = None;
                self.push(line.number, &words.join(" "), comment);
                return Ok(());
            }
            _ => {
                self.end_checks()?;
                self.last_wait = None;
            }
        }
        match start[..] {
            ["send", "diagtool", "sctp.data", ..] => {
                let name = words.iter().skip_while(|word| *word != "as").nth(1);
                self.sent.extend(name.cloned());
            }
            ["release", "diagtool", ..] => {
                let mut names = words[2..].iter().filter(|word| !word.contains('='));
                self.sent.extend(names.next().cloned());
            }
            ["wait", "testobj", "sctp.message", ..] => {
                let name = field(&words, "of=").unwrap_or_default().to_owned();
                if take_pair(&mut words, "or", "sctp.ended") {
                    self.observation = Some((UNTIL_END.to_owned(), self.lines.len()));
                    self.wait_or_end = Some(WaitOrEnd {
                        name,
                        number: line.number,
                        is_checked: false,
                    });
                    self.push(line.number, UNTIL_END, comment);
                    return Ok(());
                }
                self.delivered.push(name);
                self.last_wait = Some(self.lines.len());
            }
            _ => {}
        }
        self.lines.push(line);
        Ok(())
    }

    /// Adds the `observe` or `wait` that this condition needs in version 2, and removes what
    /// it replaces.
    fn prepare_check(&mut self, words: &mut Vec<String>, number: usize) -> Result<()> {
        let start = words.clone();
        let start: Vec<_> = start[1..].iter().map(String::as_str).take(3).collect();
        match start[..] {
            // check diagtool no sctp.data rtx of=last before sctp.heartbeat path=1
            ["diagtool", ..] if take_pair(words, "before", "sctp.heartbeat") => {
                let mut observe = "observe diagtool until=sctp.heartbeat".to_owned();
                if let Some(position) = words.iter().position(|w| w.starts_with("path=")) {
                    observe.push(' ');
                    observe.push_str(&words.remove(position));
                }
                self.observe(observe, number)?;
            }
            // check diagtool sctp.forward_tsn of=abandoned ssn!=abandoned.ssn
            ["diagtool", "sctp.forward_tsn", ..] => {
                let name = field(words, "of=").unwrap_or_default();
                if words.iter().any(|word| word.starts_with("delay>=")) {
                    bail!(
                        "line {number}: `delay>=` was never part of a published version. Use `observe diagtool for=<time>` and `check diagtool no sctp.forward_tsn of={name}`"
                    );
                }
                let wait = format!("wait diagtool sctp.forward_tsn of={name}");
                match &mut self.observation {
                    // Not between `observe` and the condition that needs it.
                    Some((_, index)) if self.wait_or_end.is_some() => {
                        let text = wait;
                        self.lines.insert(*index, Line { number, text });
                        *index += 1;
                    }
                    _ => {
                        self.push(number, &wait, None);
                        self.observation = None;
                    }
                }
            }
            // check testobj crash before sctp.data of=substitute
            ["testobj", "crash", ..] if take_pair(words, "before", "sctp.data") => {
                let position = words.iter().position(|word| word.starts_with("of="));
                let of = position.map(|position| words.remove(position));
                let of = of.unwrap_or_default();
                self.observe(format!("observe diagtool until=sctp.data {of}"), number)?;
            }
            // check testobj no sctp.message of=fresh
            ["testobj", "no", "sctp.message"] => {
                let name = field(words, "of=").unwrap_or_default();
                self.prepare_not_delivered(name, number)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Version 1 needed a `wait` somewhere above, either for this message or the end of the
    /// association, or for a message sent later.
    fn prepare_not_delivered(&mut self, name: &str, number: usize) -> Result<()> {
        if let Some(wait) = &mut self.wait_or_end {
            // With another message, version 2 would go on until the association ends.
            if wait.name != name {
                bail!(
                    "line {number}: `{name}` cannot be checked together with `{}`, for which line {} waits with `or sctp.ended`",
                    wait.name,
                    wait.number
                );
            }
            wait.is_checked = true;
            return Ok(());
        }
        let position = |name: &str| self.sent.iter().position(|sent| sent == name);
        let is_later = |other: &&String| position(other) > position(name);
        let Some(later) = self.delivered.iter().rev().find(is_later) else {
            // This was not possible in version 1 either. The parser explains it.
            return Ok(());
        };
        let observe = format!("observe testobj until=sctp.message of={later}");
        let is_last = self.delivered.last() == Some(later);
        match self.last_wait.filter(|_| is_last) {
            Some(index) => {
                let line = &mut self.lines[index];
                let comment = line.text.split_once('#').map(|(_, comment)| comment.trim());
                line.text = with_comment(&observe, comment);
                self.observation = Some((observe, index));
                self.remove_empty_lines();
            }
            None => self.observe(observe, number)?,
        }
        Ok(())
    }

    /// Adds an `observe` for this condition, unless the one above can be shared.
    fn observe(&mut self, observe: String, number: usize) -> Result<()> {
        if let Some(wait) = &self.wait_or_end
            && !wait.is_checked
        {
            bail!(
                "line {number}: this condition cannot be between line {} and `check testobj no sctp.message of={}`",
                wait.number,
                wait.name
            );
        }
        if self.observation.as_ref().map(|(text, _)| text) != Some(&observe) {
            self.push(number, &observe, None);
            self.observation = Some((observe, self.lines.len() - 1));
            self.wait_or_end = None;
        }
        Ok(())
    }

    /// Anything but a `check` ends what belongs to an `observe`.
    fn end_checks(&mut self) -> Result<()> {
        self.observation = None;
        match self.wait_or_end.take() {
            Some(wait) if !wait.is_checked => bail!(
                "line {}: `or sctp.ended` needs `check testobj no sctp.message of={}` directly below this line",
                wait.number,
                wait.name
            ),
            _ => Ok(()),
        }
    }

    /// `observe` and its conditions belong together, so nothing separates them.
    fn remove_empty_lines(&mut self) {
        if let Some((_, index)) = self.observation
            && self.lines[index + 1..]
                .iter()
                .all(|line| line.text.trim().is_empty())
        {
            self.lines.truncate(index + 1);
        }
    }

    fn push(&mut self, number: usize, statement: &str, comment: Option<&str>) {
        let text = with_comment(statement, comment);
        self.lines.push(Line { number, text });
    }
}

fn with_comment(statement: &str, comment: Option<&str>) -> String {
    match comment {
        Some(comment) => format!("{statement}   # {comment}"),
        None => statement.to_owned(),
    }
}

/// Splits a statement. A comparison is one word, even with spaces such as `rtx >= 2`.
fn words(statement: &str) -> Vec<String> {
    let is_operator = |c: char| "=<>!".contains(c);
    let mut words: Vec<String> = Vec::new();
    for part in statement.split_whitespace() {
        match words.last_mut() {
            Some(last) if last.ends_with(is_operator) || part.starts_with(is_operator) => {
                last.push_str(part);
            }
            _ => words.push(part.to_owned()),
        }
    }
    words
}

/// The value of a field, for example with the key `of=`.
fn field<'a>(words: &'a [String], key: &str) -> Option<&'a str> {
    words.iter().find_map(|word| word.strip_prefix(key))
}

/// Removes two words that belong together. Returns whether they were there.
fn take_pair(words: &mut Vec<String>, first: &str, second: &str) -> bool {
    let position = words
        .windows(2)
        .position(|w| w[0] == first && w[1] == second);
    if let Some(position) = position {
        words.drain(position..position + 2);
    }
    position.is_some()
}

#[cfg(test)]
#[path = "v1_to_v2_tests.rs"]
mod tests;
