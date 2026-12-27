//! `scarp check`: the files of every target, their diagnostics, and the two outputs of
//! `steep check`, the console report and `--save-expectations`.
//!
//! Each target loads its signatures once; while they are loaded, the target's Ruby files go
//! through `services::type_check` with the target's code diagnostics configuration. The type
//! checker itself is a `RubyChecker`, the type construction (`construction::checker`).

use crate::hashed::HashMap;
use std::path::{Path, PathBuf};

use crate::diagnostic::{Diagnostic, Level};
use crate::jobs_option::JobsOption;
use crate::project::{Steepfile, steepfile};
use crate::rbs::gems::Gems;
use crate::rbs::loader::LibrarySources;
use crate::services::type_check::{self, RubyChecker};
use crate::signature::service::{LibraryError, TargetLoad};
use crate::types::Ty;
use crate::types::subtyping::cache::Cache;

pub struct Options {
    pub steepfile: PathBuf,
    /// `--with-expectations`, which Steep reads before `--save-expectations`.
    pub with_expectations: Option<PathBuf>,
    pub save_expectations: Option<PathBuf>,
    /// `-e`: check these expressions, and no file of the project.
    pub expressions: Vec<String>,
    /// `--format=github`: each diagnostic as a GitHub Actions workflow command.
    pub github: bool,
    /// `--severity-level`; `None` is `hint`, which keeps every diagnostic. Steep's default is
    /// `warning`.
    pub severity_level: Option<Level>,
    /// `--jobs`, and the `CI` environment variable's cap: how many type check workers Steep
    /// would start, which decides how fresh type variables are numbered.
    pub jobs: JobsOption,
    /// `--format=json`: write `json_output::document` instead of the console report.
    pub json: bool,
    /// `--output PATH`: where the JSON document goes; standard output without it.
    pub output: Option<PathBuf>,
    /// `--calls`: every call of every Ruby file in the JSON document.
    pub calls: bool,
    pub results: bool,
    /// `fixes::FLAG`: Scarp's own fixes of Steep (`fixes`). Off by default.
    pub fixes: bool,
    /// `exact_joins::FLAG`: joins that keep untyped. Off by default.
    pub exact_joins: bool,
    /// `untyped_answers::FLAG`: what a call by a name on an untyped value gives. None by default.
    pub untyped_answers: crate::untyped_answers::Answers,
    pub selection: FileSelection,
}

/// Steep applies the file-kind switches only when no explicit paths are given.
#[derive(Default)]
pub struct FileSelection {
    pub skip_code: bool,
    pub validation: Validation,
    pub groups: Vec<String>,
    /// Explicit files, relative to the Steepfile.
    pub paths: Vec<PathBuf>,
}

#[derive(Default, PartialEq)]
pub enum Validation {
    Skip,
    #[default]
    Group,
    Project,
    Library,
}

impl FileSelection {
    /// Resolve selectors against declared groups so an unknown name cannot activate
    /// signature validation in other targets through `--validate=project`.
    fn active_groups(&self, project: &Steepfile) -> Vec<(usize, Option<usize>)> {
        let mut active = Vec::new();
        for selector in &self.groups {
            let mut names = selector.trim_end_matches('.').split('.');
            let target = names.next().unwrap_or_default();
            let group = names.next();
            for (i, t) in project
                .targets
                .iter()
                .enumerate()
                .filter(|(_, t)| t.name == target)
            {
                if matches!(group, None | Some("*")) {
                    active.push((i, None));
                }
                for (j, g) in t.groups.iter().enumerate() {
                    if group == Some("*") || group == Some(g.name.as_str()) {
                        active.push((i, Some(j)));
                    }
                }
            }
        }
        active
    }
}

/// One file a target checks, with what scarp found in it.
pub struct Checked {
    /// Relative to the Steepfile's directory, as Steep prints it.
    pub path: String,
    pub diagnostics: Vec<Diagnostic>,
    /// For a Ruby file under `--format=json` or `scarp stats`: its status, its unchecked code,
    /// and its calls.
    pub facts: Option<crate::json_facts::RubyFacts>,
}

/// Every file of every target, in Steep's order (`each_path_in_target`).
pub fn files(project: &Steepfile) -> Vec<(usize, String, bool)> {
    let mut out: Vec<(usize, String, bool)> = Vec::new();
    for (i, target) in project.targets.iter().enumerate() {
        for (p, signature) in target.paths_in_target(&project.base_dir) {
            out.push((i, p, signature));
        }
    }
    out
}

/// The files `save_expectations` writes: those of each target's own patterns
/// (`print_typecheck_result`'s `all_files`). A group's files are checked and printed, but
/// Steep leaves them out of the expectations unless the target's patterns take them too.
/// `paths`, the ones the command names, stand for the patterns of the Ruby files; every
/// signature file is listed with or without them.
pub fn expectation_files(project: &Steepfile, paths: &[PathBuf]) -> crate::hashed::HashSet<String> {
    let named: Vec<String> = paths
        .iter()
        .map(|p| display(p.strip_prefix(&project.base_dir).unwrap_or(p)))
        .collect();
    let mut out = crate::hashed::HashSet::default();
    for target in &project.targets {
        for p in target
            .source_pattern()
            .paths_named(&project.base_dir, &named)
            .into_iter()
            .chain(target.signature_pattern().paths(&project.base_dir))
        {
            out.insert(p.to_string_lossy().into_owned());
        }
    }
    out
}

