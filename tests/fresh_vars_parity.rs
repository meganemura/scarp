//! `scarp check` must number fresh type variables (`U(3)`) as `steep check` prints them.
//! Steep numbers them with one counter per type check worker process and hands the files out in
//! turn, two to a worker, and then one to each worker that answers. So the names depend on the
//! number of workers, and with more than two files to a worker on the time each file took,
//! where two runs of Steep differ. This runs both tools on `test/fixtures/fresh_vars/`, copied
//! to a new directory, with one worker and with `--jobs` counts that leave no more than two
//! files to a worker, and compares the saved expectations byte for byte. It runs Steep, so it
//! skips where `bundle exec steep` is not
//! available. It also holds the split of signature files among the workers.

use std::path::{Path, PathBuf};
use std::process::Command;

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// The expectations `command` saves in `dir`, with `jobs` as its `--jobs` option.
fn expectations(command: &[&str], dir: &Path, jobs: Option<usize>, name: &str) -> String {
    let out_path = dir.join(format!("{name}.yml"));
    let mut cmd = Command::new(command[0]);
    cmd.args(&command[1..])
        .arg("check")
        .arg(format!("--save-expectations={}", out_path.display()))
        .env(
            "BUNDLE_GEMFILE",
            concat!(env!("CARGO_MANIFEST_DIR"), "/Gemfile"),
        )
        // `CI` caps Steep's default worker count at 2; both tools read it, but the test is
        // about the count each picks without it.
        .env_remove("CI")
        .current_dir(dir);
    if let Some(n) = jobs {
        cmd.arg(format!("--jobs={n}"));
    }
    let out = cmd.output().unwrap();
    let text = std::fs::read_to_string(&out_path).unwrap_or_else(|_| {
        panic!(
            "{command:?} saved nothing: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    });
    std::fs::remove_file(&out_path).unwrap();
    text
}

#[test]
fn fresh_variables_are_numbered_per_steep_worker() {
    let steep_available = Command::new("bundle")
        .args(["exec", "steep", "version"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|o| o.status.success());
    if !steep_available {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let dir: PathBuf =
        std::env::temp_dir().join(format!("scarp-fresh-vars-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/test/fixtures/fresh_vars"
        )),
        &dir,
    );
    let scarp = env!("CARGO_BIN_EXE_scarp");
    let mut steep_by_jobs: Vec<(Option<usize>, String)> = Vec::new();
    for jobs in [Some(1), Some(4), Some(5)] {
        let steep = expectations(&["bundle", "exec", "steep"], &dir, jobs, "steep");
        let ours = expectations(&[scarp], &dir, jobs, "scarp");
        assert!(
            steep.contains("U("),
            "Steep prints no fresh variable with --jobs={jobs:?}"
        );
        assert_eq!(steep, ours, "--jobs={jobs:?}");
        steep_by_jobs.push((jobs, steep));
    }
    std::fs::remove_dir_all(&dir).unwrap();
    // With one worker every file shares one counter; with more, the counter restarts in each
    // worker. A fixture whose names did not move would test nothing.
    let one = &steep_by_jobs[0].1;
    for (jobs, text) in &steep_by_jobs[1..3] {
        assert_ne!(text, one, "--jobs={jobs:?} numbers as one worker does");
    }
}

/// Each worker loads every target, and the signature files are split among the workers: a
/// file's diagnostics come from the worker it was given to, whatever the others found. On
/// `test/fixtures/split_signatures/`, whose files each name a namespace no file declares,
/// every `--jobs` count must report every file.
#[test]
fn signature_diagnostics_come_from_the_worker_given_the_file() {
    let steep_available = Command::new("bundle")
        .args(["exec", "steep", "version"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|o| o.status.success());
    if !steep_available {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let dir: PathBuf =
        std::env::temp_dir().join(format!("scarp-split-signatures-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/test/fixtures/split_signatures"
        )),
        &dir,
    );
    let scarp = env!("CARGO_BIN_EXE_scarp");
    for jobs in [Some(1), Some(2), Some(3), Some(4), None] {
        let steep = expectations(&["bundle", "exec", "steep"], &dir, jobs, "steep");
        let ours = expectations(&[scarp], &dir, jobs, "scarp");
        assert_eq!(
            steep.matches("RBS::UnknownTypeName").count(),
            8,
            "Steep with --jobs={jobs:?}"
        );
        assert_eq!(steep, ours, "--jobs={jobs:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A class whose `initialize` names a type parameter of the class gets a typed `new` that
/// renames it with the rbs gem's fresh names (`T@1`), numbered in the order each worker
/// builds such classes. The workers share the definitions they build, so a definition that
/// holds a fresh name must stay with the worker that built it. On
/// `test/fixtures/fresh_new_names/`, whose files ask for the classes in different orders,
/// every `--jobs` count must name them as Steep does.
#[test]
fn fresh_signature_names_are_numbered_per_steep_worker() {
    let steep_available = Command::new("bundle")
        .args(["exec", "steep", "version"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|o| o.status.success());
    if !steep_available {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let dir: PathBuf =
        std::env::temp_dir().join(format!("scarp-fresh-new-names-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/test/fixtures/fresh_new_names"
        )),
        &dir,
    );
    let scarp = env!("CARGO_BIN_EXE_scarp");
    for jobs in [Some(1), Some(3), Some(4)] {
        let steep = expectations(&["bundle", "exec", "steep"], &dir, jobs, "steep");
        let ours = expectations(&[scarp], &dir, jobs, "scarp");
        assert!(
            steep.contains("T@"),
            "Steep prints no fresh name with --jobs={jobs:?}"
        );
        assert_eq!(steep, ours, "--jobs={jobs:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
