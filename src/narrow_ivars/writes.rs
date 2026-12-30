//! Which instance variables a call may write, read from the text of the project's Ruby files.
//!
//! A method is known by its name alone: a text does not show which class a receiver has, so a call
//! may run each method of the project with that name. What is left out then is a write on an object
//! of a class that has nothing to do with the class of `self` (`flow`).
//!
//! `near` follows calls on self. `far` follows calls on any object, which may hold this one. A block, a
//! thread, or a hook of a class that has nothing to do with `self` counts only where some method hands
//! `self` on (`leaks`).
//!
//! The boundary: syntax alone. No type, no signature.

use crate::hashed::{HashMap, HashSet};
use crate::ruby::ast::{Node, Value};
use crate::ruby::node_helper::each_child_node;

/// In place of a variable's name: any variable.
pub const ANY: &str = "*";

/// Names that no method has, for code that runs under no name.
const CALLED_BLOCK: &str = "<called block>";
const SUPER: &str = "<super>";
const IMPLICIT: &str = "<implicit>";
const ANY_METHOD: &str = "<any method>";
/// A call with no block of its own on another value, which may run a block that it kept.
const NO_BLOCK: &str = "<no block>";
/// In front of the name of a call that is handed `self`.
const HANDED: &str = "<handed>";

type Names = std::sync::LazyLock<HashSet<&'static str>>;
static RUNS_AT_ONCE_SET: Names = Names::new(|| RUNS_AT_ONCE.split_whitespace().collect());
static RUNS_NOTHING_SET: Names = Names::new(|| RUNS_NOTHING.split_whitespace().collect());
static HOOKS_SET: Names = Names::new(|| HOOKS.split_whitespace().collect());

fn is_marker(name: &str) -> bool {
    matches!(
        name,
        CALLED_BLOCK | SUPER | IMPLICIT | ANY_METHOD | NO_BLOCK
    ) || name.starts_with(HANDED)
}

/// Code that runs under no name: which bodies a call reaches there depends on the class of `self`,
/// so a set holds the group in place of what they write.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Group {
    /// Every block, as a caller may hand it.
    Block,
    /// A block that its method may keep.
    Kept,
    /// A method that a library calls by itself.
    Hook,
    /// What a macro of a class body names, or its block.
    Callback,
    /// A block that a thread runs.
    Thread,
}

/// The groups that a set can hold, each at its place.
const GROUPS: [&str; 6] = [
    "<caller>",
    "<kept>",
    "<callbacks>",
    "<hooks>",
    "<methods>",
    "<callbacks of others>",
];
const CALLER: usize = 0;
const KEPT: usize = 1;
const CALLBACKS: usize = 2;
const HOOK: usize = 3;
/// Every method of the object.
const EVERY: usize = 4;
/// The callbacks of other classes, as `line.save!` runs one that calls `invoice.reset`.
const OTHERS: usize = 5;

/// Methods that run their block before they return and do not keep it. A method that is not here
/// may keep its block and run it once the variable is nil again.
const RUNS_AT_ONCE: &str = " all? any? blank? catch collect collect_concat count \
    cycle delete_if detect download downto each each_char each_cons each_entry each_key \
    each_line each_pair each_slice each_value each_with_index each_with_object fetch \
    filter filter_map find find_all find_each find_in_batches find_index flat_map \
    each_batch each_record each_byte each_index \
    group_by inject in_batches index index_by index_with keep_if loop map max_by min_by minmax_by \
    none? one? partition reduce reject reverse_each select silence sort sort_by step \
    sum synchronize take_while drop_while tally_by tap then times \
    to_h to_set transaction transform_keys transform_values uniq upto with_index with_lock \
    with_object yield_self zip collect! map! reject! select! filter! sort! sort_by! uniq! \
    transform_values! transform_keys! mktmpdir chdir gsub gsub! sub scan open instrument \
    benchmark with_index_by \
    respond_to content_tag form_with form_for form_tag link_to button_to capture fields_for \
    label content_for cache turbo_frame_tag turbo_stream_from provide ";

/// Methods of Ruby's own that run no other method of the object they are called on. Any other
/// method that the project does not define may run a callback of the object.
const RUNS_NOTHING: &str = " puts print p pp warn raise fail sleep require require_relative \
    format sprintf printf rand srand loop catch throw abort exit lambda proc caller \
    caller_locations block_given? gets system spawn fork Integer Float String Array Hash \
    Rational Complex freeze frozen? class object_id is_a? kind_of? instance_of? nil? \
    instance_variable_get instance_variables instance_variable_defined? itself then tap \
    yield_self binding private public protected module_function attr_reader ";

fn runs_nothing(name: &str) -> bool {
    RUNS_NOTHING_SET.contains(name)
}

/// Whether the method runs no method of its receiver, whatever object that is: `load` and `print`
/// are Ruby's own on self alone.
fn only_asks(name: &str) -> bool {
    matches!(
        name,
        "freeze"
            | "frozen?"
            | "class"
            | "object_id"
            | "is_a?"
            | "kind_of?"
            | "instance_of?"
            | "nil?"
            | "itself"
            | "then"
            | "tap"
            | "yield_self"
            | "instance_variable_get"
            | "instance_variables"
            | "instance_variable_defined?"
    )
}

/// Whether the method gives what its call holds to the setters of the object.
fn sets_attributes(name: &str) -> bool {
    matches!(
        name,
        "assign_attributes"
            | "update"
            | "update!"
            | "update_attributes"
            | "update_attribute"
            | "update_attribute!"
            | "attributes="
            | "with"
    )
}

/// Whether a chain of calls starts at a constant of `Concurrent`.
fn concurrent(node: &Node) -> bool {
    match node.ty {
        "send" | "csend" | "block" | "numblock" | "itblock" => {
            node.child_node(0).is_some_and(concurrent)
        }
        _ => constant_path(node).is_some_and(|(_, p)| p.starts_with("Concurrent")),
    }
}

/// Calls on a list that may be an association, whose `after_add:` names a method of its owner.
fn changes_a_list(name: &str) -> bool {
    matches!(
        name,
        "<<" | "push"
            | "append"
            | "concat"
            | "delete"
            | "destroy"
            | "clear"
            | "build"
            | "create"
            | "create!"
            | "replace"
            | "unshift"
            | "prepend"
            | "insert"
            | "find_or_create_by"
            | "find_or_create_by!"
            | "find_or_initialize_by"
            | "create_or_find_by"
            | "create_or_find_by!"
            | "save"
            | "save!"
            | "update"
            | "update!"
            | "touch"
            | "valid?"
            | "validate"
            | "delete_all"
            | "destroy_all"
    )
}

/// Methods that Ruby or a library calls on an object with no text that says so.
const HOOKS: &str = " each <=> == === eql? hash != ! =~ + - * / % ** < > <= >= << [] coerce call \
    to_s to_str to_a to_ary to_h to_hash to_proc to_sym to_i to_int to_f to_path to_json as_json \
    to_param to_partial_path to_model to_key inspect pretty_print method_missing \
    respond_to_missing? initialize_copy initialize_dup initialize_clone deconstruct \
    deconstruct_keys succ write read marshal_dump encode_with ";

