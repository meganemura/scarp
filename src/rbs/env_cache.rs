//! A resolved library environment kept on disk, so a later run that loads the same library
//! files reads their resolved declarations instead of parsing and resolving them again.
//!
//! The key is the text of every library file, in load order, and the scarp binary that wrote
//! the entry. Paths are not in the key: an entry holds no path, and a run that reads it puts
//! its own paths on the files, so two copies of a project, each with its own
//! `.gem_rbs_collection`, share one entry. A run that loads the entry rebuilds the
//! environment with the same `add_source_in` calls that resolution makes, in the same order,
//! so the environment is the one resolution would have built.
//!
//! This module knows the declaration tree and the cache file. It does not know which files a
//! target loads or what a resolution error means; an entry is written only for files that
//! resolved, and any entry that does not read back whole is ignored.

use super::ast::*;
use super::env::{Environment, SourceFile};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Changes whenever the layout below or the tree it encodes changes. The binary's identity
/// in the key covers a rebuilt scarp; this covers a tree changed in the same build size.
const FORMAT: u32 = 4;
const MAGIC: &[u8; 8] = b"SCARPENV";
/// Entries beyond this many, oldest first, are removed when one is written. One entry holds
/// one set of library files; a person rarely has more sets than this in use.
const KEEP: usize = 16;

/// The directory entries live in: `SCARP_CACHE_DIR`, else `$XDG_CACHE_HOME/scarp`, else
/// `~/.cache/scarp`. `None` when `SCARP_CACHE=0` turns the cache off or no directory is known.
pub fn cache_dir() -> Option<PathBuf> {
    if std::env::var_os("SCARP_CACHE").is_some_and(|v| v == "0") {
        return None;
    }
    if let Some(d) = std::env::var_os("SCARP_CACHE_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    if let Some(d) = std::env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d).join("scarp"));
    }
    std::env::var_os("HOME")
        .filter(|d| !d.is_empty())
        .map(|h| PathBuf::from(h).join(".cache").join("scarp"))
}

/// The texts of `paths`, read, and the key of those texts in this order; `None` when a file
/// does not read. Reading and hashing are spread over threads, as decoding is.
pub fn read_and_key(paths: &[PathBuf]) -> Option<(Vec<String>, [u64; 2])> {
    use std::hash::{Hash, Hasher};
    let read: Vec<Option<(String, [u64; 2])>> = in_parallel(paths, |p| {
        let text = std::fs::read_to_string(p).ok()?;
        let h = text_hash(&text);
        Some((text, h))
    });
    // Two hashers with different seeds: 128 bits, so two sets of files never share a key.
    let mut a = std::hash::DefaultHasher::new();
    let mut b = std::hash::DefaultHasher::new();
    0xa5u8.hash(&mut b);
    let identity = binary_identity();
    for h in [&mut a, &mut b] {
        FORMAT.hash(h);
        identity.hash(h);
        read.len().hash(h);
    }
    let mut texts = Vec::with_capacity(read.len());
    for r in read {
        let (text, [x, y]) = r?;
        x.hash(&mut a);
        y.hash(&mut b);
        texts.push(text);
    }
    Some((texts, [a.finish(), b.finish()]))
}

fn text_hash(text: &str) -> [u64; 2] {
    use std::hash::{Hash, Hasher};
    let mut a = std::hash::DefaultHasher::new();
    let mut b = std::hash::DefaultHasher::new();
    0xa5u8.hash(&mut b);
    text.hash(&mut a);
    text.hash(&mut b);
    [a.finish(), b.finish()]
}

/// `f` of each item, in order, on up to four threads, each taking the next item that none
/// has. One file of a project can be as long as fifty others, so runs of the same number of
/// items would leave threads waiting. More threads gained nothing measurable on a few
/// hundred files.
pub fn in_parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 4)
        .min(items.len());
    if threads < 2 {
        return items.iter().map(&f).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let take = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(item) = items.get(i) else {
                return done;
            };
            done.push((i, f(item)));
        }
    };
    let mut all: Vec<(usize, R)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads).map(|_| s.spawn(take)).collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("a thread of in_parallel panicked"))
            .collect()
    });
    all.sort_unstable_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, r)| r).collect()
}

