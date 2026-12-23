//! `scarp check --format=json --calls` must say what Steep says when a tool drives it
//! in-process. `test/support/steep_json.rb` prints the same document from Steep's
//! `TypeCheckService`: the status, unchecked code, and call counts of each Ruby file; the
//! diagnostics of each Ruby and signature file, with the call record, argument types, and self
//! type of each diagnostic on a call and the context at each one the type checker reported;
//! every call with its types; and what the Steepfile says of each target. This runs both on each
//! of Steep's smoke projects (`tmp/steep/smoke/*/`) and on `test/fixtures/json_output`, a model
//! with receiverless calls inside lambdas, keyword arguments, an untyped call chain, a syntax
//! error, an annotation syntax error, a signature error, braced hashes as arguments, a `super`
//! outside a method (`app/hooks.rb`, where Steep raises), and `app/room.rb`, with the calls
//! Steep records on nodes it builds (`when`, `super`, operator assignments), the roots of untyped
//! chains, typed calls, diagnostics on arguments, and a multibyte string; and compares them line
//! by line.
//!
//! Both run as one worker (`--jobs=1`), since the script checks every file in one process, and
//! at `--severity-level=hint`, so every diagnostic is compared.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn gemfile() -> PathBuf {
    Path::new(ROOT).join("Gemfile")
}

