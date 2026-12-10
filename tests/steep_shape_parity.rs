//! Steep's interface builder, ported, must build the shapes Steep 2.1.0
//! builds: for every class, module, and interface of core and of
//! `test/steep_types/subtyping.rbs`, and for the types of
//! `test/steep_types/shapes.txt` (unions, intersections, tuples, records,
//! procs, literals, aliases, `self` types, bounded variables), the same
//! methods in the same order, with the same privacy and the same overloads.
//! This runs Steep through test/support/steep_shapes.rb and compares, type
//! by type.

use std::process::Command;

fn rbs_gem_dir() -> Option<String> {
    let out = Command::new("bundle")
        .args([
            "exec",
            "ruby",
            "-e",
            "require 'steep'; print Gem.loaded_specs.fetch('rbs').full_gem_path",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap())
}

/// Splits the output into `(header, body)` sections, one per type.
fn sections(s: &str) -> Vec<(String, String)> {
    s.split("\n== ")
        .map(|c| c.strip_prefix("== ").unwrap_or(c))
        .filter(|c| !c.is_empty())
        .map(|c| {
            let (h, b) = c.split_once('\n').unwrap_or((c, ""));
            (h.to_string(), b.to_string())
        })
        .collect()
}

#[test]
fn shapes_are_built_as_steep_builds_them() {
    let Some(rbs_dir) = rbs_gem_dir() else {
        eprintln!("skipped: Steep is not installed (run `bundle install`)");
        return;
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("test/steep_types");
    let (signature, cases) = (dir.join("subtyping.rbs"), dir.join("shapes.txt"));
    let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .arg("steep-shapes")
        .args(["--rbs-dir", &rbs_dir])
        .arg("--sig")
        .arg(&signature)
        .arg("--cases")
        .arg(&cases)
        .output()
        .unwrap();
    assert!(
        ours.status.success(),
        "{}",
        String::from_utf8_lossy(&ours.stderr)
    );
    let steep = Command::new("bundle")
        .args(["exec", "ruby", "test/support/steep_shapes.rb", "--sig"])
        .arg(&signature)
        .arg("--cases")
        .arg(&cases)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        steep.status.success(),
        "{}",
        String::from_utf8_lossy(&steep.stderr)
    );
    let ours = sections(&String::from_utf8(ours.stdout).unwrap());
    let steep = sections(&String::from_utf8(steep.stdout).unwrap());
    let headers = |v: &[(String, String)]| v.iter().map(|(h, _)| h.clone()).collect::<Vec<_>>();
    assert_eq!(headers(&ours), headers(&steep), "the corpora differ");
    let mut differ = 0;
    for ((h, a), (_, b)) in ours.iter().zip(&steep) {
        if a != b {
            differ += 1;
            if differ <= 10 {
                eprintln!("== {h}\n-- scarp\n{a}-- steep\n{b}");
            }
        }
    }
    eprintln!(
        "shapes: {} of {} types agree",
        ours.len() - differ,
        ours.len()
    );
    assert_eq!(differ, 0);
}
