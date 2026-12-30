//! Steep's `TypeInference::TypeEnv` (`type_env.rb`): the types of local,
//! instance, and global variables, annotated constants, and pure method
//! calls at one point of a method body.
//!
//! The boundary: an immutable value. Every update returns a new env, as
//! Steep's does, and nothing here types a node.

use crate::hashed::HashMap;
use std::cell::RefCell;
use std::rc::Rc;

use super::constant_env::{ConstantEnv, Decomposed};
use super::method_call::MethodCall;
use super::node_key::{self, StructMap};
use crate::rbs::ast::TypeName;
use crate::rbs::errors::RbsError;
use crate::ruby::ast::{Map, Node, Value};
use crate::ruby::node_helper::each_descendant_node;
use crate::types::{Lit, Substitution, Ty};

/// `TypeConstruction::SPECIAL_LVAR_NAMES`.
pub const SPECIAL_LVAR_NAMES: [&str; 3] = ["_", "__any__", "__skip__"];

/// An insertion-ordered table by name, as a Ruby hash of symbols is. The entries are shared
/// between copies, because a type environment is copied at every step and changed at few of
/// them; a write copies first.
#[derive(Clone, Debug, PartialEq)]
pub struct Table<V>(Rc<Vec<(String, V)>>);

impl<V> Default for Table<V> {
    fn default() -> Self {
        Table(Rc::new(Vec::new()))
    }
}

impl<V: Clone> Table<V> {
    pub fn new(entries: Vec<(String, V)>) -> Table<V> {
        Table(Rc::new(entries))
    }

    pub fn get(&self, k: &str) -> Option<&V> {
        self.0.iter().find(|(n, _)| n == k).map(|(_, v)| v)
    }

    pub fn insert(&mut self, k: &str, v: V) {
        let entries = Rc::make_mut(&mut self.0);
        match entries.iter_mut().find(|(n, _)| n == k) {
            Some(e) => e.1 = v,
            None => entries.push((k.to_string(), v)),
        }
    }

    pub fn remove(&mut self, k: &str) {
        if self.get(k).is_some() {
            Rc::make_mut(&mut self.0).retain(|(n, _)| n != k);
        }
    }

    pub fn merge(&self, other: &Table<V>) -> Table<V> {
        let mut out = self.clone();
        for (k, v) in other.0.iter() {
            out.insert(k, v.clone());
        }
        out
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(k, _)| k.as_str())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A local variable's type and its enforced (annotated or pinned) type.
pub type LocalEntry = (Ty, Option<Ty>);

/// A pure call and the type it is refined to, if any.
pub type PureEntry<'a> = (MethodCall<'a>, Option<Ty>);

/// What `TypeEnv#[]` takes: a variable name or a node.
pub enum Key<'k> {
    Name(&'k str),
    Node(&'k Node),
}

#[derive(Clone)]
pub struct TypeEnv<'a> {
    pub constant_env: Rc<ConstantEnv<'a>>,
    pub local_variable_types: Table<LocalEntry>,
    pub instance_variable_types: Table<Ty>,
    /// The instance variables a test or a write narrowed, with `narrow_ivars::FLAG` alone. Never
    /// a type that holds nil or false.
    pub narrowed_ivars: Table<Ty>,
    pub global_types: Table<Ty>,
    pub constant_types: Vec<(TypeName, Ty)>,
    pub pure_method_calls: StructMap<'a, PureEntry<'a>>,
    /// `@pure_node_descendants`, a cache that each new env starts empty.
    pure_node_descendants: RefCell<HashMap<usize, Rc<Vec<&'a Node>>>>,
}

