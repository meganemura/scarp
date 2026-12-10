//! `scarp check`: the files of every target, their diagnostics, and the two outputs of
//! `steep check`, the console report and `--save-expectations`.

use std::collections::HashMap;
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

/// Every file with its diagnostics. A signature file gets the diagnostics
/// of the target that owns it; a Ruby file gets none yet, because Ruby
/// files are not type checked.
pub fn check(project: &Steepfile, rbs_dir: &Path) -> Result<Vec<Checked>, String> {
    let mut signature_diagnostics: HashMap<String, Vec<Diagnostic>> = HashMap::new();
    for i in 0..project.targets.len() {
        signature_diagnostics.extend(crate::signature::service::target_diagnostics(
            project, i, rbs_dir,
        )?);
    }
    let owners: HashMap<String, usize> = crate::signature::service::signature_paths(project)
        .into_iter()
        .collect();
    Ok(files(project)
        .into_iter()
        .map(|(target, path, signature)| {
            let diagnostics = if signature && owners.get(&path) == Some(&target) {
                signature_diagnostics
                    .get(&path)
                    .cloned()
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Checked { path, diagnostics }
        })
        .collect())
}

/// The rbs gem 4.2.0 whose `core/` and `stdlib/` Steep loads: `SCARP_RBS_DIR`,
/// or the gem Ruby finds. scarp does not ship the signatures itself yet.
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
    let checked = check(&project, &rbs_dir()?)?;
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