/// Every Ruby file of the project with the target that type checks it, as
/// `TargetGroupFiles#add_path` assigns it: a path any target takes as a signature is not
/// Ruby code, and otherwise the first target whose source patterns match owns it.
pub fn ruby_paths(project: &Steepfile) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for target in &project.targets {
        for (p, signature) in target.paths_in_target(&project.base_dir) {
            if signature
                || out.iter().any(|(q, _)| *q == p)
                || project.targets.iter().any(|t| t.owns_signature(&p))
            {
                continue;
            }
            if let Some(owner) = project.targets.iter().position(|t| t.owns_source(&p)) {
                out.push((p, owner));
            }
        }
    }
    out
}

/// One file a type check worker handles: `TypeCheckCodeJob` or `ValidateAppSignatureJob`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub target: usize,
    /// Relative to the Steepfile's directory (empty for library-validation jobs).
    pub path: String,
    pub signature: bool,
    pub library: bool,
}

/// The jobs of a type check in the order of `TypeCheckController::Request#jobs`: each target's
/// Ruby files, then each target's signature files.
fn ordered_jobs(project: &Steepfile) -> Vec<Job> {
    let ruby = ruby_paths(project);
    let signatures = crate::signature::service::signature_paths(project);
    let mut ordered: Vec<Job> = Vec::new();
    for (owners, signature) in [(&ruby, false), (&signatures, true)] {
        for t in 0..project.targets.len() {
            for (path, owner) in owners.iter() {
                if *owner == t {
                    ordered.push(Job {
                        target: t,
                        path: path.clone(),
                        signature,
                        library: false,
                    });
                }
            }
        }
    }
    ordered
}

/// The jobs of each of `workers` type check workers, in the order the worker runs them.
/// `Master#dispatch_typecheck_jobs` hands the jobs out in turn, two to a worker, and then one
/// to each worker that answers. The first round decides what a small project prints and is
/// the same here; after it Steep's assignment follows the time each file took, which differs
/// from run to run, and here the turns go on.
fn deal(jobs: Vec<Job>, workers: usize) -> Vec<Vec<Job>> {
    let mut out: Vec<Vec<Job>> = vec![Vec::new(); workers.max(1)];
    let workers = out.len();
    for (i, job) in jobs.into_iter().enumerate() {
        out[i % workers].push(job);
    }
    out
}

/// A target's Ruby file (its text and path) checked with a worker's subtyping cache.
type CheckRuby<'x> = Box<dyn FnMut(&[u8], &str, &mut Cache) -> Vec<Diagnostic> + 'x>;
/// A target's signature file validated with a worker's subtyping cache.
/// `None` for a target whose status leaves the file's diagnostics to `load_target`.
type Validate<'x> = Box<dyn Fn(&str, &mut Cache) -> Option<Vec<Diagnostic>> + 'x>;
/// A target's library signature files validated with a worker's subtyping cache.
type ValidateLibraries<'x> = Box<dyn Fn(&mut Cache) -> Vec<(String, Vec<Diagnostic>)> + 'x>;

/// What one target offers the workers: its Ruby files checked against its signatures, its
/// signature files validated, and its shapes forgotten when a new worker starts. `None` in its
/// place is a target whose signatures failed to load, or that has no file at all.
struct TargetWork<'x> {
    check_ruby: CheckRuby<'x>,
    validate: Validate<'x>,
    validate_libraries: ValidateLibraries<'x>,
    forget_shapes: Box<dyn Fn() + 'x>,
}

/// What the workers found, and the diagnostics of signature statuses that did not load.
#[derive(Default)]
struct Found {
    capture: bool,
    counters: (u64, u64),
    inputs: Vec<(String, Vec<u8>)>,
    ruby: HashMap<String, Vec<Diagnostic>>,
    signatures: HashMap<String, Vec<Diagnostic>>,
    libraries: Vec<(usize, String, Vec<Diagnostic>)>,
    facts: HashMap<String, crate::json_facts::RubyFacts>,
}

// Ruby jobs precede signature validation and are grouped by target. Only
// target zero starts with empty worker state. Preserve its complete input
// order per worker and the fresh names consumed before the next target.
struct FirstTarget {
    target: crate::project::Target,
    sources: Vec<std::sync::Arc<crate::rbs::env::SourceFile>>,
    workers: Vec<(Vec<(String, Vec<u8>)>, (u64, u64))>,
    ruby: HashMap<String, Vec<Diagnostic>>,
    facts: HashMap<String, crate::json_facts::RubyFacts>,
}

thread_local! {
    static FIRST: std::cell::RefCell<Option<FirstTarget>> = const { std::cell::RefCell::new(None) };
}