impl<'a> TypeEnv<'a> {
    pub fn new(constant_env: Rc<ConstantEnv<'a>>) -> TypeEnv<'a> {
        TypeEnv {
            constant_env,
            local_variable_types: Table::default(),
            instance_variable_types: Table::default(),
            narrowed_ivars: Table::default(),
            global_types: Table::default(),
            constant_types: Vec::new(),
            pure_method_calls: StructMap::new(),
            pure_node_descendants: RefCell::new(HashMap::default()),
        }
    }

    fn with_tables(
        &self,
        local_variable_types: Table<LocalEntry>,
        instance_variable_types: Table<Ty>,
        global_types: Table<Ty>,
        constant_types: Vec<(TypeName, Ty)>,
        pure_method_calls: StructMap<'a, PureEntry<'a>>,
    ) -> TypeEnv<'a> {
        TypeEnv {
            constant_env: self.constant_env.clone(),
            local_variable_types,
            instance_variable_types,
            narrowed_ivars: self.narrowed_ivars.clone(),
            global_types,
            constant_types,
            pure_method_calls,
            pure_node_descendants: RefCell::new(HashMap::default()),
        }
    }

    /// `update(local_variable_types: ...)` and the other keywords: each
    /// argument replaces its table; `None` keeps it.
    pub fn update(
        &self,
        local_variable_types: Option<Table<LocalEntry>>,
        instance_variable_types: Option<Table<Ty>>,
        global_types: Option<Table<Ty>>,
        constant_types: Option<Vec<(TypeName, Ty)>>,
        pure_method_calls: Option<StructMap<'a, PureEntry<'a>>>,
    ) -> TypeEnv<'a> {
        self.with_tables(
            local_variable_types.unwrap_or_else(|| self.local_variable_types.clone()),
            instance_variable_types.unwrap_or_else(|| self.instance_variable_types.clone()),
            global_types.unwrap_or_else(|| self.global_types.clone()),
            constant_types.unwrap_or_else(|| self.constant_types.clone()),
            pure_method_calls.unwrap_or_else(|| self.pure_method_calls.clone()),
        )
    }

    /// `merge(...)`: each table merged with its argument.
    pub fn merge(
        &self,
        local_variable_types: &Table<LocalEntry>,
        instance_variable_types: &Table<Ty>,
        global_types: &Table<Ty>,
        constant_types: &[(TypeName, Ty)],
        pure_method_calls: &StructMap<'a, PureEntry<'a>>,
    ) -> TypeEnv<'a> {
        let mut consts = self.constant_types.clone();
        for (n, t) in constant_types {
            match consts.iter_mut().find(|(k, _)| k == n) {
                Some(e) => e.1 = t.clone(),
                None => consts.push((n.clone(), t.clone())),
            }
        }
        self.with_tables(
            self.local_variable_types.merge(local_variable_types),
            self.instance_variable_types.merge(instance_variable_types),
            self.global_types.merge(global_types),
            consts,
            self.pure_method_calls.merge(pure_method_calls),
        )
    }

    pub fn merge_locals(
        &self,
        locals: &Table<LocalEntry>,
        pure: &StructMap<'a, PureEntry<'a>>,
    ) -> TypeEnv<'a> {
        self.merge(locals, &Table::default(), &Table::default(), &[], pure)
    }

    pub fn merge_ivars(&self, ivars: &Table<Ty>) -> TypeEnv<'a> {
        self.merge(
            &Table::default(),
            ivars,
            &Table::default(),
            &[],
            &StructMap::new(),
        )
    }

    pub fn merge_globals(&self, globals: &Table<Ty>) -> TypeEnv<'a> {
        self.merge(
            &Table::default(),
            &Table::default(),
            globals,
            &[],
            &StructMap::new(),
        )
    }

    pub fn merge_constants(&self, constants: &[(TypeName, Ty)]) -> TypeEnv<'a> {
        self.merge(
            &Table::default(),
            &Table::default(),
            &Table::default(),
            constants,
            &StructMap::new(),
        )
    }

    pub fn merge_pure_calls(&self, pure: &StructMap<'a, PureEntry<'a>>) -> TypeEnv<'a> {
        self.merge(
            &Table::default(),
            &Table::default(),
            &Table::default(),
            &[],
            pure,
        )
    }

    /// `self[name]` for a name. Steep raises on a name that is none of the
    /// three kinds; this answers `None` there.
    pub fn var(&self, name: &str) -> Option<Ty> {
        if local_variable_name(name) {
            self.local_variable_types.get(name).map(|e| e.0.clone())
        } else if instance_variable_name(name) {
            self.instance_variable_types.get(name).cloned()
        } else if global_name(name) {
            self.global_types.get(name).cloned()
        } else {
            None
        }
    }

    /// The type of an instance variable at this point: as narrowed, else as declared.
    pub fn ivar(&self, name: &str) -> Option<Ty> {
        self.narrowed_ivars
            .get(name)
            .cloned()
            .or_else(|| self.var(name))
    }

    /// This env with these narrowed instance variables in place of its own.
    pub fn with_ivars(&self, narrowed: Table<Ty>) -> TypeEnv<'a> {
        TypeEnv {
            narrowed_ivars: narrowed,
            ..self.clone()
        }
    }

    /// The instance variable has the type here. One that says no more than the declared type, and
    /// one that holds nil or false, leaves the declared type.
    pub fn narrow_ivar(&self, name: &str, ty: &Ty) -> TypeEnv<'a> {
        let falsy = |t: &Ty| {
            matches!(
                t,
                Ty::Nil | Ty::Any | Ty::Bot | Ty::Top | Ty::Void | Ty::Boolean
            ) || matches!(t, Ty::Literal(Lit::Bool(false)))
        };
        let open = match ty {
            Ty::Union(arms) => arms.iter().any(falsy),
            t => falsy(t),
        };
        let mut narrowed = self.narrowed_ivars.clone();
        match self.var(name) {
            Some(declared) if !open && declared != *ty => narrowed.insert(name, ty.clone()),
            _ => narrowed.remove(name),
        }
        self.with_ivars(narrowed)
    }

    /// The instance variables among `names` have their declared type again.
    pub fn widen_ivars(&self, names: &[String]) -> TypeEnv<'a> {
        if self.narrowed_ivars.is_empty() || names.is_empty() {
            return self.clone();
        }
        if names.iter().any(|n| n == crate::narrow_ivars::writes::ANY) {
            return self.with_ivars(Table::default());
        }
        let mut narrowed = self.narrowed_ivars.clone();
        for name in names {
            narrowed.remove(name);
        }
        self.with_ivars(narrowed)
    }

    /// This env where the code of `others` may have run in its place, of which Steep forgets.
    pub fn with_ivars_of_all(&self, others: &[TypeEnv<'a>]) -> TypeEnv<'a> {
        if self.narrowed_ivars.is_empty() || others.is_empty() {
            return self.clone();
        }
        let all: Vec<TypeEnv<'a>> = std::iter::once(self).chain(others).cloned().collect();
        self.with_ivars(self.joined_ivars(&all))
    }

    /// The narrowed instance variables where branches meet: the ones each of them narrowed.
    fn joined_ivars(&self, envs: &[TypeEnv<'a>]) -> Table<Ty> {
        let mut out = Table::default();
        let Some((first, rest)) = envs.split_first() else {
            return out;
        };
        for (name, ty) in first.narrowed_ivars.iter() {
            let others: Option<Vec<Ty>> = rest
                .iter()
                .map(|e| e.narrowed_ivars.get(name).cloned())
                .collect();
            if let Some(others) = others {
                let ty = Ty::union(std::iter::once(ty.clone()).chain(others).collect());
                if self.var(name).as_ref() != Some(&ty) {
                    out.insert(name, ty);
                }
            }
        }
        out
    }

    /// `self[node]`: an `lvar` reads its variable, a `send` its pure call.
    pub fn node(&self, node: &Node) -> Option<Ty> {
        match node.ty {
            "lvar" => node
                .children
                .first()
                .and_then(Value::sym)
                .and_then(|n| self.var(n)),
            "send" => self
                .pure_method_calls
                .get(node)
                .map(|(call, ty)| ty.clone().unwrap_or_else(|| call.return_type.clone())),
            _ => None,
        }
    }

    pub fn get(&self, key: Key<'_>) -> Option<Ty> {
        match key {
            Key::Name(n) => self.var(n),
            Key::Node(n) => self.node(n),
        }
    }

    /// `enforced_type(name)`.
    pub fn enforced_type(&self, name: &str) -> Option<Ty> {
        self.local_variable_types
            .get(name)
            .and_then(|e| e.1.clone())
    }

    /// `assign_local_variables(assignments)`.
    pub fn assign_local_variables(&self, assignments: &[(String, Ty)]) -> TypeEnv<'a> {
        let mut locals = Table::default();
        let mut invalidated = Vec::new();
        for (name, ty) in assignments {
            locals.insert(name, (ty.clone(), self.enforced_type(name)));
            invalidated.extend(self.invalidated_pure_nodes(&lvar_node(name)));
        }
        let invalidation = self.pure_node_invalidation(&invalidated);
        self.merge_locals(&locals, &invalidation)
    }

    /// `assign_local_variable(name, var_type, enforced_type)`.
    pub fn assign_local_variable(
        &self,
        name: &str,
        var_type: Ty,
        enforced_type: Option<Ty>,
    ) -> TypeEnv<'a> {
        let mut locals = Table::default();
        locals.insert(
            name,
            (enforced_type.clone().unwrap_or(var_type), enforced_type),
        );
        let invalidation =
            self.pure_node_invalidation(&self.invalidated_pure_nodes(&lvar_node(name)));
        self.merge_locals(&locals, &invalidation)
    }

    /// `refine_types(local_variable_types:, pure_call_types:)`.
    pub fn refine_types(
        &self,
        local_variable_types: &[(String, Ty)],
        pure_call_types: &[(&'a Node, Ty)],
    ) -> TypeEnv<'a> {
        let mut locals = Table::default();
        for (name, ty) in local_variable_types {
            locals.insert(name, (ty.clone(), self.enforced_type(name)));
        }
        let mut invalidated: Vec<&'a Node> = pure_call_types.iter().map(|(n, _)| *n).collect();
        for (name, _) in local_variable_types {
            invalidated.extend(self.invalidated_pure_nodes(&lvar_node(name)));
        }
        let mut updates = self.pure_node_invalidation(&invalidated);
        for (node, ty) in pure_call_types {
            // `fetch` raises when the node is not a pure call; a caller only
            // refines nodes it found in this env.
            let (call, _) = updates
                .get(node)
                .cloned()
                .expect("refining a node that is not a pure call");
            updates.insert(node, (call, Some(ty.clone())));
        }
        self.merge_locals(&locals, &updates)
    }

    /// `narrow_types(local_variable_types:, pure_call_types:)`: `refine_types` that keeps what the
    /// env knows of the other pure calls on the variables, which a narrower type does not undo.
    pub fn narrow_types(
        &self,
        local_variable_types: &[(String, Ty)],
        pure_call_types: &[(&'a Node, Ty)],
    ) -> TypeEnv<'a> {
        let mut locals = Table::default();
        for (name, ty) in local_variable_types {
            locals.insert(name, (ty.clone(), self.enforced_type(name)));
        }
        let mut pure = StructMap::new();
        for (node, ty) in pure_call_types {
            // `fetch` raises when the node is not a pure call; a caller only
            // refines nodes it found in this env.
            let (call, _) = self
                .pure_method_calls
                .get(node)
                .cloned()
                .expect("narrowing a node that is not a pure call");
            pure.insert(node, (call, Some(ty.clone())));
        }
        self.merge_locals(&locals, &pure)
    }

    /// `constant(module_name, name)`: a child constant of a module.
    pub fn constant_child(
        &self,
        module_name: &TypeName,
        name: &str,
    ) -> Result<Option<Decomposed>, Box<RbsError>> {
        self.constant_env.resolve_child(module_name, name)
    }

    /// `constant(name, toplevel)`: `::Name` when `toplevel`, else the name
    /// as the context resolves it.
    pub fn constant(
        &self,
        name: &str,
        toplevel: bool,
    ) -> Result<Option<Decomposed>, Box<RbsError>> {
        if toplevel {
            self.constant_env.toplevel(name)
        } else {
            self.constant_env.resolve(name)
        }
    }

    /// `annotated_constant(name)`.
    pub fn annotated_constant(&self, name: &TypeName) -> Option<Ty> {
        self.constant_types
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| t.clone())
    }

    /// `pin_local_variables(names)`: the entries to pin, each with its type
    /// as its enforced type. `None` names every variable.
    pub fn pin_local_variables(&self, names: Option<&[String]>) -> Table<LocalEntry> {
        let mut out = Table::default();
        for (name, (ty, enforced)) in self.local_variable_types.iter() {
            if names.is_none_or(|ns| ns.iter().any(|n| n == name)) && enforced.is_none() {
                out.insert(name, (ty.clone(), Some(ty.clone())));
            }
        }
        out
    }

    /// `unpin_local_variables(names)`.
    pub fn unpin_local_variables(&self, names: Option<&[String]>) -> TypeEnv<'a> {
        let mut out = Table::default();
        for (name, (ty, _)) in self.local_variable_types.iter() {
            if names.is_none_or(|ns| ns.iter().any(|n| n == name)) {
                out.insert(name, (ty.clone(), None));
            }
        }
        self.merge_locals(&out, &StructMap::new())
    }

    /// `subst(s)`: only local variables are substituted, as in Steep.
    pub fn subst(&self, s: &Substitution) -> TypeEnv<'a> {
        let locals = Table::new(
            self.local_variable_types
                .iter()
                .map(|(n, (t, e))| (n.to_string(), (t.subst(s), e.as_ref().map(|e| e.subst(s)))))
                .collect(),
        );
        self.update(Some(locals), None, None, None, None)
    }

    /// `join(*envs)`: the env after branches meet.
    pub fn join(&self, envs: &[TypeEnv<'a>]) -> TypeEnv<'a> {
        let mut names: Vec<String> = Vec::new();
        for env in envs {
            for k in env.local_variable_types.keys() {
                if !names.iter().any(|n| n == k) {
                    names.push(k.to_string());
                }
            }
        }
        let assignments: Vec<(String, Ty)> = names
            .into_iter()
            .map(|name| {
                let types = envs
                    .iter()
                    .map(|e| e.var(&name).unwrap_or(Ty::Nil))
                    .collect();
                (name, Ty::union(types))
            })
            .filter(|(name, ty)| self.var(name).as_ref() != Some(ty))
            .collect();

        let mut common: Vec<&'a Node> = match envs.first() {
            Some(e) => e.pure_method_calls.keys().collect(),
            None => Vec::new(),
        };
        for env in envs.iter().skip(1) {
            common.retain(|n| env.pure_method_calls.contains(n));
        }
        let mut pure = StructMap::new();
        for node in common {
            let types = envs
                .iter()
                .map(|e| {
                    let (call, ty) = e.pure_method_calls.get(node).expect("common pure node");
                    ty.clone().unwrap_or_else(|| call.return_type.clone())
                })
                .collect();
            let (call, _) = envs[0]
                .pure_method_calls
                .get(node)
                .expect("common pure node")
                .clone();
            pure.insert(node, (call, Some(Ty::union(types))));
        }
        self.assign_local_variables(&assignments)
            .merge_pure_calls(&pure)
            .with_ivars(self.joined_ivars(envs))
    }

    /// `add_pure_call(node, call, type)`.
    pub fn add_pure_call(
        &self,
        node: &'a Node,
        call: MethodCall<'a>,
        ty: Option<Ty>,
    ) -> TypeEnv<'a> {
        if let Some((c, _)) = self.pure_method_calls.get(node)
            && *c == call
        {
            return self.clone();
        }
        let mut update = self.pure_node_invalidation(&self.invalidated_pure_nodes(node));
        update.insert(node, (call, ty));
        self.merge_pure_calls(&update)
    }

    /// `replace_pure_call_type(node, type)`. Steep raises when the node is
    /// not a pure call; this answers `None`.
    pub fn replace_pure_call_type(&self, node: &'a Node, ty: Ty) -> Option<TypeEnv<'a>> {
        let (call, _) = self.pure_method_calls.get(node)?.clone();
        let mut calls = self.pure_method_calls.clone();
        calls.insert(node, (call, Some(ty)));
        Some(self.update(None, None, None, None, Some(calls)))
    }

    /// `invalidate_pure_node(node)`.
    pub fn invalidate_pure_node(&self, node: &Node) -> TypeEnv<'a> {
        self.merge_pure_calls(&self.pure_node_invalidation(&self.invalidated_pure_nodes(node)))
    }

    /// `pure_node_invalidation(nodes)`: each pure call among the nodes, with
    /// its refinement dropped.
    pub fn pure_node_invalidation(&self, nodes: &[&'a Node]) -> StructMap<'a, PureEntry<'a>> {
        let mut out = StructMap::new();
        for node in nodes {
            if let Some((call, _)) = self.pure_method_calls.get(node) {
                out.insert(node, (call.clone(), None));
            }
        }
        out
    }

    /// `invalidated_pure_nodes(node)`: the pure calls that contain `node`.
    pub fn invalidated_pure_nodes(&self, invalidated: &Node) -> Vec<&'a Node> {
        let mut out: Vec<&'a Node> = Vec::new();
        for pure in self.pure_method_calls.keys() {
            let descendants = self
                .pure_node_descendants
                .borrow_mut()
                .entry(node_key::id(pure))
                .or_insert_with(|| Rc::new(each_descendant_node(pure)))
                .clone();
            if descendants.iter().any(|d| node_key::same(d, invalidated))
                && !out.iter().any(|o| node_key::same(o, pure))
            {
                out.push(pure);
            }
        }
        out
    }

    /// `to_s`.
    pub fn to_s(&self, source: &str) -> String {
        let mut array = Vec::new();
        for (name, (ty, enforced)) in self.local_variable_types.iter() {
            match enforced {
                Some(e) => array.push(format!("{name}: {ty} <{e}>")),
                None => array.push(format!("{name}: {ty}")),
            }
        }
        for (name, ty) in self.instance_variable_types.iter() {
            array.push(format!("{name}: {ty}"));
        }
        for (name, ty) in self.global_types.iter() {
            array.push(format!("{name}: {ty}"));
        }
        for (name, ty) in &self.constant_types {
            array.push(format!("{}: {ty}", name.to_s()));
        }
        for (node, (call, ty)) in self.pure_method_calls.iter() {
            let text = node
                .expression()
                .and_then(|r| source.get(r.start..r.end))
                .unwrap_or("");
            let first = text.split_inclusive('\n').next().unwrap_or("");
            let ty = ty.clone().unwrap_or_else(|| call.return_type.clone());
            array.push(format!("`{first}`: {ty}"));
        }
        format!("{{ {} }}", array.join(", "))
    }
}