fn bundle_available() -> bool {
    Command::new("bundle")
        .args(["exec", "ruby", "-e", "require 'steep'"])
        .env("BUNDLE_GEMFILE", gemfile())
        .current_dir(ROOT)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The kinds of line the document states one thing on.
const KINDS: [&str; 4] = ["file", "diagnostic", "call", "target"];

/// Each line of a document that states one thing, keyed by its file (`targets` for the target
/// lines) and its kind, without the commas and brackets that depend on what follows it.
fn items(document: &str) -> BTreeMap<(String, &'static str), Vec<String>> {
    let mut out: BTreeMap<(String, &'static str), Vec<String>> = BTreeMap::new();
    let mut current = String::new();
    for line in document.lines() {
        // An item is one object; what follows its closing brace closes an enclosing list.
        let object = || {
            let l = line.trim_start();
            let l = l.strip_suffix(',').unwrap_or(l);
            let l = l
                .strip_suffix("]}")
                .or_else(|| l.strip_suffix(']'))
                .unwrap_or(l);
            l.to_string()
        };
        let (kind, text) = if line.starts_with("{\"path\":") {
            current = line.split('"').nth(3).unwrap_or("").to_string();
            // The head of a file: everything before its diagnostics.
            let head = line.split(",\"diagnostics\":[").next().unwrap_or(line);
            ("file", head.to_string())
        } else if line.starts_with("],\"targets\":") {
            current = "targets".to_string();
            continue;
        } else if line.starts_with("{\"name\":") {
            ("target", object())
        } else if line.starts_with("  {") {
            ("call", object())
        } else if line.starts_with(" {") {
            ("diagnostic", without_backtrace(&object()))
        } else {
            continue;
        };
        out.entry((current.clone(), kind)).or_default().push(text);
    }
    out
}

/// A `Ruby::UnexpectedError` diagnostic's message without its detail lines. Steep's
/// `full_message` lists the backtrace of the Ruby exception, frames of Steep's own source
/// files, which a port has no counterpart of; the header line before it is compared.
fn without_backtrace(line: &str) -> String {
    const MESSAGE: &str = ",\"message\":\"";
    if !line.contains("\"code\":\"Ruby::UnexpectedError\"") {
        return line.to_string();
    }
    let Some(at) = line.find(MESSAGE) else {
        return line.to_string();
    };
    let start = at + MESSAGE.len();
    // The end of the JSON string: the first quote no backslash escapes.
    let bytes = line.as_bytes();
    let mut end = start;
    while end < bytes.len() && bytes[end] != b'"' {
        end += if bytes[end] == b'\\' { 2 } else { 1 };
    }
    let message = &line[start..end.min(line.len())];
    let header = message.split("\\n").next().unwrap_or(message);
    format!("{}{header}{}", &line[..start], &line[end.min(line.len())..])
}

#[derive(Default)]
struct Count {
    steep: BTreeMap<&'static str, usize>,
    matched: BTreeMap<&'static str, usize>,
    calls: usize,
    calls_matched: usize,
    contexts: usize,
    differences: Vec<String>,
}

fn compare(project: &Path, count: &mut Count) -> String {
    let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args([
            "check",
            "--format=json",
            "--calls",
            "--jobs=1",
            "--severity-level=hint",
        ])
        .env("BUNDLE_GEMFILE", gemfile())
        .current_dir(project)
        .output()
        .unwrap();
    // 0 and 1 are the console report's statuses: nothing found, and something found.
    assert!(
        matches!(ours.status.code(), Some(0 | 1)),
        "{}: {}",
        project.display(),
        String::from_utf8_lossy(&ours.stderr)
    );
    let steep = Command::new("bundle")
        .args(["exec", "ruby"])
        .arg(Path::new(ROOT).join("test/support/steep_json.rb"))
        .args(["--severity-level=hint", "--calls"])
        .env("BUNDLE_GEMFILE", gemfile())
        .env("LANG", "C.UTF-8")
        .current_dir(project)
        .output()
        .unwrap();
    assert!(
        steep.status.success(),
        "{}: {}",
        project.display(),
        String::from_utf8_lossy(&steep.stderr)
    );
    let ours = items(&String::from_utf8(ours.stdout).unwrap());
    let steep_text = String::from_utf8(steep.stdout).unwrap();
    let theirs = items(&steep_text);
    let name = project.file_name().unwrap().to_string_lossy().to_string();
    let files = |m: &BTreeMap<(String, &'static str), Vec<String>>| -> Vec<String> {
        m.keys()
            .filter(|(_, k)| *k == "file")
            .map(|(p, _)| p.clone())
            .collect()
    };
    assert_eq!(files(&ours), files(&theirs), "{name}: the files differ");
    for kind in KINDS {
        let keys: std::collections::BTreeSet<&String> = ours
            .keys()
            .chain(theirs.keys())
            .filter(|(_, k)| *k == kind)
            .map(|(p, _)| p)
            .collect();
        for path in keys {
            let key = (path.clone(), kind);
            let mut our_lines = ours.get(&key).cloned().unwrap_or_default();
            for line in theirs.get(&key).into_iter().flatten() {
                *count.steep.entry(kind).or_default() += 1;
                let call = kind == "diagnostic" && line.contains("\"call\":");
                count.calls += usize::from(call);
                count.contexts += usize::from(line.contains("\"context\":"));
                if let Some(i) = our_lines.iter().position(|l| l == line) {
                    our_lines.remove(i);
                    *count.matched.entry(kind).or_default() += 1;
                    count.calls_matched += usize::from(call);
                } else {
                    count
                        .differences
                        .push(format!("{name}/{path} {kind}: steep {line}"));
                }
            }
            for line in our_lines {
                count
                    .differences
                    .push(format!("{name}/{path} {kind}: scarp {line}"));
            }
        }
    }
    steep_text
}

#[test]
fn json_output_reads_as_steeps_typing() {
    if !bundle_available() {
        eprintln!("skipped: Steep is not installed (run `bundle install`)");
        return;
    }
    let mut projects: Vec<PathBuf> = Vec::new();
    let smoke = Path::new(ROOT).join("tmp/steep/smoke");
    if smoke.is_dir() {
        projects.extend(
            std::fs::read_dir(&smoke)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join("Steepfile").is_file()),
        );
        projects.sort();
    } else {
        eprintln!("no Steep checkout at tmp/steep (run test/support/fetch-corpora): fixture only");
    }
    let fixture = Path::new(ROOT).join("test/fixtures/json_output");
    projects.push(fixture.clone());

    let mut count = Count::default();
    let mut fixture_text = String::new();
    for project in &projects {
        let text = compare(project, &mut count);
        if *project == fixture {
            fixture_text = text;
        }
    }
    for kind in KINDS {
        eprintln!(
            "{kind} lines {}/{}",
            count.matched.get(kind).copied().unwrap_or(0),
            count.steep.get(kind).copied().unwrap_or(0)
        );
    }
    eprintln!(
        "diagnostics with a call {}/{}; lines with a context {}",
        count.calls_matched, count.calls, count.contexts
    );
    // The fixture is there for these shapes; a fixture that stops producing them would make
    // the comparison above prove less than it says.
    for (shape, what) in [
        (
            "\"self_type\":\"singleton(::User)\"",
            "a receiverless call in a lambda of the class body",
        ),
        ("\"keywords\":{\"at\":", "a call with keyword arguments"),
        (
            "\"entries\":{\"state\":\"::String\",\"count\":\"::Integer\"}",
            "a braced hash argument with symbol and string keys",
        ),
        (
            "\"call\":{\"method_name\":\"lookup\",\"receiver_type\":\"self\",\"return_type\":\"untyped\",\"start\":{\"line\":11,\"column\":4},\"end\":{\"line\":11,\"column\":39}",
            "the range of a call a diagnostic is on",
        ),
        (
            "\"receiver_chain\":[{\"node\":\"send\"",
            "an untyped call chain",
        ),
        ("\"reason\":\"syntax_error\"", "a syntax error"),
        (
            "\"reason\":\"unexpected_error\",\"start\":{\"line\":2,\"column\":24}",
            "a `super` outside a method, where Steep raises",
        ),
        (
            "\"reason\":\"annotation_syntax_error\"",
            "an annotation syntax error",
        ),
        (
            "\"code\":\"RBS::UnknownTypeName\"",
            "a signature diagnostic",
        ),
        ("\"method_name\":\"greet\"}", "a context inside a method"),
        (
            "\"enclosing_call\":{\"method_name\":\"save\"",
            "a diagnostic on a keyword argument",
        ),
        ("\"built\":true", "a call on a node Steep builds"),
        ("\"method_name\":\"===\"", "the call of a `when` clause"),
        ("\"node\":\"super\"", "the call of a `super`"),
        (
            "\"method_decls\":[\"::Room.find\"]",
            "a typed call on a singleton",
        ),
        (
            "\"in_type_env\":false",
            "an untyped chain from an instance variable",
        ),
        (
            "\"method_signature\":{\"files\":null,\"method_type\":true}",
            "an untyped chain in a method typed by an annotation",
        ),
        (
            "\"method_signature\":{\"files\":[\"sig/room.rbs\"]",
            "an untyped chain in a method with a signature",
        ),
        (
            "\"line\":50,\"column\":2},\"end\":{\"line\":50,\"column\":46},\"kind\":\"typed\",\"receiver_type\":\"self\",\"return_type\":\"void\",\"receiver\":null,\"arguments\":[{\"node\":\"sym\",\"type\":\"::Symbol\"},{\"node\":\"block\",\"type\":\"^() -> ::Array[::Model]\"}],\"keywords\":{},\"keyword_splats\":[],\"method_decls\":[\"::Model.scope\"],\"self_type\":\"singleton(::Stage)\"",
            "a class body call after a multibyte string, in a class that ends the file",
        ),
    ] {
        assert!(fixture_text.contains(shape), "the fixture has no {what}");
    }
    assert!(
        count.differences.is_empty(),
        "{} differences:\n{}",
        count.differences.len(),
        count.differences.join("\n")
    );
}

/// A definition error during mixin validation must leave the call records available.
#[test]
fn mixin_duplicate_calls() {
    if !bundle_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let mut count = Count::default();
    let project = Path::new(ROOT).join("test/fixtures/mixin_duplicate");
    let text = compare(&project, &mut count);
    assert!(text.contains("\"method_name\":\"succ\""));
    assert!(text.contains("RBS::DuplicatedMethodDefinition"));
    assert!(text.contains("RBS::UnknownTypeName"));
    assert!(count.differences.is_empty(), "{:?}", count.differences);
}

/// The types of `break` and `next`, of narrowed records, and of `self` in a `def obj.name`.
#[test]
fn what_steep_2_2_types_in_a_new_way() {
    if !bundle_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let mut count = Count::default();
    let project = Path::new(ROOT).join("test/fixtures/steep_2_2");
    let text = compare(&project, &mut count);
    assert!(text.contains("\"method_name\":\"filter_map\""));
    assert!(count.differences.is_empty(), "{:?}", count.differences);
}

/// Duplicate keyword arguments and duplicate hash literal keys must be deduplicated
/// (last-write-wins, first-seen key order) so strict JSON parsers such as Ruby's JSON 3.3+
/// can parse `--format=json --calls` without `JSON::ParserError: duplicate key`.
#[test]
fn duplicate_keywords_and_hash_entries() {
    if !bundle_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let dir = std::env::temp_dir().join(format!("scarp-dup-keys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::create_dir_all(dir.join("sig")).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :lib do\n  signature \"sig\"\n  check \"lib\"\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("lib/box.rb"),
        "class Box\n\
         \x20 def tag(tax: nil, fee: \"\") = tax\n\
         \x20 def put(h) = h\n\
         \x20 def run(extra)\n\
         \x20   tag(tax: nil, fee: \"a\", tax: 1)\n\
         \x20   tag(tax: nil, **extra, tax: 1)\n\
         \x20   put({ a: nil, b: \"x\", a: 1 })\n\
         \x20 end\n\
         end\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("sig/box.rbs"),
        "class Box\n\
         \x20 def tag: (?tax: Integer?, ?fee: String) -> Integer?\n\
         \x20 def put: (Hash[Symbol, untyped]) -> Hash[Symbol, untyped]\n\
         \x20 def run: (Hash[Symbol, untyped]) -> Hash[Symbol, untyped]\n\
         end\n",
    )
    .unwrap();

    let mut count = Count::default();
    let text = compare(&dir, &mut count);
    assert!(
        text.contains("\"keywords\":{\"tax\":\"::Integer\",\"fee\":\"::String\"}"),
        "expected deduplicated keywords in:\n{text}"
    );
    assert!(
        text.contains("\"keywords\":{\"tax\":\"::Integer\"},\"keyword_splats\":[\"::Hash[::Symbol, untyped]\"]"),
        "expected deduplicated keywords with splat in:\n{text}"
    );
    assert!(
        text.contains("\"entries\":{\"a\":\"::Integer\",\"b\":\"::String\"}"),
        "expected deduplicated hash entries in:\n{text}"
    );
    assert!(count.differences.is_empty(), "{:?}", count.differences);

    let parse = Command::new("ruby")
        .args(["-rjson", "-e", "JSON.parse(STDIN.read)"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            child.stdin.as_mut().unwrap().write_all(text.as_bytes())?;
            child.wait_with_output()
        })
        .expect("run ruby JSON.parse");
    assert!(
        parse.status.success(),
        "Ruby JSON.parse failed: {}",
        String::from_utf8_lossy(&parse.stderr)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Redeclaring a core singleton method such as `Hash.ruby2_keywords_hash?` must not panic
/// and must match Steep for both normal check and `--format=json --calls`.
#[test]
fn core_singleton_method_redeclaration_no_panic() {
    if !bundle_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let dir = std::env::temp_dir().join(format!("scarp-redecl-hash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::create_dir_all(dir.join("sig")).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :lib do\n  signature \"sig\"\n  check \"lib\"\nend\n",
    )
    .unwrap();
    std::fs::write(dir.join("lib/example.rb"), "1\n").unwrap();
    std::fs::write(
        dir.join("sig/sample.rbs"),
        "class Hash[unchecked out K, unchecked out V]\n  def self.ruby2_keywords_hash?: (Hash[untyped, untyped]) -> bool\nend\n",
    )
    .unwrap();

    let status = |command: &[&str]| {
        Command::new(command[0])
            .args(&command[1..])
            .env("BUNDLE_GEMFILE", gemfile())
            .current_dir(&dir)
            .output()
            .expect("run check")
            .status
    };
    assert_eq!(
        status(&[env!("CARGO_BIN_EXE_scarp"), "check", "-j1"]).code(),
        status(&["bundle", "exec", "steep", "check", "-j1"]).code(),
    );

    let mut count = Count::default();
    let _text = compare(&dir, &mut count);
    assert!(count.differences.is_empty(), "{:?}", count.differences);

    let _ = std::fs::remove_dir_all(&dir);
}
