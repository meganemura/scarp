//! scarp's Ruby diagnostics must read as Steep's: the code, the message with its subtyping
//! detail lines, and the range taken from the node. Each case of
//! `test/steep_diagnostics/cases.txt` builds one diagnostic on a node of a small snippet, with
//! Steep's classes (`test/support/steep_diagnostics.rb`) and with scarp's; this runs Steep and
//! compares the two lines.

use std::process::Command;

fn bundle_available() -> bool {
    Command::new("bundle")
        .args(["exec", "ruby", "-e", "require 'steep'"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn diagnostics_read_as_steeps() {
    if !bundle_available() {
        eprintln!("skipped: Steep is not installed (run `bundle install`)");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    // Its own copy of the fixture: it declares the core classes it needs by hand,
    // because the stand-in hierarchy the cases run on loads no core.
    let signature = root.join("test/steep_diagnostics/builtin.rbs");
    let cases = root.join("test/steep_diagnostics/cases.txt");
    let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .arg("steep-diagnostics")
        .args([&signature, &cases])
        .output()
        .unwrap();
    assert!(
        ours.status.success(),
        "{}",
        String::from_utf8_lossy(&ours.stderr)
    );
    let steep = Command::new("bundle")
        .args(["exec", "ruby", "test/support/steep_diagnostics.rb"])
        .args([&signature, &cases])
        .current_dir(root)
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
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect();
    let (o, s): (Vec<&str>, Vec<&str>) = (ours.lines().collect(), steep.lines().collect());
    assert_eq!(o.len(), s.len(), "line counts differ");
    assert_eq!(o.len(), case_lines.len(), "a case printed no line");
    let mut differ = 0;
    for ((case, a), b) in case_lines.iter().zip(&o).zip(&s) {
        if a != b {
            differ += 1;
            eprintln!("{case}\n  scarp: {a}\n  steep: {b}");
        }
    }
    let codes: std::collections::BTreeSet<&str> = case_lines
        .iter()
        .filter_map(|l| l.split('\t').next())
        .collect();
    eprintln!(
        "diagnostics: {} of {} cases agree, {} codes",
        o.len() - differ,
        o.len(),
        codes.len()
    );
    assert_eq!(differ, 0);
}
