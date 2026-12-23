//! `Steep::NodeHelper`: the ways Steep takes a parser-gem node apart. Each `deconstruct_*`
//! answers `None` for a node of another type, as Steep's answers `nil`.
//!
//! The boundary: reads the tree only. Node identity (`equal?`) is pointer identity, because the
//! tree Steep checks never moves once `Source` has built it.

use super::ast::{Map, Node, Value};

/// `each_child_node`: the children that are nodes, in order.
pub fn each_child_node(node: &Node) -> impl Iterator<Item = &Node> {
    node.children.iter().filter_map(Value::node)
}

/// `each_descendant_node`: every node below `node`, parents before children.
pub fn each_descendant_node(node: &Node) -> Vec<&Node> {
    let mut out = Vec::new();
    fn walk<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
        for c in each_child_node(n) {
            out.push(c);
            walk(c, out);
        }
    }
    walk(node, &mut out);
    out
}

/// `each_jump_node`: the `break` and `next` nodes that leave `node`, where `node` is the body of
/// a block or a loop. One in an inner block or loop leaves that one, and none leaves a
/// definition.
pub fn jump_nodes(node: &Node) -> Vec<&Node> {
    let mut out = Vec::new();
    fn walk<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
        // The part of an inner block or loop that runs outside its body: the call, the condition,
        // or the collection.
        let outside = match n.ty {
            "block" | "numblock" | "itblock" | "while" | "until" | "while_post" | "until_post" => {
                n.child_node(0)
            }
            "for" => n.child_node(1),
            "def" | "defs" | "class" | "module" | "sclass" => None,
            ty => {
                if matches!(ty, "break" | "next") {
                    out.push(n);
                }
                for c in each_child_node(n) {
                    walk(c, out);
                }
                return;
            }
        };
        if let Some(outside) = outside {
            walk(outside, out);
        }
    }
    walk(node, &mut out);
    out
}

/// `value_node?`: whether evaluating the node twice gives the same value with no effect.
pub fn value_node(node: &Node) -> bool {
    match node.ty {
        "self" => true,
        "true" | "false" | "str" | "sym" | "int" | "float" | "nil" => true,
        "lvar" => true,
        "const" => each_child_node(node).all(|c| c.ty == "cbase" || value_node(c)),
        "array" => each_child_node(node).all(value_node),
        "hash" => each_child_node(node).all(|pair| each_child_node(pair).all(value_node)),
        "dstr" => each_child_node(node).all(value_node),
        "begin" => each_child_node(node).all(value_node),
        _ => false,
    }
}

/// A node's location map, as the `deconstruct_*` answers carry it.
pub type Loc<'a> = &'a Map;
/// Three optional children and the location.
pub type Three<'a> = (
    Option<&'a Node>,
    Option<&'a Node>,
    Option<&'a Node>,
    Loc<'a>,
);
/// An optional child, a list of children, an optional child, and the location.
pub type Clauses<'a> = (Option<&'a Node>, Vec<&'a Node>, Option<&'a Node>, Loc<'a>);

fn child(node: &Node, i: usize) -> Option<&Node> {
    node.child_node(i)
}

/// `deconstruct_if_node`: condition, then branch, else branch, location.
pub fn deconstruct_if_node(node: &Node) -> Option<Three<'_>> {
    (node.ty == "if").then(|| (child(node, 0), child(node, 1), child(node, 2), &node.loc))
}

/// `deconstruct_whileish_node`: condition, body, location of a `while`, `until`, or their
/// post forms.
pub fn deconstruct_whileish_node(node: &Node) -> Option<(Option<&Node>, Option<&Node>, &Map)> {
    matches!(node.ty, "while" | "until" | "while_post" | "until_post")
        .then(|| (child(node, 0), child(node, 1), &node.loc))
}

/// `deconstruct_case_node`: subject, the `when` (or `in`) clauses, else body, location.
pub fn deconstruct_case_node(node: &Node) -> Option<Clauses<'_>> {
    if node.ty != "case" {
        return None;
    }
    let n = node.children.len();
    let whens = node.children[1..n.saturating_sub(1).max(1)]
        .iter()
        .filter_map(Value::node)
        .collect();
    let else_ = if n >= 2 {
        node.children[n - 1].node()
    } else {
        None
    };
    Some((child(node, 0), whens, else_, &node.loc))
}

/// `deconstruct_when_node`: the conditions, the body, location.
pub fn deconstruct_when_node(node: &Node) -> Option<(Vec<&Node>, Option<&Node>, &Map)> {
    if node.ty != "when" {
        return None;
    }
    let n = node.children.len();
    let conds = node.children[..n.saturating_sub(1)]
        .iter()
        .filter_map(Value::node)
        .collect();
    let body = node.children.last().and_then(Value::node);
    Some((conds, body, &node.loc))
}

/// `deconstruct_rescue_node`: body, the `resbody` clauses, else body, location.
pub fn deconstruct_rescue_node(node: &Node) -> Option<Clauses<'_>> {
    if node.ty != "rescue" {
        return None;
    }
    let n = node.children.len();
    let resbodies = if n >= 2 {
        node.children[1..n - 1]
            .iter()
            .filter_map(Value::node)
            .collect()
    } else {
        Vec::new()
    };
    let else_ = if n >= 2 {
        node.children[n - 1].node()
    } else {
        None
    };
    Some((child(node, 0), resbodies, else_, &node.loc))
}

/// `deconstruct_resbody_node`: exception classes, variable, body, location.
pub fn deconstruct_resbody_node(node: &Node) -> Option<Three<'_>> {
    (node.ty == "resbody").then(|| (child(node, 0), child(node, 1), child(node, 2), &node.loc))
}

