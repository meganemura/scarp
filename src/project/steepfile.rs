//! Reads a Steepfile into targets.
//!
//! A Steepfile is Ruby that Steep evaluates with `instance_eval`. scarp does not run Ruby, so it
//! interprets the subset that Steepfiles use: the target DSL with its library options
//! (`library`, `repo_path`, `stdlib_path`, `collection_config`, `disable_collection`), local
//! variables and constants, string and symbol literals, `if`/`unless`, `Steep::Diagnostic::Ruby`
//! presets and their `hash[...] = level` edits, a loop over `Pathname.glob`, the `Pathname` and
//! `FileUtils` calls that prepare a directory, and `Bundler::Definition.build`, read from the
//! bundle's lockfile. Anything else is an error that names its line, so a Steepfile is never
//! read differently from Steep without a word.
//!
//! A relative path in Ruby code is relative to the working directory, as it is for Steep; only
//! the DSL's patterns and library paths are relative to the Steepfile's directory.

use crate::hashed::HashMap;
use std::path::{Path, PathBuf};

use ruby_prism::Node;

use crate::diagnostic::{Level, RubyConfig};
use crate::project::glob;
use crate::rbs::gems::{LockedSource, Lockfile};

/// `Project::Options`: where a target's library signatures come from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LibraryOptions {
    pub libraries: Vec<String>,
    /// `repo_path`, as written.
    pub repo_paths: Vec<PathBuf>,
    /// `stdlib_path(core_root:, stdlib_root:)`, as written.
    pub core_root: Option<PathBuf>,
    pub stdlib_root: Option<PathBuf>,
    /// The collection configuration, absolute: the one `collection_config` names, or
    /// `rbs_collection.yaml` beside the Steepfile when it exists and none was named.
    pub collection_config_path: Option<PathBuf>,
}

/// `LibraryOptions` of the DSL while a block runs.
#[derive(Clone, Debug, Default)]
struct LibraryDsl {
    libraries: Vec<String>,
    repo_paths: Vec<PathBuf>,
    core_root: Option<PathBuf>,
    stdlib_root: Option<PathBuf>,
    /// `None` is unset, `Some(None)` is `disable_collection`.
    collection_config_path: Option<Option<PathBuf>>,
    configured: bool,
}

impl LibraryDsl {
    /// `to_library_options`.
    fn options(&self, base_dir: &Path) -> LibraryOptions {
        let collection_config_path = match &self.collection_config_path {
            Some(path) => path.clone(),
            None => {
                let default = base_dir.join("rbs_collection.yaml");
                default.is_file().then_some(default)
            }
        };
        LibraryOptions {
            libraries: self.libraries.clone(),
            repo_paths: self.repo_paths.clone(),
            core_root: self.core_root.clone(),
            stdlib_root: self.stdlib_root.clone(),
            collection_config_path,
        }
    }
}

/// `Project::Group`: patterns of a target whose Ruby files have a diagnostics configuration
/// of their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub sources: Vec<String>,
    pub ignored_sources: Vec<String>,
    pub signatures: Vec<String>,
    pub ignored_signatures: Vec<String>,
    /// The group's configuration, or the target's when the group set none.
    pub ruby_config: RubyConfig,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub sources: Vec<String>,
    pub ignored_sources: Vec<String>,
    pub signatures: Vec<String>,
    pub ignored_signatures: Vec<String>,
    /// The target's own library options; `None` when the target configured none, and the
    /// project's apply (`Target#options`).
    pub options: Option<LibraryOptions>,
    pub unreferenced: bool,
    pub implicitly_returns_nil: bool,
    pub ruby_config: RubyConfig,
    pub groups: Vec<Group>,
}

impl Target {
    fn new(name: String) -> Target {
        Target {
            name,
            sources: Vec::new(),
            ignored_sources: Vec::new(),
            signatures: Vec::new(),
            ignored_signatures: Vec::new(),
            options: None,
            unreferenced: false,
            implicitly_returns_nil: false,
            ruby_config: RubyConfig::default_preset(),
            groups: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Steepfile {
    /// The directory the Steepfile is in; patterns are relative to it.
    pub base_dir: PathBuf,
    pub targets: Vec<Target>,
    /// The library options given outside any target.
    pub global_options: LibraryOptions,
    /// What Ruby's `warn` would say of the file, by line.
    pub warnings: Vec<(usize, String)>,
}

impl Steepfile {
    /// `Target#options`: the target's own library options, or the project's.
    pub fn options_of<'a>(&'a self, target: &'a Target) -> &'a LibraryOptions {
        target.options.as_ref().unwrap_or(&self.global_options)
    }

    /// `Project#absolute_path`. Steep's `base_dir` is absolute, and the path names a library
    /// file in messages (`Ruby::LibraryRBSError`), so a relative one is made absolute too.
    pub fn absolute_path(&self, path: &Path) -> PathBuf {
        let base = if self.base_dir.is_absolute() {
            self.base_dir.clone()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(&self.base_dir))
                .unwrap_or_else(|_| self.base_dir.clone())
        };
        clean(&base.join(path))
    }
}

/// `Pathname#cleanpath`: `.` dropped and `..` folded, without touching the file system.
pub fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}
#[derive(Debug)]
pub struct SteepfileError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for SteepfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Steepfile:{}: {}", self.line, self.message)
    }
}

