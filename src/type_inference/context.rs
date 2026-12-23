//! Steep's `TypeInference::Context` (`context.rb`): what TypeConstruction
//! knows about where it is: the method, block, loop, and module around
//! the node, `self`, the variable types, and the type variables in scope.
//!
//! The boundary: values TypeConstruction builds and reads. Nothing here
//! types a node or looks a declaration up, except `class_variables`,
//! which reads the module definition it was given.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use super::method_call::CallContext;
use super::type_env::TypeEnv;
use crate::method_name::MethodName;
use crate::rbs::ast::TypeName;
use crate::rbs::definition::{Definition, Method};
use crate::types::{Block, FreeVar, MethodType, Params, Substitution, Ty, TypeParam};

/// `MethodContext#forward_arg_type`: `true` for a method without a type,
/// or the params and block `...` forwards.
#[derive(Clone, Debug)]
// A method context holds one of these, so the size difference costs nothing
// worth a box.
#[allow(clippy::large_enum_variant)]
pub enum ForwardArgType {
    Untyped,
    Typed(Params, Option<Block>),
}

/// `Context::MethodContext`.
#[derive(Clone, Debug)]
pub struct MethodContext {
    pub name: Option<MethodName>,
    pub method: Option<std::sync::Arc<Method>>,
    pub method_type: Option<MethodType>,
    pub return_type: Option<Ty>,
    pub super_method: Option<std::sync::Arc<Method>>,
    pub forward_arg_type: Option<ForwardArgType>,
    pub block_param_name: Option<String>,
}

impl MethodContext {
    /// `block_type`.
    pub fn block_type(&self) -> Option<&Block> {
        self.method_type.as_ref().and_then(|m| m.block.as_deref())
    }

    /// `attribute_setter?`: the method name ends with `=`.
    pub fn attribute_setter(&self) -> bool {
        self.name
            .as_ref()
            .is_some_and(|n| n.method_name().ends_with('='))
    }
}

/// `Context::BlockContext`.
#[derive(Clone, Debug)]
pub struct BlockContext {
    pub body_type: Option<Ty>,
}

impl BlockContext {
    pub fn subst(&self, s: &Substitution) -> BlockContext {
        BlockContext {
            body_type: self.body_type.as_ref().map(|t| t.subst(s)),
        }
    }
}

/// `Context::BreakContext`.
#[derive(Clone, Debug)]
pub struct BreakContext {
    /// The type of a `@type break` annotation, which the value of a `break` is checked against.
    pub break_type: Option<Ty>,
    /// What the value of a `break` is typed with where no annotation gives a type.
    pub break_hint: Option<Ty>,
    pub next_type: Option<Ty>,
}

impl BreakContext {
    /// The context of the body of a loop with `hint`: a `break` gives the loop its value, and the
    /// value of a `next` is lost.
    pub fn of_loop(hint: Option<&Ty>) -> BreakContext {
        BreakContext {
            break_type: None,
            break_hint: hint.cloned(),
            next_type: None,
        }
    }

    pub fn subst(&self, s: &Substitution) -> BreakContext {
        let subst = |t: &Option<Ty>| t.as_ref().map(|t| t.subst(s));
        BreakContext {
            break_type: subst(&self.break_type),
            break_hint: subst(&self.break_hint),
            next_type: subst(&self.next_type),
        }
    }
}

/// `Context::ModuleContext`. The two method sets are mutable and shared,
/// as Steep adds to them through every construction that holds the same
/// context.
pub struct ModuleContext {
    pub instance_type: Ty,
    pub module_type: Ty,
    pub defined_instance_methods: RefCell<Vec<String>>,
    pub defined_module_methods: RefCell<Vec<String>>,
    pub nesting: crate::rbs::env::Context,
    pub implement_name: Option<crate::annotation::ImplementsModule>,
    pub class_name: TypeName,
    pub instance_definition: Option<std::sync::Arc<Definition>>,
    pub module_definition: Option<std::sync::Arc<Definition>>,
    class_variables: OnceCell<Option<Vec<(String, crate::rbs::ast::Type)>>>,
}

