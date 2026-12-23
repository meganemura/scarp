//! The official crate, with scarp's fill-ins, must read every signature the
//! rbs gem ships into the same tree the gem builds. This runs the gem.

use std::process::Command;

fn rbs_gem_dir() -> Option<String> {
    let out = Command::new("bundle")
        .args([
            "exec",
            "ruby",
            "-e",
            "print Gem.loaded_specs.fetch('rbs').full_gem_path",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap())
}

fn rbs_files(dirs: &[String]) -> Vec<String> {
    let mut v = Vec::new();
    let mut stack: Vec<_> = dirs.iter().map(std::path::PathBuf::from).collect();
    while let Some(p) = stack.pop() {
        for e in std::fs::read_dir(&p).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "rbs") {
                v.push(path.to_string_lossy().into_owned());
            }
        }
    }
    v.sort();
    v
}

#[test]
fn core_and_stdlib_match_the_gem() {
    let Some(dir) = rbs_gem_dir() else {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    };
    let files = rbs_files(&[format!("{dir}/core"), format!("{dir}/stdlib")]);
    assert!(files.len() > 200, "found {} files", files.len());
    compare(&files);
}

/// The syntax the crate's parser reads in another way than the gem, or refuses with another
/// error.
#[test]
fn the_syntax_fixtures_match_the_gem() {
    if rbs_gem_dir().is_none() {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    }
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/test/fixtures/rbs-syntax");
    compare(&rbs_files(&[dir.to_string()]));
}

fn compare(files: &[String]) {
    let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .arg("rbs-dump")
        .args(files)
        .output()
        .unwrap();
    let gem = Command::new("bundle")
        .args(["exec", "ruby", "test/support/rbs_dump.rb"])
        .args(files)
        .env("LANG", "C.UTF-8")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let ours = String::from_utf8(ours.stdout).unwrap();
    let gem = String::from_utf8(gem.stdout).unwrap();
    let split = |s: &str| -> Vec<(String, String)> {
        s.split("== ")
            .filter(|c| !c.is_empty())
            .map(|c| {
                let (h, b) = c.split_once('\n').unwrap_or((c, ""));
                (h.to_string(), b.to_string())
            })
            .collect()
    };
    let (o, g) = (split(&ours), split(&gem));
    assert_eq!(o.len(), g.len());
    let differ: Vec<&String> = o
        .iter()
        .zip(&g)
        .filter(|(a, b)| a != b)
        .map(|(a, _)| &a.0)
        .collect();
    assert!(
        differ.is_empty(),
        "{} of {} files differ: {:?}",
        differ.len(),
        o.len(),
        differ
    );
}
