//! Steep's `TypeConstruction` (`type_construction.rb`): the type checker
//! proper. It walks a source's tree, gives each node a type in a `Typing`,
//! and adds the `Ruby::*` diagnostics in the order Steep adds them.
//!
//! The port keeps Steep's methods and their order of checks, split by area:
//! this file holds the construction value, its contexts (`for_new_method`,
//! `for_module`, `for_class`, `for_sclass`, `for_branch`), and the entry
//! `type_check` (Steep's `TypeCheckService.type_check`); `synthesize.rs`
//! the node case; `send.rs` calls; `block.rs` blocks and lambdas;
//! `assign.rs` assignments and constants; `collections.rs` arrays, tuples,
//! hashes and records; `helpers.rs` the rest.
//!
//! The boundary: it reads declarations through `EnvHierarchy` and the
//! constant resolver, and writes only the `Typing`. Parsing, ignore
//! comments, and the severity a project gives each diagnostic are the
//! caller's (`check.rs`). Nodes Steep makes with `updated` live in the
//! `Subtyping`'s arena, so the typing can key them by address.

mod assign;
mod block;
pub mod checker;
mod collections;
pub mod debug;
mod helpers;
mod ivar_flow;
mod send;
mod synthesize;

use std::cell::RefCell;
use std::rc::Rc;

use crate::annotation::{Collection, ImplementsModule};
use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::interface::EnvHierarchy;
use crate::method_name::MethodName;
use crate::rbs::ast::TypeName;
use crate::rbs::definition::Definition;
use crate::rbs::env::{Context as Nesting, context_push};
use crate::rbs::resolver::{ConstantResolver, TypeNameResolver};
use crate::ruby::ast::Node;
use crate::ruby::source::Source;
use crate::type_inference::constant_env::ConstantEnv;
use crate::type_inference::context::{
    BreakContext, Context, MethodContext, ModuleContext, TypeVariableContext,
};
use crate::type_inference::method_call::CallContext;
use crate::type_inference::method_params::{MethodParams, ParamKind};
use crate::type_inference::node_arena::NodeArena;
use crate::type_inference::type_env::{SPECIAL_LVAR_NAMES, TypeEnv};
use crate::type_inference::type_env_builder::{self, Command};
use crate::types::builtin::{BASIC_OBJECT, MODULE, OBJECT};
use crate::types::subtyping::Check;
use crate::types::subtyping::cache::Cache;
use crate::types::{Factory, MethodType, NameKind, Ty};
use crate::typing::{NodeType, Typing};

/// `ANONYMOUS_BLOCK_PASSABLE_LVAR`: the variable an anonymous `&` block
/// parameter is kept in; no Ruby variable can be named so.
pub const ANONYMOUS_BLOCK_PASSABLE_LVAR: &str = "*block";

/// What Steep's `subtyping` argument carries besides the check itself: the
/// hierarchy with its definition builder, the factory, the type name
/// resolver, and the arena for nodes the checker makes. One can serve
/// every file of a project; its borrow shortens to each file's.
pub struct Subtyping<'a> {
    pub hierarchy: &'a EnvHierarchy<'a>,
    pub factory: Factory<'a>,
    pub names: TypeNameResolver,
    pub nodes: NodeArena,
}

impl<'a> Subtyping<'a> {
    pub fn new(hierarchy: &'a EnvHierarchy<'a>) -> Subtyping<'a> {
        Subtyping {
            hierarchy,
            factory: Factory::new(hierarchy),
            names: TypeNameResolver::build(hierarchy.env),
            nodes: NodeArena::new(),
        }
    }
}

/// What every construction of one file shares. The subtyping check lives
/// here rather than in `Subtyping` because a `RefCell` would pin its
/// lifetime to the project's, and each file's nodes live shorter; a check
/// per file answers the same, only with a colder cache.
pub struct Shared<'a> {
    pub sub: &'a Subtyping<'a>,
    pub check: RefCell<Check<'a>>,
    pub source: &'a Source,
    pub constant_resolver: &'a ConstantResolver<'a>,
}

/// `TypeConstruction`. Cloning is cheap: the context is shared until a
/// construction makes a new one, as Steep's immutable values are.
#[derive(Clone)]
pub struct TypeConstruction<'c, 'a> {
    pub shared: &'c Shared<'a>,
    pub annotations: Rc<Collection<'a>>,
    pub typing: Typing<'a>,
    pub context: Rc<Context<'a>>,
}

/// `TypeConstruction::Pair`. The type is a `NodeType` because Steep's
/// `Logic::Env` is a type there, carried by `and`, `or`, and
/// `block_given?`.
#[derive(Clone)]
pub struct Pair<'c, 'a> {
    pub ty: NodeType<'a>,
    pub constr: TypeConstruction<'c, 'a>,
}

impl<'c, 'a> Pair<'c, 'a> {
    pub fn new(ty: Ty, constr: TypeConstruction<'c, 'a>) -> Pair<'c, 'a> {
        Pair {
            ty: NodeType::Plain(ty),
            constr,
        }
    }

