//! Steep's `TypeConstruction`, ported, must report the Ruby diagnostics
//! Steep 2.1.0 reports, with the same ranges, codes, and header lines.
//! Each corpus runs through `scarp steep-typecheck` and through
//! test/support/steep_typecheck.rb, on the same environment:
//!
//! - each of Steep's smoke projects (`tmp/steep/smoke/*/`): core, its
//!   `library` lines, and its `*.rbs` files, checking its `*.rb` files;
//! - Steep's own `lib/`, on its `sig/steep`, the signatures of the gems it
//!   names (rbs, prism, language_server-protocol), the standard libraries
//!   it uses, and test/fixtures/steep-lib, which stands in for the
//!   signatures of its collection that are not installed. Steep raises on
//!   some of what remains unknown, so this corpus also holds Steep's
//!   `UnexpectedError`s.
//!
//! Each prints matched / Steep's total and the extra lines, fails on a
//! port's own panic (reported as an `UnexpectedError` of `RuntimeError`
//! that Steep does not report), and fails when the matched count falls
//! below the floor the port has reached.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The matched diagnostics of the smoke projects; raise it as it grows.
const SMOKE_FLOOR: usize = 271;
/// The matched diagnostics of Steep's lib/; raise it as it grows.
const STEEP_LIB_FLOOR: usize = 1490;

fn gem_dirs(names: &[&str]) -> Option<Vec<String>> {
    let script = format!(
        "require 'steep'; puts %w[{}].map {{ Gem.loaded_specs.fetch(_1).full_gem_path }}",
        names.join(" ")
    );
    let out = Command::new("bundle")
        .args(["exec", "ruby", "-e", &script])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    })
}

fn files_with(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == ext) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// The `library "NAME"` lines of a Steepfile.
fn libraries(dir: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(dir.join("Steepfile")) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("library"))
        .flat_map(|rest| {
            rest.split(',')
                .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Every diagnostic line, keyed by its file, counted.
fn lines(out: &str) -> BTreeMap<String, usize> {
    let mut file = String::new();
    let mut map = BTreeMap::new();
    for l in out.lines() {
        if let Some(f) = l.strip_prefix("== ") {
            file = f.to_string();
        } else {
            *map.entry(format!("{file} {l}")).or_default() += 1;
        }
    }
    map
}

/// What one comparison found.
#[derive(Default)]
struct Count {
    matched: usize,
    total: usize,
    extra: usize,
    panics: Vec<String>,
}

/// Runs both on `files` with the environment `args` and counts.
fn compare(rbs_dir: &str, args: &[String], files: &[PathBuf]) -> Count {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .arg("steep-typecheck")
        .args(["--rbs-dir", rbs_dir])
        .args(args)
        .args(files)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        ours.status.success(),
        "{}",
        String::from_utf8_lossy(&ours.stderr)
    );
    let steep = Command::new("bundle")
        .args(["exec", "ruby", "test/support/steep_typecheck.rb"])
        .args(args)
        .args(files)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        steep.status.success(),
        "{}",
        String::from_utf8_lossy(&steep.stderr)
    );

    let mut count = Count::default();
    let ours = lines(&String::from_utf8_lossy(&ours.stdout));
    let steep = lines(&String::from_utf8_lossy(&steep.stdout));
    for (line, n) in &steep {
        let o = ours.get(line).copied().unwrap_or(0);
        count.matched += o.min(*n);
        count.total += n;
        if o < *n {
            eprintln!("  missing: {line}");
        }
    }
    for (line, n) in &ours {
        let s = steep.get(line).copied().unwrap_or(0);
        if *n > s {
            count.extra += n - s;
            eprintln!("  extra:   {line}");
            if line.contains("(RuntimeError)") || line.contains(" panic ") {
                count.panics.push(line.clone());
            }
        }
    }
    count
}

fn check(name: &str, count: &Count, floor: usize) {
    eprintln!(
        "{name} TOTAL {}/{} extra {}",
        count.matched, count.total, count.extra
    );
    assert!(
        count.panics.is_empty(),
        "the checker panicked:\n{}",
        count.panics.join("\n")
    );
    assert!(
        count.matched >= floor,
        "matched {}/{}, below the floor {floor}",
        count.matched,
        count.total
    );
}

fn relative(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    paths
        .into_iter()
        .map(|p| p.strip_prefix(root).unwrap().to_path_buf())
        .collect()
}

fn sig_args(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .flat_map(|s| ["--sig".to_string(), s.display().to_string()])
        .collect()
}

