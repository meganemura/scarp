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

// A later pattern may replace the local with a different type. Its write
// is invisible to Steep. Do not leave an earlier type behind in that case.
// Blocks can share locals with their enclosing method.
fn scope(root: &Node, found: &mut Writes) {
    let mut pending = vec![root];
    let mut direct = Vec::new();
    let mut other = HashSet::new();
    let mut captures = false;
    while let Some(node) = pending.pop() {
        match node.ty {
            "def" | "defs" | "class" | "module" | "sclass" if !std::ptr::eq(node, root) => {
                scope(node, found);
                continue;
            }
            "match_pattern" => {
                if let Some(target) = node.child_node(1).filter(|p| p.ty == "match_var") {
                    direct.push((node, target.children[0].sym()));
                    pending.extend(node.child_node(0));
                    continue;
                }
            }
            "match_var" => {
                other.insert(node.children[0].sym());
            }
            // The parser keeps the regexp but no list of capture names.
            "match_with_lvasgn" => captures = true,
            _ => {}
        }
        pending.extend(each_child_node(node));
    }
    if !captures {
        for (node, name) in direct {
            if !other.contains(&name) {
                found.insert(std::ptr::from_ref(node));
            }
        }
    }
}
