// SPDX-License-Identifier: MIT OR Apache-2.0

//! Reduces the common files in `base` to what a test needs, in two steps:
//!
//! 1. Lines between `//# if <case>` and `//# end` only appear if the case applies to
//!    the specification. There is also `//# if not <case>` and `//# else`.
//! 2. Functions, constants, macros and imports that nothing uses are removed
//!    together with their comments. This needs no marks in the files.
//!
//! The second step only knows as much about Rust, C and C++ as the files in `base` need.
//! `cargo test` lets the compiler check that nothing is missing or left over.

use std::collections::BTreeSet;
use std::ops::Range;

use super::{RUST_CODE_WIDTH, ends_with_status};
use crate::spec::{Action, Addresses, Extension, Sack, Spec};

const MARK: &str = "//# ";

/// Traits have no name in the code that uses them, only their methods and macros.
const TRAITS: [(&str, &str); 3] = [("BufRead", "lines"), ("Read", "read"), ("Write", "writeln")];

/// Whether the lines for this case are needed.
fn applies(case: &str, spec: &Spec) -> bool {
    use Action::*;
    let any = |matches: fn(&Action) -> bool| spec.statements().any(|s| matches(&s.action));
    let applies = |case| applies(case, spec);
    match case {
        // Addresses
        "own_addresses" => spec.addresses != Addresses::default(),
        "ipv6" => spec.addresses == Addresses::Ipv6,
        "paths" => spec.addresses.list().len() > 1,
        "stop_path" => any(|a| matches!(a, StopPath(_))),
        // The INIT of the diagtool
        "extensions" => any(|a| matches!(a, SetInit { extensions, .. } if !extensions.is_empty())),
        "init_parameters" => applies("extensions") || applies("paths"),
        "reconfig" => any(
            |a| matches!(a, SetInit { extensions, .. } if extensions.contains(&Extension::Reconfig)),
        ),
        "forward_tsn" => any(
            |a| matches!(a, SetInit { extensions, .. } if extensions.contains(&Extension::ForwardTsn)),
        ),
        "idata" => any(
            |a| matches!(a, SetInit { extensions, .. } if extensions.contains(&Extension::IData)),
        ),
        // DATA from the diagtool
        "sends_data" => any(|a| matches!(a, SendData { .. })),
        "filled_up" => any(|a| matches!(a, SendData { size: Some(_), .. })),
        "window_in_log" => applies("filled_up") || any(|a| matches!(a, SetReceiveBuffer(_))),
        "sends_unordered" => any(|a| matches!(a, SendData { ssn: None, .. })),
        "sends_reset" => any(|a| matches!(a, ResetStreams { .. })),
        // DATA from the testobject
        "receives_data" => any(|a| matches!(a, Send { .. } | Flood { .. } | SetSack(_) | Drop(_))),
        "fragments" => any(|a| matches!(a, Send { size: Some(_), .. })),
        "filler" => applies("filled_up") || applies("fragments"),
        "peer_tsn" => applies("receives_data") || any(|a| *a == ShutDown),
        "drop" => any(|a| matches!(a, Drop(_))),
        // Packets on different paths can overtake each other.
        "gaps" => applies("receives_data") && (applies("drop") || applies("paths")),
        "gaps_in_log" => {
            applies("gaps")
                || applies("paths")
                || applies("window_in_log")
                || any(|a| matches!(a, SendData { hold: true, .. } | WaitSackOf(_)))
        }
        "receives_data_in_order" => applies("receives_data") && !applies("gaps"),
        // SACKs of the diagtool
        "sack_path" => applies("receives_data") && applies("paths"),
        "set_sack" => any(|a| matches!(a, SetSack(_))),
        "sack_only_immediately" => applies("receives_data") && !applies("set_sack"),
        "sack_never" => any(|a| *a == SetSack(Sack::Never)),
        "sack_after" => any(|a| matches!(a, SetSack(Sack::After(_)))),
        "sack_after_rtx" => any(|a| *a == SetSack(Sack::AfterRetransmission)),
        "sack_without_catch_up" => applies("sack_never") || applies("sack_after_rtx"),
        // The rest of the diagtool
        "checks" => any(Action::is_check),
        "crash" => any(|a| *a == CheckCrash),
        "log_off" => spec.statements().any(|s| !s.log),
        // The testobject
        "sync" => any(|a| matches!(a, Sync(_))),
        "flood" => any(|a| matches!(a, Flood { .. })),
        "abandoned" | "callback" => any(|a| *a == WaitAbandoned),
        "reports_messages" => !ends_with_status(spec),
        _ => panic!("unknown case `{case}`"),
    }
}

