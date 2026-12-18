//! Steep can pick a hash overload for an empty keyword splat, or a block
//! overload for a nil block pass. Check the other reachable results even
//! when the operand has a type. A symbol supplies a block on normal entry.
use crate::ruby::ast::{Node, Value};

pub(crate) fn uncertain(node: &Node) -> bool {
    match node.ty {
        "forwarded_args" | "forwarded_restarg" | "forwarded_kwrestarg" => true,
        "block_pass" => !node.child_node(0).is_some_and(|a| a.ty == "sym"),
        "kwargs" => node
            .children
            .iter()
            .filter_map(Value::node)
            .any(|a| matches!(a.ty, "kwsplat" | "forwarded_kwrestarg")),
        _ => false,
    }
}
