//! Steep's `Typing` (`typing.rb`): the result of type checking one source,
//! the type of each node, the method call record of each call, the errors,
//! and the context under a cursor, with child typings that a branch
//! writes into and saves to its parent only when it is kept.
//!
//! The boundary: a store. Nodes are keyed by identity, as Steep's
//! `compare_by_identity` tables are. The source index that Steep's
//! language server reads is not kept.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use crate::diagnostic::ruby::RubyDiagnostic;
use crate::ruby::ast::Node;
use crate::type_inference::context::Context;
use crate::type_inference::method_call::MethodCall;
use crate::type_inference::node_key::IdMap;
use crate::type_inference::type_env::TypeEnv;
use crate::types::Ty;

/// What `Typing` keeps for a node: a type, or Steep's `Logic::Env`, the
/// type of a test (`a && b`, `a || b`) together with the envs it leaves on
/// each branch. `Logic::Env` holds type environments, which `crate::types`
/// does not know about, so it lives here rather than in `Ty`.
#[derive(Clone)]
// An `Env` is rare beside plain types, but boxing it would make every
// reader of a test unbox it; the size is the cheaper cost.
#[allow(clippy::large_enum_variant)]
pub enum NodeType<'a> {
    Plain(Ty),
    Env {
        truthy: TypeEnv<'a>,
        falsy: TypeEnv<'a>,
        ty: Ty,
    },
}

impl NodeType<'_> {
    /// The value type: the plain type, or the `type` of a `Logic::Env`.
    pub fn ty(&self) -> &Ty {
        match self {
            NodeType::Plain(t) | NodeType::Env { ty: t, .. } => t,
        }
    }
}

/// `Typing::UnknownNodeError`.
#[derive(Clone, Debug)]
pub struct UnknownNodeError {
    pub op: &'static str,
    pub node_type: &'static str,
}

impl fmt::Display for UnknownNodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Unknown node for {}: {}", self.op, self.node_type)
    }
}

/// A position range, `begin..end` inclusive of `end` as Ruby's `..` is.
pub type PosRange = (usize, usize);

/// `Typing::CursorContext`: the innermost context whose range holds the
/// cursor.
#[derive(Clone)]
pub struct CursorContext<'a> {
    pub index: Option<usize>,
    pub data: Option<(PosRange, Rc<Context<'a>>)>,
}

impl<'a> CursorContext<'a> {
    pub fn new(index: Option<usize>) -> CursorContext<'a> {
        CursorContext { index, data: None }
    }

    /// `set(range, context)`.
    pub fn set(&mut self, range: PosRange, context: Rc<Context<'a>>) {
        let Some(index) = self.index else { return };
        match &self.data {
            Some((current, _)) => {
                if range.0 <= index
                    && index <= range.1
                    && current.0 <= range.0
                    && range.1 <= current.1
                {
                    self.data = Some((range, context));
                }
            }
            None => self.data = Some((range, context)),
        }
    }

    /// `set(cursor_context)`: take another cursor's data.
    pub fn set_from(&mut self, other: &CursorContext<'a>) {
        if let Some((range, context)) = &other.data {
            self.set(*range, context.clone());
        }
    }

    /// `set_node_context(node, context)`.
    pub fn set_node_context(&mut self, node: &Node, context: Rc<Context<'a>>) {
        if let Some(e) = node.expression() {
            self.set((e.start, e.end), context);
        }
    }

    /// `set_body_context(node, context)`: the range of a class, module,
    /// method, block, or `for` body. `None` where Steep raises.
    pub fn set_body_context(&mut self, node: &Node, context: Rc<Context<'a>>) -> Option<()> {
        let end_begin = |n: &Node| n.loc.get("end").map(|r| r.start);
        let expr_end = |n: Option<&Node>| n.and_then(|n| n.expression()).map(|r| r.end);
        let range = match node.ty {
            "class" => {
                let begin = match node.child_node(1) {
                    Some(s) => expr_end(Some(s))?,
                    None => expr_end(node.child_node(0))?,
                };
                (begin, end_begin(node)?)
            }
            "module" | "sclass" => (expr_end(node.child_node(0))?, end_begin(node)?),
            "def" | "defs" => {
                node.children.last().and_then(|v| v.node())?;
                let args = if node.ty == "def" {
                    node.child_node(1)
                } else {
                    node.child_node(2)
                };
                let begin = if let Some(a) = node.loc.get("assignment") {
                    a.end
                } else if let Some(e) = args.and_then(|a| a.expression()) {
                    e.end
                } else {
                    node.loc.get("name")?.end
                };
                let end = match node.loc.get("end") {
                    Some(e) => e.start,
                    None => node.expression()?.end,
                };
                (begin, end)
            }
            "block" | "numblock" | "itblock" => block_range(node)?,
            "for" => (expr_end(node.child_node(1))?, end_begin(node)?),
            _ => return None,
        };
        self.set(range, context);
        Some(())
    }

    pub fn range(&self) -> Option<PosRange> {
        self.data.as_ref().map(|(r, _)| *r)
    }

    pub fn context(&self) -> Option<Rc<Context<'a>>> {
        self.data.as_ref().map(|(_, c)| c.clone())
    }
}