/// Returns the lines that remain after the first step. A mistake in a file is a bug of
/// the generator, so it panics instead of returning an error.
fn select_lines<'a>(text: &'a str, spec: &Spec) -> Vec<&'a str> {
    let mut selected = Vec::new();
    // Whether the lines at each level of nesting appear.
    let mut levels: Vec<bool> = Vec::new();
    for line in text.lines() {
        let Some(mark) = line.trim_start().strip_prefix(MARK) else {
            if levels.iter().all(|appears| *appears) {
                selected.push(line);
            }
            continue;
        };
        if let Some(case) = mark.strip_prefix("if ") {
            levels.push(match case.strip_prefix("not ") {
                Some(case) => !applies(case, spec),
                None => applies(case, spec),
            });
        } else if mark == "else" {
            let appears = levels.last_mut().expect("`else` without `if`");
            *appears = !*appears;
        } else if mark == "end" {
            levels.pop().expect("`end` without `if`");
        } else {
            panic!("unknown mark `{mark}`");
        }
    }
    assert!(levels.is_empty(), "`if` without `end`");
    selected
}

/// Something that can be removed, with the comment above it.
struct Item {
    /// The name as it appears in `names_in`. A method in C++ has two forms, because it can
    /// be called with or without an object.
    names: Vec<String>,
    lines: Range<usize>,
}

impl Item {
    fn is_used(&self, used: &BTreeSet<String>) -> bool {
        self.names.iter().any(|name| used.contains(name))
    }
}

/// Returns the base file of a Rust program that contains `main` in another file.
pub fn rust(base: &str, spec: &Spec, main: &str) -> String {
    let lines = select_lines(base, spec);
    let items = rust_items(&lines);
    let used = used_names(&[(&lines, &items)], main);
    let lines = remove_unused(&lines, &items, &used);
    tidy(&filter_imports(&lines))
}

/// Returns the C file and its header for a program that contains `main` in another file.
pub fn c(base: &str, header: &str, spec: &Spec, main: &str) -> [String; 2] {
    let files = [base, header].map(|text| select_lines(text, spec));
    let items = [c_items(&files[0]), c_declarations(&files[1])];
    reduce(&files, &items, main)
}

/// The same as `c` for C++.
pub fn cpp(base: &str, header: &str, spec: &Spec, main: &str) -> [String; 2] {
    let files = [base, header].map(|text| select_lines(text, spec));
    let items = [cpp_items(&files[0]), cpp_declarations(&files[1])];
    reduce(&files, &items, main)
}

fn reduce(files: &[Vec<&str>; 2], items: &[Vec<Item>; 2], main: &str) -> [String; 2] {
    let used = used_names(&[(&files[0], &items[0]), (&files[1], &items[1])], main);
    [0, 1].map(|i| tidy(&remove_unused(&files[i], &items[i], &used)))
}

/// Finds the functions, constants and methods of a Rust file.
fn rust_items(lines: &[&str]) -> Vec<Item> {
    let mut items = Vec::new();
    // Methods of a trait are used by the language, so they are not items.
    let mut in_impl = false;
    for (start, line) in lines.iter().enumerate() {
        if line.starts_with("impl ") {
            in_impl = !line.contains(" for ");
        }
        let code = line.trim_start();
        let indent = &line[..line.len() - code.len()];
        let code = code.strip_prefix("pub ").unwrap_or(code);
        let Some(rest) = code.strip_prefix("fn ").or(code.strip_prefix("const ")) else {
            continue;
        };
        let name: String = rest.chars().take_while(|c| is_part_of_name(*c)).collect();
        let name = match indent {
            "" => name,
            "    " if in_impl => format!(".{name}"),
            _ => continue,
        };
        let end = match line.contains(';') && code.starts_with("const ") {
            true => start,
            false => end_of_block(lines, start, &format!("{indent}}}")),
        };
        let first = start_of_comment(lines, start, |line| line.starts_with("///"));
        items.push(Item {
            names: vec![name],
            lines: first..end + 1,
        });
    }
    items
}

