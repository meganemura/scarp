//! `Steep::Services::SignatureService`, as `steep check` drives it through
//! `TypeCheckService`: one environment per target, built from the rbs
//! gem's core and the target's libraries, then the signature files of the
//! target and of every target not marked `unreferenced!`. Its status says
//! what the target's signature files report:
//!
//! - a file that does not parse makes every parse error the only report
//!   (`SyntaxErrorStatus`);
//! - a duplicated declaration, a generic parameter mismatch, or an error
//!   in a class's direct ancestors makes those errors the only report
//!   (`AncestorErrorStatus`);
//! - otherwise each file is validated (`LoadedStatus`).
//!
//! The boundary: it reads files and the Steepfile's target; it returns
//! diagnostics per file and prints nothing.

use crate::hashed::{HashMap, HashSet};
use std::path::PathBuf;

use super::validator::Validator;
use crate::diagnostic::Diagnostic;
use crate::diagnostic::ruby::Kind as RubyKind;
use crate::diagnostic::signature::{SignatureDiagnostic, from_rbs_error, syntax_error};
use crate::interface::EnvHierarchy;
use crate::project::Steepfile;
use crate::rbs::ast::Signature;
use crate::rbs::builder::DefinitionBuilder;
use crate::rbs::env::{Environment, FileId, SourceFile};
use crate::rbs::errors::RbsError;
use crate::rbs::loader::{
    CollectionLockfile, LibrarySources, LoadError, Loader, TargetLibraries, lockfile_path_of,
};
use crate::rbs::store::DefinitionStore;
use crate::source::LineIndex;
use crate::types::subtyping::Check;
use crate::types::subtyping::cache::Cache;

/// Every signature path of the project in the order Steep loads files
/// (target by target, each path once), with the target that owns it: the
/// first whose signature patterns match it, as `target_for_signature_path`.
pub fn signature_paths(project: &Steepfile) -> Vec<(String, usize)> {
    let mut seen: HashSet<String> = HashSet::default();
    let mut out = Vec::new();
    for target in &project.targets {
        for (p, signature) in target.paths_in_target(&project.base_dir) {
            if !signature || !seen.insert(p.clone()) {
                continue;
            }
            let owner = project.targets.iter().position(|t| t.owns_signature(&p));
            if let Some(owner) = owner {
                out.push((p, owner));
            }
        }
    }
    out
}

/// A target in `LoadedStatus`.
pub struct LoadedTarget<'a, 'e> {
    pub hierarchy: &'a EnvHierarchy<'e>,
    /// Every signature file the environment loaded, by path, with its text and lines.
    files: &'a [(String, String, LineIndex)],
    /// The files the target owns, which are the ones it validates.
    own: &'a HashSet<String>,
    /// The file id of `files[0]`.
    base: usize,
}

impl LoadedTarget<'_, '_> {
    /// `TypeCheckService#validate_signature` of a loaded target for one file it owns. The
    /// cache is the subtyping cache Steep shares with the target's Ruby files in the same
    /// worker (`current_subtyping`).
    pub fn validate_signature(&self, path: &str, cache: &mut Cache) -> Vec<Diagnostic> {
        if !self.own.contains(path) {
            return Vec::new();
        }
        let Some(i) = self.files.iter().position(|(p, _, _)| p == path) else {
            return Vec::new();
        };
        let file = self.base + i;
        let mut checker = Check::new(self.hierarchy);
        checker.cache = std::mem::take(cache);
        let mut out = Vec::new();
        {
            let mut validator = Validator::new(&mut checker, &self.hierarchy.definitions);
            validate_file(&mut validator, self.hierarchy.env, file);
            out.extend(
                validator
                    .errors()
                    .iter()
                    .flat_map(|d| d.in_file(file))
                    .filter_map(|d| d.to_lsp(&self.files[i].2)),
            );
        }
        *cache = checker.cache;
        out
    }

