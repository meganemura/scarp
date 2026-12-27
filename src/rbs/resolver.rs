//! `RBS::Resolver::TypeNameResolver` and `RBS::Resolver::ConstantResolver`
//! of the rbs gem 4.3.0: which declared type name a relative name means in
//! a context of nested modules, and which constants a context sees.
//!
//! The type name resolver reads only the names of an `Environment`; the
//! constant resolver also reads the ancestors a `DefinitionBuilder` builds.

use crate::hashed::{HashMap, HashSet};
use std::cell::RefCell;
use std::rc::Rc;

use super::ast::{Decl, Type, TypeKind, TypeName};
use super::definition::{Ancestor, AncestorSource, DefinitionBuilder};
use super::env::{Context, Environment};
use super::errors::RbsError;

/// The gem's `resolve_namespace0` answers a name, `nil`, or `false` (a
/// cyclic class alias); the two failures differ in what gets cached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NsResult {
    Name(TypeName),
    Nil,
    Cyclic,
}

impl NsResult {
    pub fn name(self) -> Option<TypeName> {
        match self {
            NsResult::Name(n) => Some(n),
            _ => None,
        }
    }
}

pub struct TypeNameResolver {
    /// Shared by the resolvers of one environment (`with_own_cache`), which list the same names.
    all_names: std::rc::Rc<HashSet<TypeName>>,
    aliases: std::rc::Rc<HashMap<TypeName, (TypeName, Context)>>,
    cache: RefCell<HashMap<(Context, TypeName), Option<TypeName>>>,
    /// The names tested and not found, where someone asked for them (`recording`): what
    /// `TypeNameDependencies` records of the names a later file can still declare.
    missed: Option<RefCell<HashSet<TypeName>>>,
}

impl TypeNameResolver {
    pub fn build(env: &Environment) -> TypeNameResolver {
        let mut all_names = HashSet::default();
        all_names.extend(env.class_decls.keys().cloned());
        all_names.extend(env.interface_decls.keys().cloned());
        all_names.extend(env.type_alias_decls.keys().cloned());
        let mut aliases = HashMap::default();
        for (name, entry) in env.class_alias_decls.iter() {
            let old = match entry.decl.as_ref() {
                Decl::ClassAlias { old_name, .. } | Decl::ModuleAlias { old_name, .. } => {
                    old_name.clone()
                }
                _ => unreachable!(),
            };
            aliases.insert(name.clone(), (old, entry.context.clone()));
        }
        TypeNameResolver {
            all_names: std::rc::Rc::new(all_names),
            aliases: std::rc::Rc::new(aliases),
            cache: RefCell::new(HashMap::default()),
            missed: None,
        }
    }

    /// A resolver of the same environment with nothing cached, as `TypeNameResolver.new(env)`
    /// builds, without listing the names again. Its cache is its own: `resolve` and
    /// `resolve_namespace` share one, and what one stores can change what the other answers
    /// for a cyclic alias, so a cache shared between validators could answer what a new
    /// validator would not.
    pub fn with_own_cache(&self) -> TypeNameResolver {
        TypeNameResolver {
            all_names: self.all_names.clone(),
            aliases: self.aliases.clone(),
            cache: RefCell::new(HashMap::default()),
            missed: None,
        }
    }

    /// The resolver, keeping each name it tests and does not find.
    pub fn recording(self) -> TypeNameResolver {
        TypeNameResolver {
            missed: Some(RefCell::default()),
            ..self
        }
    }

    /// What a `recording` resolver tested and did not find.
    pub fn into_missed(self) -> HashSet<TypeName> {
        self.missed.map(RefCell::into_inner).unwrap_or_default()
    }

    fn known(&self, name: &TypeName) -> bool {
        let known = self.all_names.contains(name);
        if !known && let Some(missed) = &self.missed {
            missed.borrow_mut().insert(name.clone());
        }
        known
    }

    fn has(&self, name: &TypeName) -> Option<TypeName> {
        self.known(name).then(|| name.clone())
    }

