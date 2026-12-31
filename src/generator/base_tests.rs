// SPDX-License-Identifier: MIT OR Apache-2.0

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
    let main = "fn main() {\n    let unused = Thing;\n    unused.used();\n    writeln!(x);\n}\n";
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
