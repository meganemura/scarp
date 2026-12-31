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
    let Some(root) = root else { return found };
    if let Some(write) = before_final_call(root) {
        found.insert(std::ptr::from_ref(write));
    }
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.ty == "def"
            && let Some(write) = node.child_node(2).and_then(before_final_call)
        {
            found.insert(std::ptr::from_ref(write));
        }
        pending.extend(each_child_node(node));
    }
    found
}

// Keep the new type local to the call it explains. An intervening statement
// can rebind the name, even indirectly. Passing it through an array or call
// can also widen a different value, as in ["s", x].first.
fn before_final_call(body: &Node) -> Option<&Node> {
    if body.ty != "begin" {
        return None;
    }
    let [.., write, call] = body.children.as_slice() else {
        return None;
    };
    let write = write.node()?;
    let call = call.node()?;
    if write.ty != "match_pattern" || call.ty != "send" || call.children.len() != 2 {
        return None;
    }
    let target = write.child_node(1)?;
    let receiver = call.child_node(0)?;
    if target.ty != "match_var"
        || receiver.ty != "lvar"
        || target.children[0].sym()? != receiver.children[0].sym()?
    {
        return None;
    }
    matches!(
        write.child_node(0)?.ty,
        "int" | "float" | "str" | "sym" | "true" | "false" | "nil"
    )
    .then_some(write)
}