    /// The value type; a `Logic::Env` gives its `type`.
    pub fn ty(&self) -> Ty {
        self.ty.ty().clone()
    }

    /// `with(type:)`.
    pub fn with_type(self, ty: Ty) -> Pair<'c, 'a> {
        Pair::new(ty, self.constr)
    }

    /// `with(constr:)`.
    pub fn with_constr(self, constr: TypeConstruction<'c, 'a>) -> Pair<'c, 'a> {
        Pair {
            ty: self.ty,
            constr,
        }
    }

    /// `+`: a bottom type wins over the pair that follows.
    pub fn plus(self, other: Pair<'c, 'a>) -> Pair<'c, 'a> {
        if matches!(self.ty.ty(), Ty::Bot) {
            Pair {
                ty: self.ty,
                constr: other.constr,
            }
        } else {
            other
        }
    }

    pub fn context(&self) -> Rc<Context<'a>> {
        self.constr.context.clone()
    }
}

/// `TypeCheckService.type_check(source:, subtyping:, constant_resolver:,
/// cursor:)`: the typing of one parsed source. The root module context is
/// `Object`, or the class a top-level `@type self` annotation names.
pub fn type_check<'a>(
    source: &'a Source,
    sub: &'a Subtyping<'a>,
    constant_resolver: &'a ConstantResolver<'a>,
    cursor: Option<usize>,
) -> Typing<'a> {
    type_check_with_cache(
        source,
        sub,
        constant_resolver,
        cursor,
        &mut Cache::default(),
    )
}

/// `type_check` with the subtyping cache of the check Steep keeps per target in a worker
/// (`SignatureService::LoadedStatus#subtyping`), which every file of that worker and target
/// shares: a relation an earlier file settled is not checked again, and draws no fresh type
/// variables again. The cache comes back in `cache`; a panic loses what this file added.
pub fn type_check_with_cache<'a>(
    source: &'a Source,
    sub: &'a Subtyping<'a>,
    constant_resolver: &'a ConstantResolver<'a>,
    cursor: Option<usize>,
    cache: &mut Cache,
) -> Typing<'a> {
    type_check_with_cursors(
        source,
        sub,
        constant_resolver,
        cursor.into_iter().collect(),
        cache,
    )
}

/// `type_check_with_cache` with several cursors, whose contexts the typing's
/// `cursor_context().context_of(n)` answers: one check where Steep needs one per
/// cursor.
pub fn type_check_with_cursors<'a>(
    source: &'a Source,
    sub: &'a Subtyping<'a>,
    constant_resolver: &'a ConstantResolver<'a>,
    cursors: Vec<usize>,
    cache: &mut Cache,
) -> Typing<'a> {
    if crate::narrow_ivars::enabled() {
        crate::narrow_ivars::flow::start_file(source.node.as_deref());
    }
    let mut check = Check::new(sub.hierarchy);
    check.cache = std::mem::take(cache);
    let shared = Shared {
        sub,
        check: RefCell::new(check),
        source,
        constant_resolver,
    };
    let factory = &sub.factory;
    let annotations = source.annotations(source.node.as_deref(), factory, &sub.names, None);
    let (module_name, module_type, instance_type) = match annotations.self_type() {
        Some(
            ref t @ Ty::Name {
                kind: NameKind::Instance,
                ref name,
                ..
            },
        ) => (name.clone(), Ty::singleton(name.clone()), t.clone()),
        Some(
            ref t @ Ty::Name {
                kind: NameKind::Singleton,
                ref name,
                ..
            },
        ) => (name.clone(), t.clone(), t.clone()),
        _ => (
            OBJECT.module_name(),
            OBJECT.module_type(),
            OBJECT.instance_type(vec![]),
        ),
    };
    let definitions = &sub.hierarchy.definitions;
    let definition = definitions.build_instance(&module_name).ok();

    let const_env = Rc::new(ConstantEnv::new(factory, None, constant_resolver));
    let type_env = type_env_builder::build(
        vec![
            Some(Command::ImportConstantAnnotations {
                annotations: &annotations,
            }),
            Some(Command::ImportGlobalDeclarations {
                factory,
                environment: sub.hierarchy.env,
            }),
            Some(Command::ImportInstanceVariableDefinition {
                definition: definition.as_deref(),
                factory,
            }),
            Some(Command::ImportInstanceVariableAnnotations {
                annotations: &annotations,
                merge: false,
            }),
            Some(Command::ImportLocalVariableAnnotations {
                annotations: &annotations,
                merge: false,
                on_duplicate: None,
            }),
        ],
        TypeEnv::new(const_env),
    );
    let module_context = ModuleContext::new(
        instance_type.clone(),
        module_type.clone(),
        None,
        module_name.clone(),
        definitions.build_instance(&module_name).ok(),
        definitions.build_singleton(&module_name).ok(),
        None,
    );
    let context = Rc::new(Context::new(
        None,
        None,
        None,
        Rc::new(module_context),
        instance_type.clone(),
        instance_type,
        module_type,
        type_env,
        CallContext::TopLevel,
        Rc::new(TypeVariableContext::empty()),
    ));
    // Steep counts the root range in characters because its node positions are characters;
    // scarp's node positions are bytes of the text, so the root range is too, or a cursor past a
    // multibyte character would fall outside it and every narrower range with it.
    let size = source.text.len();
    let typing = Typing::with_cursors(size, Some(context.clone()), cursors);
    if let Some(node) = source.node.as_deref() {
        let construction = TypeConstruction {
            shared: &shared,
            annotations: Rc::new(annotations),
            typing: typing.clone(),
            context,
        };
        construction.synthesize(node, None, false);
    }
    *cache = shared.check.into_inner().cache;
    typing
}