fn is_hook(name: &str) -> bool {
    HOOKS_SET.contains(name)
}

/// Calls that make a callable of a method by its name, to run later.
const MAKES_CALLABLE: [&str; 6] = [
    "method",
    "public_method",
    "instance_method",
    "to_enum",
    "enum_for",
    "to_proc",
];

/// Whether the code hands `self` to something that may call its methods, as `"#{self}"` does.
pub fn hands_self(node: &Node) -> bool {
    let receiver = matches!(node.ty, "send" | "csend");
    node.children.iter().enumerate().any(|(i, child)| {
        !(receiver && i == 0)
            && child.node().is_some_and(|n| {
                n.ty == "self"
                    || matches!(
                        n.ty,
                        "begin"
                            | "splat"
                            | "kwsplat"
                            | "array"
                            | "hash"
                            | "kwargs"
                            | "pair"
                            | "block_pass"
                            | "or"
                            | "and"
                            | "if"
                    ) && hands_self(n)
            })
    })
}

/// Calls whose symbol or string is the name of a method they run.
const SENDS: [&str; 8] = [
    "send",
    "__send__",
    "public_send",
    "try",
    "try!",
    "method",
    "public_method",
    "instance_method",
];

/// Calls on self that hand self on.
const HANDS_SELF_ON: [&str; 6] = ["itself", "tap", "then", "yield_self", "binding", "to_proc"];

/// Blocks of a class body that hold more of a class body.
const CLASS_BODIES: [&str; 9] = [
    "included",
    "prepended",
    "extended",
    "class_methods",
    "class_eval",
    "module_eval",
    "class_exec",
    "module_exec",
    "new",
];

/// Macros of a class body whose symbols name methods that never run in the middle of another
/// method of the object: around an action, or as what the macro makes public.
fn runs_no_method(macro_name: &str) -> bool {
    macro_name.ends_with("_action")
        || matches!(
            macro_name,
            "private"
                | "public"
                | "protected"
                | "module_function"
                | "private_class_method"
                | "public_class_method"
                | "attr_reader"
                | "attr_writer"
                | "attr_accessor"
                | "rescue_from"
        )
}

fn runs_at_once(name: &str) -> bool {
    RUNS_AT_ONCE_SET.contains(name)
}

/// Whether the call runs its block before it returns, by its name and what it is called on.
pub fn runs_block_at_once(call: &Node) -> bool {
    let name = sym(call, 1).unwrap_or("");
    let on_local = call.child_node(0).is_some_and(|r| r.ty == "lvar");
    match name {
        // `respond_to { |format| format.html { } }`.
        "html" | "json" | "turbo_stream" | "xml" | "js" | "csv" => on_local,
        // `promise.then { }` keeps its block.
        "then" => false,
        _ => runs_at_once(name),
    }
}

fn sym(node: &Node, i: usize) -> Option<&str> {
    node.children.get(i).and_then(Value::sym)
}

/// The name that a literal symbol or string spells.
fn spelled(node: &Node) -> Option<String> {
    match (node.ty, node.children.first()) {
        ("sym", Some(Value::Sym(s))) => Some(s.clone()),
        ("str", Some(Value::Str(s))) => Some(String::from_utf8_lossy(s).into_owned()),
        _ => None,
    }
}

fn on_self(send: &Node) -> bool {
    send.child_node(0).is_none_or(|r| r.ty == "self")
}

/// What a piece of code writes and calls by itself.
#[derive(Clone, Default, Debug, PartialEq, Eq, Hash)]
pub struct Code {
    /// Variables written on self.
    pub writes: Vec<String>,
    /// Variables written on an object the text does not show.
    pub others: Vec<String>,
    /// Methods called on self.
    pub own_calls: Vec<String>,
    /// Methods called on any other value.
    pub calls: Vec<String>,
    /// It gives values to the block of the method around it.
    pub yields: bool,
}

impl Code {
    /// What `node` does, with the code inside it; `def_name` is the method around it, for `super`.
    pub fn of(node: &Node, def_name: &str) -> Code {
        let mut code = Code::default();
        code.read(node, def_name);
        code
    }

    fn read(&mut self, node: &Node, def_name: &str) {
        match node.ty {
            // Another method or class: it runs when it is called.
            "def" | "defs" | "class" | "module" | "sclass" => return,
            // `@x ||= y` writes only where x is nil or false, and what is narrowed is neither.
            "or_asgn" if node.child_node(0).is_some_and(|a| a.ty == "ivasgn") => {
                if let Some(value) = node.child_node(1) {
                    self.read(value, def_name);
                }
                return;
            }
            "block" | "numblock" | "itblock" => {
                let send = node.child_node(0).expect("block call");
                // The block runs on another object.
                if matches!(sym(send, 1), Some("instance_eval" | "instance_exec")) && !on_self(send)
                {
                    self.step(node, def_name);
                    self.read(send, def_name);
                    if let Some(body) = node.child_node(2) {
                        let inner = Code::of(body, def_name);
                        self.others.extend(inner.writes);
                        self.others.extend(inner.others);
                        self.calls.extend(inner.own_calls);
                        self.calls.extend(inner.calls);
                    }
                    return;
                }
            }
            _ => {}
        }
        self.step(node, def_name);
        for (i, child) in each_child_node(node).enumerate() {
            if i == 0 && matches!(node.ty, "block" | "numblock" | "itblock") {
                let mut call = Code::default();
                call.step(child, def_name);
                call.has_block();
                self.append(call);
                for part in each_child_node(child) {
                    self.read(part, def_name);
                }
            } else {
                self.read(child, def_name);
            }
        }
    }

    fn append(&mut self, mut other: Code) {
        self.writes.append(&mut other.writes);
        self.others.append(&mut other.others);
        self.own_calls.append(&mut other.own_calls);
        self.calls.append(&mut other.calls);
        self.yields |= other.yields;
    }

    /// The call that `step` read stands in front of a block.
    pub fn has_block(&mut self) {
        self.calls.retain(|c| c != NO_BLOCK);
    }

