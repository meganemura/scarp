//! `scarp stats`: `steep stats --format=csv`, the count of typed, untyped, and erroneous method
//! calls in each Ruby file, by the same definition (`Services::StatsCalculator`): a call whose
//! `MethodCall` is `Typed` (or `Special`), `Untyped` (its receiver is `untyped`), or `Error` and
//! `NoMethodError`.
//!
//! The boundary: it runs `check` with the file facts recorded and prints them, one row for each
//! Ruby file, sorted by path (`Master#stats_result`).

use std::path::PathBuf;

use crate::json_facts::RubyFacts;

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

/// The CSV text `steep stats --format=csv`.
pub fn csv(project: &crate::project::Steepfile, checked: &[crate::check::Checked]) -> String {
    let mut facts: std::collections::HashMap<&str, &RubyFacts> = std::collections::HashMap::new();
    for c in checked {
        if let Some(f) = &c.facts {
            facts.entry(c.path.as_str()).or_insert(f);
        }
    }
    // `Master#stats_result`: one row a file, of the target that checks it, sorted by path.
    let mut ruby = crate::check::ruby_paths(project);
    ruby.sort();
    let mut out = String::from("Target,File,Status,Typed calls,Untyped calls,All calls,Typed %\n");
    for (path, target) in &ruby {
        let target = &project.targets[*target].name;
        out.push_str(&row(target, path, facts.get(path.as_str()).copied()));
        out.push('\n');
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
    print!("{}", csv(&project, &checked));
    Ok(0)
}