    fn aliased(&self, name: &TypeName) -> Option<TypeName> {
        self.aliases.contains_key(name).then(|| name.clone())
    }

    /// `resolve`: the absolute name `type_name` means in `context`.
    pub fn resolve(&self, type_name: &TypeName, context: &Context) -> Option<TypeName> {
        if type_name.absolute && self.known(type_name) {
            return Some(type_name.clone());
        }
        let key = (context.clone(), type_name.clone());
        if let Some(r) = self.cache.borrow().get(&key) {
            return r.clone();
        }
        let r = if type_name.is_class() {
            self.resolve_namespace0(type_name, context, &mut Vec::new())
                .name()
        } else {
            match type_name.parent() {
                // The name is directly under the root, and was tested above.
                None if type_name.absolute => None,
                None => self.resolve_type_name(&type_name.name, context),
                Some(ns) => match self.resolve_namespace0(&ns, context, &mut Vec::new()) {
                    NsResult::Name(ns) => self.has(&ns.child(&type_name.name)),
                    _ => None,
                },
            }
        };
        self.cache.borrow_mut().insert(key, r.clone());
        r
    }

    /// `resolve_namespace`: a module name through class aliases.
    pub fn resolve_namespace(&self, type_name: &TypeName, context: &Context) -> NsResult {
        if type_name.absolute && self.all_names.contains(type_name) {
            return NsResult::Name(type_name.clone());
        }
        let key = (context.clone(), type_name.clone());
        if let Some(r) = self.cache.borrow().get(&key) {
            return match r {
                Some(n) => NsResult::Name(n.clone()),
                None => NsResult::Nil,
            };
        }
        // A failure returns from the gem's cache block before it stores.
        let r = self.resolve_namespace0(type_name, context, &mut Vec::new());
        if let NsResult::Name(n) = &r {
            self.cache.borrow_mut().insert(key, Some(n.clone()));
        }
        r
    }

    fn resolve_type_name(&self, name: &str, context: &Context) -> Option<TypeName> {
        match context {
            Some(node) => match &node.inner {
                None => self.resolve_type_name(name, &node.outer),
                Some(inner) => self
                    .has(&inner.child(name))
                    .or_else(|| self.resolve_type_name(name, &node.outer)),
            },
            None => self.has(&TypeName::root(name)),
        }
    }

    fn resolve_head_namespace(&self, head: &str, context: &Context) -> Option<TypeName> {
        match context {
            Some(node) => match &node.inner {
                None => self.resolve_head_namespace(head, &node.outer),
                Some(inner) => {
                    let t = inner.child(head);
                    self.has(&t)
                        .or_else(|| self.aliased(&t))
                        .or_else(|| self.resolve_head_namespace(head, &node.outer))
                }
            },
            None => {
                let t = TypeName::root(head);
                self.has(&t).or_else(|| self.aliased(&t))
            }
        }
    }

    fn normalize_namespace(
        &self,
        type_name: &TypeName,
        rhs: &TypeName,
        context: &Context,
        visited: &mut Vec<TypeName>,
    ) -> NsResult {
        if visited.contains(type_name) {
            return NsResult::Cyclic;
        }
        visited.push(type_name.clone());
        let r = self.resolve_namespace0(rhs, context, visited);
        visited.retain(|v| v != type_name);
        r
    }

    fn resolve_namespace0(
        &self,
        type_name: &TypeName,
        context: &Context,
        visited: &mut Vec<TypeName>,
    ) -> NsResult {
        let mut parts = type_name
            .path
            .iter()
            .chain(std::iter::once(&type_name.name));
        let head = parts.next().expect("a name has a head");
        let head = if type_name.absolute {
            let root = TypeName::root(head);
            self.has(&root).or_else(|| self.aliased(&root))
        } else {
            self.resolve_head_namespace(head, context)
        };
        let Some(mut head) = head else {
            return NsResult::Nil;
        };
        if let Some((rhs, ctx)) = self.aliases.get(&head) {
            match self.normalize_namespace(&head, rhs, ctx, visited) {
                NsResult::Name(n) => head = n,
                other => return other,
            }
        }
        for name in parts {
            let t = head.child(name);
            if self.known(&t) {
                head = t;
            } else if let Some((rhs, ctx)) = self.aliases.get(&t) {
                match self.normalize_namespace(&t, rhs, ctx, visited) {
                    NsResult::Name(n) => head = n,
                    other => return other,
                }
            } else {
                return NsResult::Nil;
            }
        }
        NsResult::Name(head)
    }
}

