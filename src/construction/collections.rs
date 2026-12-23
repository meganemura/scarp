//! Arrays, tuples, hashes, and records: `synthesize` of an `array` node,
//! `try_tuple_type!`, `try_tuple_type`, `try_array_type`,
//! `type_hash_record`, `type_hash`, and `pick_one_of`.
//!
//! The boundary: each tries a reading of the literal against the hint in
//! a child typing, and keeps that typing only for the reading it returns,
//! as Steep does; the elements are typed through `synthesize`.

use super::helpers::literal_of;
use super::{Pair, TypeConstruction};
use crate::diagnostic::ruby::{Kind, RubyDiagnostic};
use crate::ruby::ast::Node;
use crate::ruby::node_helper::each_child_node;
use crate::types::builtin::{ARRAY, HASH};
use crate::types::{Lit, Record, Ty};

impl<'c, 'a> TypeConstruction<'c, 'a> {
    /// `synthesize` of an `array` node.
    pub fn synthesize_array(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        if each_child_node(node).next().is_none() {
            return match hint {
                Some(hint) => {
                    let array = ARRAY.instance_type(vec![Ty::Any]);
                    if self.check_relation0(&array, hint).success() {
                        self.add_typing(node, self.unwrap(hint))
                    } else {
                        self.add_typing(node, array)
                    }
                }
                None => {
                    self.add_error(RubyDiagnostic::new(node, Kind::UnannotatedEmptyCollection));
                    self.add_typing(node, ARRAY.instance_type(vec![Ty::Any]))
                }
            };
        }

        if let Some(hint) = hint {
            let mut tuples: Vec<Ty> = self
                .flatten_types(hint)
                .into_iter()
                .filter(|t| matches!(t, Ty::Tuple(_)))
                .collect();
            if tuples.is_empty()
                && let Some(converted) = self.try_convert(hint, "to_ary")
            {
                tuples = self
                    .flatten_types(&converted)
                    .into_iter()
                    .filter(|t| matches!(t, Ty::Tuple(_)))
                    .collect();
            }
            if !tuples.is_empty() {
                let mut fallback_pair: Option<Pair<'c, 'a>> = None;
                for tuple in &tuples {
                    let child = self.with_child_typing();
                    if let Some(pair) = child.try_tuple_type(node, Some(tuple)) {
                        if pair.constr.check_relation0(&pair.ty(), tuple).success() {
                            let constr = pair.constr.save_typing();
                            return pair.with_constr(constr);
                        }
                        // Steep saves the first tuple reading into the
                        // parent even though a later one may still win.
                        if fallback_pair.is_none() {
                            let constr = pair.constr.save_typing();
                            fallback_pair = Some(pair.with_constr(constr));
                        }
                    }
                }
                if let Some(p) = fallback_pair {
                    return p;
                }
            }

            let arrays: Vec<Ty> = self
                .flatten_types(hint)
                .into_iter()
                .filter(|t| ARRAY.instance_type_of(t).is_some())
                .collect();
            for array in &arrays {
                let child = self.with_child_typing();
                let pair = child.try_array_type(node, Some(array));
                if pair.constr.check_relation0(&pair.ty(), hint).success() {
                    let constr = pair.constr.save_typing();
                    return pair.with_constr(constr);
                }
            }
        }

        self.try_array_type(node, None)
    }

    /// `try_tuple_type!(node, hint:)`.
    pub fn try_tuple_type_bang(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        if node.ty == "array" {
            let children: Vec<&'a Node> = each_child_node(node).collect();
            if node.children.len() == 1 && children.first().is_some_and(|c| c.ty == "splat") {
                let splat_node = children[0];
                let splat_value = splat_node.child_node(0).expect("splat value");
                let pair = self.try_tuple_type_bang(splat_value, hint);
                let ty = pair.ty();
                let constr = pair.constr.add_typing(splat_node, Ty::Any).constr;
                return constr.add_typing(node, ty);
            }
            if hint.is_none() || matches!(hint, Some(Ty::Tuple(_))) {
                let child = self.with_child_typing();
                if let Some(pair) = child.try_tuple_type(node, hint) {
                    let constr = pair.constr.save_typing();
                    return pair.with_constr(constr);
                }
            }
        }
        self.synthesize(node, hint, false)
    }

