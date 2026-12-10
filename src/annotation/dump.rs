//! The `scarp steep-annotations` debug command: what `Source` makes of each file's comments, in
//! the form `test/support/steep_annotations.rb` prints Steep's answers, so the two compare line
//! by line.
//!
//! The boundary: prints; decides nothing.

use super::ignore::{IgnoreKind, Ignored};
use super::{Annotation, AnnotationKind, DynamicKind};
use crate::ruby::ast::{Node, Range, Value};
use crate::ruby::source::{Source, SourceError};
use crate::types::Factory;

/// Character offsets of byte offsets, as Ruby's ranges count.
struct Chars(Vec<usize>);

impl Chars {
    fn new(text: &[u8]) -> Chars {
        let mut t = Vec::with_capacity(text.len() + 1);
        let mut n = 0;
        for &b in text {
            t.push(n);
            // A UTF-8 continuation byte does not start a character.
            if b & 0xC0 != 0x80 {
                n += 1;
            }
        }
        t.push(n);
        Chars(t)
    }

    fn at(&self, b: usize) -> usize {
        self.0[b.min(self.0.len() - 1)]
    }

    fn range(&self, r: Range) -> String {
        format!("{}-{}", self.at(r.start), self.at(r.end))
    }
}

fn annotation(a: &Annotation, c: &Chars) -> String {
    let head = match &a.kind {
        AnnotationKind::VarType { name, ty } | AnnotationKind::IvarType { name, ty } => {
            format!("{} {name} : {ty}", a.kind.class_name())
        }
        AnnotationKind::ConstType { name, ty } => format!("ConstType {name} : {ty}"),
        AnnotationKind::MethodType { name, ty } => format!("MethodType {name} : {ty}"),
        AnnotationKind::ReturnType(t)
        | AnnotationKind::BlockType(t)
        | AnnotationKind::SelfType(t)
        | AnnotationKind::InstanceType(t)
        | AnnotationKind::ModuleType(t)
        | AnnotationKind::BreakType(t) => format!("{} {t}", a.kind.class_name()),
        AnnotationKind::Implements(m) => format!("Implements {} [{}]", m.name, m.args.join(", ")),
        AnnotationKind::Dynamic(ns) => format!(
            "Dynamic {}",
            ns.iter()
                .map(|n| {
                    let k = match n.kind {
                        DynamicKind::Instance => "instance",
                        DynamicKind::Module => "module",
                        DynamicKind::ModuleInstance => "module_instance",
                    };
                    format!("{}:{k}", n.name)
                })
                .collect::<Vec<_>>()
                .join(" ")
        ),
    };
    format!("{head} @{} line={}", c.range(a.location), a.line)
}

fn expr(n: &Node, c: &Chars) -> String {
    n.expression().map_or("nil".to_string(), |r| c.range(r))
}

fn walk(n: &Node, s: &Source, c: &Chars, out: &mut String, depth: usize) {
    let pad = "  ".repeat(depth);
    if (n.ty == "assertion" || n.ty == "tapp")
        && let Some(Value::TypeComment(tc)) = n.children.get(1)
    {
        out.push_str(&format!(
            "{pad}{} @{} comment={} type={}\n",
            n.ty,
            expr(n, c),
            c.range(tc.location),
            crate::types::inspect::string(tc.type_str())
        ));
    }
    let annots = s.node_annotations(n);
    if !annots.is_empty() {
        out.push_str(&format!("{pad}{} @{}\n", n.ty, expr(n, c)));
        for a in annots {
            out.push_str(&format!("{pad}  {}\n", annotation(a, c)));
        }
    }
    for v in &n.children {
        if let Value::Node(child) = v {
            walk(child, s, c, out, depth + 1);
        }
    }
}

/// One file's dump.
pub fn dump(code: &[u8], path: &str, factory: &Factory) -> String {
    let mut out = String::new();
    match Source::parse(code, path, factory) {
        Ok(s) => {
            let c = Chars::new(&s.text);
            match s.node.as_deref() {
                Some(n) => walk(n, &s, &c, &mut out, 0),
                None => {
                    for (_, annots) in s.each_annotation() {
                        out.push_str("nil\n");
                        for a in annots {
                            out.push_str(&format!("  {}\n", annotation(a, &c)));
                        }
                    }
                }
            }
            for i in &s.ignores {
                let what = match &i.kind {
                    IgnoreKind::Start => "start".to_string(),
                    IgnoreKind::End => "end".to_string(),
                    IgnoreKind::Line { .. } => format!(
                        "line @{} line={} {}",
                        c.range(i.location),
                        i.line,
                        match i.ignored_diagnostics() {
                            Ignored::All => "all".to_string(),
                            Ignored::Codes(cs) => cs.join(","),
                        }
                    ),
                };
                match i.kind {
                    IgnoreKind::Line { .. } => out.push_str(&format!("ignore {what}\n")),
                    _ => out.push_str(&format!(
                        "ignore {what} @{} line={}\n",
                        c.range(i.location),
                        i.line
                    )),
                }
            }
        }
        Err(SourceError::Annotation(e)) => {
            let text = crate::ruby::translate::buffer_source(code);
            let c = Chars::new(&text);
            out.push_str(&format!(
                "annotation syntax error: {} @{}\n",
                e.message,
                c.range(e.location)
            ));
        }
        Err(SourceError::Ruby(_)) => out.push_str("syntax error\n"),
        Err(SourceError::Runtime) => out.push_str("runtime error\n"),
    }
    out
}

/// `scarp steep-annotations CORE_DIR FILE...`.
pub fn main(core: &std::path::Path, files: &[String]) -> String {
    let declared = crate::types::debug::declared_from_dir(core);
    let factory = Factory::new(&declared);
    let mut out = String::new();
    for f in files {
        if files.len() > 1 {
            out.push_str(&format!("== {f}\n"));
        }
        let code = std::fs::read(f).expect("read file");
        out.push_str(&dump(&code, f, &factory));
    }
    out
}
