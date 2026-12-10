//! Nodes the type checker makes that the parser did not: Steep's
//! `node.updated(:send, ...)` and `clone_node`, which `CaseWhen` and the
//! logic interpreter type like any other node.
//!
//! The boundary: storage only. Typing keys nodes by address, so a made
//! node must stay where it is for as long as the typing lives. The arena
//! hands out shared references to boxed nodes it never drops or moves
//! until the arena itself is dropped.

use std::cell::RefCell;

use crate::ruby::ast::Node;

#[derive(Default)]
pub struct NodeArena {
    // Each node is boxed on its own: a `Vec<Node>` moves its nodes when it
    // grows, which would leave the references `alloc` handed out dangling.
    #[allow(clippy::vec_box)]
    nodes: RefCell<Vec<Box<Node>>>,
}

impl NodeArena {
    pub fn new() -> NodeArena {
        NodeArena::default()
    }

    /// Keeps `node` and returns it, valid for as long as the arena.
    pub fn alloc(&self, node: Node) -> &Node {
        let boxed = Box::new(node);
        let ptr: *const Node = &*boxed;
        self.nodes.borrow_mut().push(boxed);
        // SAFETY: the box is owned by `self.nodes`, which only grows: a box
        // is never removed, replaced, or mutated before the arena drops, and
        // pushing moves the box pointer, not the node it points to. So the
        // node lives, unmoved and unaliased by any `&mut`, for `&self`'s
        // lifetime.
        unsafe { &*ptr }
    }

    pub fn len(&self) -> usize {
        self.nodes.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
