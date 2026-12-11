//! A target's `configure_code_diagnostics` decides the severity of each Ruby diagnostic, or
//! hides it, and `steep check --severity-level` then decides which are printed. This writes a
//! Steepfile for every preset and for the edits a Steepfile makes to one, asks Steep through
//! `test/support/steep_levels.rb` what each diagnostic becomes under each, and compares with
//! what scarp's level filter answers.

use std::path::Path;
use std::process::Command;

use scarp::diagnostic::presets::TABLE;
use scarp::diagnostic::{Diagnostic, Level, Position};
use scarp::services::type_check::keep_diagnostic;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

const STEEPFILES: &[(&str, &str)] = &[
    ("none", "target :app do\n  check \"lib\"\nend\n"),
    (
        "default",
        "D = Steep::Diagnostic\ntarget :app do\n  configure_code_diagnostics(D::Ruby.default)\nend\n",
    ),
    (
        "strict",
        "D = Steep::Diagnostic\ntarget :app do\n  configure_code_diagnostics(D::Ruby.strict)\nend\n",
    ),
    (
        "lenient",
        "D = Steep::Diagnostic\ntarget :app do\n  configure_code_diagnostics(D::Ruby.lenient)\nend\n",
    ),
    (
        "silent",
        "D = Steep::Diagnostic\ntarget :app do\n  configure_code_diagnostics(D::Ruby.silent)\nend\n",
    ),
    (
        "all_error",
        "target :app do\n  configure_code_diagnostics(Steep::Diagnostic::Ruby.all_error)\nend\n",
    ),
    (
        "edited",
        "D = Steep::Diagnostic\n\
         target :app do\n\
         \x20 configure_code_diagnostics(D::Ruby.strict)\n\
         \x20 configure_code_diagnostics do |hash|\n\
         \x20   hash[D::Ruby::NoMethod] = nil\n\
         \x20   hash[D::Ruby::FallbackAny] = :hint\n\
         \x20   hash[D::Ruby::SyntaxError] = :warning\n\
         \x20 end\n\
         end\n\
         target :other do\n\
         \x20 configure_code_diagnostics(D::Ruby::UnknownConstant => :information)\n\
         end\n",
    ),
    (
        "grouped",
        "D = Steep::Diagnostic\n\
         target :app do\n\
         \x20 configure_code_diagnostics(D::Ruby.lenient)\n\
         \x20 group :inherits do\n\
         \x20   check \"lib/a\"\n\
         \x20 end\n\
         \x20 group :copied do\n\
         \x20   configure_code_diagnostics do |hash|\n\
         \x20     hash[D::Ruby::NoMethod] = :hint\n\
         \x20   end\n\
         \x20 end\n\
         \x20 group :partial do\n\
         \x20   configure_code_diagnostics(D::Ruby::FallbackAny => :warning) do |hash|\n\
         \x20     hash[D::Ruby::NoMethod] = nil\n\
         \x20   end\n\
         \x20 end\n\
         \x20 group :replaced do\n\
         \x20   configure_code_diagnostics(D::Ruby.strict)\n\
         \x20   configure_code_diagnostics\n\
         \x20 end\n\
         \x20 group :merged do\n\
         \x20   configure_code_diagnostics(D::Ruby.silent) {|h| }\n\
         \x20   configure_code_diagnostics(D::Ruby::FallbackAny => :error) {|h| }\n\
         \x20 end\n\
         \x20 configure_code_diagnostics do |hash|\n\
         \x20   hash[D::Ruby::UnknownConstant] = :error\n\
         \x20 end\n\
         end\n",
    ),
];

fn name(level: Level) -> &'static str {
    match level {
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Information => "information",
        Level::Hint => "hint",
    }
}

/// What scarp answers, in the lines the script prints.
fn ours(path: &str, file: &Path) -> String {
    let project = scarp::project::steepfile::load(file).expect("scarp reads the Steepfile");
    let levels = [
        ("hint", None),
        ("information", Some(Level::Information)),
        ("warning", Some(Level::Warning)),
        ("error", Some(Level::Error)),
    ];
    let mut out = String::new();
    let mut configs = Vec::new();
    for target in &project.targets {
        configs.push((target.name.clone(), &target.ruby_config));
        for group in &target.groups {
            configs.push((
                format!("{}.{}", target.name, group.name),
                &group.ruby_config,
            ));
        }
    }
    for (label, config) in configs {
        for (diagnostic, _) in TABLE.iter() {
            let severity = config.severity(diagnostic);
            let kept = match severity {
                Some(severity) => {
                    let d = Diagnostic {
                        start: Position {
                            line: 0,
                            character: 0,
                        },
                        end: Position {
                            line: 0,
                            character: 0,
                        },
                        severity,
                        message: String::new(),
                        facts: None,
                        code: format!("Ruby::{diagnostic}"),
                    };
                    levels
                        .iter()
                        .filter(|(_, l)| keep_diagnostic(&d, *l))
                        .map(|(n, _)| *n)
                        .collect::<Vec<_>>()
                        .join(",")
                }
                None => "-".to_string(),
            };
            out.push_str(&format!(
                "{path} {label} {diagnostic} {} {kept}\n",
                severity.map_or("hidden", name)
            ));
        }
    }
    out
}

#[test]
fn levels_match_steeps_formatter() {
    let available = Command::new("bundle")
        .args(["exec", "ruby", "-e", "require 'steep'"])
        .current_dir(ROOT)
        .status()
        .is_ok_and(|s| s.success());
    if !available {
        eprintln!("skipped: the bundle is not installed (run `bundle install`)");
        return;
    }
    let dir = std::env::temp_dir().join(format!("scarp-levels-{}", std::process::id()));
    let mut paths = Vec::new();
    for (name, text) in STEEPFILES {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Steepfile"), text).unwrap();
        paths.push(d.join("Steepfile").to_string_lossy().into_owned());
    }
    let out = Command::new("bundle")
        .args(["exec", "ruby", "test/support/steep_levels.rb"])
        .args(&paths)
        .current_dir(ROOT)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let steep = String::from_utf8(out.stdout).unwrap();
    let scarp: String = paths.iter().map(|p| ours(p, Path::new(p))).collect();
    std::fs::remove_dir_all(&dir).ok();
    assert!(steep.lines().count() >= 7 * TABLE.len());
    for (s, o) in steep.lines().zip(scarp.lines()) {
        assert_eq!(s, o, "steep (left) and scarp (right) differ");
    }
    assert_eq!(steep.lines().count(), scarp.lines().count());
}
