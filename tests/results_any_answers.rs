//! `--any-answers`: a call that every value answers alike has a type on an untyped value too.
use std::process::Command;

/// What the test says of the methods. `size` is not named, so it stays untyped.
const ANSWERS: &str = "!:0:not,nil?:0:nil,is_a?:1:class,equal?:1:bool,==:1:bool?,to_s:0:string";

/// Each method with its body and the type the body has with the flag. Without it, `narrowed` is the
/// one that has a type.
const CASES: [(&str, &str, &str); 12] = [
    ("denied", "!x", "<% Steep::AST::Types::Logic::Not %>"),
    (
        "absent",
        "x.nil?",
        "<% Steep::AST::Types::Logic::ReceiverIsNil %>",
    ),
    ("same", "x.equal?(y)", "bool"),
    ("equal", "x == y", "(bool | nil)"),
    ("text", "x.to_s", "::String"),
    ("listed", "[x.to_s].first", "::String"),
    ("narrowed", "x.is_a?(String) ? x : \"\"", "::String"),
    ("other", "x.size", "untyped"),
    ("safe", "x&.nil?", "untyped"),
    ("counted", "x.to_s(2)", "untyped"),
    ("blocked", "x.to_s { 1 }", "untyped"),
    ("splatted", "x.equal?(*y)", "untyped"),
];

#[test]
fn a_named_method_has_its_type_on_an_untyped_value() {
    let dir = std::env::temp_dir().join(format!("scarp-answers-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  check \"p.rb\"\n  signature \"p.rbs\"\nend\n",
    )
    .unwrap();
    let defs: String = CASES
        .iter()
        .map(|(name, body, _)| format!("  def {name}(x, y)\n    {body}\n  end\n"))
        .collect();
    let sigs: String = CASES
        .iter()
        .map(|(name, ..)| format!("  def {name}: (untyped, untyped) -> untyped\n"))
        .collect();
    std::fs::write(dir.join("p.rb"), format!("class P\n{defs}end\n")).unwrap();
    std::fs::write(dir.join("p.rbs"), format!("class P\n{sigs}end\n")).unwrap();
    for named in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_scarp"));
        cmd.args(["check", "--format=json", "--results", "--exact-joins"]);
        if named {
            cmd.arg(format!("--any-answers={ANSWERS}"));
        }
        let out = cmd.current_dir(&dir).output().unwrap();
        if String::from_utf8_lossy(&out.stderr).contains("is not installed") {
            eprintln!("skipped: {}", String::from_utf8_lossy(&out.stderr));
            break;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        for (name, _, given) in CASES {
            let row = text
                .split("{\"start\":")
                .find(|s| {
                    s.contains(&format!("\"method_name\":\"{name}\""))
                        && s.contains("\"body_type\"")
                })
                .unwrap_or_else(|| panic!("no result for {name} in {text}"));
            let got = row.split("\"body_type\":\"").nth(1).unwrap();
            let expected = match (name, named) {
                (_, true) | ("narrowed", _) => given,
                _ => "untyped",
            };
            assert_eq!(
                expected,
                got.split('"').next().unwrap(),
                "{name}, named: {named}"
            );
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_kind_that_is_not_known_is_refused() {
    let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["check", "--any-answers=nil?:0:maybe"])
        .output()
        .unwrap();
    assert_eq!(Some(2), out.status.code());
}