impl<'c, 'a> TypeConstruction<'c, 'a> {
    pub fn factory(&self) -> &'a Factory<'a> {
        &self.shared.sub.factory
    }

    pub fn hierarchy(&self) -> &'a EnvHierarchy<'a> {
        self.shared.sub.hierarchy
    }

    pub fn source(&self) -> &'a Source {
        self.shared.source
    }

    pub fn module_context(&self) -> &Rc<ModuleContext> {
        &self.context.module_context
    }

    pub fn method_context(&self) -> Option<&Rc<MethodContext>> {
        self.context.method_context.as_ref()
    }

    /// `method_context!`: `method_context or raise`. A `super` outside a
    /// method (in a `define_method` block of a class body) reaches it with
    /// none, and Steep's bare `raise` becomes an `UnexpectedError` of an
    /// empty `RuntimeError` on the node `synthesize` was typing, so this
    /// raises the same way instead of reporting the `super` as untyped.
    pub fn method_context_or_raise(&self) -> &Rc<MethodContext> {
        self.method_context()
            .unwrap_or_else(|| Self::raise_runtime_error(""))
    }

    /// `block_context!`: `block_context or raise`.
    pub fn block_context_or_raise(&self) -> &crate::type_inference::context::BlockContext {
        self.context
            .block_context
            .as_ref()
            .unwrap_or_else(|| Self::raise_runtime_error(""))
    }

    /// Ruby's `raise "message"` (a `RuntimeError`) inside the type checker,
    /// which the nearest `synthesize` reports as an `UnexpectedError`.
    pub fn raise_runtime_error(message: &str) -> ! {
        Unexpected {
            message: message.to_string(),
            class: "RuntimeError".to_string(),
        }
        .raise()
    }

    pub fn self_type(&self) -> &Ty {
        &self.context.self_type
    }

    pub fn type_env(&self) -> &TypeEnv<'a> {
        &self.context.type_env
    }

    /// `nesting`.
    pub fn nesting(&self) -> Nesting {
        self.module_context().nesting.clone()
    }

    /// Keeps a node the checker made, for as long as the typing.
    pub fn alloc(&self, node: Node) -> &'a Node {
        self.shared.sub.nodes.alloc(node)
    }

    /// `source.annotations(block: node, factory:, context: nesting)`.
    pub fn annotations_of(&self, node: Option<&Node>, nesting: Nesting) -> Collection<'a> {
        self.source()
            .annotations(node, self.factory(), &self.shared.sub.names, nesting)
    }

    fn with_parts(
        &self,
        annotations: Rc<Collection<'a>>,
        context: Context<'a>,
    ) -> TypeConstruction<'c, 'a> {
        TypeConstruction {
            shared: self.shared,
            annotations,
            typing: self.typing.clone(),
            context: Rc::new(context),
        }
    }

    /// `typing.cursor_context.set_node_context(node, context)` and then `set_body_context`, as
    /// Steep calls them on entering a definition. Only a check with a cursor reads them: the
    /// self type `--format=json` reports at a receiverless call.
    pub fn set_cursor_contexts(&self, node: &Node) {
        let mut cursor = self.typing.cursor_context();
        cursor.set_node_context(node, self.context.clone());
        // `None` is a node Steep raises on; a cursor check of such a file is not asked for.
        let _ = cursor.set_body_context(node, self.context.clone());
    }

    /// `typing.cursor_context.set_body_context(node, context)`, as a block's construction calls it.
    pub fn set_cursor_body_context(&self, node: &Node) {
        let _ = self
            .typing
            .cursor_context()
            .set_body_context(node, self.context.clone());
    }

    /// `with_new_typing(typing)`.
    pub fn with_new_typing(&self, typing: Typing<'a>) -> TypeConstruction<'c, 'a> {
        TypeConstruction {
            typing,
            ..self.clone()
        }
    }

    /// `with(context:)`.
    pub fn with_context(&self, context: Context<'a>) -> TypeConstruction<'c, 'a> {
        TypeConstruction {
            context: Rc::new(context),
            ..self.clone()
        }
    }

    /// `update_type_env { env }`.
    pub fn update_type_env(&self, env: TypeEnv<'a>) -> TypeConstruction<'c, 'a> {
        self.with_context(self.context.with_type_env(env))
    }

    /// `with_child_typing`.
    pub fn with_child_typing(&self) -> TypeConstruction<'c, 'a> {
        self.with_new_typing(self.typing.new_child())
    }

    /// `save_typing`: writes the child typing into its parent and goes on
    /// with the parent.
    pub fn save_typing(&self) -> TypeConstruction<'c, 'a> {
        self.save();
        self.with_new_typing(
            self.typing
                .parent()
                .expect("save_typing of a root typing")
                .clone(),
        )
    }

    /// `typing.save!`. Steep raises when the parent changed since the child
    /// was made, which is a bug in the construction; so does this.
    pub fn save(&self) {
        if let Err(e) = self.typing.save() {
            panic!("{e}");
        }
    }

    pub fn add_error(&self, error: RubyDiagnostic) {
        self.typing.add_error(error);
    }

    /// The upper bounds of the variable context, as the check takes them.
    pub fn upper_bounds(&self) -> Vec<(String, Option<Ty>)> {
        self.context
            .variable_context
            .upper_bounds()
            .into_iter()
            .map(|(n, t)| (n, Some(t)))
            .collect()
    }

    /// `checker.push_variable_bounds(variable_context.upper_bounds) { ... }`
    /// around `f`; the check is borrowed only inside each relation, so the
    /// push and the pop are made apart.
    pub fn with_bounds<R>(&self, f: impl FnOnce() -> R) -> R {
        let _bounds = BoundsGuard::push(&self.shared.check, self.upper_bounds());
        f()
    }

    fn method_definition_method_type(
        &self,
        definition: Option<&std::sync::Arc<Definition>>,
        method_name: &str,
    ) -> Option<MethodType> {
        let method = definition?
            .methods
            .get_by(method_name.to_string().as_str())?;
        let mut types = method.method_types().map(|t| self.factory().method_type(t));
        let first = types.next()?;
        Some(types.fold(first, |a, b| a.unify_overload(&b)))
    }

    /// `method_instance_and_class_types(self_type)`: what `instance` and `class` are in a method
    /// whose `self` is `self_type`. They are the context's, but for `def obj.foo` with an object
    /// of another class.
    fn method_instance_and_class_types(&self, self_type: Option<&Ty>) -> (Ty, Ty) {
        let (instance, class) = (&self.context.instance_type, &self.context.class_type);
        if let Some(t) = self_type.filter(|t| *t != instance && *t != class)
            && let Some(instance) = self.instance_type_of(t)
            && let Some(class) = self.singleton_type(t)
        {
            return (instance, class);
        }
        (instance.clone(), class.clone())
    }

    /// `for_new_method(method_name, node, args:, self_type:, definition:)`.
    pub fn for_new_method(
        &self,
        method_name: &str,
        node: &'a Node,
        self_type: Option<Ty>,
        definition: Option<std::sync::Arc<Definition>>,
    ) -> TypeConstruction<'c, 'a> {
        let annots = self.annotations_of(Some(node), self.nesting());
        let (instance_type, class_type) = self.method_instance_and_class_types(self_type.as_ref());
        // The annotations of the method are tested with its own `instance` and `class`.
        let method_constr = self.with_context(Context {
            instance_type: instance_type.clone(),
            class_type: class_type.clone(),
            ..(*self.context).clone()
        });
        let definition_method_type =
            self.method_definition_method_type(definition.as_ref(), method_name);
        let annotation_method_type = self.annotations.method_type(method_name);
        let method_type = annotation_method_type.or(definition_method_type);

        if method_type.is_none() {
            match &definition {
                Some(d) => self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::UndeclaredMethodDefinition {
                        method_name: method_name.to_string(),
                        type_name: d.type_name.clone(),
                    },
                )),
                None => self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::MethodDefinitionInUndeclaredModule {
                        method_name: method_name.to_string(),
                    },
                )),
            }
        }

        if let (Some(annotation_return_type), Some(mt)) = (annots.return_type(), &method_type) {
            let result = method_constr.check_relation0(&annotation_return_type, &mt.ty.return_type);
            if result.failure() {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::MethodReturnTypeAnnotationMismatch {
                        method_type: mt.ty.return_type.clone(),
                        annotation_type: annotation_return_type.clone(),
                        result,
                    },
                ));
            }
        }

        let this_method = definition
            .as_ref()
            .and_then(|d| d.methods.get_by(method_name.to_string().as_str()).cloned());
        let super_method = this_method.as_ref().and_then(|m| {
            if self.module_context().class_name == *m.defined_in() {
                m.super_method.clone()
            } else {
                Some(m.clone())
            }
        });

        let variable_context = match (&definition, &method_type) {
            (Some(_), Some(mt)) => Rc::new(TypeVariableContext::new(
                mt.type_params.clone(),
                Some(&self.context.variable_context),
            )),
            _ => self.context.variable_context.clone(),
        };

        let method_params = match &method_type {
            Some(mt) => MethodParams::build(node, mt),
            None => MethodParams::empty(node),
        };

        let mut block_param_name = None;
        for param in method_params.each_param() {
            if let ParamKind::Block { .. } = param.kind {
                block_param_name = Some(
                    param
                        .name
                        .clone()
                        .unwrap_or_else(|| ANONYMOUS_BLOCK_PASSABLE_LVAR.to_string()),
                );
            }
        }

        let return_type = annots
            .return_type()
            .or_else(|| method_type.as_ref().map(|m| m.ty.return_type.clone()))
            .unwrap_or(Ty::Any);
        let method_context = MethodContext {
            name: Some(match &self_type {
                Some(Ty::Name {
                    kind: NameKind::Singleton,
                    ..
                }) => MethodName::Singleton {
                    type_name: self.module_context().class_name.clone(),
                    method_name: method_name.to_string(),
                },
                _ => MethodName::Instance {
                    type_name: self.module_context().class_name.clone(),
                    method_name: method_name.to_string(),
                },
            }),
            method: this_method,
            method_type: method_type.clone(),
            return_type: Some(return_type),
            super_method,
            forward_arg_type: method_params.forward_arg_type.clone(),
            block_param_name,
        };

        let mut local_variable_types: Vec<(String, Ty)> = Vec::new();
        for param in method_params.each_param() {
            let entry = match &param.name {
                Some(n) if !SPECIAL_LVAR_NAMES.contains(&n.as_str()) => Some(n.clone()),
                Some(_) => None,
                None if matches!(param.kind, ParamKind::Block { .. }) => {
                    Some(ANONYMOUS_BLOCK_PASSABLE_LVAR.to_string())
                }
                None => None,
            };
            if let Some(n) = entry {
                match local_variable_types.iter_mut().find(|(k, _)| *k == n) {
                    Some(e) => e.1 = param.var_type(),
                    None => local_variable_types.push((n, param.var_type())),
                }
            }
        }
        let type_env = self
            .type_env()
            .assign_local_variables(&local_variable_types);

        let factory = self.factory();
        let type_env = {
            let on_duplicate = |name: &str, original: &Ty, annotated: &Ty| {
                if method_params.has_param(Some(name)) {
                    let param = method_params.get(Some(name)).expect("param");
                    if let Some(result) = method_constr.no_subtyping(original, annotated) {
                        let relation = relation_of(&result);
                        self.add_error(RubyDiagnostic::new(
                            param.node,
                            Kind::IncompatibleAnnotation {
                                var_name: name.to_string(),
                                result,
                                relation,
                            },
                        ));
                    }
                }
            };
            type_env_builder::build(
                vec![
                    Some(Command::ImportLocalVariableAnnotations {
                        annotations: &annots,
                        merge: true,
                        on_duplicate: Some(Box::new(on_duplicate)),
                    }),
                    Some(Command::ImportInstanceVariableDefinition {
                        definition: definition.as_deref(),
                        factory,
                    }),
                    Some(Command::ImportInstanceVariableAnnotations {
                        annotations: &annots,
                        merge: true,
                    }),
                ],
                type_env,
            )
        };

        for error in &method_params.errors {
            self.add_error(error.clone());
        }

        let call_context = match &self_type {
            Some(Ty::Name {
                kind: NameKind::Singleton,
                ..
            }) => CallContext::Method(MethodName::Singleton {
                type_name: self.module_context().class_name.clone(),
                method_name: method_name.to_string(),
            }),
            Some(Ty::Name {
                kind: NameKind::Instance,
                ..
            })
            | Some(Ty::Intersection(_)) => CallContext::Method(MethodName::Instance {
                type_name: self.module_context().class_name.clone(),
                method_name: method_name.to_string(),
            }),
            // `def obj.foo` where the type of `obj` names no class or module, `untyped` included.
            _ => CallContext::Unknown,
        };

        let new_self = annots
            .self_type()
            .or(self_type)
            .unwrap_or_else(|| self.self_type().clone());
        let context = Context::new(
            Some(Rc::new(method_context)),
            None,
            None,
            self.module_context().clone(),
            new_self,
            instance_type,
            class_type,
            type_env,
            call_context,
            variable_context,
        );
        self.with_parts(Rc::new(annots), context)
    }

    /// `implement_module(module_name:, super_name:, annotations:)`.
    fn implement_module(
        &self,
        module_name: Option<&TypeName>,
        super_name: Option<&TypeName>,
        annotations: &Collection<'a>,
    ) -> Option<ImplementsModule> {
        let env = self.hierarchy().env;
        if let Some(annotation) = annotations.implement_module_annotation() {
            let absolute = self.absolute_name(&annotation.name)?;
            if env.module_name(&absolute) {
                Some(ImplementsModule {
                    name: absolute,
                    args: annotation.args.clone(),
                })
            } else {
                None
            }
        } else {
            let name = module_name.or(super_name)?;
            if env.module_name(name) {
                let definition = self.raise_on(self.hierarchy().definitions.build_instance(name));
                Some(ImplementsModule {
                    name: name.clone(),
                    args: definition.type_param_names(),
                })
            } else {
                None
            }
        }
    }

    /// `default_module_context(implement_module_name, nesting:)`.
    fn default_module_context(
        &self,
        implement: Option<&ImplementsModule>,
        nesting: Nesting,
    ) -> ModuleContext {
        match implement {
            Some(implement) => {
                let module_name = self
                    .shared
                    .sub
                    .names
                    .resolve(&implement.name, &nesting)
                    .unwrap_or_else(|| implement.name.clone());
                let module_args = implement.args.iter().map(|a| Ty::var(a)).collect();
                let definitions = &self.hierarchy().definitions;
                ModuleContext::new(
                    Ty::instance(module_name.clone(), module_args),
                    Ty::singleton(module_name.clone()),
                    Some(implement.clone()),
                    module_name.clone(),
                    Some(self.raise_on(definitions.build_instance(&module_name))),
                    Some(self.raise_on(definitions.build_singleton(&module_name))),
                    nesting,
                )
            }
            None => ModuleContext::new(
                OBJECT.instance_type(vec![]),
                OBJECT.module_type(),
                None,
                self.module_context().class_name.clone(),
                None,
                None,
                nesting,
            ),
        }
    }

    /// The value, or the error raised as Steep's definition builder raises
    /// it, for `synthesize` to report.
    pub fn raise_on<T>(&self, r: Result<T, Box<crate::rbs::errors::RbsError>>) -> T {
        match r {
            Ok(v) => v,
            Err(e) => Unexpected::of_rbs(&e, self.hierarchy().env).raise(),
        }
    }

    fn type_params_of(&self, name: &TypeName) -> Vec<crate::types::TypeParam> {
        self.raise_on(self.hierarchy().definitions.build_instance(name))
            .type_params
            .iter()
            .map(|p| self.factory().type_param(p))
            .collect()
    }

    /// `for_module(node, new_module_name)`.
    pub fn for_module(
        &self,
        node: &'a Node,
        new_module_name: Option<&TypeName>,
    ) -> TypeConstruction<'c, 'a> {
        let new_nesting = context_push(&self.nesting(), new_module_name.cloned());
        let annots = self.annotations_of(Some(node), new_nesting.clone());
        let implement_module_name = self.implement_module(new_module_name, None, &annots);
        let mut module_context =
            self.default_module_context(implement_module_name.as_ref(), new_nesting.clone());

        if implement_module_name.is_none() {
            let mut u = module_context.update();
            u.module_type = Some(MODULE.instance_type(vec![]));
            u.instance_type = Some(BASIC_OBJECT.instance_type(vec![]));
            module_context = u.build();
        }

        if let Some(implement) = &implement_module_name {
            let env = self.hierarchy().env;
            if let Some(entry) = env.normalized_module_entry(&implement.name) {
                let mut types = vec![OBJECT.instance_type(vec![])];
                if let Ok(self_types) = entry.self_types() {
                    for (module_self, _) in self_types {
                        if module_self.singleton {
                            types.push(Ty::singleton(module_self.name.clone()));
                            continue;
                        }
                        let kind = if crate::types::factory::name_kind(&module_self.name)
                            == NameKind::Interface
                        {
                            crate::rbs::ast::TypeKind::Interface {
                                name: module_self.name.clone(),
                                args: module_self.args.clone(),
                            }
                        } else {
                            crate::rbs::ast::TypeKind::ClassInstance {
                                name: module_self.name.clone(),
                                args: module_self.args.clone(),
                            }
                        };
                        let t = crate::rbs::ast::Type {
                            kind,
                            loc: module_self.loc,
                        };
                        types.push(self.factory().ty(&t));
                    }
                }
                types.push(module_context.instance_type.clone());
                let mut u = module_context.update();
                u.instance_type = Some(Ty::intersection(types));
                module_context = u.build();
            } else if env.normalized_class_entry(&implement.name).is_some() {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::ClassModuleMismatch {
                        name: new_module_name.cloned().expect("module name"),
                    },
                ));
            }
        }

        if let Some(t) = annots.instance_type() {
            let mut u = module_context.update();
            u.instance_type = Some(t);
            module_context = u.build();
        }
        if let Some(t) = annots.module_type() {
            let mut u = module_context.update();
            u.module_type = Some(t);
            module_context = u.build();
        }
        if let Some(t) = annots.self_type() {
            let mut u = module_context.update();
            u.module_type = Some(t);
            module_context = u.build();
        }

        let variable_context = match &implement_module_name {
            Some(implement) => TypeVariableContext::new(self.type_params_of(&implement.name), None),
            None => TypeVariableContext::empty(),
        };

        let module_const_env = Rc::new(ConstantEnv::new(
            self.factory(),
            new_nesting,
            self.type_env().constant_env.resolver,
        ));
        let factory = self.factory();
        let module_definition = module_context.module_definition.clone();
        let module_type_env = type_env_builder::build(
            vec![
                Some(Command::ImportGlobalDeclarations {
                    factory,
                    environment: self.hierarchy().env,
                }),
                Some(Command::ImportLocalVariableAnnotations {
                    annotations: &annots,
                    merge: false,
                    on_duplicate: None,
                }),
                Some(Command::ImportInstanceVariableDefinition {
                    definition: module_definition.as_deref(),
                    factory,
                }),
                Some(Command::ImportInstanceVariableAnnotations {
                    annotations: &annots,
                    merge: true,
                }),
                Some(Command::ImportConstantAnnotations {
                    annotations: &annots,
                }),
            ],
            TypeEnv::new(module_const_env),
        );

        let class_name = module_context.class_name.clone();
        let (instance_type, module_type) = module_context.instance_and_module_types();
        let context = Context::new(
            None,
            None,
            None,
            Rc::new(module_context),
            module_type.clone(),
            instance_type,
            module_type,
            module_type_env,
            CallContext::Module(class_name),
            Rc::new(variable_context),
        );
        self.with_parts(Rc::new(annots), context)
    }

    /// `for_class(node, new_class_name, super_class_name)`.
    pub fn for_class(
        &self,
        node: &'a Node,
        new_class_name: Option<&TypeName>,
        super_class_name: Option<&TypeName>,
    ) -> TypeConstruction<'c, 'a> {
        let new_nesting = context_push(&self.nesting(), new_class_name.cloned());
        let annots = self.annotations_of(Some(node), new_nesting.clone());
        let class_const_env = Rc::new(ConstantEnv::new(
            self.factory(),
            new_nesting.clone(),
            self.type_env().constant_env.resolver,
        ));

        let implement_module_name =
            self.implement_module(new_class_name, super_class_name, &annots);
        let mut module_context =
            self.default_module_context(implement_module_name.as_ref(), new_nesting);

        if let Some(implement) = &implement_module_name {
            if let Some(super_name) = super_class_name
                && self.absolute_name(super_name).as_ref() == Some(&implement.name)
            {
                let mut u = module_context.update();
                u.instance_definition = Some(None);
                u.module_definition = Some(None);
                module_context = u.build();
            }
            let env = self.hierarchy().env;
            if env.normalized_class_entry(&implement.name).is_none()
                && env.normalized_module_entry(&implement.name).is_some()
            {
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::ClassModuleMismatch {
                        name: new_class_name.cloned().expect("class name"),
                    },
                ));
            }
        } else {
            let mut u = module_context.update();
            u.instance_type = Some(OBJECT.instance_type(vec![]));
            u.module_type = Some(OBJECT.module_type());
            module_context = u.build();
        }

        if let Some(t) = annots.instance_type() {
            let mut u = module_context.update();
            u.instance_type = Some(t);
            module_context = u.build();
        }
        if let Some(t) = annots.module_type() {
            let mut u = module_context.update();
            u.module_type = Some(t);
            module_context = u.build();
        }
        if let Some(t) = annots.self_type() {
            let mut u = module_context.update();
            u.module_type = Some(t);
            module_context = u.build();
        }

        let variable_context =
            TypeVariableContext::new(self.type_params_of(&module_context.class_name), None);
        let singleton_definition = self
            .hierarchy()
            .definitions
            .build_singleton(&module_context.class_name);
        let singleton_definition = Some(self.raise_on(singleton_definition));
        let factory = self.factory();
        let class_type_env = type_env_builder::build(
            vec![
                Some(Command::ImportGlobalDeclarations {
                    factory,
                    environment: self.hierarchy().env,
                }),
                Some(Command::ImportConstantAnnotations {
                    annotations: &annots,
                }),
                Some(Command::ImportLocalVariableAnnotations {
                    annotations: &annots,
                    merge: false,
                    on_duplicate: None,
                }),
                Some(Command::ImportInstanceVariableDefinition {
                    definition: singleton_definition.as_deref(),
                    factory,
                }),
            ],
            TypeEnv::new(class_const_env),
        );

        let class_name = module_context.class_name.clone();
        let (instance_type, module_type) = module_context.instance_and_module_types();
        let context = Context::new(
            None,
            None,
            None,
            Rc::new(module_context),
            module_type.clone(),
            instance_type,
            module_type,
            class_type_env,
            CallContext::Module(class_name),
            Rc::new(variable_context),
        );
        self.with_parts(Rc::new(annots), context)
    }

    /// `meta_type(type)`.
    fn meta_type(ty: &Ty) -> Option<Ty> {
        match ty {
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => Some(Ty::singleton(name.clone())),
            Ty::Name {
                kind: NameKind::Singleton,
                ..
            } => Some(crate::types::builtin::CLASS.instance_type(vec![])),
            _ => None,
        }
    }

    /// `for_sclass(node, type)`: `None` for a receiver that is not an
    /// instance or singleton type.
    pub fn for_sclass(&self, node: &'a Node, ty: &Ty) -> Option<TypeConstruction<'c, 'a>> {
        let annots = self.annotations_of(Some(node), self.nesting());
        let instance_type = if let Ty::SelfType = ty {
            self.self_type().clone()
        } else {
            ty.clone()
        };
        let env = self.hierarchy().env;
        let definitions = &self.hierarchy().definitions;
        let module_type = match &instance_type {
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => {
                use crate::rbs::env::ConstantLookup;
                match env.constant_entry(name, false) {
                    Some(ConstantLookup::Class(e)) if !e.is_class => MODULE.instance_type(vec![]),
                    Some(ConstantLookup::ClassAlias(e)) if e.is_module_alias() => {
                        MODULE.instance_type(vec![])
                    }
                    Some(ConstantLookup::Class(_)) | Some(ConstantLookup::ClassAlias(_)) => {
                        crate::types::builtin::CLASS.instance_type(vec![])
                    }
                    _ => return None,
                }
            }
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => Ty::singleton(name.clone()),
            _ => return None,
        };
        let instance_definition = match &instance_type {
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => Some(self.raise_on(definitions.build_singleton(name))),
            Ty::Name {
                kind: NameKind::Instance,
                name,
                ..
            } => Some(self.raise_on(definitions.build_instance(name))),
            _ => return None,
        };
        let module_definition = match &module_type {
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => Some(self.raise_on(definitions.build_singleton(name))),
            _ => None,
        };
        // The body has `instance` and `class` of the class whose singleton class it opens.
        let opened = match &instance_type {
            Ty::Name {
                kind: NameKind::Singleton,
                name,
                ..
            } => Some((
                self.factory().instance_type(name, None),
                instance_type.clone(),
            )),
            _ => None,
        };
        let module_context = ModuleContext::new(
            annots.instance_type().unwrap_or(instance_type),
            annots
                .self_type()
                .or_else(|| annots.module_type())
                .unwrap_or(module_type),
            None,
            self.module_context().class_name.clone(),
            instance_definition.clone(),
            module_definition,
            self.nesting(),
        );
        let factory = self.factory();
        let type_env = type_env_builder::build(
            vec![
                Some(Command::ImportGlobalDeclarations {
                    factory,
                    environment: env,
                }),
                Some(Command::ImportConstantAnnotations {
                    annotations: &annots,
                }),
                Some(Command::ImportLocalVariableAnnotations {
                    annotations: &annots,
                    merge: false,
                    on_duplicate: None,
                }),
                Some(Command::ImportInstanceVariableDefinition {
                    definition: instance_definition.as_deref(),
                    factory,
                }),
            ],
            TypeEnv::new(self.type_env().constant_env.clone()),
        );
        let self_type = Self::meta_type(&annots.self_type().unwrap_or_else(|| ty.clone()))
            .unwrap_or_else(|| crate::types::builtin::CLASS.module_type());
        let class_name = module_context.class_name.clone();
        let (body_instance_type, body_class_type) =
            opened.unwrap_or_else(|| module_context.instance_and_module_types());
        let context = Context::new(
            None,
            None,
            None,
            Rc::new(module_context),
            self_type,
            body_instance_type,
            body_class_type,
            type_env,
            CallContext::Module(class_name),
            Rc::new(TypeVariableContext::empty()),
        );
        Some(self.with_parts(Rc::new(annots), context))
    }

    /// `for_branch(node, break_context:)`; `None` keeps the current break
    /// context.
    pub fn for_branch(
        &self,
        node: &'a Node,
        break_context: Option<Option<BreakContext>>,
    ) -> TypeConstruction<'c, 'a> {
        let annots = self.annotations_of(Some(node), self.nesting());
        let on_duplicate = |name: &str, outer_type: &Ty, annotation_type: &Ty| {
            if let Some(result) = self.no_subtyping(annotation_type, outer_type) {
                let relation = crate::types::subtyping::relation::Relation::new(
                    annotation_type.clone(),
                    outer_type.clone(),
                );
                self.add_error(RubyDiagnostic::new(
                    node,
                    Kind::IncompatibleAnnotation {
                        var_name: name.to_string(),
                        relation,
                        result,
                    },
                ));
            }
        };
        let type_env = type_env_builder::build(
            vec![Some(Command::ImportLocalVariableAnnotations {
                annotations: &annots,
                merge: true,
                on_duplicate: Some(Box::new(on_duplicate)),
            })],
            self.type_env().clone(),
        );
        let break_context = break_context.unwrap_or_else(|| self.context.break_context.clone());
        let context = self
            .context
            .with_type_env(type_env)
            .with_break_context(break_context);
        self.with_context(context)
    }
}

