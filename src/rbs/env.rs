//! `RBS::Environment` of the rbs gem 4.3.0: the declarations of every loaded
//! signature file, by kind and name, with the merged class and module
//! entries, the name normalization through class aliases, and
//! `resolve_type_names`, which writes every type name absolute.
//!
//! It reads files only through `Loader`; it knows nothing of ancestors or
//! methods, which `ancestors` and `definition` build on top of it.

use crate::hashed::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use super::ast::*;
use super::errors::{Location, RbsError};
use super::resolver::TypeNameResolver;
use super::subst::Subst;
use super::types::{self, Namespace};
use crate::source::LineIndex;

pub type FileId = usize;

/// One loaded signature file.
pub struct SourceFile {
    pub path: PathBuf,
    pub text: String,
    index: OnceLock<LineIndex>,
}

impl SourceFile {
    pub fn new(path: PathBuf, text: String) -> SourceFile {
        SourceFile {
            path,
            text,
            index: OnceLock::new(),
        }
    }

    pub fn line_index(&self) -> &LineIndex {
        self.index.get_or_init(|| LineIndex::new(&self.text))
    }
}

/// A file's directives and declarations, as written or as resolved.
pub struct Source {
    pub file: FileId,
    pub uses: Vec<Vec<UseClause>>,
    pub decls: Vec<Arc<Decl>>,
    /// `false` when the file says `# resolve-type-names: false`.
    pub resolve_type_names: bool,
}

/// The gem's `Resolver::context`: `[outer, inner]`, where `inner` is a
/// module name or `false` (a module the context cannot name).
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct ContextNode {
    pub outer: Context,
    pub inner: Option<TypeName>,
}

pub type Context = Option<Arc<ContextNode>>;

pub fn context_push(outer: &Context, inner: Option<TypeName>) -> Context {
    Some(Arc::new(ContextNode {
        outer: outer.clone(),
        inner,
    }))
}

/// A class or module declaration with its nested declarations taken out;
/// they are entries of their own.
#[derive(Clone)]
pub struct ContextDecl {
    pub context: Context,
    pub decl: Arc<Decl>,
    pub file: FileId,
}

impl ContextDecl {
    pub fn location(&self) -> Location {
        decl_loc(&self.decl)
    }
}

/// `ClassEntry` and `ModuleEntry`: every declaration of one class or module.
#[derive(Clone)]
pub struct ClassEntry {
    pub name: TypeName,
    pub is_class: bool,
    pub decls: Vec<ContextDecl>,
    validated: OnceLock<Result<(), Box<RbsError>>>,
}

impl ClassEntry {
    fn new(name: TypeName, is_class: bool) -> ClassEntry {
        ClassEntry {
            name,
            is_class,
            decls: Vec::new(),
            validated: OnceLock::new(),
        }
    }

    /// The declaration with a superclass, else the first; a module's first.
    pub fn primary_decl(&self) -> &ContextDecl {
        if self.is_class
            && let Some(d) = self.decls.iter().find(|d| decl_super(&d.decl).is_some())
        {
            return d;
        }
        self.decls.first().expect("an entry has a declaration")
    }

    /// `validate_type_params`: every declaration takes the parameters of the
    /// first, up to their names. The answer is kept: an entry does not
    /// change once the environment is built.
    pub fn validate_type_params(&self) -> Result<(), Box<RbsError>> {
        self.validated
            .get_or_init(|| {
                let Some((first, rest)) = self.decls.split_first() else {
                    return Ok(());
                };
                let first_params = decl_type_params(&first.decl);
                let first_names: Vec<String> =
                    first_params.iter().map(|p| p.name.clone()).collect();
                for other in rest {
                    let other_params = decl_type_params(&other.decl);
                    if !(first_names.len() == other_params.len()
                        && types::type_params_eq(
                            first_params,
                            &types::rename_type_params(other_params, &first_names),
                        ))
                    {
                        return Err(RbsError::GenericParameterMismatch {
                            name: self.name.clone(),
                            location: other.location(),
                        }
                        .into());
                    }
                }
                Ok(())
            })
            .clone()
    }

    pub fn type_params(&self) -> Result<&[TypeParam], Box<RbsError>> {
        self.validate_type_params()?;
        Ok(decl_type_params(&self.primary_decl().decl))
    }

    /// `align_params`: renames a declaration's parameters to the entry's.
    pub fn align_params(&self, decl: &Decl) -> Result<Option<Subst>, Box<RbsError>> {
        let entry_params = self.type_params()?;
        let names: Vec<String> = decl_type_params(decl)
            .iter()
            .map(|p| p.name.clone())
            .collect();
        if names
            .iter()
            .map(String::as_str)
            .eq(entry_params.iter().map(|p| p.name.as_str()))
        {
            return Ok(None);
        }
        let to: Vec<Type> = entry_params
            .iter()
            .map(|p| Type {
                kind: TypeKind::Variable(p.name.clone()),
                loc: p.loc,
            })
            .collect();
        Ok(Some(Subst::build(&names, &to)))
    }

