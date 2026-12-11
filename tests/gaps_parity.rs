//! The fixture projects of what scarp once listed as known gaps, each run through both tools
//! by `test/compat/run.rb` at the hint level: every diagnostic Steep reports must be one
//! scarp reports, and scarp must report nothing more. The runner compares as the compat
//! numbers do (an `UnexpectedError` by its first line), in a temporary `SCARP_COMPAT_TMP`
//! so the shared corpus results stay as they are. It runs Steep, so it skips where
//! `bundle exec steep` is not available.

use std::path::{Path, PathBuf};
use std::process::Command;

fn steep_available() -> bool {
    Command::new("bundle")
        .args(["exec", "steep", "version"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Runs the compat runner on `test/fixtures/<fixture>` and returns how many diagnostics Steep
/// reported, after asserting scarp reported exactly those.
fn compat(fixture: &str) -> Option<usize> {
    if !steep_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return None;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp: PathBuf =
        std::env::temp_dir().join(format!("scarp-gaps-{fixture}-{}", std::process::id()));
    let out = Command::new("bundle")
        .args(["exec", "ruby", "test/compat/run.rb", "--refresh", "--show"])
        .args(["--severity-level", "hint", "--scarp", env!("CARGO_BIN_EXE_scarp")])
        .arg(root.join("test/fixtures").join(fixture))
        .env("SCARP_COMPAT_TMP", &tmp)
        .env("BUNDLE_GEMFILE", root.join("Gemfile"))
        .current_dir(root)
        .output()
        .unwrap();
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp).unwrap();
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let summary = text
        .lines()
        .find(|l| l.starts_with("projects "))
        .unwrap_or_else(|| panic!("no summary: {text}{}", String::from_utf8_lossy(&out.stderr)));
    // `projects 1, matched M / S, extra E`
    let numbers: Vec<usize> = summary
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect();
    let [_, matched, steep, extra] = numbers[..] else {
        panic!("unexpected summary {summary}");
    };
    assert!(matched == steep && extra == 0, "{text}");
    Some(steep)
}

/// `# resolve-type-names: false` on a file's first line keeps its names as written.
#[test]
fn resolve_type_names_directive() {
    if let Some(n) = compat("resolve_type_names") {
        assert!(n >= 10, "Steep reports {n} diagnostics");
    }
}

/// The directive is part of a file's tree: `rbs-dump` prints it as the gem's tree does.
#[test]
fn resolve_type_names_directive_tree() {
    if !steep_available() {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sig = root.join("test/fixtures/resolve_type_names/sig");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&sig)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    for file in files {
        let gem = Command::new("bundle")
            .args(["exec", "ruby", "test/support/rbs_dump.rb"])
            .arg(&file)
            .current_dir(root)
            .output()
            .unwrap();
        let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
            .arg("rbs-dump")
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&ours.stdout),
            String::from_utf8_lossy(&gem.stdout),
            "{}",
            file.display()
        );
    }
}

/// A library that does not parse, or whose classes' ancestors fail, makes each Ruby file of
/// the target report `Ruby::LibraryRBSError` where Steep's signature status says so, and
/// leaves the target on the core alone where the project's signature files load after it.
#[test]
fn library_rbs_errors() {
    if let Some(n) = compat("library_rbs_error") {
        assert!(n >= 12, "Steep reports {n} diagnostics");
    }
}