/// The relation of a check's result, as a type relation: Steep reads
/// `result.relation` of a type check, whose sides are types.
pub fn relation_of(
    result: &crate::types::subtyping::result::Res,
) -> crate::types::subtyping::relation::Relation<Ty> {
    use crate::types::subtyping::relation::{Operand, Relation};
    let r = result.relation();
    let ty = |o: &Operand| match o {
        Operand::Type(t) => t.clone(),
        _ => Ty::Any,
    };
    Relation::new(ty(&r.sub_type), ty(&r.super_type))
}

pub use crate::interface::Unexpected;

/// `push_variable_bounds { }`: pops the bounds it pushed when dropped, so
/// an error that unwinds through a block leaves the check's stack as
/// Steep's `ensure` would.
pub struct BoundsGuard<'r, 'a> {
    check: &'r RefCell<Check<'a>>,
}

impl<'r, 'a> BoundsGuard<'r, 'a> {
    pub fn push(
        check: &'r RefCell<Check<'a>>,
        bounds: Vec<(String, Option<Ty>)>,
    ) -> BoundsGuard<'r, 'a> {
        check.borrow_mut().push_bounds(bounds);
        BoundsGuard { check }
    }
}

impl Drop for BoundsGuard<'_, '_> {
    fn drop(&mut self) {
        self.check.borrow_mut().pop_bounds();
    }
}
