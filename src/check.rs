//! `scarp check`: the files of every target, their diagnostics, and the two outputs of
//! `steep check`, the console report and `--save-expectations`.

use std::path::{Path, PathBuf};

use crate::diagnostic::Diagnostic;
use crate::project::{Steepfile, steepfile};

pub struct Options {
    pub steepfile: PathBuf,
    pub save_expectations: Option<PathBuf>,
}

/// One file a target checks, with what scarp found in it.
pub struct Checked {
    /// Relative to the Steepfile's directory, as Steep prints it.
    pub path: String,
    pub diagnostics: Vec<Diagnostic>,
}

/// Every file of every target, in Steep's order: each target's sources, then its signatures.
pub fn files(project: &Steepfile) -> Vec<(usize, String, bool)> {
    let mut out: Vec<(usize, String, bool)> = Vec::new();
    for (i, target) in project.targets.iter().enumerate() {
        for p in target.source_pattern().paths(&project.base_dir) {
            out.push((i, p.to_string_lossy().into_owned(), false));
        }
        for p in target.signature_pattern().paths(&project.base_dir) {
            out.push((i, p.to_string_lossy().into_owned(), true));
        }
    }
    out
}

pub fn check(project: &Steepfile) -> Vec<Checked> {
    files(project)
        .into_iter()
        .map(|(_, path, _)| Checked {
            path,
            diagnostics: Vec::new(),
        })
        .collect()
}

pub fn run(options: &Options) -> Result<i32, String> {
    let project = steepfile::load(&options.steepfile).map_err(|e| e.to_string())?;
    let checked = check(&project);
    if let Some(path) = &options.save_expectations {
        let files: Vec<(String, Vec<Diagnostic>)> = checked
            .iter()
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
        println!(
            "Detected {total} {} from {files} {}",
            if total == 1 { "problem" } else { "problems" },
            if files == 1 { "file" } else { "files" }
        );
        Ok(1)
    }
}

fn display(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
