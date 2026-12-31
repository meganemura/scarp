//! A rightward assignment to a single local always binds the whole value.
//! A nested pattern can instead bind only part of it, so it stays with Steep.
use crate::ruby::ast::Node;
use crate::ruby::node_helper::each_child_node;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

pub const FLAG: &str = "--pattern-writes";
static ENABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed)
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Keep the decision per source, not per visit to a call or an overload.
pub(crate) type Writes = HashSet<*const Node>;

pub(crate) fn writes(root: Option<&Node>) -> Writes {
    let mut found = Writes::new();
    if let Some(node) = root {
        scope(node, &mut found);
    }
    found
}

// Only straight-line code has one path from a write to a read. In particular,
// a block may write a captured local, and the receiver of a singleton method
// definition runs in the surrounding scope. Keep Steep's rules for either.
// Ordinary method bodies start their own scope even in a class or a block.
fn scope(root: &Node, found: &mut Writes) {
    let mut pending = vec![root];
    let mut direct = Vec::new();
    let mut simple = true;
    while let Some(node) = pending.pop() {
        match node.ty {
            "def" if !std::ptr::eq(node, root) => {
                scope(node, found);
                continue;
            }
            "def" | "args" | "arg" | "begin" | "lvar" | "lvasgn" | "ivar" | "self" | "int"
            | "float" | "str" | "sym" | "true" | "false" | "nil" | "const" | "cbase" | "array"
            | "hash" | "pair" | "return" => {}
            // Passing arguments can write the local indirectly, even through
            // an alias or a reflective call such as send(:eval, code).
            "send"
                if node.children.len() == 2
                    && !matches!(
                        node.children[1].sym(),
                        Some(
                            "binding"
                                | "eval"
                                | "instance_eval"
                                | "class_eval"
                                | "local_variable_set"
                        )
                    ) => {}
            // A call such as ["x", 1].first can carry the union of all elements.
            // Only bind values whose class is known from the literal itself.
            "match_pattern"
                if node.child_node(1).is_some_and(|p| p.ty == "match_var")
                    && node.child_node(0).is_some_and(|v| {
                        matches!(
                            v.ty,
                            "int" | "float" | "str" | "sym" | "true" | "false" | "nil"
                        )
                    }) =>
            {
                direct.push(std::ptr::from_ref(node));
                pending.extend(node.child_node(0));
                continue;
            }
            _ => simple = false,
        }
        pending.extend(each_child_node(node));
    }
    if simple {
        found.extend(direct);
    }
}