/// `RBS::Constant`: a constant's name, type, and what declares it.
#[derive(Clone, Debug)]
pub struct Constant {
    pub name: TypeName,
    pub ty: Type,
    pub entry: ConstantEntryRef,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConstantEntryRef {
    /// A class or module, by the name of its (normalized) entry.
    Module(TypeName),
    /// A constant declaration, by its name in `constant_decls`.
    Constant(TypeName),
}

/// Constants by name. A context's table copies those of its module's ancestors and of the
/// top level, so its entries are shared rather than copied.
pub type ConstantTable = HashMap<Rc<str>, Rc<Constant>>;

/// `ConstantResolver::Table`.
struct Table {
    children_table: HashMap<TypeName, ConstantTable>,
    toplevel: ConstantTable,
    constants_table: HashMap<TypeName, Constant>,
}

fn constant_of_module(name: &TypeName, entry_name: &TypeName) -> Constant {
    Constant {
        name: name.clone(),
        ty: super::types::mk(TypeKind::ClassSingleton {
            name: name.clone(),
            args: vec![],
        }),
        entry: ConstantEntryRef::Module(entry_name.clone()),
    }
}

impl Table {
    fn new(env: &Environment) -> Result<Table, Box<RbsError>> {
        let broken = |m: &str| RbsError::Runtime(m.to_string());
        let mut t = Table {
            children_table: env
                .class_decls
                .keys()
                .map(|k| (k.clone(), ConstantTable::default()))
                .collect(),
            toplevel: ConstantTable::default(),
            constants_table: HashMap::default(),
        };
        for name in env.class_decls.keys() {
            let c = constant_of_module(name, name);
            let table = match name.parent() {
                Some(p) => t
                    .children_table
                    .get_mut(&p)
                    .ok_or_else(|| broken(&format!("{p} not found by {name}")))?,
                None => &mut t.toplevel,
            };
            table.insert(name.name.as_str().into(), Rc::new(c.clone()));
            t.constants_table.insert(name.clone(), c);
        }
        for name in env.class_alias_decls.keys() {
            let Some(entry) = env.normalized_module_class_entry(name) else {
                continue;
            };
            let c = constant_of_module(name, &entry.name);
            let table = match name.parent() {
                Some(p) => {
                    let np = env
                        .normalize_module_name_opt(&p)
                        .ok_or_else(|| broken("parent of an alias"))?;
                    t.children_table
                        .get_mut(&np)
                        .ok_or_else(|| broken("parent of an alias"))?
                }
                None => &mut t.toplevel,
            };
            table.insert(name.name.as_str().into(), Rc::new(c));
        }
        for (name, entry) in env.constant_decls.iter() {
            let ty = match entry.decl.as_ref() {
                Decl::Constant { ty, .. } => ty.clone(),
                _ => unreachable!(),
            };
            let c = Constant {
                name: name.clone(),
                ty,
                entry: ConstantEntryRef::Constant(name.clone()),
            };
            let table = match name.parent() {
                Some(p) => t
                    .children_table
                    .get_mut(&p)
                    .ok_or_else(|| broken("parent of a constant"))?,
                None => &mut t.toplevel,
            };
            table.insert(name.name.as_str().into(), Rc::new(c));
        }
        Ok(t)
    }
}

pub struct ConstantResolver<'b> {
    builder: &'b DefinitionBuilder<'b>,
    table: RefCell<Table>,
    context_constants_cache: RefCell<HashMap<Context, Option<ConstantTable>>>,
    child_constants_cache: RefCell<HashMap<TypeName, ConstantTable>>,
}