impl FirstTarget {
    fn matches(
        &self,
        project: &Steepfile,
        sources: &[std::sync::Arc<crate::rbs::env::SourceFile>],
        jobs: &[Vec<Job>],
    ) -> bool {
        let target = &project.targets[0];
        if target.implicitly_returns_nil != self.target.implicitly_returns_nil
            || self.sources.len() != sources.len()
            || !self.sources.iter().zip(sources).all(|(a,b)| std::sync::Arc::ptr_eq(a,b))
            || self.workers.len() != jobs.len()
        {
            return false;
        }
        self.workers.iter().zip(jobs).all(|((files, _), worker)| {
            let mut first = worker.iter().take_while(|j| j.target == 0);
            for (path, code) in files {
                let Some(job) = first.next() else { return false };
                if job.signature || job.library || job.path != *path
                    || target.ruby_config_for(path) != self.target.ruby_config_for(path)
                    || std::fs::read(project.base_dir.join(path)).ok().as_ref() != Some(code)
                {
                    return false;
                }
            }
            first.next().is_none()
        })
    }
}

/// Every file with its diagnostics, before the severity level filter, as `steep check` with
/// `workers` type check workers reports them. A signature file gets the diagnostics of the
/// target that owns it, and a Ruby file those of the target that checks it.
///
/// Each target's environment is loaded once, before the workers start, and every worker
/// reads it: Steep's workers each load the same environment, which does not change once
/// loaded. Each emulated worker builds its own definitions and starts with its own counter
/// of fresh type variables, its own interface shapes, and its own subtyping cache per
/// target, as each of Steep's worker processes does; that is what makes the printed names
/// `U(3)` agree.
pub fn check(
    project: &Steepfile,
    sources: &LibrarySources,
    ruby: &dyn RubyChecker,
    workers: usize,
) -> Result<Vec<Checked>, String> {
    check_paths(project, sources, ruby, workers, &FileSelection::default(), false)
}

