//! `AST::Annotation::Collection`: the annotations of one node, by kind, with their types made
//! absolute in the node's module context (`Factory#absolute_type`).
//!
//! The boundary: lookups over annotations already attached to a node. Name resolution goes
//! through the environment's `TypeNameResolver`.

use super::{Annotation, AnnotationKind, ImplementsModule};
use crate::rbs::ast::TypeName;
use crate::rbs::env::Context;
use crate::rbs::resolver::TypeNameResolver;
use crate::rbs::types::map_type_name;
use crate::types::{Factory, MethodType, Ty};

#[derive(Clone)]
pub struct Collection<'a> {
    pub annotations: Vec<Annotation>,
    pub factory: &'a Factory<'a>,
    pub resolver: &'a TypeNameResolver,
    pub context: Context,
}

/// `Factory#absolute_type(type, context:)`: each name resolved in `context`, or made absolute
/// as written when it resolves to nothing.
pub fn absolute_type(
    factory: &Factory,
    resolver: &TypeNameResolver,
    ty: &Ty,
    context: &Context,
) -> Ty {
    let rbs = factory.type_1(ty);
    let rbs = map_type_name(&rbs, &mut |name| {
        resolver
            .resolve(name, context)
            .unwrap_or_else(|| name.absolute())
    });
    factory.ty(&rbs)
}