    /// Validates every library RBS file loaded into this target (`0..self.base`), matching
    /// Steep's `ValidateLibrarySignatureJob` under `--validate=library`.
    pub fn validate_library_signatures(
        &self,
        base_dir: &std::path::Path,
        cache: &mut Cache,
    ) -> Vec<(String, Vec<Diagnostic>)> {
        let mut checker = Check::new(self.hierarchy);
        checker.cache = std::mem::take(cache);
        let mut results = Vec::new();
        let canonical_base =
            std::fs::canonicalize(base_dir).unwrap_or_else(|_| base_dir.to_path_buf());
        for file in 0..self.base {
            let mut out = Vec::new();
            {
                let mut validator = Validator::new(&mut checker, &self.hierarchy.definitions);
                for source in self.hierarchy.env.sources.iter().filter(|s| s.file == file) {
                    validator.validate_source(&source.decls);
                }
                let index = self.hierarchy.env.files[file].line_index();
                out.extend(
                    validator
                        .errors()
                        .iter()
                        .flat_map(|d| d.in_file(file))
                        .filter_map(|d| d.to_lsp(index)),
                );
            }
            if !out.is_empty() {
                let raw = &self.hierarchy.env.files[file].path;
                let display = raw
                    .strip_prefix(base_dir)
                    .or_else(|_| raw.strip_prefix(&canonical_base))
                    .unwrap_or(raw)
                    .to_string_lossy()
                    .into_owned();
                results.push((display, out));
            }
        }
        *cache = checker.cache;
        results
    }
}

/// `Target#new_env_loader` after `DriverHelper#load_config` has read the target's collection
/// lockfile. A missing configuration or lockfile, or one that does not parse, leaves the
/// target without a collection, as Steep does after printing the same error.
fn target_loader(
    project: &Steepfile,
    target: &crate::project::Target,
    sources: &LibrarySources,
) -> Result<Loader, String> {
    let options = project.options_of(target);
    let collection = match &options.collection_config_path {
        None => None,
        Some(config) => {
            let lock = lockfile_path_of(config);
            if !config.is_file() {
                eprintln!(
                    "rbs-collection configuration is missing: `{}`",
                    config.display()
                );
                None
            } else if !lock.is_file() {
                eprintln!(
                    "Run `rbs collection install` to generate missing lockfile: `{}`",
                    lock.display()
                );
                None
            } else {
                match CollectionLockfile::read(&lock) {
                    Ok(l) => Some(l),
                    Err(e) => {
                        eprintln!("rbs-collection setup is broken:\n{e}");
                        None
                    }
                }
            }
        }
    };
    let absolute = |p: &PathBuf| project.absolute_path(p);
    let repo_paths: Vec<PathBuf> = options.repo_paths.iter().map(absolute).collect();
    let core_root = options.core_root.as_ref().map(absolute);
    let stdlib_root = options.stdlib_root.as_ref().map(absolute);
    let libraries = TargetLibraries {
        libraries: &options.libraries,
        repo_paths: &repo_paths,
        core_root: core_root.as_deref(),
        stdlib_root: stdlib_root.as_deref(),
        collection: collection.as_ref(),
    };
    Loader::for_target(&sources.rbs_dir, sources.gems.clone(), &libraries).map_err(|e| match e {
        LoadError::CollectionNotAvailable { lockfile } => format!(
            "Run `rbs collection install` to set up RBS files for gems: `{}`",
            lockfile.display()
        ),
        e => format!(
            "cannot load the signatures of target {}: {e:?}",
            target.name
        ),
    })
}

/// A resolved library environment and the files it was read from.
type KeptLibraries = (Vec<PathBuf>, Environment);

thread_local! {
    /// The resolved library environments this thread loaded, by the files they read, when the
    /// thread keeps them: `steep check`'s targets usually load the same libraries, and loading
    /// and resolving them again cost more than copying the entries, which share their
    /// declarations.
    static LIBRARIES: std::cell::RefCell<Option<Vec<KeptLibraries>>> =
        const { std::cell::RefCell::new(None) };
}

/// Makes `load_target` on this thread keep the library environments it loads and reuse
/// them for a target that reads the same files, until `stop_keeping_libraries`. The files
/// must not change in between.
pub fn keep_libraries() {
    LIBRARIES.with(|c| *c.borrow_mut() = Some(Vec::new()));
}

