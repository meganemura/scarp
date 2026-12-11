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

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::validator::Validator;
use crate::diagnostic::Diagnostic;
use crate::diagnostic::ruby::Kind as RubyKind;
use crate::diagnostic::signature::{SignatureDiagnostic, from_rbs_error, syntax_error};
use crate::interface::EnvHierarchy;
use crate::project::Steepfile;
use crate::rbs::ast::{Decl, Member, Signature, TypeName};
use crate::rbs::builder::DefinitionBuilder;
use crate::rbs::env::{Environment, FileId, SourceFile};
use crate::rbs::errors::RbsError;
use crate::rbs::loader::{
    CollectionLockfile, LibrarySources, LoadError, Loader, TargetLibraries, lockfile_path_of,
};
use crate::source::LineIndex;
use crate::types::subtyping::Check;
use crate::types::subtyping::cache::Cache;

/// Every signature path of the project in the order Steep loads files
/// (target by target, each path once), with the target that owns it: the
/// first whose signature patterns match it, as `target_for_signature_path`.
pub fn signature_paths(project: &Steepfile) -> Vec<(String, usize)> {
    let mut seen: HashSet<String> = HashSet::new();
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

/// What `SignatureService#current_subtyping` answers for a target, which decides whether
/// `TypeCheckService#typecheck_source` checks the target's Ruby files at all.
pub enum Signatures<'a, 'e> {
    /// `LoadedStatus`: the environment the target's Ruby files are checked against, and
    /// what validating one of the target's signature files needs.
    Loaded(LoadedTarget<'a, 'e>),
    /// A syntax or ancestor error left no subtyping: Steep checks no Ruby file of the target.
    /// The errors among them that are in library files, not the project's, each become a
    /// `Ruby::LibraryRBSError` on every Ruby file of the target.
    Failed {
        library_errors: Vec<RubyKind>,
    },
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
            for d in validator.errors() {
                if d.file() == Some(file)
                    && let Some(lsp) = d.to_lsp(&self.files[i].2)
                {
                    out.push(lsp);
                }
            }
        }
        *cache = checker.cache;
        out
    }
}

/// The callback `check_target` hands the target's signature status to.
pub type OnSignatures<'f> = &'f mut dyn FnMut(Signatures<'_, '_>);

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

