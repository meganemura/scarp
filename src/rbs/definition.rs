//! `RBS::Definition` of the rbs gem 4.3.0 and the values it holds:
//! ancestors, methods with their overloads, and variables. The builders in
//! `ancestors`, `methods`, and `builder` make them; this module holds data
//! and the substitution over it, nothing that reads an environment.

use crate::hashed::HashMap;
use std::sync::Arc;

use super::ast::{Annotation, Decl, Member, MethodType, Type, TypeName, TypeParam};
use super::env::{OrderedMap, decl_members, member_loc};
use super::errors::Location;
use super::subst::Subst;
use super::types;

pub use super::builder::DefinitionBuilder;

/// A member of a declaration the environment holds, by position. Two
/// references are the same member when they point at the same declaration.
#[derive(Clone, Debug)]
pub struct MemberRef {
    pub decl: Arc<Decl>,
    pub index: usize,
}

impl MemberRef {
    pub fn member(&self) -> &Member {
        &decl_members(&self.decl)[self.index]
    }

    pub fn location(&self) -> Location {
        member_loc(self.member())
    }

    pub fn same(&self, other: &MemberRef) -> bool {
        Arc::ptr_eq(&self.decl, &other.decl) && self.index == other.index
    }
}

/// Where an ancestor comes from: the gem's `source`, `nil`, `:super`, a
/// mixin member, or a module's self type.
#[derive(Clone, Debug)]
pub enum AncestorSource {
    None,
    Super,
    Include(MemberRef),
    Extend(MemberRef),
    Prepend(MemberRef),
    SelfType(Location),
}

impl AncestorSource {
    pub fn is_none(&self) -> bool {
        matches!(self, AncestorSource::None)
    }

    pub fn location(&self) -> Option<Location> {
        match self {
            AncestorSource::Include(m) | AncestorSource::Extend(m) | AncestorSource::Prepend(m) => {
                Some(m.location())
            }
            AncestorSource::SelfType(l) => Some(*l),
            _ => None,
        }
    }
}

/// `Definition::Ancestor::Instance` and `::Singleton`. Equality, as in the
/// gem, ignores the source.
#[derive(Clone, Debug)]
pub enum Ancestor {
    Instance {
        name: TypeName,
        args: Vec<Type>,
        source: AncestorSource,
    },
    Singleton {
        name: TypeName,
        source: AncestorSource,
    },
}

impl Ancestor {
    pub fn name(&self) -> &TypeName {
        match self {
            Ancestor::Instance { name, .. } | Ancestor::Singleton { name, .. } => name,
        }
    }

    pub fn same(&self, other: &Ancestor) -> bool {
        match (self, other) {
            (
                Ancestor::Instance { name, args, .. },
                Ancestor::Instance {
                    name: n2, args: a2, ..
                },
            ) => name == n2 && types::types_eq(args, a2),
            (Ancestor::Singleton { name, .. }, Ancestor::Singleton { name: n2, .. }) => name == n2,
            _ => false,
        }
    }

    pub fn source(&self) -> Option<&AncestorSource> {
        match self {
            Ancestor::Instance { source, .. } | Ancestor::Singleton { source, .. } => Some(source),
        }
    }
}

pub struct InstanceAncestors {
    pub type_name: TypeName,
    pub params: Vec<String>,
    pub ancestors: Vec<Ancestor>,
}

pub struct SingletonAncestors {
    pub type_name: TypeName,
    pub ancestors: Vec<Ancestor>,
}

#[derive(Clone)]
pub enum Ancestors {
    Instance(Arc<InstanceAncestors>),
    Singleton(Arc<SingletonAncestors>),
}

