//! `Steep::Interface::Shape`: the methods a type answers, each with its
//! overloads, as `Interface::Builder#shape` returns them; and the builder's
//! `Config`.
//!
//! The boundary: a shape is built by the `Hierarchy` (it needs definitions);
//! this module holds it and applies substitutions to it. Each overload
//! carries the RBS definitions it comes from (`method_defs`), which the
//! builder compares when it joins the overloads of a union.

use crate::hashed::HashMap;
use std::cell::{OnceCell, RefCell};
use std::fmt;
use std::rc::Rc;

use super::hierarchy::Hierarchy;
use super::method_type::MethodType;
use super::substitution::Substitution;
use super::ty::{FreeVar, Ty};
use crate::rbs::definition::TypeDef;
use crate::rbs::env::OrderedMap;
/// `Interface::Builder::Config`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BuilderConfig {
    pub self_type: Option<Ty>,
    pub class_type: Option<Ty>,
    pub instance_type: Option<Ty>,
    /// A bound may be `None`: the variable is bound, without an upper bound.
    pub variable_bounds: Vec<(String, Option<Ty>)>,
}

impl BuilderConfig {
    pub fn empty() -> BuilderConfig {
        BuilderConfig {
            self_type: None,
            class_type: None,
            instance_type: None,
            variable_bounds: vec![],
        }
    }

    /// `subst`: replaces `self`, `class`, and `instance` with the config's.
    pub fn subst(&self) -> Option<Substitution> {
        if self.self_type.is_some() || self.class_type.is_some() || self.instance_type.is_some() {
            Some(Substitution::build(
                &[],
                Some(vec![]),
                self.instance_type.clone(),
                self.class_type.clone(),
                self.self_type.clone(),
            ))
        } else {
            None
        }
    }

    pub fn upper_bound(&self, a: &str) -> Option<&Ty> {
        self.variable_bounds
            .iter()
            .find(|(n, _)| n == a)
            .and_then(|(_, t)| t.as_ref())
    }

    /// `validate_fvs`: the name of the special type `ty` may not contain.
    pub fn invalid_free_variable(ty: &Ty) -> Option<&'static str> {
        let fvs = ty.free_variables();
        if fvs.contains(&FreeVar::SelfType) {
            Some("self")
        } else if fvs.contains(&FreeVar::Instance) {
            Some("instance")
        } else if fvs.contains(&FreeVar::Class) {
            Some("class")
        } else {
            None
        }
    }
}

/// `Shape::MethodOverload`.
#[derive(Clone, Debug)]
pub struct MethodOverload {
    pub method_type: MethodType,
    /// Sorted by location and without duplicates, as Steep's constructor
    /// leaves them; the builder does both, since it knows the file names.
    pub method_defs: Vec<std::sync::Arc<TypeDef>>,
}

impl MethodOverload {
    pub fn subst(&self, s: &Substitution) -> MethodOverload {
        MethodOverload {
            method_type: self.method_type.subst(s),
            method_defs: self.method_defs.clone(),
        }
    }
}

/// Ruby's `Array#==` over `TypeDef#==`.
pub fn same_defs(a: &[std::sync::Arc<TypeDef>], b: &[std::sync::Arc<TypeDef>]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| std::sync::Arc::ptr_eq(x, y) || x.same(y))
}

impl PartialEq for MethodOverload {
    fn eq(&self, other: &MethodOverload) -> bool {
        self.method_type == other.method_type && same_defs(&self.method_defs, &other.method_defs)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub method_name: String,
    /// `None` when the builder found no method type (`has_method_type?` is false).
    /// Shared, because an entry is read far more often than it is built.
    pub overloads: Option<Rc<Vec<MethodOverload>>>,
    pub private_method: bool,
}

impl Entry {
    pub fn method_types(&self) -> Vec<MethodType> {
        self.overloads
            .iter()
            .flat_map(|os| os.iter())
            .map(|o| o.method_type.clone())
            .collect()
    }

    pub fn has_method_type(&self) -> bool {
        self.overloads.is_some()
    }