    /// `try_tuple_type(array_node, hint)`: `None` when a splat converts to
    /// something that is not a tuple.
    pub fn try_tuple_type(&self, array_node: &'a Node, hint: Option<&Ty>) -> Option<Pair<'c, 'a>> {
        let mut constr = self.clone();
        let mut element_types: Vec<Ty> = Vec::new();
        let hint_types = match hint {
            Some(Ty::Tuple(ts)) => Some(ts.clone()),
            _ => None,
        };
        for (index, child) in each_child_node(array_node).enumerate() {
            if child.ty == "splat" {
                let pair =
                    constr.synthesize(child.child_node(0).expect("splat value"), None, false);
                let ty = pair.ty();
                constr = pair.constr;
                self.typing.add_typing(child, ty.clone());
                match self.try_convert(&ty, "to_a") {
                    Some(Ty::Tuple(ts)) => element_types.extend(ts.iter().cloned()),
                    Some(_) => return None,
                    None => element_types.push(ty),
                }
            } else {
                let child_hint = hint_types.as_ref().and_then(|ts| ts.get(index).cloned());
                let pair = constr.synthesize(child, child_hint.as_ref(), false);
                element_types.push(pair.ty());
                constr = pair.constr;
            }
        }
        Some(constr.add_typing(array_node, Ty::Tuple(element_types.into())))
    }

    /// `try_array_type(node, hint)`.
    pub fn try_array_type(&self, node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let element_hint = match hint {
            Some(Ty::Name { args, .. }) => args.first().cloned(),
            _ => None,
        };
        let mut constr = self.clone();
        let mut element_types: Vec<Ty> = Vec::new();
        for child in each_child_node(node) {
            if child.ty == "splat" {
                let pair =
                    constr.synthesize(child.child_node(0).expect("splat value"), hint, false);
                constr = pair.constr.clone();
                let ty = pair.ty();
                let ty = self.try_convert(&ty, "to_a").unwrap_or(ty);
                if let Some(Ty::Name { args, .. }) = ARRAY.instance_type_of(&ty) {
                    element_types.push(args[0].clone());
                } else if let Ty::Tuple(ts) = &ty {
                    element_types.extend(ts.iter().cloned());
                } else {
                    element_types.extend(self.flatten_array_elements(&ty));
                }
            } else {
                let pair = constr.synthesize(child, element_hint.as_ref(), false);
                element_types.push(pair.ty());
                constr = pair.constr;
            }
        }
        let element_type = Ty::union(element_types);
        constr.add_typing(node, ARRAY.instance_type(vec![element_type]))
    }