    /// What `node` does, without the code inside it.
    pub fn step(&mut self, node: &Node, def_name: &str) {
        if hands_self(node) {
            self.own_calls.push(IMPLICIT.to_string());
            if matches!(node.ty, "send" | "csend") {
                let name = sym(node, 1).unwrap_or("");
                let on = match node.child_node(0) {
                    None => "self".to_string(),
                    Some(on) if on.ty == "self" => "self".to_string(),
                    Some(on) => constant_path(on).map_or(String::new(), |(_, path)| path),
                };
                self.own_calls.push(format!("{HANDED}{on}.{name}"));
            }
        }
        match node.ty {
            "ivasgn" => self.writes.push(sym(node, 0).unwrap_or(ANY).to_string()),
            "yield" => self.yields = true,
            "for" => self.calls.push("each".to_string()),
            "dstr" | "dsym" | "xstr" | "regexp"
                if each_child_node(node).any(|c| c.ty == "begin") =>
            {
                self.calls.push("to_s".to_string());
            }
            "super" | "zsuper" => {
                self.own_calls.push(def_name.to_string());
                self.own_calls.push(SUPER.to_string());
                if hands_self(node) {
                    self.own_calls.push(format!("{HANDED}super.{def_name}"));
                }
                if sets_attributes(def_name) {
                    self.own_calls.push(ANY_METHOD.to_string());
                }
                self.handed_block(node);
            }
            "op_asgn" | "or_asgn" | "and_asgn" => {
                if let Some(target) = node
                    .child_node(0)
                    .filter(|t| matches!(t.ty, "send" | "csend"))
                {
                    let name = format!("{}=", sym(target, 1).unwrap_or(""));
                    self.call(name, on_self(target));
                }
            }
            "send" | "csend" => self.send(node),
            _ => {}
        }
    }

    fn call(&mut self, name: String, own: bool) {
        if own {
            self.own_calls.push(name);
        } else {
            self.calls.push(name);
        }
    }

    fn write(&mut self, name: String, own: bool) {
        if own {
            self.writes.push(name);
        } else {
            self.others.push(name);
        }
    }

    /// The block that a call is handed as a value: a method by its name, or any block.
    fn handed_block(&mut self, node: &Node) {
        if each_child_node(node).any(|c| matches!(c.ty, "forward_args" | "forwarded_args")) {
            self.own_calls.push(CALLED_BLOCK.to_string());
        }
        let Some(pass) = each_child_node(node).find(|c| c.ty == "block_pass") else {
            return;
        };
        match pass.child_node(0) {
            Some(v) if v.ty == "sym" => {
                if let Some(name) = spelled(v) {
                    self.calls.push(name);
                }
            }
            Some(v) if v.ty == "send" && sym(v, 1) == Some("method") => {}
            _ => self.own_calls.push(CALLED_BLOCK.to_string()),
        }
    }

    fn send(&mut self, node: &Node) {
        let own = on_self(node);
        let name = sym(node, 1).unwrap_or("");
        let first = node.child_node(2);
        self.handed_block(node);
        let kept_nothing = node.child_node(0).is_some_and(|r| {
            matches!(
                r.ty,
                "str" | "dstr" | "sym" | "int" | "float" | "array" | "hash" | "regexp" | "irange"
            )
        });
        if !own
            && !kept_nothing
            && !only_asks(name)
            // `sockets.each(&:open)` calls `open` with none.
            && !each_child_node(node)
                .any(|c| c.ty == "block_pass" && c.child_node(0).is_none_or(|v| v.ty != "sym"))
        {
            self.calls.push(NO_BLOCK.to_string());
        }
        // An association's `new` calls `after_add:`, and that of a class does not.
        if name == "new" && !own && node.child_node(0).and_then(constant_path).is_none() {
            self.calls.push("build".to_string());
        }
        match name {
            // It runs what `rescue_from` names.
            "rescue_with_handler" => {
                self.call(ANY_METHOD.to_string(), own);
                self.call(name.to_string(), own);
            }
            // `block[x]` is `block.call(x)`.
            "[]" if node.child_node(0).is_some_and(|r| {
                r.ty == "lvar"
                    && matches!(
                        sym(r, 0),
                        Some("block" | "blk" | "callback" | "proc" | "fn" | "cb" | "handler")
                    )
            }) =>
            {
                self.own_calls.push(CALLED_BLOCK.to_string());
                self.calls.push("call".to_string());
            }
            _ if SENDS.contains(&name) => match first.map(|a| (a, spelled(a))) {
                Some((_, Some(called))) => self.call(called, own),
                Some((a, None)) if a.ty != "block_pass" && MAKES_CALLABLE.contains(&name) => {
                    // It runs when it is called.
                }
                Some((a, None)) if a.ty != "block_pass" => {
                    self.write(ANY.to_string(), own);
                    self.call(CALLED_BLOCK.to_string(), own);
                }
                _ => {}
            },
            "instance_variable_set" | "remove_instance_variable" => {
                let written = first.and_then(spelled).unwrap_or(ANY.to_string());
                self.write(written, own);
            }
            "eval" | "instance_eval" | "class_eval" | "module_eval"
                if first.is_some_and(|a| a.ty != "block_pass") =>
            {
                self.write(ANY.to_string(), own || name == "eval")
            }
            // Whatever resumes the fiber runs.
            "yield"
                if node
                    .child_node(0)
                    .and_then(constant_path)
                    .is_some_and(|(_, p)| p == "Fiber") =>
            {
                self.own_calls.push(ANY_METHOD.to_string());
                self.own_calls.push(CALLED_BLOCK.to_string());
            }
            "call" | "()" | "===" | "yield" if !own && name != "===" => {
                self.own_calls.push(CALLED_BLOCK.to_string());
                self.calls.push(name.to_string());
            }
            "instance_exec" | "instance_eval" => self.own_calls.push(CALLED_BLOCK.to_string()),
            _ => {
                if own
                    && HANDS_SELF_ON.contains(&name)
                    && first.is_some_and(|a| a.ty == "block_pass")
                {
                    // `tap(&:clear)` calls it on self.
                    if let Some(called) = first.and_then(|a| a.child_node(0)).and_then(spelled) {
                        self.own_calls.push(called);
                    }
                }
                // They ask `===` of a pattern, which may be a block.
                if matches!(name, "any?" | "all?" | "none?" | "one?" | "grep" | "grep_v")
                    && first.is_some_and(|a| matches!(a.ty, "lvar" | "ivar" | "send"))
                {
                    self.own_calls.push(CALLED_BLOCK.to_string());
                    self.calls.push("call".to_string());
                }
                // Ruby's own `!=` asks `==`.
                if name == "!=" {
                    self.call("==".to_string(), own);
                }
                // Active Model hands each value to the setter of its key.
                if sets_attributes(name) {
                    if let Some(key) = first.and_then(spelled) {
                        self.call(format!("{key}="), own);
                    }
                    for pair in first.into_iter().flat_map(each_child_node) {
                        if let Some(key) = pair.child_node(0).and_then(spelled) {
                            self.call(format!("{key}="), own);
                        }
                    }
                    if first.is_some_and(|a| {
                        !matches!(a.ty, "hash" | "kwargs" | "sym" | "str")
                            || each_child_node(a).any(|c| c.ty == "kwsplat")
                    }) {
                        self.call(ANY_METHOD.to_string(), own);
                    }
                }
                self.call(name.to_string(), own);
            }
        }
    }
}

/// A set of `Program::elements` by position.
type Set = Vec<u64>;