    pub fn public_method(&self) -> bool {
        !self.private_method
    }
}

impl fmt::Display for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ts: Vec<String> = self.method_types().iter().map(|t| t.to_string()).collect();
        write!(f, "{{ {} }}", ts.join(" || "))
    }
}

/// Picks between an entry already in a `Methods` and one merged in.
pub type KeepEntry = dyn Fn(&Entry, &Entry) -> bool;

/// What one `Methods` value has worked out from its entries: the merged
/// substitution and the overloads of each entry with it applied, by the
/// entry's position (`@subst`, `resolved_methods`). Shared by the clones of
/// one value, which agree.
///
/// Overloads under an empty substitution are not kept: they are the entry's
/// own, and reading them again costs no more than finding them here.
#[derive(Default, Debug)]
struct Resolved {
    subst: OnceCell<Substitution>,
    overloads: RefCell<HashMap<usize, Option<Rc<Vec<MethodOverload>>>>>,
}

/// The overloads of a union's entry, which `Interface::Builder#union_shape` joins in the
/// entry's block: only when the entry is first read, and once for every shape that shares it.
/// Joining draws fresh type variables, so joining every common method of a union up front,
/// as an eager entry would, numbers the variables of later diagnostics differently.
///
/// An entry of a class's shape is lazy too, for another reason: converting every method of a
/// class to Steep's types costs far more than the few methods a program calls. Converting
/// draws no fresh variable and raises nothing, so converting on the first read answers the
/// same.
struct LazyOverloads {
    value: OnceCell<Option<Rc<Vec<MethodOverload>>>>,
    pending: RefCell<Option<Pending>>,
}

/// What a lazy entry does when it is first read.
enum Pending {
    /// Joins the entry of the method, the `String`, of each member of a union. The members
    /// are shared by every entry of the union.
    Join(String, Rc<Vec<Methods>>),
    /// Builds the overloads of the method at a position of a definition's methods.
    Convert(Rc<dyn MethodSource>, usize),
}

/// The methods of a definition, in the order the definition lists them, as a class's shape
/// reads them: a shape built from a definition makes an entry only for a method that is
/// read, since a class answers hundreds of methods (every method of `Object` and `Kernel`)
/// and a program calls few of them.
pub trait MethodSource {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn name(&self, i: usize) -> &str;
    fn position(&self, name: &str) -> Option<usize>;
    fn is_private(&self, i: usize) -> bool;
    /// The overloads of the method at `i`, which always has some. Converting draws no fresh
    /// variable and raises nothing, so when it runs changes nothing.
    fn convert(&self, i: usize, h: &dyn Hierarchy) -> Rc<Vec<MethodOverload>>;
}

/// The entries of another definition-backed `Methods`, read through it, so with its
/// substitutions applied: what `merge!` puts in an empty shape, made when each is read.
struct MergedSource {
    from: Methods,
    source: Rc<dyn MethodSource>,
}

impl MethodSource for MergedSource {
    fn len(&self) -> usize {
        self.source.len()
    }

    fn name(&self, i: usize) -> &str {
        self.source.name(i)
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.source.position(name)
    }

    fn is_private(&self, i: usize) -> bool {
        self.source.is_private(i)
    }

    fn convert(&self, i: usize, h: &dyn Hierarchy) -> Rc<Vec<MethodOverload>> {
        self.from
            .get(self.source.name(i), h)
            .and_then(|e| e.overloads)
            .expect("an entry of a definition has overloads")
    }
}

/// The overloads each member of a union has for the method, none where it has no such method.
fn members_overloads(
    name: &str,
    members: &[Methods],
    h: &dyn Hierarchy,
) -> Vec<Vec<MethodOverload>> {
    members
        .iter()
        .map(|m| {
            m.get(name, h)
                .and_then(|e| e.overloads)
                .map(|o| o.to_vec())
                .unwrap_or_default()
        })
        .collect()
}