/// Finds the functions and macros of a C file.
fn c_items(lines: &[&str]) -> Vec<Item> {
    let mut items = Vec::new();
    for (start, line) in lines.iter().enumerate() {
        if let Some(name) = c_macro(line) {
            items.push(Item {
                names: vec![name],
                lines: start..start + 1,
            });
        } else if lines.get(start + 1) == Some(&"{") {
            let end = end_of_block(lines, start, "}");
            let is_comment = |line: &str| line.starts_with("/*") || line.starts_with(" *");
            let first = start_of_comment(lines, start, is_comment);
            items.push(Item {
                names: vec![c_function(line)],
                lines: first..end + 1,
            });
        }
    }
    items
}

/// Finds the declarations of functions in a header.
fn c_declarations(lines: &[&str]) -> Vec<Item> {
    let mut items = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if line.ends_with(");") && !line.starts_with([' ', '\t']) {
            items.push(Item {
                names: vec![c_function(line)],
                lines: index..index + 1,
            });
        }
    }
    items
}

/// Finds the functions, methods and constants of a C++ file.
fn cpp_items(lines: &[&str]) -> Vec<Item> {
    let mut items = Vec::new();
    for (start, line) in lines.iter().enumerate() {
        if let Some((declaration, _)) = line.split_once(" = ")
            && line.starts_with("constexpr ")
        {
            items.push(Item {
                names: vec![c_function(declaration)],
                lines: start..start + 1,
            });
        } else if line.ends_with(") {") && !line.starts_with(' ') {
            let end = end_of_block(lines, start, "}");
            let first = start_of_comment(lines, start, |line| line.starts_with("//"));
            items.push(Item {
                names: cpp_function(line),
                lines: first..end + 1,
            });
        }
    }
    items
}

/// Finds the declarations of functions and methods in a C++ header. dcsctp calls the
/// methods with `override`, so they are not items.
fn cpp_declarations(lines: &[&str]) -> Vec<Item> {
    let mut items = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if line.ends_with(");") {
            items.push(Item {
                names: cpp_function(line),
                lines: index..index + 1,
            });
        }
    }
    items
}

/// The names of a function, without its class. A destructor has the name of its class.
fn cpp_function(line: &str) -> Vec<String> {
    let name = c_function(line);
    let name = name.rsplit([':', '~']).next().unwrap_or_default();
    vec![name.to_owned(), format!(".{name}")]
}

fn c_macro(line: &str) -> Option<String> {
    let mut words = line.strip_prefix("#define ")?.split(' ');
    let name = words.next()?.to_owned();
    // The include guard has no value.
    words.next().map(|_| name)
}

/// The name in front of the parameters.
fn c_function(line: &str) -> String {
    let before = line.split('(').next().unwrap_or_default();
    let name = before.rsplit([' ', '*']).next().unwrap_or_default();
    name.to_owned()
}

fn end_of_block(lines: &[&str], start: usize, end: &str) -> usize {
    let length = lines[start..].iter().position(|line| *line == end);
    start + length.expect("a function does not end")
}

fn start_of_comment(lines: &[&str], start: usize, is_comment: impl Fn(&str) -> bool) -> usize {
    let before = lines[..start].iter().rev();
    start
        - before
            .take_while(|l| is_comment(l.trim_end().trim_start_matches("    ")))
            .count()
}

