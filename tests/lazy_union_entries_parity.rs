//! `scarp check` must join the overloads of a union's method only when the method is read, as
//! Steep's `Interface::Builder#union_shape` does with its lazy entries. Joining draws fresh type
//! variables, so a union whose every common method was joined up front numbers the variables
//! of later diagnostics differently (`U(15)` where Steep prints `U(1)`). This runs both tools
//! on `test/fixtures/lazy_union_entries/`, copied to a new directory, with one worker, and
//! compares the saved expectations byte for byte. It runs Steep, so it skips where
//! `bundle exec steep` is not available.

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

fn expectations(command: &[&str], dir: &Path, name: &str) -> String {
    let out_path = dir.join(format!("{name}.yml"));
    let out = Command::new(command[0])
        .args(&command[1..])
        .arg("check")
        .arg("--jobs=1")
        .arg(format!("--save-expectations={}", out_path.display()))
        .env(
            "BUNDLE_GEMFILE",
            concat!(env!("CARGO_MANIFEST_DIR"), "/Gemfile"),
        )
        .current_dir(dir)
        .output()
        .unwrap();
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
fn a_union_joins_only_the_methods_it_is_asked_for() {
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
        std::env::temp_dir().join(format!("scarp-lazy-union-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/test/fixtures/lazy_union_entries"
        )),
        &dir,
    );
    let steep = expectations(&["bundle", "exec", "steep"], &dir, "steep");
    let ours = expectations(&[env!("CARGO_BIN_EXE_scarp")], &dir, "scarp");
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(steep.contains("U("), "Steep prints no fresh variable");
    assert_eq!(steep, ours);
}
