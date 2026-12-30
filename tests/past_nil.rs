//! `--past-nil`: a call that nil alone lacks stays refused and has the type of the other classes.
use std::path::Path;
use std::process::Command;

/// Each method with its body, the type its body has as Steep reads it, the type with the flag, and
/// how many lines the check gives for it without the flag and with it.
const CASES: [(&str, &str, &str, &str, usize, usize); 12] = [
    ("one", "s.upcase", "untyped", "::String", 1, 1),
    ("chain", "s.upcase.size + 1", "untyped", "::Integer", 1, 1),
    (
        "safe",
        "s&.upcase",
        "(::String | nil)",
        "(::String | nil)",
        0,
        0,
    ),
    ("both", "s.hash", "::Integer", "::Integer", 0, 0),
    // The size of neither class is a String, so both types stay.
    ("two", "m.succ", "untyped", "(::Integer | ::String)", 1, 1),
    // An Integer lacks it too, so more than the nil is wrong.
    ("lacks", "m.upcase", "untyped", "untyped", 1, 1),
    ("never", "s.upcsae", "untyped", "untyped", 1, 1),
    (
        "block",
        "l.map { |x| x + 1 }",
        "untyped",
        "::Array[::Integer]",
        1,
        1,
    ),
    (
        "inside",
        "l.map { |x| x.upcase }",
        "untyped",
        "::Array[untyped]",
        1,
        2,
    ),
    (
        "passed",
        "l.map(&:to_s)",
        "untyped",
        "::Array[::String]",
        1,
        1,
    ),
    ("argument", "s.center(\"9\")", "untyped", "::String", 1, 2),
    ("behind", "s.upcase.upcsae", "untyped", "untyped", 1, 2),
];

fn check(dir: &Path, flag: bool, json: bool) -> Option<String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_scarp"));
    cmd.arg("check");
    if json {
        cmd.args(["--format=json", "--results"]);
    }
    if flag {
        cmd.arg("--past-nil");
    }
    let out = cmd.current_dir(dir).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("is not installed") {
        eprintln!("skipped: {err}");
        return None;
    }
    Some(String::from_utf8(out.stdout).unwrap())
}

#[test]
fn a_call_that_nil_alone_lacks_has_the_type_of_the_other_classes() {
    let dir = std::env::temp_dir().join(format!("scarp-past-nil-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  check \"p.rb\"\n  signature \"p.rbs\"\nend\n",
    )
    .unwrap();
    // One method on each line, so a diagnostic names its case by its line.
    let defs: String = CASES
        .iter()
        .map(|(name, body, ..)| format!("  def {name}(s, m, l) = {body}\n"))
        .collect();
    let sigs: String = CASES
        .iter()
        .map(|(name, ..)| {
            format!("  def {name}: (::String?, (::Integer | ::String)?, ::Array[::Integer]?) -> untyped\n")
        })
        .collect();
    std::fs::write(dir.join("p.rb"), format!("class P\n{defs}end\n")).unwrap();
    std::fs::write(dir.join("p.rbs"), format!("class P\n{sigs}end\n")).unwrap();
    for flag in [false, true] {
        let Some(results) = check(&dir, flag, true) else {
            break;
        };
        let lines = check(&dir, flag, false).unwrap();
        for (at, (name, body, steep, past, few, many)) in CASES.iter().enumerate() {
            let row = results
                .split("{\"start\":")
                .find(|s| {
                    s.contains(&format!("\"method_name\":\"{name}\""))
                        && s.contains("\"body_type\"")
                })
                .unwrap_or_else(|| panic!("no result for {name} in {results}"));
            let ty = row.split("\"body_type\":\"").nth(1).unwrap();
            let told = if flag { past } else { steep };
            assert_eq!(ty.split('"').next(), Some(*told), "{name}: {body}, {flag}");
            let place = format!("p.rb:{}:", at + 2);
            let found = lines
                .lines()
                .filter(|line| line.starts_with(&place))
                .count();
            let expected = if flag { *many } else { *few };
            assert_eq!(found, expected, "{name}: {body}, {flag}\n{lines}");
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
