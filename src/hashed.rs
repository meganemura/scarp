//! `HashMap` and `HashSet` with a fast hash function, for every table a check keeps in memory.
//!
//! The standard library's SipHash guards a server against keys chosen to collide. A check reads
//! only the project's own files, and SipHash was more than 10% of its instructions.
//!
//! A hash that stands for a text, in a cache key or a fingerprint, does not come from here: this
//! function is weaker, and its results may change with the crate's version.

pub use rustc_hash::FxHasher;

pub type HashMap<K, V> = rustc_hash::FxHashMap<K, V>;
pub type HashSet<T> = rustc_hash::FxHashSet<T>;