fn check_paths(
    project: &Steepfile,
    sources: &LibrarySources,
    ruby: &dyn RubyChecker,
    workers: usize,
    selection: &FileSelection,
    session: bool,
) -> Result<Vec<Checked>, String> {
    let started = std::time::Instant::now();
    let mut jobs = ordered_jobs(project);
    // Drivers::Check#build_typecheck_params limits the jobs, not the signature
    // environment. The order of the arguments decides the fresh variable numbers.
    let base = project.absolute_path(Path::new("."));
    let selected: HashMap<PathBuf, usize> = selection
        .paths
        .iter()
        .enumerate()
        .map(|(index, path)| (project.absolute_path(path), index))
        .collect();
    let position = |path: &str| selected.get(&steepfile::clean(&base.join(path))).copied();
    let active = selection.active_groups(project);
    let include = |target: usize, path: &str, signature: bool| {
        if !selected.is_empty() {
            return position(path).is_some();
        }
        if (signature && selection.validation == Validation::Skip)
            || (!signature && selection.skip_code)
        {
            return false;
        }
        if selection.groups.is_empty() {
            return true;
        }
        // The first matching group owns a path even when the target matches it too.
        let group = project.targets[target].groups.iter().position(|g| {
            if signature {
                g.signature_pattern().matches(path)
            } else {
                g.source_pattern().matches(path)
            }
        });
        // Drivers::Check#load_files adds other targets' signatures for a project
        // validation. Only an active subgroup also adds its siblings and parent.
        active.contains(&(target, group))
            || (signature
                && matches!(
                    selection.validation,
                    Validation::Project | Validation::Library
                )
                && active.iter().any(|(t, g)| *t != target || g.is_some()))
    };
    jobs.retain(|job| include(job.target, &job.path, job.signature));
    if !selected.is_empty() {
        jobs.sort_by_cached_key(|job| (job.signature, position(&job.path)));
    }
    if selection.validation == Validation::Library && selected.is_empty() {
        for t in 0..project.targets.len() {
            if selection.groups.is_empty() || active.iter().any(|(at, _)| *at == t) {
                jobs.push(Job {
                    target: t,
                    path: String::new(),
                    signature: true,
                    library: true,
                });
            }
        }
    }
    let mut jobs = deal(jobs, workers);
    timing("jobs assigned", started);
    let mut found = Found::default();
    let loaded = load_targets(project, sources, &jobs)?;
    for load in loaded.iter().flatten() {
        if let TargetLoad::Failed { diagnostics, .. } = load {
            found.signatures.extend(diagnostics.clone());
        }
    }
    timing("targets loaded", started);
    let mut saved = None;
    let mut offsets = vec![(0, 0); jobs.len()];
    if session {
        // Consume the snapshot once. A skip request can reuse a preceding
        // group check even if it adds test targets with separate type caches.
        let prior = FIRST.with(|slot| slot.take());
        if let Some(Some(TargetLoad::Loaded(env))) = loaded.first() {
            if selection.validation == Validation::Group {
                saved = Some(FirstTarget {
                    target: project.targets[0].clone(),
                    sources: env.inputs().to_vec(),
                    workers: Vec::new(),
                    ruby: HashMap::default(),
                    facts: HashMap::default(),
                });
            } else if selection.validation == Validation::Skip
                && let Some(first) = prior
                && first.matches(project, env.inputs(), &jobs)
            {
                for ((worker, offset), (files, counters)) in jobs.iter_mut().zip(&mut offsets).zip(first.workers) {
                    worker.drain(..files.len());
                    *offset = counters;
                }
                found.ruby = first.ruby;
                found.facts = first.facts;
                timing("first target reused", started);
            }
        }
    }
    let capture = saved.is_some();
    let loads = &loaded;
    // Each emulated worker runs on a thread of its own, as Steep's run in processes of their
    // own: every thread numbers its own fresh variables and keeps its own definitions and
    // caches, so running them at once changes no printed name.
    let results: Vec<Result<Found, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .iter()
            .zip(offsets)
            .map(|(worker, counters)| {
                std::thread::Builder::new()
                    // Deeply nested Ruby recurses deeply in the type construction.
                    .stack_size(512 * 1024 * 1024)
                    .spawn_scoped(scope, move || {
                        let mut found = Found { capture, counters, ..Found::default() };
                        Ty::swap_fresh_counter(0);
                        let started = std::time::Instant::now();
                        THREAD_START.with(|c| c.set(Some(started)));
                        build_targets(
                            project,
                            loads,
                            ruby,
                            std::slice::from_ref(worker),
                            0,
                            Vec::new(),
                            &mut found,
                        )
                        .map(|()| found)
                        .inspect(|_| timing("worker done", started))
                    })
                    .expect("spawn a worker thread")
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("a worker thread panicked".to_string()))
            })
            .collect()
    });
    if leave_to_exit() {
        // The loaded targets, like the workers' caches, are left to the process exit.
        std::mem::forget(loaded);
    }
    for result in results {
        let f = result?;
        if let Some(first) = &mut saved {
            first.workers.push((f.inputs, f.counters));
        }
        found.ruby.extend(f.ruby);
        found.signatures.extend(f.signatures);
        found.libraries.extend(f.libraries);
        found.facts.extend(f.facts);
    }
    found.libraries.sort_by_key(|(target, _, _)| *target);
    timing("workers joined", started);
    let owners: HashMap<String, usize> = crate::signature::service::signature_paths(project)
        .into_iter()
        .collect();
    let ruby_owners: HashMap<String, usize> = ruby_paths(project).into_iter().collect();
    let mut checked: Vec<Checked> = files(project)
        .into_iter()
        .filter(|(target, path, signature)| include(*target, path, *signature))
        .map(|(target, path, signature)| {
            let (owner, table) = if signature {
                (owners.get(&path), &found.signatures)
            } else {
                (ruby_owners.get(&path), &found.ruby)
            };
            let diagnostics = if owner == Some(&target) {
                table.get(&path).cloned().unwrap_or_default()
            } else {
                Vec::new()
            };
            // Every target that lists a Ruby file reads the one typing of it, as Steep keeps
            // one `SourceFile` per path; a file never checked is one whose target did not load.
            let facts =
                (!signature && ruby_owners.contains_key(&path) && crate::json_facts::recording())
                    .then(|| {
                        found
                            .facts
                            .get(&path)
                            .cloned()
                            .unwrap_or_else(crate::json_facts::RubyFacts::signature_error)
                    });
            Checked {
                path,
                diagnostics,
                facts,
            }
        })
        .collect();
    for (_, path, diagnostics) in found.libraries {
        checked.push(Checked {
            path,
            diagnostics,
            facts: None,
        });
    }
    if let Some(mut first) = saved {
        let kept = |path: &String| ruby_owners.get(path) == Some(&0);
        found.ruby.retain(|path, _| kept(path));
        found.facts.retain(|path, _| kept(path));
        first.ruby = found.ruby;
        first.facts = found.facts;
        FIRST.with(|slot| *slot.borrow_mut() = Some(first));
    }
    Ok(checked)
}

/// The environment of each target some worker has a job of, in target order; `None` for
/// the others. The targets usually read the same libraries, which are loaded once.
fn load_targets(
    project: &Steepfile,
    sources: &LibrarySources,
    jobs: &[Vec<Job>],
) -> Result<Vec<Option<TargetLoad>>, String> {
    crate::signature::service::keep_libraries();
    let loaded = (0..project.targets.len())
        .map(|index| {
            let used = jobs.iter().flatten().any(|j| j.target == index);
            used.then(|| crate::signature::service::load_target(project, index, sources))
                .transpose()
        })
        .collect();
    crate::signature::service::stop_keeping_libraries();
    loaded
}