fn add(into: &mut Set, from: &Set) -> bool {
    let mut grew = false;
    for (a, b) in into.iter_mut().zip(from) {
        grew |= *b & !*a != 0;
        *a |= *b;
    }
    grew
}

struct Body {
    group: Option<Group>,
    /// The method that the block is given to, where it may run the block at once.
    given: Option<String>,
    /// The class or module the text writes it in; empty for none.
    class: String,
    name: String,
    code: Code,
}

/// What the project's Ruby files write.
#[derive(Default)]
pub struct Program {
    /// A variable with the class whose text writes it, empty where the object is not known.
    elements: Vec<(String, String)>,
    near: HashMap<String, Set>,
    far: HashMap<String, Set>,
    /// The method each variable is written in by itself: the element, the class, and the name.
    written_in: Vec<(usize, String, String)>,
    /// The classes some method of which hands `self` on.
    leaks: HashSet<String>,
    /// The bodies with no name of their own: the group, the class, and the name of the row.
    groups: Vec<(Group, String, String)>,
    /// Each module that a text mixes into a class; the class is empty for another object.
    mixed: HashSet<(String, String)>,
    /// The name of each method.
    names: HashSet<String>,
    /// The classes that make lazy enumerators.
    lazy: HashSet<String>,
    /// The classes whose callbacks run around another method.
    around: HashSet<String>,
    /// The classes that run a block they are given on themselves.
    runs_on_self: HashSet<String>,
    /// The classes that hand `self` to a method of a library.
    handed: HashSet<String>,
    /// Methods that `initialize` runs.
    in_initialize: HashSet<String>,
    /// The methods that the text of each class writes.
    defined: HashMap<String, HashSet<String>>,
    /// The name of each of `classes`, also without its first namespaces.
    class_ends: HashSet<String>,
    /// Every class and module with a body in the texts.
    pub classes: Vec<String>,
}

/// What the objects of one type of `self` can meet.
pub struct Reach {
    pub selves: Vec<String>,
    pub apart: HashSet<String>,
    /// Its classes make lazy enumerators, so any block may run later.
    pub lazy: bool,
    /// What the bodies of each of `GROUPS` write.
    groups: [Set; 6],
    /// The elements of its own classes.
    own: Set,
    /// The places in `Program::written_in` of its own classes.
    bodies: Vec<usize>,
    /// Variables that a thread may write at any time.
    pub threads: Vec<String>,
}

#[derive(Default)]
struct Reader {
    bodies: Vec<Body>,
    leaks: HashSet<String>,
    classes: HashSet<String>,
    lazy: HashSet<String>,
    around: HashSet<String>,
    runs_on_self: HashSet<String>,
    mixed: HashSet<(String, String)>,
    /// Modules whose object is a class or the module itself.
    class_state: HashSet<String>,
    /// The code around is one of a class: a macro called there names methods of its objects.
    in_macro: bool,
    /// The methods around are those of a class.
    class_side: bool,
    /// The class that comes next has one object that any code reaches.
    reached: bool,
}

fn constant_path(node: &Node) -> Option<(bool, String)> {
    if node.ty != "const" {
        return None;
    }
    let name = sym(node, 1)?;
    match node.child_node(0) {
        None => Some((false, name.to_string())),
        Some(n) if n.ty == "cbase" => Some((true, name.to_string())),
        Some(n) => {
            let (top, path) = constant_path(n)?;
            Some((top, format!("{path}::{name}")))
        }
    }
}

impl Reader {
    fn unnamed(&mut self, group: Group, class: &str, code: Code) {
        self.bodies.push(Body {
            group: Some(group),
            given: None,
            class: class.to_string(),
            name: format!("<{group:?} {class}>"),
            code,
        });
    }

    fn push(&mut self, class: &str, name: &str, code: Code) {
        if is_hook(name) {
            self.unnamed(Group::Hook, class, code.clone());
        }
        self.bodies.push(Body {
            group: None,
            given: None,
            class: class.to_string(),
            name: name.to_string(),
            code,
        });
    }

    fn inner(&mut self, node: &Node, class: &str, def_name: Option<&str>) {
        for child in each_child_node(node) {
            self.walk(child, class, def_name);
        }
    }

    /// `def_name` is the method around the node, `None` in the body of a class.
    fn walk(&mut self, node: &Node, class: &str, def_name: Option<&str>) {
        match node.ty {
            "class" | "module" => {
                let body = node.child_node(if node.ty == "class" { 2 } else { 1 });
                // A name that is no plain constant leaves the class unknown.
                if node.ty == "class"
                    && node
                        .child_node(1)
                        .and_then(constant_path)
                        .is_some_and(|(_, p)| p.ends_with("CurrentAttributes"))
                {
                    self.reached = true;
                }
                let name = match node.child_node(0).and_then(constant_path) {
                    Some((true, path)) => path,
                    Some((false, path)) if class.is_empty() => path,
                    Some((false, path)) => format!("{class}::{path}"),
                    None => String::new(),
                };
                self.classes.insert(name.clone());
                if name.ends_with("ClassMethods") {
                    self.class_state.insert(name.clone());
                }
                if std::mem::take(&mut self.reached) {
                    self.leaks.insert(name.clone());
                }
                if let Some(body) = body {
                    let side = name.ends_with("ClassMethods");
                    self.on_side(side, |r| r.walk(body, &name, None));
                }
            }
            "sclass" => {
                if let Some(body) = node.children.last().and_then(Value::node) {
                    let own = node.child_node(0).is_some_and(|n| n.ty == "self");
                    let class = if own { class } else { "" };
                    self.on_side(true, |r| r.walk(body, class, None));
                }
            }
            "def" | "defs" => {
                let at = if node.ty == "def" { 0 } else { 1 };
                let name = sym(node, at).unwrap_or("").to_string();
                // `def one.step` writes on an object the text does not name.
                let class = match node.child_node(0) {
                    Some(on) if node.ty == "defs" && on.ty != "self" => "",
                    _ => class,
                };
                let mut code = Code::default();
                let around = self.in_macro;
                self.in_macro = node.ty == "defs" || self.class_side;
                for part in node.children.iter().skip(at + 1).filter_map(Value::node) {
                    code.read(part, &name);
                    self.walk(part, class, Some(&name));
                }
                self.in_macro = around;
                self.push(class, &name, code);
            }
            "self" => {
                self.leaks.insert(class.to_string());
            }
            "alias" => {
                if let (Some(new), Some(old)) = (
                    node.child_node(0).and_then(spelled),
                    node.child_node(1).and_then(spelled),
                ) {
                    self.alias(class, &new, old);
                }
            }
            "block" | "numblock" | "itblock" => self.block(node, class, def_name),
            "send" | "csend" => {
                self.send(node, class, def_name);
                for (i, child) in node.children.iter().enumerate() {
                    if let Some(child) = child.node()
                        && !(i == 0 && child.ty == "self")
                    {
                        self.walk(child, class, def_name);
                    }
                }
            }
            "casgn" | "cvasgn" | "gvasgn" | "ivasgn" | "or_asgn" => {
                self.stored(node, class);
                self.inner(node, class, def_name);
            }
            _ => self.inner(node, class, def_name),
        }
    }

