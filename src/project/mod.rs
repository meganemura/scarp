//! A project as a Steepfile describes it: targets, and the files each target checks.

pub mod glob;
pub mod steepfile;

use std::path::{Path, PathBuf};

pub use steepfile::{Steepfile, Target};

/// Steep's `Project::Pattern`: patterns plus their directory-prefix form, matched with
/// `File.fnmatch(..., FNM_PATHNAME)`.
pub struct Pattern<'a> {
    patterns: &'a [String],
    ignores: &'a [String],
    ext: &'static str,
}

fn prefix_of(pat: &str) -> String {
    if pat == "." || pat == "./" {
        String::new()
    } else {
        let p = pat.strip_prefix("./").unwrap_or(pat);
        format!("{}/", p.strip_suffix('/').unwrap_or(p))
    }
}

impl Pattern<'_> {
    fn test(&self, path: &str, pats: &[String]) -> bool {
        pats.iter().any(|p| glob::fnmatch_pathname(p, path))
            || pats
                .iter()
                .any(|p| glob::fnmatch_pathname(&format!("{}**/*{}", prefix_of(p), self.ext), path))
    }

    pub fn matches(&self, path: &str) -> bool {
        self.test(path, self.patterns) && !self.test(path, self.ignores)
    }

    /// Steep's `FileLoader#each_path_in_patterns`: paths relative to `base_dir`, in its order.
    pub fn paths(&self, base_dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for pat in self.patterns {
            for found in glob::glob(base_dir, pat) {
                let full = base_dir.join(&found);
                if full.is_file() {
                    let rel = normalize(&found);
                    if self.matches(&rel) {
                        out.push(PathBuf::from(rel));
                    }
                } else {
                    let mut files = glob::glob(&full, &format!("**/*{}", self.ext));
                    files.sort();
                    for f in files {
                        if full.join(&f).is_file() {
                            let rel = normalize(&found.join(&f));
                            if !self.test(&rel, self.ignores) {
                                out.push(PathBuf::from(rel));
                            }
                        }
                    }
                }
            }
        }
        out
    }
}

/// `relative_path_from` gives a clean path: no `./` segments.
fn normalize(p: &Path) -> String {
    let parts: Vec<String> = p
        .components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

impl Target {
    pub fn source_pattern(&self) -> Pattern<'_> {
        Pattern {
            patterns: &self.sources,
            ignores: &self.ignored_sources,
            ext: ".rb",
        }
    }

    pub fn signature_pattern(&self) -> Pattern<'_> {
        Pattern {
            patterns: &self.signatures,
            ignores: &self.ignored_signatures,
            ext: ".rbs",
        }
    }
}
