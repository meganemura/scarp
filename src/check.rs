//! `scarp check`: the files of every target, their diagnostics, and the two outputs of
//! `steep check`, the console report and `--save-expectations`.
//!
//! Each target loads its signatures once; while they are loaded, the target's Ruby files go
//! through `services::type_check` with the target's code diagnostics configuration. The type
//! checker itself is a `RubyChecker`, the type construction (`construction::checker`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::diagnostic::{Diagnostic, Level};
use crate::project::{Steepfile, steepfile};
use crate::rbs::gems::Gems;
use crate::rbs::loader::LibrarySources;
use crate::services::type_check::{self, RubyChecker};
use crate::signature::service::Signatures;

pub struct Options {
    pub steepfile: PathBuf,
    pub save_expectations: Option<PathBuf>,
    /// `--severity-level`; `None` is `hint`, which keeps every diagnostic. Steep's default is
    /// `warning`.
    pub severity_level: Option<Level>,
}

/// One file a target checks, with what scarp found in it.
pub struct Checked {
    /// Relative to the Steepfile's directory, as Steep prints it.
    pub path: String,
    pub diagnostics: Vec<Diagnostic>,
}

/// Every file of every target, in Steep's order (`each_path_in_target`).
pub fn files(project: &Steepfile) -> Vec<(usize, String, bool)> {
    let mut out: Vec<(usize, String, bool)> = Vec::new();
    for (i, target) in project.targets.iter().enumerate() {
        for (p, signature) in target.paths_in_target(&project.base_dir) {
            out.push((i, p, signature));
        }
    }
    out
}

/// The files `save_expectations` writes: those of each target's own patterns
/// (`print_typecheck_result`'s `all_files`). A group's files are checked and printed, but
/// Steep leaves them out of the expectations unless the target's patterns take them too.
pub fn expectation_files(project: &Steepfile) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for target in &project.targets {
        for p in target
            .source_pattern()
            .paths(&project.base_dir)
            .into_iter()
            .chain(target.signature_pattern().paths(&project.base_dir))
        {
            out.insert(p.to_string_lossy().into_owned());
        }
    }
    out
}

/// Every Ruby file of the project with the target that type checks it, as
/// `TargetGroupFiles#add_path` assigns it: a path any target takes as a signature is not
/// Ruby code, and otherwise the first target whose source patterns match owns it.
pub fn ruby_paths(project: &Steepfile) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for target in &project.targets {
        for (p, signature) in target.paths_in_target(&project.base_dir) {
            if signature
                || out.iter().any(|(q, _)| *q == p)
                || project.targets.iter().any(|t| t.owns_signature(&p))
            {
                continue;
            }
            if let Some(owner) = project.targets.iter().position(|t| t.owns_source(&p)) {
                out.push((p, owner));
            }
        }
    }
    out
}

/// Every file with its diagnostics, before the severity level filter. A signature file gets
/// the diagnostics of the target that owns it, and a Ruby file those of the target that
/// checks it.
pub fn check(
    project: &Steepfile,
    sources: &LibrarySources,
    ruby: &dyn RubyChecker,
) -> Result<Vec<Checked>, String> {
    let ruby_owners = ruby_paths(project);
    let mut signature_diagnostics: HashMap<String, Vec<Diagnostic>> = HashMap::new();
    let mut ruby_diagnostics: HashMap<String, Vec<Diagnostic>> = HashMap::new();
    for i in 0..project.targets.len() {
        let target = &project.targets[i];
        let own: Vec<&String> = ruby_owners
            .iter()
            .filter(|(_, owner)| *owner == i)
            .map(|(p, _)| p)
            .collect();
        let mut read_error: Option<String> = None;
        let mut on_signatures = |signatures: Signatures<'_, '_>| {
            // `typecheck_source` with no subtyping reports nothing on a Ruby file (but
            // `LibraryRBSError`, which is not ported).
            let Signatures::Loaded(hierarchy) = signatures else {
                return;
            };
            let factory = hierarchy.factory();
            let mut type_check = ruby.for_target(hierarchy);
            for path in &own {
                let full = project.base_dir.join(path);
                let code = match std::fs::read(&full) {
                    Ok(code) => code,
                    Err(e) => {
                        read_error = Some(format!("cannot read {}: {e}", full.display()));
                        return;
                    }
                };
                let ds = type_check::check_file(
                    &code,
                    path,
                    &factory,
                    &mut *type_check,
                    target.ruby_config_for(path),
                );
                ruby_diagnostics.insert((*path).clone(), ds);
            }
        };
        signature_diagnostics.extend(crate::signature::service::check_target(
            project,
            i,
            sources,
            if own.is_empty() {
                None
            } else {
                Some(&mut on_signatures)
            },
        )?);
        if let Some(e) = read_error {
            return Err(e);
        }
    }
    let owners: HashMap<String, usize> = crate::signature::service::signature_paths(project)
        .into_iter()
        .collect();
    let ruby_owners: HashMap<String, usize> = ruby_owners.into_iter().collect();
    Ok(files(project)
        .into_iter()
        .map(|(target, path, signature)| {
            let (owner, table) = if signature {
                (owners.get(&path), &signature_diagnostics)
            } else {
                (ruby_owners.get(&path), &ruby_diagnostics)
            };
            let diagnostics = if owner == Some(&target) {
                table.get(&path).cloned().unwrap_or_default()
            } else {
                Vec::new()
            };
            Checked { path, diagnostics }
        })
        .collect())
}