    fn on_side(&mut self, class_side: bool, walk: impl FnOnce(&mut Self)) {
        let around = std::mem::replace(&mut self.class_side, class_side);
        walk(self);
        self.class_side = around;
    }

    /// `INSTANCE = new` and `@instance ||= new`: any code reaches the object.
    fn stored(&mut self, node: &Node, class: &str) {
        let Some(value) = node.children.last().and_then(Value::node) else {
            return;
        };
        let mut value = value;
        // `new.tap { ... }`, `new.freeze`.
        loop {
            let call = if value.ty == "block" {
                value.child_node(0)
            } else {
                Some(value)
            };
            match call.filter(|c| c.ty == "send") {
                Some(c) if sym(c, 1) == Some("new") => {
                    value = c;
                    break;
                }
                Some(c) => match c.child_node(0) {
                    Some(on) => value = on,
                    None => return,
                },
                None => return,
            }
        }
        let kept = matches!(node.ty, "casgn" | "cvasgn" | "gvasgn")
            || node
                .child_node(0)
                .is_some_and(|n| matches!(n.ty, "cvasgn" | "gvasgn"));
        if on_self(value) {
            self.leaks.insert(class.to_string());
        } else if kept {
            self.leaks.insert(made_on(value, class));
        }
    }

    fn alias(&mut self, class: &str, new: &str, old: String) {
        let code = Code {
            own_calls: vec![old],
            ..Code::default()
        };
        self.push(class, new, code);
    }

    fn block(&mut self, node: &Node, class: &str, def_name: Option<&str>) {
        let send = node.child_node(0).expect("block call");
        let name = sym(send, 1).unwrap_or("");
        let Some(body) = node.child_node(2) else {
            return self.walk(send, class, def_name);
        };
        let first = send.child_node(2);
        if matches!(name, "define_method" | "define_singleton_method") {
            let on = made_on(send, class);
            let class = on.as_str();
            let made = first.and_then(spelled);
            let code = Code::of(body, made.as_deref().unwrap_or(""));
            match &made {
                Some(made) => self.push(class, made, code),
                None => {
                    self.unnamed(Group::Hook, class, code.clone());
                    self.unnamed(Group::Callback, class, code);
                }
            }
            self.walk(body, class, Some(made.as_deref().unwrap_or("")));
            return;
        }
        self.walk(send, class, def_name);
        if name == "refine" {
            return self.walk(body, "", None);
        }
        // `base.class_eval do` in a method, as a plugin opens the class it is handed.
        if def_name.is_some()
            && (matches!(
                name,
                "class_eval" | "module_eval" | "class_exec" | "module_exec"
            ) || matches!(name, "instance_eval" | "instance_exec") && !on_self(send)
                || name == "new"
                    && send
                        .child_node(0)
                        .and_then(constant_path)
                        .is_some_and(|(_, p)| {
                            matches!(p.as_str(), "Module" | "Class" | "Struct" | "Data")
                        }))
        {
            self.walk(body, "", None);
        }
        if def_name.is_none() && CLASS_BODIES.contains(&name) {
            // `Struct.new(:a) do` and `Other.class_eval do` open a class the text does not name.
            let class = if on_self(send) { class } else { "" };
            return self.on_side(name == "class_methods", |r| r.walk(body, class, None));
        }
        let mut code = Code::of(body, def_name.unwrap_or(""));
        if let Some(parameters) = node.child_node(1) {
            code.read(parameters, def_name.unwrap_or(""));
        }
        if matches!(name, "instance_eval" | "instance_exec") && !on_self(send) {
            code.others.append(&mut code.writes);
            code.calls.append(&mut code.own_calls);
        }
        self.unnamed(Group::Block, class, code.clone());
        self.unnamed(Group::Kept, class, code.clone());
        if runs_block_at_once(send) {
            let kept = self.bodies.last_mut().expect("the block");
            kept.given = Some(name.to_string());
        }
        let receiver = send.child_node(0).and_then(constant_path);
        if receiver.is_some_and(|(_, path)| path == "Thread" || path == "Ractor")
            || send.child_node(0).is_some_and(concurrent)
            || matches!(name, "async" | "Async" | "post" | "add_observer" | "trap")
        {
            self.unnamed(Group::Thread, class, code.clone());
        }
        if (def_name.is_none() || self.in_macro) && !runs_no_method(name) {
            // `base.after_save { }`: the text does not name the class.
            let same = def_name.is_none() && on_self(send);
            self.unnamed(Group::Callback, if same { class } else { "" }, code);
        }
        self.walk(body, class, def_name);
    }