#[derive(Clone, Debug)]
enum Value {
    Nil,
    Bool(bool),
    Str(String),
    Sym(String),
    Path(PathBuf),
    Array(Vec<Value>),
    /// `Steep::Diagnostic::Ruby` (or a constant path below it), kept as its name.
    Const(Vec<String>),
    /// A diagnostics hash under edit: a preset with changes.
    Config(RubyConfig),
    /// `Bundler::Definition.build`, read from the bundle's lockfile.
    Definition(Lockfile),
    /// A `Bundler::Dependency`: its name and its source.
    Dependency(String, Option<LockedSource>),
    /// A `Bundler::Source`.
    Source(LockedSource),
}

/// The diagnostic Steep 2.2 dropped. A Steepfile may still set its level, which does nothing.
const REMOVED_DIAGNOSTIC: &str = "ImplicitBreakValueMismatch";

struct Eval<'a> {
    src: &'a [u8],
    base_dir: PathBuf,
    locals: HashMap<String, Value>,
    targets: Vec<Target>,
    /// The target whose block is running.
    current: Option<Target>,
    /// The group whose block is running, with the configuration it set so far.
    current_group: Option<(Group, Option<RubyConfig>)>,
    /// The groups of the current target, each with the configuration it set.
    groups: Vec<(Group, Option<RubyConfig>)>,
    /// The name of the block parameter that holds the diagnostics hash, inside
    /// `configure_code_diagnostics do |hash| ... end`.
    config_param: Option<String>,
    /// The project's library options, given outside any target.
    global_library: LibraryDsl,
    /// The library options of the target whose block is running.
    current_library: LibraryDsl,
    warnings: Vec<(usize, String)>,
}

