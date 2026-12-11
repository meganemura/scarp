//! `Steep::Services::PathAssignment`: which of `steep check`'s type check workers a file goes
//! to. Steep runs each worker in a process of its own, and a worker's state, such as the counter
//! of fresh type variables, is seen only by the files assigned to it, so scarp assigns files the
//! same way to give the same names.
//!
//! The boundary: a target name, an absolute path, and the worker count in; a worker index out.

use std::path::{Component, Path, PathBuf};

use super::md5;

/// `PathAssignment.new(index:, max_index:)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathAssignment {
    pub index: usize,
    pub max_index: usize,
}

impl PathAssignment {
    /// `=~`: whether the file is this worker's.
    pub fn assigned(&self, target: &str, absolute_path: &Path) -> bool {
        index_for(&stringify(target, absolute_path), self.max_index) == self.index
    }
}

/// `stringify`: `"target::path"`, the key Steep hashes.
pub fn stringify(target: &str, absolute_path: &Path) -> String {
    format!("{target}::{}", absolute_path.to_string_lossy())
}

/// `PathAssignment.index_for`: `Digest::MD5.hexdigest(key).hex % max_index`.
pub fn index_for(key: &str, max_index: usize) -> usize {
    let n = u128::from_be_bytes(md5::digest(key.as_bytes()));
    (n % max_index.max(1) as u128) as usize
}

/// The path Steep sends a worker for a project file: `Project#absolute_path`, that is
/// `(base_dir + path).cleanpath`, where `base_dir` is the Steepfile's directory made absolute
/// against the working directory (`Pathname.pwd`, the physical one).
pub fn absolute_path(base_dir: &Path, path: &str) -> PathBuf {
    let base = if base_dir.is_absolute() {
        base_dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(base_dir))
            .unwrap_or_else(|_| base_dir.to_path_buf())
    };
    cleanpath(&base.join(path))
}

/// `Pathname#cleanpath`: `.` and `..` resolved by the text alone, without the file system.
fn cleanpath(path: &Path) -> PathBuf {
    let mut parts: Vec<Component> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir) => {}
                _ => parts.push(c),
            },
            c => parts.push(c),
        }
    }
    let out: PathBuf = parts.iter().collect();
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanpath_resolves_dots_lexically() {
        assert_eq!(cleanpath(Path::new("/a/./b/../c")), PathBuf::from("/a/c"));
        assert_eq!(cleanpath(Path::new("/../a")), PathBuf::from("/a"));
        assert_eq!(cleanpath(Path::new("a/../..")), PathBuf::from(".."));
    }

    #[test]
    fn index_reads_the_digest_as_one_big_endian_number() {
        // MD5("abc") = 900150983cd24fb0d6963f7d28e17f72, which ends in ...72: even, and
        // 0x...f72 % 4 == 2.
        assert_eq!(index_for("abc", 2), 0);
        assert_eq!(index_for("abc", 4), 2);
        assert_eq!(index_for("abc", 1), 0);
    }
}
