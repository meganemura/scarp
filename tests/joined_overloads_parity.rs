//! A call on a union takes the first combination of its members' overloads that types. Steep
//! joins all of them first, `k^n` for `n` members with `k` overloads; scarp joins them one at a
//! time where they are many. The answer must be the same: this runs both tools on
//! `test/fixtures/joined_overloads/` and compares the saved expectations byte for byte. It runs
//! Steep, so it skips where `bundle exec steep` is not available.
//!
//! The second test has sixteen members, which Steep cannot check: it ends for lack of memory.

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

fn steep_available() -> bool {
    let available = Command::new("bundle")
        .args(["exec", "steep", "version"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|o| o.status.success());
    if !available {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
    }
    available
}

fn project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("scarp-{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/test/fixtures/joined_overloads"
        )),
        &dir,
    );
    dir
}

#[test]
fn a_union_with_many_combinations_answers_as_steep_does() {
    if !steep_available() {
        return;
    }
    let dir = project("joined-overloads");
    let steep = expectations(&["bundle", "exec", "steep"], &dir, "steep");
    let ours = expectations(&[env!("CARGO_BIN_EXE_scarp")], &dir, "scarp");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(steep, ours);
}

#[test]
fn a_union_of_sixteen_members_is_checked() {
    if !steep_available() {
        return;
    }
    let dir = project("sixteen-members");
    let members: Vec<usize> = (1..=16).collect();
    let one = std::fs::read_to_string(dir.join("sig/a.rbs")).unwrap();
    let one = &one[..one.find("class M2").unwrap()];
    let signatures: String = members
        .iter()
        .map(|i| {
            one.replace("M1", &format!("M{i}"))
                .replace("R1", &format!("R{i}"))
                .replace("name1", &format!("name{i}"))
        })
        .collect();
    std::fs::write(dir.join("sig/a.rbs"), signatures).unwrap();
    let models: Vec<String> = members.iter().map(|i| format!("M{i}")).collect();
    let code = format!(
        "sql = \"id = 1\"\n[{}].each do |model|\n  model.all.where(id: 1).z\n  \
         model.all.where(\"id = ?\", 3).z\n  model.all.where(sql).z\nend\n",
        models.join(", ")
    );
    std::fs::write(dir.join("lib/a.rb"), code).unwrap();
    let ours = expectations(&[env!("CARGO_BIN_EXE_scarp")], &dir, "scarp");
    std::fs::remove_dir_all(&dir).unwrap();
    let relations: Vec<String> = members.iter().map(|i| format!("::R{i}")).collect();
    let refused = format!(
        "Type `({})` does not have method `z`",
        relations.join(" | ")
    );
    assert_eq!(ours.matches(&refused).count(), 3, "{ours}");
    assert_eq!(ours.matches("code:").count(), 3, "{ours}");
}