/// Ends `keep_libraries`. The kept environments share their declarations with the targets
/// loaded from them, which stay.
pub fn stop_keeping_libraries() {
    let kept = LIBRARIES.with(|c| c.borrow_mut().take());
    if LEAVE_TO_EXIT.load(std::sync::atomic::Ordering::Relaxed) {
        std::mem::forget(kept);
    }
}

/// The loader's files, read and resolved, as Steep resolves them before the project's files
/// are added. `Ok(None)` where they do not resolve.
fn resolved_libraries(loader: &mut Loader) -> Result<Option<Environment>, LoadError> {
    let paths = loader.signature_files()?;
    let kept = LIBRARIES.with(|c| {
        c.borrow().as_ref().and_then(|kept| {
            kept.iter()
                .find(|(p, _)| *p == paths)
                .map(|(_, e)| e.clone())
        })
    });
    if kept.is_some() {
        return Ok(kept);
    }
    let env = match cached_libraries(&paths)? {
        Cached::Resolved(env) => env,
        Cached::Unresolved => return Ok(None),
        Cached::Off => {
            let mut library_env = Environment::new();
            Loader::load_files(&paths, &mut library_env)?;
            let Ok(env) = library_env.resolve_library() else {
                return Ok(None);
            };
            env
        }
    };
    LIBRARIES.with(|c| {
        if let Some(kept) = c.borrow_mut().as_mut() {
            kept.push((paths, env.clone()));
        }
    });
    Ok(Some(env))
}

type Parse = std::sync::Arc<crate::rbs::env::Source>;

struct ResolvedInput {
    parsed: Vec<Parse>,
    libraries: Vec<std::sync::Arc<SourceFile>>,
    env: Environment,
}

impl ResolvedInput {
    fn reload(
        &self,
        project: &Steepfile,
        library: &Environment,
        loaded: &[&String],
        own: &[String],
        implicitly_returns_nil: bool,
    ) -> Option<LoadedEnv> {
        let base = library.files.len();
        if base != self.libraries.len()
            || self.env.files.len() != base + loaded.len()
            || !self.libraries.iter().zip(&library.files).all(|(a, b)| std::sync::Arc::ptr_eq(a, b))
        {
            return None;
        }
        let mut files = Vec::with_capacity(loaded.len());
        for (path, source) in loaded.iter().zip(&self.env.files[base..]) {
            if source.path.as_os_str() != std::ffi::OsStr::new(path.as_str()) {
                return None;
            }
            let text = std::fs::read_to_string(project.base_dir.join(path)).ok()?;
            if text != source.text {
                return None;
            }
            let lines = LineIndex::new(&text);
            files.push(((*path).clone(), text, lines));
        }
        Some(LoadedEnv {
            env: self.env.clone(),
            store: DefinitionStore::default(),
            files,
            own: own.to_vec(),
            own_set: own.iter().cloned().collect(),
            base,
            implicitly_returns_nil,
        })
    }
}