impl ModuleContext {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        instance_type: Ty,
        module_type: Ty,
        implement_name: Option<crate::annotation::ImplementsModule>,
        class_name: TypeName,
        instance_definition: Option<std::sync::Arc<Definition>>,
        module_definition: Option<std::sync::Arc<Definition>>,
        nesting: crate::rbs::env::Context,
    ) -> ModuleContext {
        ModuleContext {
            instance_type,
            module_type,
            defined_instance_methods: RefCell::new(Vec::new()),
            defined_module_methods: RefCell::new(Vec::new()),
            nesting,
            implement_name,
            class_name,
            instance_definition,
            module_definition,
            class_variables: OnceCell::new(),
        }
    }

    /// `class_variables`: the RBS types of the module definition's class
    /// variables. The factory converts them where they are used.
    pub fn class_variables(&self) -> Option<&[(String, crate::rbs::ast::Type)]> {
        self.class_variables
            .get_or_init(|| {
                self.module_definition.as_ref().map(|d| {
                    d.class_variables
                        .iter()
                        .map(|(k, v)| (k.clone(), v.ty.clone()))
                        .collect()
                })
            })
            .as_deref()
    }

    /// What `instance` and `class` are in the body of this module.
    pub fn instance_and_module_types(&self) -> (Ty, Ty) {
        (self.instance_type.clone(), self.module_type.clone())
    }

    /// `update(...)`: a new context with fresh method sets.
    pub fn update(&self) -> ModuleContextUpdate<'_> {
        ModuleContextUpdate {
            base: self,
            instance_type: None,
            module_type: None,
            implement_name: None,
            class_name: None,
            instance_definition: None,
            module_definition: None,
            nesting: None,
        }
    }

    /// `defined_instance_methods << name`.
    pub fn add_instance_method(&self, name: &str) {
        let mut s = self.defined_instance_methods.borrow_mut();
        if !s.iter().any(|n| n == name) {
            s.push(name.to_string());
        }
    }

    /// `defined_module_methods << name`.
    pub fn add_module_method(&self, name: &str) {
        let mut s = self.defined_module_methods.borrow_mut();
        if !s.iter().any(|n| n == name) {
            s.push(name.to_string());
        }
    }
}

/// The keyword arguments of `ModuleContext#update`; each `None` keeps the
/// current value.
pub struct ModuleContextUpdate<'m> {
    base: &'m ModuleContext,
    pub instance_type: Option<Ty>,
    pub module_type: Option<Ty>,
    pub implement_name: Option<Option<crate::annotation::ImplementsModule>>,
    pub class_name: Option<TypeName>,
    pub instance_definition: Option<Option<std::sync::Arc<Definition>>>,
    pub module_definition: Option<Option<std::sync::Arc<Definition>>>,
    pub nesting: Option<crate::rbs::env::Context>,
}

impl ModuleContextUpdate<'_> {
    pub fn build(self) -> ModuleContext {
        let b = self.base;
        ModuleContext::new(
            self.instance_type
                .unwrap_or_else(|| b.instance_type.clone()),
            self.module_type.unwrap_or_else(|| b.module_type.clone()),
            self.implement_name
                .unwrap_or_else(|| b.implement_name.clone()),
            self.class_name.unwrap_or_else(|| b.class_name.clone()),
            self.instance_definition
                .unwrap_or_else(|| b.instance_definition.clone()),
            self.module_definition
                .unwrap_or_else(|| b.module_definition.clone()),
            self.nesting.unwrap_or_else(|| b.nesting.clone()),
        )
    }
}

/// `Context::TypeVariableContext`: the type parameters in scope, inner
/// ones shadowing outer ones of the same name.
#[derive(Clone, Debug, Default)]
pub struct TypeVariableContext {
    pub type_params: Vec<TypeParam>,
    pub table: Vec<(String, TypeParam)>,
}

impl TypeVariableContext {
    pub fn new(
        type_params: Vec<TypeParam>,
        parent: Option<&TypeVariableContext>,
    ) -> TypeVariableContext {
        let mut table: Vec<(String, TypeParam)> =
            parent.map(|p| p.table.clone()).unwrap_or_default();
        for p in &type_params {
            match table.iter_mut().find(|(n, _)| *n == p.name) {
                Some(e) => e.1 = p.clone(),
                None => table.push((p.name.clone(), p.clone())),
            }
        }
        TypeVariableContext { type_params, table }
    }

    pub fn empty() -> TypeVariableContext {
        TypeVariableContext::new(Vec::new(), None)
    }

    /// `self[name]`: the upper bound. Steep raises (`fetch`) on an unknown
    /// name; this answers `None` for both.
    pub fn upper_bound(&self, name: &str) -> Option<Ty> {
        self.table
            .iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, p)| p.upper_bound.clone())
    }

    /// `upper_bounds`: the variables with an upper bound.
    pub fn upper_bounds(&self) -> Vec<(String, Ty)> {
        self.table
            .iter()
            .filter_map(|(n, p)| p.upper_bound.clone().map(|b| (n.clone(), b)))
            .collect()
    }
}

/// `TypeInference::Context`.
#[derive(Clone)]
pub struct Context<'a> {
    pub call_context: CallContext,
    pub method_context: Option<Rc<MethodContext>>,
    pub block_context: Option<BlockContext>,
    pub break_context: Option<BreakContext>,
    pub module_context: Rc<ModuleContext>,
    pub self_type: Ty,
    /// What `instance` is here. It is not always `module_context.instance_type`: a method of
    /// `def obj.foo` has the class of `obj`, and `class << self` the class it opens.
    pub instance_type: Ty,
    /// What `class` is here, by the same rule.
    pub class_type: Ty,
    pub type_env: TypeEnv<'a>,
    pub variable_context: Rc<TypeVariableContext>,
}