impl Ancestors {
    pub fn ancestors(&self) -> &[Ancestor] {
        match self {
            Ancestors::Instance(a) => &a.ancestors,
            Ancestors::Singleton(a) => &a.ancestors,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accessibility {
    Public,
    Private,
}

impl Accessibility {
    pub fn as_str(&self) -> &'static str {
        match self {
            Accessibility::Public => "public",
            Accessibility::Private => "private",
        }
    }
}

/// `Definition::Method::TypeDef`: one overload and where it comes from.
#[derive(Clone, Debug)]
pub struct TypeDef {
    /// Shared with the declaration when no substitution changes it.
    pub ty: Arc<MethodType>,
    pub member: MemberRef,
    pub defined_in: TypeName,
    pub implemented_in: Option<TypeName>,
    pub member_annotations: Vec<Annotation>,
    pub overload_annotations: Vec<Annotation>,
}

impl TypeDef {
    /// `each_annotation`: the member's, then the overload's.
    pub fn annotations(&self) -> impl Iterator<Item = &Annotation> {
        self.member_annotations
            .iter()
            .chain(self.overload_annotations.iter())
    }

    /// `overload?`: whether the member is an overloading `...` definition.
    pub fn is_overload(&self) -> bool {
        matches!(
            self.member.member(),
            Member::MethodDefinition {
                overloading: true,
                ..
            }
        )
    }

    pub fn same(&self, other: &TypeDef) -> bool {
        types::method_type_eq(&self.ty, &other.ty)
            && self.member.same(&other.member)
            && self.defined_in == other.defined_in
            && self.implemented_in == other.implemented_in
    }
}

/// `Definition::Method`.
#[derive(Clone, Debug)]
pub struct Method {
    pub super_method: Option<Arc<Method>>,
    pub defs: Vec<Arc<TypeDef>>,
    pub accessibility: Accessibility,
    pub annotations: Vec<Annotation>,
    pub alias_of: Option<Arc<Method>>,
    pub alias_member: Option<MemberRef>,
}

impl Method {
    pub fn defined_in(&self) -> &TypeName {
        &self
            .defs
            .last()
            .expect("a method has a definition")
            .defined_in
    }

    pub fn implemented_in(&self) -> Option<&TypeName> {
        self.defs
            .last()
            .expect("a method has a definition")
            .implemented_in
            .as_ref()
    }

    pub fn method_types(&self) -> impl Iterator<Item = &MethodType> {
        self.defs.iter().map(|d| &*d.ty)
    }

    pub fn is_public(&self) -> bool {
        self.accessibility == Accessibility::Public
    }

    pub fn is_private(&self) -> bool {
        self.accessibility == Accessibility::Private
    }

    /// `members`: the distinct members of the overloads, in order.
    pub fn members(&self) -> Vec<&MemberRef> {
        let mut out: Vec<&MemberRef> = Vec::new();
        for d in &self.defs {
            if !out.iter().any(|m| m.same(&d.member)) {
                out.push(&d.member);
            }
        }
        out
    }

    /// `Method#sub`. Like the gem, it keeps `alias_of` as it was.
    pub fn sub(self: &Arc<Method>, s: &Subst) -> Arc<Method> {
        if s.is_empty() {
            return self.clone();
        }
        Arc::new(Method {
            super_method: self.super_method.as_ref().map(|m| m.sub(s)),
            defs: self
                .defs
                .iter()
                .map(|d| {
                    Arc::new(TypeDef {
                        ty: Arc::new(types::method_type_sub(&d.ty, s)),
                        ..(**d).clone()
                    })
                })
                .collect(),
            accessibility: self.accessibility,
            annotations: self.annotations.clone(),
            alias_of: self.alias_of.clone(),
            alias_member: self.alias_member.clone(),
        })
    }

    /// `Method#==`.
    pub fn same(&self, other: &Method) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        let opt = |a: &Option<Arc<Method>>, b: &Option<Arc<Method>>| match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same(b),
            _ => false,
        };
        opt(&self.super_method, &other.super_method)
            && self.defs.len() == other.defs.len()
            && self.defs.iter().zip(&other.defs).all(|(a, b)| a.same(b))
            && self.accessibility == other.accessibility
            && self.annotations == other.annotations
            && opt(&self.alias_of, &other.alias_of)
            && match (&self.alias_member, &other.alias_member) {
                (None, None) => true,
                (Some(a), Some(b)) => a.same(b),
                _ => false,
            }
    }
}

