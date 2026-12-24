//! Joins that keep untyped, for a tool that writes types from what the checker inferred.
//!
//! Steep's join of the arms of an `if` or a `case` leaves an untyped arm out: `c ? "s" : x` with an
//! untyped `x` is a `String`. It leaves an untyped key or value of a hash literal and an untyped arm
//! of a `rescue` out the same way. That suits a checker that reports, and Scarp follows it. A type
//! written from it would leave out every value `x` can be, and so would each type built on it, as
//! `[1].map { c ? "s" : x }.first`. With `FLAG`, untyped joined with anything is untyped, and the
//! checker itself carries it to wherever the value goes.
//!
//! A type variable that two places of a call solve is a join too. Steep adds no bound for untyped,
//! so `[A] (A, A) -> A` gives an `Integer` for `both(1, x)`, and `[1].inject(0) { x }` an `Integer`.
//! With `FLAG` untyped is a bound like any other. A variable of the receiver's class is not one the
//! call solves: `Set.new([1]) | [x]` stays a `Set[Integer]`.
//!
//! The flag is not one of the fixes (`crate::fixes`): it changes what `scarp check` reports, so a
//! tool asks for it only on a run whose types it reads.

use crate::types::Ty;
use std::sync::atomic::{AtomicBool, Ordering};

/// The flag of `scarp check` that turns the joins on.
pub const FLAG: &str = "--exact-joins";

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns the joins on or off for one run.
pub(crate) fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed)
}

/// Whether the joins are on in this run.
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Whether a type is untyped or has it in a part, as `::Array[untyped]` does.
fn open(ty: &Ty) -> bool {
    ty.to_string()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| word == "untyped")
}

/// Whether a value of type `given` is untyped in a place where `held` is not.
pub(crate) fn leaves_out(held: &Ty, given: &Ty) -> bool {
    match (held, given) {
        (Ty::Any, _) => false,
        (_, Ty::Any) => true,
        (_, Ty::Union(arms)) => arms.iter().any(|arm| leaves_out(held, arm)),
        _ if held == given || !open(given) => false,
        (Ty::Union(arms), _) => arms.iter().all(|arm| leaves_out(arm, given)),
        (
            Ty::Name { name, args, .. },
            Ty::Name {
                name: other,
                args: parts,
                ..
            },
        ) if name == other && args.len() == parts.len() => {
            args.iter().zip(parts.iter()).any(|(a, b)| leaves_out(a, b))
        }
        (Ty::Tuple(one), Ty::Tuple(other)) if one.len() == other.len() => {
            one.iter().zip(other.iter()).any(|(a, b)| leaves_out(a, b))
        }
        // Another class or shape: what is untyped in `given` has no place in `held`.
        _ => true,
    }
}

/// The join of the arms' types. `holds(a, b)` says that `b` holds `a`, as the checker's subtyping
/// does. `None` where no arm has an untyped part, so the checker's own join stands.
///
/// The checker takes `::Array[untyped]` and `::Array[::String]` to hold each other, so its join may
/// keep either. Here the one with the untyped part stands.
pub(crate) fn join(types: &[Ty], holds: impl Fn(&Ty, &Ty) -> bool) -> Option<Ty> {
    let mut arms: Vec<&Ty> = Vec::new();
    for ty in types {
        match ty {
            Ty::Union(members) => arms.extend(members.iter()),
            Ty::Bot => {}
            _ => arms.push(ty),
        }
    }
    if arms.iter().any(|t| matches!(t, Ty::Any)) {
        return Some(Ty::Any);
    }
    if arms.len() < 2 || !arms.iter().any(|t| open(t)) {
        return None;
    }
    let mut kept: Vec<Ty> = Vec::new();
    for arm in arms {
        let at = kept
            .iter()
            .position(|k| k == arm || holds(k, arm) || holds(arm, k));
        match at {
            Some(i) if kept[i] == *arm => {}
            Some(i) => match one_for_both(&kept[i], arm, &holds) {
                Some(both) => kept[i] = both,
                None => kept.push(arm.clone()),
            },
            None => kept.push(arm.clone()),
        }
    }
    Some(Ty::union(kept))
}

/// Two types of which one holds the other, as one that leaves no untyped part of either out. `None`
/// where neither can stand for both, as with `{ a: untyped, b: String }` and `{ a: Integer, b:
/// untyped }`: the union then keeps the two.
fn one_for_both(one: &Ty, other: &Ty, holds: impl Fn(&Ty, &Ty) -> bool) -> Option<Ty> {
    let (wider, dropped) = if holds(one, other) {
        (other, one)
    } else {
        (one, other)
    };
    if !open(dropped) {
        Some(wider.clone())
    } else if !open(wider) && holds(wider, dropped) {
        Some(dropped.clone())
    } else {
        None
    }
}
