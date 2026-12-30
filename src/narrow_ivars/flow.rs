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

use super::writes::{ANY, Code, Program, Reach, runs_block_at_once};
use crate::hashed::{HashMap, HashSet};
use crate::rbs::ast::{Decl, Member, TypeName, TypeNameData};
use crate::rbs::builder::DefinitionBuilder;
use crate::ruby::ast::{Node, Value};
use crate::ruby::node_helper::each_child_node;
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
    /// Variables to widen at the start of a block, by the block's body.
    blocks: HashMap<usize, Vec<String>>,
    /// The method being checked: its name and where it writes each variable.
    defs: Vec<(String, Vec<(String, usize)>)>,
    /// The variables that the file names. No other can be narrowed in it.
    read: HashSet<String>,
    /// What `written` said, by the reach and the code: most code is one call by a name that comes
    /// again.
    said: HashMap<(usize, Code), Vec<String>>,
    /// Locals of the file that may hold a nil that no signature says.
    doubted: HashSet<String>,
}

/// A class and everything above it, by name; `None` where no signature says.
type Line = (String, Option<HashSet<String>>);

/// What the signatures say of the classes, which is the same for each file of a target.
#[derive(Default)]
struct Ancestry {
    /// The project's classes, in the order of `Program::classes`.
    lines: Rc<Vec<Line>>,
    owners: HashMap<(Vec<String>, bool), Rc<Reach>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    /// By the address of the target's signatures, which outlive the thread that checks with them.
    static LAST: RefCell<Option<(usize, Ty, Rc<Reach>)>> = const { RefCell::new(None) };
    static ANCESTRIES: RefCell<HashMap<usize, Ancestry>> = RefCell::default();
}

/// Starts the check of a file.
pub(crate) fn start_file(file: Option<&Node>) {
    let mut read = HashSet::default();
    if let Some(file) = file {
        variables_of(file, &mut read);
    }
    let program = PROGRAM.read().unwrap_or_else(|e| e.into_inner()).clone();
    STATE.with(|s| {
        *s.borrow_mut() = State {
            program,
            read,
            ..State::default()
        }
    });
}

