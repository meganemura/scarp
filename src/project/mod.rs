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
        self.paths_named(base_dir, &[])
    }

    /// `paths` with the command's paths, when there are any, globbed in place of the patterns.
    /// A directory among them gives its files even where no pattern takes them, as in Steep.
    pub fn paths_named(&self, base_dir: &Path, named: &[String]) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for pat in if named.is_empty() {
            self.patterns
        } else {
            named
        } {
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

impl steepfile::Group {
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

impl Target {
    /// `possible_source_file?`: the target, through one of its groups or its own patterns,
    /// takes `path` as Ruby code.
    pub fn owns_source(&self, path: &str) -> bool {
        self.groups.iter().any(|g| g.source_pattern().matches(path))
            || self.source_pattern().matches(path)
    }

    /// `possible_signature_file?`.
    pub fn owns_signature(&self, path: &str) -> bool {
        self.groups
            .iter()
            .any(|g| g.signature_pattern().matches(path))
            || self.signature_pattern().matches(path)
    }

    /// The code diagnostics configuration a Ruby file of the target is reported with: its
    /// group's, as `group_for_source_path` finds the group, or the target's.
    pub fn ruby_config_for(&self, path: &str) -> &crate::diagnostic::RubyConfig {
        self.groups
            .iter()
            .find(|g| g.source_pattern().matches(path))
            .map(|g| &g.ruby_config)
            .unwrap_or(&self.ruby_config)
    }

    /// `FileLoader#each_path_in_target`: each group's Ruby and signature files, then the
    /// target's own, each path once; `true` marks a signature pattern's path.
    pub fn paths_in_target(&self, base_dir: &Path) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = Vec::new();
        let mut add = |paths: Vec<PathBuf>, signature: bool| {
            for p in paths {
                let p = p.to_string_lossy().into_owned();
                if !out.iter().any(|(q, _)| *q == p) {
                    out.push((p, signature));
                }
            }
        };
        for g in &self.groups {
            add(g.source_pattern().paths(base_dir), false);
            add(g.signature_pattern().paths(base_dir), true);
        }
        add(self.source_pattern().paths(base_dir), false);
        add(self.signature_pattern().paths(base_dir), true);
        out
    }
}