type R<T> = Result<T, SteepfileError>;

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl<'a> Eval<'a> {
    fn line_of(&self, node: &Node<'_>) -> usize {
        let at = node.location().start() as usize;
        self.src[..at].iter().filter(|&&b| b == b'\n').count() + 1
    }

    fn err<T>(&self, node: &Node<'_>, message: impl Into<String>) -> R<T> {
        Err(SteepfileError {
            line: self.line_of(node),
            message: message.into(),
        })
    }

    fn statements(&mut self, node: Option<Node<'_>>) -> R<Value> {
        let mut last = Value::Nil;
        if let Some(node) = node {
            if let Some(stmts) = node.as_statements_node() {
                for stmt in &stmts.body() {
                    last = self.expr(&stmt)?;
                }
            } else {
                last = self.expr(&node)?;
            }
        }
        Ok(last)
    }

    fn const_path(&self, node: &Node<'_>) -> Option<Vec<String>> {
        if let Some(c) = node.as_constant_read_node() {
            return Some(vec![text(c.name().as_slice())]);
        }
        if let Some(c) = node.as_constant_path_node() {
            let mut path = match c.parent() {
                Some(parent) => self.const_path(&parent)?,
                None => Vec::new(),
            };
            path.push(text(c.name()?.as_slice()));
            return Some(path);
        }
        None
    }

    fn expr(&mut self, node: &Node<'_>) -> R<Value> {
        if let Some(s) = node.as_string_node() {
            return Ok(Value::Str(text(s.unescaped())));
        }
        if let Some(s) = node.as_symbol_node() {
            return Ok(Value::Sym(text(s.unescaped())));
        }
        if node.as_true_node().is_some() {
            return Ok(Value::Bool(true));
        }
        if node.as_false_node().is_some() {
            return Ok(Value::Bool(false));
        }
        if node.as_nil_node().is_some() {
            return Ok(Value::Nil);
        }
        if let Some(a) = node.as_array_node() {
            let mut items = Vec::new();
            for e in &a.elements() {
                items.push(self.expr(&e)?);
            }
            return Ok(Value::Array(items));
        }
        if let Some(w) = node.as_local_variable_write_node() {
            let v = self.expr(&w.value())?;
            self.locals.insert(text(w.name().as_slice()), v.clone());
            return Ok(v);
        }
        if let Some(r) = node.as_local_variable_read_node() {
            let name = text(r.name().as_slice());
            return match self.locals.get(&name) {
                Some(v) => Ok(v.clone()),
                None => self.err(node, format!("undefined local variable `{name}`")),
            };
        }
        if let Some(w) = node.as_constant_write_node() {
            // `D = Steep::Diagnostic` is common; keep it as a local alias.
            let v = self.expr(&w.value())?;
            self.locals.insert(text(w.name().as_slice()), v.clone());
            return Ok(v);
        }
        if let Some(path) = self.const_path(node) {
            let path = self.resolve_const(path);
            if path.ends_with(&["Ruby".to_string(), REMOVED_DIAGNOSTIC.to_string()]) {
                self.warnings.push((
                    self.line_of(node),
                    format!(
                        "`Steep::Diagnostic::Ruby::{REMOVED_DIAGNOSTIC}` has been removed and has \
                         no effect. Use `Steep::Diagnostic::Ruby::BreakTypeMismatch` instead."
                    ),
                ));
            }
            return Ok(Value::Const(path));
        }
        if let Some(call) = node.as_call_node() {
            return self.call(node, &call);
        }
        if let Some(i) = node.as_if_node() {
            let cond = self.expr(&i.predicate())?;
            return if truthy(&cond) {
                self.statements(i.statements().map(|s| s.as_node()))
            } else {
                match i.subsequent() {
                    Some(e) => match e.as_else_node() {
                        Some(e) => self.statements(e.statements().map(|s| s.as_node())),
                        None => self.expr(&e),
                    },
                    None => Ok(Value::Nil),
                }
            };
        }
        if let Some(u) = node.as_unless_node() {
            let cond = self.expr(&u.predicate())?;
            return if !truthy(&cond) {
                self.statements(u.statements().map(|s| s.as_node()))
            } else {
                match u.else_clause() {
                    Some(e) => self.statements(e.statements().map(|s| s.as_node())),
                    None => Ok(Value::Nil),
                }
            };
        }
        if let Some(a) = node.as_and_node() {
            let l = self.expr(&a.left())?;
            return if truthy(&l) {
                self.expr(&a.right())
            } else {
                Ok(l)
            };
        }
        if let Some(o) = node.as_or_node() {
            let l = self.expr(&o.left())?;
            return if truthy(&l) {
                Ok(l)
            } else {
                self.expr(&o.right())
            };
        }
        if let Some(p) = node.as_parentheses_node() {
            return self.statements(p.body());
        }
        self.err(node, "scarp does not read this Steepfile syntax yet")
    }

    /// Expands a leading alias such as `D` in `D::Ruby.strict`.
    fn resolve_const(&self, path: Vec<String>) -> Vec<String> {
        if let Some(Value::Const(prefix)) = self.locals.get(&path[0]) {
            let mut full = prefix.clone();
            full.extend(path[1..].iter().cloned());
            return full;
        }
        path
    }

    fn args(&mut self, call: &ruby_prism::CallNode<'_>) -> R<(Vec<Value>, Vec<(String, Value)>)> {
        let mut positional = Vec::new();
        let mut keywords = Vec::new();
        if let Some(args) = call.arguments() {
            for arg in &args.arguments() {
                if let Some(kw) = arg.as_keyword_hash_node() {
                    let mut pairs = Vec::new();
                    for elem in &kw.elements() {
                        let Some(assoc) = elem.as_assoc_node() else {
                            return self.err(&elem, "unsupported keyword argument");
                        };
                        pairs.push((self.expr(&assoc.key())?, self.expr(&assoc.value())?));
                    }
                    // Ruby passes a braceless hash whose keys are not all symbols as one
                    // positional hash: `configure_code_diagnostics(D::Ruby::NoMethod => nil)`.
                    if pairs.iter().all(|(k, _)| matches!(k, Value::Sym(_))) {
                        for (k, v) in pairs {
                            if let Value::Sym(k) = k {
                                keywords.push((k, v));
                            }
                        }
                    } else {
                        positional.push(Value::Array(
                            pairs
                                .into_iter()
                                .map(|(k, v)| Value::Array(vec![k, v]))
                                .collect(),
                        ));
                    }
                } else if let Some(hash) = arg.as_hash_node() {
                    // `configure_code_diagnostics(D::Ruby::NoMethod => :error)` style.
                    let mut edits = Vec::new();
                    for elem in &hash.elements() {
                        let Some(assoc) = elem.as_assoc_node() else {
                            return self.err(&elem, "unsupported hash element");
                        };
                        let key = self.expr(&assoc.key())?;
                        let value = self.expr(&assoc.value())?;
                        edits.push((elem.location().start(), key, value));
                    }
                    positional.push(Value::Array(
                        edits
                            .into_iter()
                            .map(|(_, k, v)| Value::Array(vec![k, v]))
                            .collect(),
                    ));
                } else {
                    positional.push(self.expr(&arg)?);
                }
            }
        }
        Ok((positional, keywords))
    }

    fn strings(&self, node: &Node<'_>, values: Vec<Value>) -> R<Vec<String>> {
        let mut out = Vec::new();
        for v in values {
            match v {
                Value::Str(s) | Value::Sym(s) => out.push(s),
                Value::Path(p) => out.push(p.to_string_lossy().into_owned()),
                Value::Array(items) => out.extend(self.strings(node, items)?),
                _ => return self.err(node, "expected a string"),
            }
        }
        Ok(out)
    }

    fn diagnostic_name(&self, node: &Node<'_>, v: &Value) -> R<String> {
        match v {
            Value::Const(path) if path.len() >= 2 && path[path.len() - 2] == "Ruby" => {
                Ok(path.last().unwrap().clone())
            }
            _ => self.err(node, "expected a Steep::Diagnostic::Ruby class"),
        }
    }

    fn level_of(&self, node: &Node<'_>, v: &Value) -> R<Option<Level>> {
        match v {
            Value::Nil => Ok(None),
            Value::Sym(s) => match Level::from_symbol(s) {
                Some(l) => Ok(Some(l)),
                None => self.err(node, format!("unknown severity :{s}")),
            },
            _ => self.err(node, "expected a severity symbol or nil"),
        }
    }

    fn apply_config_edits(
        &self,
        node: &Node<'_>,
        config: &mut RubyConfig,
        edits: Vec<Value>,
    ) -> R<()> {
        for edit in edits {
            let Value::Array(pair) = edit else {
                return self.err(node, "unsupported diagnostics hash");
            };
            let name = self.diagnostic_name(node, &pair[0])?;
            let level = self.level_of(node, &pair[1])?;
            if name != REMOVED_DIAGNOSTIC && !config.set(&name, level) {
                return self.err(node, format!("unknown diagnostic {name}"));
            }
        }
        Ok(())
    }

    fn call(&mut self, node: &Node<'_>, call: &ruby_prism::CallNode<'_>) -> R<Value> {
        let name = text(call.name().as_slice());
        let receiver = match call.receiver() {
            Some(r) => Some(self.expr(&r)?),
            None => None,
        };
        // `x&.m` is nil on a nil receiver, without evaluating the arguments.
        if call.is_safe_navigation() && matches!(receiver, Some(Value::Nil)) {
            return Ok(Value::Nil);
        }
        let block = call.block().and_then(|b| b.as_block_node());

        match (receiver, name.as_str()) {
            (None, "target") => {
                let (args, _) = self.args(call)?;
                let tname = match args.first() {
                    Some(Value::Sym(s)) | Some(Value::Str(s)) => s.clone(),
                    _ => return self.err(node, "target needs a name"),
                };
                if self.current.is_some() {
                    return self.err(node, "a target inside a target");
                }
                self.current = Some(Target::new(tname));
                self.current_library = LibraryDsl::default();
                if let Some(b) = block {
                    self.statements(b.body())?;
                }
                let mut target = self.current.take().unwrap();
                for (mut group, config) in std::mem::take(&mut self.groups) {
                    group.ruby_config = config.unwrap_or_else(|| target.ruby_config.clone());
                    target.groups.push(group);
                }
                let library = std::mem::take(&mut self.current_library);
                if library.configured {
                    target.options = Some(library.options(&self.base_dir));
                }
                self.targets.push(target);
                Ok(Value::Nil)
            }
            (None, method @ ("library" | "repo_path")) => {
                let (args, _) = self.args(call)?;
                let values = self.strings(node, args)?;
                let library = self.library_dsl();
                library.configured = true;
                if method == "library" {
                    library.libraries.extend(values);
                } else {
                    library
                        .repo_paths
                        .extend(values.into_iter().map(PathBuf::from));
                }
                Ok(Value::Nil)
            }
            (None, "stdlib_path") => {
                // Steep's `stdlib_path` does not mark the options configured: a target that
                // only sets it still uses the project's options.
                let (_, keywords) = self.args(call)?;
                let mut core = None;
                let mut stdlib = None;
                for (k, v) in keywords {
                    let path = self.strings(node, vec![v])?.pop();
                    match k.as_str() {
                        "core_root" => core = path,
                        "stdlib_root" => stdlib = path,
                        _ => return self.err(node, format!("unknown keyword {k}:")),
                    }
                }
                let (Some(core), Some(stdlib)) = (core, stdlib) else {
                    return self.err(node, "stdlib_path needs core_root: and stdlib_root:");
                };
                let library = self.library_dsl();
                library.core_root = Some(PathBuf::from(core));
                library.stdlib_root = Some(PathBuf::from(stdlib));
                Ok(Value::Nil)
            }
            (None, "collection_config") => {
                let (args, _) = self.args(call)?;
                let Some(path) = self.strings(node, args)?.pop() else {
                    return self.err(node, "collection_config needs a path");
                };
                let absolute = clean(&self.base_dir.join(path));
                let library = self.library_dsl();
                library.configured = true;
                library.collection_config_path = Some(Some(absolute));
                Ok(Value::Nil)
            }
            (None, "disable_collection") => {
                let library = self.library_dsl();
                library.configured = true;
                library.collection_config_path = Some(None);
                Ok(Value::Nil)
            }
            (None, "group") => {
                let (args, _) = self.args(call)?;
                let gname = match args.first() {
                    Some(Value::Sym(s)) | Some(Value::Str(s)) => s.clone(),
                    _ => return self.err(node, "group needs a name"),
                };
                if self.current.is_none() || self.current_group.is_some() {
                    return self.err(node, "`group` outside a target");
                }
                let group = Group {
                    name: gname,
                    sources: Vec::new(),
                    ignored_sources: Vec::new(),
                    signatures: Vec::new(),
                    ignored_signatures: Vec::new(),
                    ruby_config: RubyConfig::empty(),
                };
                self.current_group = Some((group, None));
                if let Some(b) = block {
                    self.statements(b.body())?;
                }
                let group = self.current_group.take().unwrap();
                self.groups.push(group);
                Ok(Value::Nil)
            }
            (None, method @ ("check" | "ignore" | "signature" | "ignore_signature")) => {
                let (args, keywords) = self.args(call)?;
                if keywords
                    .iter()
                    .any(|(k, v)| k == "inline" && !matches!(v, Value::Bool(false)))
                {
                    return self.err(node, "scarp does not read inline RBS yet");
                }
                let values = self.strings(node, args)?;
                let lists = match (self.current_group.as_mut(), self.current.as_mut()) {
                    (Some((g, _)), _) => (
                        &mut g.sources,
                        &mut g.ignored_sources,
                        &mut g.signatures,
                        &mut g.ignored_signatures,
                    ),
                    (None, Some(t)) => (
                        &mut t.sources,
                        &mut t.ignored_sources,
                        &mut t.signatures,
                        &mut t.ignored_signatures,
                    ),
                    (None, None) => return self.err(node, format!("`{method}` outside a target")),
                };
                let list = match method {
                    "check" => lists.0,
                    "ignore" => lists.1,
                    "signature" => lists.2,
                    _ => lists.3,
                };
                list.extend(values);
                Ok(Value::Nil)
            }
            (None, method @ ("unreferenced!" | "implicitly_returns_nil!")) => {
                let (args, _) = self.args(call)?;
                let value = match args.first() {
                    None => true,
                    Some(Value::Bool(b)) => *b,
                    Some(Value::Nil) => false,
                    Some(_) => true,
                };
                let Some(t) = self.current.as_mut() else {
                    return self.err(node, format!("`{method}` outside a target"));
                };
                if method == "unreferenced!" {
                    t.unreferenced = value;
                } else {
                    t.implicitly_returns_nil = value;
                }
                Ok(Value::Nil)
            }
            (None, "configure_code_diagnostics") if self.current_group.is_some() => {
                // `GroupDSL#configure_code_diagnostics`: with a block, the group's hash (the
                // given one or a copy of the target's when it has none yet) is yielded; without
                // one, the given hash, or none, becomes the group's.
                let (args, _) = self.args(call)?;
                let given = match args.into_iter().next() {
                    None => None,
                    Some(Value::Config(preset)) => Some(preset),
                    Some(Value::Array(edits)) => {
                        let mut config = RubyConfig::empty();
                        self.apply_config_edits(node, &mut config, edits)?;
                        Some(config)
                    }
                    Some(_) => return self.err(node, "unsupported diagnostics configuration"),
                };
                let Some(b) = block else {
                    self.current_group.as_mut().unwrap().1 = given;
                    return Ok(Value::Nil);
                };
                let existing = self.current_group.as_ref().unwrap().1.clone();
                let mut config = match existing {
                    Some(mut config) => {
                        if let Some(given) = given {
                            config.merge(&given);
                        }
                        config
                    }
                    None => {
                        given.unwrap_or_else(|| self.current.as_ref().unwrap().ruby_config.clone())
                    }
                };
                config = self.yield_config(&b, config, node)?;
                self.current_group.as_mut().unwrap().1 = Some(config);
                Ok(Value::Nil)
            }
            (None, "configure_code_diagnostics") => {
                let (args, _) = self.args(call)?;
                let Some(mut config) = self.current.as_ref().map(|t| t.ruby_config.clone()) else {
                    return self.err(node, "`configure_code_diagnostics` outside a target");
                };
                match args.into_iter().next() {
                    None => {}
                    // A preset replaces every entry: `merge!` of a complete hash.
                    Some(Value::Config(preset)) => config.merge(&preset),
                    Some(Value::Array(edits)) => {
                        self.apply_config_edits(node, &mut config, edits)?
                    }
                    Some(_) => return self.err(node, "unsupported diagnostics configuration"),
                }
                if let Some(b) = block {
                    config = self.yield_config(&b, config, node)?;
                }
                self.current.as_mut().unwrap().ruby_config = config;
                Ok(Value::Nil)
            }
            (Some(Value::Config(mut config)), "[]=") => {
                let (args, _) = self.args(call)?;
                if args.len() != 2 {
                    return self.err(node, "expected hash[diagnostic] = severity");
                }
                let name = self.diagnostic_name(node, &args[0])?;
                let level = self.level_of(node, &args[1])?;
                if name != REMOVED_DIAGNOSTIC && !config.set(&name, level) {
                    return self.err(node, format!("unknown diagnostic {name}"));
                }
                // The receiver is the block's hash parameter; write the edit back to it.
                if let Some(param) = self.config_param.clone() {
                    self.locals.insert(param, Value::Config(config));
                }
                Ok(Value::Nil)
            }
            (Some(Value::Const(path)), preset) if path.last().is_some_and(|l| l == "Ruby") => {
                match RubyConfig::preset(preset) {
                    Some(c) => Ok(Value::Config(c)),
                    None => self.err(node, format!("unknown preset Ruby.{preset}")),
                }
            }
            (Some(Value::Const(path)), "glob") if path == ["Pathname"] => {
                let (args, _) = self.args(call)?;
                let patterns = self.strings(node, args)?;
                let mut out = Vec::new();
                for p in patterns {
                    out.extend(glob::glob(&self.base_dir, &p).into_iter().map(Value::Path));
                }
                Ok(Value::Array(out))
            }
            (Some(Value::Array(items)), "each") => {
                let Some(b) = block else {
                    return self.err(node, "`each` without a block");
                };
                let param = self.block_param(&b)?;
                for item in items.iter() {
                    self.locals.insert(param.clone(), item.clone());
                    self.statements(b.body())?;
                }
                Ok(Value::Array(items))
            }
            (Some(Value::Path(p)), "basename") => {
                let (args, _) = self.args(call)?;
                let mut name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Some(Value::Str(suffix)) = args.first() {
                    if let Some(stripped) = name.strip_suffix(suffix.as_str()) {
                        if !stripped.is_empty() {
                            name = stripped.to_string();
                        }
                    }
                }
                Ok(Value::Path(PathBuf::from(name)))
            }
            (Some(Value::Path(p)), "to_s") => Ok(Value::Str(p.to_string_lossy().into_owned())),
            (Some(Value::Str(s)), "to_s" | "to_str") => Ok(Value::Str(s)),
            (Some(Value::Str(s)) | Some(Value::Sym(s)), "to_sym") => Ok(Value::Sym(s)),
            (receiver, other) => self.ruby_call(node, call, receiver, other),
        }
    }

    /// The library options a DSL call inside the current block edits.
    fn library_dsl(&mut self) -> &mut LibraryDsl {
        if self.current.is_some() {
            &mut self.current_library
        } else {
            &mut self.global_library
        }
    }

    /// The plain Ruby a Steepfile uses around the DSL.
    fn ruby_call(
        &mut self,
        node: &Node<'_>,
        call: &ruby_prism::CallNode<'_>,
        receiver: Option<Value>,
        name: &str,
    ) -> R<Value> {
        let block = call.block().and_then(|b| b.as_block_node());
        match (receiver, name) {
            // Steep has the `steep` gem and its dependencies loaded already.
            (None, "require" | "require_relative") => Ok(Value::Bool(true)),
            // `caller` tells the main process from a worker process; scarp has no workers,
            // and the Steepfile is evaluated at the top of its stack.
            (None, "caller") => Ok(Value::Array(vec![])),
            (None, "Pathname") => {
                let (args, _) = self.args(call)?;
                match self.strings(node, args)?.as_slice() {
                    [p] => Ok(Value::Path(PathBuf::from(p))),
                    _ => self.err(node, "Pathname needs one path"),
                }
            }
            (Some(Value::Const(path)), "pwd") if path == ["Pathname"] => {
                let cwd = std::env::current_dir().map_err(|e| SteepfileError {
                    line: self.line_of(node),
                    message: e.to_string(),
                })?;
                Ok(Value::Path(cwd))
            }
            (Some(Value::Const(path)), "mkpath" | "mkdir_p") if path == ["FileUtils"] => {
                let (args, _) = self.args(call)?;
                for p in self.strings(node, args)? {
                    std::fs::create_dir_all(&p).map_err(|e| SteepfileError {
                        line: self.line_of(node),
                        message: format!("cannot make {p}: {e}"),
                    })?;
                }
                Ok(Value::Nil)
            }
            (Some(Value::Const(path)), "build") if path == ["Bundler", "Definition"] => {
                let (args, _) = self.args(call)?;
                let gemfile = match args.first() {
                    Some(Value::Path(p)) => p.clone(),
                    Some(Value::Str(s)) => PathBuf::from(s),
                    _ => return self.err(node, "Bundler::Definition.build needs a Gemfile"),
                };
                let lockfile = match args.get(1) {
                    Some(Value::Path(p)) => p.clone(),
                    Some(Value::Str(s)) => PathBuf::from(s),
                    _ => PathBuf::from(format!("{}.lock", gemfile.display())),
                };
                // The lockfile's DEPENDENCIES are the Gemfile's dependencies once it is locked,
                // and its sections give each one's source; scarp does not evaluate a Gemfile.
                let text = std::fs::read_to_string(&lockfile).map_err(|e| SteepfileError {
                    line: self.line_of(node),
                    message: format!("cannot read {}: {e}", lockfile.display()),
                })?;
                let dir = gemfile.parent().map(Path::to_path_buf).unwrap_or_default();
                Ok(Value::Definition(Lockfile::parse(&text, dir)))
            }
            (Some(Value::Definition(lock)), "dependencies") => Ok(Value::Array(
                lock.dependencies
                    .iter()
                    .map(|n| Value::Dependency(n.clone(), lock.source_of(n).cloned()))
                    .collect(),
            )),
            (Some(Value::Dependency(name, _)), "name") => Ok(Value::Str(name)),
            (Some(Value::Dependency(_, source)), "source") => {
                Ok(source.map(Value::Source).unwrap_or(Value::Nil))
            }
            (Some(Value::Source(LockedSource::Path(p))), "path") => Ok(Value::Path(p)),
            (Some(v), "is_a?" | "kind_of?") => {
                let (args, _) = self.args(call)?;
                let class = match args.first() {
                    Some(Value::Const(path)) => path.join("::"),
                    _ => return self.err(node, "is_a? needs a class"),
                };
                let is = matches!(
                    (&v, class.as_str()),
                    (
                        Value::Source(LockedSource::Path(_)),
                        "Bundler::Source::Path"
                    ) | (
                        Value::Source(LockedSource::Git { .. }),
                        "Bundler::Source::Git"
                    ) | (
                        Value::Source(LockedSource::Rubygems),
                        "Bundler::Source::Rubygems"
                    ) | (Value::Nil, "NilClass")
                        | (Value::Str(_), "String")
                        | (Value::Sym(_), "Symbol")
                        | (Value::Path(_), "Pathname")
                        | (Value::Array(_), "Array")
                );
                Ok(Value::Bool(is))
            }
            (Some(v), "nil?") => Ok(Value::Bool(matches!(v, Value::Nil))),
            (Some(v), "!") => Ok(Value::Bool(!truthy(&v))),
            (Some(a), op @ ("==" | "!=")) => {
                let (args, _) = self.args(call)?;
                let Some(b) = args.first() else {
                    return self.err(node, format!("`{op}` needs an operand"));
                };
                let equal = match (&a, b) {
                    (Value::Str(x), Value::Str(y)) | (Value::Sym(x), Value::Sym(y)) => x == y,
                    (Value::Path(x), Value::Path(y)) => x == y,
                    (Value::Nil, Value::Nil) => true,
                    (Value::Bool(x), Value::Bool(y)) => x == y,
                    (Value::Str(_) | Value::Sym(_) | Value::Nil | Value::Bool(_), _) => false,
                    _ => {
                        return self.err(node, format!("scarp does not compare these with `{op}`"));
                    }
                };
                Ok(Value::Bool(equal == (op == "==")))
            }
            (
                Some(Value::Array(items)),
                method @ ("none?" | "any?" | "all?" | "find" | "detect"),
            ) => {
                let Some(b) = block else {
                    return self.err(node, format!("`{method}` without a block"));
                };
                let param = self.block_param(&b)?;
                for item in items {
                    self.locals.insert(param.clone(), item.clone());
                    let hit = truthy(&self.statements(b.body())?);
                    match (method, hit) {
                        ("none?", true) => return Ok(Value::Bool(false)),
                        ("any?", true) => return Ok(Value::Bool(true)),
                        ("all?", false) => return Ok(Value::Bool(false)),
                        ("find" | "detect", true) => return Ok(item),
                        _ => {}
                    }
                }
                Ok(match method {
                    "none?" | "all?" => Value::Bool(true),
                    "any?" => Value::Bool(false),
                    _ => Value::Nil,
                })
            }
            (Some(Value::Array(items)), "empty?") => Ok(Value::Bool(items.is_empty())),
            (Some(Value::Path(p)), "+" | "join") => {
                let (args, _) = self.args(call)?;
                let mut out = p;
                for part in self.strings(node, args)? {
                    out = out.join(part);
                }
                Ok(Value::Path(out))
            }
            (Some(Value::Path(p)), "exist?") => {
                Ok(Value::Bool(std::fs::symlink_metadata(&p).is_ok()))
            }
            (Some(Value::Path(p)), "directory?") => Ok(Value::Bool(p.is_dir())),
            (Some(Value::Path(p)), "file?") => Ok(Value::Bool(p.is_file())),
            (Some(Value::Path(p)), "delete" | "unlink") => {
                let meta = std::fs::symlink_metadata(&p);
                let result = match meta {
                    Ok(m) if m.is_dir() => std::fs::remove_dir(&p),
                    _ => std::fs::remove_file(&p),
                };
                result.map_err(|e| SteepfileError {
                    line: self.line_of(node),
                    message: format!("cannot delete {}: {e}", p.display()),
                })?;
                Ok(Value::Nil)
            }
            (Some(Value::Path(p)), "make_symlink") => {
                let (args, _) = self.args(call)?;
                let Some(to) = self.strings(node, args)?.pop() else {
                    return self.err(node, "make_symlink needs a path");
                };
                symlink(&to, &p).map_err(|e| SteepfileError {
                    line: self.line_of(node),
                    message: format!("cannot link {}: {e}", p.display()),
                })?;
                Ok(Value::Nil)
            }
            (_, other) => self.err(
                node,
                format!("scarp does not read `{other}` in a Steepfile yet"),
            ),
        }
    }

    /// Runs a `configure_code_diagnostics` block with `config` as its parameter, and gives
    /// the hash back with the block's edits.
    fn yield_config(
        &mut self,
        b: &ruby_prism::BlockNode<'_>,
        config: RubyConfig,
        node: &Node<'_>,
    ) -> R<RubyConfig> {
        let param = self.block_param(b)?;
        let saved = self.locals.insert(param.clone(), Value::Config(config));
        let saved_param = self.config_param.replace(param.clone());
        self.statements(b.body())?;
        self.config_param = saved_param;
        let config = match self.locals.remove(&param) {
            Some(Value::Config(c)) => c,
            _ => return self.err(node, "the diagnostics hash was replaced"),
        };
        if let Some(v) = saved {
            self.locals.insert(param, v);
        }
        Ok(config)
    }

    fn block_param(&self, block: &ruby_prism::BlockNode<'_>) -> R<String> {
        let as_node = block.as_node();
        let param = block
            .parameters()
            .and_then(|p| p.as_block_parameters_node())
            .and_then(|p| p.parameters())
            .and_then(|p| p.requireds().first())
            .and_then(|r| {
                r.as_required_parameter_node()
                    .map(|r| text(r.name().as_slice()))
            });
        match param {
            Some(p) => Ok(p),
            None => self.err(&as_node, "expected a block with one parameter"),
        }
    }
}

