//! `RBS::Definition` of the rbs gem 4.2.0 and the values it holds:
//! ancestors, methods with their overloads, and variables. The builders in
//! `ancestors`, `methods`, and `builder` make them; this module holds data
//! and the substitution over it, nothing that reads an environment.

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
    },
}

impl Ancestor {
    pub fn name(&self) -> &TypeName {
        match self {
            Ancestor::Instance { name, .. } | Ancestor::Singleton { name } => name,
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
            (Ancestor::Singleton { name }, Ancestor::Singleton { name: n2 }) => name == n2,
            _ => false,
        }
    }

    pub fn source(&self) -> Option<&AncestorSource> {
        match self {
            Ancestor::Instance { source, .. } => Some(source),
            Ancestor::Singleton { .. } => None,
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

/// `RBS::Definition`: the methods and variables of one class, module, or
/// interface type.
#[derive(Clone)]
pub struct Definition {
    pub type_name: TypeName,
    pub kind: DefinitionKind,
    pub self_type: Type,
    pub ancestors: Ancestors,
    pub type_params: Vec<TypeParam>,
    pub methods: Methods,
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
        d.methods = map_values(&self.methods, |m| m.sub(s));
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
