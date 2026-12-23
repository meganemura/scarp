//! The library cache (`src/rbs/env_cache.rs`) must change no output. This checks
//! `test/fixtures/json_output` with `--format=json --calls` and with `--save-expectations`, in
//! two copies of the project at different paths, against a run with the cache turned off:
//! - the first run, which writes the entry;
//! - a run that reads it;
//! - a run in the other copy, which reads the same entry, since paths are not in its key;
//! - a run after the entry is cut short, which ignores it and writes it again.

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

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), &target).unwrap();
        }
    }
}

/// The JSON document and the expectations YAML of one run in `project`; `cache` is the cache
/// directory, or `None` for a run with the cache off.
fn run(project: &Path, cache: Option<&Path>) -> (String, String) {
    let json = project.join("out.json");
    let yaml = project.join("out.yml");
    let _ = std::fs::remove_file(&yaml);
    let mut c = Command::new(env!("CARGO_BIN_EXE_scarp"));
    c.args(["check", "--format=json", "--calls", "--severity-level=hint"])
        .arg(format!("--output={}", json.display()))
        .env("BUNDLE_GEMFILE", gemfile())
        .env("LANG", "C.UTF-8")
        .current_dir(project);
    match cache {
        Some(dir) => c.env("SCARP_CACHE_DIR", dir).env_remove("SCARP_CACHE"),
        None => c.env("SCARP_CACHE", "0"),
    };
    let out = c.output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut c = Command::new(env!("CARGO_BIN_EXE_scarp"));
    c.args(["check", "--severity-level=hint"])
        .arg(format!("--save-expectations={}", yaml.display()))
        .env("BUNDLE_GEMFILE", gemfile())
        .env("LANG", "C.UTF-8")
        .current_dir(project);
    match cache {
        Some(dir) => c.env("SCARP_CACHE_DIR", dir).env_remove("SCARP_CACHE"),
        None => c.env("SCARP_CACHE", "0"),
    };
    c.output().unwrap();
    (
        std::fs::read_to_string(&json).unwrap(),
        std::fs::read_to_string(&yaml).unwrap(),
    )
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|r| r.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.retain(|p| p.file_name().unwrap().to_string_lossy().starts_with("env-"));
    v
}

#[test]
fn the_cache_changes_no_output() {
    if !bundle_available() {
        eprintln!("skipped: bundle install has not run");
        return;
    }
    let scratch = std::env::temp_dir().join(format!("scarp-env-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let fixture = Path::new(ROOT).join("test/fixtures/json_output");
    let (a, b, cache) = (
        scratch.join("a"),
        scratch.join("b/nested"),
        scratch.join("cache"),
    );
    copy_dir(&fixture, &a);
    copy_dir(&fixture, &b);

    let expected_a = run(&a, None);
    let expected_b = run(&b, None);
    assert!(entries(&cache).is_empty());

    assert_eq!(
        run(&a, Some(&cache)),
        expected_a,
        "the run that writes the entry"
    );
    let written = entries(&cache);
    assert_eq!(written.len(), 1);
    assert_eq!(
        run(&a, Some(&cache)),
        expected_a,
        "a run that reads the entry"
    );
    assert_eq!(run(&b, Some(&cache)), expected_b, "a run in another copy");
    assert_eq!(entries(&cache), written, "the copies share one entry");

    let bytes = std::fs::read(&written[0]).unwrap();
    std::fs::write(&written[0], &bytes[..bytes.len() / 2]).unwrap();
    assert_eq!(
        run(&a, Some(&cache)),
        expected_a,
        "a run over a damaged entry"
    );
    assert_eq!(
        std::fs::read(&written[0]).unwrap(),
        bytes,
        "the entry is written again"
    );

    std::fs::remove_dir_all(&scratch).unwrap();
}