/// Ruby's truthiness: everything but `nil` and `false`.
fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

#[cfg(unix)]
fn symlink(to: &str, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, link)
}

#[cfg(not(unix))]
fn symlink(_to: &str, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other(
        "symbolic links are not supported here",
    ))
}

/// Reads the Steepfile at `path`.
pub fn load(path: &Path) -> Result<Steepfile, SteepfileError> {
    let src = std::fs::read(path).map_err(|e| SteepfileError {
        line: 0,
        message: e.to_string(),
    })?;
    // `Path::new("Steepfile").parent()` is the empty path, which globs nothing; Steep's
    // `Pathname("Steepfile").parent` is `.`.
    let base_dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let steepfile = parse(&src, base_dir)?;
    for (line, message) in &steepfile.warnings {
        eprintln!("{}:{line}: warning: {message}", path.display());
    }
    Ok(steepfile)
}

pub fn parse(src: &[u8], base_dir: PathBuf) -> Result<Steepfile, SteepfileError> {
    let result = ruby_prism::parse(src);
    if let Some(e) = result.errors().next() {
        let at = e.location().start() as usize;
        let line = src[..at].iter().filter(|&&b| b == b'\n').count() + 1;
        return Err(SteepfileError {
            line,
            message: text(e.message()),
        });
    }
    let program = result.node();
    let program = program.as_program_node().expect("a program");
    let mut eval = Eval {
        src,
        base_dir: base_dir.clone(),
        locals: HashMap::default(),
        targets: Vec::new(),
        current: None,
        current_group: None,
        groups: Vec::new(),
        config_param: None,
        global_library: LibraryDsl::default(),
        current_library: LibraryDsl::default(),
        warnings: Vec::new(),
    };
    for stmt in &program.statements().body() {
        eval.expr(&stmt)?;
    }
    Ok(Steepfile {
        base_dir,
        targets: eval.targets,
        global_options: eval.global_library.options(&eval.base_dir),
        warnings: eval.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Steep::Diagnostic::Ruby.const_missing` warns at each place that names the diagnostic,
    /// and the level set there does nothing.
    #[test]
    fn warns_of_the_removed_diagnostic() {
        let src = br#"
D = Steep::Diagnostic
target :test do
  configure_code_diagnostics(D::Ruby.strict) do |hash|
    hash[D::Ruby::ImplicitBreakValueMismatch] = :hint
    hash[D::Ruby::NoMethod] = :hint
  end
end
"#;
        let sf = parse(src, PathBuf::from(".")).unwrap();
        let lines: Vec<usize> = sf.warnings.iter().map(|(line, _)| *line).collect();
        assert_eq!(lines, [5]);
        assert!(
            sf.warnings[0]
                .1
                .contains("`Steep::Diagnostic::Ruby::BreakTypeMismatch`")
        );
        let unknown = br#"configure_code_diagnostics(D::Ruby::Nothing => :hint)"#;
        let src = [b"D = Steep::Diagnostic\n".as_slice(), unknown].concat();
        assert!(parse(&src, PathBuf::from(".")).is_err());
    }

    #[test]
    fn reads_a_smoke_steepfile() {
        let src = br#"
D = Steep::Diagnostic
target :test do
  check "*.rb"
  signature "*.rbs"
  library "tsort"
  implicitly_returns_nil! true
  configure_code_diagnostics(D::Ruby.all_error)
  configure_code_diagnostics do |hash|
    hash[D::Ruby::NoMethod] = :hint
    hash[D::Ruby::FallbackAny] = nil
  end
end
"#;
        let sf = parse(src, PathBuf::from(".")).unwrap();
        let t = &sf.targets[0];
        assert_eq!(t.name, "test");
        assert_eq!(t.sources, vec!["*.rb"]);
        assert_eq!(sf.options_of(t).libraries, vec!["tsort"]);
        assert!(t.implicitly_returns_nil);
        assert_eq!(t.ruby_config.level("NoMethod"), Some(Level::Hint));
        assert_eq!(t.ruby_config.level("FallbackAny"), None);
        assert_eq!(t.ruby_config.level("UnsupportedSyntax"), Some(Level::Error));
    }

    #[test]
    fn falls_back_to_the_project_library_options() {
        let src = br#"
library "pathname"
repo_path "vendor/rbs"
target :lib do
  check "lib"
end
target :app do
  stdlib_path core_root: "core", stdlib_root: "stdlib"
end
target :test do
  collection_config "../rbs_collection.steep.yaml"
  library "rbs"
end
"#;
        let sf = parse(src, PathBuf::from("/p/q")).unwrap();
        let (lib, app, test) = (&sf.targets[0], &sf.targets[1], &sf.targets[2]);
        assert_eq!(lib.options, None);
        assert_eq!(sf.options_of(lib).libraries, vec!["pathname"]);
        assert_eq!(
            sf.options_of(lib).repo_paths,
            vec![PathBuf::from("vendor/rbs")]
        );
        // `stdlib_path` alone does not make the target's options its own.
        assert_eq!(app.options, None);
        let own = sf.options_of(test);
        assert_eq!(own.libraries, vec!["rbs"]);
        assert_eq!(
            own.collection_config_path,
            Some(PathBuf::from("/p/rbs_collection.steep.yaml"))
        );
    }

    #[test]
    fn reads_a_steepfile_that_reads_its_bundle() {
        let dir = std::env::temp_dir().join(format!("scarp-steepfile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("Gemfile.lock");
        std::fs::write(
            &lock,
            "PATH\n  remote: ../rbs\n  specs:\n    rbs (4.2.0)\n\nDEPENDENCIES\n  rbs!\n",
        )
        .unwrap();
        let src = format!(
            r#"
require "fileutils"
D = Steep::Diagnostic
definition = Bundler::Definition.build(Pathname("{gemfile}"), Pathname("{lock}"), nil)
rbs_dep = definition.dependencies.find {{|dep| dep.name == "rbs" }}
missing = definition.dependencies.find {{|dep| dep.name == "steep" }}
target :app do
  if caller.none? {{|c| c =~ /worker/ }}
    check "main"
  end
  if (source = rbs_dep&.source).is_a?(Bundler::Source::Path)
    signature source.path.to_s
  else
    library "rbs"
  end
  unless missing&.source
    check "no-steep"
  end
  configure_code_diagnostics(D::Ruby.strict) do |hash|
  end
end
"#,
            gemfile = dir.join("Gemfile").display(),
            lock = lock.display()
        );
        let sf = parse(src.as_bytes(), PathBuf::from(".")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let t = &sf.targets[0];
        assert_eq!(t.sources, vec!["main", "no-steep"]);
        assert_eq!(t.signatures, vec!["../rbs"]);
        assert_eq!(t.options, None);
    }

    #[test]
    fn reads_groups_of_a_target() {
        let src = br#"
target :app do
  check "lib"
  group :core do
    check "lib/core"
    ignore "lib/core/gen"
    signature "sig/core"
  end
end
"#;
        let sf = parse(src, PathBuf::from(".")).unwrap();
        let t = &sf.targets[0];
        assert_eq!(t.groups.len(), 1);
        let g = &t.groups[0];
        assert_eq!(g.name, "core");
        assert_eq!(g.sources, vec!["lib/core"]);
        assert_eq!(g.ignored_sources, vec!["lib/core/gen"]);
        assert_eq!(g.signatures, vec!["sig/core"]);
        assert_eq!(t.sources, vec!["lib"]);
        assert_eq!(g.ruby_config, t.ruby_config);
        assert!(t.owns_source("lib/core/a.rb"));
        assert!(t.owns_signature("sig/core/a.rbs"));
        assert!(!t.owns_signature("sig/other.rbs"));
    }
}
