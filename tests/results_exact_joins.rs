//! `--exact-joins`: a value with an untyped arm is untyped wherever it goes.
use std::process::Command;

/// Each method with the type its body has as Steep joins it, and with the flag.
const CASES: [(&str, &str, &str, &str); 9] = [
    (
        "mapped",
        "[1].map { |_| c ? \"s\" : x }.first",
        "::String",
        "untyped",
    ),
    (
        "cased",
        "[case c when 1 then \"s\" else x end]",
        "::Array[::String]",
        "::Array[untyped]",
    ),
    (
        "kept",
        "[c ? [\"s\"] : [x]]",
        "::Array[::Array[untyped]]",
        "::Array[::Array[untyped]]",
    ),
    (
        "turned",
        "[c ? [x] : [\"s\"]]",
        "::Array[::Array[::String]]",
        "::Array[::Array[untyped]]",
    ),
    (
        "hashed",
        "[{ a: 1, b: x }]",
        "::Array[::Hash[::Symbol, ::Integer]]",
        "::Array[::Hash[::Symbol, untyped]]",
    ),
    (
        "splatted",
        "[{ a: 1, **x }]",
        "::Array[::Hash[::Symbol, ::Integer]]",
        "::Array[::Hash[untyped, untyped]]",
    ),
    (
        "rescued",
        "[begin; 1; rescue; x; end]",
        "::Array[::Integer]",
        "::Array[untyped]",
    ),
    (
        "raised",
        "[begin; 1; rescue; raise; end]",
        "::Array[::Integer]",
        "::Array[::Integer]",
    ),
    (
        "typed",
        "[c ? \"s\" : :t]",
        "::Array[(::String | ::Symbol)]",
        "::Array[(::String | ::Symbol)]",
    ),
];

#[test]
fn untyped_stays_in_a_join_with_the_flag() {
    let dir = std::env::temp_dir().join(format!("scarp-joins-{}", std::process::id()));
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
        .map(|(name, ..)| format!("  def {name}: (untyped, untyped) -> untyped\n"))
        .collect();
    std::fs::write(dir.join("p.rb"), format!("class P\n{defs}end\n")).unwrap();
    std::fs::write(dir.join("p.rbs"), format!("class P\n{sigs}end\n")).unwrap();
    for exact in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_scarp"));
        cmd.args(["check", "--format=json", "--results"]);
        if exact {
            cmd.arg("--exact-joins");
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
            .map(|(name, _, steep, kept)| (*name, if exact { *kept } else { *steep }.to_owned()))
            .collect();
        assert_eq!(expected, got, "--exact-joins: {exact}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
