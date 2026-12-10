//! scarp must read a Ruby file's comments as Steep's `Source.parse` does: the annotations, which
//! node each is attached to, the `#:` and `#$` type comments it turns into `assertion` and `tapp`
//! nodes, and the `steep:ignore` comments. This runs Steep on the same files and compares the two
//! dumps file by file.
//!
//! The corpus is Steep's smoke tests and test suite, and the Ruby code of the gems in the bundle,
//! whose sources (Steep's above all) carry many type comments.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn gem_dirs() -> Option<Vec<PathBuf>> {
    let out = Command::new("bundle")
        .args([
            "exec",
            "ruby",
            "-e",
            "Gem.loaded_specs.each_value { puts _1.full_gem_path }",
        ])
        .current_dir(ROOT)
        .output()
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(PathBuf::from)
            .collect()
    })
}

fn collect(dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries {
        let path = e.unwrap().path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|x| x == "rb") {
            out.push(path.to_string_lossy().into_owned());
        }
    }
}

fn sections(dump: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in dump.split_inclusive('\n') {
        if let Some(path) = line.strip_prefix("== ") {
            current = Some(path.trim_end().to_string());
            out.insert(current.clone().unwrap(), String::new());
        } else if let Some(c) = &current {
            out.get_mut(c).unwrap().push_str(line);
        }
    }
    out
}

fn dump(command: impl Fn() -> Command, files: &[String]) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    for chunk in files.chunks(500) {
        let mut chunk = chunk.to_vec();
        // A lone file would print no `== path` header.
        if chunk.len() == 1 {
            chunk.push(chunk[0].clone());
        }
        let out = command().args(&chunk).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        all.extend(sections(&String::from_utf8(out.stdout).unwrap()));
    }
    all
}

#[test]
fn annotations_match_steeps_source() {
    let Some(dirs) = gem_dirs() else {
        eprintln!("skipped: the bundle is not installed (run `bundle install`)");
        return;
    };
    let steep = Path::new(ROOT).join("tmp/steep");
    if !steep.join("smoke").is_dir() {
        eprintln!("skipped: tmp/steep is not checked out (run test/support/fetch-corpora)");
        return;
    }
    let Some(core) = dirs.iter().find(|d| {
        d.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("rbs-"))
    }) else {
        eprintln!("skipped: the rbs gem is not in the bundle");
        return;
    };
    let core = core.join("core");
    let mut files = Vec::new();
    collect(&steep.join("smoke"), &mut files);
    collect(&steep.join("test"), &mut files);
    for d in &dirs {
        collect(&d.join("lib"), &mut files);
    }
    files.sort();
    files.dedup();
    assert!(files.len() > 300, "found {} files", files.len());

    let gem = dump(
        || {
            let mut c = Command::new("bundle");
            c.args(["exec", "ruby", "test/support/steep_annotations.rb"])
                .env("LANG", "C.UTF-8")
                .current_dir(ROOT);
            c
        },
        &files,
    );
    let ours = dump(
        || {
            let mut c = Command::new(env!("CARGO_BIN_EXE_scarp"));
            c.arg("steep-annotations").arg(&core);
            c
        },
        &files,
    );

    let differ: Vec<&String> = gem.keys().filter(|f| gem.get(*f) != ours.get(*f)).collect();
    if let Some(first) = differ.first() {
        let (g, o) = (&gem[*first], ours.get(*first).cloned().unwrap_or_default());
        let line = g
            .lines()
            .zip(o.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(0);
        panic!(
            "{} of {} files differ; first {first} at line {}:\n  steep: {}\n  scarp: {}",
            differ.len(),
            gem.len(),
            line + 1,
            g.lines().nth(line).unwrap_or(""),
            o.lines().nth(line).unwrap_or("")
        );
    }
    let annotated = gem.values().filter(|d| !d.is_empty()).count();
    eprintln!(
        "{} files match, {annotated} with annotations, type comments, or ignores",
        gem.len()
    );
}