/// `Definition::Variable`.
#[derive(Clone, Debug)]
pub struct Variable {
    pub parent_variable: Option<Arc<Variable>>,
    pub ty: Type,
    pub declared_in: TypeName,
    pub source: MemberRef,
}

impl Variable {
    pub fn sub(self: &Arc<Variable>, s: &Subst) -> Arc<Variable> {
        if s.is_empty() {
            return self.clone();
        }
        Arc::new(Variable {
            parent_variable: self.parent_variable.clone(),
            ty: types::sub(&self.ty, s),
            declared_in: self.declared_in.clone(),
            source: self.source.clone(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefinitionKind {
    Class,
    Module,
    Interface,
}

/// Keyed by shared names: a class's definition copies every method of its ancestors, and a
/// shared name copies without an allocation.
pub type Methods = OrderedMap<Arc<str>, Arc<Method>>;
pub type Variables = OrderedMap<String, Arc<Variable>>;

/// The most tables a lookup reads through before a new table copies its base instead.
const MAX_LAYERS: usize = 8;

/// A definition's methods, in the order of the gem's Hash: a definition starts from the
/// methods of its superclass (or its class's, for a singleton) and adds its own. Copying the
/// superclass's table into each definition took most of what definitions cost, since every
/// class object answers the methods of `Class`, `Module`, `Object`, and `Kernel`. A table
/// built on another keeps that one as its base, shared: a name the base holds keeps the
/// base's position with the value this table gives it, and a new name follows the base's.
#[derive(Clone, Default)]
pub struct MethodTable {
    base: Option<Arc<MethodTable>>,
    base_len: usize,
    /// The tables a lookup reads through, this one included.
    layers: usize,
    /// Values for names the base holds.
    replaced: HashMap<Arc<str>, Arc<Method>>,
    /// Names the base lacks, in insertion order.
    added: Methods,
}

impl MethodTable {
    /// A table that starts as `base`, sharing it, unless reading through it would read too
    /// many tables.
    pub fn on(base: Arc<MethodTable>) -> MethodTable {
        if base.is_empty() {
            return MethodTable::default();
        }
        if base.layers >= MAX_LAYERS {
            let mut flat = MethodTable::default();
            for (k, v) in base.iter() {
                flat.added.insert(k.clone(), v.clone());
            }
            flat.layers = 1;
            return flat;
        }
        MethodTable {
            base_len: base.len(),
            layers: base.layers + 1,
            base: Some(base),
            replaced: HashMap::default(),
            added: Methods::default(),
        }
    }

    /// `Hash#merge!` of `other`, which an empty table takes as its base.
    pub fn merge(&mut self, other: &Arc<MethodTable>) {
        if self.is_empty() {
            *self = MethodTable::on(other.clone());
        } else {
            for (k, v) in other.iter() {
                self.insert(k.clone(), v.clone());
            }
        }
    }

    pub fn get(&self, k: &str) -> Option<&Arc<Method>> {
        if let Some(v) = self.added.get_by(k) {
            return Some(v);
        }
        let base = self.base.as_ref()?;
        self.replaced.get(k).or_else(|| base.get(k))
    }

    pub fn get_by(&self, k: &str) -> Option<&Arc<Method>> {
        self.get(k)
    }

    pub fn contains_key(&self, k: &str) -> bool {
        self.get(k).is_some()
    }

    /// The position of a name in the table's order.
    pub fn position(&self, k: &str) -> Option<usize> {
        if let Some(p) = self.base.as_ref().and_then(|b| b.position(k)) {
            return Some(p);
        }
        self.added.position(k).map(|p| p + self.base_len)
    }

    /// The entry at a position in the table's order.
    pub fn get_index(&self, i: usize) -> Option<(&Arc<str>, &Arc<Method>)> {
        if i < self.base_len {
            let (k, v) = self.base.as_ref()?.get_index(i)?;
            return Some((k, self.replaced.get(k).unwrap_or(v)));
        }
        self.added.get_index(i - self.base_len)
    }

    pub fn insert(&mut self, k: Arc<str>, v: Arc<Method>) {
        if !self.added.contains_key(&k) && self.base.as_ref().is_some_and(|b| b.contains_key(&k)) {
            self.replaced.insert(k, v);
        } else {
            self.added.insert(k, v);
        }
    }

    pub fn iter(&self) -> Box<dyn Iterator<Item = (&Arc<str>, &Arc<Method>)> + '_> {
        let base = self
            .base
            .iter()
            .flat_map(|b| b.iter())
            .map(|(k, v)| (k, self.replaced.get(k).unwrap_or(v)));
        Box::new(base.chain(self.added.iter()))
    }

    pub fn keys(&self) -> impl Iterator<Item = &Arc<str>> {
        self.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &Arc<Method>> {
        self.iter().map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.base_len + self.added.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl FromIterator<(Arc<str>, Arc<Method>)> for MethodTable {
    fn from_iter<I: IntoIterator<Item = (Arc<str>, Arc<Method>)>>(iter: I) -> MethodTable {
        let mut t = MethodTable {
            layers: 1,
            ..MethodTable::default()
        };
        for (k, v) in iter {
            t.added.insert(k, v);
        }
        t
    }
}

/// `RBS::Definition`: the methods and variables of one class, module, or
/// interface type.
#[derive(Clone)]
pub struct Definition {
    pub type_name: TypeName,
    pub kind: DefinitionKind,
    pub self_type: Type,
    pub ancestors: Ancestors,
    pub type_params: Vec<TypeParam>,
    pub methods: Arc<MethodTable>,
    pub instance_variables: Variables,
    pub class_variables: Variables,
}

impl Definition {
    pub fn is_class(&self) -> bool {
        self.kind == DefinitionKind::Class
    }

    pub fn is_module(&self) -> bool {
        self.kind == DefinitionKind::Module
    }

    pub fn is_interface(&self) -> bool {
        self.kind == DefinitionKind::Interface
    }

    pub fn class_type(&self) -> bool {
        matches!(
            self.self_type.kind,
            super::ast::TypeKind::ClassSingleton { .. }
        )
    }

    pub fn instance_type(&self) -> bool {
        matches!(
            self.self_type.kind,
            super::ast::TypeKind::ClassInstance { .. }
        )
    }

    pub fn interface_type(&self) -> bool {
        matches!(self.self_type.kind, super::ast::TypeKind::Interface { .. })
    }

    pub fn type_param_names(&self) -> Vec<String> {
        self.type_params.iter().map(|p| p.name.clone()).collect()
    }

    /// `Definition#sub`.
    pub fn sub(&self, s: &Subst) -> Definition {
        if s.is_empty() {
            return self.clone();
        }
        let mut d = self.clone();
        d.self_type = types::sub(&self.self_type, s);
        d.methods = Arc::new(
            self.methods
                .iter()
                .map(|(k, m)| (k.clone(), m.sub(s)))
                .collect(),
        );
        d.instance_variables = map_values(&self.instance_variables, |v| v.sub(s));
        d.class_variables = map_values(&self.class_variables, |v| v.sub(s));
        d
    }
}

pub fn map_values<K: Clone + std::hash::Hash + Eq, V>(
    m: &OrderedMap<K, V>,
    f: impl Fn(&V) -> V,
) -> OrderedMap<K, V> {
    let mut out = OrderedMap::default();
    for (k, v) in m.iter() {
        out.insert(k.clone(), f(v));
    }
    out
}