/// Builds target `index`'s hierarchy for this worker and, inside it, those of the targets
/// after it; with every target built, runs the worker's jobs. Nesting keeps each hierarchy
/// alive without one owning another.
fn build_targets<'x>(
    project: &'x Steepfile,
    loads: &'x [Option<TargetLoad>],
    ruby: &'x dyn RubyChecker,
    jobs: &[Vec<Job>],
    index: usize,
    mut work: Vec<Option<TargetWork<'_>>>,
    found: &mut Found,
) -> Result<(), String> {
    if index == project.targets.len() {
        return run_workers(project, jobs, work, found);
    }
    let used = jobs.iter().flatten().any(|j| j.target == index);
    let target = &project.targets[index];
    let env = match loads[index].as_ref().filter(|_| used) {
        Some(TargetLoad::Loaded(env)) => env,
        // Steep checks no Ruby file of a target whose signatures failed, but each of them
        // reports the errors of the target's library files.
        Some(TargetLoad::Failed { library_errors, .. }) if !library_errors.is_empty() => {
            let kinds: Vec<_> = library_errors.iter().map(LibraryError::kind).collect();
            // The list takes the lifetime of this target, which the targets before it outlive.
            let mut work: Vec<Option<TargetWork<'_>>> = work;
            work.push(Some(TargetWork {
                check_ruby: Box::new(move |code, path, _| {
                    type_check::library_rbs_errors(code, &kinds, target.ruby_config_for(path))
                }),
                validate: Box::new(|_, _| None),
                validate_libraries: Box::new(|_| Vec::new()),
                forget_shapes: Box::new(|| {}),
            }));
            return build_targets(project, loads, ruby, jobs, index + 1, work, found);
        }
        _ => {
            work.push(None);
            return build_targets(project, loads, ruby, jobs, index + 1, work, found);
        }
    };
    env.with_target(|loaded| {
        let hierarchy = loaded.hierarchy;
        let factory = hierarchy.factory();
        let mut type_check = ruby.for_target(hierarchy);
        let loaded = &loaded;
        // The list takes the lifetime of this target's hierarchy, which the targets before it
        // outlive.
        let mut work: Vec<Option<TargetWork<'_>>> = work;
        work.push(Some(TargetWork {
            check_ruby: Box::new(move |code, path, cache| {
                type_check::check_file(
                    code,
                    path,
                    &factory,
                    &mut |source| type_check(source, cache),
                    target.ruby_config_for(path),
                )
            }),
            validate: Box::new(move |path, cache| Some(loaded.validate_signature(path, cache))),
            validate_libraries: Box::new(move |cache| {
                loaded.validate_library_signatures(&project.base_dir, cache)
            }),
            forget_shapes: Box::new(move || hierarchy.builder().clear()),
        }));
        build_targets(project, loads, ruby, jobs, index + 1, work, found)
    })
}

/// Each worker in turn, from a counter of 0 and with nothing cached, through its jobs.
fn run_workers(
    project: &Steepfile,
    jobs: &[Vec<Job>],
    mut work: Vec<Option<TargetWork<'_>>>,
    found: &mut Found,
) -> Result<(), String> {
    let started = THREAD_START
        .with(|c| c.get())
        .unwrap_or_else(std::time::Instant::now);
    timing("targets loaded", started);
    let saved = Ty::swap_fresh_counter(0);
    let result = (|| {
        for worker in jobs {
            Ty::swap_fresh_counter(found.counters.0);
            crate::type_inference::case_when::swap_case_counter(found.counters.1);
            for w in work.iter().flatten() {
                (w.forget_shapes)();
            }
            let mut caches: Vec<Cache> = (0..work.len()).map(|_| Cache::default()).collect();
            for job in worker {
                let cache = &mut caches[job.target];
                let Some(w) = work[job.target].as_mut() else {
                    continue;
                };
                if job.library {
                    for (path, ds) in (w.validate_libraries)(cache) {
                        found.libraries.push((job.target, path, ds));
                    }
                } else if job.signature {
                    if let Some(ds) = (w.validate)(&job.path, cache) {
                        found.signatures.insert(job.path.clone(), ds);
                    }
                } else {
                    let full = project.base_dir.join(&job.path);
                    let code = std::fs::read(&full)
                        .map_err(|e| format!("cannot read {}: {e}", full.display()))?;
                    let ds = (w.check_ruby)(&code, &job.path, cache);
                    if found.capture && job.target == 0 {
                        use crate::type_inference::case_when::swap_case_counter;
                        found.inputs.push((job.path.clone(), code));
                        found.counters = (Ty::swap_fresh_counter(0), swap_case_counter(0));
                        Ty::swap_fresh_counter(found.counters.0);
                        swap_case_counter(found.counters.1);
                    }
                    found.ruby.insert(job.path.clone(), ds);
                    if let Some(facts) = crate::json_facts::take_file() {
                        found.facts.insert(job.path.clone(), facts);
                    }
                }
            }
            if leave_to_exit() {
                std::mem::forget(caches);
            }
        }
        Ok(())
    })();
    Ty::swap_fresh_counter(saved);
    timing("jobs checked", started);
    if leave_to_exit() {
        // The type checkers' caches, like the loaded targets, are left to the process exit.
        std::mem::forget(work);
    }
    result
}

