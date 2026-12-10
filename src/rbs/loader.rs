//! `RBS::EnvironmentLoader` and `RBS::Repository` of the rbs gem 4.2.0:
//! which signature files make up an environment. The core directory, the
//! stdlib libraries named (each with the dependencies its `manifest.yaml`
//! lists), and the project's own paths, read in the gem's order.
//!
//! Only the repositories given are searched: the gem also looks for a
//! `sig/` directory in an installed gem of the library's name, and scarp
//! does not look at installed gems.

use std::path::{Path, PathBuf};

use super::convert::{ParseError, parse_signature_in};
use super::env::{Environment, SourceFile};
use super::errors::RbsError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Library {
    pub name: String,
    pub version: Option<String>,
}

#[derive(Debug)]
pub enum LoadError {
    /// `EnvironmentLoader::UnknownLibraryError`.
    UnknownLibrary(Library),
    /// `RBS::ParsingError`, in the file at `path`.
    Parse {
        path: PathBuf,
        error: ParseError,
    },
    Io {
        path: PathBuf,
        message: String,
    },
    /// An error the environment raises while it takes the file in.
    Environment(Box<RbsError>),
}

/// `RBS::Repository`: directories of `<name>/<version>/` signature sets.
#[derive(Clone, Debug, Default)]
pub struct Repository {
    pub dirs: Vec<PathBuf>,
}

/// A version as `Gem::Version` compares release versions: numeric segments.
fn version_key(v: &str) -> Option<Vec<u64>> {
    v.split('.').map(|s| s.parse::<u64>().ok()).collect()
}

impl Repository {
    pub fn add(&mut self, dir: PathBuf) {
        self.dirs.push(dir);
    }

    /// The release versions a library has, sorted, with their paths. A later
    /// directory's path replaces an earlier one's for the same version.
    fn versions(&self, name: &str) -> Vec<(Vec<u64>, PathBuf)> {
        let mut out: Vec<(Vec<u64>, PathBuf)> = Vec::new();
        for dir in &self.dirs {
            let gem = dir.join(name);
            let Ok(rd) = std::fs::read_dir(&gem) else {
                continue;
            };
            let mut children: Vec<_> = rd.filter_map(|e| e.ok()).collect();
            children.sort_by_key(|e| e.file_name());
            for child in children {
                let v = child.file_name().to_string_lossy().into_owned();
                if let Some(key) = version_key(&v) {
                    match out.iter_mut().find(|(k, _)| *k == key) {
                        Some(slot) => slot.1 = child.path(),
                        None => out.push((key, child.path())),
                    }
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// `lookup`: the newest version, or the newest not after `version`
    /// (the oldest when all are after it).
    pub fn lookup(&self, name: &str, version: Option<&str>) -> Option<PathBuf> {
        let versions = self.versions(name);
        if versions.is_empty() {
            return None;
        }
        let wanted = version.and_then(version_key);
        let chosen = match wanted {
            None => versions.last(),
            Some(w) => versions
                .iter()
                .rev()
                .find(|(k, _)| *k <= w)
                .or(versions.first()),
        };
        chosen.map(|(_, p)| p.clone())
    }
}

pub struct Loader {
    pub core_root: Option<PathBuf>,
    pub repository: Repository,
    pub libs: Vec<Library>,
    pub dirs: Vec<PathBuf>,
}

/// `manifest.yaml`'s `dependencies`: the `- name: x` lines. The gem reads
/// the file as YAML; every manifest it ships has this one shape.
fn manifest_dependencies(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path.join("manifest.yaml")) else {
        return vec![];
    };
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("- name:"))
        .map(|n| n.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
        .collect()
}

/// `FileFinder.each_file`: a file as itself, a directory's `**/*.rbs`
/// sorted by path; `skip_hidden` leaves out directories named `_*`.
fn each_file(path: &Path, skip_hidden: bool) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    let mut out: Vec<String> = Vec::new();
    fn walk(dir: &Path, rel_hidden: bool, skip_hidden: bool, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().into_owned();
            // A glob without FNM_DOTMATCH skips dot entries.
            if name.starts_with('.') {
                continue;
            }
            let p = e.path();
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.is_dir() {
                walk(&p, rel_hidden || name.starts_with('_'), skip_hidden, out);
            } else if name.ends_with(".rbs") && p.is_file() && !(skip_hidden && rel_hidden) {
                out.push(p.to_string_lossy().into_owned());
            }
        }
    }
    if path.is_dir() {
        walk(path, false, skip_hidden, &mut out);
    }
    out.sort();
    out.into_iter().map(PathBuf::from).collect()
}

impl Loader {
    /// A loader of `<rbs_dir>/core` with `<rbs_dir>/stdlib` as its repository,
    /// as the gem's defaults are its own `core/` and `stdlib/`.
    pub fn new(rbs_dir: &Path) -> Loader {
        let mut repository = Repository::default();
        repository.add(rbs_dir.join("stdlib"));
        Loader {
            core_root: Some(rbs_dir.join("core")),
            repository,
            libs: vec![],
            dirs: vec![],
        }
    }

