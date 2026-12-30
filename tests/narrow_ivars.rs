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
    scarp_in(std::path::Path::new(FIXTURE), arguments)
}

fn scarp_in(folder: &std::path::Path, arguments: &[&str]) -> String {
    let out: Output = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["check", "--severity-level=hint", "--format=code"])
        .args(arguments)
        .current_dir(folder)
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
    // A call counts by its name, so the writers in nil.rb would end what holds in there.rb.
    let alone = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("narrow_ivars_there");
    std::fs::create_dir_all(&alone).unwrap();
    for file in ["case.rb", "there.rb", "cases.rbs"] {
        std::fs::copy(format!("{FIXTURE}/{file}"), alone.join(file)).unwrap();
    }
    std::fs::write(
        alone.join("Steepfile"),
        "target :app do\n  check \"case.rb\", \"there.rb\"\n  signature \"cases.rbs\"\nend\n",
    )
    .unwrap();
    let there = scarp_in(&alone, &["--narrow-ivars"]);
    assert_eq!(nils(&there, "there.rb"), BTreeSet::new());
    let output = scarp(&["--narrow-ivars"]);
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

/// One part of alone.txt in a folder of its own: its name, its folder, and its Ruby.
fn parts() -> Vec<(String, std::path::PathBuf, String)> {
    let text = std::fs::read_to_string(format!("{FIXTURE}/alone.txt")).unwrap();
    let signatures = std::fs::read_to_string(format!("{FIXTURE}/alone.rbs")).unwrap();
    // The two tests that read the parts may run at the same time.
    let thread = std::thread::current();
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("narrow_ivars")
        .join(thread.name().unwrap());
    text.split("\n=== ")
        .skip(1)
        .map(|part| {
            let (name, body) = part.split_once('\n').unwrap();
            let (ruby, rbs) = body.split_once("\n---\n").unwrap_or((body, ""));
            let (rbs, library) = rbs.split_once("\n---lib\n").unwrap_or((rbs, ""));
            let folder = root.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("a.rb"), ruby).unwrap();
            std::fs::write(folder.join("library.rb"), library).unwrap();
            std::fs::copy(format!("{FIXTURE}/alone_base.rb"), folder.join("base.rb")).unwrap();
            std::fs::write(folder.join("a.rbs"), format!("{signatures}{rbs}\n")).unwrap();
            std::fs::write(
                folder.join("Steepfile"),
                "target :a do\n  check \"a.rb\", \"base.rb\"\n  signature \"a.rbs\"\nend\n",
            )
            .unwrap();
            (name.to_string(), folder, ruby.to_string())
        })
        .collect()
}

fn lines_with(ruby: &str, mark: &str) -> BTreeSet<usize> {
    ruby.lines()
        .enumerate()
        .filter(|(_, l)| l.ends_with(mark))
        .map(|(i, _)| i + 1)
        .collect()
}

#[test]
fn each_part_alone_keeps_the_reads_that_find_nil() {
    if !available("require 'rbs'") {
        return;
    }
    let refused = |folder: &std::path::Path, flags: &[&str]| -> BTreeSet<usize> {
        let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
            .args(["check", "--severity-level=hint", "--format=code"])
            .args(flags)
            .current_dir(folder)
            .env("BUNDLE_GEMFILE", format!("{ROOT}/Gemfile"))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            text.contains("Detected") || text.contains("No type error"),
            "{text}"
        );
        nils(&text, "a.rb")
    };
    let mut wrong = Vec::new();
    for (name, folder, ruby) in parts() {
        let (nil, there) = (lines_with(&ruby, "# nil"), lines_with(&ruby, "# there"));
        let without = refused(&folder, &[]);
        let with = refused(&folder, &["--narrow-ivars"]);
        if !without.is_superset(&nil) || !without.is_superset(&there) {
            wrong.push(format!("{name}: {without:?} without the flag"));
        }
        if !with.is_superset(&nil) || !with.is_disjoint(&there) {
            wrong.push(format!("{name}: {with:?} with the flag"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_marks_of_each_part_are_what_ruby_does() {
    if !available("exit RUBY_VERSION >= '3.4'") {
        return;
    }
    let mut wrong = Vec::new();
    for (name, folder, ruby) in parts() {
        let out = Command::new("ruby")
            .args(["-W0", &format!("{FIXTURE}/alone.rb")])
            .arg(folder.join("a.rb"))
            .output()
            .unwrap();
        let found: BTreeSet<usize> = String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        if !out.status.success() || found != lines_with(&ruby, "# nil") {
            wrong.push(format!(
                "{name}: {found:?} {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