/// The running binary's size and modification time: a rebuilt scarp, which may build a
/// different tree from the same text, gets keys of its own. `DefaultHasher`'s output may
/// change between Rust releases, and a rebuilt binary has a new identity too.
fn binary_identity() -> (u64, u128) {
    std::env::current_exe()
        .and_then(std::fs::metadata)
        .map(|m| {
            let at = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            (m.len(), at)
        })
        .unwrap_or((0, 0))
}

fn entry_path(dir: &Path, key: [u64; 2]) -> PathBuf {
    dir.join(format!("env-{:016x}{:016x}", key[0], key[1]))
}

/// The environment of the entry for `key`, with `paths` and `texts` as its files, or `None`
/// when there is no such entry or it does not read back whole.
pub fn load(dir: &Path, key: [u64; 2], paths: &[PathBuf], texts: &[String]) -> Option<Environment> {
    let bytes = std::fs::read(entry_path(dir, key)).ok()?;
    let mut r = Reader {
        bytes: &bytes,
        at: 0,
        names: &[],
    };
    if r.raw(8)? != MAGIC || r.u32()? != FORMAT || r.u64()? != key[0] || r.u64()? != key[1] {
        return None;
    }
    let names = r.count()?;
    let mut table = Vec::with_capacity(names);
    for _ in 0..names {
        let absolute = bool::take(&mut r)?;
        let path = Vec::<String>::take(&mut r)?;
        let name = String::take(&mut r)?;
        table.push(TypeName::from_data(TypeNameData {
            absolute,
            path,
            name,
        }));
    }
    let open = r.count()?;
    let mut open_names = Vec::with_capacity(open);
    for _ in 0..open {
        open_names.push(r.u64()?);
    }
    let count = r.count()?;
    let mut chunks: Vec<&[u8]> = Vec::with_capacity(count);
    for _ in 0..count {
        let n = r.len()?;
        chunks.push(r.raw(n)?);
    }
    if r.at != bytes.len() || chunks.len() != texts.len() {
        return None;
    }
    // Each source is its own run of bytes, so the sources decode on several threads; the
    // environment is then built from them in order on this one.
    let table = &table;
    let decoded = in_parallel(&chunks, |chunk| {
        let mut r = Reader {
            bytes: chunk,
            at: 0,
            names: table,
        };
        let file = r.len()?;
        let resolve = bool::take(&mut r)?;
        let uses = Vec::<Vec<UseClause>>::take(&mut r)?;
        let decls = Vec::<Decl>::take(&mut r)?;
        (r.at == chunk.len()).then_some((file, uses, decls, resolve))
    });
    let sources = decoded.into_iter().collect::<Option<Vec<_>>>()?;
    let files = paths
        .iter()
        .zip(texts)
        .map(|(p, t)| Arc::new(SourceFile::new(p.clone(), t.clone())))
        .collect();
    let mut env = Environment::from_resolved_sources(files, sources).ok()?;
    env.open_names = Arc::new(open_names);
    Some(env)
}

