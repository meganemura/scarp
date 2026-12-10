//! scarp must build the same Ruby tree Steep type checks: the parser-gem tree that
//! `Prism::Translation::Parser34` builds with Steep's builder, with the same location maps. This
//! runs Steep's parser on the same files and compares the two dumps file by file.
//!
//! The corpus is the Ruby code of the gems in the bundle (steep, rbs, parser, prism, and the
//! rest) and, when `test/support/fetch-corpora` has run, prism's syntax fixtures.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

/// Fixtures whose source declares a non-UTF-8 encoding. The parser gem re-encodes such a source
/// to UTF-8 before it parses; scarp reads files as UTF-8 and does not yet.
const KNOWN_GAPS: [&str; 2] = ["encoding_binary.txt", "regex_char_width.txt"];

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

fn collect(dir: &Path, ext: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries {
        let path = e.unwrap().path();
        if path.is_dir() {
            collect(&path, ext, out);
        } else if path.extension().is_some_and(|x| x == ext) {
            out.push(path.to_string_lossy().into_owned());
        }
    }
}

/// Splits a dump of many files into each file's part.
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
    // Chunks keep each command line short; a lone file would print no `== path` header.
    for chunk in files.chunks(500) {
        let mut chunk = chunk.to_vec();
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
fn trees_match_steeps_parser() {
    let Some(dirs) = gem_dirs() else {
        eprintln!("skipped: the bundle is not installed (run `bundle install`)");
        return;
    };
    let mut files = Vec::new();
    for d in &dirs {
        collect(&d.join("lib"), "rb", &mut files);
    }
    let fixtures = Path::new(ROOT).join("tmp/prism/test/prism/fixtures");
    if fixtures.is_dir() {
        collect(&fixtures, "txt", &mut files);
    } else {
        eprintln!("prism fixtures not fetched; run test/support/fetch-corpora for the full corpus");
    }
    files.retain(|f| !KNOWN_GAPS.iter().any(|g| f.ends_with(g)));
    files.sort();
    files.dedup();
    assert!(files.len() > 300, "found {} files", files.len());

    let gem = dump(
        || {
            let mut c = Command::new("bundle");
            c.args(["exec", "ruby", "test/support/ruby_dump.rb"])
                .env("LANG", "C.UTF-8")
                .current_dir(ROOT);
            c
        },
        &files,
    );
    let ours = dump(
        || {
            let mut c = Command::new(env!("CARGO_BIN_EXE_scarp"));
            c.arg("ruby-dump");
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
    eprintln!("{} files match", gem.len());
}
