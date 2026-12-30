//! `--exact-joins`: a value with an untyped arm is untyped wherever it goes.
use std::process::Command;

/// Each method with the type its body has as Steep joins it, and with the flag.
const CASES: [(&str, &str, &str, &str); 43] = [
    (
        "skip_or",
        "v = x; @cached ||= (v = 1); v",
        "::Integer",
        "untyped",
    ),
    (
        "skip_and",
        "v = x; @cached &&= (v = 1); v",
        "::Integer",
        "untyped",
    ),
    (
        "skip_global",
        "v = x; $shared ||= (v = 1); v",
        "::Integer",
        "untyped",
    ),
    ("cached_or", "(@cached ||= 1)", "::Integer", "untyped"),
    ("cached_and", "(@cached &&= 1)", "::Integer", "untyped"),
    ("shared_or", "($shared ||= 1)", "::Integer", "untyped"),
    ("known_or", "(@known ||= 1)", "::Integer", "::Integer"),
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
    ("argued", "both(1, x)", "::Integer", "untyped"),
    (
        "merged",
        "{ a: 1 }.merge({ b: 2 }, { c: x })",
        "::Hash[::Symbol, ::Integer]",
        "::Hash[::Symbol, untyped]",
    ),
    (
        "folded",
        "[1].inject(0) { |_, _| x }",
        "::Integer",
        "untyped",
    ),
    (
        "handed",
        "[1].inject([1]) { |all, _| all + [x] }",
        "::Array[::Integer]",
        "::Array[untyped]",
    ),
    (
        "again",
        "[1].inject(0) { |all, _| all.zero? ? x : all }",
        "::Integer",
        "untyped",
    ),
    (
        "swapped",
        "[1].inject(left) { |_, _| right }[:b]",
        "::String",
        "untyped",
    ),
    (
        "nested",
        "[1].inject([[1]]) { |_, _| [[x]] }",
        "::Array[::Array[::Integer]]",
        "::Array[::Array[untyped]]",
    ),
    (
        "solved",
        "[1].inject(0) { |all, i| all + i }",
        "::Integer",
        "::Integer",
    ),
    (
        "halves",
        "[c ? left : right]",
        "::Array[{ :a => ::Integer, :b => untyped }]",
        "::Array[({ :a => untyped, :b => ::String } | { :a => ::Integer, :b => untyped })]",
    ),
    ("part", "(c ? left : right)[:b]", "untyped", "untyped"),
    // Steep reads `v ||= y` as `v = y`.
    (
        "filled",
        "v = [1, nil].sample; v ||= \"s\"; v",
        "::String",
        "(::Integer | ::String)",
    ),
    (
        "cut",
        "v = [1, nil].sample; v &&= \"s\"; v",
        "::String",
        "(nil | ::String)",
    ),
    ("open", "v = x; v ||= \"s\"; v", "::String", "untyped"),
    ("first", "v ||= \"s\"; v", "::String", "::String"),
    (
        "ended",
        "v = [1, nil].sample; v ||= \"s\"",
        "::String",
        "(::Integer | ::String)",
    ),
    (
        "listed",
        "v = [[1], nil].sample; v ||= []; v",
        "::Array[untyped]",
        "::Array[::Integer]",
    ),
    // A condition in a condition: Steep takes the inner one for a bool.
    (
        "conditioned",
        "v = [\"s\", nil].sample; v || (v || ([:a, nil].sample && 1))",
        "(::String | bool)",
        "(::String | nil | ::Integer)",
    ),
    (
        "guarded",
        "v = [\"s\", nil].sample; v && (v && ([:a, nil].sample || 1))",
        "(nil | bool)",
        "(nil | ::Symbol | ::Integer)",
    ),
    // The value of a safe call is nil where its receiver is, which Steep leaves out.
    (
        "safe",
        "v = [\"s\", nil].sample; v&.upcase && 1",
        "::Integer",
        "(nil | ::Integer)",
    ),
    (
        "safe_test",
        "v = [\"s\", nil].sample; v&.empty? && 1",
        "(bool | ::Integer)",
        "(nil | bool | ::Integer)",
    ),
    (
        "safe_chain",
        "v = [\"s\", nil].sample; v&.upcase&.size && :k",
        "::Symbol",
        "(nil | ::Symbol)",
    ),
    (
        "safe_kept",
        "v = [\"s\", nil].sample; w = v&.upcase; w && 1",
        "(nil | ::Integer)",
        "(nil | ::Integer)",
    ),
    (
        "safe_written",
        "v = [\"s\", nil].sample; (w = v&.upcase) ? 1 : w",
        "::Integer",
        "(::Integer | nil)",
    ),
    (
        "safe_or",
        "v = [\"s\", nil].sample; v&.upcase || 1",
        "(::String | ::Integer)",
        "(::String | ::Integer)",
    ),
    (
        "safe_inside",
        "v = [\"s\", nil].sample; c ? 2 : ((v&.size && ([:a, nil].sample || 1)) || false)",
        "(::Integer | bool)",
        "(::Symbol | ::Integer | false)",
    ),
    (
        "never_nil",
        "v = \"s\"; v&.upcase && 1",
        "::Integer",
        "::Integer",
    ),
    ("unread", "x&.size && 1", "untyped", "untyped"),
];

/// What `argued` calls, whose one variable two arguments solve, and what `halves` joins, each
/// untyped where the other is not.
const BOTH: (&str, &str) = (
    "  def both(one, other) = one\n  def left = { a: 1, b: \"s\" }\n  def right = { a: 1, b: 2 }\n",
    "  def both: [A] (A, A) -> A\n  def left: () -> { a: untyped, b: String }\n  def right: () -> { a: Integer, b: untyped }\n",
);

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
    std::fs::write(dir.join("p.rb"), format!("class P\n{}{defs}end\n", BOTH.0)).unwrap();
    std::fs::write(
        dir.join("p.rbs"),
        format!(
            "$shared: untyped\nclass P\n  @cached: untyped\n  @known: Integer\n{}{sigs}end\n",
            BOTH.1
        ),
    )
    .unwrap();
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
