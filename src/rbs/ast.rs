//! The syntax tree of an RBS file, as the rbs gem 4.2 parser builds it.
//! It holds what was written and where; names are not resolved here.

/// Byte offsets into the source. Lines and columns come from `LineIndex`.
/// `file` names the loaded file the range is in (`env::FileId`), so a type
/// carries its file as the gem's location carries its buffer: an error
/// about a type found far from its declaration still says where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct Loc {
    pub start: usize,
    pub end: usize,
    pub file: u32,
}

/// What a type name says: `::A::B::C` is absolute, with the path `[A, B]` and the name `C`.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TypeNameData {
    pub absolute: bool,
    pub path: Vec<String>,
    pub name: String,
}

/// A type name, interned: every name with the same parts is the one value, kept for the
/// life of the process. The type checker copies and compares names far more often than it
/// builds them, so a name is a pointer that copies without a count and compares by
/// address; and a name read from a signature is the same value on every worker thread,
/// which shares the environment those signatures load into.
// Not `Copy`, though a copy is a pointer: the code that copies names says so with `clone`,
// as it did when a name was counted.
#[derive(Clone)]
pub struct TypeName(&'static TypeNameData);

impl TypeName {
    pub fn from_data(data: TypeNameData) -> TypeName {
        TypeName(intern(data))
    }
}

type InternTable = std::collections::HashSet<&'static TypeNameData>;

/// The names of every thread; a thread looks in its own table first, so the lock is taken
/// once per name a thread meets, not once per name it builds.
static INTERNED: std::sync::LazyLock<std::sync::Mutex<InternTable>> =
    std::sync::LazyLock::new(Default::default);

thread_local! {
    static SEEN: std::cell::RefCell<InternTable> = std::cell::RefCell::default();
}

fn intern(data: TypeNameData) -> &'static TypeNameData {
    if let Some(found) = SEEN.with(|s| s.borrow().get(&data).copied()) {
        return found;
    }
    let found = {
        let mut table = INTERNED.lock().unwrap_or_else(|e| e.into_inner());
        match table.get(&data) {
            Some(found) => *found,
            None => {
                let leaked: &'static TypeNameData = Box::leak(Box::new(data));
                table.insert(leaked);
                leaked
            }
        }
    };
    SEEN.with(|s| s.borrow_mut().insert(found));
    found
}

impl std::ops::Deref for TypeName {
    type Target = TypeNameData;
    fn deref(&self) -> &TypeNameData {
        self.0
    }
}

impl PartialEq for TypeName {
    fn eq(&self, other: &TypeName) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl Eq for TypeName {}

/// By address, which interning makes one per name. No table of names is read in the order
/// of its hashes where that order would reach the output.
impl std::hash::Hash for TypeName {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::ptr::hash(self.0, state)
    }
}

impl PartialOrd for TypeName {
    fn partial_cmp(&self, other: &TypeName) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TypeName {
    fn cmp(&self, other: &TypeName) -> std::cmp::Ordering {
        self.0.cmp(other.0)
    }
}

impl std::fmt::Debug for TypeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TypeName")
            .field("absolute", &self.absolute)
            .field("path", &self.path)
            .field("name", &self.name)
            .finish()
    }
}

