//! `scarp stats`: `steep stats --format=csv`, the count of typed, untyped, and erroneous method
//! calls in each Ruby file, by the same definition (`Services::StatsCalculator`): a call whose
//! `MethodCall` is `Typed` (or `Special`), `Untyped` (its receiver is `untyped`), or `Error` and
//! `NoMethodError`.
//!
//! The boundary: it runs `check` with the file facts recorded and prints them. Rows come in the
//! order `steep stats` collects them from its workers (`TypeCheckWorker#stats_result`): worker
//! by worker, target by target within a worker, and each Ruby file the target could own and
//! the worker is assigned for that target, in the order the files were loaded.

use std::path::PathBuf;

use crate::json_facts::RubyFacts;
use crate::services::path_assignment;

pub struct Options {
    pub steepfile: PathBuf,
    pub jobs: crate::jobs_option::JobsOption,
}

/// `CSV.generate`'s quoting: a field with a comma, a quote, or a line break is quoted.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// One row of `CSVPrinter#print`.
fn row(target: &str, path: &str, facts: Option<&RubyFacts>) -> String {
    let cells: Vec<String> = match facts.and_then(|f| f.stats) {
        Some(s) => {
            let total = s.typed + s.untyped + s.error;
            // `(typed.to_f / total * 100).to_i`, and 100 for a file without calls.
            let percent = if total == 0 {
                100
            } else {
                (s.typed as f64 / total as f64 * 100.0) as i64
            };
            vec![
                csv_field(target),
                csv_field(path),
                "success".into(),
                s.typed.to_string(),
                s.untyped.to_string(),
                total.to_string(),
                percent.to_string(),
            ]
        }
        None => vec![
            csv_field(target),
            csv_field(path),
            "error".into(),
            "0".into(),
            "0".into(),
            "0".into(),
            "0".into(),
        ],
    };
    cells.join(",")
}

/// The CSV text `steep stats --format=csv` prints with `workers` type check workers.
pub fn csv(
    project: &crate::project::Steepfile,
    checked: &[crate::check::Checked],
    workers: usize,
) -> String {
    let workers = workers.max(1);
    let mut facts: std::collections::HashMap<&str, &RubyFacts> = std::collections::HashMap::new();
    for c in checked {
        if let Some(f) = &c.facts {
            facts.entry(c.path.as_str()).or_insert(f);
        }
    }
    // Every Ruby file of the project, in the order the type check service loaded them.
    let ruby: Vec<String> = crate::check::ruby_paths(project)
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    let mut out = String::from("Target,File,Status,Typed calls,Untyped calls,All calls,Typed %\n");
    for worker in 0..workers {
        for target in &project.targets {
            for path in &ruby {
                if !target.owns_source(path) {
                    continue;
                }
                let absolute = path_assignment::absolute_path(&project.base_dir, path);
                let key = path_assignment::stringify(&target.name, &absolute);
                if path_assignment::index_for(&key, workers) != worker {
                    continue;
                }
                out.push_str(&row(&target.name, path, facts.get(path.as_str()).copied()));
                out.push('\n');
            }
        }
    }
    out
}

pub fn run(options: &Options) -> Result<i32, String> {
    let project = crate::project::steepfile::load(&options.steepfile).map_err(|e| e.to_string())?;
    crate::signature::service::LEAVE_TO_EXIT.store(true, std::sync::atomic::Ordering::Relaxed);
    let sources = crate::check::library_sources()?;
    crate::json_facts::set_recording(true);
    let workers = options.jobs.jobs_count_value();
    let checked = crate::check::check(
        &project,
        &sources,
        &crate::construction::checker::Checker,
        workers,
    )?;
    eprintln!("# Calculating stats:");
    eprintln!();
    // `CSVPrinter` prints the generated text with `puts`, which adds no second newline.
    print!("{}", csv(&project, &checked, workers));
    Ok(0)
}