/// `deconstruct_send_node`: receiver, method name, arguments, location of a `send` or `csend`.
pub fn deconstruct_send_node(node: &Node) -> Option<(Option<&Node>, &str, Vec<&Node>, &Map)> {
    if !matches!(node.ty, "send" | "csend") {
        return None;
    }
    let selector = node.children.get(1).and_then(Value::sym).unwrap_or("");
    let args = node.children[2.min(node.children.len())..]
        .iter()
        .filter_map(Value::node)
        .collect();
    Some((child(node, 0), selector, args, &node.loc))
}

/// `private_send?`: a call with no receiver or with `self`, through a block node.
///
/// # Panics
/// On a node that is not a call, as Steep raises.
pub fn private_send(node: &Node) -> bool {
    match node.ty {
        "block" | "numblock" | "itblock" => private_send(child(node, 0).expect("block has a call")),
        "send" | "csend" => match child(node, 0) {
            Some(r) => r.ty == "self",
            None => true,
        },
        _ => panic!("Unexpected node is given: {}", node.ty),
    }
}

/// `deconstruct_sendish_and_block_nodes(send, block)`: the call, and the block node when that
/// block's call is this very node.
pub fn deconstruct_sendish_and_block_nodes<'a>(
    send_node: Option<&'a Node>,
    block_node: Option<&'a Node>,
) -> Option<(&'a Node, Option<&'a Node>)> {
    let send_node = send_node?;
    match send_node.ty {
        "send" | "csend" | "super" => {
            if let Some(b) = block_node
                && matches!(b.ty, "block" | "numblock" | "itblock")
                && child(b, 0).is_some_and(|c| std::ptr::eq(c, send_node))
            {
                return Some((send_node, Some(b)));
            }
            Some((send_node, None))
        }
        // A zsuper takes no block.
        "zsuper" => Some((send_node, None)),
        _ => None,
    }
}

/// `ModuleHelper#module_name_from_node(parent, name)`: the constant's name when its parent
/// is a chain of constants, `::`, or nothing.
pub fn module_name_from_node(
    parent: Option<&Node>,
    name: &str,
) -> Option<crate::rbs::ast::TypeName> {
    let (absolute, path) = namespace_from_node(parent)?;
    Some(crate::rbs::ast::TypeName::from_data(
        crate::rbs::ast::TypeNameData {
            absolute,
            path,
            name: name.to_string(),
        },
    ))
}

/// `ModuleHelper#namespace_from_node`: whether the namespace is absolute, and its path.
pub fn namespace_from_node(node: Option<&Node>) -> Option<(bool, Vec<String>)> {
    match node {
        None => Some((false, Vec::new())),
        Some(n) => match n.ty {
            "cbase" => Some((true, Vec::new())),
            "const" => {
                let (abs, mut path) = namespace_from_node(n.child_node(0))?;
                path.push(n.children.get(1).and_then(Value::sym)?.to_string());
                Some((abs, path))
            }
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ruby::translate::parse;

    fn tree(src: &str) -> Node {
        parse(src.as_bytes(), "a.rb").unwrap().unwrap()
    }

    #[test]
    fn value_nodes() {
        assert!(value_node(&tree("[1, :a, \"s\", ::Foo::Bar, self, true]")));
        assert!(value_node(&tree("{ a: 1, \"b\" => nil }")));
        assert!(!value_node(&tree("foo()")));
        assert!(!value_node(&tree("[foo]")));
    }

    #[test]
    fn deconstructs_case_and_rescue() {
        let t = tree("case x\nwhen 1, 2 then a\nwhen 3 then b\nelse c\nend");
        let (cond, whens, else_, _) = deconstruct_case_node(&t).unwrap();
        assert_eq!(cond.unwrap().ty, "send");
        assert_eq!(whens.len(), 2);
        assert_eq!(else_.unwrap().ty, "send");
        let (conds, body, _) = deconstruct_when_node(whens[0]).unwrap();
        assert_eq!(conds.len(), 2);
        assert!(body.is_some());

        let t = tree("begin\n  a\nrescue E => e\n  b\nelse\n  c\nend");
        let r = t.child_node(0).unwrap();
        let (body, resbodies, else_, _) = deconstruct_rescue_node(r).unwrap();
        assert!(body.is_some() && else_.is_some());
        assert_eq!(resbodies.len(), 1);
        let (classes, var, body, _) = deconstruct_resbody_node(resbodies[0]).unwrap();
        assert_eq!(
            (classes.unwrap().ty, var.unwrap().ty, body.unwrap().ty),
            ("array", "lvasgn", "send")
        );
    }

    #[test]
    fn sends_and_blocks() {
        let t = tree("foo.bar(1, 2) { }");
        let send = t.child_node(0).unwrap();
        let (recv, name, args, _) = deconstruct_send_node(send).unwrap();
        assert_eq!((recv.unwrap().ty, name, args.len()), ("send", "bar", 2));
        let (s, b) = deconstruct_sendish_and_block_nodes(Some(send), Some(&t)).unwrap();
        assert!(std::ptr::eq(s, send) && b.is_some());
        let other = tree("foo.bar(1, 2)");
        let (_, b) = deconstruct_sendish_and_block_nodes(Some(&other), Some(&t)).unwrap();
        assert!(b.is_none());
        assert!(!private_send(&t));
        assert!(private_send(&tree("self.foo")));
        assert!(private_send(&tree("foo { }")));
    }
}