fn leave_to_exit() -> bool {
    crate::signature::service::LEAVE_TO_EXIT.load(std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    static THREAD_START: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// With `SCARP_TIMING` set, prints on standard error how long a phase took.
fn timing(what: &str, since: std::time::Instant) {
    if std::env::var_os("SCARP_TIMING").is_some() {
        let rss = std::fs::read_to_string("/proc/self/status")
            .ok()
            .map(|s| {
                let field = |name: &str| {
                    s.lines()
                        .find(|l| l.starts_with(name))
                        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                        .unwrap_or_default()
                };
                format!("{} {}", field("VmRSS:"), field("VmHWM:"))
            })
            .unwrap_or_default();
        eprintln!(
            "{:?} {what}: {:.3} s {rss}",
            std::thread::current().id(),
            since.elapsed().as_secs_f64()
        );
    }
}

/// Where libraries come from when `steep` runs in the working directory: the project's rbs
/// and the gems Ruby has installed, seen through the bundle when there is one.
/// `SCARP_GEM_PATH` (directories joined with `:`) stands for `Gem.path`. With
/// `SCARP_RUBY_VERSION` (`RbConfig::CONFIG["ruby_version"]`) beside it, the path is taken as a
/// Ruby without Bundler prints it, as the one scarp would start: the gem's `exe/scarp` passes
/// both from the Ruby it runs in, so the binary starts no Ruby of its own and asks the Ruby the
/// person ran.
pub fn library_sources() -> Result<LibrarySources, String> {
    let cannot = |e: std::io::Error| {
        format!("cannot run ruby to find the gem paths (set SCARP_GEM_PATH): {e}")
    };
    // A given `Gem.path` without a Ruby version stands for the one `bundle exec` shows, so the
    // bundle's own path is not added to it; the one Ruby prints without Bundler lacks that path.
    // Under `bundle exec` the gem passes a version too, and the bundle's path is then added
    // twice, which finds the same gems.
    let given = std::env::var_os("SCARP_GEM_PATH");
    let (paths, ruby_version): (Vec<PathBuf>, Option<String>) = match given {
        Some(p) => (
            std::env::split_paths(&p).collect(),
            std::env::var("SCARP_RUBY_VERSION")
                .ok()
                .filter(|v| !v.is_empty()),
        ),
        None => {
            let out = std::process::Command::new("ruby")
                .args([
                    "-e",
                    "print [RbConfig::CONFIG[%q(ruby_version)], *Gem.path].join(%q(\n))",
                ])
                .output()
                .map_err(cannot)?;
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let mut lines = text.lines();
            let version = lines.next().map(str::to_string);
            (lines.map(PathBuf::from).collect(), version)
        }
    };
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let gems = Gems::discover(paths, &cwd, ruby_version.as_deref());
    let rbs_dir = match std::env::var_os("SCARP_RBS_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => match gems.locked_rbs_dir()? {
            Some(dir) => dir,
            None => default_rbs_dir()?,
        },
    };
    Ok(LibrarySources { rbs_dir, gems })
}

/// The same core and stdlib used by a check in this directory.
pub fn rbs_dir() -> Result<PathBuf, String> {
    library_sources().map(|sources| sources.rbs_dir)
}

fn default_rbs_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("SCARP_DEFAULT_RBS_DIR") {
        return Ok(PathBuf::from(dir));
    }
    let out = std::process::Command::new("ruby")
        .args([
            "-e",
            "spec = %w[4.3.0 4.4.0 4.2.0].filter_map { |v| Gem::Specification.find_all_by_name(%q(rbs), v).first }.first; print spec.full_gem_path if spec",
        ])
        .output()
        .map_err(|e| format!("cannot run ruby to find the rbs gem (set SCARP_RBS_DIR): {e}"))?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(
            "no rbs gem 4.3.0, 4.3.0, or 4.4.0 is installed (set SCARP_RBS_DIR to its directory)"
                .into(),
        );
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

pub fn run(options: &Options) -> Result<i32, String> {
    run_check(options, true, None)
}

/// An optional precondition on a full document. Consult the actual
/// declaration names of calls, including calls with no matching overload.
/// File selection would change worker order and fresh variable numbers.
pub(crate) struct CallFilter {
    paths: crate::hashed::HashSet<String>,
    names: crate::hashed::HashSet<String>,
}

impl CallFilter {
    pub(crate) fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut paths = crate::hashed::HashSet::default();
        let mut names = crate::hashed::HashSet::default();
        for line in text.lines() {
            match line.split_once('\t') {
                Some(("path", value)) => paths.insert(value.to_owned()),
                Some(("name", value)) => names.insert(value.to_owned()),
                _ => return Err("invalid call filter".into()),
            };
        }
        if paths.is_empty() || names.is_empty() {
            return Err("empty call filter".into());
        }
        Ok(Self { paths, names })
    }

    fn absent(&self, checked: &[Checked]) -> bool {
        let mut unseen = self.paths.clone();
        for file in checked {
            if !self.paths.contains(&file.path) {
                continue;
            }
            let Some(calls) = file.facts.as_ref().and_then(|facts| facts.calls.as_ref()) else {
                return false;
            };
            if calls.iter().any(|call| {
                call.method_decls.as_ref().is_some_and(|decls| {
                    decls.iter().any(|name| self.names.contains(name))
                })
            }) {
                return false;
            }
            unseen.remove(&file.path);
        }
        unseen.is_empty()
    }
}

