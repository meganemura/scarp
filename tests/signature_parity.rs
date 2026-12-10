//! `scarp check` must report the signature diagnostics Steep reports on the projects in
//! `test/fixtures/signature/`: the same file, range, severity, code, and message. This runs
//! Steep, so it skips where `bundle exec steep` is not available.

use std::process::Command;

fn fixtures() -> Vec<String> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/test/fixtures/signature");
    let mut dirs: Vec<String> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path().to_string_lossy().into_owned())
        .collect();
    dirs.sort();
    dirs
}

/// The diagnostics `tool` saves on every fixture, one sorted line each.
fn expectations(tool: &str, dirs: &[String]) -> Option<Vec<String>> {
    let out = Command::new("bundle")
        .args([
            "exec",
            "ruby",
            "test/support/signature_expectations.rb",
            tool,
        ])
        .args(dirs)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    assert!(
        out.status.success(),
        "{tool}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect(),
    )
}

#[test]
fn signature_diagnostics_match_steep() {
    let steep_available = Command::new("bundle")
        .args(["exec", "steep", "version"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|o| o.status.success());
    if !steep_available {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let dirs = fixtures();
    let steep = expectations("steep", &dirs).unwrap();
    let ours = expectations(env!("CARGO_BIN_EXE_scarp"), &dirs).unwrap();
    // Every fixture is there to provoke at least one diagnostic; a fixture Steep is silent on
    // tests nothing.
    for dir in &dirs {
        let name = dir.rsplit('/').next().unwrap();
        assert!(
            steep.iter().any(|l| l.starts_with(&format!("{name}\t"))),
            "Steep reports nothing on {name}"
        );
    }
    let missing: Vec<&String> = steep.iter().filter(|l| !ours.contains(l)).collect();
    let extra: Vec<&String> = ours.iter().filter(|l| !steep.contains(l)).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "missing:\n{}\nextra:\n{}",
        missing
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        extra
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}