impl TypeName {
    pub fn to_s(&self) -> String {
        let mut s = String::new();
        if self.absolute {
            s.push_str("::");
        }
        for p in &self.path {
            s.push_str(p);
            s.push_str("::");
        }
        s.push_str(&self.name);
        s
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    Integer(String),
    String(String),
    Symbol(String),
    Bool(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Type {
    pub kind: TypeKind,
    pub loc: Loc,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeKind {
    Bool,
    Bot,
    Class,
    Instance,
    Nil,
    SelfType,
    Top,
    Void,
    Any {
        todo: bool,
    },
    Literal(Literal),
    Variable(String),
    ClassInstance {
        name: TypeName,
        args: Vec<Type>,
    },
    Interface {
        name: TypeName,
        args: Vec<Type>,
    },
    Alias {
        name: TypeName,
        args: Vec<Type>,
    },
    ClassSingleton {
        name: TypeName,
        args: Vec<Type>,
    },
    Tuple(Vec<Type>),
    Record(Vec<(Literal, RecordField)>),
    /// The function boxed: a proc type is rare, and its function inline made every type
    /// larger by a third.
    Proc {
        func: Box<Function>,
        block: Option<Box<Block>>,
        self_type: Option<Box<Type>>,
    },
    Optional(Box<Type>),
    Union(Vec<Type>),
    Intersection(Vec<Type>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordField {
    pub ty: Type,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub ty: Type,
    pub name: Option<String>,
    pub loc: Loc,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    pub required: Vec<Param>,
    pub optional: Vec<Param>,
    /// Boxed, as `rest_keywords` is: most functions have neither, and a `Param` inline made
    /// every function's parameters nearly three times as large.
    pub rest: Option<Box<Param>>,
    pub trailing: Vec<Param>,
    pub required_keywords: Vec<(String, Param)>,
    pub optional_keywords: Vec<(String, Param)>,
    pub rest_keywords: Option<Box<Param>>,
    pub forwarding: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Function {
    Typed {
        params: Box<Params>,
        ret: Box<Type>,
        loc: Loc,
    },
    Untyped {
        ret: Box<Type>,
        loc: Loc,
    },
}

impl Function {
    pub fn return_type(&self) -> &Type {
        match self {
            Function::Typed { ret, .. } | Function::Untyped { ret, .. } => ret,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub func: Function,
    pub required: bool,
    pub self_type: Option<Type>,
    pub loc: Loc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variance {
    Invariant,
    Covariant,
    Contravariant,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeParam {
    pub name: String,
    pub variance: Variance,
    pub unchecked: bool,
    pub upper_bound: Option<Type>,
    pub lower_bound: Option<Type>,
    pub default_type: Option<Type>,
    pub loc: Loc,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MethodType {
    pub type_params: Vec<TypeParam>,
    pub func: Function,
    /// Boxed: most method types take no block, and a block inline more than doubled them.
    pub block: Option<Box<Block>>,
    pub loc: Loc,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub string: String,
    pub loc: Loc,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub string: std::sync::Arc<str>,
    pub loc: Loc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodKind {
    Instance,
    Singleton,
    SingletonInstance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Unspecified,
    Public,
    Private,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Overload {
    pub annotations: Vec<Annotation>,
    /// Shared with the definitions that take the overload as it is.
    pub method_type: std::sync::Arc<MethodType>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrKind {
    Reader,
    Writer,
    Accessor,
}

#[derive(Clone, Debug, PartialEq)]
pub enum IvarName {
    Unspecified,
    Empty,
    Name(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixinKind {
    Include,
    Extend,
    Prepend,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Member {
    MethodDefinition {
        name: String,
        kind: MethodKind,
        overloads: Vec<Overload>,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        overloading: bool,
        visibility: Visibility,
        loc: Loc,
        name_loc: Loc,
    },
    InstanceVariable {
        name: String,
        ty: Type,
        comment: Option<Box<Comment>>,
        loc: Loc,
    },
    ClassInstanceVariable {
        name: String,
        ty: Type,
        comment: Option<Box<Comment>>,
        loc: Loc,
    },
    ClassVariable {
        name: String,
        ty: Type,
        comment: Option<Box<Comment>>,
        loc: Loc,
    },
    Mixin {
        kind: MixinKind,
        name: TypeName,
        args: Vec<Type>,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
        name_loc: Loc,
    },
    Attribute {
        attr: AttrKind,
        name: String,
        /// Boxed: inline, it made every member larger.
        ty: Box<Type>,
        ivar_name: IvarName,
        kind: MethodKind,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        visibility: Visibility,
        loc: Loc,
    },
    Public(Loc),
    Private(Loc),
    Alias {
        new_name: String,
        old_name: String,
        kind: MethodKind,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
    },
    /// Shared, so the declaration that holds it and the environment's entry for it hold one.
    Decl(std::sync::Arc<Decl>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleSelf {
    pub name: TypeName,
    pub args: Vec<Type>,
    /// `singleton(C)`, a `SingletonSelf` of the gem: the module is mixed in a class object.
    pub singleton: bool,
    pub loc: Loc,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Super {
    pub name: TypeName,
    pub args: Vec<Type>,
    pub loc: Loc,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decl {
    Class {
        name: TypeName,
        type_params: Vec<TypeParam>,
        super_class: Option<Super>,
        members: Vec<Member>,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
        name_loc: Loc,
    },
    Module {
        name: TypeName,
        type_params: Vec<TypeParam>,
        self_types: Vec<ModuleSelf>,
        members: Vec<Member>,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
        name_loc: Loc,
    },
    Interface {
        name: TypeName,
        type_params: Vec<TypeParam>,
        members: Vec<Member>,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
        name_loc: Loc,
    },
    TypeAlias {
        name: TypeName,
        type_params: Vec<TypeParam>,
        ty: Type,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
        name_loc: Loc,
    },
    Constant {
        name: TypeName,
        ty: Type,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
    },
    Global {
        name: String,
        ty: Type,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
    },
    ClassAlias {
        new_name: TypeName,
        old_name: TypeName,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
        new_name_loc: Loc,
        old_name_loc: Loc,
    },
    ModuleAlias {
        new_name: TypeName,
        old_name: TypeName,
        annotations: Vec<Annotation>,
        comment: Option<Box<Comment>>,
        loc: Loc,
        new_name_loc: Loc,
        old_name_loc: Loc,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum UseClause {
    Single {
        type_name: TypeName,
        new_name: Option<String>,
    },
    Wildcard {
        namespace: (bool, Vec<String>),
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub uses: Vec<Vec<UseClause>>,
    pub decls: Vec<Decl>,
    /// The value of a `# resolve-type-names: true|false` magic comment on the file's first
    /// line; `resolve_type_names` leaves a file whose value is `false` as it is written.
    pub resolve_type_names: Option<bool>,
}

impl Function {
    /// Every type the function names directly: parameters, then the return.
    pub fn types_mut(&mut self) -> Vec<&mut Type> {
        match self {
            Function::Untyped { ret, .. } => vec![ret.as_mut()],
            Function::Typed { params, ret, .. } => {
                let p = params.as_mut();
                let mut v: Vec<&mut Type> = Vec::new();
                v.extend(p.required.iter_mut().map(|p| &mut p.ty));
                v.extend(p.optional.iter_mut().map(|p| &mut p.ty));
                v.extend(p.rest.iter_mut().map(|p| &mut p.ty));
                v.extend(p.trailing.iter_mut().map(|p| &mut p.ty));
                v.extend(p.required_keywords.iter_mut().map(|(_, p)| &mut p.ty));
                v.extend(p.optional_keywords.iter_mut().map(|(_, p)| &mut p.ty));
                v.extend(p.rest_keywords.iter_mut().map(|p| &mut p.ty));
                v.push(ret.as_mut());
                v
            }
        }
    }
}

impl Type {
    /// The types directly inside this one, as `map_type` visits them in the gem.
    pub fn children_mut(&mut self) -> Vec<&mut Type> {
        match &mut self.kind {
            TypeKind::ClassInstance { args, .. }
            | TypeKind::Interface { args, .. }
            | TypeKind::Alias { args, .. }
            | TypeKind::ClassSingleton { args, .. }
            | TypeKind::Tuple(args)
            | TypeKind::Union(args)
            | TypeKind::Intersection(args) => args.iter_mut().collect(),
            TypeKind::Optional(t) => vec![t.as_mut()],
            TypeKind::Record(fs) => fs.iter_mut().map(|(_, f)| &mut f.ty).collect(),
            TypeKind::Proc {
                func,
                block,
                self_type,
            } => {
                let mut v = func.types_mut();
                if let Some(b) = block {
                    v.extend(b.func.types_mut());
                    v.extend(b.self_type.iter_mut());
                }
                v.extend(self_type.iter_mut().map(|t| t.as_mut()));
                v
            }
            _ => vec![],
        }
    }
}

/// `TypeParam.subst_var` of the gem: a bare class name that is one of `vars`
/// becomes a type variable.
pub fn subst_var(vars: &[String], t: &mut Type) {
    if let TypeKind::ClassInstance { name, .. } = &t.kind {
        if !name.absolute && name.path.is_empty() && vars.contains(&name.name) {
            t.kind = TypeKind::Variable(name.name.clone());
            return;
        }
    }
    for c in t.children_mut() {
        subst_var(vars, c);
    }
}