fn variables_of(node: &Node, into: &mut HashSet<String>) {
    if matches!(node.ty, "ivar" | "ivasgn")
        && let Some(name) = node.children.first().and_then(Value::sym)
    {
        into.insert(name.to_string());
    }
    for child in each_child_node(node) {
        variables_of(child, into);
    }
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

/// The local may hold a nil that its type does not say.
pub(crate) fn doubt(name: &str) {
    STATE.with(|s| s.borrow_mut().doubted.insert(name.to_string()));
}

pub(crate) fn doubted(name: &str) -> bool {
    STATE.with(|s| s.borrow().doubted.contains(name))
}

/// Where the node writes instance variables of self itself. A write in code that runs again
/// comes after everything in that code.
fn writes_in(node: &Node, again: bool, end: usize, into: &mut Vec<(String, usize)>) {
    let again = again
        || matches!(
            node.ty,
            "while"
                | "until"
                | "while_post"
                | "until_post"
                | "for"
                | "block"
                | "numblock"
                | "itblock"
        )
        || node.ty == "rescue" && jumps(node, "retry");
    let mut code = Code::default();
    code.step(node, "");
    // An assignment writes when its value is there.
    let own = node.loc.expression.map_or(usize::MAX, |r| r.end);
    let at = own.max(end);
    let end = if matches!(
        node.ty,
        "masgn" | "mlhs" | "op_asgn" | "or_asgn" | "and_asgn"
    ) {
        at
    } else if node.ty == "if"
        && let (Some(condition), Some(branch)) = (
            node.child_node(0),
            node.child_node(1).or(node.child_node(2)),
        )
        && let (Some(c), Some(b)) = (condition.loc.expression, branch.loc.expression)
        && c.start > b.start
    {
        // `@user = nil if keep { ... }`: the condition runs first.
        own
    } else {
        0
    };
    into.extend(
        code.writes
            .into_iter()
            .map(|name| (name, if again { usize::MAX } else { at })),
    );
    for child in each_child_node(node) {
        writes_in(child, again, end, into);
    }
}

pub(crate) fn enter_def(node: &Node) {
    let name = node
        .children
        .get(if node.ty == "def" { 0 } else { 1 })
        .and_then(Value::sym)
        .unwrap_or("");
    let mut writes = Vec::new();
    writes_in(node, false, 0, &mut writes);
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
    let builder = definitions.ancestor_builder();
    let own = builder.instance_ancestors(&name).ok()?;
    let class = builder.singleton_ancestors(&name).ok()?;
    // A module may be mixed into the objects or into the class itself.
    let mut out: HashSet<String> = own
        .ancestors
        .iter()
        .chain(&class.ancestors)
        .map(|a| a.name().to_s())
        .collect();
    out.insert(name.to_s());
    Some(out)
}

fn method_names(decl: &Decl) -> impl Iterator<Item = &str> {
    crate::rbs::env::decl_members(decl)
        .iter()
        .filter_map(|m| match m {
            Member::MethodDefinition { name, .. } => Some(name.as_str()),
            Member::Alias { new_name, .. } => Some(new_name.as_str()),
            _ => None,
        })
}

fn reach(definitions: &DefinitionBuilder<'_>, self_type: &Ty, program: &Program) -> Rc<Reach> {
    let target = std::ptr::from_ref(definitions.env) as usize;
    let last = LAST.with(|l| {
        let l = l.borrow();
        let (at, ty, reach) = l.as_ref()?;
        (*at == target && ty == self_type).then(|| reach.clone())
    });
    if let Some(reach) = last {
        return reach;
    }
    let reach = reach_of(definitions, self_type, program);
    LAST.with(|l| *l.borrow_mut() = Some((target, self_type.clone(), reach.clone())));
    reach
}

fn reach_of(definitions: &DefinitionBuilder<'_>, self_type: &Ty, program: &Program) -> Rc<Reach> {
    let selves = names_of(self_type);
    // Any code can reach a class by its name.
    let class = matches!(
        self_type,
        Ty::Name {
            kind: NameKind::Singleton,
            ..
        }
    );
    let key = (selves.clone(), class);
    let target = std::ptr::from_ref(definitions.env) as usize;
    let known = ANCESTRIES.with(|a| {
        let a = a.borrow();
        let ancestry = a.get(&target)?;
        Some((ancestry.lines.clone(), ancestry.owners.get(&key).cloned()))
    });
    let lines = match known {
        Some((_, Some(reach))) => return reach,
        Some((lines, None)) => lines,
        None => {
            // A class with no signature may stand anywhere.
            let lines: Rc<Vec<Line>> = Rc::new(
                program
                    .classes
                    .iter()
                    .map(|c| (type_name(c).to_s(), above(definitions, c)))
                    .collect(),
            );
            ANCESTRIES.with(|a| {
                a.borrow_mut().entry(target).or_default().lines = lines.clone();
            });
            lines
        }
    };
    let tops: Vec<Option<HashSet<String>>> = selves.iter().map(|n| above(definitions, n)).collect();
    // What the classes below each of self's have, as a module that one of them holds.
    let below: Vec<HashSet<&String>> = selves
        .iter()
        .map(|name| {
            lines
                .iter()
                .filter_map(|(_, line)| line.as_ref().filter(|l| l.contains(name)))
                .flatten()
                .collect()
        })
        .collect();
    let related = |class: &str, line: &Option<HashSet<String>>| {
        let Some(line) = line else { return true };
        if tops.is_empty() {
            return true;
        }
        selves
            .iter()
            .zip(&tops)
            .zip(&below)
            .any(|((name, top), below)| {
                let Some(top) = top else { return true };
                top.contains(class) || line.contains(name) || below.contains(&class.to_string())
            })
    };
    let apart: HashSet<String> = program
        .classes
        .iter()
        .zip(lines.iter())
        .filter(|(_, (name, line))| !related(name, line))
        .map(|(c, _)| c.clone())
        .collect();
    let apart = program.without_mixed(apart);
    let own: HashSet<&String> = lines.iter().map(|(name, _)| name).collect();
    let mut above: HashSet<&String> = tops.iter().flatten().flatten().collect();
    for (class, (_, line)) in program.classes.iter().zip(lines.iter()) {
        if !apart.contains(class) {
            above.extend(line.iter().flatten());
        }
    }
    let mut declared = HashSet::default();
    for class in above {
        // Every object has these, and `writes` lists the ones that Ruby calls.
        if own.contains(class)
            || matches!(class.as_str(), "::Object" | "::Kernel" | "::BasicObject")
        {
            continue;
        }
        let entry = definitions
            .env
            .normalized_module_class_entry(&type_name(class));
        for decl in entry.into_iter().flat_map(|e| &e.decls) {
            declared.extend(method_names(&decl.decl));
            // `module TSort[N] : _Sortable[N]` names what it calls there.
            if let Decl::Module { self_types, .. } = &*decl.decl {
                for needed in self_types {
                    if let Some(interface) = definitions.env.interface_decls.get(&needed.name) {
                        declared.extend(method_names(&interface.decl));
                    }
                }
            }
        }
    }
    let made = Rc::new(program.reach(selves, apart, class, &declared));
    ANCESTRIES.with(|a| {
        a.borrow_mut()
            .entry(target)
            .or_default()
            .owners
            .insert(key, made.clone())
    });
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

fn written(definitions: &DefinitionBuilder<'_>, self_type: &Ty, code: Code) -> Vec<String> {
    let Some(program) = program() else {
        return vec![ANY.to_string()];
    };
    let reach = reach(definitions, self_type, &program);
    let key = (Rc::as_ptr(&reach) as usize, code);
    if let Some(said) = STATE.with(|s| s.borrow().said.get(&key).cloned()) {
        return said;
    }
    let mut names = program.written_by(&key.1, &reach);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        names.retain(|n| n == ANY || s.read.contains(n));
        s.said.insert(key, names.clone());
    });
    names
}