impl<'b> ConstantResolver<'b> {
    pub fn new(builder: &'b DefinitionBuilder<'b>) -> Result<ConstantResolver<'b>, Box<RbsError>> {
        Ok(ConstantResolver {
            builder,
            table: RefCell::new(Table::new(builder.env)?),
            context_constants_cache: RefCell::new(HashMap::default()),
            child_constants_cache: RefCell::new(HashMap::default()),
        })
    }

    fn env(&self) -> &Environment {
        self.builder.env
    }

    /// `resolve`: the constant `name` means in `context`.
    pub fn resolve(
        &self,
        name: &str,
        context: &Context,
    ) -> Result<Option<Constant>, Box<RbsError>> {
        // Reads the one constant in place: copying the context's whole table for each name
        // cost more than resolving it.
        if !self.context_constants_cache.borrow().contains_key(context) {
            self.load_context_constants(context)?;
        }
        match self
            .context_constants_cache
            .borrow()
            .get(context)
            .and_then(Option::as_ref)
        {
            Some(cs) => Ok(cs.get(name).map(|c| Constant::clone(c))),
            None => Err(RbsError::Runtime("Broken context is given".into()).into()),
        }
    }

    /// `constants`: every constant visible in `context`, or `None` when the
    /// context names a module the environment lacks.
    pub fn constants(&self, context: &Context) -> Result<Option<ConstantTable>, Box<RbsError>> {
        if !self.context_constants_cache.borrow().contains_key(context) {
            self.load_context_constants(context)?;
        }
        Ok(self
            .context_constants_cache
            .borrow()
            .get(context)
            .cloned()
            .flatten())
    }

    pub fn resolve_child(
        &self,
        module_name: &TypeName,
        name: &str,
    ) -> Result<Option<Constant>, Box<RbsError>> {
        let module_name = self.env().normalize_module_name(module_name);
        if !self
            .child_constants_cache
            .borrow()
            .contains_key(&module_name)
        {
            self.load_child_constants(&module_name)?;
        }
        Ok(self.child_constants_cache.borrow()[&module_name]
            .get(name)
            .map(|c| Constant::clone(c)))
    }

    pub fn children(&self, module_name: &TypeName) -> Result<ConstantTable, Box<RbsError>> {
        let module_name = self.env().normalize_module_name(module_name);
        if !self
            .child_constants_cache
            .borrow()
            .contains_key(&module_name)
        {
            self.load_child_constants(&module_name)?;
        }
        Ok(self.child_constants_cache.borrow()[&module_name].clone())
    }

    fn load_context_constants(&self, context: &Context) -> Result<(), Box<RbsError>> {
        let mut consts = ConstantTable::default();
        match context.as_ref().and_then(|c| c.inner.clone()) {
            Some(last) => self.constants_from_ancestors(&last, &mut consts)?,
            None => self.constants_from_ancestors(&TypeName::root("Object"), &mut consts)?,
        }
        if !self.constants_from_context(context, &mut consts) {
            // The gem returns before it fills the cache, so the context
            // reads as broken.
            self.context_constants_cache
                .borrow_mut()
                .insert(context.clone(), None);
            return Ok(());
        }
        self.constants_itself(context, &mut consts)?;
        self.context_constants_cache
            .borrow_mut()
            .insert(context.clone(), Some(consts));
        Ok(())
    }

    fn load_child_constants(&self, name: &TypeName) -> Result<(), Box<RbsError>> {
        let mut constants = ConstantTable::default();
        let has = self.table.borrow().children_table.contains_key(name);
        if has {
            let ancestors = self.builder.ancestor_builder().instance_ancestors(name)?;
            for a in ancestors.ancestors.iter().rev() {
                if let Ancestor::Instance {
                    name: an, source, ..
                } = a
                {
                    if an == &TypeName::root("Object") && name != &TypeName::root("Object") {
                        continue;
                    }
                    if is_include_super_or_none(source) {
                        let t = self.table.borrow();
                        let consts = t
                            .children_table
                            .get(an)
                            .ok_or_else(|| RbsError::Runtime("children".into()))?;
                        constants.extend(consts.iter().map(|(k, v)| (k.clone(), v.clone())));
                    }
                }
            }
        }
        self.child_constants_cache
            .borrow_mut()
            .insert(name.clone(), constants);
        Ok(())
    }

    fn constants_from_context(&self, context: &Context, constants: &mut ConstantTable) -> bool {
        let Some(node) = context else {
            return true;
        };
        if !self.constants_from_context(&node.outer, constants) {
            return false;
        }
        if let Some(last) = &node.inner {
            let t = self.table.borrow();
            match t
                .children_table
                .get(&self.env().normalize_module_name(last))
            {
                Some(consts) => {
                    constants.extend(consts.iter().map(|(k, v)| (k.clone(), v.clone())))
                }
                None => return false,
            }
        }
        true
    }

    fn constants_from_ancestors(
        &self,
        module_name: &TypeName,
        constants: &mut ConstantTable,
    ) -> Result<(), Box<RbsError>> {
        let entry = self
            .env()
            .normalized_module_class_entry(module_name)
            .ok_or_else(|| RbsError::Runtime(format!("unknown module {module_name}")))?;
        {
            let t = self.table.borrow();
            let object = t
                .children_table
                .get(&TypeName::root("Object"))
                .ok_or_else(|| RbsError::Runtime("Object".into()))?;
            constants.extend(object.iter().map(|(k, v)| (k.clone(), v.clone())));
            constants.extend(t.toplevel.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        let ancestors = self
            .builder
            .ancestor_builder()
            .instance_ancestors(&entry.name)?;
        for a in ancestors.ancestors.iter().rev() {
            if let Ancestor::Instance { name, source, .. } = a
                && is_include_super_or_none(source)
            {
                let mut t = self.table.borrow_mut();
                let toplevel = t.toplevel.clone();
                let consts = t
                    .children_table
                    .get_mut(name)
                    .ok_or_else(|| RbsError::Runtime("children".into()))?;
                if name == &TypeName::root("Object") && entry.is_class {
                    // The gem merges the toplevel constants into the
                    // table of ::Object itself, and later lookups see them.
                    consts.extend(toplevel);
                }
                constants.extend(consts.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        Ok(())
    }

    fn constants_itself(
        &self,
        context: &Context,
        constants: &mut ConstantTable,
    ) -> Result<(), Box<RbsError>> {
        let Some(node) = context else {
            return Ok(());
        };
        let Some(typename) = &node.inner else {
            return Ok(());
        };
        let t = self.table.borrow();
        match typename.parent() {
            None => {
                let c = t
                    .toplevel
                    .get(typename.name.as_str())
                    .cloned()
                    .ok_or_else(|| RbsError::Runtime(format!("no constant {typename}")))?;
                constants.insert(typename.name.as_str().into(), c);
            }
            Some(p) => {
                let hash = t
                    .children_table
                    .get(&p)
                    .ok_or_else(|| RbsError::Runtime("constants_itself".into()))?;
                // The gem stores `nil` under the name, which hides it.
                match hash.get(typename.name.as_str()) {
                    Some(c) => {
                        constants.insert(typename.name.as_str().into(), c.clone());
                    }
                    None => {
                        constants.remove(typename.name.as_str());
                    }
                }
            }
        }
        Ok(())
    }
}

fn is_include_super_or_none(source: &AncestorSource) -> bool {
    matches!(
        source,
        AncestorSource::None | AncestorSource::Super | AncestorSource::Include(_)
    )
}

impl ConstantResolver<'_> {
    /// The constant of a resolved table entry, for callers that hold a name.
    pub fn constant(&self, name: &TypeName) -> Option<Constant> {
        self.table.borrow().constants_table.get(name).cloned()
    }
}

impl ConstantResolver<'_> {
    /// `table.children(name)`: the constants declared directly in a
    /// module, without its ancestors', which a constant declaration in the
    /// module's own scope reads.
    pub fn table_children(&self, name: &TypeName) -> Option<ConstantTable> {
        self.table.borrow().children_table.get(name).cloned()
    }
}