impl LazyOverloads {
    fn new(pending: Pending) -> LazyOverloads {
        LazyOverloads {
            value: OnceCell::new(),
            pending: RefCell::new(Some(pending)),
        }
    }

    /// Whether this is a class's entry still to be converted.
    fn converts(&self) -> bool {
        matches!(*self.pending.borrow(), Some(Pending::Convert(..)))
    }

    /// The overloads of each member, for a union's entry that nothing has joined yet.
    fn unjoined(&self, h: &dyn Hierarchy) -> Option<Vec<Vec<MethodOverload>>> {
        if self.value.get().is_some() {
            return None;
        }
        let (name, members) = match &*self.pending.borrow() {
            Some(Pending::Join(name, members)) => (name.clone(), members.clone()),
            _ => return None,
        };
        Some(members_overloads(&name, &members, h))
    }

    /// `Entry#force`.
    fn force(&self, h: &dyn Hierarchy) -> &Option<Rc<Vec<MethodOverload>>> {
        if self.value.get().is_none() {
            let pending = self.pending.borrow_mut().take();
            let (name, members) = match pending {
                Some(Pending::Join(name, members)) => (name, members),
                Some(Pending::Convert(source, i)) => {
                    let _ = self.value.set(Some(source.convert(i, h)));
                    return self.value.get().expect("set above");
                }
                // Being forced already; the first value stays.
                None => return self.value.get_or_init(|| None),
            };
            // Steep reads each member's entry when it builds the union; reading it here
            // instead answers the same, since a member's joined entries were forced when the
            // union listed its methods, and converting a class's entry or applying a
            // substitution draws no fresh variable.
            let overloadss = members_overloads(&name, &members, h);
            let joined = h.join_overloads(overloadss);
            // A join that reads this entry again has set it already; the first value stays,
            // as Steep's `@overloads` does once set.
            let _ = self.value.set(joined.map(Rc::new));
        }
        self.value.get().expect("set above")
    }
}

/// One entry as inserted, and its lazy overloads, which hold `overloads: None` in the entry
/// until they are forced.
#[derive(Clone)]
struct Slot {
    entry: Entry,
    lazy: Option<Rc<LazyOverloads>>,
}

/// The common methods of a union's members, in the order `union_shape` lists them, and
/// whether each is private. Their entries join, so `Joins` makes them, not `convert`.
struct UnionNames {
    names: Vec<String>,
    private: Vec<bool>,
    /// The positions of `names`, sorted by name.
    by_name: Vec<u32>,
}

impl MethodSource for UnionNames {
    fn len(&self) -> usize {
        self.names.len()
    }

    fn name(&self, i: usize) -> &str {
        &self.names[i]
    }

    fn position(&self, name: &str) -> Option<usize> {
        let k = self
            .by_name
            .binary_search_by(|&i| self.names[i as usize].as_str().cmp(name))
            .ok()?;
        Some(self.by_name[k] as usize)
    }

    fn is_private(&self, i: usize) -> bool {
        self.private[i]
    }

    fn convert(&self, _: usize, _: &dyn Hierarchy) -> Rc<Vec<MethodOverload>> {
        unreachable!("a union's entries join")
    }
}

/// The joins of a union's entries, one per common method, made when the entry is first
/// read. They are kept here rather than in the slots, because a table cloned before an
/// entry is made makes that slot again, and two joins of one entry would draw fresh
/// variables twice where Steep draws them once.
struct Joins {
    members: Rc<Vec<Methods>>,
    lazies: Vec<OnceCell<Rc<LazyOverloads>>>,
}

/// The entries of a definition's shape, or of a union's, each made when it is first read,
/// and the entries inserted over them.
#[derive(Clone)]
struct DefinitionTable {
    source: Rc<dyn MethodSource>,
    /// Whether the private methods of `source` are not in the table at all.
    without_private: bool,
    /// For a union's table: how its entries join.
    joins: Option<Rc<Joins>>,
    slots: Vec<OnceCell<Box<Slot>>>,
    /// Entries inserted since: one with the name of a method of `source` takes its place,
    /// and the others follow the methods of `source`.
    own: OrderedMap<String, Slot>,
}