/// The variables that the node may write, with all the code inside it.
pub(crate) fn inside(
    definitions: &DefinitionBuilder<'_>,
    self_type: &Ty,
    node: &Node,
) -> Vec<String> {
    written(definitions, self_type, Code::of(node, &def_name()))
}

/// The variables that the call itself may write, once its receiver and arguments have their
/// values.
pub(crate) fn by_call(
    definitions: &DefinitionBuilder<'_>,
    self_type: &Ty,
    node: &Node,
    has_block: bool,
) -> Vec<String> {
    let mut code = Code::default();
    code.step(node, &def_name());
    // A write is counted where it is typed.
    if matches!(node.ty, "ivasgn" | "op_asgn" | "or_asgn" | "and_asgn") {
        return Vec::new();
    }
    if has_block {
        code.has_block();
    }
    written(definitions, self_type, code)
}

/// Says which variables have their declared type again at the start of the block: the ones the
/// block writes, since it may run again, and, where the method may keep the block, the ones that
/// other code writes before it runs.
pub(crate) fn enter_block(
    definitions: &DefinitionBuilder<'_>,
    self_type: &Ty,
    call: &Node,
    parameters: Option<&Node>,
    body: &Node,
) {
    let mut names = inside(definitions, self_type, body);
    // A default of a parameter may write too.
    if let Some(parameters) = parameters {
        names.extend(inside(definitions, self_type, parameters));
    }
    let method = call.children.get(1).and_then(Value::sym).unwrap_or("super");
    let project = program().is_some_and(|p| p.defines(method));
    let lazy = STATE.with(|s| s.borrow().program.is_some()) && lazy(definitions, self_type);
    if call.ty == "lambda" || project || lazy || !runs_block_at_once(call) || threads(call) {
        names.extend(elsewhere(definitions, self_type, call));
    }
    STATE.with(|s| s.borrow_mut().blocks.insert(id(body), names));
}

fn lazy(definitions: &DefinitionBuilder<'_>, self_type: &Ty) -> bool {
    program().is_some_and(|p| reach(definitions, self_type, &p).lazy)
}

/// Whether the code hands `self` to something that may call its methods, as `"#{self}"` does.
pub(crate) fn hands_self(node: &Node) -> bool {
    super::writes::hands_self(node)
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
    let own = |body: &str| reach.selves.contains(&type_name(body).to_s());
    // `initialize` is over before another method runs, but one of a class below goes on after
    // that of the class above.
    let made = |body: &str| {
        own(body)
            || current != "initialize"
                && reach.selves.iter().any(|s| {
                    above(definitions, s).is_some_and(|a| a.contains(&type_name(body).to_s()))
                })
    };
    let mut out: Vec<String> = program
        .bodies(&reach)
        .filter(|(_, body, name)| {
            !(*name == "initialize" && !program.runs_in_initialize(&current) && made(body))
                // The method itself is taken to run once. One of its name below or above it runs
                // before or after it.
                && !(*name == current && own(body))
        })
        .map(|(variable, _, _)| variable.to_string())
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
