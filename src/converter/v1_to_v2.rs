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
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::converter::lines;

    fn convert_text(text: &str) -> Result<String> {
        let lines = convert(lines(text))?.into_iter();
        Ok(lines.map(|line| line.text + "\n").collect())
    }

    fn error(text: &str) -> String {
        convert_text(text).unwrap_err().to_string()
    }

    /// The columns are the job of the formatter, which may change later.
    fn without_columns(text: &str) -> Vec<String> {
        let words = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ");
        text.lines().skip(1).map(words).collect()
    }

    /// These files never change, even if there are newer versions.
    #[test]
    fn converts_the_files_of_version_1() {
        for dir in ["", "selftests"] {
            for file in fs::read_dir(Path::new("testdata/v1").join(dir)).unwrap() {
                let file = file.unwrap().path();
                if file.is_dir() {
                    continue;
                }
                let expected = Path::new("testdata/v1/converted").join(dir);
                let expected = expected.join(file.file_name().unwrap());
                let expected = fs::read_to_string(expected).unwrap();
                let converted = convert_text(&fs::read_to_string(&file).unwrap()).unwrap();
                assert_eq!(
                    without_columns(&converted),
                    without_columns(&expected),
                    "{}",
                    file.display()
                );
            }
        }
    }

    #[test]
    fn conditions_share_an_observation() {
        let converted = convert_text(
            "check diagtool no sctp.data rtx of=a before sctp.heartbeat path = 1 # a\n\
             check diagtool sctp.data before sctp.heartbeat rtx >= 2 path=1 of=b # b\n\
             check diagtool no sctp.data rtx of=c before sctp.heartbeat # c\n\
             sync next\n\
             check diagtool no sctp.data of=d before sctp.heartbeat # d\n",
        );
        let expected = "observe diagtool until=sctp.heartbeat path=1\n\
                        check diagtool no sctp.data rtx of=a   # a\n\
                        check diagtool sctp.data rtx>=2 of=b   # b\n\
                        observe diagtool until=sctp.heartbeat\n\
                        check diagtool no sctp.data rtx of=c   # c\n\
                        sync next\n\
                        observe diagtool until=sctp.heartbeat\n\
                        check diagtool no sctp.data of=d   # d\n";
        assert_eq!(converted.unwrap(), expected);
    }

    #[test]
    fn observes_the_delivery_of_a_later_message() {
        // "b" is held back and sent last, so "c" is not later than "b".
        let send = "hold diagtool sctp.data sid=0 as b\nsend diagtool sctp.data sid=1 as a\n\
                    send diagtool sctp.data sid=1 as c\nrelease diagtool b\n";
        let check = "check testobj no sctp.message of=a # a\n\
                     check testobj no sctp.message of=c # c\n";
        let checked = "check testobj no sctp.message of=a   # a\n\
                       check testobj no sctp.message of=c   # c\n";
        let observe = "observe testobj until=sctp.message of=b";

        let wait = "wait testobj sctp.message of=b # wait\n\n";
        let converted = convert_text(&format!("{send}{wait}{check}")).unwrap();
        assert_eq!(converted, format!("{send}{observe}   # wait\n{checked}"));

        // Something else is in between, so the wait remains.
        let wait = "wait testobj sctp.message of=b\nsync next\n";
        let converted = convert_text(&format!("{send}{wait}{check}")).unwrap();
        assert_eq!(converted, format!("{send}{wait}{observe}\n{checked}"));

        // Only the wait for "b" is of any use for "c".
        let wait = "wait testobj sctp.message of=b\nwait testobj sctp.message of=c\n";
        let converted = convert_text(&format!("{send}{wait}{check}")).unwrap();
        let expected = "wait testobj sctp.message of=b\n\
                        observe testobj until=sctp.message of=c\n\
                        check testobj no sctp.message of=a   # a\n\
                        observe testobj until=sctp.message of=b\n\
                        check testobj no sctp.message of=c   # c\n";
        assert_eq!(converted, format!("{send}{expected}"));
    }

    #[test]
    fn waits_for_a_forward_tsn_above_an_observation() {
        let converted = convert_text(
            "# Explanation.\nwait testobj sctp.message of=a or sctp.ended\n\n\
             check diagtool sctp.forward_tsn of=b ssn!=b.ssn # b\n\
             check testobj no sctp.message of=a # a\n",
        );
        let expected = "# Explanation.\nwait diagtool sctp.forward_tsn of=b\n\
                        observe testobj until=sctp.ended\n\
                        check diagtool sctp.forward_tsn of=b ssn!=b.ssn   # b\n\
                        check testobj no sctp.message of=a   # a\n";
        assert_eq!(converted.unwrap(), expected);
    }

    #[test]
    fn does_not_guess() {
        let wait = "sync a\nwait testobj sctp.message of=a or sctp.ended\n";
        let needs = "line 2: `or sctp.ended` needs `check testobj no sctp.message of=a`";
        assert!(error(wait).starts_with(needs));
        assert!(error(&format!("{wait}sync b\n")).starts_with(needs));
        let other = "check testobj no sctp.message of=b # b\n";
        assert!(error(&format!("{wait}{other}")).starts_with("line 3: `b` cannot be checked"));
        let heartbeat = "check diagtool no sctp.data rtx of=c before sctp.heartbeat # c\n";
        assert!(error(&format!("{wait}{heartbeat}")).starts_with("line 3: this condition"));
        let delay = "check diagtool sctp.forward_tsn of=a delay >= 1s # a\n";
        assert!(error(delay).contains("line 1: `delay>=` was never"));
    }

    #[test]
    fn leaves_everything_else_unchanged() {
        let text = "title   A `check … before sctp.heartbeat`\n\
                    link    https://example.org/#check diagtool before sctp.heartbeat\n\n\
                    # check testobj crash before sctp.data of=a\n\
                    send  diagtool  sctp.data  sid = 0 as a     # x\n\n\n\
                    check   testobj   sctp.status unack>=1   # y\n";
        let expected = text.replace("check   testobj   sctp", "check testobj sctp");
        assert_eq!(convert_text(text).unwrap(), expected);
    }
}