impl<'a> Context<'a> {
    /// `Context.new`. Steep raises when `self_type` holds `self`, which is
    /// a bug in the caller, so this panics there.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        method_context: Option<Rc<MethodContext>>,
        block_context: Option<BlockContext>,
        break_context: Option<BreakContext>,
        module_context: Rc<ModuleContext>,
        self_type: Ty,
        instance_type: Ty,
        class_type: Ty,
        type_env: TypeEnv<'a>,
        call_context: CallContext,
        variable_context: Rc<TypeVariableContext>,
    ) -> Context<'a> {
        assert!(
            !self_type.free_variables().contains(&FreeVar::SelfType),
            "Context#self_type cannot contain `self`"
        );
        Context {
            call_context,
            method_context,
            block_context,
            break_context,
            module_context,
            self_type,
            instance_type,
            class_type,
            type_env,
            variable_context,
        }
    }

    pub fn with_type_env(&self, type_env: TypeEnv<'a>) -> Context<'a> {
        Context {
            call_context: self.call_context.clone(),
            method_context: self.method_context.clone(),
            block_context: self.block_context.clone(),
            break_context: self.break_context.clone(),
            module_context: self.module_context.clone(),
            self_type: self.self_type.clone(),
            instance_type: self.instance_type.clone(),
            class_type: self.class_type.clone(),
            type_env,
            variable_context: self.variable_context.clone(),
        }
    }

    pub fn with_self_type(&self, self_type: Ty) -> Context<'a> {
        Context::new(
            self.method_context.clone(),
            self.block_context.clone(),
            self.break_context.clone(),
            self.module_context.clone(),
            self_type,
            self.instance_type.clone(),
            self.class_type.clone(),
            self.type_env.clone(),
            self.call_context.clone(),
            self.variable_context.clone(),
        )
    }

    pub fn with_block_context(&self, block_context: Option<BlockContext>) -> Context<'a> {
        Context {
            call_context: self.call_context.clone(),
            method_context: self.method_context.clone(),
            block_context,
            break_context: self.break_context.clone(),
            module_context: self.module_context.clone(),
            self_type: self.self_type.clone(),
            instance_type: self.instance_type.clone(),
            class_type: self.class_type.clone(),
            type_env: self.type_env.clone(),
            variable_context: self.variable_context.clone(),
        }
    }

    pub fn with_break_context(&self, break_context: Option<BreakContext>) -> Context<'a> {
        Context {
            call_context: self.call_context.clone(),
            method_context: self.method_context.clone(),
            block_context: self.block_context.clone(),
            break_context,
            module_context: self.module_context.clone(),
            self_type: self.self_type.clone(),
            instance_type: self.instance_type.clone(),
            class_type: self.class_type.clone(),
            type_env: self.type_env.clone(),
            variable_context: self.variable_context.clone(),
        }
    }

    pub fn with_method_context(&self, method_context: Option<Rc<MethodContext>>) -> Context<'a> {
        Context {
            call_context: self.call_context.clone(),
            method_context,
            block_context: self.block_context.clone(),
            break_context: self.break_context.clone(),
            module_context: self.module_context.clone(),
            self_type: self.self_type.clone(),
            instance_type: self.instance_type.clone(),
            class_type: self.class_type.clone(),
            type_env: self.type_env.clone(),
            variable_context: self.variable_context.clone(),
        }
    }

    pub fn with_module_context(&self, module_context: Rc<ModuleContext>) -> Context<'a> {
        Context {
            call_context: self.call_context.clone(),
            method_context: self.method_context.clone(),
            block_context: self.block_context.clone(),
            break_context: self.break_context.clone(),
            module_context,
            self_type: self.self_type.clone(),
            instance_type: self.instance_type.clone(),
            class_type: self.class_type.clone(),
            type_env: self.type_env.clone(),
            variable_context: self.variable_context.clone(),
        }
    }

    pub fn with_variable_context(&self, variable_context: Rc<TypeVariableContext>) -> Context<'a> {
        Context {
            call_context: self.call_context.clone(),
            method_context: self.method_context.clone(),
            block_context: self.block_context.clone(),
            break_context: self.break_context.clone(),
            module_context: self.module_context.clone(),
            self_type: self.self_type.clone(),
            instance_type: self.instance_type.clone(),
            class_type: self.class_type.clone(),
            type_env: self.type_env.clone(),
            variable_context,
        }
    }

    pub fn with_call_context(&self, call_context: CallContext) -> Context<'a> {
        Context {
            call_context,
            method_context: self.method_context.clone(),
            block_context: self.block_context.clone(),
            break_context: self.break_context.clone(),
            module_context: self.module_context.clone(),
            self_type: self.self_type.clone(),
            instance_type: self.instance_type.clone(),
            class_type: self.class_type.clone(),
            type_env: self.type_env.clone(),
            variable_context: self.variable_context.clone(),
        }
    }

    /// `factory`.
    pub fn factory(&self) -> &'a crate::types::Factory<'a> {
        self.type_env.constant_env.factory
    }
}
