//! Steep's `TypeConstruction`, ported, must report the Ruby diagnostics
//! Steep 2.1.0 reports on each of Steep's own smoke projects
//! (`tmp/steep/smoke/*/`): the same ranges, codes, and header lines. Each
//! project loads core, its `library` lines, and its `*.rbs` files, and
//! checks its `*.rb` files, through `scarp steep-typecheck` and through
//! test/support/steep_typecheck.rb.
//!
//! The port is not complete, so the test prints matched / Steep's total
//! and the extra lines of each project, fails on any panic, and fails when
//! the matched count falls below the floor the port has reached.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The matched diagnostics the port has reached; raise it as it grows.
const MATCHED_FLOOR: usize = 271;

fn rbs_gem_dir() -> Option<String> {
    let out = Command::new("bundle")
        .args([
            "exec",
            "ruby",
            "-e",
            "require 'steep'; print Gem.loaded_specs.fetch('rbs').full_gem_path",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap())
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
                .filter_map(|s| {
                    s.trim()
                        .trim_matches(|c| c == '"' || c == '\'')
                        .to_string()
                        .into()
                })
                .filter(|s: &String| !s.is_empty())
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

#[test]
fn smoke_projects_report_what_steep_reports() {
    let Some(rbs_dir) = rbs_gem_dir() else {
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

    let (mut matched, mut total, mut extra) = (0, 0, 0);
    let mut panics = Vec::new();
    for project in &projects {
        let rbs: Vec<PathBuf> = files_with(project, "rbs");
        let rb: Vec<PathBuf> = files_with(project, "rb")
            .into_iter()
            .map(|p| p.strip_prefix(root).unwrap().to_path_buf())
            .collect();
        if rb.is_empty() {
            continue;
        }
        let mut args: Vec<String> = Vec::new();
        for s in &rbs {
            args.push("--sig".into());
            args.push(s.display().to_string());
        }
        for l in libraries(project) {
            args.push("--lib".into());
            args.push(l);
        }
        let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
            .arg("steep-typecheck")
            .args(["--rbs-dir", &rbs_dir])
            .args(&args)
            .args(&rb)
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
            .args(&args)
            .args(&rb)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            steep.status.success(),
            "{}",
            String::from_utf8_lossy(&steep.stderr)
        );
        let ours_text = String::from_utf8_lossy(&ours.stdout).into_owned();
        for l in ours_text.lines().filter(|l| l.starts_with("panic ")) {
            panics.push(format!("{}: {l}", project.display()));
        }
        let ours = lines(&ours_text);
        let steep = lines(&String::from_utf8_lossy(&steep.stdout));
        let (mut m, mut t, mut e) = (0, 0, 0);
        for (line, n) in &steep {
            let o = ours.get(line).copied().unwrap_or(0);
            m += o.min(*n);
            t += n;
            if o < *n {
                eprintln!("  missing: {line}");
            }
        }
        for (line, n) in &ours {
            let s = steep.get(line).copied().unwrap_or(0);
            if *n > s {
                e += n - s;
                eprintln!("  extra:   {line}");
            }
        }
        eprintln!(
            "{}: {m}/{t} extra {e}",
            project.file_name().unwrap().to_string_lossy()
        );
        matched += m;
        total += t;
        extra += e;
    }
    eprintln!("TOTAL {matched}/{total} extra {extra}");
    assert!(
        panics.is_empty(),
        "the checker panicked:\n{}",
        panics.join("\n")
    );
    assert!(
        matched >= MATCHED_FLOOR,
        "matched {matched}/{total}, below the floor {MATCHED_FLOOR}"
    );
}