impl<'a> Collection<'a> {
    pub fn new(
        annotations: Vec<Annotation>,
        factory: &'a Factory<'a>,
        resolver: &'a TypeNameResolver,
        context: Context,
    ) -> Collection<'a> {
        Collection {
            annotations,
            factory,
            resolver,
            context,
        }
    }

    pub fn absolute_type(&self, ty: Option<&Ty>) -> Option<Ty> {
        ty.map(|t| absolute_type(self.factory, self.resolver, t, &self.context))
    }

    // Steep fills hashes by name and keeps one value per kind, so a later annotation replaces an
    // earlier one; each lookup takes the last.
    fn last<T>(&self, f: impl Fn(&AnnotationKind) -> Option<T>) -> Option<T> {
        self.annotations.iter().rev().find_map(|a| f(&a.kind))
    }

    /// Names in the order Steep's hash keeps them: first insertion.
    fn names<T: PartialEq + Clone>(&self, f: impl Fn(&AnnotationKind) -> Option<T>) -> Vec<T> {
        let mut out: Vec<T> = Vec::new();
        for a in &self.annotations {
            if let Some(n) = f(&a.kind)
                && !out.contains(&n)
            {
                out.push(n);
            }
        }
        out
    }

    /// `var_type(lvar:)`.
    pub fn lvar_type(&self, name: &str) -> Option<Ty> {
        let t = self.last(|k| match k {
            AnnotationKind::VarType { name: n, ty } if n == name => Some(ty.clone()),
            _ => None,
        });
        self.absolute_type(t.as_ref())
    }

    /// `var_type(ivar:)`.
    pub fn ivar_type(&self, name: &str) -> Option<Ty> {
        let t = self.last(|k| match k {
            AnnotationKind::IvarType { name: n, ty } if n == name => Some(ty.clone()),
            _ => None,
        });
        self.absolute_type(t.as_ref())
    }

    /// `var_type(const:)`.
    pub fn const_type(&self, name: &TypeName) -> Option<Ty> {
        let t = self.last(|k| match k {
            AnnotationKind::ConstType { name: n, ty } if n == name => Some(ty.clone()),
            _ => None,
        });
        self.absolute_type(t.as_ref())
    }

    /// `method_type(name)`.
    pub fn method_type(&self, name: &str) -> Option<MethodType> {
        let m = self.last(|k| match k {
            AnnotationKind::MethodType { name: n, ty } if n == name => Some((**ty).clone()),
            _ => None,
        })?;
        Some(m.map_type(&mut |t| absolute_type(self.factory, self.resolver, t, &self.context)))
    }

    fn typed(&self, pick: fn(&AnnotationKind) -> Option<&Ty>) -> Option<Ty> {
        let t = self.last(|k| pick(k).cloned());
        self.absolute_type(t.as_ref())
    }

    pub fn block_type(&self) -> Option<Ty> {
        self.typed(|k| match k {
            AnnotationKind::BlockType(t) => Some(t),
            _ => None,
        })
    }

    pub fn return_type(&self) -> Option<Ty> {
        self.typed(|k| match k {
            AnnotationKind::ReturnType(t) => Some(t),
            _ => None,
        })
    }

    pub fn self_type(&self) -> Option<Ty> {
        self.typed(|k| match k {
            AnnotationKind::SelfType(t) => Some(t),
            _ => None,
        })
    }

    pub fn instance_type(&self) -> Option<Ty> {
        self.typed(|k| match k {
            AnnotationKind::InstanceType(t) => Some(t),
            _ => None,
        })
    }

    pub fn module_type(&self) -> Option<Ty> {
        self.typed(|k| match k {
            AnnotationKind::ModuleType(t) => Some(t),
            _ => None,
        })
    }

    pub fn break_type(&self) -> Option<Ty> {
        self.typed(|k| match k {
            AnnotationKind::BreakType(t) => Some(t),
            _ => None,
        })
    }

    /// The annotation `return_type_annotation` and the like read: the last of its kind.
    pub fn annotation_of(&self, class_name: &str) -> Option<&Annotation> {
        self.annotations
            .iter()
            .rev()
            .find(|a| a.kind.class_name() == class_name)
    }

    /// `var_type_annotations[name]`.
    pub fn var_type_annotation(&self, name: &str) -> Option<&Annotation> {
        self.annotations
            .iter()
            .rev()
            .find(|a| matches!(&a.kind, AnnotationKind::VarType { name: n, .. } if n == name))
    }

    /// `ivar_type_annotations[name]`.
    pub fn ivar_type_annotation(&self, name: &str) -> Option<&Annotation> {
        self.annotations
            .iter()
            .rev()
            .find(|a| matches!(&a.kind, AnnotationKind::IvarType { name: n, .. } if n == name))
    }

    pub fn implement_module_annotation(&self) -> Option<&ImplementsModule> {
        self.annotations.iter().rev().find_map(|a| match &a.kind {
            AnnotationKind::Implements(m) => Some(m),
            _ => None,
        })
    }

    /// `lvar_types`: every `@type var`, in the order the names first appear.
    pub fn lvar_types(&self) -> Vec<(String, Ty)> {
        self.names(|k| match k {
            AnnotationKind::VarType { name, .. } => Some(name.clone()),
            _ => None,
        })
        .into_iter()
        .map(|n| {
            let t = self.lvar_type(&n).expect("annotated");
            (n, t)
        })
        .collect()
    }

    /// `ivar_types`.
    pub fn ivar_types(&self) -> Vec<(String, Ty)> {
        self.names(|k| match k {
            AnnotationKind::IvarType { name, .. } => Some(name.clone()),
            _ => None,
        })
        .into_iter()
        .map(|n| {
            let t = self.ivar_type(&n).expect("annotated");
            (n, t)
        })
        .collect()
    }

    /// `const_types`.
    pub fn const_types(&self) -> Vec<(TypeName, Ty)> {
        self.names(|k| match k {
            AnnotationKind::ConstType { name, .. } => Some(name.clone()),
            _ => None,
        })
        .into_iter()
        .map(|n| {
            let t = self.const_type(&n).expect("annotated");
            (n, t)
        })
        .collect()
    }

    /// `method_type_annotations.keys`.
    pub fn method_type_names(&self) -> Vec<String> {
        self.names(|k| match k {
            AnnotationKind::MethodType { name, .. } => Some(name.clone()),
            _ => None,
        })
    }

    pub fn instance_dynamics(&self) -> Vec<String> {
        self.annotations
            .iter()
            .flat_map(|a| match &a.kind {
                AnnotationKind::Dynamic(ns) => ns
                    .iter()
                    .filter(|n| n.instance_method())
                    .map(|n| n.name.clone())
                    .collect(),
                _ => Vec::new(),
            })
            .collect()
    }

    pub fn module_dynamics(&self) -> Vec<String> {
        self.annotations
            .iter()
            .flat_map(|a| match &a.kind {
                AnnotationKind::Dynamic(ns) => ns
                    .iter()
                    .filter(|n| n.module_method())
                    .map(|n| n.name.clone())
                    .collect(),
                _ => Vec::new(),
            })
            .collect()
    }

    /// `merge_block_annotations`: this node's annotations but its block and break types, then
    /// the block's.
    pub fn merge_block_annotations(&self, other: &Collection<'a>) -> Collection<'a> {
        let mut annotations: Vec<Annotation> = self
            .annotations
            .iter()
            .filter(|a| {
                !matches!(
                    a.kind,
                    AnnotationKind::BlockType(_) | AnnotationKind::BreakType(_)
                )
            })
            .cloned()
            .collect();
        annotations.extend(other.annotations.iter().cloned());
        Collection::new(
            annotations,
            self.factory,
            self.resolver,
            self.context.clone(),
        )
    }

    pub fn any(&self, f: impl Fn(&Annotation) -> bool) -> bool {
        self.annotations.iter().any(f)
    }

    pub fn size(&self) -> usize {
        self.annotations.len()
    }

    pub fn include(&self, a: &Annotation) -> bool {
        // `Annotation#==` compares the kind and the type, not the location.
        self.annotations.iter().any(|x| x.kind == a.kind)
    }
}
