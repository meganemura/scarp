//! Steep's subtyping check, ported, must answer as Steep 2.1.0 answers on
//! the relations of `test/steep_types/subtyping.txt` over the classes of
//! `subtyping.rbs`: the result, its failure path, its error, and the
//! constraints it leaves. scarp reads the signature through the stand-in
//! `Declared` hierarchy; Steep through the rbs gem. This runs Steep.

use std::process::Command;

fn bundle_available() -> bool {
    Command::new("bundle")
        .args(["exec", "ruby", "-e", "require 'steep'"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn relations_check_as_steep_checks_them() {
    if !bundle_available() {
        eprintln!("skipped: Steep is not installed (run `bundle install`)");
        return;
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("test/steep_types");
    let (signature, cases) = (dir.join("subtyping.rbs"), dir.join("subtyping.txt"));
    let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .arg("steep-subtyping")
        .args([&signature, &cases])
        .output()
        .unwrap();
    assert!(
        ours.status.success(),
        "{}",
        String::from_utf8_lossy(&ours.stderr)
    );
    let steep = Command::new("bundle")
        .args(["exec", "ruby", "test/support/steep_subtyping.rb"])
        .args([&signature, &cases])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        steep.status.success(),
        "{}",
        String::from_utf8_lossy(&steep.stderr)
    );
    let ours = String::from_utf8(ours.stdout).unwrap();
    let steep = String::from_utf8(steep.stdout).unwrap();
    let case_lines: Vec<String> = std::fs::read_to_string(&cases)
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    let (o, s): (Vec<&str>, Vec<&str>) = (ours.lines().collect(), steep.lines().collect());
    assert_eq!(o.len(), s.len(), "line counts differ");
    let mut differ = 0;
    for ((case, a), b) in case_lines.iter().zip(&o).zip(&s) {
        if a != b {
            differ += 1;
            eprintln!("{case}\n  scarp: {a}\n  steep: {b}");
        }
    }
    eprintln!(
        "subtyping: {} of {} relations agree",
        o.len() - differ,
        o.len()
    );
    assert_eq!(differ, 0);
}
