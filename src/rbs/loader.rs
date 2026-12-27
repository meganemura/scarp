//! `RBS::EnvironmentLoader` and `RBS::Repository` of the rbs gem 4.3.0:
//! which signature files make up an environment. The core directory, the
//! libraries named (each with the dependencies its `manifest.yaml` lists),
//! an rbs collection's libraries, and the project's own paths, read in the
//! gem's order. A library is the `sig/` directory of the installed gem of
//! its name when there is one (`gem_sig_path`, through `gems::Gems`), and
//! otherwise the repository's.
//!
//! Steep's `Target.construct_env_loader` is here too (`for_target`), as it
//! only turns a target's library options into a loader.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::convert::{ParseError, parse_signature_in};
use super::env::{Environment, SourceFile};
use super::errors::RbsError;
use super::gems::Gems;
use crate::yaml::Yaml;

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
    /// `Collection::Config::CollectionNotAvailable`: the lockfile names libraries that are
    /// not installed. Steep installs them then; scarp does not reach the network.
    CollectionNotAvailable {
        lockfile: PathBuf,
    },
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
    /// `Repository.default`, the rbs gem's own `stdlib/`, which `Sources::Stdlib` reads
    /// whatever repository the loader has.
    pub stdlib: Repository,
    /// The installed gems `gem_sig_path` finds.
    pub gems: Gems,
    pub libs: Vec<Library>,
    pub dirs: Vec<PathBuf>,
}

/// `manifest.yaml`'s `dependencies`, read as `Sources::Base#dependencies_of` reads them.
fn manifest_dependencies(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path.join("manifest.yaml")) else {
        return vec![];
    };
    let Ok(manifest) = crate::yaml::parse(&text) else {
        return vec![];
    };
    manifest
        .get("dependencies")
        .map(Yaml::as_seq)
        .unwrap_or_default()
        .iter()
        .filter_map(|d| d.get("name").and_then(Yaml::as_str).map(str::to_string))
        .collect()
}

/// A library of an rbs collection lockfile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedLibrary {
    pub name: String,
    pub version: String,
    /// The source entry: its `type` and the fields of that type.
    pub source: Yaml,
}

/// `Collection::Config::Lockfile`.
#[derive(Clone, Debug)]
pub struct CollectionLockfile {
    pub lockfile_path: PathBuf,
    /// `path:`, relative to the lockfile's directory.
    pub path: PathBuf,
    pub gems: Vec<LockedLibrary>,
}

impl CollectionLockfile {
    /// `Lockfile.from_lockfile`.
    pub fn read(lockfile_path: &Path) -> Result<CollectionLockfile, String> {
        let text = std::fs::read_to_string(lockfile_path).map_err(|e| e.to_string())?;
        let data = crate::yaml::parse(&text).map_err(|e| e.to_string())?;
        let path = data
            .get("path")
            .and_then(Yaml::as_str)
            .ok_or("the lockfile has no path")?;
        let mut gems = Vec::new();
        for gem in data.get("gems").map(Yaml::as_seq).unwrap_or_default() {
            let field = |k: &str| gem.get(k).and_then(Yaml::as_str).map(str::to_string);
            let (Some(name), Some(version), Some(source)) =
                (field("name"), field("version"), gem.get("source"))
            else {
                return Err("a gem of the lockfile has no name, version, or source".into());
            };
            gems.push(LockedLibrary {
                name,
                version,
                source: source.clone(),
            });
        }
        Ok(CollectionLockfile {
            lockfile_path: lockfile_path.to_path_buf(),
            path: PathBuf::from(path),
            gems,
        })
    }

    /// `fullpath`: the directory the collection is installed in.
    pub fn fullpath(&self) -> PathBuf {
        self.lockfile_path
            .parent()
            .unwrap_or(Path::new("."))
            .join(&self.path)
    }

    fn source_type(gem: &LockedLibrary) -> &str {
        gem.source.get("type").and_then(Yaml::as_str).unwrap_or("")
    }