    /// `ModuleEntry#self_types`: of every declaration, aligned, without duplicates.
    pub fn self_types(&self) -> Result<Vec<(ModuleSelf, FileId)>, Box<RbsError>> {
        let mut out: Vec<(ModuleSelf, FileId)> = Vec::new();
        for d in &self.decls {
            let Decl::Module { self_types, .. } = d.decl.as_ref() else {
                continue;
            };
            let subst = self.align_params(&d.decl)?;
            for st in self_types {
                let st = match &subst {
                    Some(s) if !self_types.is_empty() => ModuleSelf {
                        name: st.name.clone(),
                        args: st.args.iter().map(|t| types::sub(t, s)).collect(),
                        singleton: st.singleton,
                        loc: st.loc,
                    },
                    _ => st.clone(),
                };
                // `uniq` compares name and args, not the location.
                if !out.iter().any(|(o, _)| {
                    o.singleton == st.singleton
                        && o.name == st.name
                        && types::types_eq(&o.args, &st.args)
                }) {
                    out.push((st, d.file));
                }
            }
        }
        Ok(out)
    }
}

/// `SingleEntry`: an interface, type alias, constant, global, or class alias.
#[derive(Clone)]
pub struct SingleEntry {
    pub name: TypeName,
    pub decl: Arc<Decl>,
    pub context: Context,
    pub file: FileId,
}

impl SingleEntry {
    pub fn location(&self) -> Location {
        decl_loc(&self.decl)
    }

    pub fn is_module_alias(&self) -> bool {
        matches!(self.decl.as_ref(), Decl::ModuleAlias { .. })
    }
}

/// A map that iterates in insertion order, as Ruby's `Hash` does.
#[derive(Clone)]
pub struct OrderedMap<K, V> {
    index: HashMap<K, usize>,
    entries: Vec<(K, V)>,
}

impl<K: std::hash::Hash + Eq + Clone, V> Default for OrderedMap<K, V> {
    fn default() -> Self {
        OrderedMap {
            index: HashMap::default(),
            entries: Vec::new(),
        }
    }
}

impl<K: std::hash::Hash + Eq + Clone, V> OrderedMap<K, V> {
    pub fn get(&self, k: &K) -> Option<&V> {
        self.index.get(k).map(|&i| &self.entries[i].1)
    }

