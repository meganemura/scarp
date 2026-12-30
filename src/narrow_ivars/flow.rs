//! What the check of one file has seen of the writes of instance variables so far, and which of
//! them one piece of code may write on the `self` of a construction.
//!
//! Steep drops the environment of some parts of a node, as of the arguments of a call or the body
//! of an `ensure`. A local loses a write there. A narrowed variable may not: so every write adds to
//! the variable's count (`touch`), and the construction takes a narrowing away where the count grew
//! inside such a node.
//!
//! The boundary: it reads `writes::Program` and the ancestors of RBS, and keeps its state for the
//! one file that this thread checks.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, RwLock};

use super::writes::{ANY, Code, Program, Reach, runs_at_once};
use crate::hashed::{HashMap, HashSet};
use crate::rbs::ast::{TypeName, TypeNameData};
use crate::rbs::builder::DefinitionBuilder;
use crate::ruby::ast::{Node, Value};
use crate::ruby::node_helper::{each_child_node, each_descendant_node};
use crate::types::{NameKind, Ty};

static PROGRAM: RwLock<Option<Arc<Program>>> = RwLock::new(None);

/// Reads the project's Ruby files, before the first is checked. A file that does not parse is
/// reported by its own check and writes nothing here.
pub(crate) fn read_project(paths: impl IntoIterator<Item = std::path::PathBuf>) {
    let trees: Vec<Node> = paths
        .into_iter()
        .filter_map(|p| {
            let code = std::fs::read(&p).ok()?;
            crate::ruby::translate::parse(&code, &p.to_string_lossy()).ok()?
        })
        .collect();
    *PROGRAM.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(Program::of(&trees)));
}

#[derive(Default)]
struct State {
    program: Option<Arc<Program>>,
    counts: HashMap<String, u64>,
    any: u64,
    /// The count of a variable where a node read or wrote it.
    seen: HashMap<usize, u64>,
    owners: HashMap<Vec<String>, Rc<Reach>>,
    /// Variables to widen at the start of a block, by the block's body.
    blocks: HashMap<usize, Vec<String>>,
    /// The method being checked: its name and where it writes each variable.
    defs: Vec<(String, Vec<(String, usize)>)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Starts the check of a file.
pub(crate) fn start_file() {
    let program = PROGRAM.read().unwrap_or_else(|e| e.into_inner()).clone();
    STATE.with(|s| {
        *s.borrow_mut() = State {
            program,
            ..State::default()
        }
    });
}

fn id(node: &Node) -> usize {
    std::ptr::from_ref(node) as usize
}

/// How often the variable may have been written so far.
pub(crate) fn count(name: &str) -> u64 {
    STATE.with(|s| {
        let s = s.borrow();
        s.any + s.counts.get(name).copied().unwrap_or(0)
    })
}

/// Counts a write of the variable; `ANY` is a write of each.
pub(crate) fn touch(name: &str) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if name == ANY {
            s.any += 1;
        } else {
            *s.counts.entry(name.to_string()).or_insert(0) += 1;
        }
    })
}

/// Remembers when `node` read or wrote the variable.
pub(crate) fn see(node: &Node, name: &str) {
    let now = count(name);
    STATE.with(|s| s.borrow_mut().seen.insert(id(node), now));
}

/// Whether nothing may have written the variable since `node` read it: a test of the value says
/// nothing of the variable otherwise, as in `if @user&.leave(self)`.
pub(crate) fn still(node: &Node, name: &str) -> bool {
    let now = count(name);
    STATE.with(|s| s.borrow().seen.get(&id(node)) == Some(&now))
}

pub(crate) fn enter_def(node: &Node) {
    let name = node
        .children
        .get(if node.ty == "def" { 0 } else { 1 })
        .and_then(Value::sym)
        .unwrap_or("");
    let writes = each_descendant_node(node)
        .into_iter()
        .filter(|n| n.ty == "ivasgn")
        .map(|n| {
            (
                n.children.first().and_then(Value::sym).unwrap_or("").into(),
                n.loc.expression.map_or(usize::MAX, |r| r.start),
            )
        })
        .collect();
    STATE.with(|s| s.borrow_mut().defs.push((name.to_string(), writes)));
}