impl DefinitionTable {
    fn new(source: Rc<dyn MethodSource>, without_private: bool) -> DefinitionTable {
        DefinitionTable {
            slots: (0..source.len()).map(|_| OnceCell::new()).collect(),
            source,
            without_private,
            joins: None,
            own: OrderedMap::default(),
        }
    }

    fn has(&self, i: usize) -> bool {
        !(self.without_private && self.source.is_private(i))
    }

    /// The position of a method of `source` in the table.
    fn source_position(&self, name: &str) -> Option<usize> {
        self.source.position(name).filter(|&i| self.has(i))
    }

    /// The entry of the method of `source` at `i`, unless one was inserted over it.
    fn source_slot(&self, i: usize) -> &Slot {
        self.slots[i].get_or_init(|| {
            let name = self.source.name(i);
            let lazy = match &self.joins {
                Some(j) => j.lazies[i]
                    .get_or_init(|| {
                        Rc::new(LazyOverloads::new(Pending::Join(
                            name.to_string(),
                            j.members.clone(),
                        )))
                    })
                    .clone(),
                None => Rc::new(LazyOverloads::new(Pending::Convert(self.source.clone(), i))),
            };
            Box::new(Slot {
                entry: Entry {
                    method_name: name.to_string(),
                    overloads: None,
                    private_method: self.source.is_private(i),
                },
                lazy: Some(lazy),
            })
        })
    }

    fn slot(&self, name: &str) -> Option<&Slot> {
        if let Some(s) = self.own.get_by(name) {
            return Some(s);
        }
        Some(self.source_slot(self.source_position(name)?))
    }

    /// The names, in insertion order.
    fn names(&self) -> impl Iterator<Item = &str> {
        (0..self.source.len())
            .filter(|&i| self.has(i))
            .map(|i| self.source.name(i))
            .chain(
                self.own
                    .keys()
                    .filter(|n| self.source_position(n).is_none())
                    .map(String::as_str),
            )
    }

    /// Whether `name` is a method of `source` whose entry is not made yet: it would convert.
    /// A union's entry would join instead, which `key` must do, so it counts as made.
    fn unmade(&self, name: &str) -> Option<bool> {
        if self.own.contains_key_by(name) {
            return Some(false);
        }
        let i = self.source_position(name)?;
        Some(self.joins.is_none() && self.slots[i].get().is_none())
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.source_position(name)
            .or_else(|| self.own.position(name).map(|i| self.source.len() + i))
    }
}

/// Where the entries of a `Methods` are.
#[derive(Clone)]
enum Table {
    /// Inserted one by one, in the order the builder inserted them.
    Built(Rc<OrderedMap<String, Slot>>),
    /// Every method of a definition, with the entries inserted since.
    Definition(Rc<DefinitionTable>),
}

impl Default for Table {
    fn default() -> Table {
        Table::Built(Rc::default())
    }
}

/// `Shape::Methods`: the entries as built, and the substitutions pushed on
/// them since, applied when an entry is read.
///
/// The entries are shared, not copied, between a shape and every shape
/// substituted from it: Steep's builder caches one shape per class and
/// pushes a substitution on it for every use, so a copy per use would cost
/// a copy of every method of the class. A public shape shares them too, and
/// leaves the private entries out as it reads them.
#[derive(Clone, Default)]
pub struct Methods {
    substs: Rc<Vec<Substitution>>,
    table: Table,
    /// Whether the private entries of `table` are left out (`public_methods`).
    public_only: bool,
    resolved: Rc<Resolved>,
}

impl fmt::Debug for Methods {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Methods")
            .field("substs", &self.substs)
            .field("methods", &self.names().collect::<Vec<_>>())
            .finish()
    }
}

impl Methods {
    /// The entries of `source`, each made when it is first read.
    pub fn from_source(source: Rc<dyn MethodSource>) -> Methods {
        Methods {
            table: Table::Definition(Rc::new(DefinitionTable::new(source, false))),
            ..Methods::default()
        }
    }

