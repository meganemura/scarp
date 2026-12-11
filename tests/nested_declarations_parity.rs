//! An environment entry keeps a class declaration with its nested declarations among its
//! members, as the rbs gem keeps it, and every reader passes over them as `each_member` does.
//! `test/fixtures/nested_declarations/` declares `Shelf` twice: once with only a nested class,
//! once with two methods. Steep checks that a class defines every method its signature
//! declares only when exactly one declaration has members, which holds here, so it reports
//! the method the Ruby class leaves out. This runs both tools on a copy of the fixture and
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
        .arg("--severity-level=hint")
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
fn a_nested_declaration_is_not_a_member() {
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
        std::env::temp_dir().join(format!("scarp-nested-decls-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/test/fixtures/nested_declarations"
        )),
        &dir,
    );
    let steep = expectations(&["bundle", "exec", "steep"], &dir, "steep");
    let ours = expectations(&[env!("CARGO_BIN_EXE_scarp")], &dir, "scarp");
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(
        steep.contains("MethodDefinitionMissing"),
        "Steep reports no missing method definition"
    );
    assert_eq!(steep, ours);
}