/// Finds everything that `main` uses, directly or through other items.
fn used_names(files: &[(&[&str], &[Item])], main: &str) -> BTreeSet<String> {
    let mut used = names_in(main.lines());
    for (lines, items) in files {
        let is_item = |index: &usize| items.iter().any(|item| item.lines.contains(index));
        let others = (0..lines.len()).filter(|index| !is_item(index));
        used.extend(names_in(others.map(|index| lines[index])));
    }
    let mut remaining: Vec<_> = files
        .iter()
        .flat_map(|(lines, items)| items.iter().map(move |item| (*lines, item)))
        .collect();
    let mut changed = true;
    while changed {
        let (new, unused): (Vec<_>, Vec<_>) = remaining
            .into_iter()
            .partition(|(_, item)| item.is_used(&used));
        for (lines, item) in &new {
            used.extend(names_in(lines[item.lines.clone()].iter().copied()));
        }
        changed = !new.is_empty();
        remaining = unused;
    }
    used
}

/// Returns all names in the code. Those of methods start with a dot, because a variable
/// may have the same name. In texts, only what a format string inserts counts.
pub fn names_in<'a>(lines: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    // Imports are not a use, and `std::sync` would look like a method.
    for line in lines.filter(|line| !line.starts_with("use ")) {
        let code = without_comment(line);
        let mut end = 0;
        while let Some(start) = code[end..].find(is_part_of_name).map(|i| end + i) {
            let length = code[start..].find(|c| !is_part_of_name(c));
            end = length.map_or(code.len(), |length| start + length);
            let (before, name) = (&code[..start], &code[start..end]);
            let is_text = !is_outside_of_text(code, start);
            if is_text && !before.ends_with('{') {
                continue;
            }
            let is_field = before.ends_with('.') && !before.ends_with("..");
            if is_field || before.ends_with("::") {
                names.insert(format!(".{name}"));
            }
            if !is_field {
                names.insert(name.to_owned());
            }
        }
    }
    names
}

fn is_part_of_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_outside_of_text(line: &str, index: usize) -> bool {
    let quotes = |text: &str| line[..index].matches(text).count();
    (quotes("\"") - quotes("\\\"")).is_multiple_of(2)
}

/// Removes a comment from a line of Rust, C or C++.
pub fn without_comment(line: &str) -> &str {
    if line.starts_with(" *") {
        return ""; // inside of a C comment
    }
    let starts = ["//", "/*"].map(|start| {
        line.find(start)
            .filter(|index| is_outside_of_text(line, *index))
    });
    let start = starts.into_iter().flatten().min();
    &line[..start.unwrap_or(line.len())]
}

/// Removes the unused items, and headings that have nothing below them any more.
fn remove_unused<'a>(lines: &[&'a str], items: &[Item], used: &BTreeSet<String>) -> Vec<&'a str> {
    let unused: Vec<_> = items.iter().filter(|i| !i.is_used(used)).collect();
    let is_unused = |index: usize| unused.iter().any(|item| item.lines.contains(&index));
    let mut result = Vec::new();
    let mut paragraph = Vec::new();
    let mut is_reduced = false;
    for index in 0..=lines.len() {
        let line = lines.get(index).copied().unwrap_or_default();
        if is_unused(index) {
            is_reduced = true;
        } else if !line.is_empty() {
            paragraph.push(line);
        } else {
            let has_code = paragraph
                .iter()
                .any(|line| !without_comment(line).trim().is_empty());
            if has_code || !is_reduced {
                result.append(&mut paragraph);
            }
            result.push("");
            paragraph.clear();
            is_reduced = false;
        }
    }
    result
}

