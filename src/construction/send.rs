//! Method calls.

use super::{Pair, TypeConstruction};
use crate::diagnostic::ruby::RubyDiagnostic;
use crate::ruby::ast::{Node, TypeComment};
use crate::type_inference::method_call::MethodCall;
use crate::type_inference::send_args::SendArgs;
use crate::types::subtyping::Constraints;
use crate::types::{Entry, Ty};

impl<'c, 'a> TypeConstruction<'c, 'a> {
    pub fn synthesize_sendish(
        &self,
        node: &'a Node,
        _hint: Option<&Ty>,
        _tapp: Option<(&'a TypeComment, &'a Node)>,
    ) -> Pair<'c, 'a> {
        self.type_any_rec(node, false)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn type_method_call(
        &self,
        _node: &'a Node,
        _method_name: &str,
        _receiver_type: &Ty,
        _entry: &Entry,
        _args: &[&'a Node],
        _block_params: Option<&'a Node>,
        _block_body: Option<&'a Node>,
        _tapp: Option<(&'a TypeComment, &'a Node)>,
        _hint: Option<&Ty>,
    ) -> Option<(MethodCall<'a>, TypeConstruction<'c, 'a>)> {
        None
    }
    pub fn type_check_untyped_args(&self, args: &[&'a Node]) -> TypeConstruction<'c, 'a> {
        let mut constr = self.clone();
        for a in args {
            constr = constr.synthesize(a, None, false).constr;
        }
        constr
    }
    pub fn type_check_args(
        &self,
        _method_name: Option<&str>,
        _args: &SendArgs<'a>,
        _constraints: &mut Constraints,
        _errors: &mut Vec<RubyDiagnostic>,
    ) -> TypeConstruction<'c, 'a> {
        self.clone()
    }
}
