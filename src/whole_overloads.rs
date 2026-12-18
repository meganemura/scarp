//! Scarp's own reading of a method's overloads for `--results`, beyond what Steep does.
//!
//! Steep types a call with an untyped argument by the first overload that accepts it, and Scarp
//! types it the same way. `--results` (which Steep does not have) then says whether that type
//! holds for the value: it does when every overload the call can reach returns one type. A member
//! that ends in `| ...`, as bigdecimal adds `Float#+`, keeps the overloads written before it, and
//! the call reaches those too, so this module gives every overload of the method as the definition
//! builder joins them. Nothing here changes a type or a diagnostic; only the `chosen_by_untyped`
//! mark of `--results` reads it, and only with `--whole-overloads`. Without the flag a `| ...`
//! member is read as Scarp 0.2.0 read it, by its own overloads alone.

use crate::construction::TypeConstruction;
use crate::method_name::MethodName;
use crate::rbs::ast::MethodType;
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// `--whole-overloads` turns the reading on for one run.
pub(crate) fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed)
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Every overload of the method a call reached; None when the builder cannot say, which the
/// caller reads as overloads that disagree.
pub(crate) fn whole_method(c: &TypeConstruction, name: &MethodName) -> Option<Vec<MethodType>> {
    let definitions = &c.hierarchy().definitions;
    let definition = match name {
        MethodName::Instance { type_name, .. } => definitions.build_instance(type_name).ok()?,
        MethodName::Singleton { type_name, .. } => definitions.build_singleton(type_name).ok()?,
    };
    let method = definition.methods.get(name.method_name())?;
    Some(method.defs.iter().map(|d| (*d.ty).clone()).collect())
}
