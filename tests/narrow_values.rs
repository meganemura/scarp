//! `--narrow-values`: a read that gives nil for sure, and a division by 0, are reported, and
//! nothing else changes. Ruby is the judge: it runs each case that is reported and each that is not.
use std::process::Command;

/// The class around the cases. `OTHER` and `TWICE` are written in a second file too.
const HEAD: &str = r##"# frozen_string_literal: true

class P
  RATES = { low: 1, "mid" => 2 }.freeze
  LEVELS = %w[low mid].freeze
  ROWS = [{ a: 1 }, [2]].freeze
  OPEN = { low: 1 }
  TWICE = { low: 1 }.freeze
  LOOKED = { low: 1 }.freeze

"##;

const SECOND: &str = "class P\n  TWICE = { lwo: 1 }.freeze unless const_defined?(:TWICE)\nend\nOPEN = 1\nP.const_get(:LOOKED)\n";

/// Bodies that raise, with the method that the report names.
const RAISES: [(&str, &str); 24] = [
    ("RATES[:lwo] + 1", "+"),
    ("RATES[\"low\"] + 1", "+"),
    ("RATES.dig(:lwo).succ", "succ"),
    ("LEVELS[2].upcase", "upcase"),
    ("LEVELS[-3].upcase", "upcase"),
    ("LEVELS.index(\"medium\") + 1", "+"),
    ("{ \"a\" => 1 }[:a] + 1", "+"),
    ("{ db: { host: 1 } }.dig(:db, :hots).succ", "succ"),
    ("[[1]].dig(1, 0).succ", "succ"),
    ("row = { a: 1 }.merge(b: 2)\n row[:c] + 1", "+"),
    ("row = { a: 1 }\n row.size\n [1].map { row[:c] + 1 }", "+"),
    ("row = [1, 2]\n row[2].succ", "succ"),
    ("[].first.upcase", "upcase"),
    ("[].max + 1", "+"),
    ("[].max_by { |v| v }.upcase", "upcase"),
    ("[].reduce(:+) + 1", "+"),
    ("({}).first.upcase", "upcase"),
    ("\"abc\"[3].upcase", "upcase"),
    ("{ a: nil }[:a].upcase", "upcase"),
    ("{ a: 1, a: nil }[:a].upcase", "upcase"),
    ("10 % 0", "%"),
    ("10.divmod(0)", "divmod"),
    ("[1, 2].size / 0", "/"),
    ("n = 4\n n.div(0)", "div"),
];

/// Bodies that say nothing new, since they run, or since the text does not show that they raise.
const SILENT: [&str; 40] = [
    "RATES[:low] + 1",
    "RATES[\"mid\"] + 1",
    "RATES[:lwo]&.succ",
    "RATES[:lwo].to_s",
    "RATES[:lwo] || 1",
    "(RATES[:lwo] || 1) + 1",
    "RATES.dig(:low).succ",
    "LEVELS[-2].upcase",
    "LEVELS.index(\"mid\") + 1",
    "OPEN[:lwo] = 1\n OPEN[:lwo] + 1",
    "TWICE[:low] + 1",
    "LOOKED[:low] + 1",
    "ROWS[0][:b] = 1\n ROWS[0][:b] + 1",
    "row = { a: 1 }\n row[:b] = 2\n row[:b] + 1",
    "row = { a: 1 }\n row[:b] ||= 2\n row[:b] + 1",
    "row = { a: 1 }\n row.store(:b, 2)\n row[:b] + 1",
    "row = { a: 1 }\n row.each { }.store(:b, 2)\n row[:b] + 1",
    "row = { a: 1 }\n other = row\n other[:b] = 2\n row[:b] + 1",
    "row = { a: 1 }\n row = { b: 1 } if row\n row[:b] + 1",
    "row = { a: {} }\n row[:a][:b] = 2\n row.dig(:a, :b) + 1",
    "row = { a: 1 }\n row.default = 2\n row[:b] + 1",
    "row = { a: 1 }\n binding.local_variable_set(:row, { b: 1 })\n row[:b] + 1",
    "row = { a: 1 }\n [{ b: 1 }].map { |row| row[:b] + 1 }",
    "row = { a: 1 }\n [{ b: 1 }].each { |row,| row }\n { b: 1 }.then { |row| row[:b] + 1 }",
    "key = :a\n { key => 1 }[:a] + 1",
    "more = { b: 1 }\n { a: 1, **more }[:b] + 1",
    "more = [1]\n [*more][0] + 1",
    "{ a: 1 }.merge({ b: 1 }) { 2 }[:b] + 1",
    "[1.0].index(1) + 1",
    "defined?(RATES[:lwo].upcase)",
    "[].first(1).size",
    "[].sum + 1",
    "[1].first + 1",
    "\"abc\"[2].upcase",
    "\"é\"[0].upcase",
    "10.0 / 0",
    "10 % 3",
    "begin; 1 / 0; rescue ZeroDivisionError; 2; end",
    "1 / 0 rescue 2",
    "[1].each { |n| n / 0 rescue 1 }",
];