/// `Parser::AST::Node.new(:lvar, [name])`, which compares equal to every
/// read of the variable.
fn lvar_node(name: &str) -> Node {
    Node::new("lvar", vec![Value::Sym(name.to_string())], Map::none())
}

/// `local_variable_name?`: not starting with an uppercase or titlecase
/// letter, `@`, or `$`, and not one of the special names.
pub fn local_variable_name(name: &str) -> bool {
    match name.chars().next() {
        Some(c) if c.is_uppercase() || is_titlecase(c) || c == '@' || c == '$' => false,
        _ => !SPECIAL_LVAR_NAMES.contains(&name),
    }
}

/// The four titlecase letters of the Basic Multilingual Plane that
/// `char::is_uppercase` does not answer for.
fn is_titlecase(c: char) -> bool {
    matches!(c, '\u{01C5}' | '\u{01C8}' | '\u{01CB}' | '\u{01F2}')
        || ('\u{1F88}'..='\u{1F8F}').contains(&c)
        || ('\u{1F98}'..='\u{1F9F}').contains(&c)
        || ('\u{1FA8}'..='\u{1FAF}').contains(&c)
        || matches!(c, '\u{1FBC}' | '\u{1FCC}' | '\u{1FFC}')
}

/// `instance_variable_name?`: `@` followed by anything but `@`.
pub fn instance_variable_name(name: &str) -> bool {
    let mut cs = name.chars();
    cs.next() == Some('@') && cs.next().is_some_and(|c| c != '@')
}

/// `global_name?`.
pub fn global_name(name: &str) -> bool {
    name.starts_with('$')
}