/// The signature diagnostics of the files target `index` owns, by path.
pub fn target_diagnostics(
    project: &Steepfile,
    index: usize,
    sources: &LibrarySources,
) -> Result<HashMap<String, Vec<Diagnostic>>, String> {
    check_target(project, index, sources, None)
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

/// Makes `check_target` on this thread keep the library environments it loads and reuse
/// them for a target that reads the same files. Each emulated worker turns it on for its
/// own thread, whose files do not change while it runs.
pub fn keep_libraries() {
    LIBRARIES.with(|c| *c.borrow_mut() = Some(Vec::new()));
}

/// The loader's files, read and resolved, as Steep resolves them before the project's files
/// are added. `Ok(None)` where they do not resolve.
fn resolved_libraries(loader: &mut Loader) -> Result<Option<Environment>, LoadError> {
    let paths = loader.signature_files()?;
    let kept = LIBRARIES.with(|c| {
        c.borrow()
            .as_ref()
            .and_then(|kept| kept.iter().find(|(p, _)| *p == paths).map(|(_, e)| e.clone()))
    });
    if kept.is_some() {
        return Ok(kept);
    }
    let mut library_env = Environment::new();
    Loader::load_files(&paths, &mut library_env)?;
    let Ok(env) = library_env.resolve_type_names() else {
        return Ok(None);
    };
    LIBRARIES.with(|c| {
        if let Some(kept) = c.borrow_mut().as_mut() {
            kept.push((paths, env.clone()));
        }
    });
    Ok(Some(env))
}

/// Set by a command that exits once the check is done: `check_target` then leaves a loaded
/// target allocated instead of freeing it.
pub static LEAVE_TO_EXIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The signature diagnostics a target's status gives its own files, and `ruby` with that
/// status while the environment is alive. The environment is built once per target, as
/// Steep's `SignatureService` is.
///
/// Without `ruby`, each own file of a loaded target is validated here, in order, with one
/// cache. With `ruby`, a loaded target's files are left to the callback, which validates them
/// in the order and with the caches of Steep's workers, and they get no entry: every emulated
/// worker loads the target, and an empty entry from one would replace what another validated.
pub fn check_target(
    project: &Steepfile,
    index: usize,
    sources: &LibrarySources,
    mut ruby: Option<OnSignatures<'_>>,
) -> Result<HashMap<String, Vec<Diagnostic>>, String> {
    let failed = |ruby: &mut Option<OnSignatures<'_>>, library_errors: Vec<RubyKind>| {
        if let Some(f) = ruby.as_mut() {
            f(Signatures::Failed { library_errors });
        }
    };
    let target = &project.targets[index];
    let all = signature_paths(project);
    let own: Vec<String> = all
        .iter()
        .filter(|(_, owner)| *owner == index)
        .map(|(p, _)| p.clone())
        .collect();
    let mut out: HashMap<String, Vec<Diagnostic>> =
        own.iter().map(|p| (p.clone(), Vec::new())).collect();
    // A target without signature files still loads its environment for its Ruby files.
    if own.is_empty() && ruby.is_none() {
        return Ok(out);
    }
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
                failed(
                    &mut ruby,
                    vec![library_rbs_error(&d, format!("{name}:{line}:{column}"))],
                );
                return Ok(out);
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

    let base = env.files.len();
    // The tables are copied, the declarations shared; the resolved library is what the
    // target's resolution keeps as it is.
    let library_env = env.clone();
    let mut files: Vec<(String, String, LineIndex)> = Vec::new();
    let mut parsed: Vec<Signature> = Vec::new();
    let mut syntax_errors: Vec<(usize, SignatureDiagnostic)> = Vec::new();
    for (i, path) in loaded.iter().enumerate() {
        let full = project.base_dir.join(path);
        let text = std::fs::read_to_string(&full)
            .map_err(|e| format!("cannot read {}: {e}", full.display()))?;
        let index = LineIndex::new(&text);
        match crate::rbs::parse_signature_in(&text, (base + i) as u32) {
            Ok(sig) => parsed.push(sig),
            Err(e) => {
                syntax_errors.push((i, syntax_error(path, &text, &index, &e)));
                parsed.push(Signature {
                    uses: vec![],
                    decls: vec![],
                    resolve_type_names: None,
                })
            }
        }
        files.push(((*path).clone(), text, index));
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
        failed(&mut ruby, Vec::new());
        return Ok(out);
    }

    // `update_env`: each file in turn, a loading error stopping only its file.
    let mut errors: Vec<Box<RbsError>> = Vec::new();
    for ((path, text, _), sig) in files.iter().zip(parsed) {
        if let Err(e) = env.add_source(SourceFile::new(PathBuf::from(path), text.clone()), sig) {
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
        failed(&mut ruby, library_errors);
        return Ok(out);
    }
    let unresolved_env = env;
    let env = unresolved_env
        .resolve_new_sources(&library_env)
        .map_err(|e| format!("cannot resolve the signatures: {}", e.class_name()))?;
    let builder = DefinitionBuilder::new(&env);

    // "Pre-loading one ancestors" of every class and interface. A target that loads
    // no signature file is never updated, so its library's ancestors are not built up front.
    let mut errors: Vec<Box<RbsError>> = Vec::new();
    let ab = builder.ancestor_builder();
    if !loaded.is_empty() {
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
        let mut seen: HashSet<(&'static str, String)> = HashSet::new();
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
        failed(&mut ruby, library_errors);
        return Ok(out);
    }

    let hierarchy = EnvHierarchy::new(&env, target.implicitly_returns_nil);
    let own_set: HashSet<String> = own.iter().cloned().collect();
    let loaded = LoadedTarget {
        hierarchy: &hierarchy,
        files: &files,
        own: &own_set,
        base,
    };
    match ruby.as_mut() {
        Some(f) => {
            f(Signatures::Loaded(loaded));
            out.clear();
            if LEAVE_TO_EXIT.load(std::sync::atomic::Ordering::Relaxed) {
                // Freeing a loaded target, millions of small values, took longer than loading
                // it; a process about to exit leaves that to the operating system.
                std::mem::forget(hierarchy);
                std::mem::forget(builder);
                std::mem::forget(env);
                std::mem::forget(files);
                std::mem::forget(unresolved_env);
                std::mem::forget(library_env);
            }
        }
        None => {
            let mut cache = Cache::default();
            for path in &own {
                let ds = loaded.validate_signature(path, &mut cache);
                out.insert(path.clone(), ds);
            }
        }
    }
    Ok(out)
}

/// `Diagnostic::Ruby::LibraryRBSError` of a signature diagnostic in a library file, whose
/// position is `path:line:column` of its start. Signature diagnostics have no detail lines.
fn library_rbs_error(d: &SignatureDiagnostic, position: String) -> RubyKind {
    RubyKind::LibraryRbsError {
        header_line: d.header_line(),
        position: Some(position),
        detail: None,
    }
}

fn files_path(files: &[(String, String, LineIndex)], i: usize) -> String {
    files[i].0.clone()
}

/// `TypeCheckService#validate_signature` of a loaded target: the types the
/// file declares, then its constants, then its globals.
fn validate_file(validator: &mut Validator, env: &Environment, file: FileId) {
    let mut names: Vec<TypeName> = Vec::new();
    for source in env.sources.iter().filter(|s| s.file == file) {
        for d in &source.decls {
            each_declaration_type_name(d, &mut names);
        }
    }
    for name in &names {
        if name.is_class() {
            validator.validate_one_class(name);
        } else if name.is_interface() {
            validator.validate_one_interface(name);
        } else if name.is_alias() {
            validator.validate_one_alias(name);
        }
    }
    for entry in env.constant_decls.values() {
        if entry.file == file {
            validator.validate_one_constant(entry);
        }
    }
    for entry in env.global_decls.values() {
        if entry.file == file {
            validator.validate_one_global(entry);
        }
    }
}

/// `Source::RBS#each_declaration_type_name`: a module's nested
/// declarations before the module, each name once.
fn each_declaration_type_name(d: &Decl, names: &mut Vec<TypeName>) {
    let name = match d {
        Decl::Class { name, members, .. } | Decl::Module { name, members, .. } => {
            for m in members {
                if let Member::Decl(inner) = m {
                    each_declaration_type_name(inner, names);
                }
            }
            name
        }
        Decl::Interface { name, .. } | Decl::TypeAlias { name, .. } => name,
        Decl::ClassAlias { new_name, .. } | Decl::ModuleAlias { new_name, .. } => new_name,
        Decl::Constant { .. } | Decl::Global { .. } => return,
    };
    if !names.contains(name) {
        names.push(name.clone());
    }
}
