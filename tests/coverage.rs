//! What `--values` and `scarp coverage` count, held to answers that a person counted from the text
//! by the rules of `docs/coverage.md`. No answer here is copied from what scarp printed.
use std::path::PathBuf;
use std::process::Command;

/// The signatures of each case, whose code is the body of `m(box, x, c)`.
const TYPES: &str = "class Box
  attr_accessor name: String
  def []=: (Integer, String) -> void
  def any: () -> untyped
  def list: () -> Array[untyped]
  def quiet: () -> void
  def pair: () -> [String, Integer]
  def pick: (Symbol | Array[untyped]) -> void
  def each: () { (String) -> void } -> self
end
class P
  @count: Integer
  @memo: String?
  def m: (Box, untyped, bool) -> untyped
end
";

/// A body, and its places in the order they start, a receiver before
/// the call on it: `kind name state`, with `t` typed, `p` partial,
/// `u` untyped, `v` void, and `-` no type.
const CASES: [(&str, &[&str]); 26] = [
    // The text says the class of a literal, whatever wide type its place asks for.
    (
        "box.pick(:a)",
        &["local_read box t", "call pick v", "literal  t"],
    ),
    // A value read twice is two places, and the call on it is one more.
    (
        "box.name + box.name",
        &[
            "local_read box t",
            "call name t",
            "call + t",
            "local_read box t",
            "call name t",
        ],
    ),
    ("x.foo", &["local_read x u", "call foo u"]),
    ("box.any", &["local_read box t", "call any u"]),
    ("box.list", &["local_read box t", "call list p"]),
    ("box.quiet", &["local_read box t", "call quiet v"]),
    // A write hands on what stands on its right.
    ("y = box.name", &["local_read box t", "call name t"]),
    (
        "y = box.name; y",
        &["local_read box t", "call name t", "local_read y t"],
    ),
    ("box.name = \"s\"", &["local_read box t", "literal  t"]),
    (
        "box[1] = x",
        &["local_read box t", "literal  t", "local_read x u"],
    ),
    (
        "@memo ||= box.name",
        &["operator_write  t", "local_read box t", "call name t"],
    ),
    ("@count", &["instance_variable_read count t"]),
    // A branch gives the value of one of its parts, which are places already.
    (
        "c ? 1 : x",
        &["local_read c t", "literal  t", "local_read x u"],
    ),
    ("(return x) if c", &["local_read x u", "local_read c t"]),
    ("((x))", &["local_read x u"]),
    (
        "a, b = box.pair",
        &[
            "binding a t",
            "binding b t",
            "local_read box t",
            "call pair t",
        ],
    ),
    // Text around the code is part of the literal.
    ("\"a#{x}b\"", &["literal  t", "local_read x u"]),
    (
        "{ a: x, \"b\" => 1 }",
        &[
            "collection_literal  p",
            "local_read x u",
            "literal  t",
            "literal  t",
        ],
    ),
    (
        "[1, x]",
        &["collection_literal  p", "literal  t", "local_read x u"],
    ),
    // `Float::NAN` is one constant.
    ("Float::NAN", &["constant NAN t"]),
    ("defined?(x.foo)", &["other  t"]),
    (
        "box.each { |s| s }",
        &[
            "local_read box t",
            "call each t",
            "block_parameter s t",
            "local_read s t",
        ],
    ),
    (
        "->(q = 1) { q }",
        &[
            "lambda_literal  p",
            "block_parameter q u",
            "literal  t",
            "local_read q u",
        ],
    ),
    (
        "begin; x; rescue ArgumentError => e; e; end",
        &[
            "local_read x u",
            "constant ArgumentError t",
            "binding e t",
            "local_read e t",
        ],
    ),
    ("self", &["self  t"]),
    // The checker does not look at a `case ... in`, its subject included, and the places there are
    // counted with no type.
    (
        "case x; in Integer => i then i.succ; end",
        &[
            "local_read x -",
            "constant Integer -",
            "binding i -",
            "local_read i -",
            "call succ -",
        ],
    ),
];