    /// `check_rbs_availability!`: a git library's metadata records the same library, and a
    /// local one is linked.
    pub fn available(&self) -> bool {
        let full = self.fullpath();
        if !full.exists() {
            return false;
        }
        self.gems.iter().all(|gem| {
            let dir = full.join(&gem.name).join(&gem.version);
            match Self::source_type(gem) {
                "git" => {
                    let Ok(text) = std::fs::read_to_string(dir.join(".rbs_meta.yaml")) else {
                        return false;
                    };
                    let Ok(meta) = crate::yaml::parse(&text) else {
                        return false;
                    };
                    let data = Yaml::Map(vec![
                        ("name".into(), Yaml::Str(gem.name.clone())),
                        ("version".into(), Yaml::Str(gem.version.clone())),
                        ("source".into(), gem.source.clone()),
                    ]);
                    data.same(&meta)
                }
                "local" => {
                    std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink())
                }
                _ => true,
            }
        })
    }
}

/// `Collection::Config.to_lockfile_path`: `x.yaml` locks in `x.lock.yaml`.
pub fn lockfile_path_of(config_path: &Path) -> PathBuf {
    let ext = config_path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let stem = config_path.with_extension("");
    PathBuf::from(format!("{}.lock{ext}", stem.display()))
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
        super::gem_version::follow(rbs_dir);
        let mut repository = Repository::default();
        repository.add(rbs_dir.join("stdlib"));
        Loader {
            core_root: Some(rbs_dir.join("core")),
            stdlib: repository.clone(),
            repository,
            gems: Gems::default(),
            libs: vec![],
            dirs: vec![],
        }
    }

    /// `EnvironmentLoader.new(core_root: loader.core_root)`: the core this loader reads and
    /// nothing else, which Steep falls back to when a library does not parse.
    pub fn core_only(&self, rbs_dir: &Path) -> Loader {
        let mut loader = Loader::new(rbs_dir);
        loader.core_root = self.core_root.clone();
        loader
    }

    /// Steep's `Target.construct_env_loader`: the repository and the core of a target's
    /// library options (paths absolute already), its libraries, and its collection.
    pub fn for_target(
        rbs_dir: &Path,
        gems: Gems,
        options: &TargetLibraries<'_>,
    ) -> Result<Loader, LoadError> {
        let mut loader = Loader::new(rbs_dir);
        loader.gems = gems;
        // `Repository.new(no_stdlib: customized_stdlib?)`.
        loader.repository = Repository::default();
        match options.stdlib_root {
            Some(stdlib) => loader.repository.add(stdlib.to_path_buf()),
            None => loader.repository.add(rbs_dir.join("stdlib")),
        }
        for path in options.repo_paths {
            loader.repository.add(path.clone());
        }
        if options.stdlib_root.is_some() {
            loader.core_root = options.core_root.map(Path::to_path_buf);
        }
        for lib in options.libraries {
            let (name, version) = match lib.split_once(':') {
                Some((n, v)) => (n, Some(v)),
                None => (lib.as_str(), None),
            };
            loader.add_library(name, version);
        }
        if let Some(lockfile) = options.collection {
            loader.add_collection(lockfile)?;
        }
        Ok(loader)
    }

    /// `add_collection`.
    pub fn add_collection(&mut self, lockfile: &CollectionLockfile) -> Result<(), LoadError> {
        if !lockfile.available() {
            return Err(LoadError::CollectionNotAvailable {
                lockfile: lockfile.lockfile_path.clone(),
            });
        }
        self.repository.add(lockfile.fullpath());
        for gem in &lockfile.gems {
            let mut version = gem.version.clone();
            if CollectionLockfile::source_type(gem) == "rubygems"
                && self.gems.sig_path(&gem.name, Some(&version)).is_none()
            {
                // The gem allows loading another version than the locked one.
                if let Some((spec, _)) = self.gems.sig_path(&gem.name, None) {
                    version = spec.version;
                }
            }
            let lib = Library {
                name: gem.name.clone(),
                version: Some(version),
            };
            if !self.libs.contains(&lib) {
                self.libs.push(lib);
            }
        }
        Ok(())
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
        // `resolve_dependencies`: the first of the gem's own signatures and the rbs gem's
        // stdlib that has the library gives its manifest.
        let manifest = match self.gems.sig_path(name, version) {
            Some((_, sig)) => Some(sig),
            None => self.stdlib.lookup(name, version),
        };
        if let Some(path) = manifest {
            for dep in manifest_dependencies(&path) {
                self.add_library(&dep, None);
            }
        }
    }

    pub fn has_library(&self, name: &str, version: Option<&str>) -> bool {
        self.gems.sig_path(name, version).is_some()
            || self.repository.lookup(name, version).is_some()
    }

    /// `each_dir`'s choice for a library: the gem's own `sig/` first.
    fn library_dir(&self, lib: &Library) -> Option<PathBuf> {
        match self.gems.sig_path(&lib.name, lib.version.as_deref()) {
            Some((_, sig)) => Some(sig),
            None => self.repository.lookup(&lib.name, lib.version.as_deref()),
        }
    }

    /// `each_dir` as `load` meets it, after adding `stringio`: the core directory (`None`),
    /// each library's directory, and each path the loader was given (`None`).
    pub fn each_dir(&mut self) -> Result<Vec<(Option<Library>, PathBuf)>, LoadError> {
        // For migrating stringio to stdlib, as the gem does.
        if self.core_root.is_some() && !self.libs.iter().any(|l| l.name == "stringio") {
            self.add_library("stringio", None);
        }
        let mut dirs: Vec<(Option<Library>, PathBuf)> = Vec::new();
        if let Some(core) = &self.core_root {
            dirs.push((None, core.clone()));
        }
        for lib in &self.libs {
            match self.library_dir(lib) {
                Some(p) => dirs.push((Some(lib.clone()), p)),
                None => return Err(LoadError::UnknownLibrary(lib.clone())),
            }
        }
        for d in &self.dirs {
            dirs.push((None, d.clone()));
        }
        Ok(dirs)
    }

    /// The files `load` reads, in its order, each once.
    pub fn signature_files(&mut self) -> Result<Vec<PathBuf>, LoadError> {
        let own = self.dirs.len();
        let all = self.each_dir()?;
        let library_count = all.len() - own;
        // A library's hidden `_*` directories are skipped; a project path's are read.
        let dirs = all
            .into_iter()
            .enumerate()
            .map(|(i, (_, dir))| (dir, i < library_count));
        let mut seen = crate::hashed::HashSet::default();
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
        let paths = self.signature_files()?;
        Self::load_files(&paths, env)
    }

    /// The second half of `load`: reads `paths`, which `signature_files` listed, into `env`.
    /// `load_texts` of files another environment holds.
    pub fn load_again(files: &[Arc<SourceFile>], env: &mut Environment) -> Result<(), LoadError> {
        for file in files {
            Self::load_texts(
                std::slice::from_ref(&file.path),
                std::slice::from_ref(&file.text),
                env,
            )?;
        }
        Ok(())
    }

    /// `load_files` with each file's text already read.
    pub fn load_texts(
        paths: &[PathBuf],
        texts: &[String],
        env: &mut Environment,
    ) -> Result<(), LoadError> {
        for (path, text) in paths.iter().zip(texts) {
            let sig = parse_signature_in(text, env.files.len() as u32).map_err(|error| {
                LoadError::Parse {
                    path: path.clone(),
                    error,
                }
            })?;
            env.add_source(SourceFile::new(path.clone(), text.clone()), sig)
                .map_err(LoadError::Environment)?;
        }
        Ok(())
    }

    pub fn load_files(paths: &[PathBuf], env: &mut Environment) -> Result<(), LoadError> {
        for path in paths {
            let (file, sig) = read_signature(path, env.files.len())?;
            env.add_source(file, sig).map_err(LoadError::Environment)?;
        }
        Ok(())
    }
}

/// What a target's libraries are found in: the rbs gem's directory, for its `core/` and
/// `stdlib/`, and the installed gems.
#[derive(Clone, Debug)]
pub struct LibrarySources {
    pub rbs_dir: PathBuf,
    pub gems: Gems,
}

/// A target's library options with their paths made absolute, as `for_target` takes them.
pub struct TargetLibraries<'a> {
    pub libraries: &'a [String],
    pub repo_paths: &'a [PathBuf],
    pub core_root: Option<&'a Path>,
    pub stdlib_root: Option<&'a Path>,
    pub collection: Option<&'a CollectionLockfile>,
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