    /// `type_hash_record(hash_node, record_type)`: `None` when a key is
    /// not a literal or an element is not a pair.
    pub fn type_hash_record(
        &self,
        hash_node: &'a Node,
        record_type: Option<&Record>,
    ) -> Option<Pair<'c, 'a>> {
        let mut constr = self.clone();
        let hints: Vec<(Lit, Ty)> = record_type.map(|r| r.elements.clone()).unwrap_or_default();
        let mut elems: Vec<(Lit, Ty)> = Vec::new();

        for child in each_child_node(hash_node) {
            if child.ty != "pair" {
                return None;
            }
            let key_node = child.child_node(0)?;
            let value_node = child.child_node(1)?;
            let key = match key_node.ty {
                "sym" | "int" | "str" => literal_of(key_node.children.first()?)?,
                "true" => Lit::Bool(true),
                "false" => Lit::Bool(false),
                _ => return None,
            };
            constr = constr
                .synthesize(key_node, Some(&Ty::Literal(key.clone())), false)
                .constr;
            let hint = hints
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, t)| t.clone());
            let pair = constr.synthesize(value_node, hint.as_ref(), false);
            let mut value_type = pair.ty();
            constr = pair.constr;
            match &hint {
                Some(hint_type) => {
                    if let Ty::Any = value_type {
                        value_type = hint_type.clone();
                    }
                }
                None => self.add_error(RubyDiagnostic::new(
                    key_node,
                    Kind::UnknownRecordKey { key: key.clone() },
                )),
            }
            match elems.iter_mut().find(|(k, _)| *k == key) {
                Some(e) => e.1 = value_type,
                None => elems.push((key, value_type)),
            }
        }

        let required_keys = match record_type {
            Some(r) => r.required_keys.clone(),
            None => elems.iter().map(|(k, _)| k.clone()).collect(),
        };
        let ty = Ty::Record(Box::new(Record {
            elements: elems,
            required_keys,
        }));
        Some(constr.add_typing(hash_node, ty))
    }

    /// `type_hash(hash_node, hint:)`.
    pub fn type_hash(&self, hash_node: &'a Node, hint: Option<&Ty>) -> Pair<'c, 'a> {
        let hint = hint.map(|h| self.deep_expand_alias(h).unwrap_or_else(|| h.clone()));

        match &hint {
            Some(Ty::Record(record)) => {
                let child = self.with_child_typing();
                if let Some(pair) = child.type_hash_record(hash_node, Some(record)) {
                    let constr = pair.constr.save_typing();
                    return pair.with_constr(constr);
                }
            }
            Some(Ty::Union(types)) => {
                if let Some(pair) = self.pick_one_of(types, |ty, constr| {
                    Some(constr.type_hash(hash_node, Some(ty)))
                }) {
                    return pair;
                }
            }
            _ => {}
        }

        let mut key_types: Vec<Ty> = Vec::new();
        let mut value_types: Vec<Ty> = Vec::new();
        let (key_hint, value_hint) = match hint.as_ref().and_then(|h| HASH.instance_type_of(h)) {
            Some(Ty::Name { args, .. }) => (args.first().cloned(), args.get(1).cloned()),
            _ => (None, None),
        };
        let hint_hash = HASH.instance_type(vec![
            key_hint.clone().unwrap_or(Ty::Any),
            value_hint.clone().unwrap_or(Ty::Any),
        ]);

        let mut constr = self.clone();
        let children: Vec<&'a Node> = each_child_node(hash_node).collect();
        if children.is_empty() {
            key_types.extend(key_hint.clone());
            value_types.extend(value_hint.clone());
        } else {
            for elem in children {
                match elem.ty {
                    "pair" => {
                        let key_node = elem.child_node(0).expect("pair key");
                        let value_node = elem.child_node(1).expect("pair value");
                        let pair = constr.synthesize(key_node, key_hint.as_ref(), false);
                        key_types.push(pair.ty());
                        let pair = pair
                            .constr
                            .synthesize(value_node, value_hint.as_ref(), false);
                        value_types.push(pair.ty());
                        constr = pair.constr;
                    }
                    "kwsplat" => {
                        // Steep keeps the construction from before the
                        // splat: the block's pair is only read for types.
                        constr.bypass_splat(elem, |e| {
                            let pair = constr.synthesize(e, Some(&hint_hash), false);
                            if let Some(Ty::Name { args, .. }) = HASH.instance_type_of(&pair.ty()) {
                                key_types.push(args[0].clone());
                                value_types.push(args[1].clone());
                            } else if crate::exact_joins::enabled() {
                                key_types.push(Ty::Any);
                                value_types.push(Ty::Any);
                            }
                            pair
                        });
                    }
                    // Steep raises on any other element; the parser makes
                    // none.
                    _ => {}
                }
            }
        }

        // `Ty::union` below gives untyped where one of them is.
        if !crate::exact_joins::enabled() {
            key_types.retain(|t| !matches!(t, Ty::Any));
            value_types.retain(|t| !matches!(t, Ty::Any));
        }
        if key_types.is_empty() {
            key_types.push(Ty::Any);
        }
        if value_types.is_empty() {
            value_types.push(Ty::Any);
        }
        let hash_type = HASH.instance_type(vec![Ty::union(key_types), Ty::union(value_types)]);
        constr.add_typing(hash_node, hash_type)
    }

    /// `pick_one_of(types) { |type, constr| }`: the first reading whose
    /// type is a subtype of its member, in a child typing that is saved.
    pub fn pick_one_of(
        &self,
        types: &[Ty],
        mut f: impl FnMut(&Ty, TypeConstruction<'c, 'a>) -> Option<Pair<'c, 'a>>,
    ) -> Option<Pair<'c, 'a>> {
        for ty in types {
            let constr = self.with_child_typing();
            if let Some(pair) = f(ty, constr) {
                let type_ = pair.ty();
                if pair.constr.check_relation0(&type_, ty).success() {
                    let constr = pair.constr.save_typing();
                    return Some(Pair::new(type_, constr));
                }
            }
        }
        None
    }
}