    /// `get` by a borrowed key, such as a `&str` for a `String` key.
    pub fn get_by<Q>(&self, k: &Q) -> Option<&V>
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        self.index.get(k).map(|&i| &self.entries[i].1)
    }

    /// The position of a key in insertion order.
    pub fn position<Q>(&self, k: &Q) -> Option<usize>
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        self.index.get(k).copied()
    }

    /// The entry at a position in insertion order.
    pub fn get_index(&self, i: usize) -> Option<(&K, &V)> {
        self.entries.get(i).map(|(k, v)| (k, v))
    }

    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        self.index.get(k).map(|&i| &mut self.entries[i].1)
    }

    /// `contains_key` by a borrowed key.
    pub fn contains_key_by<Q>(&self, k: &Q) -> bool
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        self.index.contains_key(k)
    }

    pub fn contains_key(&self, k: &K) -> bool {
        self.index.contains_key(k)
    }

    pub fn insert(&mut self, k: K, v: V) {
        match self.index.get(&k) {
            Some(&i) => self.entries[i].1 = v,
            None => {
                self.index.insert(k.clone(), self.entries.len());
                self.entries.push((k, v));
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.entries.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// What `constant_entry` finds under a name.
pub enum ConstantLookup<'a> {
    Class(&'a ClassEntry),
    ClassAlias(&'a SingleEntry),
    Constant(&'a SingleEntry),
}

#[derive(Default)]
pub struct Environment {
    pub files: Vec<Arc<SourceFile>>,
    pub sources: Vec<Arc<Source>>,
    pub class_decls: OrderedMap<TypeName, ClassEntry>,
    pub interface_decls: OrderedMap<TypeName, SingleEntry>,
    pub type_alias_decls: OrderedMap<TypeName, SingleEntry>,
    pub constant_decls: OrderedMap<TypeName, SingleEntry>,
    pub global_decls: OrderedMap<String, SingleEntry>,
    pub class_alias_decls: OrderedMap<TypeName, SingleEntry>,
    /// The names of class aliases whose old name did not resolve, which take a resolver of
    /// the whole environment to explain. Behind a lock: worker threads share an environment.
    normalize_module_name_cache: Mutex<HashMap<TypeName, Option<TypeName>>>,
    /// What the names of a library environment depend on that it does not declare: each name
    /// its resolution tested and did not find, and each namespace a wildcard `use` read, as
    /// sorted hashes (`resolve_library`). A clash of two hashes costs a second resolution and
    /// changes no answer.
    pub(super) open_names: Arc<Vec<u64>>,
}

// The worker threads of `scarp check` share one environment per target.
const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<Environment>()
};

impl Clone for Environment {
    /// A copy shares the declarations and starts with nothing cached.
    fn clone(&self) -> Environment {
        Environment {
            files: self.files.clone(),
            sources: self.sources.clone(),
            class_decls: self.class_decls.clone(),
            interface_decls: self.interface_decls.clone(),
            type_alias_decls: self.type_alias_decls.clone(),
            constant_decls: self.constant_decls.clone(),
            global_decls: self.global_decls.clone(),
            class_alias_decls: self.class_alias_decls.clone(),
            normalize_module_name_cache: Mutex::default(),
            open_names: self.open_names.clone(),
        }
    }
}

// ---- declaration accessors ------------------------------------------------

pub fn decl_loc(d: &Decl) -> Loc {
    match d {
        Decl::Class { loc, .. }
        | Decl::Module { loc, .. }
        | Decl::Interface { loc, .. }
        | Decl::TypeAlias { loc, .. }
        | Decl::Constant { loc, .. }
        | Decl::Global { loc, .. }
        | Decl::ClassAlias { loc, .. }
        | Decl::ModuleAlias { loc, .. } => *loc,
    }
}

pub fn decl_type_params(d: &Decl) -> &[TypeParam] {
    match d {
        Decl::Class { type_params, .. }
        | Decl::Module { type_params, .. }
        | Decl::Interface { type_params, .. }
        | Decl::TypeAlias { type_params, .. } => type_params,
        _ => &[],
    }
}

pub fn decl_super(d: &Decl) -> Option<&Super> {
    match d {
        Decl::Class { super_class, .. } => super_class.as_ref(),
        _ => None,
    }
}

pub fn decl_members(d: &Decl) -> &[Member] {
    match d {
        Decl::Class { members, .. }
        | Decl::Module { members, .. }
        | Decl::Interface { members, .. } => members,
        _ => &[],
    }
}

pub fn member_loc(m: &Member) -> Loc {
    match m {
        Member::MethodDefinition { loc, .. }
        | Member::InstanceVariable { loc, .. }
        | Member::ClassInstanceVariable { loc, .. }
        | Member::ClassVariable { loc, .. }
        | Member::Mixin { loc, .. }
        | Member::Attribute { loc, .. }
        | Member::Alias { loc, .. }
        | Member::Public(loc)
        | Member::Private(loc) => *loc,
        Member::Decl(d) => decl_loc(d),
    }
}

fn nested_decls(d: &Decl) -> impl Iterator<Item = &Arc<Decl>> {
    decl_members(d).iter().filter_map(|m| match m {
        Member::Decl(d) => Some(d),
        _ => None,
    })
}

impl Environment {
    pub fn new() -> Environment {
        Environment::default()
    }

    pub fn file(&self, id: FileId) -> &SourceFile {
        &self.files[id]
    }

    pub fn interface_name(&self, name: &TypeName) -> bool {
        self.interface_decls.contains_key(name)
    }

    pub fn type_alias_name(&self, name: &TypeName) -> bool {
        self.type_alias_decls.contains_key(name)
    }

    pub fn module_name(&self, name: &TypeName) -> bool {
        self.class_decls.contains_key(name) || self.class_alias_decls.contains_key(name)
    }

    pub fn type_name(&self, name: &TypeName) -> bool {
        self.interface_name(name) || self.type_alias_name(name) || self.module_name(name)
    }

    pub fn constant_name(&self, name: &TypeName) -> bool {
        self.constant_decls.contains_key(name) || self.module_name(name)
    }

    pub fn class_decl(&self, name: &TypeName) -> bool {
        self.class_decls.get(name).is_some_and(|e| e.is_class)
    }

    pub fn module_decl(&self, name: &TypeName) -> bool {
        self.class_decls.get(name).is_some_and(|e| !e.is_class)
    }

    pub fn module_alias(&self, name: &TypeName) -> bool {
        self.class_alias_decls
            .get(name)
            .is_some_and(|e| e.is_module_alias())
    }

    pub fn class_alias(&self, name: &TypeName) -> bool {
        self.class_alias_decls
            .get(name)
            .is_some_and(|e| !e.is_module_alias())
    }

    /// `constant_entry`.
    pub fn constant_entry(&self, name: &TypeName, normalized: bool) -> Option<ConstantLookup<'_>> {
        if normalized {
            if let Some(n) = self.normalize_module_name_opt(name) {
                self.class_decls.get(&n).map(ConstantLookup::Class)
            } else {
                let parent = name.parent()?;
                let np = self.normalize_module_name_opt(&parent)?;
                self.constant_decls
                    .get(&np.child(&name.name))
                    .map(ConstantLookup::Constant)
            }
        } else if let Some(e) = self.class_decls.get(name) {
            Some(ConstantLookup::Class(e))
        } else if let Some(e) = self.class_alias_decls.get(name) {
            Some(ConstantLookup::ClassAlias(e))
        } else {
            self.constant_decls.get(name).map(ConstantLookup::Constant)
        }
    }

    /// `module_class_entry(name, normalized: true)`: the class or module
    /// entry a name stands for, through aliases.
    pub fn normalized_module_class_entry(&self, name: &TypeName) -> Option<&ClassEntry> {
        match self.constant_entry(name, true) {
            Some(ConstantLookup::Class(e)) => Some(e),
            _ => None,
        }
    }

    /// `class_entry(name, normalized: true)`.
    pub fn normalized_class_entry(&self, name: &TypeName) -> Option<&ClassEntry> {
        self.normalized_module_class_entry(name)
            .filter(|e| e.is_class)
    }

    /// `module_entry(name, normalized: true)`.
    pub fn normalized_module_entry(&self, name: &TypeName) -> Option<&ClassEntry> {
        self.normalized_module_class_entry(name)
            .filter(|e| !e.is_class)
    }

    /// `normalize_module_name?`; `None` covers both the gem's `nil` and its
    /// `false` (a cyclic alias).
    pub fn normalize_module_name_opt(&self, name: &TypeName) -> Option<TypeName> {
        let name = if name.absolute {
            name.clone()
        } else {
            name.absolute()
        };
        let mut name = name;
        if let Some(alias) = self.class_alias_decls.get(&name) {
            let old = match alias.decl.as_ref() {
                Decl::ClassAlias { old_name, .. } | Decl::ModuleAlias { old_name, .. } => old_name,
                _ => unreachable!(),
            };
            if !old.absolute {
                let cached = self
                    .normalize_module_name_cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&name)
                    .cloned();
                if let Some(r) = cached {
                    return r;
                }
                // A relative old name means its resolution failed; the
                // resolver says why, as the gem asks it.
                let resolver = TypeNameResolver::build(self);
                let r = resolver.resolve_namespace(&name, &None).name();
                self.normalize_module_name_cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(name, r.clone());
                return r;
            }
            name = old.clone();
        }
        self.class_decls.contains_key(&name).then_some(name)
    }

    pub fn normalize_module_name(&self, name: &TypeName) -> TypeName {
        self.normalize_module_name_opt(name)
            .unwrap_or_else(|| name.clone())
    }

    /// `normalize_type_name?`.
    pub fn normalize_type_name_opt(&self, name: &TypeName) -> Option<TypeName> {
        if name.is_class() {
            return self.normalize_module_name_opt(name);
        }
        let type_name = match name.parent() {
            Some(parent) => self.normalize_module_name_opt(&parent)?.child(&name.name),
            None => name.clone(),
        };
        self.type_name(&type_name).then_some(type_name)
    }

    pub fn normalize_type_name(&self, name: &TypeName) -> TypeName {
        self.normalize_type_name_opt(name)
            .unwrap_or_else(|| name.clone())
    }

    /// `normalized_type_name?`.
    pub fn normalized_type_name(&self, name: &TypeName) -> bool {
        match name.kind() {
            types::NameKind::Interface => self.interface_decls.contains_key(name),
            types::NameKind::Class => self.class_decls.contains_key(name),
            types::NameKind::Alias => self.type_alias_decls.contains_key(name),
        }
    }

    // ---- loading --------------------------------------------------------

    /// Adds a file, as `add_source` adds a `Source::RBS`: its declarations
    /// are entered one by one, and the first duplicate stops it, leaving
    /// the ones before it in place.
    /// The environment resolution builds from `files`, given what it resolved of each: the
    /// same `add_source_in` calls, in the same order. `env_cache` reads such sources back.
    pub(crate) fn from_resolved_sources(
        files: Vec<Arc<SourceFile>>,
        sources: Vec<(FileId, Vec<Vec<UseClause>>, Vec<Decl>, bool)>,
    ) -> Result<Environment, Box<RbsError>> {
        let mut env = Environment {
            files,
            ..Environment::default()
        };
        for (file, uses, decls, resolve) in sources {
            env.add_source_in(file, uses, decls, resolve)?;
        }
        Ok(env)
    }

    pub fn add_source(&mut self, file: SourceFile, sig: Signature) -> Result<(), Box<RbsError>> {
        let id = self.files.len();
        self.files.push(Arc::new(file));
        let resolve = sig.resolve_type_names.unwrap_or(true);
        self.add_source_in(id, sig.uses, sig.decls, resolve)
    }

    fn add_source_in(
        &mut self,
        file: FileId,
        uses: Vec<Vec<UseClause>>,
        decls: Vec<Decl>,
        resolve_type_names: bool,
    ) -> Result<(), Box<RbsError>> {
        let decls = decls.into_iter().map(Arc::new).collect();
        let source = Arc::new(Source {
            file,
            uses,
            decls,
            resolve_type_names,
        });
        self.insert_source(source)
    }

    /// Reuse an unresolved parse at the same file index. Replay insertion
    /// against the current declarations, including all duplicate checks.
    pub(crate) fn add_parsed(&mut self, file: SourceFile, source: Arc<Source>) -> Result<(), Box<RbsError>> {
        assert_eq!(self.files.len(), source.file);
        self.files.push(Arc::new(file));
        self.insert_source(source)
    }

    fn insert_source(&mut self, source: Arc<Source>) -> Result<(), Box<RbsError>> {
        let file = source.file;
        self.sources.push(source.clone());
        for d in &source.decls {
            self.insert_decl(d, &None, &Namespace::root(), file)?;
        }
        Ok(())
    }

    fn duplicated(&self, name: String, decl: &Decl, existing: Vec<Location>) -> Box<RbsError> {
        let mut decls = vec![decl_loc(decl)];
        decls.extend(existing);
        Box::new(RbsError::DuplicatedDeclaration { name, decls })
    }

    fn existing_locations(&self, name: &TypeName) -> Option<Vec<Location>> {
        match self.constant_entry(name, false)? {
            ConstantLookup::Class(e) => Some(e.decls.iter().map(|d| d.location()).collect()),
            ConstantLookup::ClassAlias(e) | ConstantLookup::Constant(e) => Some(vec![e.location()]),
        }
    }

    fn insert_decl(
        &mut self,
        decl: &Arc<Decl>,
        context: &Context,
        namespace: &Namespace,
        file: FileId,
    ) -> Result<(), Box<RbsError>> {
        match decl.as_ref() {
            Decl::Class { name, .. } | Decl::Module { name, .. } => {
                let is_class = matches!(decl.as_ref(), Decl::Class { .. });
                let name = name.with_prefix(namespace);
                if let Some(ConstantLookup::Constant(e) | ConstantLookup::ClassAlias(e)) =
                    self.constant_entry(&name, false)
                {
                    let loc = e.location();
                    return Err(self.duplicated(name.to_s(), decl, vec![loc]));
                }
                if !self.class_decls.contains_key(&name) {
                    self.class_decls
                        .insert(name.clone(), ClassEntry::new(name.clone(), is_class));
                }
                let entry = self.class_decls.get(&name).unwrap();
                if entry.is_class != is_class {
                    let loc = entry.primary_decl().location();
                    return Err(self.duplicated(name.to_s(), decl, vec![loc]));
                }
                let entry = self.class_decls.get_mut(&name).unwrap();
                entry.decls.push(ContextDecl {
                    context: context.clone(),
                    // The nested declarations stay among the members, as the gem keeps them;
                    // every reader of an entry's members passes over them.
                    decl: decl.clone(),
                    file,
                });
                let inner_context = context_push(context, Some(name.clone()));
                let inner_namespace = name.to_namespace();
                for d in nested_decls(decl) {
                    self.insert_decl(d, &inner_context, &inner_namespace, file)?;
                }
            }
            Decl::Interface { name, .. } | Decl::TypeAlias { name, .. } => {
                let name = name.with_prefix(namespace);
                let table = if matches!(decl.as_ref(), Decl::Interface { .. }) {
                    &self.interface_decls
                } else {
                    &self.type_alias_decls
                };
                if let Some(e) = table.get(&name) {
                    let loc = e.location();
                    return Err(self.duplicated(name.to_s(), decl, vec![loc]));
                }
                let entry = SingleEntry {
                    name: name.clone(),
                    decl: decl.clone(),
                    context: context.clone(),
                    file,
                };
                if matches!(decl.as_ref(), Decl::Interface { .. }) {
                    self.interface_decls.insert(name, entry);
                } else {
                    self.type_alias_decls.insert(name, entry);
                }
            }
            Decl::Constant { name, .. }
            | Decl::ClassAlias { new_name: name, .. }
            | Decl::ModuleAlias { new_name: name, .. } => {
                let name = name.with_prefix(namespace);
                if let Some(locs) = self.existing_locations(&name) {
                    return Err(self.duplicated(name.to_s(), decl, locs));
                }
                let entry = SingleEntry {
                    name: name.clone(),
                    decl: decl.clone(),
                    context: context.clone(),
                    file,
                };
                if matches!(decl.as_ref(), Decl::Constant { .. }) {
                    self.constant_decls.insert(name, entry);
                } else {
                    self.class_alias_decls.insert(name, entry);
                }
            }
            Decl::Global { name, .. } => {
                if let Some(e) = self.global_decls.get(name) {
                    let loc = e.location();
                    return Err(self.duplicated(name.clone(), decl, vec![loc]));
                }
                self.global_decls.insert(
                    name.clone(),
                    SingleEntry {
                        name: TypeName::root(name),
                        decl: decl.clone(),
                        context: context.clone(),
                        file,
                    },
                );
            }
        }
        Ok(())
    }

    /// `validate_type_params`: the first entry whose declarations disagree.
    pub fn validate_type_params(&self) -> Result<(), Box<RbsError>> {
        for e in self.class_decls.values() {
            e.validate_type_params()?;
        }
        Ok(())
    }

    // ---- resolve_type_names -----------------------------------------------

    /// `resolve_type_names`: a new environment whose declarations name every
    /// type absolutely, where the resolver can find it.
    pub fn resolve_type_names(&self) -> Result<Environment, Box<RbsError>> {
        self.resolve_type_names_after(None)
    }

    /// `resolve_type_names(only: new_decls)`, as Steep's `SignatureService` calls it after
    /// adding a target's files to the resolved library environment `resolved`: the sources
    /// `resolved` holds (its files, the first of this environment's) are kept as they are,
    /// and only the files added after them are resolved. Keeping them also keeps their
    /// entries, which share their declarations with `resolved` instead of being copied.
    pub fn resolve_new_sources(
        &self,
        resolved: &Environment,
    ) -> Result<Environment, Box<RbsError>> {
        self.resolve_type_names_after(Some(resolved))
    }

    /// `UseMap::Table#compute_children` over every declared type name.
    fn use_table(&self) -> UseTable {
        let mut table = UseTable::default();
        for k in self
            .class_decls
            .keys()
            .chain(self.class_alias_decls.keys())
            .chain(self.type_alias_decls.keys())
            .chain(self.interface_decls.keys())
        {
            if let Some(p) = k.namespace().to_type_name() {
                table
                    .children
                    .entry(p.to_namespace())
                    .or_default()
                    .push(k.clone());
            }
        }
        table
    }

    /// The declarations of a file that turns resolution off, resolved in this environment as
    /// if it did not. `SignatureService#resolve_source` does so: it validates the text of a
    /// project's file and never asks for the directive.
    pub fn resolve_unresolved_source(&self, source: &Source) -> Vec<Arc<Decl>> {
        let table = self.use_table();
        Self::resolved_decls(&TypeNameResolver::build(self), &table, source)
            .into_iter()
            .map(Arc::new)
            .collect()
    }

    fn resolved_decls(resolver: &TypeNameResolver, table: &UseTable, source: &Source) -> Vec<Decl> {
        let mut map = UseMap::default();
        for clauses in &source.uses {
            for c in clauses {
                map.build_map(c, table);
            }
        }
        let r = Resolution {
            resolver,
            map: &map,
        };
        source
            .decls
            .iter()
            .map(|d| r.declaration(d, &None, &Namespace::root()))
            .collect()
    }

    /// `resolve_type_names(dependencies:)` of a library environment: resolved, with what a
    /// file added later can change (`open_names`).
    pub fn resolve_library(&self) -> Result<Environment, Box<RbsError>> {
        let resolver = TypeNameResolver::build(self).recording();
        let mut env = self.resolve_type_names_with(&resolver, None)?;
        let mut open: Vec<u64> = resolver.into_missed().iter().map(name_hash).collect();
        for source in self.sources.iter().filter(|s| s.resolve_type_names) {
            for clause in source.uses.iter().flatten() {
                if let UseClause::Wildcard { namespace } = clause {
                    open.push(namespace_hash(&namespace.1));
                }
            }
        }
        open.sort_unstable();
        open.dedup();
        env.open_names = Arc::new(open);
        Ok(env)
    }

    /// Whether a name this environment adds to `library`, which it was made from, is one the
    /// library's files looked for (`TypeNameDependencies#affected_paths`).
    pub fn reopens(&self, library: &Environment) -> bool {
        let open = |name: &TypeName| {
            let has = |h: u64| library.open_names.binary_search(&h).is_ok();
            has(name_hash(name)) || has(namespace_hash(&name.path))
        };
        macro_rules! added {
            ($($table:ident),*) => {
                $(self.$table.keys().any(|n| !library.$table.contains_key(n) && open(n)))||*
            };
        }
        added!(
            class_decls,
            class_alias_decls,
            interface_decls,
            type_alias_decls
        )
    }

    /// This environment with its first files, a library's, as `library` has them: not yet
    /// resolved. Steep replaces only the files that looked for an added name; a file that did
    /// not resolves to what it was, so resolving them all gives the same environment.
    pub fn with_unresolved_library(
        &self,
        library: Environment,
    ) -> Result<Environment, Box<RbsError>> {
        let kept = library.sources.len();
        let mut env = Environment {
            files: self.files.clone(),
            ..library
        };
        for source in &self.sources[kept..] {
            let decls = source.decls.iter().map(|d| (**d).clone()).collect();
            env.add_source_in(
                source.file,
                source.uses.clone(),
                decls,
                source.resolve_type_names,
            )?;
        }
        Ok(env)
    }

    fn resolve_type_names_after(
        &self,
        resolved: Option<&Environment>,
    ) -> Result<Environment, Box<RbsError>> {
        self.resolve_type_names_with(&TypeNameResolver::build(self), resolved)
    }

    fn resolve_type_names_with(
        &self,
        resolver: &TypeNameResolver,
        resolved: Option<&Environment>,
    ) -> Result<Environment, Box<RbsError>> {
        let table = self.use_table();
        let (mut env, kept) = match resolved {
            Some(r) => (
                Environment {
                    files: self.files.clone(),
                    sources: r.sources.clone(),
                    class_decls: r.class_decls.clone(),
                    interface_decls: r.interface_decls.clone(),
                    type_alias_decls: r.type_alias_decls.clone(),
                    constant_decls: r.constant_decls.clone(),
                    global_decls: r.global_decls.clone(),
                    class_alias_decls: r.class_alias_decls.clone(),
                    normalize_module_name_cache: Mutex::default(),
                    open_names: Arc::default(),
                },
                r.sources.len(),
            ),
            None => (
                Environment {
                    files: self.files.clone(),
                    ..Environment::default()
                },
                0,
            ),
        };
        for source in &self.sources[kept..] {
            // A file that turns resolution off keeps its names as written, relative ones
            // included; what reads them later fails as the gem does on such a name.
            if !source.resolve_type_names {
                let decls = source.decls.iter().map(|d| (**d).clone()).collect();
                env.add_source_in(source.file, source.uses.clone(), decls, false)?;
                continue;
            }
            let decls = Self::resolved_decls(resolver, &table, source);
            env.add_source_in(source.file, source.uses.clone(), decls, true)?;
        }
        Ok(env)
    }
}

fn name_hash(name: &TypeName) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    name.path.hash(&mut h);
    name.name.hash(&mut h);
    h.finish()
}

/// Of the names directly under a namespace, apart from the hash of any one name.
fn namespace_hash(path: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    0xa5u8.hash(&mut h);
    path.hash(&mut h);
    h.finish()
}

/// `UseMap::Table`: the known type names under each namespace.
#[derive(Default)]
struct UseTable {
    children: HashMap<Namespace, Vec<TypeName>>,
}

/// `UseMap`: the names a file's `use` directives bring in.
#[derive(Default)]
struct UseMap {
    map: HashMap<String, TypeName>,
}

impl UseMap {
    fn build_map(&mut self, clause: &UseClause, table: &UseTable) {
        match clause {
            UseClause::Single {
                type_name,
                new_name,
            } => {
                let key = new_name.clone().unwrap_or_else(|| type_name.name.clone());
                self.map.insert(key, type_name.absolute());
            }
            UseClause::Wildcard { namespace } => {
                let ns = Namespace {
                    absolute: true,
                    path: namespace.1.clone(),
                };
                // The gem's `fetch` raises on an unknown namespace; nothing
                // is brought in here instead.
                for child in table.children.get(&ns).into_iter().flatten() {
                    self.map.insert(child.name.clone(), child.clone());
                }
            }
        }
    }

    fn resolve(&self, name: &TypeName) -> TypeName {
        if name.absolute {
            return name.clone();
        }
        match name.path.split_first() {
            Some((hd, tl)) => match self.map.get(hd) {
                Some(tn) => {
                    let mut path = tn.path.clone();
                    path.push(tn.name.clone());
                    path.extend(tl.iter().cloned());
                    crate::rbs::ast::TypeName::from_data(crate::rbs::ast::TypeNameData {
                        absolute: true,
                        path,
                        name: name.name.clone(),
                    })
                }
                None => name.clone(),
            },
            None => self
                .map
                .get(&name.name)
                .cloned()
                .unwrap_or_else(|| name.clone()),
        }
    }
}

/// The `resolve_*` methods of `Environment`, over one file's use map.
struct Resolution<'a> {
    resolver: &'a TypeNameResolver,
    map: &'a UseMap,
}