pub(crate) fn run_check(
    options: &Options,
    once: bool,
    filter: Option<&CallFilter>,
) -> Result<i32, String> {
    let started = std::time::Instant::now();
    let project = steepfile::load(&options.steepfile).map_err(|e| e.to_string())?;
    if !options.expressions.is_empty() {
        return crate::expressions::run(&project, options);
    }
    crate::signature::service::LEAVE_TO_EXIT.store(once, std::sync::atomic::Ordering::Relaxed);
    timing("steepfile loaded", started);
    let sources = library_sources()?;
    timing("library sources found", started);
    crate::json_output::set_recording(options.json);
    crate::json_facts::set_recording(options.json);
    crate::json_facts::set_call_sites(options.json && options.calls);
    crate::json_results::enable(options.json && options.results);
    crate::fixes::enable(options.fixes);
    crate::exact_joins::enable(options.exact_joins);
    crate::untyped_answers::enable(&options.untyped_answers);
    let mut checked = check_paths(
        &project,
        &sources,
        &crate::construction::checker::Checker,
        options.jobs.jobs_count_value(),
        &options.selection,
        !once,
    )?;
    timing("checked", started);
    if filter.is_some_and(|query| query.absent(&checked)) {
        return Ok(3);
    }
    // `Drivers::Check#run` drops what the severity level does not keep before anything is
    // printed or saved.
    for c in &mut checked {
        c.diagnostics
            .retain(|d| type_check::keep_diagnostic(d, options.severity_level));
    }
    if let Some(path) = options.with_expectations.as_ref().filter(|_| !options.json) {
        return test_expectations(&project, &checked, &options.selection.paths, path);
    }
    if let Some(path) = &options.save_expectations {
        let mut saved = expectation_files(&project, &options.selection.paths);
        let mut files: Vec<(String, Vec<Diagnostic>)> = checked
            .iter()
            .filter(|c| saved.contains(&c.path))
            .map(|c| (c.path.clone(), c.diagnostics.clone()))
            .collect();
        let yaml = if path.is_file() {
            // Steep clears the entry of every file it lists and did not check: those a group
            // or file-kind filter skips, and, with explicit paths, each signature file not
            // named. Entries of files it does not list, as deleted ones, stay.
            for (file, _) in &files {
                saved.remove(file);
            }
            files.extend(saved.into_iter().map(|file| (file, Vec::new())));
            let existing = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            crate::expectations::merge(&existing, &files)
                .map_err(|e| format!("cannot read {}: {e}", display(path)))?
        } else {
            crate::expectations::to_yaml(&files)
        };
        std::fs::write(path, yaml).map_err(|e| e.to_string())?;
        timing("saved", started);
        if !options.json {
            println!("Saved expectations in {}...", display(path));
            return Ok(0);
        }
    }
    if options.json {
        return write_json(&project, &sources, &checked, options.output.as_deref());
    }
    let total: usize = checked.iter().map(|c| c.diagnostics.len()).sum();
    if total == 0 {
        println!("No type error detected. 🫖");
        Ok(0)
    } else {
        let files = checked.iter().filter(|c| !c.diagnostics.is_empty()).count();
        for c in checked.iter().filter(|c| !c.diagnostics.is_empty()) {
            let text = std::fs::read(project.base_dir.join(&c.path)).unwrap_or_default();
            for d in &c.diagnostics {
                print!("{}", report(options.github, &c.path, &text, d));
            }
        }
        println!(
            "Detected {total} {} from {files} {}",
            if total == 1 { "problem" } else { "problems" },
            if files == 1 { "file" } else { "files" }
        );
        Ok(1)
    }
}

/// `Drivers::Check#print_expectations`: every file of the targets' patterns against the
/// entries of the expectations file at `path`, which is relative to the working directory.
fn test_expectations(
    project: &Steepfile,
    checked: &[Checked],
    named: &[PathBuf],
    path: &Path,
) -> Result<i32, String> {
    use crate::expectations::Standing;
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", display(path)))?;
    let entries: HashMap<String, Vec<Diagnostic>> = crate::expectations::read(&text)
        .map_err(|e| format!("cannot read {}: {e}", display(path)))?
        .into_iter()
        .collect();
    let mut paths: Vec<String> = expectation_files(project, named).into_iter().collect();
    paths.sort_by(|a, b| crate::expectations::pathname_cmp(a, b));
    let (mut expected, mut unexpected, mut missing) = (0, 0, 0);
    for path in &paths {
        // A file two targets list is checked once; the first entry carries its diagnostics.
        let actual = checked
            .iter()
            .filter(|c| c.path == *path)
            .map(|c| c.diagnostics.as_slice())
            .find(|ds| !ds.is_empty())
            .unwrap_or_default();
        let known = entries.get(path).map(Vec::as_slice).unwrap_or_default();
        let source = std::fs::read(project.base_dir.join(path)).unwrap_or_default();
        for (standing, d) in crate::expectations::compare(known, actual) {
            match standing {
                Standing::Expected => expected += 1,
                Standing::Unexpected => {
                    unexpected += 1;
                    print!("{}", format_diagnostic("+ ", path, Some(&source), &d));
                }
                Standing::Missing => {
                    missing += 1;
                    print!("{}", format_diagnostic("- ", path, None, &d));
                }
            }
        }
    }
    let counted =
        |n: usize, what: &str| format!("{n} {what} diagnostic{}", if n == 1 { "" } else { "s" });
    if unexpected == 0 && missing == 0 {
        println!("Expectations satisfied:");
        println!("  {}", counted(expected, "expected"));
        return Ok(0);
    }
    println!();
    println!("Expectations unsatisfied:");
    println!("  {}", counted(expected, "expected"));
    println!("  + {}", counted(unexpected, "unexpected"));
    println!("  - {}", counted(missing, "missing"));
    Ok(1)
}