pub(crate) fn leave_def() {
    STATE.with(|s| s.borrow_mut().defs.pop());
}

fn def_name() -> String {
    STATE.with(|s| {
        s.borrow()
            .defs
            .last()
            .map_or(String::new(), |d| d.0.clone())
    })
}

/// The names of the classes that `self` may be an object of, or empty where the type names none.
fn names_of(ty: &Ty) -> Vec<String> {
    let mut out = Vec::new();
    collect(ty, &mut out);
    out
}

fn collect(ty: &Ty, out: &mut Vec<String>) {
    match ty {
        Ty::Name {
            kind: NameKind::Instance | NameKind::Singleton,
            name,
            ..
        } => out.push(name.to_s()),
        Ty::Union(ts) | Ty::Intersection(ts) => ts.iter().for_each(|t| collect(t, out)),
        _ => {}
    }
}

fn type_name(path: &str) -> TypeName {
    let mut parts: Vec<String> = path
        .trim_start_matches("::")
        .split("::")
        .map(str::to_string)
        .collect();
    let name = parts.pop().unwrap_or_default();
    TypeName::from_data(TypeNameData {
        absolute: true,
        path: parts,
        name,
    })
}

/// The class and everything above it, by name; `None` where no signature says.
fn above(definitions: &DefinitionBuilder<'_>, path: &str) -> Option<HashSet<String>> {
    let name = type_name(path);
    definitions.env.normalized_module_class_entry(&name)?;
    let ancestors = definitions
        .ancestor_builder()
        .instance_ancestors(&name)
        .ok()?;
    let mut out: HashSet<String> = ancestors
        .ancestors
        .iter()
        .map(|a| a.name().to_s())
        .collect();
    out.insert(name.to_s());
    Some(out)
}

fn reach(definitions: &DefinitionBuilder<'_>, self_type: &Ty, program: &Program) -> Rc<Reach> {
    let selves = names_of(self_type);
    if let Some(o) = STATE.with(|s| s.borrow().owners.get(&selves).cloned()) {
        return o;
    }
    let tops: Vec<Option<HashSet<String>>> = selves.iter().map(|n| above(definitions, n)).collect();
    // A class with no signature may stand anywhere.
    let lines: Vec<(String, Option<HashSet<String>>)> = program
        .classes
        .iter()
        .map(|c| (type_name(c).to_s(), above(definitions, c)))
        .collect();
    let related = |class: &str, line: &Option<HashSet<String>>| {
        let Some(line) = line else { return true };
        if tops.is_empty() {
            return true;
        }
        selves.iter().zip(&tops).any(|(name, top)| {
            let Some(top) = top else { return true };
            top.contains(class)
                || line.contains(name)
                // Some class below self's holds the module.
                || lines.iter().any(|(_, other)| {
                    other
                        .as_ref()
                        .is_some_and(|o| o.contains(name) && o.contains(class))
                })
        })
    };
    let apart: HashSet<String> = program
        .classes
        .iter()
        .zip(&lines)
        .filter(|(_, (name, line))| !related(name, line))
        .map(|(c, _)| c.clone())
        .collect();
    let made = Rc::new(program.reach(selves.clone(), apart));
    STATE.with(|s| s.borrow_mut().owners.insert(selves, made.clone()));
    made
}

fn program() -> Option<Arc<Program>> {
    STATE.with(|s| s.borrow().program.clone())
}

/// Whether a thread may write the variable at any time.
pub(crate) fn shared(definitions: &DefinitionBuilder<'_>, self_type: &Ty, name: &str) -> bool {
    let Some(program) = program() else {
        return true;
    };
    let reach = reach(definitions, self_type, &program);
    reach.threads.iter().any(|n| n == name || n == ANY)
}

