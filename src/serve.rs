//! `scarp serve`: a resident type checker that one Steep worker process talks to, so the
//! worker keeps its master, its Steepfile, its LSP plumbing, and its output, and hands only the
//! type check of each Ruby file to scarp. PROTOTYPE, for the study in `docs/hybrid-steep.md`;
//! the Ruby side of the study, `scarp_typecheck.rb`, is described in `docs/hybrid-steep.md`.
//!
//! One server stands for one Steep worker: it numbers fresh type variables from 0 and keeps
//! one definition table, shape cache, and subtyping cache per target for its whole life, as a
//! worker process does. Fed the worker's files in the worker's order, it prints the same
//! names (`T(356)`) the worker would.
//!
//! The protocol is line framed, so no JSON parser is needed on this side. A request is
//!
//! ```text
//! ruby <target> <path> <bytes>\n<the file's text, that many bytes>
//! signature <target> <path>\n
//! ping\n
//! ```
//!
//! and each answer is one line of JSON: `{"diagnostics":[...]}` with each diagnostic's
//! `code`, `message`, and zero-based LSP `start` and `end`, or `{"error":"..."}`.
//! `<path>` is relative to the Steepfile's directory and holds no space.

use std::io::{BufRead, Read, Write};

use crate::diagnostic::Diagnostic;
use crate::project::{Steepfile, steepfile};
use crate::services::type_check::{self, RubyChecker};
use crate::signature::service::TargetLoad;
use crate::types::Ty;
use crate::types::subtyping::cache::Cache;

/// A target's file checked with its subtyping cache.
type CheckRuby<'x> = Box<dyn FnMut(&[u8], &str, &mut Cache) -> Vec<Diagnostic> + 'x>;
type Validate<'x> = Box<dyn Fn(&str, &mut Cache) -> Vec<Diagnostic> + 'x>;

struct Work<'x> {
    check_ruby: CheckRuby<'x>,
    validate: Validate<'x>,
    cache: Cache,
}

pub fn run(steepfile_path: &std::path::Path) -> Result<i32, String> {
    let project = steepfile::load(steepfile_path).map_err(|e| e.to_string())?;
    let sources = crate::check::library_sources()?;
    crate::signature::service::keep_libraries();
    let loads: Vec<TargetLoad> = (0..project.targets.len())
        .map(|i| crate::signature::service::load_target(&project, i, &sources))
        .collect::<Result<_, _>>()?;
    crate::signature::service::stop_keeping_libraries();
    Ty::swap_fresh_counter(0);
    let ruby = crate::construction::checker::Checker;
    build(&project, &loads, &ruby, 0, Vec::new())?;
    Ok(0)
}

/// Builds each target's hierarchy inside the previous one's, so each lives as long as the
/// loop over requests, which runs once every target is built.
fn build<'x>(
    project: &'x Steepfile,
    loads: &'x [TargetLoad],
    ruby: &'x dyn RubyChecker,
    index: usize,
    work: Vec<Option<Work<'_>>>,
) -> Result<(), String> {
    if index == project.targets.len() {
        return serve(project, work);
    }
    let TargetLoad::Loaded(env) = &loads[index] else {
        let mut work = work;
        work.push(None);
        return build(project, loads, ruby, index + 1, work);
    };
    let target = &project.targets[index];
    env.with_target(|loaded| {
        let hierarchy = loaded.hierarchy;
        let factory = hierarchy.factory();
        let mut type_check = ruby.for_target(hierarchy);
        let loaded = &loaded;
        let mut work: Vec<Option<Work<'_>>> = work;
        work.push(Some(Work {
            check_ruby: Box::new(move |code, path, cache| {
                type_check::check_file(
                    code,
                    path,
                    &factory,
                    &mut |source| type_check(source, cache),
                    target.ruby_config_for(path),
                )
            }),
            validate: Box::new(move |path, cache| loaded.validate_signature(path, cache)),
            cache: Cache::default(),
        }));
        build(project, loads, ruby, index + 1, work)
    })
}