/// `block_range(node)`: from after the block parameters (or the opening
/// brace) to before the closing `end` or brace.
pub fn block_range(node: &Node) -> Option<PosRange> {
    let begin_end = node.loc.get("begin").map(|r| r.end);
    let end_begin = node.loc.get("end").map(|r| r.start)?;
    match node.ty {
        "block" => {
            let send = node.child_node(0)?;
            let args = node.child_node(1);
            let begin = match args.and_then(|a| a.expression()) {
                Some(e) if send.ty != "lambda" => e.end,
                _ => begin_end?,
            };
            Some((begin, end_begin))
        }
        "numblock" | "itblock" => Some((begin_end?, end_begin)),
        _ => None,
    }
}

struct Inner<'a> {
    source_size: usize,
    parent: Option<Typing<'a>>,
    parent_last_update: Option<usize>,
    last_update: Cell<usize>,
    should_update: Cell<bool>,
    errors: RefCell<Vec<RubyDiagnostic>>,
    typing: RefCell<IdMap<'a, NodeType<'a>>>,
    root_context: Option<Rc<Context<'a>>>,
    method_calls: RefCell<IdMap<'a, MethodCall<'a>>>,
    cursor_context: RefCell<CursorContext<'a>>,
}

/// `Steep::Typing`. A handle: clones share one typing, as Ruby references
/// do.
#[derive(Clone)]
pub struct Typing<'a>(Rc<Inner<'a>>);