impl Resolution<'_> {
    fn name(&self, name: &TypeName, context: &Context) -> TypeName {
        let name = self.map.resolve(name);
        self.resolver.resolve(&name, context).unwrap_or(name)
    }

    fn ty(&self, t: &Type, context: &Context) -> Type {
        types::map_type_name(t, &mut |n| self.name(n, context))
    }

    fn types(&self, ts: &[Type], context: &Context) -> Vec<Type> {
        ts.iter().map(|t| self.ty(t, context)).collect()
    }

    fn type_params(&self, ps: &[TypeParam], context: &Context) -> Vec<TypeParam> {
        ps.iter()
            .map(|p| types::type_param_map_type(p, &mut |t| self.ty(t, context)))
            .collect()
    }

    fn method_type(&self, m: &MethodType, context: &Context) -> MethodType {
        let m = types::method_type_map_type(m, &mut |t| self.ty(t, context));
        if m.type_params.is_empty() {
            m
        } else {
            types::method_type_map_bound(&m, &mut |t| self.ty(t, context))
        }
    }

    fn member(&self, m: &Member, context: &Context) -> Member {
        let mut m = m.clone();
        match &mut m {
            Member::MethodDefinition { overloads, .. } => {
                for o in overloads.iter_mut() {
                    o.method_type = Arc::new(self.method_type(&o.method_type, context));
                }
            }
            Member::Attribute { ty, .. } => **ty = self.ty(ty, context),
            Member::InstanceVariable { ty, .. }
            | Member::ClassInstanceVariable { ty, .. }
            | Member::ClassVariable { ty, .. } => *ty = self.ty(ty, context),
            Member::Mixin { name, args, .. } => {
                *name = self.name(name, context);
                *args = self.types(args, context);
            }
            _ => {}
        }
        m
    }

    fn members(&self, ms: &[Member], context: &Context, prefix: &Namespace) -> Vec<Member> {
        ms.iter()
            .map(|m| match m {
                Member::Decl(d) => Member::Decl(Arc::new(self.declaration(d, context, prefix))),
                m => self.member(m, context),
            })
            .collect()
    }

    /// `append_context`.
    fn append_context(context: &Context, name: &TypeName) -> Context {
        match context {
            Some(node) => {
                let last = node.inner.as_ref().expect("an RBS context names a module");
                context_push(context, Some(last.plus(name)))
            }
            None => context_push(&None, Some(name.absolute())),
        }
    }

    fn declaration(&self, d: &Decl, context: &Context, prefix: &Namespace) -> Decl {
        match d {
            Decl::Global {
                name,
                ty,
                annotations,
                comment,
                loc,
            } => Decl::Global {
                name: name.clone(),
                ty: self.ty(ty, &None),
                annotations: annotations.clone(),
                comment: comment.clone(),
                loc: *loc,
            },
            Decl::Class {
                name,
                type_params,
                super_class,
                members,
                annotations,
                comment,
                loc,
                name_loc,
            } => {
                let inner = Self::append_context(context, name);
                let prefix_ = prefix.plus(&name.to_namespace());
                Decl::Class {
                    name: name.with_prefix(prefix),
                    type_params: self.type_params(type_params, &inner),
                    super_class: super_class.as_ref().map(|s| Super {
                        name: self.name(&s.name, context),
                        args: self.types(&s.args, context),
                        loc: s.loc,
                    }),
                    members: self.members(members, &inner, &prefix_),
                    annotations: annotations.clone(),
                    comment: comment.clone(),
                    loc: *loc,
                    name_loc: *name_loc,
                }
            }
            Decl::Module {
                name,
                type_params,
                self_types,
                members,
                annotations,
                comment,
                loc,
                name_loc,
            } => {
                let inner = Self::append_context(context, name);
                let prefix_ = prefix.plus(&name.to_namespace());
                Decl::Module {
                    name: name.with_prefix(prefix),
                    type_params: self.type_params(type_params, &inner),
                    self_types: self_types
                        .iter()
                        .map(|s| ModuleSelf {
                            name: self.name(&s.name, &inner),
                            args: self.types(&s.args, &inner),
                            singleton: s.singleton,
                            loc: s.loc,
                        })
                        .collect(),
                    members: self.members(members, &inner, &prefix_),
                    annotations: annotations.clone(),
                    comment: comment.clone(),
                    loc: *loc,
                    name_loc: *name_loc,
                }
            }
            Decl::Interface {
                name,
                type_params,
                members,
                annotations,
                comment,
                loc,
                name_loc,
            } => Decl::Interface {
                name: name.with_prefix(prefix),
                type_params: self.type_params(type_params, context),
                members: members.iter().map(|m| self.member(m, context)).collect(),
                annotations: annotations.clone(),
                comment: comment.clone(),
                loc: *loc,
                name_loc: *name_loc,
            },
            Decl::TypeAlias {
                name,
                type_params,
                ty,
                annotations,
                comment,
                loc,
                name_loc,
            } => Decl::TypeAlias {
                name: name.with_prefix(prefix),
                type_params: self.type_params(type_params, context),
                ty: self.ty(ty, context),
                annotations: annotations.clone(),
                comment: comment.clone(),
                loc: *loc,
                name_loc: *name_loc,
            },
            Decl::Constant {
                name,
                ty,
                annotations,
                comment,
                loc,
            } => Decl::Constant {
                name: name.with_prefix(prefix),
                ty: self.ty(ty, context),
                annotations: annotations.clone(),
                comment: comment.clone(),
                loc: *loc,
            },
            Decl::ClassAlias {
                new_name,
                old_name,
                annotations,
                comment,
                loc,
                new_name_loc,
                old_name_loc,
            } => Decl::ClassAlias {
                new_name: new_name.with_prefix(prefix),
                old_name: self.name(old_name, context),
                annotations: annotations.clone(),
                comment: comment.clone(),
                loc: *loc,
                new_name_loc: *new_name_loc,
                old_name_loc: *old_name_loc,
            },
            Decl::ModuleAlias {
                new_name,
                old_name,
                annotations,
                comment,
                loc,
                new_name_loc,
                old_name_loc,
            } => Decl::ModuleAlias {
                new_name: new_name.with_prefix(prefix),
                old_name: self.name(old_name, context),
                annotations: annotations.clone(),
                comment: comment.clone(),
                loc: *loc,
                new_name_loc: *new_name_loc,
                old_name_loc: *old_name_loc,
            },
        }
    }
}