/// The rbs gem 4.2.0 whose `core/` and `stdlib/` Steep loads: `SCARP_RBS_DIR`,
/// or the gem Ruby finds. scarp does not ship the signatures itself yet.
/// Where libraries come from when `steep` runs in the working directory: the rbs gem 4.2.0
/// and the gems Ruby has installed, seen through the bundle when there is one.
/// `SCARP_GEM_PATH` (directories joined with `:`) stands for `Gem.path`.
pub fn library_sources() -> Result<LibrarySources, String> {
    let rbs_dir = rbs_dir()?;
    let paths: Vec<PathBuf> = match std::env::var_os("SCARP_GEM_PATH") {
        Some(p) => std::env::split_paths(&p).collect(),
        None => {
            let out = std::process::Command::new("ruby")
                .args(["-e", "print Gem.path.join(%q(\n))"])
                .output()
                .map_err(|e| {
                    format!("cannot run ruby to find the gem paths (set SCARP_GEM_PATH): {e}")
                })?;
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(PathBuf::from)
                .collect()
        }
    };
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    Ok(LibrarySources {
        rbs_dir,
        gems: Gems::discover(paths, &cwd),
    })
}

pub fn rbs_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("SCARP_RBS_DIR") {
        return Ok(PathBuf::from(dir));
    }
    let out = std::process::Command::new("ruby")
        .args([
            "-e",
            "print Gem::Specification.find_by_name(%q(rbs), %q(4.2.0)).full_gem_path",
        ])
        .output()
        .map_err(|e| format!("cannot run ruby to find the rbs gem (set SCARP_RBS_DIR): {e}"))?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(
            "the rbs gem 4.2.0 is not installed (set SCARP_RBS_DIR to its directory)".into(),
        );
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

pub fn run(options: &Options) -> Result<i32, String> {
    let project = steepfile::load(&options.steepfile).map_err(|e| e.to_string())?;
    let mut checked = check(
        &project,
        &library_sources()?,
        &crate::construction::checker::Checker,
    )?;
    // `Drivers::Check#run` drops what the severity level does not keep before anything is
    // printed or saved.
    for c in &mut checked {
        c.diagnostics
            .retain(|d| type_check::keep_diagnostic(d, options.severity_level));
    }
    if let Some(path) = &options.save_expectations {
        let saved = expectation_files(&project);
        let files: Vec<(String, Vec<Diagnostic>)> = checked
            .iter()
            .filter(|c| saved.contains(&c.path))
            .map(|c| (c.path.clone(), c.diagnostics.clone()))
            .collect();
        std::fs::write(path, crate::expectations::to_yaml(&files)).map_err(|e| e.to_string())?;
        println!("Saved expectations in {}...", display(path));
        return Ok(0);
    }
    let total: usize = checked.iter().map(|c| c.diagnostics.len()).sum();
    if total == 0 {
        println!("No type error detected. 🫖");
        Ok(0)
    } else {
        let files = checked.iter().filter(|c| !c.diagnostics.is_empty()).count();
        for c in checked.iter().filter(|c| !c.diagnostics.is_empty()) {
            let text = std::fs::read(project.base_dir.join(&c.path)).unwrap_or_default();
            for d in &c.diagnostics {
                print!("{}", print_diagnostic(&c.path, &text, d));
                println!();
            }
        }
        println!(
            "Detected {total} {} from {files} {}",
            if total == 1 { "problem" } else { "problems" },
            if files == 1 { "file" } else { "files" }
        );
        Ok(1)
    }
}

/// `DiagnosticPrinter::CodeFormatter#print` without colors, as Rainbow prints when the output
/// is not a terminal. `text` is the file as read; the source line is cut in characters.
pub fn print_diagnostic(path: &str, text: &[u8], d: &Diagnostic) -> String {
    let mut out = String::new();
    let mut lines = d.message.split('\n');
    let header = lines.next().unwrap_or("");
    let rest: Vec<&str> = lines.collect();
    let severity = match d.severity {
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Information => "information",
        Level::Hint => "hint",
    };
    out.push_str(&format!(
        "{path}:{}:{}: [{severity}] {header}\n",
        d.start.line + 1,
        d.start.character
    ));
    for line in &rest {
        out.push_str(&format!("│ {line}\n"));
    }
    if !rest.is_empty() {
        out.push_str("│\n");
    }
    out.push_str(&format!("│ Diagnostic ID: {}\n", d.code));
    out.push_str("│\n");
    // `RBS::Buffer#lines`: each line without its newline.
    let content = String::from_utf8_lossy(text);
    let source_lines: Vec<&str> = content
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let line: Vec<char> = source_lines
        .get(d.start.line)
        .map(|l| l.chars().collect())
        .unwrap_or_default();
    let cut = |a: usize, b: usize| -> String {
        line[a.min(line.len())..b.min(line.len())].iter().collect()
    };
    let leading = cut(0, d.start.character);
    let (subject, trailing) = if d.start.line == d.end.line {
        (
            cut(d.start.character, d.end.character.max(d.start.character)),
            cut(d.end.character, line.len()),
        )
    } else {
        (cut(d.start.character, line.len()), String::new())
    };
    out.push_str(&format!("└ {leading}{subject}{trailing}\n"));
    out.push_str(&format!(
        "  {}{}\n",
        " ".repeat(leading.chars().count()),
        "~".repeat(subject.chars().count())
    ));
    out
}

fn display(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