#[test]
fn smoke_projects_report_what_steep_reports() {
    let Some(dirs) = gem_dirs(&["rbs"]) else {
        eprintln!("skipped: Steep is not installed (run `bundle install`)");
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let smoke = root.join("tmp/steep/smoke");
    if !smoke.is_dir() {
        eprintln!("skipped: no Steep checkout at tmp/steep (run test/support/fetch-corpora)");
        return;
    }
    let mut projects: Vec<PathBuf> = std::fs::read_dir(&smoke)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    projects.sort();

    let mut total = Count::default();
    for project in &projects {
        let rb = relative(files_with(project, "rb"));
        if rb.is_empty() {
            continue;
        }
        let mut args = sig_args(&files_with(project, "rbs"));
        for l in libraries(project) {
            args.push("--lib".into());
            args.push(l);
        }
        let c = compare(&dirs[0], &args, &rb);
        eprintln!(
            "{}: {}/{} extra {}",
            project.file_name().unwrap().to_string_lossy(),
            c.matched,
            c.total,
            c.extra
        );
        total.matched += c.matched;
        total.total += c.total;
        total.extra += c.extra;
        total.panics.extend(c.panics);
    }
    check("smoke", &total, SMOKE_FLOOR);
}

#[test]
fn steep_lib_reports_what_steep_reports() {
    let Some(dirs) = gem_dirs(&["rbs", "prism", "language_server-protocol"]) else {
        eprintln!("skipped: Steep is not installed (run `bundle install`)");
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = root.join("tmp/steep/lib");
    if !lib.is_dir() {
        eprintln!("skipped: no Steep checkout at tmp/steep (run test/support/fetch-corpora)");
        return;
    }
    let files: Vec<PathBuf> = relative(files_with(&lib, "rb"))
        .into_iter()
        .filter(|p| !p.starts_with("tmp/steep/lib/steep/shims"))
        .collect();
    let mut sigs = vec![
        PathBuf::from("tmp/steep/sig/steep"),
        PathBuf::from("test/fixtures/steep-lib"),
    ];
    sigs.extend(dirs.iter().map(|d| Path::new(d).join("sig")));
    let mut args = sig_args(&sigs);
    for l in [
        "json",
        "logger",
        "fileutils",
        "securerandom",
        "optparse",
        "tsort",
        "open3",
        "monitor",
        "digest",
        "tempfile",
        "strscan",
        "etc",
        "uri",
        "psych",
        "socket",
        "yaml",
    ] {
        args.push("--lib".into());
        args.push(l.into());
    }
    let count = compare(&dirs[0], &args, &files);
    check("steep lib", &count, STEEP_LIB_FLOOR);
}

/// `super` in a block of a class body has no method context: Steep's
/// `method_context!` raises for `super(...)`, with or without a block or a
/// block pass, and the `synthesize` around it reports an `UnexpectedError`
/// of an empty `RuntimeError`, while a bare `super` falls back to `untyped`.
/// The port raises at the same places, so every line matches.
#[test]
fn super_outside_a_method_raises_where_steep_raises() {
    let Some(dirs) = gem_dirs(&["rbs"]) else {
        eprintln!("skipped: Steep is not installed (run `bundle install`)");
        return;
    };
    let dir = Path::new("test/fixtures/super_outside_method");
    let args = sig_args(&[dir.join("hooks.rbs")]);
    let count = compare(&dirs[0], &args, &[dir.join("hooks.rb")]);
    eprintln!(
        "super outside a method: {}/{} extra {}",
        count.matched, count.total, count.extra
    );
    assert!(count.total >= 7, "Steep reported {} lines", count.total);
    assert_eq!(
        (count.matched, count.extra),
        (count.total, 0),
        "scarp and Steep differ"
    );
}

/// A back reference (`$&`, `` $` ``, `$'`, `$+`) is typed as a global variable of its own name,
/// which keeps no type for the `back_ref` node itself; a condition that reads it then asks the
/// typing for it, and Steep's `UnknownNodeError` names the node with `AST::Node#inspect`. The
/// port raises the same error with the same message.
#[test]
fn an_untyped_back_reference_raises_as_steep_raises() {
    let Some(dirs) = gem_dirs(&["rbs"]) else {
        eprintln!("skipped: Steep is not installed (run `bundle install`)");
        return;
    };
    let dir = Path::new("test/fixtures/unknown_node");
    let args = sig_args(&[dir.join("matches.rbs")]);
    let count = compare(&dirs[0], &args, &[dir.join("matches.rb")]);
    eprintln!(
        "unknown node: {}/{} extra {}",
        count.matched, count.total, count.extra
    );
    assert!(count.total >= 3, "Steep reported {} lines", count.total);
    assert_eq!(
        (count.matched, count.extra),
        (count.total, 0),
        "scarp and Steep differ"
    );
}