fn body(number: usize, code: &str) -> String {
    format!("  def c{number}\n {code}\n  end\n")
}

fn check(dir: &std::path::Path, flag: bool) -> Option<Vec<String>> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_scarp"));
    cmd.args(["check", "--severity-level=error"]);
    if flag {
        cmd.arg("--narrow-values");
    }
    let out = cmd.current_dir(dir).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("is not installed") {
        eprintln!("skipped: {err}");
        return None;
    }
    Some(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.contains(": ["))
            .map(str::to_owned)
            .collect(),
    )
}

#[test]
fn reports_what_raises_and_nothing_else() {
    let dir = std::env::temp_dir().join(format!("scarp-narrow-values-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :lib do\n  signature \"*.rbs\"\n  check \"*.rb\"\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("p.rbs"),
        "class P\n  RATES: Hash[untyped, Integer]\n  LEVELS: Array[String]\n  ROWS: untyped\n  OPEN: Hash[Symbol, Integer]\n  TWICE: Hash[Symbol, Integer]\n  LOOKED: Hash[Symbol, Integer]\nend\nOPEN: Integer\n",
    )
    .unwrap();
    std::fs::write(dir.join("second.rb"), SECOND).unwrap();
    let bodies: Vec<&str> = RAISES.iter().map(|(c, _)| *c).chain(SILENT).collect();
    let mut text = HEAD.to_owned();
    let mut lines = Vec::new();
    for (number, code) in bodies.iter().enumerate() {
        lines.push(text.lines().count() + 1);
        text.push_str(&body(number, code));
    }
    text.push_str("end\n");
    std::fs::write(dir.join("p.rb"), &text).unwrap();

    let judge = "require './p'; ARGV[0].to_i.times { |i| r = begin; P.new.send(\"c#{i}\"); 'runs'; rescue NoMethodError, ZeroDivisionError => e; e.is_a?(NoMethodError) ? \"nil #{e.name}\" : 'zero'; rescue => e; e.class; end; puts r }";
    let run = Command::new("ruby")
        .args(["-W0", "-e", judge, &bodies.len().to_string()])
        .current_dir(&dir)
        .output();
    if let Ok(run) = run {
        let said = String::from_utf8_lossy(&run.stdout).into_owned();
        assert_eq!(bodies.len(), said.lines().count(), "{:?}", run);
        for (answer, (number, code)) in said.lines().zip(bodies.iter().enumerate()) {
            let expected = match RAISES.get(number) {
                Some((_, "%" | "divmod" | "/" | "div")) => "zero".to_owned(),
                Some((_, m)) => format!("nil {m}"),
                None => "runs".to_owned(),
            };
            assert_eq!(expected, answer, "{code}");
        }
    }

    let (Some(off), Some(on)) = (check(&dir, false), check(&dir, true)) else {
        return;
    };
    let of = |line: &String| -> Option<usize> {
        let at: usize = line
            .strip_prefix("p.rb:")?
            .split(':')
            .next()?
            .parse()
            .ok()?;
        lines.iter().rposition(|start| *start <= at)
    };
    for (number, code) in bodies.iter().enumerate() {
        let new: Vec<&String> = on
            .iter()
            .filter(|l| of(l) == Some(number) && !off.contains(l))
            .collect();
        match RAISES.get(number) {
            Some((_, method)) => {
                assert!(new.len() <= 1, "{code}: {new:?}");
                let named = on
                    .iter()
                    .any(|l| of(l) == Some(number) && l.contains(&format!("`{method}`")));
                assert!(named, "{code}: {on:?}");
            }
            None => assert!(new.is_empty(), "{code}: {new:?}"),
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