type ResidentLibrary = (Vec<PathBuf>, Vec<String>, Environment);
thread_local! {
    static RESOLVED: std::cell::RefCell<Option<ResolvedInput>> = const { std::cell::RefCell::new(None) };
    static RESIDENT: std::cell::RefCell<Option<Vec<ResidentLibrary>>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn reuse_libraries() {
    RESIDENT.with(|cell| *cell.borrow_mut() = Some(Vec::new()));
}

enum Cached {
    Resolved(Environment),
    /// The files parse and load, and do not resolve.
    Unresolved,
    /// No cache directory, or a file that does not read: loaded as without a cache.
    Off,
}

/// The resolved environment of `paths` from the cache on disk (`env_cache`), or resolved
/// here and kept there for the next run that loads the same files.
fn cached_libraries(paths: &[PathBuf]) -> Result<Cached, LoadError> {
    use crate::rbs::env_cache;
    let Some(dir) = env_cache::cache_dir() else {
        return Ok(Cached::Off);
    };
    // A file that does not read leaves the error to `load_files`, which reports the first
    // failing file in order, as without a cache.
    let Some((texts, key)) = env_cache::read_and_key(paths) else {
        return Ok(Cached::Off);
    };
    if let Some(env) = RESIDENT.with(|cell| {
        cell.borrow()
            .as_ref()?
            .iter()
            .find(|(p, t, _)| p == paths && *t == texts)
            .map(|(_, _, env)| env.clone())
    }) {
        return Ok(Cached::Resolved(env));
    }
    let remember = |env: Environment, texts: Vec<String>| {
        RESIDENT.with(|cell| {
            if let Some(entries) = cell.borrow_mut().as_mut() {
                if entries.len() >= 2 {
                    entries.remove(0);
                }
                entries.push((paths.to_vec(), texts, env.clone()));
            }
        });
        Cached::Resolved(env)
    };
    if let Some(env) = env_cache::load(&dir, key, paths, &texts) {
        return Ok(remember(env, texts));
    }

    let mut library_env = Environment::new();
    Loader::load_texts(paths, &texts, &mut library_env)?;
    let Ok(env) = library_env.resolve_library() else {
        return Ok(Cached::Unresolved);
    };
    env_cache::store(&dir, key, &env);
    Ok(remember(env, texts))
}

/// Set by a command that exits once the check is done: `check_target` then leaves a loaded
/// target allocated instead of freeing it.
pub static LEAVE_TO_EXIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A target's signatures as `SignatureService` leaves them once loaded: what its status says
/// of its own files, or the environment its files are checked against. Nothing in it changes
/// once it is loaded, so the worker threads of `scarp check` share one.
pub enum TargetLoad {
    /// A syntax or ancestor error, or a library that does not parse: Steep checks no Ruby
    /// file of the target.
    Failed {
        /// What the status reports of the target's own files.
        diagnostics: HashMap<String, Vec<Diagnostic>>,
        /// The errors in library files, not the project's, each of which becomes a
        /// `Ruby::LibraryRBSError` on every Ruby file of the target.
        library_errors: Vec<LibraryError>,
    },
    /// `LoadedStatus`.
    Loaded(Box<LoadedEnv>),
}

/// The resolved environment of a target in `LoadedStatus`, before any definition is built.
pub struct LoadedEnv {
    env: Environment,
    /// What the workers built of `env`, which each reads before building it again.
    store: DefinitionStore,
    /// Every signature file the environment loaded after its libraries, with its text and
    /// lines.
    files: Vec<(String, String, LineIndex)>,
    /// The files the target owns, in Steep's order.
    own: Vec<String>,
    own_set: HashSet<String>,
    /// The file id of `files[0]`.
    base: usize,
    implicitly_returns_nil: bool,
}

const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<TargetLoad>()
};

impl LoadedEnv {
    pub(crate) fn inputs(&self) -> &[std::sync::Arc<SourceFile>] {
        &self.env.files
    }

    /// `f` with a type checking hierarchy of this environment of its own: its definitions,
    /// shapes, and caches belong to the caller, as each of Steep's workers builds its own.
    pub fn with_target<R>(&self, f: impl FnOnce(LoadedTarget<'_, '_>) -> R) -> R {
        let hierarchy =
            EnvHierarchy::shared(&self.env, Some(&self.store), self.implicitly_returns_nil);
        let out = f(LoadedTarget {
            hierarchy: &hierarchy,
            files: &self.files,
            own: &self.own_set,
            base: self.base,
        });
        if LEAVE_TO_EXIT.load(std::sync::atomic::Ordering::Relaxed) {
            // Freeing the definitions a worker built, millions of small values, took longer
            // than building them; a process about to exit leaves that to the operating system.
            std::mem::forget(hierarchy);
        }
        out
    }

    /// Each own file validated here, in order, with one cache.
    fn validate_own(&self) -> HashMap<String, Vec<Diagnostic>> {
        self.with_target(|loaded| {
            let mut cache = Cache::default();
            self.own
                .iter()
                .map(|path| (path.clone(), loaded.validate_signature(path, &mut cache)))
                .collect()
        })
    }
}