/// Removes unused names from the imports of a Rust file, wrapped like rustfmt does it.
fn filter_imports(lines: &[&str]) -> Vec<String> {
    let is_import = |line: &&&str| line.starts_with("use ");
    let mut result = Vec::new();
    let mut imports = Vec::new();
    let mut rest = lines.iter();
    while let Some(line) = rest.next() {
        if !is_import(&line) {
            result.push((*line).to_owned());
            continue;
        }
        let mut import = (*line).to_owned();
        while !import.ends_with(';') {
            import.push_str(rest.next().expect("an import does not end").trim_start());
            import.push(' ');
            import.truncate(import.trim_end().len());
        }
        imports.push(result.len());
        result.push(import);
    }
    let others = result.iter().filter(|line| !line.starts_with("use "));
    let used = names_in(others.map(String::as_str));
    let is_used = |name: &str| {
        let traits = TRAITS
            .iter()
            .find(|(name_of_trait, _)| *name_of_trait == name);
        match traits {
            Some((_, method)) => used.contains(*method) || used.contains(&format!(".{method}")),
            None => used.contains(name),
        }
    };
    for index in imports.into_iter().rev() {
        let import = result[index]
            .trim_start_matches("use ")
            .trim_end_matches(';');
        let (path, names) = import.rsplit_once("::").expect("an import without path");
        // With several names, the path ends before the brace.
        let (path, names) = import.split_once("::{").unwrap_or((path, names));
        let names = names.trim_end_matches('}').split(',').map(str::trim);
        let names: Vec<_> = names.filter(|name| is_used(name)).collect();
        let lines = import_lines(path, &names);
        result.splice(index..=index, lines);
    }
    result
}

fn import_lines(path: &str, names: &[&str]) -> Vec<String> {
    match names {
        [] => return Vec::new(),
        [name] => return vec![format!("use {path}::{name};")],
        _ => {}
    }
    let line = format!("use {path}::{{{}}};", names.join(", "));
    if line.len() <= RUST_CODE_WIDTH {
        return vec![line];
    }
    let names = super::wrap(&format!("{},", names.join(", ")), RUST_CODE_WIDTH - 4);
    let mut lines = vec![format!("use {path}::{{")];
    lines.extend(names.iter().map(|line| format!("    {line}")));
    lines.push("};".to_owned());
    lines
}