fn serve(project: &Steepfile, mut work: Vec<Option<Work<'_>>>) -> Result<(), String> {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let stdout = std::io::stdout();
    let mut output = std::io::BufWriter::new(stdout.lock());
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(());
        }
        let words: Vec<&str> = line.trim_end_matches('\n').split(' ').collect();
        let answer = match words.as_slice() {
            ["ping"] => "{\"pong\":true}".to_string(),
            ["ruby", target, path, bytes] => {
                let n: usize = bytes.parse().map_err(|_| format!("bad length {bytes}"))?;
                let mut code = vec![0u8; n];
                input.read_exact(&mut code).map_err(|e| e.to_string())?;
                match target_work(project, &mut work, target) {
                    Some(w) => diagnostics(&(w.check_ruby)(&code, path, &mut w.cache)),
                    None => "{\"diagnostics\":[]}".to_string(),
                }
            }
            ["signature", target, path] => match target_work(project, &mut work, target) {
                Some(w) => diagnostics(&(w.validate)(path, &mut w.cache)),
                None => "{\"diagnostics\":[]}".to_string(),
            },
            _ => {
                let mut out = String::from("{\"error\":");
                crate::json_output::string(&mut out, line.trim_end());
                out.push('}');
                out
            }
        };
        output
            .write_all(answer.as_bytes())
            .and_then(|()| output.write_all(b"\n"))
            .and_then(|()| output.flush())
            .map_err(|e| e.to_string())?;
    }
}

fn target_work<'w, 'x>(
    project: &Steepfile,
    work: &'w mut [Option<Work<'x>>],
    name: &str,
) -> Option<&'w mut Work<'x>> {
    let index = project.targets.iter().position(|t| t.name == name)?;
    work[index].as_mut()
}

fn diagnostics(ds: &[Diagnostic]) -> String {
    let mut out = String::from("{\"diagnostics\":[");
    for (i, d) in ds.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"code\":");
        crate::json_output::string(&mut out, &d.code);
        out.push_str(",\"message\":");
        crate::json_output::string(&mut out, &d.message);
        out.push_str(&format!(
            ",\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}",
            d.start.line, d.start.character, d.end.line, d.end.character
        ));
    }
    out.push_str("]}");
    out
}

/// Full project requests for clients that edit signatures. Each request gets
/// a new project, including its Ruby workers, so edits to ancestors, groups
/// or files outside the edited target are visible. Only resolved libraries
/// with identical paths and bytes can survive a request.
pub fn checks() -> Result<(), String> {
    use crate::check::{FileSelection, Options, Validation};
    use std::path::PathBuf;
    let mut jobs = crate::jobs_option::JobsOption::default();
    jobs.setup_for_ci(std::env::var_os("CI").is_some());
    let mut options = Options {
        steepfile: PathBuf::from("Steepfile"),
        with_expectations: None,
        save_expectations: None,
        expressions: Vec::new(),
        github: false,
        severity_level: Some(crate::diagnostic::Level::Warning),
        jobs,
        json: true,
        output: None,
        calls: true,
        results: true,
        fixes: true,
        exact_joins: true,
        untyped_answers: Default::default(),
        selection: FileSelection::default(),
    };
    crate::signature::service::reuse_libraries();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    writeln!(out, "ready").and_then(|_| out.flush()).map_err(|e| e.to_string())?;
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let fields: Vec<_> = line.split('\t').collect();
        let (fields, filter) = match fields.as_slice() {
            ["skip", _, _, path] if std::path::Path::new(path).is_absolute() => (
                &fields[..3],
                Some(crate::check::CallFilter::read(std::path::Path::new(path))?),
            ),
            other => (other, None),
        };
        let [mode, root, output] = fields else {
            return Err("expected validation, root and output".into());
        };
        options.selection.validation = match *mode {
            "skip" => Validation::Skip,
            "group" => Validation::Group,
            _ => return Err("unknown validation mode".into()),
        };
        if !std::path::Path::new(root).is_absolute() || !std::path::Path::new(output).is_absolute() {
            return Err("expected absolute paths".into());
        }
        // This dedicated process handles one project at a time, and all
        // workers have joined before the next directory is installed.
        std::env::set_current_dir(root).map_err(|e| e.to_string())?;
        options.output = Some(PathBuf::from(output));
        let status = crate::check::run_check(&options, false, filter.as_ref())?;
        writeln!(out, "{status}").and_then(|_| out.flush()).map_err(|e| e.to_string())?;
    }
    Ok(())
}
