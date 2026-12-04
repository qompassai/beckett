//! A clean-room GDScript language core in Rust: lexer, parser, AST,
//! and a two-pass analyzer whose diagnostics mirror the behaviour
//! observed from Godot 4.7.2's own analyzer on the estate's corpus
//! and probe projects (SPEC §1 provenance law, §5 rule set).
//!
//! Two faces, one core (dual-usability): this library is the
//! embedding surface for the estate's making tools; the
//! `beckett` binary is the thin stdio face diver runs.

pub mod analyzer;
pub mod ast;
pub mod lexer;
pub mod native;
pub mod nav;
pub mod parser;
pub mod project;
pub mod span;
pub mod types;

pub use analyzer::{analyze_file, analyze_project};
pub use native::NativeDb;
pub use nav::{Definition, Hover};
pub use project::{ClassInfo, FileUnit, FuncSig, MemberInfo, MemberKind, Project};
pub use span::{Diagnostic, LineIndex, Severity, Span};

use std::path::Path;

use crate::ast::{ClassDecl, Member};

/// An LSP-shaped document symbol (kind values are LSP `SymbolKind`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    /// LSP SymbolKind: Class 5, Enum 10, EnumMember 22, Event 24,
    /// Function 12, Constant 14, Variable 13.
    pub kind: u32,
    pub range: Span,
    pub selection_range: Span,
    pub children: Vec<Symbol>,
}

/// Document symbols for one parsed file (Phase B feature matrix).
pub fn document_symbols(project: &Project, path: &Path) -> Vec<Symbol> {
    let Some(file) = project.file(path) else {
        return Vec::new();
    };
    class_symbols(&file.ast)
}

fn class_symbols(decl: &ClassDecl) -> Vec<Symbol> {
    let mut out = Vec::new();
    for m in &decl.members {
        match m {
            Member::Func(f) => out.push(Symbol {
                name: f.name.clone(),
                kind: 12,
                range: f.span,
                selection_range: f.name_span,
                children: Vec::new(),
            }),
            Member::Var {
                name,
                name_span,
                span,
                ..
            } => out.push(Symbol {
                name: name.clone(),
                kind: 13,
                range: *span,
                selection_range: *name_span,
                children: Vec::new(),
            }),
            Member::Const {
                name,
                name_span,
                span,
                ..
            } => out.push(Symbol {
                name: name.clone(),
                kind: 14,
                range: *span,
                selection_range: *name_span,
                children: Vec::new(),
            }),
            Member::Signal {
                name,
                name_span,
                span,
                ..
            } => out.push(Symbol {
                name: name.clone(),
                kind: 24,
                range: *span,
                selection_range: *name_span,
                children: Vec::new(),
            }),
            Member::Enum {
                name,
                name_span,
                variants,
                span,
            } => {
                if let Some(en) = name {
                    out.push(Symbol {
                        name: en.clone(),
                        kind: 10,
                        range: *span,
                        selection_range: *name_span,
                        children: variants
                            .iter()
                            .map(|(v, vspan, _)| Symbol {
                                name: v.clone(),
                                kind: 22,
                                range: *vspan,
                                selection_range: *vspan,
                                children: Vec::new(),
                            })
                            .collect(),
                    });
                } else {
                    for (v, vspan, _) in variants {
                        out.push(Symbol {
                            name: v.clone(),
                            kind: 14,
                            range: *vspan,
                            selection_range: *vspan,
                            children: Vec::new(),
                        });
                    }
                }
            }
            Member::InnerClass {
                name,
                name_span,
                decl: inner,
                span,
            } => out.push(Symbol {
                name: name.clone(),
                kind: 5,
                range: *span,
                selection_range: *name_span,
                children: class_symbols(inner),
            }),
        }
    }
    out
}
