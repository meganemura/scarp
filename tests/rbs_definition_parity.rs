//! The environment and definition layer must build what the rbs gem builds:
//! the same ancestors, methods, variables, aliases, constants and globals for
//! core and for every stdlib library with its dependencies, and the same
//! errors on broken signatures. This runs the gem through
//! test/support/rbs_definitions.rb and compares, name by name.

use std::path::Path;
use std::process::Command;

fn rbs_gem_dir() -> Option<String> {
    let out = Command::new("bundle")
        .args([
            "exec",
            "ruby",
            "-e",
            "print Gem.loaded_specs.fetch('rbs').full_gem_path",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap())
}

fn ours(dir: &str, args: &[String]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["rbs-definitions", "--rbs-dir", dir])
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

fn gem(args: &[String]) -> String {
    let out = Command::new("bundle")
        .args(["exec", "ruby", "test/support/rbs_definitions.rb"])
        .args(args)
        .env("LANG", "C.UTF-8")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// Splits a dump into `(header, body)` sections, one per name.
fn sections(s: &str) -> Vec<(String, String)> {
    s.split("\n== ")
        .map(|c| c.strip_prefix("== ").unwrap_or(c))
        .filter(|c| !c.is_empty())
        .map(|c| {
            let (h, b) = c.split_once('\n').unwrap_or((c, ""));
            (h.to_string(), b.to_string())
        })
        .collect()
}

/// Compares one load and returns (matching names, total names, the names
/// that differ).
fn compare(dir: &str, args: &[String]) -> (usize, usize, Vec<String>) {
    let (o, g) = (sections(&ours(dir, args)), sections(&gem(args)));
    let mut differ = Vec::new();
    let mut matching = 0;
    for (i, (h, b)) in g.iter().enumerate() {
        match o.get(i) {
            Some((oh, ob)) if oh == h && ob == b => matching += 1,
            _ => differ.push(h.clone()),
        }
    }
    if o.len() != g.len() {
        differ.push(format!("section count: ours {} gem {}", o.len(), g.len()));
    }
    (matching, g.len(), differ)
}

#[test]
fn core_and_every_stdlib_library_match_the_gem() {
    let Some(dir) = rbs_gem_dir() else {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    };
    let mut libs: Vec<String> = std::fs::read_dir(format!("{dir}/stdlib"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    libs.sort();
    let mut loads: Vec<(String, Vec<String>)> = vec![("core".into(), vec![])];
    loads.extend(
        libs.iter()
            .map(|l| (l.clone(), vec!["--lib".to_string(), l.clone()])),
    );
    let (mut matching, mut total) = (0, 0);
    let mut failures = Vec::new();
    for (name, args) in &loads {
        let (m, t, differ) = compare(&dir, args);
        matching += m;
        total += t;
        if !differ.is_empty() {
            failures.push(format!("{name}: {}", differ.join(", ")));
        }
    }
    eprintln!(
        "{matching} of {total} names match over {} loads",
        loads.len()
    );
    assert!(total > 1000, "only {total} names");
    assert!(failures.is_empty(), "differ:\n{}", failures.join("\n"));
}

#[test]
fn the_definitions_fixture_matches_the_gem() {
    let Some(dir) = rbs_gem_dir() else {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    };
    let args = vec![
        "--sig".to_string(),
        "test/fixtures/rbs-definitions".to_string(),
    ];
    let (m, t, differ) = compare(&dir, &args);
    eprintln!("{m} of {t} names match");
    assert!(differ.is_empty(), "differ: {differ:?}");
}

fn rbs_files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "rbs"))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn errors_match(dir: &str, files: &[String]) {
    assert!(!files.is_empty());
    let mut failures = Vec::new();
    for f in files {
        let args = vec!["--errors".to_string(), "--sig".to_string(), f.clone()];
        let (o, g) = (ours(dir, &args), gem(&args));
        if o != g {
            failures.push(format!("{f}\n--- gem\n{g}--- ours\n{o}"));
        }
    }
    eprintln!(
        "{} of {} files report the same errors",
        files.len() - failures.len(),
        files.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn errors_on_the_fixtures_match_the_gem() {
    let Some(dir) = rbs_gem_dir() else {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("test/fixtures/rbs-errors");
    errors_match(&dir, &rbs_files_in(&root));
}

#[test]
fn errors_on_steeps_smoke_signatures_match_the_gem() {
    let Some(dir) = rbs_gem_dir() else {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    };
    // Steep's smoke tests are a local corpus under tmp/, not part of the
    // repository, so a checkout without them skips.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tmp/steep/smoke/diagnostics-rbs");
    if !root.is_dir() {
        eprintln!("skipped: {} is not present", root.display());
        return;
    }
    errors_match(&dir, &rbs_files_in(&root));
}
