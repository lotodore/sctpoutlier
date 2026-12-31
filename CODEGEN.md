# Code generation

`cargo outlier generate <test>` turns `testspecs/<test>.ospec.txt` into the files in
`generated/testcode/<implementation>/<test>/`, for the implementation in its header. No
AI is involved, the same specification always results in the same code.

With `--testobj`, `generate` and `build` write the code for a different implementation,
a cross-check. It is in `generated/crosscheck/` and not part of the repository.

| Source | Task |
|---|---|
| `src/spec.rs` | reads a specification, turns every line into a typed action and rejects what does not make sense |
| `src/generator.rs` | common part: `diagtool.rs` and the order of the steps in the testobject |
| `src/generator/readme.rs` | `README.md`, fills in the template `base/README_test.md` |
| `src/generator/usrsctp.rs` | `testobject.c` |
| `src/generator/dcsctp.rs` | `testobject.rs` |
| `src/generator/cppdcsctp.rs` | `testobject.cc` |
| `src/generator/base.rs` | reduces the common files to what the test needs |
| `base/` | templates of the common files: the diagtool, and one directory per implementation; also the template of the README |
| `tools/` | a script for users that downloads and builds cppdcsctp. Nothing calls it |

[LANGUAGE.md](LANGUAGE.md) describes the language of the specifications. The tests for real
bugs, with their code, are in
[sctpoutlier-specs](https://github.com/lotodore/sctpoutlier-specs). This repository only
contains specifications that test sctpoutlier itself.

Unit tests live next to the module they test, in a file named `<module>_tests.rs`.
For example, `src/generator.rs` has `src/generator_tests.rs` and
`src/generator/base.rs` has `src/generator/base_tests.rs`. Keep the tests in a private
submodule so they can use `super::` to access the code under test. In `src/spec.rs` write

```rust
#[cfg(test)]
#[path = "spec_tests.rs"]
mod tests;
```

## Rules for the generated code

The code will be posted in public issues. People have to be able to read and
understand all of it before they run it. This is more important than anything
else, including the number of lines. The rules also apply to the files in `base/`.

- The code tells the test from top to bottom, in the order of the specification. The only
  exception is `wait testobj sctp.send_failed` with usrsctp, and `main()` refers to it.
- Every source file starts with its license, followed by a comment that says what
  the program does and that the diagtool has to be started first.
- A short comment above every function: what it does and, unless obvious, why.
- Every line of the specification is quoted with the prefix `SPEC: ` above the code
  that implements it, without its trailing comment. The explanation follows after
  an empty comment line. Lines that concern both sides are quoted in both files.
- The place where it is decided whether the bug was reproduced is marked, and the
  conditions are listed there.
- Every loop has its termination condition in the loop statement. No `for (;;)`,
  `while (true)` or `loop`.
- Buffer sizes and other numbers are named constants. The code checks explicitly
  that data fits, and never continues with truncated data.
- No fixed delays, wait for an event. The only exception is `observe`, where the
  specification sets the time.
- Only local addresses: 127.0.0.1, and 127.0.0.2 or ::1 if the specification says so. No
  files, no environment variables, no other processes, no dependencies except the
  implementation under test, pthread and the standard library of the language. No `unsafe`
  in Rust.
- The testobject only reports facts, the diagtool decides about the result.
- The common files of a test only contain what this test uses, see below.

## Common files

The files in `base/` are templates. `src/generator/base.rs` reduces them in two steps:

1. Lines between marks only appear if the case applies to the specification. Marks can
   be nested:

   ```
   //# if paths
   //# else
   //# end
   //# if not sync
   //# end
   ```

   `applies()` lists all cases. A mark is only needed for lines inside of something that
   the test uses otherwise.
2. Functions, constants, macros and imports that nothing uses are removed together with
   their comments. This needs no marks.

The generated files contain no marks. `cargo test` compiles the diagtool of every
specification, also of the self tests, and treats warnings as errors. It also checks that
no comment mentions a function that the test does not contain. The self test also treats
warnings as errors, for the testobjects as well.

## Adding a statement

A new statement or field is a general feature of the language. It must not be tailored to
one bug, and it must not change the meaning of existing specifications.

1. Add an `Action` in `src/spec.rs`, with everything that has to be checked. An error
   there is better than misleading code.
2. Add its code in `diagtool_code()` in `src/generator.rs` or in `testobject_code()` of
   every implementation. One readable line that calls a function in `base/` is ideal.
   Surround lines in `base/` that other tests do not need with marks.
3. Add the statement to `testdata/everything.ospec.txt` and to the tables in `LANGUAGE.md`.
   If it cannot be combined with the others there, `testdata/abandoned.ospec.txt` is an
   example of a separate file. For two paths, there is `testdata/paths.ospec.txt`, for
   fragments and interleaving `testdata/interleaving.ospec.txt`.
4. If it can be tested without a bug, add it to a specification in `selftests/`.
5. `cargo test`, then `cargo run -- selftest`, and once more with `--testobj usrsctp` and
   `--testobj cppdcsctp`.
6. Read the generated code as if somebody else had posted it.
7. Install the new version and run `cargo outlier check --all` in
   [sctpoutlier-specs](https://github.com/lotodore/sctpoutlier-specs). It shows whether the
   code of the existing tests has changed. If this is intended, run `generate --all` there.

## A new version of the language

The version changes only if an existing specification would become invalid or get a
different meaning. The parser only knows the current version, so every new version needs a
converter from the previous one:

1. Set a tag such as `v2` on the last commit with the old version.
2. Increase `DSL_VERSION` in `src/spec.rs`. sctpoutlier does not compile again until
   `CONVERTERS` in `src/converter.rs` has one more entry.
3. Add the converter as `src/converter/v2_to_v3.rs`. It changes lines of text and uses neither
   the parser nor its helper functions, so that it still works when they change. It does not
   guess: anything it cannot convert with the same meaning is an error with a line number.
4. Copy the specifications of the old version to `testdata/v2/` and the expected results
   to `testdata/v2/converted/`. These files never change, even if there are newer versions.
5. Convert `selftests/` and `testdata/` with `cargo run -- unify <file>...`.

## Self tests

The specifications in `selftests/` use the same language. The directory is the expected
result. A self test must have the same result with every correct SCTP implementation,
and also with the known bugs. Its description says that it is not a bug.

The header says `testobj dcsctp`, so that no C or C++ compiler is needed. Only a test that
dcsctp cannot run, with several paths, says `testobj usrsctp`. The self test uses dcsctp
unless `--testobj` selects a different implementation.

A test is skipped if the implementation cannot run it, or if the computer does not have
one of its addresses. The table and the last line say so. Self tests for two paths
therefore use `ipv4,ipv6`.

## Adding an implementation

1. Add it to `Stack` in `src/spec.rs`.
2. Write its common files in `base/<implementation>/` and a module in `src/generator/`
   with `testobject()` and `files()`. Add its case to `src/generator/readme.rs` and its
   texts to `base/README_test.md`.
3. Add how to build it in `build()` in `src/builder.rs`. A library that is not written in
   Rust is a requirement: the user installs it, `build()` only looks for it.
4. `cargo outlier selftest --testobj <implementation>` shows whether the testobject
   works.