    fn send(&mut self, node: &Node, class: &str, def_name: Option<&str>) {
        let name = sym(node, 1).unwrap_or("");
        let constant = node.child_node(0).and_then(constant_path);
        if matches!(name, "include" | "extend" | "prepend") {
            let on = made_on(node, class);
            for module in node.children.iter().skip(2).filter_map(Value::node) {
                if let Some((_, path)) = constant_path(module) {
                    if name == "extend" {
                        self.class_state.insert(path.clone());
                    }
                    self.mixed.insert((on.clone(), path));
                }
            }
        }
        if name == "module_function" && on_self(node) {
            self.class_state.insert(class.to_string());
        }
        if name.starts_with("around_") && def_name.is_none() {
            self.around.insert(class.to_string());
        }
        if matches!(name, "instance_exec" | "instance_eval")
            && on_self(node)
            && each_child_node(node).any(|c| c.ty == "block_pass")
        {
            self.runs_on_self.insert(class.to_string());
        }
        // `locked(&:reset)`: the method hands its block the object, which may be `self`.
        if let Some(called) = each_child_node(node)
            .find(|c| c.ty == "block_pass")
            .and_then(|p| p.child_node(0))
            .and_then(spelled)
        {
            let code = Code {
                calls: vec![called],
                ..Code::default()
            };
            for group in [Group::Block, Group::Kept] {
                self.unnamed(group, class, code.clone());
                if runs_block_at_once(node) {
                    self.bodies.last_mut().expect("the block").given = Some(name.to_string());
                }
            }
        }
        // `module_eval "def clear_#{name} ..."` in a macro of the project's own.
        if matches!(name, "class_eval" | "module_eval")
            && def_name.is_some()
            && node.child_node(2).is_some_and(writes_as_text)
        {
            let code = Code {
                writes: vec![ANY.to_string()],
                ..Code::default()
            };
            self.unnamed(Group::Callback, &made_on(node, class), code);
        }
        if name == "lazy" || constant.as_ref().is_some_and(|(_, p)| p == "Enumerator") {
            self.lazy.insert(class.to_string());
        }
        if MAKES_CALLABLE.contains(&name) {
            let named = node.child_node(if name == "to_proc" { 0 } else { 2 });
            let method = named.and_then(spelled);
            if method.is_some() || name != "to_proc" {
                let method =
                    method.unwrap_or(if name.starts_with("to_enum") || name == "enum_for" {
                        "each".to_string()
                    } else {
                        ANY_METHOD.to_string()
                    });
                let code = Code {
                    own_calls: vec![method],
                    ..Code::default()
                };
                self.unnamed(Group::Block, class, code.clone());
                self.unnamed(Group::Kept, class, code);
            }
        }
        if constant.is_some_and(|(_, path)| path == "Thread" || path == "Ractor") {
            let mut code = Code::default();
            code.handed_block(node);
            code.own_calls.extend(code.calls.clone());
            for part in node.children.iter().skip(2).filter_map(Value::node) {
                code.read(part, def_name.unwrap_or(""));
            }
            self.unnamed(Group::Thread, class, code);
        }
        // `base.after_save :forget`, or a macro of the project's own that calls `after_save`.
        if (self.in_macro || def_name.is_none() && !on_self(node)) && !runs_no_method(name) {
            let mut named = Vec::new();
            // `%i[forget].each { |name| after_save name }`.
            let listed = node.child_node(0).filter(|r| r.ty == "array");
            let arguments = node.children.iter().skip(2).filter_map(Value::node);
            for a in listed.into_iter().chain(arguments) {
                names_in(a, &mut named);
            }
            if !named.is_empty() {
                let code = Code {
                    own_calls: named,
                    ..Code::default()
                };
                self.unnamed(Group::Callback, "", code);
            }
        }
        if !on_self(node) && !matches!(name, "alias_method" | "define_method") {
            return;
        }
        let on = made_on(node, class);
        let class = on.as_str();
        if HANDS_SELF_ON.contains(&name) {
            self.leaks.insert(class.to_string());
        }
        let arguments: Vec<&Node> = node
            .children
            .iter()
            .skip(2)
            .filter_map(Value::node)
            .collect();
        match name {
            "alias_method" => {
                if let [new, old] = arguments[..]
                    && let (Some(new), Some(old)) = (spelled(new), spelled(old))
                {
                    self.alias(class, &new, old);
                }
            }
            "include" | "extend"
                if arguments
                    .iter()
                    .any(|a| constant_path(a).is_some_and(|(_, p)| p == "Singleton")) =>
            {
                self.leaks.insert(class.to_string());
            }
            "define_method" => {
                // `define_method(:wipe, instance_method(:clear))`.
                if let Some(made) = arguments.first().and_then(|a| spelled(a)) {
                    let mut code = Code::default();
                    code.handed_block(node);
                    for a in arguments.iter().skip(1) {
                        code.read(a, "");
                    }
                    self.push(class, &made, code);
                }
            }
            "attr_writer" | "attr_accessor" => {
                for made in arguments.iter().filter_map(|a| spelled(a)) {
                    let code = Code {
                        writes: vec![format!("@{made}")],
                        ..Code::default()
                    };
                    self.push(class, &format!("{made}="), code);
                }
            }
            _ if def_name.is_none() && !runs_no_method(name) => {
                let mut named = Vec::new();
                for a in &arguments {
                    names_in(a, &mut named);
                }
                if !named.is_empty() {
                    let code = Code {
                        own_calls: named,
                        ..Code::default()
                    };
                    self.unnamed(Group::Callback, class, code);
                }
                if matches!(name, "class_eval" | "module_eval" | "eval") && !arguments.is_empty() {
                    let code = Code {
                        writes: vec![ANY.to_string()],
                        ..Code::default()
                    };
                    self.unnamed(Group::Callback, class, code);
                }
            }
            _ => {}
        }
    }
}

/// Whether code in the string may write an instance variable.
fn writes_as_text(text: &Node) -> bool {
    let shown = |n: &Node| match n.children.first() {
        Some(Value::Str(s)) if n.ty == "str" => {
            let s = String::from_utf8_lossy(s);
            s.contains('@') || s.contains("instance_variable_set")
        }
        _ => false,
    };
    match text.ty {
        "str" => shown(text),
        "dstr" => each_child_node(text).any(shown),
        _ => true,
    }
}

/// The class that a macro such as `alias_method` makes a method on; empty for one that is not
/// known.
fn made_on(send: &Node, class: &str) -> String {
    if on_self(send) {
        return class.to_string();
    }
    let path = send.child_node(0).and_then(constant_path);
    path.map_or(String::new(), |(_, path)| path)
}

/// Every name that a symbol spells in the arguments of a macro.
fn names_in(node: &Node, into: &mut Vec<String>) {
    if node.ty == "sym" {
        into.extend(spelled(node));
    }
    for child in each_child_node(node) {
        names_in(child, into);
    }
}