/// Joins the lines, without the empty ones that are left over.
fn tidy<S: AsRef<str>>(lines: &[S]) -> String {
    let mut text = String::new();
    let mut after_gap = false;
    for line in lines.iter().map(S::as_ref) {
        if line.is_empty() {
            after_gap = true;
            continue;
        }
        let starts_block = text.ends_with("{\n");
        let ends_block = line.trim_start().starts_with('}');
        if after_gap && !text.is_empty() && !starts_block && !ends_block {
            text.push('\n');
        }
        text.push_str(line);
        text.push('\n');
        after_gap = false;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        let text = "sctpoutlier 2\ntest small\ntitle Small\ntestobj dcsctp\n\
                    setup testobj role=server\nsetup diagtool sctp.init streams=1\n\
                    connect diagtool\nsync a\n";
        Spec::parse(text).unwrap()
    }

    #[test]
    fn selects_lines() {
        let text = "a\n//# if sync\nb\n//# if not sync\nc\n//# else\nd\n//# end\n//# else\n\
                    e\n//# if sync\nf\n//# end\n//# end\ng\n";
        assert_eq!(select_lines(text, &spec()), ["a", "b", "d", "g"]);
    }

    #[test]
    #[should_panic(expected = "unknown case `snyc`")]
    fn notices_an_unknown_case() {
        select_lines(
            "//# if sync\n//# else\n//# if snyc\n//# end\n//# end\n",
            &spec(),
        );
    }

    #[test]
    #[should_panic(expected = "`if` without `end`")]
    fn notices_a_missing_end() {
        select_lines("//# if sync\ntext\n", &spec());
    }

    #[test]
    fn removes_unused_rust_code() {
        let base = "\
// License

use std::io::{BufRead, Write};
use std::thread;

// Numbers.
const ONE: u8 = 1;
const TWO: u8 = 2; // like `ONE`

// Letters.
const A: u8 = 3;

impl Thing {
    /// Used.
    pub fn used(&self) {
        println!(\"{TWO}\");
    }

    /// Not used, although a variable has the same name.
    fn unused(&self) {
        thread::sleep(A);
    }
}

/// Only used by itself.
fn recursive() {
    recursive();
}
";
        let main =
            "fn main() {\n    let unused = Thing;\n    unused.used();\n    writeln!(x);\n}\n";
        let expected = "\
// License

// Numbers.
const TWO: u8 = 2; // like `ONE`

impl Thing {
    /// Used.
    pub fn used(&self) {
        println!(\"{TWO}\");
    }
}
";
        assert_eq!(rust(base, &spec(), main), expected);
    }

    /// `std::sync` is not a method, and a word in a text is not a function.
    #[test]
    fn imports_and_texts_do_not_use_anything() {
        let base = "\
use std::sync::mpsc::Sender;

struct Thing(Sender<u8>);

impl Thing {
    fn send(&self) {
    }

    fn sync(&self) {
    }
}

fn length() -> String {
    format!(\"no \\\"parameter\\\" {}\", limit())
}

fn limit() {
}

fn parameter() {
}
";
        let expected = "\
use std::sync::mpsc::Sender;

struct Thing(Sender<u8>);

impl Thing {
    fn send(&self) {
    }
}

fn length() -> String {
    format!(\"no \\\"parameter\\\" {}\", limit())
}

fn limit() {
}
";
        let main = "fn main() {\n    thing.send();\n    length();\n}\n";
        assert_eq!(rust(base, &spec(), main), expected);
    }

    #[test]
    fn recognizes_comments() {
        assert_eq!(without_comment("a(); // b"), "a(); ");
        assert_eq!(without_comment("\tint a; /* b */"), "\tint a; ");
        assert_eq!(without_comment(" * inside of a C comment"), "");
        for no_comment in [r#"a("http://b")"#, r#"a("\"b\" // c")"#] {
            assert_eq!(without_comment(no_comment), no_comment);
        }
        let after_text = r#"a("\"b\""); // c"#;
        assert_eq!(without_comment(after_text), r#"a("\"b\""); "#);
    }

    #[test]
    fn removes_unused_c_code() {
        let base = "\
/* License */
#include \"base.h\"

/* Sizes. */
#define SMALL 1 /* less than LARGE */
#define LARGE 2

/* Used by first(). */
static int second(void)
{
\treturn SMALL;
}

/*
 * Used by the test.
 */
int first(void)
{
\treturn second();
}

/* Not used. */
struct thing *third(int number)
{
\treturn LARGE;
}
";
        let header = "\
#ifndef BASE_H
#define BASE_H

/* Numbers */
int first(void);

/* Things */
struct thing *third(int number);

#endif
";
        let [base, header] = c(base, header, &spec(), "int main(void)\n{\n\tfirst();\n}\n");
        assert!(base.contains("SMALL") && base.contains("second") && base.contains("first"));
        assert!(!base.contains("#define LARGE") && !base.contains("third"));
        assert!(!base.contains("Not used"));
        assert_eq!(
            header,
            "#ifndef BASE_H\n#define BASE_H\n\n/* Numbers */\nint first(void);\n\n#endif\n"
        );
    }

    #[test]
    fn removes_unused_cpp_code() {
        let base = "\
// License
#include \"base.h\"

// Sizes.
constexpr int SMALL = 1;  // less than LARGE
constexpr int LARGE = 2;

// Used by first().
static int second() {
  return SMALL;
}

// Tells that the program ends.
Thing::~Thing() {
  second();
}

// Used by the test.
int Thing::first(int number) {
  return second();
}

// Not used.
int Thing::third() {
  return LARGE;
}

// Called by the library.
void Thing::OnEvent(int number) {
  second();
}
";
        let header = "\
class Thing : private Callbacks {
 public:
  ~Thing() override;

  // Numbers
  int first(int number);

  // Things
  int third();

 private:
  void OnEvent(int number) override;
};
";
        let main = "int main() {\n  Thing thing;\n  thing.first(1);\n}\n";
        let [base, header] = cpp(base, header, &spec(), main);
        assert!(base.contains("SMALL = 1") && base.contains("static int second"));
        assert!(base.contains("Thing::first") && base.contains("Thing::~Thing"));
        assert!(!base.contains("LARGE = 2") && !base.contains("third"));
        assert!(!base.contains("Not used"));
        assert!(header.contains("~Thing()") && header.contains("first"));
        assert!(header.contains("OnEvent") && !header.contains("Things"));
        // The library calls it, although nothing in the program does.
        assert!(base.contains("Thing::OnEvent"));
    }
}
