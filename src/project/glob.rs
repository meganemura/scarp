//! Ruby's `Dir.glob` and `File.fnmatch(pat, path, File::FNM_PATHNAME)`, as far as a Steepfile
//! pattern needs them.
//!
//! Steep picks files with both: `Pathname(base_dir).glob(pattern)` lists candidates, and
//! `File.fnmatch` with `FNM_PATHNAME` decides whether a path belongs to a target. A glob crate
//! would follow shell rules, which differ from Ruby's on hidden files and on `**`, so the two
//! are written here against Ruby's documented behavior.

use std::path::{Path, PathBuf};

/// One path segment of a pattern against one file name. `*` and `?` never match `/`, and a
/// wildcard never matches a leading `.` (Ruby without `FNM_DOTMATCH`).
fn segment_matches(pat: &[u8], name: &[u8]) -> bool {
    if name.first() == Some(&b'.') && pat.first() != Some(&b'.') {
        // Only a literal dot (or an escaped one) may match a leading dot.
        if !(pat.first() == Some(&b'\\') && pat.get(1) == Some(&b'.')) {
            return false;
        }
    }
    wild(pat, name)
}

fn wild(pat: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pat.len() {
            match pat[p] {
                b'*' => {
                    star = Some((p, n));
                    p += 1;
                    continue;
                }
                b'?' => {
                    p += 1;
                    n += 1;
                    continue;
                }
                b'[' => {
                    if let Some((ok, next)) = bracket(pat, p, name[n]) {
                        if ok {
                            p = next;
                            n += 1;
                            continue;
                        }
                    } else if name[n] == b'[' {
                        p += 1;
                        n += 1;
                        continue;
                    }
                }
                b'\\' if p + 1 < pat.len() => {
                    if pat[p + 1] == name[n] {
                        p += 2;
                        n += 1;
                        continue;
                    }
                }
                c => {
                    if c == name[n] {
                        p += 1;
                        n += 1;
                        continue;
                    }
                }
            }
        }
        match star {
            Some((sp, sn)) => {
                p = sp + 1;
                n = sn + 1;
                star = Some((sp, sn + 1));
            }
            None => return false,
        }
    }
    while p < pat.len() && pat[p] == b'*' {
        p += 1;
    }
    p == pat.len()
}

/// A `[...]` class at `pat[start]`: whether `c` is in it, and where the pattern goes on.
/// `None` when the bracket is not closed, so the `[` is literal.
fn bracket(pat: &[u8], start: usize, c: u8) -> Option<(bool, usize)> {
    let mut i = start + 1;
    let negate = matches!(pat.get(i), Some(b'!') | Some(b'^'));
    if negate {
        i += 1;
    }
    let mut found = false;
    let mut first = true;
    loop {
        let ch = *pat.get(i)?;
        if ch == b']' && !first {
            return Some((found != negate, i + 1));
        }
        first = false;
        let (lo, after) = if ch == b'\\' {
            (*pat.get(i + 1)?, i + 2)
        } else {
            (ch, i + 1)
        };
        if pat.get(after) == Some(&b'-') && pat.get(after + 1).is_some_and(|&b| b != b']') {
            let hi_at = after + 1;
            let (hi, next) = if pat[hi_at] == b'\\' {
                (*pat.get(hi_at + 1)?, hi_at + 2)
            } else {
                (pat[hi_at], hi_at + 1)
            };
            if lo <= c && c <= hi {
                found = true;
            }
            i = next;
        } else {
            if lo == c {
                found = true;
            }
            i = after;
        }
    }
}

/// `File.fnmatch(pattern, path, File::FNM_PATHNAME)`: `**/` matches any number of directories
/// that do not start with a dot.
pub fn fnmatch_pathname(pattern: &str, path: &str) -> bool {
    let pats: Vec<&[u8]> = pattern.as_bytes().split(|&b| b == b'/').collect();
    let names: Vec<&[u8]> = path.as_bytes().split(|&b| b == b'/').collect();
    match_segments(&pats, &names)
}

fn match_segments(pats: &[&[u8]], names: &[&[u8]]) -> bool {
    match pats.split_first() {
        None => names.is_empty(),
        Some((&b"**", rest)) if !rest.is_empty() => {
            // Zero directories, or one more non-hidden directory.
            if match_segments(rest, names) {
                return true;
            }
            match names.split_first() {
                Some((name, more)) if !more.is_empty() && name.first() != Some(&b'.') => {
                    match_segments(pats, more)
                }
                _ => false,
            }
        }
        Some((pat, rest)) => match names.split_first() {
            Some((name, more)) => segment_matches(pat, name) && match_segments(rest, more),
            None => false,
        },
    }
}

