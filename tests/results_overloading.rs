//! `scarp check --format=json --results --whole-overloads` marks a result `chosen_by_untyped` when an untyped
//! argument reaches a method whose overloads return different types. A member that ends in
//! `| ...`, as bigdecimal adds `Float#+`, keeps the overloads written before it, so the call
//! reaches those too: this runs the binary on a project where such an addition is the overload
//! the checker picks, and expects the result marked with the flag and left as Scarp 0.2.0 left it
//! without. Without an rbs gem scarp reads, it skips.

use std::path::PathBuf;
use std::process::Command;

/// The result of `deadline`, or None where the rbs gem scarp reads is missing.
fn deadline(flags: &[&str]) -> Option<String> {
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "scarp-overloading-{}-{}",
        std::process::id(),
        flags.len()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::create_dir_all(dir.join("sig")).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  check \"app\"\n  signature \"sig\"\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("sig/timer.rbs"),
        "class Span\nend\n\nclass Float\n  def +: (Span) -> Span\n       | ...\nend\n\nclass Timer\n  LIMIT: untyped\n  def now: () -> ::Float\n  def deadline: () -> untyped\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("app/timer.rb"),
        "class Timer\n  LIMIT = Object.new\n\n  def now = 1.0\n\n  def deadline\n    now + LIMIT\n  end\nend\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["check", "--format=json", "--results"])
        .args(flags)
        .current_dir(&dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    // Without the rbs gem scarp reads, there is nothing to check: it says so and stops.
    if String::from_utf8_lossy(&out.stderr).contains("is not installed") {
        eprintln!("skipped: {}", String::from_utf8_lossy(&out.stderr));
        return None;
    }
    let document = String::from_utf8_lossy(&out.stdout);
    let deadline = document
        .split("{\"start\":")
        .find(|item| {
            item.contains("\"method_name\":\"deadline\"") && item.contains("\"body_type\"")
        })
        .unwrap_or_else(|| panic!("no result for deadline in {document}"));
    Some(deadline.to_string())
}

#[test]
fn an_untyped_argument_reaches_the_overloads_an_addition_keeps() {
    let Some(with) = deadline(&["--whole-overloads"]) else {
        return;
    };
    assert!(with.contains("\"chosen_by_untyped\":true"), "{with}");
    // Without the flag Scarp reads the member as 0.2.0 did: by the added overload alone.
    let Some(without) = deadline(&[]) else {
        return;
    };
    assert!(!without.contains("chosen_by_untyped"), "{without}");
}