impl<'a> Typing<'a> {
    /// `Typing.new(source:, root_context:, cursor:)`. `source_size` is the
    /// character size of the buffer, the end of the root context's range.
    pub fn new(
        source_size: usize,
        root_context: Option<Rc<Context<'a>>>,
        cursor: Option<usize>,
    ) -> Typing<'a> {
        Typing::build(source_size, None, root_context, cursor)
    }

    fn build(
        source_size: usize,
        parent: Option<Typing<'a>>,
        root_context: Option<Rc<Context<'a>>>,
        cursor: Option<usize>,
    ) -> Typing<'a> {
        let last = parent.as_ref().map(|p| p.last_update());
        let mut cursor_context = CursorContext::new(cursor);
        if let Some(rc) = &root_context {
            cursor_context.set((0, source_size), rc.clone());
        }
        Typing(Rc::new(Inner {
            source_size,
            parent,
            parent_last_update: last,
            last_update: Cell::new(last.unwrap_or(0)),
            should_update: Cell::new(false),
            errors: RefCell::new(Vec::new()),
            typing: RefCell::new(IdMap::new()),
            root_context,
            method_calls: RefCell::new(IdMap::new()),
            cursor_context: RefCell::new(cursor_context),
        }))
    }

    pub fn parent(&self) -> Option<&Typing<'a>> {
        self.0.parent.as_ref()
    }

    pub fn last_update(&self) -> usize {
        self.0.last_update.get()
    }

    pub fn should_update(&self) -> bool {
        self.0.should_update.get()
    }

    pub fn root_context(&self) -> Option<Rc<Context<'a>>> {
        self.0.root_context.clone()
    }

    pub fn errors(&self) -> std::cell::Ref<'_, Vec<RubyDiagnostic>> {
        self.0.errors.borrow()
    }

    pub fn cursor_context(&self) -> std::cell::RefMut<'_, CursorContext<'a>> {
        self.0.cursor_context.borrow_mut()
    }

    /// `add_error(error)`.
    pub fn add_error(&self, error: RubyDiagnostic) {
        self.0.errors.borrow_mut().push(error);
    }

    /// `add_typing(node, type, context)`.
    pub fn add_typing(&self, node: &'a Node, ty: Ty) -> Ty {
        self.add_node_type(node, NodeType::Plain(ty.clone()));
        ty
    }

    /// `add_typing` with a type that may be a `Logic::Env`.
    pub fn add_node_type(&self, node: &'a Node, ty: NodeType<'a>) {
        self.0.typing.borrow_mut().insert(node, ty);
        self.0.last_update.set(self.0.last_update.get() + 1);
    }

    /// `method_calls[node]`: the call recorded in this typing alone.
    pub fn own_call(&self, node: &Node) -> Option<MethodCall<'a>> {
        self.0.method_calls.borrow().get(node).cloned()
    }

    /// `add_call(node, call)`.
    pub fn add_call(&self, node: &'a Node, call: MethodCall<'a>) -> MethodCall<'a> {
        self.0.method_calls.borrow_mut().insert(node, call.clone());
        call
    }

    /// `has_type?(node)`: in this typing alone, not its parents.
    pub fn has_type(&self, node: &Node) -> bool {
        self.0.typing.borrow().contains(node)
    }

    /// `type_of(node:)`, the value type of a `Logic::Env`.
    pub fn type_of(&self, node: &Node) -> Result<Ty, UnknownNodeError> {
        self.node_type_of(node).map(|t| t.ty().clone())
    }

    /// `type_of(node:)`, keeping a `Logic::Env` as it is.
    pub fn node_type_of(&self, node: &Node) -> Result<NodeType<'a>, UnknownNodeError> {
        if let Some(t) = self.0.typing.borrow().get(node) {
            return Ok(t.clone());
        }
        match &self.0.parent {
            Some(p) => p.node_type_of(node),
            None => Err(UnknownNodeError {
                op: "type",
                node_type: node.ty,
            }),
        }
    }

    /// `call_of(node:)`.
    pub fn call_of(&self, node: &Node) -> Result<MethodCall<'a>, UnknownNodeError> {
        if let Some(c) = self.0.method_calls.borrow().get(node) {
            return Ok(c.clone());
        }
        match &self.0.parent {
            Some(p) => p.call_of(node),
            None => Err(UnknownNodeError {
                op: "call",
                node_type: node.ty,
            }),
        }
    }

    /// `each_typing`: this typing's own entries, in insertion order.
    pub fn each_typing(&self) -> Vec<(&'a Node, NodeType<'a>)> {
        self.0
            .typing
            .borrow()
            .iter()
            .map(|(n, t)| (n, t.clone()))
            .collect()
    }

    /// `new_child`.
    pub fn new_child(&self) -> Typing<'a> {
        let index = self.0.cursor_context.borrow().index;
        let child = Typing::build(
            self.0.source_size,
            Some(self.clone()),
            self.0.root_context.clone(),
            index,
        );
        self.0.should_update.set(true);
        child
    }

    /// `save!`: write this child's types, calls, errors, and cursor into
    /// its parent. Steep raises when there is no parent, or when the
    /// parent changed since the child was made; this answers the message.
    pub fn save(&self) -> Result<(), String> {
        let parent = self
            .0
            .parent
            .as_ref()
            .ok_or_else(|| "Unexpected save!".to_string())?;
        if Some(parent.last_update()) != self.0.parent_last_update {
            return Err(format!(
                "Parent modified since #new_child: parent.last_update={}, parent_last_update={}",
                parent.last_update(),
                self.0
                    .parent_last_update
                    .map(|n| n.to_string())
                    .unwrap_or_default()
            ));
        }
        for (node, ty) in self.each_typing() {
            parent.add_node_type(node, ty);
        }
        for (node, call) in self.0.method_calls.borrow().iter() {
            parent
                .0
                .method_calls
                .borrow_mut()
                .insert(node, call.clone());
        }
        for e in self.0.errors.borrow().iter() {
            parent.add_error(e.clone());
        }
        let cursor = self.0.cursor_context.borrow().clone();
        parent.0.cursor_context.borrow_mut().set_from(&cursor);
        Ok(())
    }
}
