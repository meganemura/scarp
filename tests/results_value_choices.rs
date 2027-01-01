//! `--results --exact-joins` marks a result `chosen_by_untyped` where the value the body ends with
//! may come from a call that an untyped argument chose the overload of, and not where such a call
//! stands on a line whose value nobody takes. A condition of such a line counts where its type says
//! which way it goes: the checker leaves the other way out.
use std::process::Command;

/// Each method's body, and whether its result is marked.
const CASES: [(&str, &str, bool); 37] = [
    ("index", "if (Array(x[:a]) - %w[k]).any?; raise; else; x[:b]; end", false),
    ("saved_index", "v = Array(x[:a]); v", true),
    ("index_arg", "Array(x[Array(x)]); x", true),
    ("index_write", "x[:a] = Array(x); x", true),
    ("index_block", "Array(x).each { x[:a] }; x", true),
    ("index_after", "x = Array(x); Array(x[:a]); x", true),
    ("index_end", "Array(x[:a])", true),
    ("mutate_index", "Array(x[:a]) << picked(x); x[:a].first", true),
    ("mutate_arg", "Array(x[:a]).push(picked(x)); x[:a]", true),
    ("mutate_before", "Array(x[:a]).clear.any?; x[:a]", true),
    ("mutate_block", "Array(x[:a]).any? { |v| x[:a] = v }; x[:b]", true),
    ("plain_index", "if Array(x[:a]).any?; raise; else; x[:b]; end", false),
    ("index_dynamic", "if (Array(x[:a]) - picked(x)).any?; raise; else; x; end", true),
    ("index_filter", "if (Array(x[:a]) - [picked(x)]).any?; raise; else; x; end", true),
    ("index_arg_pred", "if Array(x[:a]).any?(picked(x)); raise; else; x; end", true),
    ("last", "Array(x)", true),
    ("dropped", "Array(x); 1", false),
    ("asked", "Array(x).any? ? 1 : 2", false),
    ("told", "Array(x).nil? ? 1 : 2", true),
    ("either", "Array(x).any? || c ? 1 : 2", false),
    ("negated", "!Array(x).nil? ? 1 : 2", true),
    ("tested", "picked(x) ? 1 : \"s\"", true),
    ("armed", "c ? Array(x) : 2", true),
    ("left", "return 1 if picked(x); \"s\"", true),
    ("stopped", "raise \"s\" if Array(x).any?; 1", false),
    ("looped", "while picked(x); return 1; end; \"s\"", true),
    ("passed", "[1].each { return 1 if picked(x) }; \"s\"", true),
    ("counted", "[1].each { |i| i.to_s; Array(x) }; \"s\"", false),
    ("saved", "begin; 1; rescue; Array(x); 2; end", false),
    ("ensured", "begin; 1; ensure; Array(x); end", false),
    ("read", "[Array(x).size, 1]", true),
    ("kept", "v = Array(x); v", true),
    ("copied", "v = Array(x); w = [v]; w.size", true),
    ("yielded", "v = nil; Array(x).each { |y| v = y }; v", true),
    ("grown", "v = [1]; Array(x).each { |y| v << y }; v", true),
    ("aside", "v = Array(x); w = 1; w", false),
    ("branched", "v = 1; (v = picked(x)) if c; v", true),
];

#[test]
fn a_dropped_value_marks_no_result() {
    let dir = std::env::temp_dir().join(format!("scarp-value-choices-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  check \"p.rb\"\n  signature \"p.rbs\"\nend\n",
    )
    .unwrap();
    let defs: String = CASES
        .iter()
        .map(|(name, body, _)| format!("  def m_{name}(c, x)\n    {body}\n  end\n"))
        .collect();
    let sigs: String = CASES
        .iter()
        .map(|(name, ..)| format!("  def m_{name}: (bool, untyped) -> untyped\n"))
        .collect();
    std::fs::write(
        dir.join("p.rb"),
        format!("class P\n  def picked(one) = one && 1\n{defs}end\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("p.rbs"),
        format!("class P\n  def picked: (nil) -> nil | (untyped) -> Integer\n{sigs}end\n"),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["check", "--format=json", "--results", "--exact-joins"])
        .current_dir(&dir)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    if String::from_utf8_lossy(&out.stderr).contains("is not installed") {
        eprintln!("skipped: {}", String::from_utf8_lossy(&out.stderr));
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let got: Vec<(&str, bool)> = CASES
        .iter()
        .map(|(name, ..)| {
            let row = text
                .split("{\"start\":")
                .find(|s| {
                    s.contains(&format!("\"method_name\":\"m_{name}\""))
                        && s.contains("\"body_type\"")
                })
                .unwrap_or_else(|| panic!("no result for {name} in {text}"));
            (
                *name,
                row.split("\"returns\"")
                    .next()
                    .unwrap()
                    .contains("chosen_by_untyped"),
            )
        })
        .collect();
    let expected: Vec<(&str, bool)> = CASES.iter().map(|(name, _, mark)| (*name, *mark)).collect();
    assert_eq!(expected, got);
}
