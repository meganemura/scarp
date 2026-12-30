//! `--narrow-ivars`: a test of an instance variable holds behind it, until something may write the
//! variable. The marks in the fixture say which reads a run finds nil.
//!
//! Without the flag nothing changes. `test/compat` and the parity tests hold the output without it
//! to Steep's, and the first test here does so on the code that the flag is about.
use std::collections::BTreeSet;
use std::process::{Command, Output};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/test/fixtures/narrow_ivars");

fn available(ruby: &str) -> bool {
    let found = Command::new("bundle")
        .args(["exec", "ruby", "-e", ruby])
        .current_dir(ROOT)
        .output()
        .is_ok_and(|o| o.status.success());
    if !found {
        eprintln!("skipped: the bundle is not installed (run `bundle install`)");
    }
    found
}

fn scarp(arguments: &[&str]) -> String {
    let out: Output = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["check", "--severity-level=hint", "--format=code"])
        .args(arguments)
        .current_dir(FIXTURE)
        .env("BUNDLE_GEMFILE", format!("{ROOT}/Gemfile"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        text.contains("Detected"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    text
}

/// The lines of a file that scarp reports a nil on.
fn nils(output: &str, file: &str) -> BTreeSet<usize> {
    output
        .lines()
        .filter(|l| l.contains("Type `(::User | nil)` does not have method"))
        .filter_map(|l| l.strip_prefix(&format!("{file}:"))?.split(':').next())
        .map(|n| n.parse().unwrap())
        .collect()
}

fn marked(file: &str, mark: &str) -> BTreeSet<usize> {
    std::fs::read_to_string(format!("{FIXTURE}/{file}"))
        .unwrap()
        .lines()
        .enumerate()
        .filter(|(_, l)| l.ends_with(mark))
        .map(|(i, _)| i + 1)
        .collect()
}

#[test]
fn without_the_flag_the_output_is_steeps() {
    if !available("require 'steep'") {
        return;
    }
    let steep = Command::new("bundle")
        .args([
            "exec",
            "steep",
            "check",
            "-j1",
            "--severity-level=hint",
            "--format=code",
        ])
        .current_dir(FIXTURE)
        .env("BUNDLE_GEMFILE", format!("{ROOT}/Gemfile"))
        .output()
        .unwrap();
    // Steep prints a line of dots first, and its last line in other words.
    let findings = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.contains(".rb:") || l.starts_with('│') || l.starts_with('└'))
            .map(str::to_string)
            .collect()
    };
    let expected = findings(&String::from_utf8_lossy(&steep.stdout));
    assert!(expected.len() > 100, "{expected:?}");
    assert_eq!(findings(&scarp(&["--jobs=1"])), expected);
}

#[test]
fn without_the_flag_each_marked_line_is_refused() {
    if !available("require 'rbs'") {
        return;
    }
    let output = scarp(&[]);
    for (file, mark) in [("there.rb", "# there"), ("nil.rb", "# nil")] {
        assert_eq!(nils(&output, file), marked(file, mark), "{file}");
    }
}

#[test]
fn with_the_flag_only_the_reads_that_a_run_finds_nil_are_refused() {
    if !available("require 'rbs'") {
        return;
    }
    let output = scarp(&["--narrow-ivars"]);
    assert_eq!(nils(&output, "there.rb"), BTreeSet::new());
    assert_eq!(nils(&output, "nil.rb"), marked("nil.rb", "# nil"));
}

/// The other refusals of the fixture are none of the flag's.
#[test]
fn the_flag_takes_nothing_else_away() {
    if !available("require 'rbs'") {
        return;
    }
    let others = |text: String| -> Vec<String> {
        text.lines()
            .filter(|l| l.contains(".rb:") && !l.contains("Type `(::User | nil)`"))
            .map(str::to_string)
            .collect()
    };
    assert_eq!(others(scarp(&["--narrow-ivars"])), others(scarp(&[])));
}

#[test]
fn the_marks_are_what_ruby_does() {
    if !available("exit RUBY_VERSION >= '3.4'") {
        return;
    }
    let out = Command::new("ruby")
        .arg("run.rb")
        .current_dir(FIXTURE)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
