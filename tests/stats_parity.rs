//! `scarp stats` must print what `steep stats --format=csv` prints: the typed, untyped, and
//! erroneous calls of each Ruby file, in the order Steep's workers report them. This runs both
//! with two workers, so the assignment of files to workers is compared too, on each of Steep's
//! smoke projects (`tmp/steep/smoke/*/`) and on `test/fixtures/json_output`, which has a file
//! with a syntax error (an `error` row) and an untyped call chain.

use std::path::{Path, PathBuf};
use std::process::Command;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn gemfile() -> PathBuf {
    Path::new(ROOT).join("Gemfile")
}

fn bundle_available() -> bool {
    Command::new("bundle")
        .args(["exec", "steep", "version"])
        .env("BUNDLE_GEMFILE", gemfile())
        .current_dir(ROOT)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn stats_print_as_steep_stats() {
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
    }
    projects.push(Path::new(ROOT).join("test/fixtures/json_output"));
    let (mut rows, mut matched) = (0, 0);
    let mut differences = Vec::new();
    for project in &projects {
        let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
            .args(["stats", "--format=csv", "--jobs=2"])
            .env("BUNDLE_GEMFILE", gemfile())
            .current_dir(project)
            .output()
            .unwrap();
        assert_eq!(
            ours.status.code(),
            Some(0),
            "{}: {}",
            project.display(),
            String::from_utf8_lossy(&ours.stderr)
        );
        let steep = Command::new("bundle")
            .args(["exec", "steep", "stats", "--format=csv", "--jobs=2"])
            .env("BUNDLE_GEMFILE", gemfile())
            .env("LANG", "C.UTF-8")
            .current_dir(project)
            .output()
            .unwrap();
        assert!(
            steep.status.success(),
            "{}: {}",
            project.display(),
            String::from_utf8_lossy(&steep.stderr)
        );
        let ours = String::from_utf8(ours.stdout).unwrap();
        let theirs = String::from_utf8(steep.stdout).unwrap();
        let (ours, theirs): (Vec<&str>, Vec<&str>) =
            (ours.lines().collect(), theirs.lines().collect());
        rows += theirs.len();
        matched += theirs.iter().zip(&ours).filter(|(a, b)| a == b).count();
        if ours != theirs {
            differences.push(format!(
                "{}:\nsteep:\n{}\nscarp:\n{}",
                project.display(),
                theirs.join("\n"),
                ours.join("\n")
            ));
        }
    }
    eprintln!("rows {matched}/{rows} in {} projects", projects.len());
    assert!(differences.is_empty(), "{}", differences.join("\n\n"));
}