    /// `add(path:)`: a project's signature file or directory.
    pub fn add_path(&mut self, path: PathBuf) {
        self.dirs.push(path);
    }

    /// `add(library:, version:)`: the library and what its manifest needs.
    pub fn add_library(&mut self, name: &str, version: Option<&str>) {
        let lib = Library {
            name: name.to_string(),
            version: version.map(str::to_string),
        };
        if self.libs.contains(&lib) {
            return;
        }
        self.libs.push(lib);
        // `resolve_dependencies`, from the stdlib source.
        if let Some(path) = self.repository.lookup(name, version) {
            for dep in manifest_dependencies(&path) {
                self.add_library(&dep, None);
            }
        }
    }

    pub fn has_library(&self, name: &str, version: Option<&str>) -> bool {
        self.repository.lookup(name, version).is_some()
    }

    /// The files `load` reads, in its order, each once.
    pub fn signature_files(&mut self) -> Result<Vec<PathBuf>, LoadError> {
        // For migrating stringio to stdlib, as the gem does.
        if self.core_root.is_some() && !self.libs.iter().any(|l| l.name == "stringio") {
            self.add_library("stringio", None);
        }
        let mut dirs: Vec<(PathBuf, bool)> = Vec::new();
        if let Some(core) = &self.core_root {
            dirs.push((core.clone(), true));
        }
        for lib in &self.libs {
            match self.repository.lookup(&lib.name, lib.version.as_deref()) {
                Some(p) => dirs.push((p, true)),
                None => return Err(LoadError::UnknownLibrary(lib.clone())),
            }
        }
        for d in &self.dirs {
            dirs.push((d.clone(), false));
        }
        let mut seen = std::collections::HashSet::new();
        let mut files = Vec::new();
        for (dir, skip_hidden) in dirs {
            for f in each_file(&dir, skip_hidden) {
                if seen.insert(f.clone()) {
                    files.push(f);
                }
            }
        }
        Ok(files)
    }

    /// `load(env:)`: parse each file and add it to `env`.
    pub fn load(&mut self, env: &mut Environment) -> Result<(), LoadError> {
        for path in self.signature_files()? {
            let (file, sig) = read_signature(&path, env.files.len())?;
            env.add_source(file, sig).map_err(LoadError::Environment)?;
        }
        Ok(())
    }
}

/// Reads and parses one file as the environment's file `id`.
pub fn read_signature(
    path: &Path,
    id: usize,
) -> Result<(SourceFile, super::ast::Signature), LoadError> {
    let text = std::fs::read_to_string(path).map_err(|e| LoadError::Io {
        path: path.to_path_buf(),
        message: e.to_string(),
    })?;
    let sig = parse_signature_in(&text, id as u32).map_err(|error| LoadError::Parse {
        path: path.to_path_buf(),
        error,
    })?;
    Ok((SourceFile::new(path.to_path_buf(), text), sig))
}