/// `{a,b}` alternatives, expanded the way `Dir.glob` expands them before matching.
fn expand_braces(pattern: &str) -> Vec<String> {
    let bytes = pattern.as_bytes();
    let mut depth = 0;
    let mut open = None;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'{' => {
                if depth == 0 {
                    open = Some(i);
                }
                depth += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    let start = open.unwrap();
                    let (head, body, tail) =
                        (&pattern[..start], &pattern[start + 1..i], &pattern[i + 1..]);
                    let mut alts = Vec::new();
                    let (mut d, mut from) = (0, 0);
                    let bb = body.as_bytes();
                    let mut j = 0;
                    while j < bb.len() {
                        match bb[j] {
                            b'\\' => j += 1,
                            b'{' => d += 1,
                            b'}' => d -= 1,
                            b',' if d == 0 => {
                                alts.push(&body[from..j]);
                                from = j + 1;
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    alts.push(&body[from..]);
                    return alts
                        .into_iter()
                        .flat_map(|alt| expand_braces(&format!("{head}{alt}{tail}")))
                        .collect();
                }
            }
            _ => {}
        }
        i += 1;
    }
    vec![pattern.to_string()]
}

fn has_magic(segment: &str) -> bool {
    segment.bytes().any(|b| matches!(b, b'*' | b'?' | b'['))
}

/// `Pathname(base).glob(pattern)`: the matching paths, relative to `base` as written in the
/// pattern, in `Dir.glob`'s order (each directory's entries sorted).
pub fn glob(base: &Path, pattern: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for pat in expand_braces(pattern) {
        let absolute = pat.starts_with('/');
        let segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
        let root = if absolute {
            PathBuf::from("/")
        } else {
            PathBuf::new()
        };
        walk(base, &root, &segs, &mut out);
    }
    out
}

fn sorted_entries(dir: &Path) -> Vec<(String, bool)> {
    let mut entries: Vec<(String, bool)> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let is_dir = std::fs::metadata(e.path())
                    .map(|m| m.is_dir())
                    .unwrap_or(false);
                Some((name, is_dir))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    entries.sort();
    entries
}

fn walk(base: &Path, rel: &Path, segs: &[&str], out: &mut Vec<PathBuf>) {
    let full = if rel.is_absolute() {
        rel.to_path_buf()
    } else {
        base.join(rel)
    };
    let Some((seg, rest)) = segs.split_first() else {
        if full.exists() {
            out.push(if rel.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                rel.to_path_buf()
            });
        }
        return;
    };
    if *seg == "**" && !rest.is_empty() {
        walk(base, rel, rest, out);
        for (name, is_dir) in sorted_entries(&full) {
            if is_dir && !name.starts_with('.') {
                walk(base, &rel.join(&name), segs, out);
            }
        }
    } else if *seg == "." || *seg == ".." || !has_magic(seg) {
        let next = rel.join(seg);
        let next_full = if next.is_absolute() {
            next.clone()
        } else {
            base.join(&next)
        };
        if rest.is_empty() {
            if next_full.exists() {
                out.push(next);
            }
        } else if next_full.is_dir() {
            walk(base, &next, rest, out);
        }
    } else {
        for (name, is_dir) in sorted_entries(&full) {
            if segment_matches(seg.as_bytes(), name.as_bytes()) {
                if rest.is_empty() {
                    out.push(rel.join(&name));
                } else if is_dir {
                    walk(base, &rel.join(&name), rest, out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnmatch_follows_ruby() {
        assert!(fnmatch_pathname("*.rb", "a.rb"));
        assert!(!fnmatch_pathname("*.rb", "lib/a.rb"));
        assert!(!fnmatch_pathname("*.rb", ".a.rb"));
        assert!(fnmatch_pathname("lib/**/*.rb", "lib/a.rb"));
        assert!(fnmatch_pathname("lib/**/*.rb", "lib/x/y/a.rb"));
        assert!(!fnmatch_pathname("lib/**/*.rb", "lib/.x/a.rb"));
        assert!(fnmatch_pathname("a[bc].rb", "ac.rb"));
        assert!(!fnmatch_pathname("{a,b}.rb", "a.rb"));
    }

    #[test]
    fn braces_expand_in_order() {
        assert_eq!(
            expand_braces("{a,b{c,d}}.rb"),
            vec!["a.rb", "bc.rb", "bd.rb"]
        );
    }
}
