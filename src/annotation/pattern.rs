//! A backtracking matcher for the few regular expressions Steep reads comments with. scarp takes
//! no regex dependency, and these patterns depend on Onigmo's search order (leftmost start,
//! greedy quantifiers that give back), which a hand-written scanner would get wrong at the
//! edges: `@type const Foo:: : T`, for one, matches with the name `Foo`.
//!
//! The boundary: matching over chars, with numbered captures in char offsets, as Ruby's
//! `MatchData#offset` counts them. Nothing here knows what an annotation is.

pub enum Re {
    Lit(&'static str),
    Class(fn(char) -> bool),
    Seq(Vec<Re>),
    /// Greedy `*`.
    Star(Box<Re>),
    /// Greedy `+`.
    Plus(Box<Re>),
    /// Greedy `?`.
    Opt(Box<Re>),
    Cap(usize, Box<Re>),
    /// `$`: the end of the string or before a newline.
    Eol,
}

pub type Caps = Vec<Option<(usize, usize)>>;

/// `\s` in Ruby: space, tab, newline, vertical tab, form feed, carriage return.
pub fn space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

pub fn lit(s: &'static str) -> Re {
    Re::Lit(s)
}

pub fn class(f: fn(char) -> bool) -> Re {
    Re::Class(f)
}

pub fn seq(v: Vec<Re>) -> Re {
    Re::Seq(v)
}

pub fn star(r: Re) -> Re {
    Re::Star(Box::new(r))
}

pub fn plus(r: Re) -> Re {
    Re::Plus(Box::new(r))
}

pub fn opt(r: Re) -> Re {
    Re::Opt(Box::new(r))
}

pub fn cap(n: usize, r: Re) -> Re {
    Re::Cap(n, Box::new(r))
}

type K<'k> = &'k mut dyn FnMut(usize, &mut Caps) -> bool;

fn m(re: &Re, s: &[char], i: usize, caps: &mut Caps, k: K) -> bool {
    match re {
        Re::Lit(t) => {
            let mut j = i;
            for c in t.chars() {
                if s.get(j) != Some(&c) {
                    return false;
                }
                j += 1;
            }
            k(j, caps)
        }
        Re::Class(f) => i < s.len() && f(s[i]) && k(i + 1, caps),
        Re::Seq(v) => seq_m(v, s, i, caps, k),
        Re::Star(r) => star_m(r, s, i, caps, k),
        Re::Plus(r) => m(r, s, i, caps, &mut |j, caps| star_m(r, s, j, caps, k)),
        Re::Opt(r) => m(r, s, i, caps, k) || k(i, caps),
        Re::Cap(n, r) => m(r, s, i, caps, &mut |j, caps| {
            let saved = caps[*n];
            caps[*n] = Some((i, j));
            if k(j, caps) {
                true
            } else {
                caps[*n] = saved;
                false
            }
        }),
        Re::Eol => (i == s.len() || s[i] == '\n') && k(i, caps),
    }
}

fn seq_m(v: &[Re], s: &[char], i: usize, caps: &mut Caps, k: K) -> bool {
    match v.split_first() {
        None => k(i, caps),
        Some((first, rest)) => m(first, s, i, caps, &mut |j, caps| seq_m(rest, s, j, caps, k)),
    }
}

fn star_m(r: &Re, s: &[char], i: usize, caps: &mut Caps, k: K) -> bool {
    // An iteration that consumes nothing ends the loop, as Onigmo's empty check does.
    m(r, s, i, caps, &mut |j, caps| {
        j > i && star_m(r, s, j, caps, k)
    }) || k(i, caps)
}

/// `re =~ s`: the first match from the leftmost start. Capture 0 is the whole match.
pub fn search(re: &Re, s: &[char], ncaps: usize) -> Option<Caps> {
    for start in 0..=s.len() {
        let mut caps: Caps = vec![None; ncaps + 1];
        let mut end = None;
        if m(re, s, start, &mut caps, &mut |j, _| {
            end = Some(j);
            true
        }) {
            caps[0] = Some((start, end.unwrap_or(start)));
            return Some(caps);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn greedy_with_give_back() {
        let upper = |c: char| c.is_ascii_uppercase();
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        // ([A-Z]\w*::)*[A-Z]\w*:
        let re = seq(vec![
            cap(
                1,
                seq(vec![
                    star(seq(vec![class(upper), star(class(word)), lit("::")])),
                    class(upper),
                    star(class(word)),
                ]),
            ),
            lit(":"),
        ]);
        let s = chars("x Foo::Bar: 1");
        let c = search(&re, &s, 1).unwrap();
        assert_eq!(c[1], Some((2, 10)));
        let s = chars("Foo:: : 1");
        let c = search(&re, &s, 1).unwrap();
        assert_eq!(c[1], Some((0, 3)));
    }

    #[test]
    fn end_of_line() {
        let re = seq(vec![lit("a"), plus(class(|c| c == 'b')), Re::Eol]);
        assert!(search(&re, &chars("xabb"), 0).is_some());
        assert!(search(&re, &chars("xabbc"), 0).is_none());
    }
}
