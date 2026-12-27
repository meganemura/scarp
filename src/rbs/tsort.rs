//! `TSort.each_strongly_connected_component` of Ruby's tsort library: the
//! strongly connected components of a graph, children first, each in the
//! order Tarjan's stack holds it. The type alias checks take "the first
//! member" of a component, so the order is part of the answer.
//!
//! It knows nothing of RBS: nodes and their children come from the caller.

use crate::hashed::HashMap;
use std::hash::Hash;

/// Every component, in the order Ruby yields them. `children` is asked at
/// most once per node.
pub fn strongly_connected_components<N: Clone + Eq + Hash>(
    nodes: &[N],
    mut children: impl FnMut(&N) -> Vec<N>,
) -> Vec<Vec<N>> {
    // `None` marks a node whose component is already out, as Ruby sets the
    // id to nil.
    let mut id_map: HashMap<N, Option<usize>> = HashMap::default();
    let mut stack: Vec<N> = Vec::new();
    let mut out: Vec<Vec<N>> = Vec::new();
    for node in nodes {
        if !id_map.contains_key(node) {
            from(node, &mut children, &mut id_map, &mut stack, &mut out);
        }
    }
    out
}

fn from<N: Clone + Eq + Hash>(
    node: &N,
    children: &mut impl FnMut(&N) -> Vec<N>,
    id_map: &mut HashMap<N, Option<usize>>,
    stack: &mut Vec<N>,
    out: &mut Vec<Vec<N>>,
) -> usize {
    let node_id = id_map.len();
    let mut minimum_id = node_id;
    id_map.insert(node.clone(), Some(node_id));
    let stack_length = stack.len();
    stack.push(node.clone());
    for child in children(node) {
        match id_map.get(&child) {
            Some(child_id) => {
                if let Some(c) = child_id
                    && *c < minimum_id
                {
                    minimum_id = *c;
                }
            }
            None => {
                let sub = from(&child, children, id_map, stack, out);
                minimum_id = minimum_id.min(sub);
            }
        }
    }
    if node_id == minimum_id {
        let component: Vec<N> = stack.split_off(stack_length);
        for n in &component {
            id_map.insert(n.clone(), None);
        }
        out.push(component);
    }
    minimum_id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_come_children_first_in_stack_order() {
        let edges: HashMap<u32, Vec<u32>> =
            [(1, vec![2]), (2, vec![3, 1]), (3, vec![]), (4, vec![4])]
                .into_iter()
                .collect();
        let sccs = strongly_connected_components(&[1, 2, 3, 4], |n| edges[n].clone());
        assert_eq!(sccs, vec![vec![3], vec![1, 2], vec![4]]);
    }
}
