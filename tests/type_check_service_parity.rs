//! What `steep check` reports on a Ruby file before the type checker has a say: the syntax
//! error of a file that does not parse, the annotation syntax error, and the ignore comments
//! that hide nothing or pair with nothing; and the line and character Steep gives each range,
//! which count characters over text with multibyte characters and `\r\n` line ends.
//!
//! `test/support/steep_type_check_service.rb` runs Steep's own `TypeCheckService#type_check_file`
//! on each file; this runs `services::type_check` with a type checker that finds no error, so
//! the fixtures are files Steep finds no type error in. Every node's range is compared too.
//! Prism's own error fixtures add the syntax errors of every kind prism reports.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use scarp::diagnostic::RubyConfig;
use scarp::ruby::ast::{Node, Value};
use scarp::ruby::source::Source;
use scarp::services::type_check::{SourceFile, SourceText, format, type_check_file};
use scarp::types::Factory;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn json(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn range(text: &SourceText, r: scarp::ruby::ast::Range) -> String {
    let (s, e) = text.lsp_range(r, false);
    format!("{}:{}-{}:{}", s.line, s.character, e.line, e.character)
}

fn walk(node: &Node, text: &SourceText, out: &mut String) {
    let e = node
        .expression()
        .map_or("nil".to_string(), |r| range(text, r));
    out.push_str(&format!("node {} {e}\n", node.ty));
    for child in &node.children {
        if let Value::Node(n) = child {
            walk(n, text, out);
        }
    }
}

fn ours(path: &str, factory: &Factory) -> String {
    let code = std::fs::read(path).unwrap();
    // A file the parser gem cannot re-encode has no data; its text still gives positions.
    let buffer = scarp::ruby::encoding::reencode(&code).unwrap_or(scarp::ruby::encoding::Buffer {
        text: code.clone(),
        binary: false,
    });
    let text = SourceText::new(&buffer);
    let config = RubyConfig::preset("all_error").unwrap();
    let file = type_check_file(&code, path, factory, &mut |_| Some(Vec::new()));
    let mut out = format!(
        "== {path}\n{}\n",
        match file {
            SourceFile::SyntaxError(_) => "syntax",
            SourceFile::Typing { .. } => "typed",
            SourceFile::NoData => "none",
        }
    );
    for d in file.diagnostics(&text) {
        if let Some(d) = format(&d, &config, &text) {
            out.push_str(&format!(
                "{}:{}-{}:{} {} {}\n",
                d.start.line,
                d.start.character,
                d.end.line,
                d.end.character,
                d.code,
                json(&d.message)
            ));
        }
    }
    if let SourceFile::Typing { .. } = file
        && let Ok(source) = Source::parse(&code, path, factory)
        && let Some(node) = &source.node
    {
        walk(node, &text, &mut out);
    }
    out
}

fn sections(dump: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in dump.split_inclusive('\n') {
        if let Some(path) = line.strip_prefix("== ") {
            current = Some(path.trim_end().to_string());
            out.insert(current.clone().unwrap(), line.to_string());
        } else if let Some(c) = &current {
            out.get_mut(c).unwrap().push_str(line);
        }
    }
    out
}

fn steep(files: &[String]) -> Option<BTreeMap<String, String>> {
    let out = Command::new("bundle")
        .args(["exec", "ruby", "test/support/steep_type_check_service.rb"])
        .args(files)
        // Steep reads a file in the default external encoding; `test/compat` runs it in UTF-8.
        .env("LANG", "C.UTF-8")
        .current_dir(ROOT)
        .output()
        .ok()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("Could not find") || err.contains("Bundler") {
            return None;
        }
        panic!("{err}");
    }
    Some(sections(&String::from_utf8(out.stdout).unwrap()))
}

fn factory_core() -> Option<PathBuf> {
    let dir = scarp::check::rbs_dir().ok()?.join("core");
    dir.is_dir().then_some(dir)
}