impl Program {
    /// The program of the files' trees.
    pub fn of<'n>(trees: impl IntoIterator<Item = &'n Node>) -> Program {
        let mut reader = Reader::default();
        for tree in trees {
            reader.walk(tree, "", None);
        }
        Program::settle(reader)
    }

    fn settle(mut reader: Reader) -> Program {
        let mut program = Program {
            leaks: reader.leaks,
            lazy: reader.lazy,
            around: reader.around,
            runs_on_self: reader.runs_on_self,
            mixed: reader.mixed,
            classes: reader
                .classes
                .into_iter()
                .filter(|c| !c.is_empty())
                .collect(),
            ..Program::default()
        };
        program.classes.sort();
        // Any code reaches a class by its name.
        for module in &reader.class_state {
            let end = format!("::{module}");
            let named = program.classes.iter();
            let named = named.filter(|c| *c == module || c.ends_with(&end));
            program.leaks.extend(named.cloned());
        }
        for class in &program.classes {
            let mut rest = class.as_str();
            program.class_ends.insert(rest.to_string());
            while let Some((_, end)) = rest.split_once("::") {
                rest = end;
                program.class_ends.insert(rest.to_string());
            }
        }
        // The bit of a group stands where its place in `GROUPS` is.
        for group in GROUPS {
            program.elements.push((String::new(), group.to_string()));
        }
        let mut at: HashMap<(String, String), usize> = HashMap::default();
        let mut element = |elements: &mut Vec<(String, String)>, class: &str, name: &str| {
            *at.entry((class.to_string(), name.to_string()))
                .or_insert_with(|| {
                    elements.push((class.to_string(), name.to_string()));
                    elements.len() - 1
                })
        };
        let named: HashSet<String> = reader
            .bodies
            .iter()
            .filter(|b| b.group.is_none())
            .map(|b| b.name.clone())
            .collect();
        // The project's own method of the name may keep the block, and so may a lazy enumerator.
        reader.bodies.retain(|b| {
            b.given
                .as_ref()
                .is_none_or(|g| named.contains(g) || program.lazy.contains(&b.class))
        });
        for body in &reader.bodies {
            if let Some(group) = body.group {
                program
                    .groups
                    .push((group, body.class.clone(), body.name.clone()));
            } else {
                program
                    .defined
                    .entry(body.class.clone())
                    .or_default()
                    .insert(body.name.clone());
            }
        }
        program.names = named;
        program.groups.sort_unstable();
        program.groups.dedup();
        // Each name with what its bodies write, and what they call.
        #[derive(Default)]
        struct Row {
            near: Vec<usize>,
            far: Vec<usize>,
            own_calls: Vec<String>,
            calls: Vec<String>,
        }
        let mut rows: HashMap<String, Row> = HashMap::default();
        for body in reader.bodies {
            let own: Vec<usize> = body
                .code
                .writes
                .iter()
                .map(|w| element(&mut program.elements, &body.class, w))
                .collect();
            let others: Vec<usize> = body
                .code
                .others
                .iter()
                .map(|w| element(&mut program.elements, "", w))
                .collect();
            for e in own.iter().chain(&others) {
                program
                    .written_in
                    .push((*e, body.class.clone(), body.name.clone()));
            }
            let row = rows.entry(body.name).or_default();
            if body.code.yields {
                row.near.push(CALLER);
            }
            if body
                .code
                .own_calls
                .iter()
                .any(|c| program.may_be_a_library(&[&body.class], c))
            {
                row.near.extend([KEPT, CALLBACKS, HOOK]);
            }
            if body.code.own_calls.iter().any(|c| program.to_a_library(c)) {
                program.handed.insert(body.class.clone());
                row.near.push(EVERY);
            }
            if body.code.own_calls.iter().any(|c| c == ANY_METHOD) {
                row.near.push(EVERY);
            }
            if body.code.calls.iter().any(|c| c == ANY_METHOD) {
                row.far.push(EVERY);
            }
            let lazy = program.lazy.contains(&body.class);
            if body
                .code
                .calls
                .iter()
                .any(|c| lazy || program.may_run_kept(c))
            {
                row.near.push(KEPT);
            }
            if body.code.calls.iter().any(|c| !only_asks(c)) {
                row.far.push(HOOK);
                row.far.push(OTHERS);
            }
            if body.code.calls.iter().any(|c| changes_a_list(c)) {
                row.near.push(CALLBACKS);
            }
            row.near.extend(own);
            row.far.extend(others);
            row.own_calls.extend(body.code.own_calls);
            row.calls.extend(body.code.calls);
        }
        // A setter that `attr_writer` makes writes the variable of its name.
        let mut setters: Vec<String> = rows
            .values()
            .flat_map(|r| r.own_calls.iter().chain(&r.calls))
            .filter(|n| setter_of(n).is_some())
            .cloned()
            .collect();
        setters.sort();
        setters.dedup();
        for name in setters {
            let variable = setter_of(&name).expect("a setter");
            let e = element(&mut program.elements, "", &variable);
            program.written_in.push((e, String::new(), name.clone()));
            // Another class may define the name.
            rows.entry(name).or_default().near.push(e);
        }
        // `initialize` again on an object that is there.
        let again = rows.iter().any(|(name, row)| {
            name != "initialize"
                && (row.own_calls.iter().chain(&row.calls)).any(|c| c == "initialize")
        });
        let mut next: Vec<&str> = if again {
            rows.keys().map(String::as_str).collect()
        } else {
            vec!["initialize"]
        };
        let mut reached: HashSet<String> = HashSet::default();
        while let Some(name) = next.pop() {
            for called in rows.get(name).into_iter().flat_map(|r| &r.own_calls) {
                if reached.insert(called.clone()) {
                    next.push(called);
                }
            }
        }
        if again {
            reached.extend(rows.keys().cloned());
        }
        reached.remove("initialize");
        program.in_initialize = reached;
        let words = program.elements.len().div_ceil(64);
        let set = |items: &[usize]| {
            let mut s = vec![0u64; words];
            for i in items {
                s[i / 64] |= 1 << (i % 64);
            }
            s
        };
        let mut names: Vec<String> = rows.keys().cloned().collect();
        names.sort();
        for name in &names {
            let row = &rows[name];
            program.near.insert(name.clone(), set(&row.near));
            let mut far = set(&row.near);
            add(&mut far, &set(&row.far));
            program.far.insert(name.clone(), far);
        }
        loop {
            let mut grew = false;
            for name in &names {
                let row = &rows[name];
                let mut near = program.near[name].clone();
                let mut far = program.far[name].clone();
                for called in &row.own_calls {
                    if called == CALLED_BLOCK {
                        near[0] |= 1 << CALLER;
                        far[0] |= 1 << CALLER;
                    } else if let Some(set) = program.near.get(called) {
                        add(&mut near, set);
                        add(&mut far, &program.far[called]);
                    }
                }
                for called in &row.calls {
                    if called == CALLED_BLOCK {
                        far[0] |= 1 << CALLER;
                    } else if let Some(set) = program.far.get(called) {
                        add(&mut far, set);
                    }
                }
                grew |= add(program.near.get_mut(name).expect("a name"), &near);
                grew |= add(program.far.get_mut(name).expect("a name"), &far);
            }
            if !grew {
                return program;
            }
        }
    }

    /// Whether the call, as `Code::step` notes it, hands `self` to a method of a library, which may
    /// call any method of it.
    fn to_a_library(&self, called: &str) -> bool {
        let handed = called.strip_prefix(HANDED);
        let Some((on, name)) = handed.and_then(|c| c.split_once('.')) else {
            return false;
        };
        // `Row.new(self)` runs a method of the project where Row is a class of it. The text does
        // not say which class another value has.
        let project = match on {
            "self" => runs_nothing(name) || self.names.contains(name),
            _ => self.class_ends.contains(on) && (name == "new" || self.names.contains(name)),
        };
        !project && !only_asks(name)
    }

    /// Whether `initialize` may go on after the method.
    pub fn runs_in_initialize(&self, name: &str) -> bool {
        self.in_initialize.contains(name)
    }

    /// Whether the call on an object of one of the classes may run a method of a library, which
    /// may run a callback or a kept block of the object.
    fn may_be_a_library(&self, classes: &[&str], name: &str) -> bool {
        matches!(name, SUPER | IMPLICIT)
            || !is_marker(name)
                && !runs_nothing(name)
                && !classes.iter().all(|c| {
                    self.defined
                        .get(*c)
                        .is_some_and(|names| names.contains(name))
                })
    }

    /// Whether the call on another object may run a block that it was given before.
    fn may_run_kept(&self, name: &str) -> bool {
        name == NO_BLOCK
            || !is_marker(name)
            // Subscribers run in it.
            && (name == "instrument" || !runs_at_once(name) && !only_asks(name) || self.names.contains(name))
    }

    /// `apart` without the modules that a text mixes into a class that is not in it, whatever the
    /// signatures say.
    pub fn without_mixed(&self, mut apart: HashSet<String>) -> HashSet<String> {
        loop {
            let before = apart.len();
            for (class, module) in &self.mixed {
                if class.is_empty() || !apart.contains(class) {
                    // A text may leave out the namespace.
                    apart.retain(|c| {
                        c != module
                            && !c.ends_with(&format!("::{module}"))
                            && !module.ends_with(&format!("::{c}"))
                    });
                }
            }
            if apart.len() == before {
                return apart;
            }
        }
    }

    /// What the objects of one type of `self` can meet: `selves` are the names of its classes, and
    /// `apart` the classes of the texts that `self` is no object of.
    /// `class` says that `self` is a class, which any code reaches.
    /// `declared` are the methods that a library's class above `self` has, which the library may
    /// call where a class of the project writes its own.
    pub fn reach(
        &self,
        selves: Vec<String>,
        apart: HashSet<String>,
        class: bool,
        declared: &HashSet<&str>,
    ) -> Reach {
        let empty = || vec![0u64; self.elements.len().div_ceil(64)];
        let leaks = class || self.leaks.iter().any(|c| !apart.contains(c));
        let lazy = self.lazy.iter().any(|c| !apart.contains(c));
        let any_of = |classes: &HashSet<String>| classes.iter().any(|c| !apart.contains(c));
        // A block from anywhere may run on `self`.
        let foreign = any_of(&self.runs_on_self);
        let gather = |wanted: Group, anyone: bool| {
            let mut out = empty();
            for (group, class, name) in &self.groups {
                if *group != wanted {
                    continue;
                }
                if !apart.contains(class) || foreign && wanted == Group::Kept {
                    add(&mut out, &self.near[name]);
                }
                // `after_save { |order| order.forget }` is handed the object.
                if anyone || !apart.contains(class) {
                    add(&mut out, &self.far[name]);
                }
            }
            out
        };
        let mut others = empty();
        for (group, class, name) in &self.groups {
            if leaks && *group == Group::Callback && apart.contains(class) {
                add(&mut others, &self.far[name]);
            }
        }
        // The caller of a method holds the object, so its block may do anything to it.
        let mut groups = [
            gather(Group::Block, true),
            gather(Group::Kept, leaks),
            gather(Group::Callback, leaks),
            gather(Group::Hook, leaks),
            empty(),
            others,
        ];
        for (class, names) in &self.defined {
            if apart.contains(class) {
                continue;
            }
            for name in names.iter().filter(|n| *n != "initialize") {
                let set = &self.far;
                add(&mut groups[EVERY], &set[name]);
                if declared.contains(name.as_str()) {
                    add(&mut groups[HOOK], &set[name]);
                }
            }
        }
        if any_of(&self.around) {
            groups[CALLER][0] |= 1 << EVERY;
        }
        if any_of(&self.handed) {
            groups[HOOK][0] |= 1 << EVERY;
        }
        let threads = gather(Group::Thread, leaks);
        let mut own = empty();
        for (i, (class, _)) in self.elements.iter().enumerate().skip(GROUPS.len()) {
            if !apart.contains(class) {
                own[i / 64] |= 1 << (i % 64);
            }
        }
        if foreign {
            // What a block writes counts, whatever class the text writes it in.
            for (_, _, name) in self.groups.iter().filter(|g| g.0 == Group::Kept) {
                add(&mut own, &self.near[name]);
            }
        }
        let bodies = (0..self.written_in.len())
            .filter(|i| !apart.contains(&self.elements[self.written_in[*i].0].0))
            .collect();
        let mut reach = Reach {
            own,
            bodies,
            lazy,
            selves,
            apart,
            groups,
            threads: Vec::new(),
        };
        reach.threads = self.variables(threads, &reach);
        reach
    }

    /// The variables of `self` in the set, with what its groups write.
    fn variables(&self, mut set: Set, reach: &Reach) -> Vec<String> {
        while (0..GROUPS.len()).any(|g| set[0] >> g & 1 == 1 && add(&mut set, &reach.groups[g])) {}
        let mut out = Vec::new();
        for (word, mut bits) in set.iter().zip(&reach.own).map(|(s, o)| s & o).enumerate() {
            while bits != 0 {
                let i = word * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                out.push(self.elements[i].1.clone());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The variables of `self` that `code` may write.
    pub fn written_by(&self, code: &Code, reach: &Reach) -> Vec<String> {
        let mut out: Vec<String> = code.writes.clone();
        let mut set = vec![0u64; self.elements.len().div_ceil(64)];
        let selves: Vec<&str> = reach
            .selves
            .iter()
            .map(|s| s.trim_start_matches("::"))
            .collect();
        if code.yields {
            set[0] |= 1 << CALLER;
        }
        for name in &code.own_calls {
            if name == CALLED_BLOCK {
                set[0] |= 1 << CALLER;
                continue;
            }
            if name == ANY_METHOD || self.to_a_library(name) {
                set[0] |= 1 << EVERY;
                continue;
            }
            if name.starts_with(HANDED) {
                continue;
            }
            if selves.is_empty() && !runs_nothing(name) || self.may_be_a_library(&selves, name) {
                set[0] |= 1 << KEPT | 1 << CALLBACKS | 1 << HOOK;
            }
            let of = &self.far;
            match of.get(name) {
                Some(written) => {
                    add(&mut set, written);
                }
                None => out.extend(setter_of(name)),
            }
        }
        if code
            .calls
            .iter()
            .any(|c| reach.lazy || self.may_run_kept(c))
        {
            set[0] |= 1 << KEPT;
        }
        if code.calls.iter().any(|c| changes_a_list(c)) {
            set[0] |= 1 << CALLBACKS;
        }
        out.extend(code.others.iter().cloned());
        if code.calls.iter().any(|c| !only_asks(c)) {
            set[0] |= 1 << HOOK | 1 << OTHERS;
        }
        for name in &code.calls {
            match self.far.get(name) {
                Some(written) => {
                    add(&mut set, written);
                }
                None if name == CALLED_BLOCK => set[0] |= 1 << CALLER,
                None if name == ANY_METHOD => set[0] |= 1 << EVERY,
                None => out.extend(setter_of(name)),
            }
        }
        out.extend(self.variables(set, reach));
        out.sort();
        out.dedup();
        out
    }

    /// Each variable of `self` that a body writes by itself, with the class and the name of the
    /// method.
    pub fn bodies<'a>(
        &'a self,
        reach: &'a Reach,
    ) -> impl Iterator<Item = (&'a str, &'a str, &'a str)> {
        reach.bodies.iter().map(|i| {
            let (element, class, name) = &self.written_in[*i];
            (
                self.elements[*element].1.as_str(),
                class.as_str(),
                name.as_str(),
            )
        })
    }

    pub fn defines(&self, name: &str) -> bool {
        self.near.contains_key(name)
    }
}

/// The variable that a setter of this name writes, as `attr_writer` makes it.
fn setter_of(name: &str) -> Option<String> {
    let stem = name.strip_suffix('=')?;
    let first = stem.chars().next()?;
    (first.is_alphabetic() || first == '_').then(|| format!("@{stem}"))
}