/// `--format=json`: the files `--save-expectations` writes, each with every diagnostic kept,
/// and the exit status of the console report (1 when anything is reported).
fn write_json(
    project: &Steepfile,
    sources: &LibrarySources,
    checked: &[Checked],
    output: Option<&Path>,
) -> Result<i32, String> {
    let saved = expectation_files(project, &[]);
    let signatures: crate::hashed::HashSet<String> =
        crate::signature::service::signature_paths(project)
            .into_iter()
            .map(|(p, _)| p)
            .collect();
    let mut seen = crate::hashed::HashSet::default();
    let files: Vec<crate::json_output::File<'_>> = checked
        .iter()
        // A file two targets list is checked once; the first entry carries its diagnostics.
        .filter(|c| saved.contains(&c.path) && seen.insert(c.path.as_str()))
        .map(|c| crate::json_output::File {
            path: &c.path,
            signature: signatures.contains(&c.path),
            diagnostics: &c.diagnostics,
            ruby: c.facts.as_ref(),
        })
        .collect();
    let targets = crate::json_targets::targets(project, sources);
    let text = crate::json_output::document(&files, &targets);
    match output {
        Some(path) => std::fs::write(path, text)
            .map_err(|e| format!("cannot write {}: {e}", display(path)))?,
        None => {
            use std::io::Write;
            std::io::stdout()
                .write_all(text.as_bytes())
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(i32::from(checked.iter().any(|c| !c.diagnostics.is_empty())))
}

/// One diagnostic of the console report, with the line Steep prints after it.
pub fn report(github: bool, path: &str, text: &[u8], d: &Diagnostic) -> String {
    if github {
        github_command(path, d) + "\n"
    } else {
        print_diagnostic(path, text, d) + "\n"
    }
}

/// `DiagnosticPrinter::GitHubActionsFormatter#print`.
fn github_command(path: &str, d: &Diagnostic) -> String {
    let severity = match d.severity {
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Information | Level::Hint => "notice",
    };
    let message = format!("[{}] {}", d.code, d.message)
        .replace('%', "%25")
        .replace('\n', "%0A")
        .replace('\r', "%0D");
    format!(
        "::{severity} file={path},line={},endLine={},col={},endColumn={}::{message}",
        d.start.line + 1,
        d.end.line + 1,
        d.start.character,
        d.end.character
    )
}

/// `DiagnosticPrinter::CodeFormatter#print` without colors, as Rainbow prints when the output
/// is not a terminal. `text` is the file as read; the source line is cut in characters.
pub fn print_diagnostic(path: &str, text: &[u8], d: &Diagnostic) -> String {
    format_diagnostic("", path, Some(text), d)
}

/// `print_diagnostic` with `prefix` on each line, and without a source line where there is no
/// `text`, as an expectation nothing met is printed.
fn format_diagnostic(prefix: &str, path: &str, text: Option<&[u8]>, d: &Diagnostic) -> String {
    let mut out = String::new();
    let mut lines = d.message.split('\n');
    let header = lines.next().unwrap_or("");
    let rest: Vec<&str> = lines.collect();
    let severity = match d.severity {
        Level::Error => "error",
        Level::Warning => "warning",
        Level::Information => "information",
        Level::Hint => "hint",
    };
    out.push_str(&format!(
        "{prefix}{path}:{}:{}: [{severity}] {header}\n",
        d.start.line + 1,
        d.start.character
    ));
    for line in &rest {
        out.push_str(&format!("{prefix}│ {line}\n"));
    }
    if !rest.is_empty() {
        out.push_str(&format!("{prefix}│\n"));
    }
    out.push_str(&format!("{prefix}│ Diagnostic ID: {}\n", d.code));
    out.push_str(&format!("{prefix}│\n"));
    let Some(text) = text else {
        out.push_str(&format!("{prefix}└ (no source code available)\n{prefix}\n"));
        return out;
    };
    // `RBS::Buffer#lines`: each line without its newline.
    let content = String::from_utf8_lossy(text);
    let source_lines: Vec<&str> = content
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let line: Vec<char> = source_lines
        .get(d.start.line)
        .map(|l| l.chars().collect())
        .unwrap_or_default();
    let cut = |a: usize, b: usize| -> String {
        line[a.min(line.len())..b.min(line.len())].iter().collect()
    };
    let leading = cut(0, d.start.character);
    let (subject, trailing) = if d.start.line == d.end.line {
        (
            cut(d.start.character, d.end.character.max(d.start.character)),
            cut(d.end.character, line.len()),
        )
    } else {
        (cut(d.start.character, line.len()), String::new())
    };
    out.push_str(&format!("{prefix}└ {leading}{subject}{trailing}\n"));
    out.push_str(&format!(
        "{prefix}  {}{}\n",
        " ".repeat(leading.chars().count()),
        "~".repeat(subject.chars().count())
    ));
    out
}

fn display(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