fn first_difference(steep: &str, scarp: &str) -> String {
    let i = steep
        .lines()
        .zip(scarp.lines())
        .position(|(a, b)| a != b)
        .unwrap_or(steep.lines().count().min(scarp.lines().count()));
    format!(
        "line {i}:\n  steep: {}\n  scarp: {}",
        steep.lines().nth(i).unwrap_or("<none>"),
        scarp.lines().nth(i).unwrap_or("<none>")
    )
}

#[test]
fn fixtures_match_steeps_type_check_service() {
    let Some(core) = factory_core() else {
        eprintln!("skipped: the rbs gem 4.2.0 is not installed");
        return;
    };
    let dir = Path::new(ROOT).join("test/fixtures/type_check_service");
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path().to_string_lossy().into_owned())
        .filter(|p| p.ends_with(".rb"))
        .collect();
    files.sort();
    let Some(gem) = steep(&files) else {
        eprintln!("skipped: the bundle is not installed (run `bundle install`)");
        return;
    };
    let declared = scarp::types::debug::declared_from_dir(&core);
    let factory = Factory::new(&declared);
    assert_eq!(gem.len(), files.len());
    for f in &files {
        let o = ours(f, &factory);
        assert!(
            o == gem[f],
            "{f} differs at {}",
            first_difference(&gem[f], &o)
        );
    }
}

/// Each of prism's error fixtures, without the lines that mark where the errors are.
fn prism_error_sources(out_dir: &Path) -> Vec<String> {
    let root = Path::new(ROOT).join("tmp/prism/test/prism/errors");
    let mut stack = vec![root.clone()];
    let mut out = Vec::new();
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "txt") {
                let text = std::fs::read(&p).unwrap();
                let kept: Vec<&[u8]> = text
                    .split_inclusive(|&b| b == b'\n')
                    .filter(|l| {
                        let t = l
                            .iter()
                            .skip_while(|&&b| b == b' ')
                            .copied()
                            .collect::<Vec<u8>>();
                        !t.starts_with(b"^")
                    })
                    .collect();
                let name = p
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('/', "__")
                    .replace(".txt", ".rb");
                let target = out_dir.join(name);
                std::fs::write(&target, kept.concat()).unwrap();
                out.push(target.to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    out
}

#[test]
fn syntax_errors_match_steeps_on_prisms_error_fixtures() {
    let Some(core) = factory_core() else {
        eprintln!("skipped: the rbs gem 4.2.0 is not installed");
        return;
    };
    let dir = std::env::temp_dir().join(format!("scarp-syntax-errors-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let files = prism_error_sources(&dir);
    if files.is_empty() {
        eprintln!("skipped: tmp/prism is not checked out (run test/support/fetch-corpora)");
        return;
    }
    let Some(gem) = steep(&files) else {
        eprintln!("skipped: the bundle is not installed (run `bundle install`)");
        return;
    };
    let declared = scarp::types::debug::declared_from_dir(&core);
    let factory = Factory::new(&declared);
    let mut differ = Vec::new();
    let mut compared = 0;
    for f in &files {
        let g = &gem[f];
        let o = ours(f, &factory);
        // A file that parses is type checked by Steep, which this test has no checker for.
        let syntax = |s: &str| s.lines().nth(1) == Some("syntax");
        if !syntax(g) && !syntax(&o) {
            continue;
        }
        compared += 1;
        let head = |s: &str| s.lines().take(3).collect::<Vec<_>>().join("\n");
        if head(g) != head(&o) {
            differ.push(format!("{f}: {}", first_difference(g, &o)));
        }
    }
    std::fs::remove_dir_all(&dir).ok();
    eprintln!("compared {compared} files with a syntax error");
    assert!(compared > 200, "compared {compared} files");
    assert!(
        differ.is_empty(),
        "{} of {compared} files differ; first {}",
        differ.len(),
        differ[0]
    );
}
