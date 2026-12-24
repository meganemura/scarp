//! `--untyped-answers`: a call by a listed name on an untyped value has the type the name is given.
use std::process::Command;

const FLAG: &str = "--untyped-answers=present?:bool,==:bool?,to_s:String,to_i:Integer,any?:bool,empty?:bool?,parcel:::Post::Box,is_a?:bool";

/// Each method with the type its body has as Steep reads it, and with the flag.
const CASES: [(&str, &str, &str, &str); 13] = [
    ("asked", "x.present?", "untyped", "bool"),
    (
        "compared",
        "x[:size] == \"small\"",
        "untyped",
        "(bool | nil)",
    ),
    ("turned", "x.to_s", "untyped", "::String"),
    ("counted", "x.to_i", "untyped", "::Integer"),
    ("safe", "x&.to_s", "untyped", "(::String | nil)"),
    ("blocked", "x.any? { |y| y.to_i }", "untyped", "bool"),
    (
        "broken",
        "x.any? { |y| break y if y }",
        "untyped",
        "untyped",
    ),
    ("chained", "x.to_s.size", "untyped", "::Integer"),
    ("other", "x.name", "untyped", "untyped"),
    ("boxed", "x.parcel", "untyped", "::Post::Box"),
    (
        "narrowed",
        "raise unless x.is_a?(String); x",
        "::String",
        "::String",
    ),
    ("typed", "c.to_s", "::String", "::String"),
    ("sent", "x.empty?", "untyped", "(bool | nil)"),
];

#[test]
fn a_listed_name_has_its_type_on_an_untyped_value() {
    let dir = std::env::temp_dir().join(format!("scarp-answers-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  check \"p.rb\"\n  signature \"p.rbs\"\nend\n",
    )
    .unwrap();
    let defs: String = CASES
        .iter()
        .map(|(name, body, ..)| format!("  def {name}(c, x)\n    {body}\n  end\n"))
        .collect();
    let sigs: String = CASES
        .iter()
        .map(|(name, ..)| format!("  def {name}: (::Symbol, untyped) -> untyped\n"))
        .collect();
    std::fs::write(dir.join("p.rb"), format!("class P\n{defs}end\n")).unwrap();
    std::fs::write(
        dir.join("p.rbs"),
        format!("class P\n{sigs}end\nmodule Post\n  class Box\n  end\nend\n"),
    )
    .unwrap();
    for told in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_scarp"));
        cmd.args(["check", "--format=json", "--results"]);
        if told {
            cmd.arg(FLAG);
        }
        let out = cmd.current_dir(&dir).output().unwrap();
        if String::from_utf8_lossy(&out.stderr).contains("is not installed") {
            eprintln!("skipped: {}", String::from_utf8_lossy(&out.stderr));
            break;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let got: Vec<(&str, String)> = CASES
            .iter()
            .map(|(name, ..)| {
                let row = text
                    .split("{\"start\":")
                    .find(|s| {
                        s.contains(&format!("\"method_name\":\"{name}\""))
                            && s.contains("\"body_type\"")
                    })
                    .unwrap_or_else(|| panic!("no result for {name} in {text}"));
                let ty = row.split("\"body_type\":\"").nth(1).unwrap();
                (*name, ty.split('"').next().unwrap().to_owned())
            })
            .collect();
        let expected: Vec<(&str, String)> = CASES
            .iter()
            .map(|(name, _, steep, kept)| (*name, if told { *kept } else { *steep }.to_owned()))
            .collect();
        assert_eq!(expected, got, "--untyped-answers: {told}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