    /// A union's entries: one per name of `common`, with whether it is private, whose
    /// overloads are those of the entry of each of `members` joined, which
    /// `Hierarchy::join_overloads` does when the entry is first read. Each slot is made when it
    /// is first read, since a program calls few of a union's methods.
    pub fn union(common: Vec<(String, bool)>, members: Rc<Vec<Methods>>) -> Methods {
        let (names, private): (Vec<String>, Vec<bool>) = common.into_iter().unzip();
        let mut by_name: Vec<u32> = (0..names.len() as u32).collect();
        by_name.sort_by(|&a, &b| names[a as usize].cmp(&names[b as usize]));
        let joins = Joins {
            members,
            lazies: (0..names.len()).map(|_| OnceCell::new()).collect(),
        };
        let mut table = DefinitionTable::new(
            Rc::new(UnionNames {
                names,
                private,
                by_name,
            }),
            false,
        );
        table.joins = Some(Rc::new(joins));
        Methods {
            table: Table::Definition(Rc::new(table)),
            ..Methods::default()
        }
    }

    /// The names of the entries, in insertion order.
    fn names(&self) -> Box<dyn Iterator<Item = &str> + '_> {
        let public_only = self.public_only;
        match &self.table {
            Table::Built(map) => Box::new(
                map.iter()
                    .filter(move |(_, s)| !(public_only && s.entry.private_method))
                    .map(|(n, _)| n.as_str()),
            ),
            Table::Definition(t) => {
                if public_only {
                    Box::new(t.names().filter(move |n| t.slot_private(n) == Some(false)))
                } else {
                    Box::new(t.names())
                }
            }
        }
    }

    /// The position of the entry of `name` in the table, private or not.
    fn position(&self, name: &str) -> Option<usize> {
        match &self.table {
            Table::Built(map) => map.position(name),
            Table::Definition(t) => t.position(name),
        }
    }

    fn slot(&self, name: &str) -> Option<&Slot> {
        let slot = match &self.table {
            Table::Built(map) => map.get_by(name)?,
            Table::Definition(t) => t.slot(name)?,
        };
        (!(self.public_only && slot.entry.private_method)).then_some(slot)
    }

    /// Inserts a slot. A definition's table keeps its methods and takes the slot over them;
    /// a public shape keeps only its public entries.
    fn insert_slot(&mut self, name: &str, slot: Slot) {
        if self.public_only {
            self.table = match &self.table {
                Table::Built(map) => {
                    let mut public = OrderedMap::default();
                    for (n, s) in map.iter().filter(|(_, s)| !s.entry.private_method) {
                        public.insert(n.clone(), s.clone());
                    }
                    Table::Built(Rc::new(public))
                }
                Table::Definition(t) => {
                    let mut public = (**t).clone();
                    public.without_private = true;
                    public.own = OrderedMap::default();
                    for (n, s) in t.own.iter().filter(|(_, s)| !s.entry.private_method) {
                        public.own.insert(n.clone(), s.clone());
                    }
                    Table::Definition(Rc::new(public))
                }
            };
            self.public_only = false;
        }
        match &mut self.table {
            Table::Built(map) => Rc::make_mut(map).insert(name.to_string(), slot),
            Table::Definition(t) => Rc::make_mut(t).own.insert(name.to_string(), slot),
        }
        // The clones that share the old cache keep their entries.
        self.resolved = Rc::default();
    }

    /// `key?`: forces a lazy union entry, as `has_method_type?` does. A class's entry always
    /// has a method type, so it waits.
    pub fn key(&self, name: &str, h: &dyn Hierarchy) -> bool {
        if let Table::Definition(t) = &self.table
            && t.unmade(name) == Some(true)
        {
            // An entry of a definition not yet made would convert; making it is not needed
            // to say so.
            return !(self.public_only && t.slot_private(name) == Some(true));
        }
        let Some(slot) = self.slot(name) else {
            return false;
        };
        match &slot.lazy {
            Some(lazy) if lazy.converts() => true,
            Some(lazy) => lazy.force(h).is_some(),
            None => slot.entry.has_method_type(),
        }
    }

    /// The entry as inserted, without the substitutions. A lazy entry is
    /// read with no overloads.
    pub fn raw(&self, name: &str) -> Option<&Entry> {
        self.slot(name).map(|s| &s.entry)
    }

    /// Whether the entry of `name`, if there is one, is private; reading it makes no entry.
    pub fn private_method(&self, name: &str) -> Option<bool> {
        let private = match &self.table {
            Table::Definition(t) => t.slot_private(name)?,
            Table::Built(map) => map.get_by(name)?.entry.private_method,
        };
        (!(self.public_only && private)).then_some(private)
    }

    /// `[]=`.
    pub fn insert(&mut self, name: &str, entry: Entry) {
        self.insert_slot(name, Slot { entry, lazy: None });
    }

    /// The overloads of each member of a union for `name`, with the substitutions applied,
    /// where joining them takes more than `limit` combinations and nothing has joined them yet.
    pub fn large_join(
        &self,
        name: &str,
        limit: usize,
        h: &dyn Hierarchy,
    ) -> Option<Vec<Vec<MethodOverload>>> {
        let members = self.slot(name)?.lazy.as_ref()?.unjoined(h)?;
        let combinations = members
            .iter()
            .fold(1usize, |n, os| n.saturating_mul(os.len()));
        if combinations <= limit {
            return None;
        }
        let s = self.subst();
        Some(
            members
                .into_iter()
                .map(|os| os.iter().map(|o| o.subst(s)).collect())
                .collect(),
        )
    }

    /// `[]`: the entry with the substitutions applied.
    pub fn get(&self, name: &str, h: &dyn Hierarchy) -> Option<Entry> {
        if !self.key(name, h) {
            return None;
        }
        let position = self.position(name)?;
        let slot = self.slot(name)?;
        let entry = |overloads| Entry {
            method_name: name.to_string(),
            overloads,
            private_method: slot.entry.private_method,
        };
        if let Some(o) = self.resolved.overloads.borrow().get(&position) {
            return Some(entry(o.clone()));
        }
        let overloads = match &slot.lazy {
            Some(lazy) => lazy.force(h).as_ref(),
            None => slot.entry.overloads.as_ref(),
        };
        let s = self.subst();
        if s.is_empty() {
            return Some(entry(overloads.cloned()));
        }
        // An unchanged overload list can retain its shared method types and locations.
        let resolved = overloads.map(|os| {
            if os.iter().any(|o| o.method_type.affected_by(s)) {
                Rc::new(os.iter().map(|o| o.subst(s)).collect())
            } else {
                Rc::clone(os)
            }
        });
        self.resolved
            .overloads
            .borrow_mut()
            .insert(position, resolved.clone());
        Some(entry(resolved))
    }

    /// `each`: every entry that has a method type, in insertion order.
    pub fn each(&self, h: &dyn Hierarchy) -> Vec<(String, Entry)> {
        self.names()
            .filter_map(|n| self.get(n, h).map(|e| (n.to_string(), e)))
            .collect()
    }

    /// `each_name`: forces every lazy entry, as `each` does.
    pub fn each_name(&self, h: &dyn Hierarchy) -> Vec<String> {
        self.names()
            .filter(|n| self.key(n, h))
            .map(str::to_string)
            .collect()
    }

    pub fn subst(&self) -> &Substitution {
        self.resolved.subst.get_or_init(|| {
            let mut ss = Substitution::empty();
            for s in self.substs.iter() {
                ss.merge_in(s, true);
            }
            ss
        })
    }

    pub fn push_substitution(&self, s: Substitution) -> Methods {
        let mut substs = Vec::with_capacity(self.substs.len() + 1);
        substs.extend(self.substs.iter().cloned());
        substs.push(s);
        Methods {
            substs: Rc::new(substs),
            table: self.table.clone(),
            public_only: self.public_only,
            resolved: Rc::default(),
        }
    }

    /// `merge!`: every entry of `other`, substituted, put in this one;
    /// `keep` says whether an entry already here stays over the new one. An entry that stays
    /// is not inserted again: it may be one not yet read, whose `Entry` holds no overloads.
    ///
    /// Merging a definition's entries into an empty one, as a tuple's, a record's, and a
    /// proc's shape merge `Array`'s, `Hash`'s, and `Proc`'s, reads each entry of `other`
    /// when it is first read here instead: reading one converts and substitutes, which draws
    /// no fresh variable, so the entries answer the same.
    pub fn merge(&mut self, other: &Methods, keep: Option<&KeepEntry>, h: &dyn Hierarchy) {
        if let (Table::Built(mine), Table::Definition(theirs)) = (&self.table, &other.table)
            && mine.is_empty()
            && !self.public_only
            && theirs.own.is_empty()
            && theirs.joins.is_none()
        {
            let source = MergedSource {
                from: other.clone(),
                source: theirs.source.clone(),
            };
            self.table = Table::Definition(Rc::new(DefinitionTable::new(
                Rc::new(source),
                theirs.without_private || other.public_only,
            )));
            self.resolved = Rc::default();
            return;
        }
        for (name, entry) in other.each(h) {
            if let (Some(keep), Some(old)) = (keep, self.raw(&name))
                && keep(old, &entry)
            {
                continue;
            }
            self.insert(&name, entry);
        }
    }

    pub fn public_methods(&self) -> Methods {
        Methods {
            substs: self.substs.clone(),
            table: self.table.clone(),
            public_only: true,
            resolved: Rc::default(),
        }
    }

    /// Whether the entry of `name` lists as a method in `to_s`: forcing would show, except
    /// that a lazy entry not yet forced is listed.
    fn listed(&self, name: &str) -> bool {
        if let Table::Definition(t) = &self.table
            && t.unmade(name) == Some(true)
        {
            return true;
        }
        match self.slot(name) {
            Some(Slot { lazy: Some(l), .. }) => l.value.get().is_none_or(|v| v.is_some()),
            Some(Slot { entry, lazy: None }) => entry.has_method_type(),
            None => false,
        }
    }
}