fn written(definitions: &DefinitionBuilder<'_>, self_type: &Ty, code: &Code) -> Vec<String> {
    let Some(program) = program() else {
        return vec![ANY.to_string()];
    };
    let reach = reach(definitions, self_type, &program);
    program.written_by(code, &reach)
}

/// The variables that the node may write, with all the code inside it.
pub(crate) fn inside(
    definitions: &DefinitionBuilder<'_>,
    self_type: &Ty,
    node: &Node,
) -> Vec<String> {
    written(definitions, self_type, &Code::of(node, &def_name()))
}

/// The variables that the call itself may write, once its receiver and arguments have their
/// values.
pub(crate) fn by_call(
    definitions: &DefinitionBuilder<'_>,
    self_type: &Ty,
    node: &Node,
) -> Vec<String> {
    let mut code = Code::default();
    code.step(node, &def_name());
    // A write is counted where it is typed.
    if matches!(node.ty, "ivasgn" | "op_asgn" | "or_asgn" | "and_asgn") {
        return Vec::new();
    }
    written(definitions, self_type, &code)
}

/// Says which variables have their declared type again at the start of the block: the ones the
/// block writes, since it may run again, and, where the method may keep the block, the ones that
/// other code writes before it runs.
pub(crate) fn enter_block(
    definitions: &DefinitionBuilder<'_>,
    self_type: &Ty,
    call: &Node,
    body: &Node,
) {
    let mut names = inside(definitions, self_type, body);
    let method = call.children.get(1).and_then(Value::sym).unwrap_or("super");
    let project = program().is_some_and(|p| p.defines(method));
    if call.ty == "lambda" || project || !runs_at_once(method) || threads(call) {
        names.extend(elsewhere(definitions, self_type, call));
    }
    STATE.with(|s| s.borrow_mut().blocks.insert(id(body), names));
}

/// `Thread.new`, `Hash.new`, `Enumerator.new`: the name says nothing of the block.
fn threads(call: &Node) -> bool {
    call.child_node(0).is_some_and(|r| r.ty == "const")
        && matches!(
            call.children.get(1).and_then(Value::sym),
            Some("new" | "start" | "fork")
        )
}

fn elsewhere(definitions: &DefinitionBuilder<'_>, self_type: &Ty, call: &Node) -> Vec<String> {
    let Some(program) = program() else {
        return vec![ANY.to_string()];
    };
    let reach = reach(definitions, self_type, &program);
    let current = def_name();
    let mut out: Vec<String> = program
        .bodies()
        .filter(|((class, _), body, name)| {
            !reach.apart.contains(class)
                && *name != "initialize"
                // The method itself is taken to run once. One of its name below or above it runs
                // before or after it.
                && !(*name == current && reach.selves.contains(&type_name(body).to_s()))
        })
        .map(|((_, variable), _, _)| variable.clone())
        .collect();
    let start = call.loc.expression.map_or(0, |r| r.start);
    STATE.with(|s| {
        if let Some((_, writes)) = s.borrow().defs.last() {
            let later = writes.iter().filter(|(_, at)| *at >= start);
            out.extend(later.map(|(name, _)| name.clone()));
        }
    });
    out
}

/// What `enter_block` said of the block with this body.
pub(crate) fn at_block(body: Option<&Node>) -> Vec<String> {
    let Some(body) = body else { return Vec::new() };
    STATE.with(|s| {
        s.borrow()
            .blocks
            .get(&id(body))
            .cloned()
            .unwrap_or_default()
    })
}

/// Whether `break` may leave the loop, or `retry` start the node again.
pub(crate) fn jumps(node: &Node, ty: &str) -> bool {
    each_child_node(node).any(|c| {
        c.ty == ty
            || !matches!(c.ty, "def" | "defs" | "class" | "module" | "sclass") && jumps(c, ty)
    })
}
