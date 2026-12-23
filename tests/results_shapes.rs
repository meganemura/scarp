//! Empty argument packs and nil block passes reach the shorter overload.
use std::process::Command;

#[test]
fn empty_argument_shapes_are_kept_with_fixes() {
    let dir = std::env::temp_dir().join(format!("scarp-shapes-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  check \"p.rb\"\n  signature \"p.rbs\"\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("p.rb"),
        "class P
  def kw = f(1, **{})
  def pass(x, b) = g(x, &b)
  def forward(x, *) = f(x, *)
  def same(opts) = stable(1, **opts)
end
",
    )
    .unwrap();
    std::fs::write(
        dir.join("p.rbs"),
        "class P
  def f: (Integer, Hash[Symbol, Integer]) -> String
       | (Integer) -> Integer
  def g: (Integer) { () -> void } -> String
       | (Integer) -> Integer
  def stable: (Integer, Hash[Symbol, Integer]) -> Integer
            | (Integer) -> Integer
  def kw: () -> untyped
  def pass: (untyped, untyped) -> untyped
  def forward: (untyped, *untyped) -> untyped
  def same: (Hash[Symbol, Integer]) -> untyped
end
",
    )
    .unwrap();
    for fixes in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_scarp"));
        cmd.args(["check", "--format=json", "--results"]);
        if fixes {
            cmd.arg("--with-fixes");
        }
        let out = cmd.current_dir(&dir).output().unwrap();
        if String::from_utf8_lossy(&out.stderr).contains("is not installed") {
            eprintln!("skipped: {}", String::from_utf8_lossy(&out.stderr));
            break;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        for method in ["kw", "pass", "forward", "same"] {
            let result = text
                .split("{\"start\":")
                .find(|s| {
                    s.contains(&format!("\"method_name\":\"{method}\""))
                        && s.contains("\"body_type\"")
                })
                .unwrap_or_else(|| panic!("no result for {method} in {text}"));
            assert_eq!(
                result.contains("\"chosen_by_untyped\":true"),
                fixes && method != "same",
                "{result}"
            );
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// The overload an untyped argument picks is no surer in a call of `super`.
/// Overloads that no such call can reach, or that agree, leave the type.
#[test]
fn a_super_is_weighed_as_any_call() {
    let dir = std::env::temp_dir().join(format!("scarp-super-shapes-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let steepfile = "target :app do\n  check \"p.rb\"\n  signature \"p.rbs\"\nend\n";
    std::fs::write(dir.join("Steepfile"), steepfile).unwrap();
    std::fs::write(
        dir.join("p.rb"),
        "class Q < P
  def differ(x) = super(x)
  def splat(**o) = super(**o)
  def same(x) = super(x)
  def known(x) = super(1)
  def bare(x) = super
end
",
    )
    .unwrap();
    std::fs::write(
        dir.join("p.rbs"),
        "class P
  def differ: (Integer) -> Integer | (String) -> String
  def splat: (?a: Integer) -> Integer | (b: Integer, ?a: Integer) -> String
  def same: (Integer) -> Integer | (String) -> Integer | (String, String) -> String
  def known: (Integer) -> Integer | (String) -> String
  def bare: (Integer) -> Integer | (String) -> String
end
class Q < P
  def differ: (untyped) -> untyped
  def splat: (**untyped) -> untyped
  def same: (untyped) -> untyped
  def known: (untyped) -> untyped
  def bare: (untyped) -> untyped
end
",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["check", "--format=json", "--results", "--with-fixes"])
        .current_dir(&dir)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    if String::from_utf8_lossy(&out.stderr).contains("is not installed") {
        eprintln!("skipped: {}", String::from_utf8_lossy(&out.stderr));
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let cases = [
        ("differ", "::Integer", true),
        ("splat", "::Integer", true),
        ("same", "::Integer", false),
        ("known", "::Integer", false),
        ("bare", "(::Integer | ::String)", false),
    ];
    for (method, body, marked) in cases {
        let result = text
            .split("{\"start\":")
            .find(|s| {
                s.contains(&format!("\"method_name\":\"{method}\"")) && s.contains("\"body_type\"")
            })
            .unwrap_or_else(|| panic!("no result for {method} in {text}"));
        assert!(
            result.contains(&format!("\"body_type\":\"{body}\"")),
            "{result}"
        );
        assert_eq!(
            result.contains("\"chosen_by_untyped\":true"),
            marked,
            "{result}"
        );
    }
}