/// The signature diagnostics a target's status gives its own files: each own file of a
/// loaded target validated in order with one cache, or what another status reports.
pub fn target_diagnostics(
    project: &Steepfile,
    index: usize,
    sources: &LibrarySources,
) -> Result<HashMap<String, Vec<Diagnostic>>, String> {
    let own_files = signature_paths(project)
        .into_iter()
        .any(|(_, owner)| owner == index);
    // A target without signature files reports nothing of its own.
    if !own_files {
        return Ok(HashMap::default());
    }
    match load_target(project, index, sources)? {
        TargetLoad::Failed { diagnostics, .. } => Ok(diagnostics),
        TargetLoad::Loaded(loaded) => Ok(loaded.validate_own()),
    }
}

/// Target `index`'s environment, built once as Steep's `SignatureService` builds it, with the
/// status of its signature files. The libraries come from those this thread keeps
/// (`keep_libraries`) where it read the same files.
pub fn load_target(
    project: &Steepfile,
    index: usize,
    sources: &LibrarySources,
) -> Result<TargetLoad, String> {
    let target = &project.targets[index];
    let all = signature_paths(project);
    let own: Vec<String> = all
        .iter()
        .filter(|(_, owner)| *owner == index)
        .map(|(p, _)| p.clone())
        .collect();
    let mut out: HashMap<String, Vec<Diagnostic>> =
        own.iter().map(|p| (p.clone(), Vec::new())).collect();
    // `update_signature`: the target's own files and those of every
    // referenced target.
    let loaded: Vec<&String> = all
        .iter()
        .filter(|(_, owner)| *owner == index || !project.targets[*owner].unreferenced)
        .map(|(p, _)| p)
        .collect();

    let mut loader = target_loader(project, target, sources)?;
    let mut env = match resolved_libraries(&mut loader) {
        Ok(Some(env)) => env,
        // `SignatureService.load_from` rescues a library that does not parse: the service
        // starts from the core alone, in `SyntaxErrorStatus` with the library's error. The
        // project's signature files, when the target loads any, are then added to the core as
        // to any environment, and the error is gone with that status. Without them the status
        // stays, and every Ruby file reports the library's error.
        Err(LoadError::Parse { path, error }) => {
            if loaded.is_empty() {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let index = LineIndex::new(&text);
                let name = path.display().to_string();
                let d = syntax_error(&name, &text, &index, &error);
                let (line, column) = index.line_col(error.token.start);
                return Ok(TargetLoad::Failed {
                    diagnostics: out,
                    library_errors: vec![library_rbs_error(&d, format!("{name}:{line}:{column}"))],
                });
            }
            match resolved_libraries(&mut loader.core_only(&sources.rbs_dir)) {
                Ok(Some(env)) => env,
                _ => return Err("cannot load the core signatures".to_string()),
            }
        }
        Err(e) => {
            return Err(format!(
                "cannot load the signatures of target {}: {e:?}",
                target.name
            ));
        }
        Ok(None) => return Err("cannot resolve the library signatures".to_string()),
    };

    // The extra test check can read the same signatures in a different
    // mirror. Rebuild every worker and definition cache for the new job.
    let resident = RESIDENT.with(|cell| cell.borrow().is_some());
    if resident && let Some(hit) = RESOLVED.with(|cell| {
        cell.borrow().as_ref()?.reload(project, &env, &loaded, &own, target.implicitly_returns_nil)
    }) {
        if std::env::var_os("SCARP_TIMING").is_some() {
            eprintln!("resolved input hit");
        }
        return Ok(TargetLoad::Loaded(Box::new(hit)));
    }
    let base = env.files.len();
    // The tables are copied, the declarations shared; the resolved library is what the
    // target's resolution keeps as it is.
    let library_env = env.clone();
    let mut files: Vec<(String, String, LineIndex)> = Vec::new();
    // Locations in the syntax tree include the numeric file id. Never
    // move a parse across an insertion, removal or library size change.
    let previous = RESOLVED.with(|cell| {
        let slot = cell.borrow();
        let old = slot.as_ref()?;
        (resident && old.libraries.len() == base).then(|| {
            old.parsed.iter().zip(&old.env.files[base..])
                .map(|(tree, file)| (tree.clone(), file.clone()))
                .collect::<Vec<_>>()
        })
    });
    enum Input {
        New(Signature),
        Reused(Parse),
    }
    let mut parsed = Vec::new();
    let mut syntax_errors: Vec<(usize, SignatureDiagnostic)> = Vec::new();
    // A Rails app's own signatures are megabytes, and parsing them is most of what a check of
    // a few files does, so they are read on several threads and kept in order.
    let places: Vec<(usize, &String)> = loaded.iter().copied().enumerate().collect();
    let read = crate::rbs::env_cache::in_parallel(&places, |(i, path)| {
        let full = project.base_dir.join(path);
        let text = std::fs::read_to_string(&full)
            .map_err(|e| format!("cannot read {}: {e}", full.display()))?;
        let index = LineIndex::new(&text);
        let signature = match previous.as_ref().and_then(|p| p.get(*i)) {
            Some((tree, file)) if tree.file == base + i && file.text == text
                && file.path.as_os_str() == std::ffi::OsStr::new(path.as_str()) =>
                Ok(Input::Reused(tree.clone())),
            _ => crate::rbs::parse_signature_in(&text, (base + i) as u32).map(Input::New),
        };
        Ok::<_, String>((text, index, signature))
    });
    for ((i, path), read) in places.into_iter().zip(read) {
        let (text, index, signature) = read?;
        match signature {
            Ok(sig) => parsed.push(sig),
            Err(e) => {
                syntax_errors.push((i, syntax_error(path, &text, &index, &e)));
                // No file is registered after a syntax error.
            }
        }
        files.push((path.clone(), text, index));
    }

    let report = |out: &mut HashMap<String, Vec<Diagnostic>>,
                  file: usize,
                  d: &SignatureDiagnostic,
                  index: &LineIndex| {
        if let Some(ds) = out.get_mut(&files_path(&files, file))
            && let Some(lsp) = d.to_lsp(index)
        {
            ds.push(lsp);
        }
    };

    if !syntax_errors.is_empty() {
        for (i, d) in &syntax_errors {
            report(&mut out, *i, d, &files[*i].2);
        }
        return Ok(TargetLoad::Failed {
            diagnostics: out,
            library_errors: Vec::new(),
        });
    }

    // `update_env`: each file in turn, a loading error stopping only its file.
    let mut errors: Vec<Box<RbsError>> = Vec::new();
    for ((path, text, _), sig) in files.iter().zip(parsed) {
        let file = SourceFile::new(PathBuf::from(path), text.clone());
        let result = match sig {
            Input::New(sig) => env.add_source(file, sig),
            Input::Reused(tree) => env.add_parsed(file, tree),
        };
        if let Err(e) = result {
            errors.push(e);
        }
    }
    if !loaded.is_empty()
        && let Err(e) = env.validate_type_params()
    {
        errors.push(e);
    }
    let file_of = |d: &SignatureDiagnostic| d.file().and_then(|f| f.checked_sub(base));
    // `typecheck_source`'s `library_errors`: the diagnostics located in a file the
    // environment loaded before the project's.
    let library_error_of = |d: &SignatureDiagnostic, env: &Environment| {
        let file = d.file().filter(|f| *f < base)?;
        let source = env.file(file);
        let (line, column) = source.line_index().line_col(d.location?.start);
        Some(library_rbs_error(
            d,
            format!("{}:{line}:{column}", source.path.display()),
        ))
    };
    if !errors.is_empty() {
        let mut library_errors = Vec::new();
        for e in &errors {
            if let Some(d) = from_rbs_error(e) {
                if let Some(i) = file_of(&d) {
                    report(&mut out, i, &d, &files[i].2);
                } else if let Some(k) = library_error_of(&d, &env) {
                    library_errors.push(k);
                }
            }
        }
        return Ok(TargetLoad::Failed {
            diagnostics: out,
            library_errors,
        });
    }
    let unresolved_env = env;
    let env = if unresolved_env.reopens(&library_env) {
        let mut library = Environment::new();
        Loader::load_again(&library_env.files, &mut library)
            .map_err(|e| format!("cannot load the library signatures again: {e:?}"))?;
        unresolved_env
            .with_unresolved_library(library)
            .and_then(|env| env.resolve_type_names())
    } else {
        unresolved_env.resolve_new_sources(&library_env)
    }
    .map_err(|e| format!("cannot resolve the signatures: {}", e.class_name()))?;

    // "Pre-loading one ancestors" of every class and interface. A target that loads
    // no signature file is never updated, so its library's ancestors are not built up front.
    let mut errors: Vec<Box<RbsError>> = Vec::new();
    // The ancestors are kept for the workers, which read them all.
    let store = DefinitionStore::default();
    if !loaded.is_empty() {
        let builder = DefinitionBuilder::shared(&env, Some(&store));
        let ab = builder.ancestor_builder();
        for name in env.class_decls.keys() {
            if let Err(e) = ab.one_instance_ancestors(name) {
                errors.push(e);
            }
            if let Err(e) = ab.one_singleton_ancestors(name) {
                errors.push(e);
            }
        }
        for name in env.interface_decls.keys() {
            if let Err(e) = ab.one_interface_ancestors(name) {
                errors.push(e);
            }
        }
    }
    if !errors.is_empty() {
        let mut seen: HashSet<(&'static str, String)> = HashSet::default();
        let mut library_errors = Vec::new();
        for e in &errors {
            if !seen.insert((e.class_name(), e.message(&env))) {
                continue;
            }
            if let Some(d) = from_rbs_error(e) {
                if let Some(i) = file_of(&d) {
                    report(&mut out, i, &d, &files[i].2);
                } else if let Some(k) = library_error_of(&d, &env) {
                    library_errors.push(k);
                }
            }
        }
        return Ok(TargetLoad::Failed {
            diagnostics: out,
            library_errors,
        });
    }
    if resident {
        RESOLVED.with(|cell| {
            *cell.borrow_mut() = Some(ResolvedInput {
                parsed: unresolved_env.sources[library_env.sources.len()..].to_vec(),
                libraries: library_env.files.clone(),
                env: env.clone(),
            });
        });
    }
    if LEAVE_TO_EXIT.load(std::sync::atomic::Ordering::Relaxed) {
        // Freeing millions of small values took longer than loading them; a process about to
        // exit leaves that to the operating system.
        std::mem::forget(unresolved_env);
        std::mem::forget(library_env);
    }
    let own_set: HashSet<String> = own.iter().cloned().collect();
    Ok(TargetLoad::Loaded(Box::new(LoadedEnv {
        env,
        store,
        files,
        own,
        own_set,
        base,
        implicitly_returns_nil: target.implicitly_returns_nil,
    })))
}

/// A signature diagnostic in a library file, kept as text: a target's load is shared by the
/// worker threads, and a Ruby diagnostic's kind holds values counted for one thread.
pub struct LibraryError {
    header_line: String,
    /// `path:line:column` of the diagnostic's start.
    position: String,
}

impl LibraryError {
    /// `Diagnostic::Ruby::LibraryRBSError` of this error. Signature diagnostics have no detail
    /// lines.
    pub fn kind(&self) -> RubyKind {
        RubyKind::LibraryRbsError {
            header_line: self.header_line.clone(),
            position: Some(self.position.clone()),
            detail: None,
        }
    }
}

fn library_rbs_error(d: &SignatureDiagnostic, position: String) -> LibraryError {
    LibraryError {
        header_line: d.header_line(),
        position,
    }
}

fn files_path(files: &[(String, String, LineIndex)], i: usize) -> String {
    files[i].0.clone()
}

/// `TypeCheckService#validate_signature` of a loaded target: the declarations of the file.
/// The master sends a project's file with its text, so the text is resolved again
/// (`resolve_source`), which does not ask whether the file turns resolution off.
fn validate_file(validator: &mut Validator, env: &Environment, file: FileId) {
    for source in env.sources.iter().filter(|s| s.file == file) {
        if source.resolve_type_names {
            validator.validate_source(&source.decls);
        } else {
            validator.validate_source(&env.resolve_unresolved_source(source));
        }
    }
}
