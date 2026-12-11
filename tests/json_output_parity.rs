//! `scarp check --format=json` must say what Steep says when a tool drives it in-process: the
//! same diagnostics of every Ruby file, and for each diagnostic on a call the same call record,
//! argument types, and self type. `test/support/steep_json.rb` prints the Ruby files of the same
//! document from Steep's `TypeCheckService`; this runs both on each of Steep's smoke projects
//! (`tmp/steep/smoke/*/`) and on `test/fixtures/json_output`, a model with receiverless calls
//! inside lambdas and keyword arguments, and compares them diagnostic by diagnostic.
//!
//! Both run as one worker (`--jobs=1`), since the script checks every file in one process, and
//! at `--severity-level=hint`, so every diagnostic is compared. Signature files are left out:
//! the script does not validate signatures, and no call sits in one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn gemfile() -> PathBuf {
    Path::new(ROOT).join("Gemfile")
}

fn bundle_available() -> bool {
    Command::new("bundle")
        .args(["exec", "ruby", "-e", "require 'steep'"])
        .env("BUNDLE_GEMFILE", gemfile())
        .current_dir(ROOT)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Each diagnostic line of the Ruby files of a document, keyed by file, without the commas and
/// brackets that depend on what follows the line.
fn ruby_diagnostics(document: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in document.lines() {
        if line.starts_with("{\"path\":") {
            current = line
                .contains("\"kind\":\"ruby\"")
                .then(|| line.split('"').nth(3).unwrap_or("").to_string());
            if let Some(path) = &current {
                out.entry(path.clone()).or_default();
            }
        } else if line.starts_with(" {")
            && let Some(path) = &current
        {
            let line = line.strip_suffix(',').unwrap_or(line);
            let line = line.strip_suffix("]}").unwrap_or(line);
            out.get_mut(path).unwrap().push(line.to_string());
        }
    }
    out
}

#[derive(Default)]
struct Count {
    steep: usize,
    matched: usize,
    calls: usize,
    calls_matched: usize,
    self_types: usize,
    differences: Vec<String>,
}

fn compare(project: &Path, count: &mut Count) -> String {
    let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args([
            "check",
            "--format=json",
            "--jobs=1",
            "--severity-level=hint",
        ])
        .env("BUNDLE_GEMFILE", gemfile())
        .current_dir(project)
        .output()
        .unwrap();
    // 0 and 1 are the console report's statuses: nothing found, and something found.
    assert!(
        matches!(ours.status.code(), Some(0 | 1)),
        "{}: {}",
        project.display(),
        String::from_utf8_lossy(&ours.stderr)
    );
    let steep = Command::new("bundle")
        .args(["exec", "ruby"])
        .arg(Path::new(ROOT).join("test/support/steep_json.rb"))
        .arg("--severity-level=hint")
        .env("BUNDLE_GEMFILE", gemfile())
        .current_dir(project)
        .output()
        .unwrap();
    assert!(
        steep.status.success(),
        "{}: {}",
        project.display(),
        String::from_utf8_lossy(&steep.stderr)
    );
    let ours = ruby_diagnostics(&String::from_utf8(ours.stdout).unwrap());
    let steep_text = String::from_utf8(steep.stdout).unwrap();
    let theirs = ruby_diagnostics(&steep_text);
    let name = project.file_name().unwrap().to_string_lossy().to_string();
    assert_eq!(
        ours.keys().collect::<Vec<_>>(),
        theirs.keys().collect::<Vec<_>>(),
        "{name}: the Ruby files differ"
    );
    for (path, steep_lines) in &theirs {
        let mut our_lines = ours[path].clone();
        for line in steep_lines {
            count.steep += 1;
            let call = line.contains("\"call\":");
            count.calls += usize::from(call);
            count.self_types += usize::from(line.contains("\"self_type\":"));
            if let Some(i) = our_lines.iter().position(|l| l == line) {
                our_lines.remove(i);
                count.matched += 1;
                count.calls_matched += usize::from(call);
            } else {
                count
                    .differences
                    .push(format!("{name}/{path}: steep {line}"));
            }
        }
        for line in our_lines {
            count
                .differences
                .push(format!("{name}/{path}: scarp {line}"));
        }
    }
    steep_text
}

#[test]
fn json_output_reads_as_steeps_typing() {
    if !bundle_available() {
        eprintln!("skipped: Steep is not installed (run `bundle install`)");
        return;
    }
    let mut projects: Vec<PathBuf> = Vec::new();
    let smoke = Path::new(ROOT).join("tmp/steep/smoke");
    if smoke.is_dir() {
        projects.extend(
            std::fs::read_dir(&smoke)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join("Steepfile").is_file()),
        );
        projects.sort();
    } else {
        eprintln!("no Steep checkout at tmp/steep (run test/support/fetch-corpora): fixture only");
    }
    let fixture = Path::new(ROOT).join("test/fixtures/json_output");
    projects.push(fixture.clone());

    let mut count = Count::default();
    let mut fixture_text = String::new();
    for project in &projects {
        let text = compare(project, &mut count);
        if *project == fixture {
            fixture_text = text;
        }
    }
    eprintln!(
        "diagnostics {}/{}, with a call {}/{}, of which {} with a self type",
        count.matched, count.steep, count.calls_matched, count.calls, count.self_types
    );
    // The fixture is there for these two shapes; a fixture that stops producing them would
    // make the comparison above prove less than it says.
    assert!(
        fixture_text.contains("\"self_type\":\"singleton(::User)\""),
        "the fixture has no receiverless call in a lambda of the class body"
    );
    assert!(
        fixture_text.contains("\"keywords\":{\"at\":"),
        "the fixture has no call with keyword arguments"
    );
    assert!(
        count.differences.is_empty(),
        "{} differences:\n{}",
        count.differences.len(),
        count.differences.join("\n")
    );
}