/// Writes `env`, a resolved environment of library files only, as the entry for `key`.
/// Nothing is reported: a run that cannot write the cache checks as it would without one.
pub fn store(dir: &Path, key: [u64; 2], env: &Environment) {
    // The names are numbered across the whole entry; each source's bytes follow as one run.
    let mut body = Writer::default();
    let mut runs: Vec<Vec<u8>> = Vec::with_capacity(env.sources.len());
    for s in &env.sources {
        body.len(s.file);
        s.resolve_type_names.put(&mut body);
        s.uses.put(&mut body);
        body.len(s.decls.len());
        for d in &s.decls {
            d.as_ref().put(&mut body);
        }
        runs.push(std::mem::take(&mut body.out));
    }
    let mut out = Writer::default();
    out.out.extend_from_slice(MAGIC);
    out.out.extend_from_slice(&FORMAT.to_le_bytes());
    out.out.extend_from_slice(&key[0].to_le_bytes());
    out.out.extend_from_slice(&key[1].to_le_bytes());
    out.len(body.list.len());
    for n in &body.list {
        n.absolute.put(&mut out);
        n.path.put(&mut out);
        n.name.put(&mut out);
    }
    out.len(env.open_names.len());
    for h in env.open_names.iter() {
        out.out.extend_from_slice(&h.to_le_bytes());
    }
    out.len(runs.len());
    for run in &runs {
        out.len(run.len());
        out.out.extend_from_slice(run);
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let path = entry_path(dir, key);
    // Written beside the entry and renamed over it, so a run that reads at the same time sees
    // the whole entry or none.
    let tmp = dir.join(format!(".tmp-{}-{:016x}", std::process::id(), key[0]));
    if std::fs::write(&tmp, &out.out).is_err() || std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    forget_old(dir);
}

fn forget_old(dir: &Path) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = read
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("env-"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if entries.len() <= KEEP {
        return;
    }
    entries.sort();
    for (_, p) in &entries[..entries.len() - KEEP] {
        let _ = std::fs::remove_file(p);
    }
}

// ---- the encoding ---------------------------------------------------------

#[derive(Default)]
struct Writer {
    out: Vec<u8>,
    /// Each name once: an entry interns a name once, not once per place it appears.
    index: HashMap<TypeName, u32>,
    list: Vec<TypeName>,
}

impl Writer {
    fn len(&mut self, mut n: usize) {
        loop {
            let b = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                self.out.push(b);
                return;
            }
            self.out.push(b | 0x80);
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    names: &'a [TypeName],
}

impl<'a> Reader<'a> {
    fn raw(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.raw(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.raw(8)?.try_into().ok()?))
    }
    fn len(&mut self) -> Option<usize> {
        let mut n: usize = 0;
        let mut shift = 0;
        loop {
            let b = *self.bytes.get(self.at)?;
            self.at += 1;
            if shift >= usize::BITS {
                return None;
            }
            n |= ((b & 0x7f) as usize) << shift;
            if b & 0x80 == 0 {
                return Some(n);
            }
            shift += 7;
        }
    }
    /// A count of things each at least one byte long: no larger than what is left, so a
    /// damaged entry cannot ask for a huge allocation.
    fn count(&mut self) -> Option<usize> {
        let n = self.len()?;
        (n <= self.bytes.len() - self.at).then_some(n)
    }
}

trait Wire: Sized {
    fn put(&self, w: &mut Writer);
    fn take(r: &mut Reader) -> Option<Self>;
}

impl Wire for bool {
    fn put(&self, w: &mut Writer) {
        w.out.push(*self as u8);
    }
    fn take(r: &mut Reader) -> Option<bool> {
        match r.raw(1)?[0] {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

impl Wire for usize {
    fn put(&self, w: &mut Writer) {
        w.len(*self);
    }
    fn take(r: &mut Reader) -> Option<usize> {
        r.len()
    }
}

impl Wire for u32 {
    fn put(&self, w: &mut Writer) {
        w.len(*self as usize);
    }
    fn take(r: &mut Reader) -> Option<u32> {
        u32::try_from(r.len()?).ok()
    }
}

impl Wire for String {
    fn put(&self, w: &mut Writer) {
        w.len(self.len());
        w.out.extend_from_slice(self.as_bytes());
    }
    fn take(r: &mut Reader) -> Option<String> {
        let n = r.len()?;
        String::from_utf8(r.raw(n)?.to_vec()).ok()
    }
}

impl Wire for Arc<str> {
    fn put(&self, w: &mut Writer) {
        w.len(self.len());
        w.out.extend_from_slice(self.as_bytes());
    }
    fn take(r: &mut Reader) -> Option<Arc<str>> {
        let n = r.len()?;
        Some(Arc::from(std::str::from_utf8(r.raw(n)?).ok()?))
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn put(&self, w: &mut Writer) {
        w.len(self.len());
        for x in self {
            x.put(w);
        }
    }
    fn take(r: &mut Reader) -> Option<Vec<T>> {
        let n = r.count()?;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(T::take(r)?);
        }
        Some(v)
    }
}

impl<T: Wire> Wire for Option<T> {
    fn put(&self, w: &mut Writer) {
        match self {
            None => w.out.push(0),
            Some(x) => {
                w.out.push(1);
                x.put(w);
            }
        }
    }
    fn take(r: &mut Reader) -> Option<Option<T>> {
        match r.raw(1)?[0] {
            0 => Some(None),
            1 => Some(Some(T::take(r)?)),
            _ => None,
        }
    }
}

impl<T: Wire> Wire for Box<T> {
    fn put(&self, w: &mut Writer) {
        self.as_ref().put(w);
    }
    fn take(r: &mut Reader) -> Option<Box<T>> {
        Some(Box::new(T::take(r)?))
    }
}

impl<T: Wire> Wire for Arc<T> {
    fn put(&self, w: &mut Writer) {
        self.as_ref().put(w);
    }
    fn take(r: &mut Reader) -> Option<Arc<T>> {
        Some(Arc::new(T::take(r)?))
    }
}

impl<A: Wire, B: Wire> Wire for (A, B) {
    fn put(&self, w: &mut Writer) {
        self.0.put(w);
        self.1.put(w);
    }
    fn take(r: &mut Reader) -> Option<(A, B)> {
        Some((A::take(r)?, B::take(r)?))
    }
}

impl Wire for TypeName {
    fn put(&self, w: &mut Writer) {
        let next = w.list.len() as u32;
        let i = *w.index.entry(self.clone()).or_insert(next);
        if i == next {
            w.list.push(self.clone());
        }
        w.len(i as usize);
    }
    fn take(r: &mut Reader) -> Option<TypeName> {
        let i = r.len()?;
        r.names.get(i).cloned()
    }
}

/// `Wire` for a struct, field by field in the order written.
macro_rules! wire_struct {
    ($t:ident { $($f:ident),* $(,)? }) => {
        impl Wire for $t {
            fn put(&self, w: &mut Writer) {
                $(self.$f.put(w);)*
            }
            fn take(r: &mut Reader) -> Option<$t> {
                Some($t { $($f: Wire::take(r)?,)* })
            }
        }
    };
}

/// `Wire` for an enum whose variants hold named fields or none, each variant a tag byte in
/// the order written. Variants with unnamed fields are written out by hand below.
macro_rules! wire_enum {
    ($t:ident { $($v:ident $({ $($f:ident),* $(,)? })?),* $(,)? }) => {
        impl Wire for $t {
            #[allow(unused_assignments, unused_variables)]
            fn put(&self, w: &mut Writer) {
                let mut tag: u8 = 0;
                $(
                    if let $t::$v $({ $($f),* })? = self {
                        w.out.push(tag);
                        $($($f.put(w);)*)?
                        return;
                    }
                    tag += 1;
                )*
            }
            #[allow(unused_assignments)]
            fn take(r: &mut Reader) -> Option<$t> {
                let got = r.raw(1)?[0];
                let mut tag: u8 = 0;
                $(
                    if got == tag {
                        return Some($t::$v $({ $($f: Wire::take(r)?),* })?);
                    }
                    tag += 1;
                )*
                None
            }
        }
    };
}

wire_struct!(Loc { start, end, file });
wire_struct!(Type { kind, loc });
wire_struct!(RecordField { ty, required });
wire_struct!(Param { ty, name, loc });
wire_struct!(Params {
    required,
    optional,
    rest,
    trailing,
    required_keywords,
    optional_keywords,
    rest_keywords,
    forwarding,
});
wire_struct!(Block {
    func,
    required,
    self_type,
    loc
});
wire_struct!(TypeParam {
    name,
    variance,
    unchecked,
    upper_bound,
    lower_bound,
    default_type,
    loc,
});
wire_struct!(MethodType {
    type_params,
    func,
    block,
    loc
});
wire_struct!(Annotation { string, loc });
wire_struct!(Comment { string, loc });
wire_struct!(Overload {
    annotations,
    method_type
});
wire_struct!(ModuleSelf {
    name,
    args,
    singleton,
    loc
});
wire_struct!(Super { name, args, loc });

wire_enum!(Function { Typed { params, ret, loc }, Untyped { ret, loc } });
wire_enum!(Variance {
    Invariant,
    Covariant,
    Contravariant
});
wire_enum!(MethodKind {
    Instance,
    Singleton,
    SingletonInstance
});
wire_enum!(Visibility {
    Unspecified,
    Public,
    Private
});
wire_enum!(AttrKind {
    Reader,
    Writer,
    Accessor
});
wire_enum!(MixinKind {
    Include,
    Extend,
    Prepend
});
wire_enum!(UseClause { Single { type_name, new_name }, Wildcard { namespace } });
wire_enum!(Decl {
    Class { name, type_params, super_class, members, annotations, comment, loc, name_loc },
    Module { name, type_params, self_types, members, annotations, comment, loc, name_loc },
    Interface { name, type_params, members, annotations, comment, loc, name_loc },
    TypeAlias { name, type_params, ty, annotations, comment, loc, name_loc },
    Constant { name, ty, annotations, comment, loc },
    Global { name, ty, annotations, comment, loc },
    ClassAlias { new_name, old_name, annotations, comment, loc, new_name_loc, old_name_loc },
    ModuleAlias { new_name, old_name, annotations, comment, loc, new_name_loc, old_name_loc },
});

impl Wire for Literal {
    fn put(&self, w: &mut Writer) {
        match self {
            Literal::Integer(s) => {
                w.out.push(0);
                s.put(w);
            }
            Literal::String(s) => {
                w.out.push(1);
                s.put(w);
            }
            Literal::Symbol(s) => {
                w.out.push(2);
                s.put(w);
            }
            Literal::Bool(b) => {
                w.out.push(3);
                b.put(w);
            }
        }
    }
    fn take(r: &mut Reader) -> Option<Literal> {
        Some(match r.raw(1)?[0] {
            0 => Literal::Integer(Wire::take(r)?),
            1 => Literal::String(Wire::take(r)?),
            2 => Literal::Symbol(Wire::take(r)?),
            3 => Literal::Bool(Wire::take(r)?),
            _ => return None,
        })
    }
}

impl Wire for IvarName {
    fn put(&self, w: &mut Writer) {
        match self {
            IvarName::Unspecified => w.out.push(0),
            IvarName::Empty => w.out.push(1),
            IvarName::Name(s) => {
                w.out.push(2);
                s.put(w);
            }
        }
    }
    fn take(r: &mut Reader) -> Option<IvarName> {
        Some(match r.raw(1)?[0] {
            0 => IvarName::Unspecified,
            1 => IvarName::Empty,
            2 => IvarName::Name(Wire::take(r)?),
            _ => return None,
        })
    }
}

impl Wire for TypeKind {
    fn put(&self, w: &mut Writer) {
        match self {
            TypeKind::Bool => w.out.push(0),
            TypeKind::Bot => w.out.push(1),
            TypeKind::Class => w.out.push(2),
            TypeKind::Instance => w.out.push(3),
            TypeKind::Nil => w.out.push(4),
            TypeKind::SelfType => w.out.push(5),
            TypeKind::Top => w.out.push(6),
            TypeKind::Void => w.out.push(7),
            TypeKind::Any { todo } => {
                w.out.push(8);
                todo.put(w);
            }
            TypeKind::Literal(l) => {
                w.out.push(9);
                l.put(w);
            }
            TypeKind::Variable(s) => {
                w.out.push(10);
                s.put(w);
            }
            TypeKind::ClassInstance { name, args } => {
                w.out.push(11);
                name.put(w);
                args.put(w);
            }
            TypeKind::Interface { name, args } => {
                w.out.push(12);
                name.put(w);
                args.put(w);
            }
            TypeKind::Alias { name, args } => {
                w.out.push(13);
                name.put(w);
                args.put(w);
            }
            TypeKind::ClassSingleton { name, args } => {
                w.out.push(14);
                name.put(w);
                args.put(w);
            }
            TypeKind::Tuple(ts) => {
                w.out.push(15);
                ts.put(w);
            }
            TypeKind::Record(fs) => {
                w.out.push(16);
                fs.put(w);
            }
            TypeKind::Proc {
                func,
                block,
                self_type,
            } => {
                w.out.push(17);
                func.put(w);
                block.put(w);
                self_type.put(w);
            }
            TypeKind::Optional(t) => {
                w.out.push(18);
                t.put(w);
            }
            TypeKind::Union(ts) => {
                w.out.push(19);
                ts.put(w);
            }
            TypeKind::Intersection(ts) => {
                w.out.push(20);
                ts.put(w);
            }
        }
    }
    fn take(r: &mut Reader) -> Option<TypeKind> {
        Some(match r.raw(1)?[0] {
            0 => TypeKind::Bool,
            1 => TypeKind::Bot,
            2 => TypeKind::Class,
            3 => TypeKind::Instance,
            4 => TypeKind::Nil,
            5 => TypeKind::SelfType,
            6 => TypeKind::Top,
            7 => TypeKind::Void,
            8 => TypeKind::Any {
                todo: Wire::take(r)?,
            },
            9 => TypeKind::Literal(Wire::take(r)?),
            10 => TypeKind::Variable(Wire::take(r)?),
            11 => TypeKind::ClassInstance {
                name: Wire::take(r)?,
                args: Wire::take(r)?,
            },
            12 => TypeKind::Interface {
                name: Wire::take(r)?,
                args: Wire::take(r)?,
            },
            13 => TypeKind::Alias {
                name: Wire::take(r)?,
                args: Wire::take(r)?,
            },
            14 => TypeKind::ClassSingleton {
                name: Wire::take(r)?,
                args: Wire::take(r)?,
            },
            15 => TypeKind::Tuple(Wire::take(r)?),
            16 => TypeKind::Record(Wire::take(r)?),
            17 => TypeKind::Proc {
                func: Wire::take(r)?,
                block: Wire::take(r)?,
                self_type: Wire::take(r)?,
            },
            18 => TypeKind::Optional(Wire::take(r)?),
            19 => TypeKind::Union(Wire::take(r)?),
            20 => TypeKind::Intersection(Wire::take(r)?),
            _ => return None,
        })
    }
}

impl Wire for Member {
    fn put(&self, w: &mut Writer) {
        match self {
            Member::MethodDefinition {
                name,
                kind,
                overloads,
                annotations,
                comment,
                overloading,
                visibility,
                loc,
                name_loc,
            } => {
                w.out.push(0);
                name.put(w);
                kind.put(w);
                overloads.put(w);
                annotations.put(w);
                comment.put(w);
                overloading.put(w);
                visibility.put(w);
                loc.put(w);
                name_loc.put(w);
            }
            Member::InstanceVariable {
                name,
                ty,
                comment,
                loc,
            } => {
                w.out.push(1);
                name.put(w);
                ty.put(w);
                comment.put(w);
                loc.put(w);
            }
            Member::ClassInstanceVariable {
                name,
                ty,
                comment,
                loc,
            } => {
                w.out.push(2);
                name.put(w);
                ty.put(w);
                comment.put(w);
                loc.put(w);
            }
            Member::ClassVariable {
                name,
                ty,
                comment,
                loc,
            } => {
                w.out.push(3);
                name.put(w);
                ty.put(w);
                comment.put(w);
                loc.put(w);
            }
            Member::Mixin {
                kind,
                name,
                args,
                annotations,
                comment,
                loc,
                name_loc,
            } => {
                w.out.push(4);
                kind.put(w);
                name.put(w);
                args.put(w);
                annotations.put(w);
                comment.put(w);
                loc.put(w);
                name_loc.put(w);
            }
            Member::Attribute {
                attr,
                name,
                ty,
                ivar_name,
                kind,
                annotations,
                comment,
                visibility,
                loc,
            } => {
                w.out.push(5);
                attr.put(w);
                name.put(w);
                ty.put(w);
                ivar_name.put(w);
                kind.put(w);
                annotations.put(w);
                comment.put(w);
                visibility.put(w);
                loc.put(w);
            }
            Member::Public(loc) => {
                w.out.push(6);
                loc.put(w);
            }
            Member::Private(loc) => {
                w.out.push(7);
                loc.put(w);
            }
            Member::Alias {
                new_name,
                old_name,
                kind,
                annotations,
                comment,
                loc,
            } => {
                w.out.push(8);
                new_name.put(w);
                old_name.put(w);
                kind.put(w);
                annotations.put(w);
                comment.put(w);
                loc.put(w);
            }
            Member::Decl(d) => {
                w.out.push(9);
                d.put(w);
            }
        }
    }
    fn take(r: &mut Reader) -> Option<Member> {
        Some(match r.raw(1)?[0] {
            0 => Member::MethodDefinition {
                name: Wire::take(r)?,
                kind: Wire::take(r)?,
                overloads: Wire::take(r)?,
                annotations: Wire::take(r)?,
                comment: Wire::take(r)?,
                overloading: Wire::take(r)?,
                visibility: Wire::take(r)?,
                loc: Wire::take(r)?,
                name_loc: Wire::take(r)?,
            },
            1 => Member::InstanceVariable {
                name: Wire::take(r)?,
                ty: Wire::take(r)?,
                comment: Wire::take(r)?,
                loc: Wire::take(r)?,
            },
            2 => Member::ClassInstanceVariable {
                name: Wire::take(r)?,
                ty: Wire::take(r)?,
                comment: Wire::take(r)?,
                loc: Wire::take(r)?,
            },
            3 => Member::ClassVariable {
                name: Wire::take(r)?,
                ty: Wire::take(r)?,
                comment: Wire::take(r)?,
                loc: Wire::take(r)?,
            },
            4 => Member::Mixin {
                kind: Wire::take(r)?,
                name: Wire::take(r)?,
                args: Wire::take(r)?,
                annotations: Wire::take(r)?,
                comment: Wire::take(r)?,
                loc: Wire::take(r)?,
                name_loc: Wire::take(r)?,
            },
            5 => Member::Attribute {
                attr: Wire::take(r)?,
                name: Wire::take(r)?,
                ty: Wire::take(r)?,
                ivar_name: Wire::take(r)?,
                kind: Wire::take(r)?,
                annotations: Wire::take(r)?,
                comment: Wire::take(r)?,
                visibility: Wire::take(r)?,
                loc: Wire::take(r)?,
            },
            6 => Member::Public(Wire::take(r)?),
            7 => Member::Private(Wire::take(r)?),
            8 => Member::Alias {
                new_name: Wire::take(r)?,
                old_name: Wire::take(r)?,
                kind: Wire::take(r)?,
                annotations: Wire::take(r)?,
                comment: Wire::take(r)?,
                loc: Wire::take(r)?,
            },
            9 => Member::Decl(Wire::take(r)?),
            _ => return None,
        })
    }
}