fn project(name: &str, ruby: &str, extra: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("scarp-coverage-{name}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  check \"*.rb\"\n  signature \"p.rbs\"\nend\n",
    )
    .unwrap();
    std::fs::write(dir.join("p.rb"), ruby).unwrap();
    std::fs::write(dir.join("p.rbs"), TYPES).unwrap();
    for (file, text) in extra {
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

/// What scarp prints there, or none where the signatures of Ruby are not installed.
fn scarp(dir: &PathBuf, args: &[&str]) -> Option<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    if said.contains("is not installed") {
        eprintln!("skipped: {said}");
        return None;
    }
    assert_ne!(out.status.code(), Some(2), "{said}");
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn field<'a>(row: &'a str, name: &str) -> &'a str {
    let rest = row.split(&format!("\"{name}\":")).nth(1).unwrap();
    match rest.strip_prefix('"') {
        Some(text) => text.split('"').next().unwrap(),
        None => "",
    }
}

fn line(row: &str) -> usize {
    let rest = row.split("\"start\":{\"line\":").nth(1).unwrap();
    rest.split(',').next().unwrap().parse().unwrap()
}

/// Each place of a document by its line, as `CASES` writes it.
fn rows(document: &str) -> Vec<(usize, String)> {
    document
        .lines()
        .filter(|l| l.starts_with("  {\"kind\":\"") && l.contains("\"state\":"))
        .map(|l| {
            let state = match field(l, "state") {
                "typed" => "t",
                "partial" => "p",
                "untyped" => "u",
                "void" => "v",
                _ => "-",
            };
            let name = field(l, "name").trim_start_matches('@');
            (line(l), format!("{} {name} {state}", field(l, "kind")))
        })
        .collect()
}

#[test]
fn the_places_are_the_ones_a_person_counts() {
    let mut wrong = Vec::new();
    for (i, (body, places)) in CASES.iter().enumerate() {
        let ruby = format!("class P\n  def m(box, x, c)\n    {body}\n  end\nend\n");
        let dir = project(&format!("case{i}"), &ruby, &[]);
        let document = scarp(
            &dir,
            &["check", "--format=json", "--values", "--exact-joins"],
        );
        std::fs::remove_dir_all(&dir).unwrap();
        let Some(document) = document else { return };
        let rows = rows(&document);
        let head: Vec<&str> = rows
            .iter()
            .filter(|(line, _)| *line == 2)
            .map(|(_, r)| r.as_str())
            .collect();
        assert_eq!(head, ["parameter box t", "parameter x u", "parameter c t"]);
        let found: Vec<&str> = rows
            .iter()
            .filter(|(line, _)| *line == 3)
            .map(|(_, r)| r.as_str())
            .collect();
        if found != *places {
            wrong.push(format!("{body}\n  counted {places:?}\n  scarp   {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The class and the three parameters of `def m(box, x, c)`, then `x.foo(1)`: five places without
/// literals (box and c typed), and one literal.
#[test]
fn the_table_adds_the_places_up_and_names_what_it_could_not_read() {
    let ruby = "class P\n  def m(box, x, c)\n    x.foo(1)\n  end\nend\n";
    let dir = project("table", ruby, &[("broken.rb", "def (\n")]);
    let table = scarp(&dir, &["coverage"]);
    let json = scarp(&dir, &["coverage", "--format=json"]);
    let plain = scarp(&dir, &["check", "--format=json"]);
    std::fs::remove_dir_all(&dir).unwrap();
    let (Some(table), Some(json), Some(plain)) = (table, json, plain) else {
        return;
    };
    let row = |name: &str| -> Vec<&str> {
        let line = table.lines().find(|l| l.starts_with(name)).unwrap();
        line[name.len()..].split_whitespace().collect()
    };
    assert_eq!(
        row("without literals"),
        ["5", "2", "0", "3", "0", "0", "40"]
    );
    assert_eq!(row("literals"), ["1", "1", "0", "0", "0", "0", "100"]);
    assert!(
        table.contains("2 files, 1 of them not checked\n  not checked: broken.rb (syntax_error)\n"),
        "{table}"
    );
    assert!(json.contains("\"without_literals\":{\"places\":5,\"typed\":2,\"partial\":0,\"untyped\":3,\"void\":0,\"unchecked\":0}"), "{json}");
    assert!(
        json.contains("\"unchecked_files\":[{\"path\":\"broken.rb\",\"reason\":\"syntax_error\"}]"),
        "{json}"
    );
    // Nothing new without the flag.
    assert!(!plain.contains("\"values\""), "{plain}");
}