impl DefinitionTable {
    /// Whether the entry of `name` is private, without making it.
    fn slot_private(&self, name: &str) -> Option<bool> {
        if let Some(s) = self.own.get_by(name) {
            return Some(s.entry.private_method);
        }
        self.source_position(name)
            .map(|i| self.source.is_private(i))
    }
}

#[derive(Clone, Debug)]
pub struct Shape {
    pub ty: Ty,
    pub private: bool,
    pub methods: Methods,
}

impl Shape {
    /// `Shape.new(type:, private:)`, with no methods.
    pub fn new(ty: Ty, private: bool) -> Shape {
        Shape {
            ty,
            private,
            methods: Methods::default(),
        }
    }

    pub fn subst(&self, s: &Substitution, ty: Option<Ty>) -> Shape {
        Shape {
            ty: ty.unwrap_or_else(|| self.ty.subst(s)),
            private: self.private,
            methods: self.methods.push_substitution(s.clone()),
        }
    }

    /// `update(type:)`.
    pub fn with_type(&self, ty: Ty) -> Shape {
        Shape { ty, ..self.clone() }
    }

    pub fn public_shape(&self) -> Shape {
        if !self.private {
            self.clone()
        } else {
            Shape {
                ty: self.ty.clone(),
                private: false,
                methods: self.methods.public_methods(),
            }
        }
    }
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `to_s` forces every entry; with no hierarchy to join with, a lazy entry not yet
        // forced is listed as a method, which it is unless its join turns out empty.
        let mut names: Vec<&str> = self
            .methods
            .names()
            .filter(|n| self.methods.listed(n))
            .collect();
        names.sort();
        // Steep's `to_s` has no closing `>`.
        write!(
            f,
            "#<Steep::Interface::Shape: type={}, private?={}, methods={{{}}}",
            self.ty,
            self.private,
            names.join(", ")
        )
    }
}
