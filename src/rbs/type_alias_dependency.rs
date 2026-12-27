//! `RBS::TypeAliasDependency` of the rbs gem 4.3.0: which type aliases
//! stand for themselves through unions, intersections, and optionals only
//! (`type a = b | Integer`, `type b = a`), which no type can satisfy.
//!
//! It reads the alias declarations of an `Environment`; an alias reached
//! inside any other type (a class argument, a tuple, a proc) is no edge.

use crate::hashed::{HashMap, HashSet};

use super::ast::{Decl, Type, TypeKind, TypeName};
use super::env::Environment;
use super::types;

pub struct TypeAliasDependency {
    /// Each alias and the aliases its body names directly, in the
    /// environment's order.
    direct: HashMap<TypeName, Vec<TypeName>>,
}

impl TypeAliasDependency {
    pub fn new(env: &Environment) -> TypeAliasDependency {
        let mut direct = HashMap::default();
        for (name, entry) in env.type_alias_decls.iter() {
            let Decl::TypeAlias { ty, .. } = entry.decl.as_ref() else {
                continue;
            };
            let mut deps = Vec::new();
            direct_dependency(env, ty, &mut deps);
            direct.insert(name.clone(), deps);
        }
        TypeAliasDependency { direct }
    }

    /// `circular_definition?`: whether the alias reaches itself through at
    /// least one edge. The gem builds the whole transitive closure for
    /// this; a search from the one alias gives the same answer.
    pub fn circular_definition(&self, env: &Environment, alias_name: &TypeName) -> bool {
        let start = env.normalize_type_name(alias_name);
        let mut seen: HashSet<&TypeName> = HashSet::default();
        let mut todo: Vec<&TypeName> = self.direct.get(&start).into_iter().flatten().collect();
        while let Some(n) = todo.pop() {
            if *n == start {
                return true;
            }
            if seen.insert(n) {
                todo.extend(self.direct.get(n).into_iter().flatten());
            }
        }
        false
    }
}

fn direct_dependency(env: &Environment, t: &Type, out: &mut Vec<TypeName>) {
    match &t.kind {
        TypeKind::Union(_) | TypeKind::Intersection(_) | TypeKind::Optional(_) => {
            for c in types::each_type(t) {
                direct_dependency(env, c, out);
            }
        }
        TypeKind::Alias { name, .. } => {
            let n = env.normalize_type_name(name);
            if !out.contains(&n) {
                out.push(n);
            }
        }
        _ => {}
    }
}
