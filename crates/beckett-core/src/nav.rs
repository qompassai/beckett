//! Navigation queries: hover and go-to-definition (SPEC §4 tranche B+1).
//!
//! The mechanism lives here in the library; the LSP face is a thin
//! translation, and `examples/nav_parity.rs` proves the same answers
//! in-process. Resolution mirrors the analyzer's model (SPEC §5): the
//! same scope order, the same member lookup, the same typing rules —
//! but read-only. Where the engine's surface behaviour was probed
//! (Godot 4.7.2 headless editor LSP, seat oracle captures), the shapes
//! below reproduce it exactly; the divergences that remain are named
//! in the B+1 build-log section (native documentation prose and
//! native default arguments are absent from the ClassDB dump, so
//! native hover is exact on the declaration line only).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::native::NativeDb;
use crate::project::{ClassInfo, FileUnit, MemberKind, Project};
use crate::span::Span;
use crate::types::Type;

/// A go-to-definition target: the file and byte range of the declared
/// name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub path: PathBuf,
    pub range: Span,
}

/// A hover answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hover {
    /// One markdown document per resolved candidate. One candidate is
    /// the common case; several arise for member access on an untyped
    /// (Variant) receiver, where the engine lists every script class
    /// declaring the member.
    Documents(Vec<String>),
    /// The position names a symbol but nothing resolves it. The engine
    /// answers `{"contents": []}` here, not a null result.
    Empty,
}

/// All definition targets for the symbol at `offset` in `path`
/// (byte offset into the file's text). Empty when the position is not
/// a symbol or the symbol has no script definition (natives, the
/// unresolved).
pub fn definitions(project: &Project, path: &Path, offset: usize) -> Vec<Definition> {
    match resolve_at(project, path, offset) {
        Outcome::Found(list) => list
            .iter()
            .flat_map(|r| definition_of(project, path, r))
            .collect(),
        _ => Vec::new(),
    }
}

/// The hover for the symbol at `offset`, rendered as the engine
/// renders it. `root` is the project root, used for the `res://`
/// path in the "Defined in" line. `None` when the position is not a
/// symbol at all (the engine answers a null result there).
pub fn hover(project: &Project, root: &Path, path: &Path, offset: usize) -> Option<Hover> {
    match resolve_at(project, path, offset) {
        Outcome::None => None,
        Outcome::Unresolved => Some(Hover::Empty),
        Outcome::Found(list) => Some(Hover::Documents(
            list.iter()
                .map(|r| render_hover(project, root, path, r))
                .collect(),
        )),
    }
}

enum Outcome {
    /// Not a symbol position.
    None,
    /// A symbol position that resolves to nothing.
    Unresolved,
    Found(Vec<Res>),
}

fn found(r: Res) -> Outcome {
    Outcome::Found(vec![r])
}

/// One resolved symbol.
enum Res {
    Local(LocalInfo),
    /// A member of a script class (the class that declares it).
    Member {
        owner: String,
        name: String,
    },
    /// A variant of a named enum in a script class.
    EnumVariant {
        owner: String,
        enum_name: String,
        variant: String,
    },
    /// A script class itself (root or inner), by registry key.
    Class {
        key: String,
    },
    /// An autoload identifier: the class it loads, by registry key.
    Autoload {
        key: String,
    },
    /// A member of a native class or builtin type.
    NativeMember {
        declarer: String,
        name: String,
        kind: NativeKind,
    },
    /// A native class, builtin type, or singleton.
    NativeClass {
        name: String,
    },
    /// A `@GDScript` / `@GlobalScope` constant.
    GlobalConst {
        name: String,
    },
    /// A `@GlobalScope` utility function.
    Utility {
        name: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NativeKind {
    Property,
    Method,
    Signal,
    Constant,
    EnumType,
}

/// A local binding (variable, constant, parameter, loop variable,
/// match binding) with everything hover and resolution need.
#[derive(Clone)]
struct LocalInfo {
    name: String,
    ty: Type,
    /// Type text hover shows: the written annotation, or the inferred
    /// type's display for a `:=` binding. `None` for a plain `=`
    /// binding — the engine shows no type there (probed).
    type_text: Option<String>,
    is_const: bool,
    name_span: Span,
}

/// A member lookup result, mirroring the analyzer's `MemberResult`
/// but carrying the declaring owner for navigation.
enum Hit {
    Var { owner: String, ty: Type },
    Const { owner: String, ty: Type },
    Func { owner: String },
    Signal { owner: String },
    EnumType { owner: String, enum_name: String },
    EnumVariant { owner: String, enum_name: String },
    InnerClass { key: String },
    NativeProp { declarer: String, ty: Type },
    NativeMethod { declarer: String, ret: Type },
    NativeSignal { declarer: String },
    NativeConst { declarer: String, ty: Type },
    NativeEnumType { declarer: String, enum_name: String },
}

impl Hit {
    fn to_res(&self, name: &str) -> Res {
        match self {
            Hit::Var { owner, .. }
            | Hit::Const { owner, .. }
            | Hit::Func { owner, .. }
            | Hit::Signal { owner, .. } => Res::Member {
                owner: owner.clone(),
                name: name.to_string(),
            },
            Hit::EnumType { owner, enum_name } => Res::Member {
                owner: owner.clone(),
                name: enum_name.clone(),
            },
            Hit::EnumVariant {
                owner, enum_name, ..
            } => Res::EnumVariant {
                owner: owner.clone(),
                enum_name: enum_name.clone(),
                variant: name.to_string(),
            },
            Hit::InnerClass { key } => Res::Class { key: key.clone() },
            Hit::NativeProp { declarer, .. } => Res::NativeMember {
                declarer: declarer.clone(),
                name: name.to_string(),
                kind: NativeKind::Property,
            },
            Hit::NativeMethod { declarer, .. } => Res::NativeMember {
                declarer: declarer.clone(),
                name: name.to_string(),
                kind: NativeKind::Method,
            },
            Hit::NativeSignal { declarer, .. } => Res::NativeMember {
                declarer: declarer.clone(),
                name: name.to_string(),
                kind: NativeKind::Signal,
            },
            Hit::NativeConst { declarer, .. } => Res::NativeMember {
                declarer: declarer.clone(),
                name: name.to_string(),
                kind: NativeKind::Constant,
            },
            Hit::NativeEnumType {
                declarer,
                enum_name,
            } => Res::NativeMember {
                declarer: declarer.clone(),
                name: enum_name.clone(),
                kind: NativeKind::EnumType,
            },
        }
    }

    fn ty(&self) -> Type {
        match self {
            Hit::Var { ty, .. } | Hit::Const { ty, .. } => ty.clone(),
            Hit::Func { .. } | Hit::NativeMethod { .. } => Type::Builtin("Callable".into()),
            Hit::Signal { .. } | Hit::NativeSignal { .. } => Type::Builtin("Signal".into()),
            Hit::EnumType { owner, enum_name } => Type::EnumClass {
                owner: Some(owner.clone()),
                name: enum_name.clone(),
            },
            Hit::NativeEnumType {
                declarer,
                enum_name,
            } => Type::EnumClass {
                owner: Some(declarer.clone()),
                name: enum_name.clone(),
            },
            Hit::EnumVariant {
                owner, enum_name, ..
            } => Type::Enum {
                owner: Some(owner.clone()),
                name: enum_name.clone(),
            },
            Hit::InnerClass { .. } => Type::Variant,
            Hit::NativeProp { ty, .. } | Hit::NativeConst { ty, .. } => ty.clone(),
        }
    }
}

/// The navigation context for one query: the file being asked about,
/// the class body the position sits in, and the local scope stack
/// built while walking toward the position.
struct NavCx<'p> {
    project: &'p Project,
    native: &'p NativeDb,
    file: &'p FileUnit,
    offset: usize,
    class_key: String,
    locals: Vec<LocalInfo>,
    scopes: Vec<usize>,
}

fn resolve_at(project: &Project, path: &Path, offset: usize) -> Outcome {
    let Some(file) = project.file(path) else {
        return Outcome::None;
    };
    if offset > file.text.len() {
        return Outcome::None;
    }
    let Some((key, decl, self_member)) = class_at(&file.ast, &file.class_name, offset, None) else {
        return Outcome::None;
    };
    let mut cx = NavCx {
        project,
        native: project.native(),
        file,
        offset,
        class_key: key.clone(),
        locals: Vec::new(),
        scopes: vec![0],
    };
    // The position is the inner class's own name in its parent.
    if let Some((parent_key, member)) = &self_member
        && let Member::InnerClass {
            name, name_span, ..
        } = member
        && name_span.contains(offset)
    {
        return found(Res::Member {
            owner: parent_key.clone(),
            name: name.clone(),
        });
    }
    if let Some((_, span)) = &decl.class_name
        && span.contains(offset)
    {
        return found(Res::Class { key });
    }
    if let Some(tref) = &decl.extends
        && tref.span.contains(offset)
        && let Some(o) = cx.type_ref_at(tref)
    {
        return o;
    }
    for member in &decl.members {
        if let Some(o) = cx.member_at(member) {
            return o;
        }
    }
    Outcome::None
}

/// The deepest class declaration containing a position: its
/// registry key, the declaration, and — for inner classes — the
/// parent key and member that declare it.
type ClassAt<'a> = (String, &'a ClassDecl, Option<(String, &'a Member)>);

fn class_at<'a>(
    decl: &'a ClassDecl,
    key: &str,
    offset: usize,
    parent: Option<(String, &'a Member)>,
) -> Option<ClassAt<'a>> {
    if !decl.span.contains(offset) {
        return None;
    }
    for m in &decl.members {
        if let Member::InnerClass {
            name,
            decl: inner,
            span,
            ..
        } = m
            && span.contains(offset)
        {
            let ikey = format!("{key}.{name}");
            return class_at(inner, &ikey, offset, Some((key.to_string(), m)));
        }
    }
    Some((key.to_string(), decl, parent))
}

impl<'p> NavCx<'p> {
    fn push_scope(&mut self) {
        self.scopes.push(self.locals.len());
    }

    fn pop_scope(&mut self) {
        let n = self.scopes.pop().unwrap_or(0);
        self.locals.truncate(n);
    }

    fn declare(&mut self, info: LocalInfo) {
        // Duplicates are fine: lookup searches nearest-last, and
        // popping a scope truncates back past the shadowing entry.
        self.locals.push(info);
    }

    fn find_local(&self, name: &str) -> Option<&LocalInfo> {
        self.locals.iter().rev().find(|l| l.name == name)
    }

    /// The script-class chain starting at `key` (inclusive), nearest
    /// first — the analyzer's walk, read-only.
    fn script_chain(&self, key: &str) -> Vec<String> {
        let mut chain = Vec::new();
        let mut cur = Some(key.to_string());
        let mut seen = std::collections::HashSet::new();
        while let Some(k) = cur {
            if !seen.insert(k.clone()) || chain.len() > 64 {
                break;
            }
            chain.push(k.clone());
            cur = self
                .project
                .class(&k)
                .and_then(|ci| self.project.script_base_key(ci));
        }
        chain
    }

    /// The native class a key's lookups fall through to: the key
    /// itself when native, else its chain's native root.
    fn native_key(&self, key: &str) -> Option<String> {
        if self.native.is_class(key) {
            return Some(key.to_string());
        }
        self.project
            .class(key)
            .and_then(|ci| self.project.native_base(ci))
    }

    fn member_at(&mut self, member: &Member) -> Option<Outcome> {
        match member {
            Member::Func(f) => self.func_at(f, true),
            Member::Var {
                name,
                name_span,
                ty,
                init,
                setter,
                getter,
                span,
                ..
            } => {
                if name_span.contains(self.offset) {
                    return Some(self.own_member(name));
                }
                if let Some(t) = ty
                    && t.span.contains(self.offset)
                {
                    return self.type_ref_at(t);
                }
                if let Some(e) = init
                    && e.span.contains(self.offset)
                {
                    return self.expr_at(e);
                }
                for accessor in [setter, getter].into_iter().flatten() {
                    if accessor.span.contains(self.offset) {
                        return self.func_at(accessor, false);
                    }
                }
                let _ = span;
                None
            }
            Member::Const {
                name,
                name_span,
                ty,
                value,
                ..
            } => {
                if name_span.contains(self.offset) {
                    return Some(self.own_member(name));
                }
                if let Some(t) = ty
                    && t.span.contains(self.offset)
                {
                    return self.type_ref_at(t);
                }
                if value.span.contains(self.offset) {
                    return self.expr_at(value);
                }
                None
            }
            Member::Signal {
                name,
                name_span,
                params,
                ..
            } => {
                if name_span.contains(self.offset) {
                    return Some(self.own_member(name));
                }
                for p in params {
                    if p.name_span.contains(self.offset) {
                        return Some(found(Res::Local(self.param_local(p))));
                    }
                    if let Some(t) = &p.ty
                        && t.span.contains(self.offset)
                    {
                        return self.type_ref_at(t);
                    }
                }
                None
            }
            Member::Enum {
                name,
                name_span,
                variants,
                ..
            } => {
                if name_span.contains(self.offset) {
                    return name.as_ref().map(|n| self.own_member(n));
                }
                for (vname, vspan, vexpr) in variants {
                    if vspan.contains(self.offset) {
                        return Some(match name {
                            Some(n) => found(Res::EnumVariant {
                                owner: self.class_key.clone(),
                                enum_name: n.clone(),
                                variant: vname.clone(),
                            }),
                            // Anonymous-enum variants are class constants.
                            None => self.own_member(vname),
                        });
                    }
                    if let Some(e) = vexpr
                        && e.span.contains(self.offset)
                    {
                        return self.expr_at(e);
                    }
                }
                None
            }
            Member::InnerClass { .. } => None,
        }
    }

    fn own_member(&self, name: &str) -> Outcome {
        found(Res::Member {
            owner: self.class_key.clone(),
            name: name.to_string(),
        })
    }

    /// A function (member function, setter, or getter) whose span may
    /// contain the position. `named` enables the declaration-point
    /// rule: pointing at an overriding declaration resolves to the
    /// base declaration it overrides (probed engine behaviour).
    fn func_at(&mut self, f: &FuncDecl, named: bool) -> Option<Outcome> {
        if !f.span.contains(self.offset) {
            return None;
        }
        if named && f.name_span.contains(self.offset) {
            let owner = self
                .override_owner(&f.name)
                .unwrap_or_else(|| self.class_key.clone());
            return Some(found(Res::Member {
                owner,
                name: f.name.clone(),
            }));
        }
        if let Some(t) = &f.return_ty
            && t.span.contains(self.offset)
        {
            return self.type_ref_at(t);
        }
        for p in &f.params {
            if p.name_span.contains(self.offset) {
                return Some(found(Res::Local(self.param_local(p))));
            }
            if let Some(t) = &p.ty
                && t.span.contains(self.offset)
            {
                return self.type_ref_at(t);
            }
            if let Some(d) = &p.default
                && d.span.contains(self.offset)
            {
                return self.expr_at(d);
            }
        }
        if f.body.iter().any(|s| stmt_span(s).contains(self.offset)) {
            self.push_scope();
            for p in &f.params {
                let info = self.param_local(p);
                self.declare(info);
            }
            let r = self.stmts_at(&f.body);
            self.pop_scope();
            return r;
        }
        None
    }

    /// The nearest script base class of the current class that
    /// declares a function `name`, if any.
    fn override_owner(&self, name: &str) -> Option<String> {
        for ck in self.script_chain(&self.class_key).into_iter().skip(1) {
            if let Some(ci) = self.project.class(&ck)
                && ci.funcs.contains_key(name)
            {
                return Some(ck);
            }
        }
        None
    }

    fn param_local(&self, p: &Param) -> LocalInfo {
        LocalInfo {
            name: p.name.clone(),
            ty: p
                .ty
                .as_ref()
                .map(|t| self.project.resolve_type(t, Some(&self.class_key)))
                .unwrap_or(Type::Variant),
            type_text: p.ty.as_ref().map(tref_text),
            is_const: false,
            name_span: p.name_span,
        }
    }

    fn var_local(
        &self,
        name: &str,
        name_span: Span,
        ty: Option<&TypeRef>,
        init: Option<&Expr>,
        inferred: bool,
        is_const: bool,
    ) -> LocalInfo {
        let resolved = match ty {
            Some(t) => self.project.resolve_type(t, Some(&self.class_key)),
            None => init.map(|e| self.type_of(e)).unwrap_or(Type::Variant),
        };
        let type_text = match ty {
            Some(t) => Some(tref_text(t)),
            None if inferred => Some(resolved.display()),
            None => None,
        };
        LocalInfo {
            name: name.to_string(),
            ty: resolved,
            type_text,
            is_const,
            name_span,
        }
    }
}

fn stmt_span(s: &Stmt) -> Span {
    match s {
        Stmt::VarDecl { span, .. }
        | Stmt::ConstDecl { span, .. }
        | Stmt::Assign { span, .. }
        | Stmt::If { span, .. }
        | Stmt::While { span, .. }
        | Stmt::For { span, .. }
        | Stmt::Match { span, .. }
        | Stmt::Return { span, .. }
        | Stmt::Assert { span, .. } => *span,
        Stmt::Expr(e) => e.span,
        Stmt::Break(sp) | Stmt::Continue(sp) | Stmt::Pass(sp) => *sp,
    }
}

/// The written form of a type reference, as the engine renders it in
/// hover signatures (`Array[Color]`, `BaseThing.Kind`).
fn tref_text(t: &TypeRef) -> String {
    let mut s = t.path.join(".");
    if !t.args.is_empty() {
        let inner: Vec<String> = t.args.iter().map(tref_text).collect();
        s += &format!("[{}]", inner.join(", "));
    }
    s
}

impl<'p> NavCx<'p> {
    fn stmts_at(&mut self, body: &[Stmt]) -> Option<Outcome> {
        for s in body {
            if stmt_span(s).contains(self.offset) {
                return self.stmt_at(s);
            }
            self.stmt_effects(s);
        }
        None
    }

    /// Scope effects of a statement that lies entirely before the
    /// position: only declarations matter.
    fn stmt_effects(&mut self, s: &Stmt) {
        match s {
            Stmt::VarDecl {
                name,
                name_span,
                ty,
                init,
                inferred,
                ..
            } => {
                let info = self.var_local(
                    name,
                    *name_span,
                    ty.as_ref(),
                    init.as_ref(),
                    *inferred,
                    false,
                );
                self.declare(info);
            }
            Stmt::ConstDecl {
                name,
                name_span,
                ty,
                value,
                ..
            } => {
                let info = self.var_local(name, *name_span, ty.as_ref(), Some(value), false, true);
                self.declare(info);
            }
            _ => {}
        }
    }

    fn stmt_at(&mut self, s: &Stmt) -> Option<Outcome> {
        match s {
            Stmt::VarDecl {
                name,
                name_span,
                ty,
                init,
                inferred,
                ..
            } => {
                if let Some(e) = init
                    && e.span.contains(self.offset)
                {
                    return self.expr_at(e);
                }
                if let Some(t) = ty
                    && t.span.contains(self.offset)
                {
                    return self.type_ref_at(t);
                }
                if name_span.contains(self.offset) {
                    let info = self.var_local(
                        name,
                        *name_span,
                        ty.as_ref(),
                        init.as_ref(),
                        *inferred,
                        false,
                    );
                    return Some(found(Res::Local(info)));
                }
                None
            }
            Stmt::ConstDecl {
                name,
                name_span,
                ty,
                value,
                ..
            } => {
                if value.span.contains(self.offset) {
                    return self.expr_at(value);
                }
                if let Some(t) = ty
                    && t.span.contains(self.offset)
                {
                    return self.type_ref_at(t);
                }
                if name_span.contains(self.offset) {
                    let info =
                        self.var_local(name, *name_span, ty.as_ref(), Some(value), false, true);
                    return Some(found(Res::Local(info)));
                }
                None
            }
            Stmt::Expr(e) => self.expr_at(e),
            Stmt::Assign { target, value, .. } => {
                if target.span.contains(self.offset) {
                    return self.expr_at(target);
                }
                if value.span.contains(self.offset) {
                    return self.expr_at(value);
                }
                None
            }
            Stmt::If {
                cond,
                then_body,
                elifs,
                else_body,
                ..
            } => {
                if cond.span.contains(self.offset) {
                    return self.expr_at(cond);
                }
                for body in std::iter::once(then_body)
                    .chain(elifs.iter().map(|(_, b)| b))
                    .chain(else_body.iter())
                {
                    if body.iter().any(|s| stmt_span(s).contains(self.offset)) {
                        self.push_scope();
                        let r = self.stmts_at(body);
                        self.pop_scope();
                        return r;
                    }
                }
                for (c, _) in elifs {
                    if c.span.contains(self.offset) {
                        return self.expr_at(c);
                    }
                }
                None
            }
            Stmt::While { cond, body, .. } => {
                if cond.span.contains(self.offset) {
                    return self.expr_at(cond);
                }
                if body.iter().any(|s| stmt_span(s).contains(self.offset)) {
                    self.push_scope();
                    let r = self.stmts_at(body);
                    self.pop_scope();
                    return r;
                }
                None
            }
            Stmt::For {
                var,
                var_span,
                var_ty,
                iter,
                body,
                ..
            } => {
                if iter.span.contains(self.offset) {
                    return self.expr_at(iter);
                }
                if let Some(t) = var_ty
                    && t.span.contains(self.offset)
                {
                    return self.type_ref_at(t);
                }
                if var_span.contains(self.offset) {
                    return Some(found(Res::Local(self.for_local(
                        var,
                        *var_span,
                        var_ty.as_ref(),
                        iter,
                    ))));
                }
                if body.iter().any(|s| stmt_span(s).contains(self.offset)) {
                    let info = self.for_local(var, *var_span, var_ty.as_ref(), iter);
                    self.push_scope();
                    self.declare(info);
                    let r = self.stmts_at(body);
                    self.pop_scope();
                    return r;
                }
                None
            }
            Stmt::Match { subject, arms, .. } => {
                if subject.span.contains(self.offset) {
                    return self.expr_at(subject);
                }
                for arm in arms {
                    if !arm.span.contains(self.offset) {
                        continue;
                    }
                    for pat in &arm.patterns {
                        if let Some(o) = self.pattern_at(pat) {
                            return Some(o);
                        }
                    }
                    if arm.body.iter().any(|s| stmt_span(s).contains(self.offset)) {
                        self.push_scope();
                        for pat in &arm.patterns {
                            self.declare_pattern_bindings(pat);
                        }
                        let r = self.stmts_at(&arm.body);
                        self.pop_scope();
                        return r;
                    }
                }
                None
            }
            Stmt::Return { value, .. } => match value {
                Some(e) if e.span.contains(self.offset) => self.expr_at(e),
                _ => None,
            },
            Stmt::Assert { cond, message, .. } => {
                if cond.span.contains(self.offset) {
                    return self.expr_at(cond);
                }
                if let Some(m) = message
                    && m.span.contains(self.offset)
                {
                    return self.expr_at(m);
                }
                None
            }
            Stmt::Break(_) | Stmt::Continue(_) | Stmt::Pass(_) => None,
        }
    }

    fn for_local(
        &self,
        var: &str,
        var_span: Span,
        var_ty: Option<&TypeRef>,
        iter: &Expr,
    ) -> LocalInfo {
        let ty = match var_ty {
            Some(t) => self.project.resolve_type(t, Some(&self.class_key)),
            None => match self.type_of(iter) {
                Type::ArrayOf(inner) => *inner,
                _ => Type::Variant,
            },
        };
        LocalInfo {
            name: var.to_string(),
            ty,
            type_text: var_ty.map(tref_text),
            is_const: false,
            name_span: var_span,
        }
    }

    fn pattern_at(&mut self, pat: &Pattern) -> Option<Outcome> {
        match pat {
            Pattern::Binding(name, span) if span.contains(self.offset) => {
                Some(found(Res::Local(LocalInfo {
                    name: name.clone(),
                    ty: Type::Variant,
                    type_text: None,
                    is_const: false,
                    name_span: *span,
                })))
            }
            Pattern::Literal(e) | Pattern::Expr(e) if e.span.contains(self.offset) => {
                self.expr_at(e)
            }
            Pattern::Array(pats, _) => pats.iter().find_map(|p| self.pattern_at(p)),
            Pattern::Dict(pairs, _) => pairs
                .iter()
                .find_map(|(k, v)| self.pattern_at(k).or_else(|| self.pattern_at(v))),
            _ => None,
        }
    }

    fn declare_pattern_bindings(&mut self, pat: &Pattern) {
        match pat {
            Pattern::Binding(name, span) => {
                self.declare(LocalInfo {
                    name: name.clone(),
                    ty: Type::Variant,
                    type_text: None,
                    is_const: false,
                    name_span: *span,
                });
            }
            Pattern::Array(pats, _) => {
                for p in pats {
                    self.declare_pattern_bindings(p);
                }
            }
            Pattern::Dict(pairs, _) => {
                for (k, v) in pairs {
                    self.declare_pattern_bindings(k);
                    self.declare_pattern_bindings(v);
                }
            }
            _ => {}
        }
    }

    fn expr_at(&mut self, e: &Expr) -> Option<Outcome> {
        if !e.span.contains(self.offset) {
            return None;
        }
        match &e.kind {
            ExprKind::Ident(name) => Some(self.ident_outcome(name)),
            ExprKind::Member(recv, name, name_span) => {
                if name_span.contains(self.offset) {
                    Some(self.member_outcome(recv, name))
                } else {
                    self.expr_at(recv)
                }
            }
            ExprKind::Call(callee, args) => {
                if callee.span.contains(self.offset) {
                    return self.expr_at(callee);
                }
                for a in args {
                    if let Some(o) = self.expr_at(a) {
                        return Some(o);
                    }
                }
                None
            }
            ExprKind::Cast(value, tref) | ExprKind::Is(value, tref) => {
                if tref.span.contains(self.offset) {
                    return self.type_ref_at(tref);
                }
                self.expr_at(value)
            }
            ExprKind::Index(base, idx) => self.expr_at(base).or_else(|| self.expr_at(idx)),
            ExprKind::Binary(_, l, r) => self.expr_at(l).or_else(|| self.expr_at(r)),
            ExprKind::Unary(_, x) | ExprKind::Await(x) => self.expr_at(x),
            ExprKind::Ternary(c, a, b) => self
                .expr_at(c)
                .or_else(|| self.expr_at(a))
                .or_else(|| self.expr_at(b)),
            ExprKind::Array(items) => items.iter().find_map(|i| self.expr_at(i)),
            ExprKind::Dict(entries) => entries
                .iter()
                .find_map(|(k, v)| self.expr_at(k).or_else(|| self.expr_at(v))),
            ExprKind::Self_ | ExprKind::Super => Some(Outcome::Unresolved),
            ExprKind::Lambda(lam) => {
                for p in &lam.params {
                    if p.name_span.contains(self.offset) {
                        return Some(found(Res::Local(self.param_local(p))));
                    }
                    if let Some(t) = &p.ty
                        && t.span.contains(self.offset)
                    {
                        return self.type_ref_at(t);
                    }
                    if let Some(d) = &p.default
                        && d.span.contains(self.offset)
                    {
                        return self.expr_at(d);
                    }
                }
                if let Some(t) = &lam.return_ty
                    && t.span.contains(self.offset)
                {
                    return self.type_ref_at(t);
                }
                self.push_scope();
                for p in &lam.params {
                    let info = self.param_local(p);
                    self.declare(info);
                }
                let r = match &lam.expr_body {
                    Some(e2) => self.expr_at(e2),
                    None => self.stmts_at(&lam.stmt_body),
                };
                self.pop_scope();
                r
            }
            _ => None,
        }
    }

    fn ident_outcome(&self, name: &str) -> Outcome {
        match self.resolve_ident(name) {
            Some(r) => found(r),
            None => Outcome::Unresolved,
        }
    }

    /// Identifier resolution in the analyzer's order: locals, own
    /// class chain, autoloads, singletons, classes, global constants,
    /// utility functions.
    fn resolve_ident(&self, name: &str) -> Option<Res> {
        if let Some(l) = self.find_local(name) {
            return Some(Res::Local(l.clone()));
        }
        if let Some(hit) = self.lookup_member(&self.class_key, name) {
            return Some(hit.to_res(name));
        }
        if let Some(key) = self.project.autoload_class(name) {
            return Some(Res::Autoload {
                key: key.to_string(),
            });
        }
        if self.native.is_singleton(name) {
            return Some(Res::NativeClass {
                name: name.to_string(),
            });
        }
        if self.project.class(name).is_some() {
            return Some(Res::Class {
                key: name.to_string(),
            });
        }
        if self.native.is_class(name) || self.native.builtin(name).is_some() {
            return Some(Res::NativeClass {
                name: name.to_string(),
            });
        }
        if self.native.global_constant_type(name).is_some() {
            return Some(Res::GlobalConst {
                name: name.to_string(),
            });
        }
        if self.native.utility(name).is_some() {
            return Some(Res::Utility {
                name: name.to_string(),
            });
        }
        None
    }

    /// Member lookup through a class key: the script chain first,
    /// then the native root (or the key itself when native).
    fn lookup_member(&self, key: &str, name: &str) -> Option<Hit> {
        for ck in self.script_chain(key) {
            if let Some(ci) = self.project.class(&ck)
                && let Some(m) = ci.members.get(name)
            {
                return Some(self.hit_for(&ck, name, &m.kind));
            }
        }
        if let Some(nk) = self.native_key(key) {
            return self.native_member(&nk, name);
        }
        None
    }

    fn hit_for(&self, owner: &str, name: &str, kind: &MemberKind) -> Hit {
        match kind {
            MemberKind::Var { ty, .. } => Hit::Var {
                owner: owner.to_string(),
                ty: ty
                    .as_ref()
                    .map(|t| self.project.resolve_type(t, Some(owner)))
                    .unwrap_or(Type::Variant),
            },
            MemberKind::Const { ty } => Hit::Const {
                owner: owner.to_string(),
                ty: ty
                    .as_ref()
                    .map(|t| self.project.resolve_type(t, Some(owner)))
                    .unwrap_or(Type::Variant),
            },
            MemberKind::Signal { .. } => Hit::Signal {
                owner: owner.to_string(),
            },
            MemberKind::Func => Hit::Func {
                owner: owner.to_string(),
            },
            MemberKind::Enum { .. } => Hit::EnumType {
                owner: owner.to_string(),
                enum_name: name.to_string(),
            },
            MemberKind::InnerClass { class_key } => Hit::InnerClass {
                key: class_key.clone(),
            },
        }
    }

    fn native_member(&self, class: &str, name: &str) -> Option<Hit> {
        let db = self.native;
        if let Some((t, declarer)) = db.find_property(class, name) {
            let ty = db
                .enum_property_type(class, name)
                .unwrap_or_else(|| self.native.type_from_api(&t));
            return Some(Hit::NativeProp { declarer, ty });
        }
        if let Some((sig, declarer)) = db.find_method_decl(class, name) {
            return Some(Hit::NativeMethod {
                declarer,
                ret: self.native.type_from_api(&sig.return_type),
            });
        }
        for anc in db.class_chain(class) {
            if let Some(nc) = db.class(&anc) {
                if nc.signals.iter().any(|s| s == name) {
                    return Some(Hit::NativeSignal { declarer: anc });
                }
                if let Some(v) = nc.constants.get(name) {
                    return Some(Hit::NativeConst {
                        declarer: anc.clone(),
                        ty: json_type(v),
                    });
                }
                if nc.enums.contains_key(name) {
                    return Some(Hit::NativeEnumType {
                        declarer: anc,
                        enum_name: name.to_string(),
                    });
                }
            }
        }
        None
    }

    fn builtin_member(&self, bname: &str, name: &str) -> Option<Hit> {
        let b = self.native.builtin(bname)?;
        if let Some(t) = b.members.get(name) {
            return Some(Hit::NativeProp {
                declarer: bname.to_string(),
                ty: self.native.type_from_api(t),
            });
        }
        if let Some(sig) = b.methods.get(name) {
            return Some(Hit::NativeMethod {
                declarer: bname.to_string(),
                ret: self.native.type_from_api(&sig.return_type),
            });
        }
        if let Some(v) = b.constants.get(name) {
            return Some(Hit::NativeConst {
                declarer: bname.to_string(),
                ty: json_type(v),
            });
        }
        if b.enums.contains_key(name) {
            return Some(Hit::NativeEnumType {
                declarer: bname.to_string(),
                enum_name: name.to_string(),
            });
        }
        None
    }

    fn member_or_unresolved(&self, key: &str, name: &str) -> Outcome {
        match self.lookup_member(key, name) {
            Some(hit) => found(hit.to_res(name)),
            None => Outcome::Unresolved,
        }
    }

    /// Resolve `recv.name` where the position is on `name`.
    fn member_outcome(&self, recv: &Expr, name: &str) -> Outcome {
        if let Some(base) = self.static_base(recv) {
            return match base {
                StaticBase::This => self.member_or_unresolved(&self.class_key.clone(), name),
                StaticBase::Super => {
                    let ci = self.project.class(&self.class_key);
                    if let Some(bk) = ci.and_then(|ci| self.project.script_base_key(ci)) {
                        self.member_or_unresolved(&bk, name)
                    } else if let Some(nb) = ci.and_then(|ci| self.project.native_base(ci)) {
                        match self.native_member(&nb, name) {
                            Some(hit) => found(hit.to_res(name)),
                            None => Outcome::Unresolved,
                        }
                    } else {
                        Outcome::Unresolved
                    }
                }
                StaticBase::ClassKey(k) => {
                    if self.project.class(&k).is_some() {
                        self.member_or_unresolved(&k, name)
                    } else if self.native.builtin(&k).is_some() {
                        match self.builtin_member(&k, name) {
                            Some(hit) => found(hit.to_res(name)),
                            None => Outcome::Unresolved,
                        }
                    } else if self.native.is_class(&k) {
                        match self.native_member(&k, name) {
                            Some(hit) => found(hit.to_res(name)),
                            None => Outcome::Unresolved,
                        }
                    } else {
                        Outcome::Unresolved
                    }
                }
                StaticBase::EnumTy(t) => self.enum_variant_outcome(&t, name),
            };
        }
        let direct = match self.type_of(recv) {
            Type::Object(k) => self.member_or_unresolved(&k, name),
            Type::Builtin(b) => match self.builtin_member(&b, name) {
                Some(hit) => found(hit.to_res(name)),
                None => Outcome::Unresolved,
            },
            Type::EnumClass { owner, name: en } => {
                self.enum_variant_outcome(&Type::Enum { owner, name: en }, name)
            }
            _ => Outcome::Unresolved,
        };
        if !matches!(direct, Outcome::Unresolved) {
            return direct;
        }
        // The engine falls back to every script class that declares
        // the member when direct lookup fails - for untyped
        // receivers and for typed ones whose type does not declare
        // it alike (both probed).
        let cands = self.variant_candidates(name);
        if cands.is_empty() {
            Outcome::Unresolved
        } else {
            Outcome::Found(cands)
        }
    }

    fn enum_variant_outcome(&self, ty: &Type, variant: &str) -> Outcome {
        match ty {
            Type::Enum {
                owner: Some(owner),
                name: en,
            } => {
                let owner = owner.clone();
                let en = en.clone();
                if self.enum_has_variant(&owner, &en, variant) {
                    found(Res::EnumVariant {
                        owner,
                        enum_name: en,
                        variant: variant.to_string(),
                    })
                } else {
                    Outcome::Unresolved
                }
            }
            Type::Enum {
                owner: None,
                name: gname,
            } => {
                if self
                    .native
                    .global_enum_values(gname)
                    .is_some_and(|vs| vs.iter().any(|v| v == variant))
                {
                    found(Res::NativeMember {
                        declarer: gname.clone(),
                        name: variant.to_string(),
                        kind: NativeKind::Constant,
                    })
                } else {
                    Outcome::Unresolved
                }
            }
            _ => Outcome::Unresolved,
        }
    }

    fn enum_has_variant(&self, owner: &str, enum_name: &str, variant: &str) -> bool {
        let Some(ci) = self.project.class(owner) else {
            return false;
        };
        if let Some(m) = ci.members.get(enum_name)
            && let MemberKind::Enum { variants, .. } = &m.kind
        {
            return variants.iter().any(|v| v == variant);
        }
        false
    }

    /// Every script class declaring `name`, in file-path order — the
    /// engine's answer for member access on an untyped receiver.
    fn variant_candidates(&self, name: &str) -> Vec<Res> {
        let mut classes: Vec<&ClassInfo> = self
            .project
            .class_keys()
            .filter_map(|k| self.project.class(k))
            .collect();
        classes.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.key.cmp(&b.key)));
        classes
            .into_iter()
            .filter(|ci| ci.members.contains_key(name))
            .map(|ci| Res::Member {
                owner: ci.key.clone(),
                name: name.to_string(),
            })
            .collect()
    }

    /// A receiver that names a class, enum, or `self`/`super`
    /// directly (the analyzer's static bases).
    fn static_base(&self, recv: &Expr) -> Option<StaticBase> {
        match &recv.kind {
            ExprKind::Self_ => Some(StaticBase::This),
            ExprKind::Super => Some(StaticBase::Super),
            ExprKind::Ident(name) => {
                if self.find_local(name).is_some() {
                    return None;
                }
                if let Some(hit) = self.lookup_member(&self.class_key, name) {
                    return match hit {
                        Hit::EnumType { owner, enum_name } => {
                            Some(StaticBase::EnumTy(Type::Enum {
                                owner: Some(owner),
                                name: enum_name,
                            }))
                        }
                        Hit::InnerClass { key } => Some(StaticBase::ClassKey(key)),
                        _ => None,
                    };
                }
                if self.project.class(name).is_some()
                    || self.native.is_class(name)
                    || self.native.builtin(name).is_some()
                {
                    return Some(StaticBase::ClassKey(name.clone()));
                }
                if self.native.global_enum(name) {
                    return Some(StaticBase::EnumTy(Type::Enum {
                        owner: None,
                        name: name.clone(),
                    }));
                }
                None
            }
            _ => None,
        }
    }

    /// The member hit for `recv.name`, for typing.
    fn member_hit(&self, recv: &Expr, name: &str) -> Option<Hit> {
        if let Some(base) = self.static_base(recv) {
            return match base {
                StaticBase::This => self.lookup_member(&self.class_key, name),
                StaticBase::Super => {
                    let ci = self.project.class(&self.class_key)?;
                    if let Some(bk) = self.project.script_base_key(ci) {
                        self.lookup_member(&bk, name)
                    } else if let Some(nb) = self.project.native_base(ci) {
                        self.native_member(&nb, name)
                    } else {
                        None
                    }
                }
                StaticBase::ClassKey(k) => {
                    if self.project.class(&k).is_some() {
                        self.lookup_member(&k, name)
                    } else if self.native.builtin(&k).is_some() {
                        self.builtin_member(&k, name)
                    } else if self.native.is_class(&k) {
                        self.native_member(&k, name)
                    } else {
                        None
                    }
                }
                StaticBase::EnumTy(t) => match &t {
                    Type::Enum {
                        owner: Some(owner),
                        name: en,
                    } if self.enum_has_variant(owner, en, name) => Some(Hit::EnumVariant {
                        owner: owner.clone(),
                        enum_name: en.clone(),
                    }),
                    _ => None,
                },
            };
        }
        match self.type_of(recv) {
            Type::Object(k) => self.lookup_member(&k, name),
            Type::Builtin(b) => self.builtin_member(&b, name),
            Type::EnumClass {
                owner: Some(owner),
                name: en,
            } => {
                if self.enum_has_variant(&owner, &en, name) {
                    Some(Hit::EnumVariant {
                        owner,
                        enum_name: en,
                    })
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// The type of an expression, mirroring the analyzer's typing
    /// closely enough to choose member-resolution targets. Read-only;
    /// never records diagnostics.
    fn type_of(&self, e: &Expr) -> Type {
        match &e.kind {
            ExprKind::Int(_) => Type::Int,
            ExprKind::Float(_) => Type::Float,
            ExprKind::Str(_) => Type::Str,
            ExprKind::StringName(_) => Type::StringName,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Null => Type::Variant,
            ExprKind::NodePath(_) => Type::NodePath,
            ExprKind::UniqueNode(_) => Type::Object("Node".into()),
            ExprKind::Array(items) => {
                let mut elem: Option<Type> = None;
                let mut uniform = true;
                for it in items {
                    let t = self.type_of(it);
                    match &elem {
                        None => elem = Some(t),
                        Some(prev) if *prev == t => {}
                        Some(_) => uniform = false,
                    }
                }
                match (uniform, elem) {
                    (true, Some(t)) if t != Type::Variant => Type::ArrayOf(Box::new(t)),
                    _ => Type::Builtin("Array".into()),
                }
            }
            ExprKind::Dict(_) => Type::Builtin("Dictionary".into()),
            ExprKind::Ident(name) => self.ident_type(name),
            ExprKind::Self_ => Type::Object(self.class_key.clone()),
            ExprKind::Super => Type::Variant,
            ExprKind::Member(recv, name, _) => self
                .member_hit(recv, name)
                .map(|h| h.ty())
                .unwrap_or(Type::Variant),
            ExprKind::Call(callee, _) => self.call_type(callee),
            ExprKind::Index(base, _) => match self.type_of(base) {
                Type::ArrayOf(inner) => *inner,
                Type::Str => Type::Str,
                _ => Type::Variant,
            },
            ExprKind::Cast(_, tref) => self.project.resolve_type(tref, Some(&self.class_key)),
            ExprKind::Is(..) => Type::Bool,
            ExprKind::Await(_) => Type::Variant,
            ExprKind::Lambda(_) => Type::Builtin("Callable".into()),
            ExprKind::Ternary(_, a, b) => join_types(self.type_of(a), self.type_of(b)),
            ExprKind::Unary(op, x) => match op {
                UnOp::Not => Type::Bool,
                UnOp::Neg => self.type_of(x),
                UnOp::BitNot => Type::Int,
            },
            ExprKind::Binary(op, l, r) => binary_type(*op, self.type_of(l), self.type_of(r)),
        }
    }

    fn ident_type(&self, name: &str) -> Type {
        if let Some(l) = self.find_local(name) {
            return l.ty.clone();
        }
        if let Some(hit) = self.lookup_member(&self.class_key, name) {
            return hit.ty();
        }
        if let Some(key) = self.project.autoload_class(name) {
            return Type::Object(key.to_string());
        }
        if self.native.is_singleton(name) {
            return Type::Object(name.to_string());
        }
        if let Some(t) = self.native.global_constant_type(name) {
            return t;
        }
        Type::Variant
    }

    fn call_type(&self, callee: &Expr) -> Type {
        match &callee.kind {
            ExprKind::Member(recv, name, _) => match self.member_hit(recv, name) {
                Some(Hit::Func { owner }) => self
                    .project
                    .class(&owner)
                    .and_then(|ci| ci.funcs.get(name))
                    .and_then(|sig| sig.return_ty.as_ref())
                    .map(|t| self.project.resolve_type(t, Some(&owner)))
                    .unwrap_or(Type::Variant),
                Some(Hit::NativeMethod { ret, .. }) => ret,
                _ => Type::Variant,
            },
            ExprKind::Ident(name) => {
                if self.find_local(name).is_some() {
                    return Type::Variant;
                }
                if let Some(hit) = self.lookup_member(&self.class_key, name) {
                    return match hit {
                        Hit::Func { owner } => self
                            .project
                            .class(&owner)
                            .and_then(|ci| ci.funcs.get(name))
                            .and_then(|sig| sig.return_ty.as_ref())
                            .map(|t| self.project.resolve_type(t, Some(&owner)))
                            .unwrap_or(Type::Variant),
                        Hit::NativeMethod { ret, .. } => ret,
                        _ => Type::Variant,
                    };
                }
                if self.native.builtin(name).is_some() {
                    return Type::Builtin(name.clone());
                }
                if self.native.is_class(name) {
                    return Type::Object(name.clone());
                }
                if let Some(sig) = self.native.utility(name) {
                    return self.native.type_from_api(&sig.return_type);
                }
                if name == "preload" || name == "load" {
                    return Type::Object("Resource".into());
                }
                Type::Variant
            }
            _ => Type::Variant,
        }
    }

    /// Resolve the type segment under the position inside a type
    /// reference (extends clauses, annotations, casts).
    fn type_ref_at(&self, tref: &TypeRef) -> Option<Outcome> {
        for arg in &tref.args {
            if arg.span.contains(self.offset) {
                return self.type_ref_at(arg);
            }
        }
        if !tref.span.contains(self.offset) {
            return None;
        }
        let segs = self.segment_spans(tref);
        let idx = segs.iter().position(|(_, sp)| sp.contains(self.offset))?;
        let seg_name = tref
            .path
            .get(idx)
            .cloned()
            .unwrap_or_else(|| segs[idx].0.clone());
        let joined = tref.path[..=idx].join(".");
        if self.project.class(&joined).is_some() {
            return Some(found(Res::Class { key: joined }));
        }
        if idx > 0 {
            let owner = tref.path[..idx].join(".");
            if let Some(ci) = self.project.class(&owner)
                && let Some(m) = ci.members.get(&seg_name)
                && matches!(m.kind, MemberKind::Enum { .. })
            {
                return Some(found(Res::Member {
                    owner,
                    name: seg_name,
                }));
            }
        }
        if idx == 0 {
            if let Some(hit) = self.lookup_member(&self.class_key, &seg_name) {
                match hit {
                    Hit::EnumType { .. } | Hit::InnerClass { .. } => {
                        return Some(found(hit.to_res(&seg_name)));
                    }
                    _ => {}
                }
            }
            if self.native.is_class(&seg_name)
                || self.native.builtin(&seg_name).is_some()
                || self.native.global_enum(&seg_name)
            {
                return Some(found(Res::NativeClass { name: seg_name }));
            }
        }
        Some(Outcome::Unresolved)
    }

    /// Per-segment name spans of a type reference, scanned from the
    /// source text at the reference's span.
    fn segment_spans(&self, tref: &TypeRef) -> Vec<(String, Span)> {
        let bytes = self.file.text.as_bytes();
        let mut out = Vec::new();
        let mut i = tref.span.start;
        loop {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if i == start {
                break;
            }
            out.push((self.file.text[start..i].to_string(), Span { start, end: i }));
            if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
            } else {
                break;
            }
        }
        out
    }
}

enum StaticBase {
    This,
    Super,
    ClassKey(String),
    EnumTy(Type),
}

fn join_types(a: Type, b: Type) -> Type {
    if a == b {
        return a;
    }
    let numeric = |t: &Type| matches!(t, Type::Int | Type::Float);
    if numeric(&a) && numeric(&b) {
        return Type::Float;
    }
    Type::Variant
}

fn binary_type(op: BinOp, lt: Type, rt: Type) -> Type {
    let numeric = |t: &Type| matches!(t, Type::Int | Type::Float);
    let is_int = |t: &Type| matches!(t, Type::Int);
    let is_str = |t: &Type| matches!(t, Type::Str);
    match op {
        BinOp::Eq
        | BinOp::NotEq
        | BinOp::Lt
        | BinOp::LtEq
        | BinOp::Gt
        | BinOp::GtEq
        | BinOp::And
        | BinOp::Or
        | BinOp::In => Type::Bool,
        BinOp::Add if is_str(&lt) && is_str(&rt) => Type::Str,
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod | BinOp::Pow
            if numeric(&lt) && numeric(&rt) =>
        {
            if is_int(&lt) && is_int(&rt) {
                Type::Int
            } else {
                Type::Float
            }
        }
        BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr
            if is_int(&lt) && is_int(&rt) =>
        {
            Type::Int
        }
        _ => Type::Variant,
    }
}

/// The type of a JSON value from the ClassDB dump (native constants).
fn json_type(v: &serde_json::Value) -> Type {
    match v {
        serde_json::Value::Number(n) if n.is_i64() || n.is_u64() => Type::Int,
        serde_json::Value::Number(_) => Type::Float,
        serde_json::Value::String(_) => Type::Str,
        serde_json::Value::Bool(_) => Type::Bool,
        _ => Type::Variant,
    }
}

// ---------------------------------------------------------------------------
// Definition targets
// ---------------------------------------------------------------------------

fn definition_of(project: &Project, queried: &Path, res: &Res) -> Vec<Definition> {
    match res {
        Res::Local(l) => vec![Definition {
            path: queried.to_path_buf(),
            range: l.name_span,
        }],
        Res::Member { owner, name } => match project.class(owner) {
            Some(ci) => match ci.members.get(name) {
                Some(m) => vec![Definition {
                    path: ci.path.clone(),
                    range: m.name_span,
                }],
                None => Vec::new(),
            },
            None => Vec::new(),
        },
        Res::EnumVariant {
            owner,
            enum_name,
            variant,
        } => {
            let Some((_, decl)) = class_decl_of(project, owner) else {
                return Vec::new();
            };
            let Some(Member::Enum { variants, .. }) = decl
                .members
                .iter()
                .find(|m| matches!(m, Member::Enum { name: Some(n), .. } if n == enum_name))
            else {
                return Vec::new();
            };
            let Some(ci) = project.class(owner) else {
                return Vec::new();
            };
            variants
                .iter()
                .find(|(vn, _, _)| vn == variant)
                .map(|(_, span, _)| Definition {
                    path: ci.path.clone(),
                    range: *span,
                })
                .into_iter()
                .collect()
        }
        Res::Class { key } => {
            let Some(ci) = project.class(key) else {
                return Vec::new();
            };
            if let Some((parent, leaf)) = key.rsplit_once('.') {
                // Inner class: the name in the parent's member list.
                if let Some(pci) = project.class(parent)
                    && let Some(m) = pci.members.get(leaf)
                {
                    return vec![Definition {
                        path: pci.path.clone(),
                        range: m.name_span,
                    }];
                }
                return Vec::new();
            }
            let Some((_, decl)) = class_decl_of(project, key) else {
                return Vec::new();
            };
            let range = decl
                .class_name
                .as_ref()
                .map(|(_, span)| *span)
                .unwrap_or(Span { start: 0, end: 0 });
            vec![Definition {
                path: ci.path.clone(),
                range,
            }]
        }
        Res::Autoload { key } => match project.class(key) {
            Some(ci) => vec![Definition {
                path: ci.path.clone(),
                range: Span { start: 0, end: 0 },
            }],
            None => Vec::new(),
        },
        Res::NativeMember { .. }
        | Res::NativeClass { .. }
        | Res::GlobalConst { .. }
        | Res::Utility { .. } => Vec::new(),
    }
}

/// The AST declaration for a registry key, with its file.
fn class_decl_of<'p>(project: &'p Project, key: &str) -> Option<(&'p FileUnit, &'p ClassDecl)> {
    let ci = project.class(key)?;
    let file = project.file(&ci.path)?;
    let decl = find_class_decl(&file.ast, key, &file.class_name)?;
    Some((file, decl))
}

fn find_class_decl<'a>(ast: &'a ClassDecl, key: &str, root_key: &str) -> Option<&'a ClassDecl> {
    if key == root_key {
        return Some(ast);
    }
    let rest = key.strip_prefix(root_key)?.strip_prefix('.')?;
    let mut cur = ast;
    for part in rest.split('.') {
        let mut next = None;
        for m in &cur.members {
            if let Member::InnerClass { name, decl, .. } = m
                && name == part
            {
                next = Some(decl.as_ref());
                break;
            }
        }
        cur = next?;
    }
    Some(cur)
}

fn member_ast<'a>(decl: &'a ClassDecl, name: &str) -> Option<&'a Member> {
    decl.members.iter().find(|m| member_name(m) == Some(name))
}

fn member_name(m: &Member) -> Option<&str> {
    match m {
        Member::Signal { name, .. }
        | Member::Const { name, .. }
        | Member::Var { name, .. }
        | Member::InnerClass { name, .. } => Some(name),
        Member::Enum { name, .. } => name.as_deref(),
        Member::Func(f) => Some(&f.name),
    }
}

fn member_name_span(m: &Member) -> Span {
    match m {
        Member::Signal { name_span, .. }
        | Member::Const { name_span, .. }
        | Member::Var { name_span, .. }
        | Member::InnerClass { name_span, .. }
        | Member::Enum { name_span, .. } => *name_span,
        Member::Func(f) => f.name_span,
    }
}

fn line_of(file: &FileUnit, offset: usize) -> u32 {
    file.line_index.position(offset).0
}

// ---------------------------------------------------------------------------
// Hover rendering (the engine's shapes, probed)
// ---------------------------------------------------------------------------

fn render_hover(project: &Project, root: &Path, queried: &Path, res: &Res) -> String {
    match res {
        Res::Local(l) => {
            let kw = if l.is_const { "const" } else { "var" };
            let mut d = format!("{kw} {}", l.name);
            if let Some(t) = &l.type_text {
                d += &format!(": {t}");
            }
            script_doc(project, root, d, None, Some(queried))
        }
        Res::Member { owner, name } => render_member_hover(project, root, owner, name),
        Res::EnumVariant {
            owner,
            enum_name,
            variant,
        } => {
            let Some((file, decl)) = class_decl_of(project, owner) else {
                return String::new();
            };
            let vals = enum_values(project, decl, owner, Some(enum_name));
            let v = vals
                .iter()
                .find(|(n, _)| n == variant)
                .map(|(_, i)| *i)
                .unwrap_or(0);
            let doc = member_ast(decl, enum_name).and_then(|m| {
                if let Member::Enum { variants, .. } = m {
                    variants
                        .iter()
                        .find(|(vn, _, _)| vn == variant)
                        .and_then(|(_, span, _)| doc_above(file, line_of(file, span.start)))
                } else {
                    None
                }
            });
            let ci = project.class(owner);
            script_doc(
                project,
                root,
                format!("{variant} = {v}"),
                doc,
                ci.map(|c| c.path.as_path()),
            )
        }
        Res::Class { key } | Res::Autoload { key } => render_class_hover(project, root, key),
        Res::NativeMember {
            declarer,
            name,
            kind,
        } => {
            let db = project.native();
            let decl = match kind {
                NativeKind::Property => {
                    let ty = if let Some(b) = db.builtin(declarer) {
                        b.members
                            .get(name)
                            .map(|t| db.type_from_api(t))
                            .unwrap_or(Type::Variant)
                    } else {
                        db.enum_property_type(declarer, name).unwrap_or_else(|| {
                            db.find_property(declarer, name)
                                .map(|(t, _)| db.type_from_api(&t))
                                .unwrap_or(Type::Variant)
                        })
                    };
                    format!("var {declarer}.{name}: {}", ty.display())
                }
                NativeKind::Method => {
                    let sig = if let Some(b) = db.builtin(declarer) {
                        b.methods.get(name)
                    } else {
                        db.find_method_decl(declarer, name).map(|(s, _)| s)
                    };
                    match sig {
                        Some(sig) => format!(
                            "func {declarer}.{name}({}) -> {}",
                            native_params(sig),
                            db.type_from_api(&sig.return_type).display()
                        ),
                        None => format!("func {declarer}.{name}()"),
                    }
                }
                NativeKind::Signal => {
                    // The engine renders native signal hovers in
                    // func form, with the signal's arguments.
                    let params = db
                        .find_signal_args(declarer, name)
                        .map(|args| {
                            args.iter()
                                .map(|a| format!("{}: {}", a.name, a.type_name))
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();
                    format!("func {declarer}.{name}({params}) -> void")
                }
                NativeKind::Constant => {
                    let v = if let Some(b) = db.builtin(declarer) {
                        b.constants.get(name)
                    } else {
                        db.class(declarer).and_then(|nc| nc.constants.get(name))
                    };
                    match v.and_then(json_to_value) {
                        Some(val) => {
                            format!("const {declarer}.{name} = {}", render_value(&val, false))
                        }
                        None => format!("const {declarer}.{name}"),
                    }
                }
                NativeKind::EnumType => format!("enum {declarer}.{name}"),
            };
            let doc: Option<&str> = match kind {
                NativeKind::Method => {
                    let sig = if let Some(b) = db.builtin(declarer) {
                        b.methods.get(name)
                    } else {
                        db.find_method_decl(declarer, name).map(|(s, _)| s)
                    };
                    sig.and_then(|s| s.doc.as_deref())
                }
                NativeKind::Property => {
                    if let Some(b) = db.builtin(declarer) {
                        b.property_docs.get(name).map(String::as_str)
                    } else {
                        db.find_property_doc(declarer, name)
                    }
                }
                NativeKind::Constant => {
                    if let Some(b) = db.builtin(declarer) {
                        b.constant_docs.get(name).map(String::as_str)
                    } else {
                        db.find_constant_doc(declarer, name)
                    }
                }
                NativeKind::Signal => db.find_signal_doc(declarer, name),
                NativeKind::EnumType => None,
            };
            hover_text(decl, doc)
        }
        Res::NativeClass { name } => {
            let db = project.native();
            let mut d = format!("<Native> class {name}");
            let mut raw_doc = String::new();
            let mut brief = "";
            let mut description = "";
            if let Some(nc) = db.class(name) {
                if let Some(inh) = &nc.inherits {
                    d += &format!(" extends {inh}");
                }
                brief = &nc.brief;
                description = &nc.description;
            } else if let Some(b) = db.builtin(name) {
                brief = &b.brief;
                description = &b.description;
            }
            if !brief.is_empty() {
                raw_doc.push_str(brief);
            }
            if !description.is_empty() {
                if !raw_doc.is_empty() {
                    raw_doc.push_str("\n\n");
                }
                raw_doc.push_str(description);
            }
            if raw_doc.is_empty() {
                format!("\t{d}\n\n")
            } else {
                hover_text(d, Some(&raw_doc))
            }
        }
        Res::GlobalConst { name } => {
            let decl = match name.as_str() {
                "PI" => format!("const @GDScript.PI = {}", godot_float(std::f64::consts::PI)),
                "TAU" => format!(
                    "const @GDScript.TAU = {}",
                    godot_float(std::f64::consts::TAU)
                ),
                "INF" => "const @GDScript.INF = inf".to_string(),
                "NAN" => "const @GDScript.NAN = nan".to_string(),
                _ => match project.native().global_constant_value(name) {
                    Some(v) => {
                        let rendered = if let Ok(i) = v.parse::<i64>() {
                            i.to_string()
                        } else if let Ok(f) = v.parse::<f64>() {
                            godot_float(f)
                        } else {
                            v.clone()
                        };
                        format!("const @GlobalScope.{name} = {rendered}")
                    }
                    None => format!("const @GlobalScope.{name}"),
                },
            };
            let doc = project.native().global_constant_doc(name);
            hover_text(decl, doc)
        }
        Res::Utility { name } => {
            let sig = project.native().utility(name);
            let decl = match sig {
                Some(sig) => format!(
                    "func @GlobalScope.{name}({}) -> {}",
                    native_params(sig),
                    project.native().type_from_api(&sig.return_type).display()
                ),
                None => format!("func @GlobalScope.{name}()"),
            };
            hover_text(decl, sig.and_then(|s| s.doc.as_deref()))
        }
    }
}

fn render_member_hover(project: &Project, root: &Path, owner: &str, name: &str) -> String {
    let Some((file, decl)) = class_decl_of(project, owner) else {
        return String::new();
    };
    let Some(m) = member_ast(decl, name) else {
        // Anonymous-enum variants are registered as constants but
        // live inside the enum declaration in the AST.
        if let Some(Member::Enum { variants, .. }) = decl
            .members
            .iter()
            .find(|m| matches!(m, Member::Enum { name: None, variants, .. } if variants.iter().any(|(vn, _, _)| vn == name)))
        {
            let vals = enum_values(project, decl, owner, None);
            let v = vals
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, i)| *i)
                .unwrap_or(0);
            let vspan = variants
                .iter()
                .find(|(vn, _, _)| vn == name)
                .map(|(_, span, _)| *span);
            let doc = vspan.and_then(|sp| doc_above(file, line_of(file, sp.start)));
            let ci_path = project.class(owner).map(|c| c.path.clone());
            return script_doc(
                project,
                root,
                format!("{name} = {v}"),
                doc,
                ci_path.as_deref(),
            );
        }
        return String::new();
    };
    let ci_path = project.class(owner).map(|c| c.path.clone());
    let doc_line = line_of(file, member_name_span(m).start);
    match m {
        Member::Func(f) => {
            let params: Vec<String> = f
                .params
                .iter()
                .map(|p| param_text(project, file, owner, p))
                .collect();
            let mut d = format!("func {}({})", f.name, params.join(", "));
            if let Some(t) = &f.return_ty {
                d += &format!(" -> {}", tref_text(t));
            }
            script_doc(
                project,
                root,
                d,
                doc_above(file, line_of(file, f.span.start)),
                ci_path.as_deref(),
            )
        }
        Member::Var { ty, init, .. } => {
            let mut d = format!("var {name}");
            if let Some(t) = ty {
                d += &format!(": {}", tref_text(t));
            }
            if let Some(e) = init
                && let Some(v) = eval_const(project, e, owner)
            {
                d += &format!(" = {}", render_value(&v, false));
            }
            script_doc(
                project,
                root,
                d,
                doc_above(file, doc_line),
                ci_path.as_deref(),
            )
        }
        Member::Const { ty, value, .. } => {
            let mut d = format!("const {name}");
            if let Some(t) = ty {
                d += &format!(": {}", tref_text(t));
            }
            match eval_const(project, value, owner) {
                Some(v) => d += &format!(" = {}", render_value(&v, false)),
                None => {
                    let src = file.text[value.span.start..value.span.end].trim();
                    d += &format!(" = {src}");
                }
            }
            script_doc(
                project,
                root,
                d,
                doc_above(file, doc_line),
                ci_path.as_deref(),
            )
        }
        Member::Signal { params, .. } => {
            let names: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
            let d = format!("signal {name}({})", names.join(", "));
            script_doc(
                project,
                root,
                d,
                doc_above(file, doc_line),
                ci_path.as_deref(),
            )
        }
        Member::Enum { variants, .. } => {
            let vals = enum_values(project, decl, owner, Some(name));
            let parts: Vec<String> = variants
                .iter()
                .map(|(vn, _, _)| {
                    let v = vals
                        .iter()
                        .find(|(n, _)| n == vn)
                        .map(|(_, i)| *i)
                        .unwrap_or(0);
                    format!("{vn} = {v}")
                })
                .collect();
            let d = format!("enum {name}{{{}}}", parts.join(", "));
            script_doc(
                project,
                root,
                d,
                doc_above(file, doc_line),
                ci_path.as_deref(),
            )
        }
        Member::InnerClass { .. } => {
            let d = format!("class {name}");
            script_doc(
                project,
                root,
                d,
                doc_above(file, doc_line),
                ci_path.as_deref(),
            )
        }
    }
}

fn render_class_hover(project: &Project, root: &Path, key: &str) -> String {
    let Some(ci) = project.class(key) else {
        return String::new();
    };
    let Some((file, decl)) = class_decl_of(project, key) else {
        return String::new();
    };
    if let Some((parent, leaf)) = key.rsplit_once('.') {
        let doc = class_decl_of(project, parent)
            .and_then(|(pfile, pdecl)| {
                member_ast(pdecl, leaf)
                    .map(|m| doc_above(pfile, line_of(pfile, member_name_span(m).start)))
            })
            .flatten();
        return script_doc(project, root, format!("class {leaf}"), doc, Some(&ci.path));
    }
    let display = match &decl.class_name {
        Some((n, _)) => n.clone(),
        None => file
            .path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| file.class_name.clone()),
    };
    script_doc(
        project,
        root,
        format!("class {display}"),
        class_doc(file, decl),
        Some(&ci.path),
    )
}

/// Compose a script-symbol hover document: tab-indented declaration,
/// optional documentation, and the "Defined in" link.
fn script_doc(
    _project: &Project,
    root: &Path,
    decl: String,
    doc: Option<String>,
    path: Option<&Path>,
) -> String {
    let mut s = format!("\t{decl}\n\n");
    if let Some(d) = doc {
        s += &format!("{d}\n\n");
    }
    if let Some(p) = path {
        let rel = p.strip_prefix(root).unwrap_or(p);
        s += &format!(
            "Defined in [res://{}](file://{})",
            rel.display(),
            p.display()
        );
    }
    s
}

fn param_text(project: &Project, file: &FileUnit, owner: &str, p: &Param) -> String {
    let mut s = p.name.clone();
    if let Some(t) = &p.ty {
        s += &format!(": {}", tref_text(t));
    }
    if let Some(d) = &p.default {
        match eval_const(project, d, owner) {
            Some(v) => s += &format!(" = {}", render_value(&v, false)),
            None => {
                let src = file.text[d.span.start..d.span.end].trim();
                s += &format!(" = {src}");
            }
        }
    }
    s
}

/// Parameters of a native signature. A vararg signature renders as
/// `(...)` — the engine collapses the dump's placeholder argument.
fn native_params(sig: &crate::native::Sig) -> String {
    if sig.vararg {
        return "...".to_string();
    }
    sig.args
        .iter()
        .map(|p| match &p.default_value {
            Some(d) => format!("{}: {} = {}", p.name, p.type_name, d),
            None => format!("{}: {}", p.name, p.type_name),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

// ---------------------------------------------------------------------------
// Documentation comments
// ---------------------------------------------------------------------------

/// Hover body for a native declaration: the engine composes
/// `"\t{decl}\n\n{prose}\n\n"` when the symbol carries class-
/// reference prose, and `"\t{decl}\n\n"` when it does not.
fn hover_text(decl: String, doc: Option<&str>) -> String {
    match doc {
        Some(raw) if !raw.is_empty() => {
            let prose = render_doc(raw);
            if prose.is_empty() {
                format!("\t{decl}\n\n")
            } else {
                format!("\t{decl}\n\n{prose}\n\n")
            }
        }
        _ => format!("\t{decl}\n\n"),
    }
}

/// Render class-reference prose (Godot BBCode, as stored in the v2
/// native data) into the markdown shape the engine's own hover
/// produces. The rules were fitted against captured engine hovers
/// (BUILD-LOG, cure section): in the class-reference data every
/// prose paragraph is a single source line, and the engine emits
/// the paragraphs joined with single newlines; `[codeblock]` and
/// `[codeblocks]` (gdscript tab only) become gdscript fences with
/// their lines joined with single newlines; reference tags become
/// backticked names; `[b]` / `[i]` become `**` / `*`;
/// `[url=U]t[/url]` becomes `[t](U)` with `$DOCS_URL` expanded to
/// the 4.7 documentation base.
fn render_doc(raw: &str) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let mut text: Vec<&str> = Vec::new();
    let lines: Vec<&str> = raw.lines().collect();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        if line == "[codeblock]" || line == "[codeblocks]" {
            flush_doc_text(&mut text, &mut blocks);
            let close = if line == "[codeblock]" {
                "[/codeblock]"
            } else {
                "[/codeblocks]"
            };
            let mut inner: Vec<&str> = Vec::new();
            i += 1;
            while i < lines.len() && lines[i] != close {
                inner.push(lines[i]);
                i += 1;
            }
            i += 1; // the closing tag line
            if close == "[/codeblock]" {
                blocks.push(render_fence(&inner));
            } else if let Some(fence) = render_codeblocks(&inner) {
                blocks.push(fence);
            }
        } else {
            text.push(line);
            i += 1;
        }
    }
    flush_doc_text(&mut text, &mut blocks);
    blocks.join("\n")
}

/// Each text line is one paragraph in the class-reference data:
/// convert it inline and push it as its own block; blank lines
/// carry no block.
fn flush_doc_text(text: &mut Vec<&str>, blocks: &mut Vec<String>) {
    for line in text.drain(..) {
        if line.trim().is_empty() {
            continue;
        }
        let converted = convert_inline(line.trim());
        if !converted.is_empty() {
            blocks.push(converted);
        }
    }
}

/// A gdscript fence: the lines joined with single newlines.
fn render_fence(lines: &[&str]) -> String {
    format!("```gdscript\n{}\n```", lines.join("\n"))
}

/// `[codeblocks]` rendering: only the gdscript tab, its lines
/// joined with single newlines inside the fence.
fn render_codeblocks(lines: &[&str]) -> Option<String> {
    let start = lines.iter().position(|l| *l == "[gdscript]")? + 1;
    let mut inner: Vec<&str> = Vec::new();
    let mut i = start;
    while i < lines.len() && lines[i] != "[/gdscript]" {
        inner.push(lines[i]);
        i += 1;
    }
    Some(format!("```gdscript\n{}\n```", inner.join("\n")))
}

/// Inline BBCode -> markdown, fitted against captured engine
/// hovers. `[code]` spans stay literal; reference tags with an
/// argument (`[param x]`, `[method x]`, ...) and bare reference
/// tags (`[Vector2]`, `[RID]`, ...) become backticked names;
/// `[lb]` / `[rb]` are the literal-bracket escapes.
fn convert_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let tag = &after[..close];
        let tail = &after[close + 1..];
        match tag {
            "code" => match tail.find("[/code]") {
                Some(end) => {
                    out.push('`');
                    out.push_str(&tail[..end]);
                    out.push('`');
                    rest = &tail[end + "[/code]".len()..];
                }
                None => {
                    out.push_str("[code]");
                    rest = tail;
                }
            },
            "/code" => rest = tail,
            "b" | "/b" => {
                out.push_str("**");
                rest = tail;
            }
            "i" | "/i" => {
                out.push('*');
                rest = tail;
            }
            "lb" => {
                out.push('[');
                rest = tail;
            }
            "rb" => {
                out.push(']');
                rest = tail;
            }
            "kbd" => {
                out.push('`');
                rest = tail;
            }
            "/kbd" => {
                out.push('`');
                rest = tail;
            }
            "br" => {
                out.push('\n');
                rest = tail;
            }
            _ if tag.starts_with("url=") => {
                let raw_url = &tag["url=".len()..];
                let url = raw_url
                    .strip_prefix("$DOCS_URL")
                    .map(|rest| format!("https://docs.godotengine.org/en/4.7{rest}"))
                    .unwrap_or_else(|| raw_url.to_string());
                match tail.find("[/url]") {
                    Some(end) => {
                        out.push('[');
                        out.push_str(&tail[..end]);
                        out.push_str("](");
                        out.push_str(&url);
                        out.push(')');
                        rest = &tail[end + "[/url]".len()..];
                    }
                    None => rest = tail,
                }
            }
            "url" => match tail.find("[/url]") {
                Some(end) => {
                    out.push_str(&tail[..end]);
                    rest = &tail[end + "[/url]".len()..];
                }
                None => rest = tail,
            },
            "/url" => rest = tail,
            _ => {
                if let Some((_, arg)) = tag.split_once(' ') {
                    // A reference tag with an argument: backtick the
                    // argument exactly as written.
                    if matches!(
                        tag.split(' ').next().unwrap_or(""),
                        "param"
                            | "method"
                            | "member"
                            | "constant"
                            | "signal"
                            | "enum"
                            | "annotation"
                            | "theme_item"
                    ) {
                        out.push('`');
                        out.push_str(arg.trim());
                        out.push('`');
                    } else {
                        out.push('[');
                        out.push_str(tag);
                        out.push(']');
                    }
                    rest = tail;
                } else if is_bare_ref(tag) {
                    out.push('`');
                    out.push_str(tag);
                    out.push('`');
                    rest = tail;
                } else {
                    out.push('[');
                    out.push_str(tag);
                    out.push(']');
                    rest = tail;
                }
            }
        }
    }
    out.push_str(rest);
    out
}

/// A bare `[Name]` tag is a class-reference link when the content
/// is an identifier path (letters, digits, `_`, `.`, `@`, `/`).
fn is_bare_ref(tag: &str) -> bool {
    let mut chars = tag.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '@' => {}
        _ => return false,
    }
    tag.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | '/'))
}
/// One `##` line's text: the marker and one leading space stripped.
fn doc_line_text(line: &str) -> String {
    let t = line.trim_start();
    let rest = t.strip_prefix("##").unwrap_or(t);
    rest.strip_prefix(' ')
        .unwrap_or(rest)
        .trim_end()
        .to_string()
}

/// Join doc lines into paragraphs: lines within a paragraph join
/// with a space; a blank doc line is a paragraph break.
fn doc_paragraphs(block: &[String]) -> Option<String> {
    let mut paras: Vec<String> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for line in block {
        if line.is_empty() {
            if !cur.is_empty() {
                paras.push(cur.join(" "));
                cur.clear();
            }
        } else {
            cur.push(line);
        }
    }
    if !cur.is_empty() {
        paras.push(cur.join(" "));
    }
    let joined = paras.join("\n\n");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

/// The documentation comment for a declaration on 0-based line
/// `decl_line`: the contiguous `##` block directly above it
/// (annotation lines may intervene).
fn doc_above(file: &FileUnit, decl_line: u32) -> Option<String> {
    let lines: Vec<&str> = file.text.lines().collect();
    let mut i = decl_line as i64 - 1;
    while i >= 0 && lines[i as usize].trim_start().starts_with('@') {
        i -= 1;
    }
    let mut block: Vec<String> = Vec::new();
    while i >= 0 && lines[i as usize].trim_start().starts_with("##") {
        block.push(doc_line_text(lines[i as usize]));
        i -= 1;
    }
    block.reverse();
    doc_paragraphs(&block)
}

/// The class documentation: a `##` block above the `class_name`
/// line, or the header block after the `class_name`/`extends` lines
/// when it stands clear of the first member (a block flush against
/// a member documents the member, not the class).
fn class_doc(file: &FileUnit, decl: &ClassDecl) -> Option<String> {
    if let Some((_, span)) = &decl.class_name
        && let Some(d) = doc_above(file, line_of(file, span.start))
    {
        return Some(d);
    }
    let lines: Vec<&str> = file.text.lines().collect();
    let first_member_line = decl
        .members
        .iter()
        .map(|m| line_of(file, member_name_span(m).start))
        .min();
    let mut i = 0usize;
    while i < lines.len() {
        let t = lines[i].trim();
        if t.is_empty()
            || t.starts_with("class_name")
            || t.starts_with("extends")
            || t.starts_with('@')
        {
            i += 1;
            continue;
        }
        if t.starts_with("##") {
            let mut block = Vec::new();
            let mut j = i;
            while j < lines.len() && lines[j].trim_start().starts_with("##") {
                block.push(doc_line_text(lines[j]));
                j += 1;
            }
            // The block documents the class only when a non-doc line
            // (blank, in practice) separates it from the first member.
            let clear = match first_member_line {
                Some(m) => (j as u32) < m,
                None => true,
            };
            return if clear { doc_paragraphs(&block) } else { None };
        }
        return None;
    }
    None
}

// ---------------------------------------------------------------------------
// Constant evaluation — hover renders evaluated values in the
// engine's Variant text form (probed: dictionaries sorted and
// compact, colors as tuple strings, integral floats with `.0`).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Color([f64; 4]),
    Vec(Vec<f64>),
    Array(Vec<Value>),
    Dict(Vec<(Value, Value)>),
    Null,
}

fn script_chain_of(project: &Project, key: &str) -> Vec<String> {
    let mut chain = Vec::new();
    let mut cur = Some(key.to_string());
    let mut seen = std::collections::HashSet::new();
    while let Some(k) = cur {
        if !seen.insert(k.clone()) || chain.len() > 64 {
            break;
        }
        chain.push(k.clone());
        cur = project.class(&k).and_then(|ci| project.script_base_key(ci));
    }
    chain
}

/// The value expression of a `const` member visible from `key`,
/// with the class that declares it.
fn class_const_expr<'p>(project: &'p Project, key: &str, name: &str) -> Option<(String, &'p Expr)> {
    for ck in script_chain_of(project, key) {
        let (_, decl) = class_decl_of(project, &ck)?;
        if let Some(Member::Const { value, .. }) = member_ast(decl, name) {
            return Some((ck, value));
        }
    }
    None
}

/// The computed values of an enum's variants, in declaration order
/// (implicit numbering from the last explicit value).
fn enum_values(
    project: &Project,
    decl: &ClassDecl,
    owner: &str,
    enum_name: Option<&str>,
) -> Vec<(String, i64)> {
    let Some(Member::Enum { variants, .. }) = decl
        .members
        .iter()
        .find(|m| matches!(m, Member::Enum { name, .. } if name.as_deref() == enum_name))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut vars: HashMap<String, Value> = HashMap::new();
    let mut cur: i64 = 0;
    for (vn, _, vexpr) in variants {
        if let Some(e) = vexpr
            && let Some(Value::Int(v)) = eval_expr(project, e, owner, &vars, 0)
        {
            cur = v;
        }
        out.push((vn.clone(), cur));
        vars.insert(vn.clone(), Value::Int(cur));
        cur += 1;
    }
    out
}

/// A variant's value in the enum `enum_name` (or the anonymous enum
/// when `None`) visible from class `key`'s chain.
fn enum_variant_in_chain(
    project: &Project,
    key: &str,
    enum_name: Option<&str>,
    variant: &str,
) -> Option<i64> {
    for ck in script_chain_of(project, key) {
        let (_, decl) = class_decl_of(project, &ck)?;
        let vals = enum_values(project, decl, &ck, enum_name);
        if let Some((_, v)) = vals.iter().find(|(n, _)| n == variant) {
            return Some(*v);
        }
    }
    None
}

fn eval_const(project: &Project, e: &Expr, class_key: &str) -> Option<Value> {
    eval_expr(project, e, class_key, &HashMap::new(), 0)
}

fn eval_expr(
    project: &Project,
    e: &Expr,
    class_key: &str,
    vars: &HashMap<String, Value>,
    depth: u32,
) -> Option<Value> {
    if depth > 32 {
        return None;
    }
    match &e.kind {
        ExprKind::Int(v) => Some(Value::Int(*v)),
        ExprKind::Float(v) => Some(Value::Float(*v)),
        ExprKind::Str(s) | ExprKind::StringName(s) => Some(Value::Str(s.clone())),
        ExprKind::Bool(b) => Some(Value::Bool(*b)),
        ExprKind::Null => Some(Value::Null),
        ExprKind::Array(items) => items
            .iter()
            .map(|i| eval_expr(project, i, class_key, vars, depth + 1))
            .collect::<Option<Vec<_>>>()
            .map(Value::Array),
        ExprKind::Dict(entries) => {
            let mut out = Vec::new();
            for (k, v) in entries {
                out.push((
                    eval_expr(project, k, class_key, vars, depth + 1)?,
                    eval_expr(project, v, class_key, vars, depth + 1)?,
                ));
            }
            Some(Value::Dict(out))
        }
        ExprKind::Unary(UnOp::Neg, x) => match eval_expr(project, x, class_key, vars, depth + 1)? {
            Value::Int(v) => Some(Value::Int(-v)),
            Value::Float(v) => Some(Value::Float(-v)),
            _ => None,
        },
        ExprKind::Unary(UnOp::Not, x) => match eval_expr(project, x, class_key, vars, depth + 1)? {
            Value::Bool(b) => Some(Value::Bool(!b)),
            _ => None,
        },
        ExprKind::Unary(UnOp::BitNot, x) => {
            match eval_expr(project, x, class_key, vars, depth + 1)? {
                Value::Int(v) => Some(Value::Int(!v)),
                _ => None,
            }
        }
        ExprKind::Binary(op, l, r) => {
            let lv = eval_expr(project, l, class_key, vars, depth + 1)?;
            let rv = eval_expr(project, r, class_key, vars, depth + 1)?;
            eval_binary(*op, lv, rv)
        }
        ExprKind::Ident(name) => {
            if let Some(v) = vars.get(name) {
                return Some(v.clone());
            }
            if let Some((owner, value)) = class_const_expr(project, class_key, name) {
                return eval_expr(project, value, &owner, &HashMap::new(), depth + 1);
            }
            if let Some(v) = enum_variant_in_chain(project, class_key, None, name) {
                return Some(Value::Int(v));
            }
            match name.as_str() {
                "PI" => Some(Value::Float(std::f64::consts::PI)),
                "TAU" => Some(Value::Float(std::f64::consts::TAU)),
                "INF" => Some(Value::Float(f64::INFINITY)),
                "NAN" => Some(Value::Float(f64::NAN)),
                _ => None,
            }
        }
        ExprKind::Member(recv, name, _) => eval_member(project, recv, name, class_key, vars, depth),
        ExprKind::Call(callee, args) => {
            let ExprKind::Ident(fname) = &callee.kind else {
                return None;
            };
            let num = |a: &Expr| match eval_expr(project, a, class_key, vars, depth + 1)? {
                Value::Int(i) => Some(i as f64),
                Value::Float(f) => Some(f),
                _ => None,
            };
            match fname.as_str() {
                "Color" => {
                    let ns: Option<Vec<f64>> = args.iter().map(&num).collect();
                    match ns?.as_slice() {
                        [r, g, b] => Some(Value::Color([*r, *g, *b, 1.0])),
                        [r, g, b, a] => Some(Value::Color([*r, *g, *b, *a])),
                        _ => None,
                    }
                }
                "Vector2" => {
                    let ns: Option<Vec<f64>> = args.iter().map(&num).collect();
                    match ns?.as_slice() {
                        [v] => Some(Value::Vec(vec![*v, *v])),
                        [x, y] => Some(Value::Vec(vec![*x, *y])),
                        _ => None,
                    }
                }
                "Vector3" => {
                    let ns: Option<Vec<f64>> = args.iter().map(&num).collect();
                    match ns?.as_slice() {
                        [v] => Some(Value::Vec(vec![*v, *v, *v])),
                        [x, y, z] => Some(Value::Vec(vec![*x, *y, *z])),
                        _ => None,
                    }
                }
                "Vector4" => {
                    let ns: Option<Vec<f64>> = args.iter().map(&num).collect();
                    match ns?.as_slice() {
                        [x, y, z, w] => Some(Value::Vec(vec![*x, *y, *z, *w])),
                        _ => None,
                    }
                }
                "int" if args.len() == 1 => {
                    match eval_expr(project, &args[0], class_key, vars, depth + 1)? {
                        Value::Int(i) => Some(Value::Int(i)),
                        Value::Float(f) => Some(Value::Int(f as i64)),
                        Value::Bool(b) => Some(Value::Int(b as i64)),
                        _ => None,
                    }
                }
                "float" if args.len() == 1 => num(&args[0]).map(Value::Float),
                _ => None,
            }
        }
        ExprKind::Index(base, idx) => {
            let bv = eval_expr(project, base, class_key, vars, depth + 1)?;
            let iv = eval_expr(project, idx, class_key, vars, depth + 1)?;
            match (bv, iv) {
                (Value::Array(items), Value::Int(i)) => {
                    usize::try_from(i).ok().and_then(|u| items.get(u)).cloned()
                }
                (Value::Dict(entries), key) => {
                    entries.into_iter().find(|(k, _)| *k == key).map(|(_, v)| v)
                }
                _ => None,
            }
        }
        ExprKind::Ternary(c, a, b) => match eval_expr(project, c, class_key, vars, depth + 1)? {
            Value::Bool(true) => eval_expr(project, a, class_key, vars, depth + 1),
            Value::Bool(false) => eval_expr(project, b, class_key, vars, depth + 1),
            _ => None,
        },
        ExprKind::Cast(x, _) => eval_expr(project, x, class_key, vars, depth + 1),
        _ => None,
    }
}

fn eval_member(
    project: &Project,
    recv: &Expr,
    name: &str,
    class_key: &str,
    vars: &HashMap<String, Value>,
    depth: u32,
) -> Option<Value> {
    match &recv.kind {
        ExprKind::Self_ => {
            if let Some((owner, value)) = class_const_expr(project, class_key, name) {
                return eval_expr(project, value, &owner, &HashMap::new(), depth + 1);
            }
            enum_variant_in_chain(project, class_key, None, name).map(Value::Int)
        }
        ExprKind::Ident(cname) => {
            if project.class(cname).is_some() {
                if let Some((owner, value)) = class_const_expr(project, cname, name) {
                    return eval_expr(project, value, &owner, &HashMap::new(), depth + 1);
                }
                return None;
            }
            if let Some(v) = enum_variant_in_chain(project, class_key, Some(cname), name) {
                return Some(Value::Int(v));
            }
            if let Some(b) = project.native().builtin(cname) {
                return b.constants.get(name).and_then(json_to_value);
            }
            let _ = vars;
            None
        }
        ExprKind::Member(r2, n2, _) => {
            if let ExprKind::Ident(cname) = &r2.kind
                && project.class(cname).is_some()
            {
                if let Some(v) = enum_variant_in_chain(project, cname, Some(n2), name) {
                    return Some(Value::Int(v));
                }
                let inner_key = format!("{cname}.{n2}");
                if let Some((owner, value)) = class_const_expr(project, &inner_key, name) {
                    return eval_expr(project, value, &owner, &HashMap::new(), depth + 1);
                }
            }
            None
        }
        _ => None,
    }
}

fn eval_binary(op: BinOp, lv: Value, rv: Value) -> Option<Value> {
    match (op, &lv, &rv) {
        (BinOp::Add, Value::Str(a), Value::Str(b)) => Some(Value::Str(format!("{a}{b}"))),
        (BinOp::Add, Value::Array(a), Value::Array(b)) => {
            let mut out = a.clone();
            out.extend(b.iter().cloned());
            Some(Value::Array(out))
        }
        (BinOp::Add, Value::Int(a), Value::Int(b)) => Some(Value::Int(a + b)),
        (BinOp::Sub, Value::Int(a), Value::Int(b)) => Some(Value::Int(a - b)),
        (BinOp::Mul, Value::Int(a), Value::Int(b)) => Some(Value::Int(a * b)),
        (BinOp::Div, Value::Int(a), Value::Int(b)) if *b != 0 => Some(Value::Int(a / b)),
        (BinOp::Mod, Value::Int(a), Value::Int(b)) if *b != 0 => Some(Value::Int(a % b)),
        _ => {
            let lf = match lv {
                Value::Int(i) => Some(i as f64),
                Value::Float(f) => Some(f),
                _ => None,
            }?;
            let rf = match rv {
                Value::Int(i) => Some(i as f64),
                Value::Float(f) => Some(f),
                _ => None,
            }?;
            match op {
                BinOp::Add => Some(Value::Float(lf + rf)),
                BinOp::Sub => Some(Value::Float(lf - rf)),
                BinOp::Mul => Some(Value::Float(lf * rf)),
                BinOp::Div if rf != 0.0 => Some(Value::Float(lf / rf)),
                BinOp::Pow => Some(Value::Float(lf.powf(rf))),
                _ => None,
            }
        }
    }
}

/// A ClassDB JSON value as an evaluatable value. Builtin color
/// constants are stored in source form (`Color(0.94, 0.97, 1, 1)`).
fn json_to_value(v: &serde_json::Value) -> Option<Value> {
    match v {
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(Value::Int(i))
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).ok().map(Value::Int)
            } else {
                n.as_f64().map(Value::Float)
            }
        }
        serde_json::Value::String(s) => {
            if let Some(inner) = s.strip_prefix("Color(").and_then(|s| s.strip_suffix(')')) {
                let parts: Option<Vec<f64>> =
                    inner.split(',').map(|p| p.trim().parse().ok()).collect();
                return match parts?.as_slice() {
                    [r, g, b] => Some(Value::Color([*r, *g, *b, 1.0])),
                    [r, g, b, a] => Some(Value::Color([*r, *g, *b, *a])),
                    _ => None,
                };
            }
            Some(Value::Str(s.clone()))
        }
        serde_json::Value::Bool(b) => Some(Value::Bool(*b)),
        serde_json::Value::Null => Some(Value::Null),
        _ => None,
    }
}

/// A float in the engine's text form: integral values keep `.0`,
/// others use the shortest round-trip decimal.
fn godot_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    if f == f.trunc() && f.abs() < 1e15 {
        return format!("{f:.1}");
    }
    // The engine prints 15 significant digits (PI renders as
    // 3.14159265358979, not the f64 shortest round-trip ...793).
    let sci = format!("{f:.14e}");
    let Some((mant, exp_s)) = sci.split_once('e') else {
        return format!("{f}");
    };
    let Ok(exp) = exp_s.parse::<i32>() else {
        return format!("{f}");
    };
    if !(-20..=20).contains(&exp) {
        return format!("{f}");
    }
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let digits = digits.trim_end_matches('0');
    if digits.is_empty() {
        return "0.0".to_string();
    }
    let mut out = String::new();
    if f < 0.0 {
        out.push('-');
    }
    if exp >= 0 {
        let int_len = (exp + 1) as usize;
        if digits.len() > int_len {
            out.push_str(&digits[..int_len]);
            out.push('.');
            out.push_str(&digits[int_len..]);
        } else {
            out.push_str(digits);
            for _ in 0..(int_len - digits.len()) {
                out.push('0');
            }
            out.push_str(".0");
        }
    } else {
        out.push_str("0.");
        for _ in 0..(-exp - 1) {
            out.push('0');
        }
        out.push_str(digits);
    }
    out
}

fn quote_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Render a value the way the engine stringifies it in hover:
/// containers compact with no spaces, dictionary keys sorted,
/// colors and vectors as tuple strings when nested.
fn render_value(v: &Value, nested: bool) -> String {
    match v {
        Value::Int(i) => i.to_string(),
        Value::Float(f) => godot_float(*f),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
        Value::Str(s) => quote_str(s),
        Value::Color(c) => {
            let t = format!(
                "({}, {}, {}, {})",
                godot_float(c[0]),
                godot_float(c[1]),
                godot_float(c[2]),
                godot_float(c[3])
            );
            if nested { quote_str(&t) } else { t }
        }
        Value::Vec(fs) => {
            let parts: Vec<String> = fs.iter().map(|f| godot_float(*f)).collect();
            let t = format!("({})", parts.join(", "));
            if nested { quote_str(&t) } else { t }
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(|i| render_value(i, true)).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Dict(entries) => {
            let mut rendered: Vec<(String, String)> = entries
                .iter()
                .map(|(k, val)| (render_value(k, true), render_value(val, true)))
                .collect();
            rendered.sort_by(|a, b| a.0.cmp(&b.0));
            let parts: Vec<String> = rendered
                .into_iter()
                .map(|(k, val)| format!("{k}:{val}"))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::NativeDb;

    fn project(sources: Vec<(&str, &str)>) -> Project {
        Project::from_sources(
            NativeDb::bundled().clone(),
            sources
                .into_iter()
                .map(|(p, s)| (PathBuf::from(p), s.to_string()))
                .collect(),
            None,
        )
    }

    /// Byte offset `skip` bytes into the first occurrence of
    /// `needle` in the file's text.
    fn off(project: &Project, path: &str, needle: &str, skip: usize) -> usize {
        let f = project.file(Path::new(path)).unwrap();
        f.text.find(needle).unwrap() + skip
    }

    fn hover_one(project: &Project, path: &str, needle: &str, skip: usize) -> String {
        match hover(
            project,
            Path::new("/proj"),
            Path::new(path),
            off(project, path, needle, skip),
        ) {
            Some(Hover::Documents(docs)) => {
                assert_eq!(docs.len(), 1, "expected one document for {needle}");
                docs.into_iter().next().unwrap()
            }
            other => panic!("expected documents for {needle}, got {other:?}"),
        }
    }

    const BASE: &str = "class_name Base\nextends Node\n\n## Adds to the total.\nfunc compute(amount: int) -> int:\n\treturn amount\n\nvar speed: float = 1.5\n\nenum Kind { ALPHA, BETA = 4, GAMMA }\n";

    const DERIVED: &str = "class_name Derived\nextends Base\n\nfunc compute(amount: int) -> int:\n\treturn super.compute(amount) + 1\n\nfunc run() -> void:\n\tvar hp := 3\n\tvar total: int = compute(hp)\n\tspeed = 2.0\n\tvar k: Kind = Kind.BETA\n";

    #[test]
    fn override_declaration_resolves_to_base() {
        let p = project(vec![("base.gd", BASE), ("derived.gd", DERIVED)]);
        // The `compute` declaration in Derived resolves to Base's.
        let defs = definitions(
            &p,
            Path::new("derived.gd"),
            off(&p, "derived.gd", "func compute", 7),
        );
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].path, PathBuf::from("base.gd"));
        let base = p.file(Path::new("base.gd")).unwrap();
        let (line, _) = base.line_index.position(defs[0].range.start);
        assert_eq!(line, 4, "base compute is declared on line 5 (1-based)");
        // And its hover is the base signature with the base doc.
        let h = hover_one(&p, "derived.gd", "func compute(amount", 7);
        assert!(h.starts_with("\tfunc compute(amount: int) -> int\n\nAdds to the total.\n\nDefined in [res://base.gd]"), "{h}");
    }

    #[test]
    fn locals_and_members() {
        let p = project(vec![("base.gd", BASE), ("derived.gd", DERIVED)]);
        // `:=` local shows the inferred type.
        let h = hover_one(&p, "derived.gd", "hp)", 1);
        assert_eq!(
            h,
            "\tvar hp: int\n\nDefined in [res://derived.gd](file://derived.gd)"
        );
        // A member use resolves to the declaring class.
        let defs = definitions(
            &p,
            Path::new("derived.gd"),
            off(&p, "derived.gd", "speed = 2.0", 2),
        );
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].path, PathBuf::from("base.gd"));
        let h = hover_one(&p, "derived.gd", "speed = 2.0", 2);
        assert!(h.starts_with("\tvar speed: float = 1.5"), "{h}");
    }

    #[test]
    fn enum_variant_values() {
        let p = project(vec![("base.gd", BASE), ("derived.gd", DERIVED)]);
        let h = hover_one(&p, "derived.gd", "BETA", 2);
        assert!(h.starts_with("\tBETA = 4"), "{h}");
        let h = hover_one(&p, "derived.gd", "Kind = Kind", 1);
        assert!(
            h.starts_with("\tenum Kind{ALPHA = 0, BETA = 4, GAMMA = 5}"),
            "{h}"
        );
    }

    #[test]
    fn unresolved_is_honest() {
        let src = "extends Node\n\nfunc f() -> void:\n\tmissing_thing.call_it()\n";
        let p = project(vec![("a.gd", src)]);
        let off1 = off(&p, "a.gd", "missing_thing", 3);
        assert!(definitions(&p, Path::new("a.gd"), off1).is_empty());
        assert_eq!(
            hover(&p, Path::new("/proj"), Path::new("a.gd"), off1),
            Some(Hover::Empty)
        );
        // A non-symbol position (the `func` keyword) is a null hover.
        let off2 = off(&p, "a.gd", "func f", 1);
        assert_eq!(hover(&p, Path::new("/proj"), Path::new("a.gd"), off2), None);
    }

    #[test]
    fn variant_receiver_lists_all_declarers() {
        let a = "class_name A\nextends Node\n\nfunc shared() -> void:\n\tpass\n";
        let b = "class_name B\nextends Node\n\nfunc shared() -> void:\n\tpass\n";
        let u = "extends Node\n\nfunc go(v) -> void:\n\tv.shared()\n";
        let p = project(vec![("a.gd", a), ("b.gd", b), ("u.gd", u)]);
        let defs = definitions(&p, Path::new("u.gd"), off(&p, "u.gd", "shared()", 2));
        assert_eq!(defs.len(), 2);
        assert_eq!(defs[0].path, PathBuf::from("a.gd"));
        assert_eq!(defs[1].path, PathBuf::from("b.gd"));
        match hover(
            &p,
            Path::new("/proj"),
            Path::new("u.gd"),
            off(&p, "u.gd", "shared()", 2),
        ) {
            Some(Hover::Documents(docs)) => assert_eq!(docs.len(), 2),
            other => panic!("expected two documents, got {other:?}"),
        }
    }

    #[test]
    fn doc_paragraphs_join_with_space() {
        let src = "class_name Doc\nextends Node\n\n## First line\n## continues here.\n##\n## Second paragraph.\nfunc f() -> void:\n\tpass\n";
        let p = project(vec![("doc.gd", src)]);
        let h = hover_one(&p, "doc.gd", "func f()", 5);
        assert!(
            h.contains("First line continues here.\n\nSecond paragraph."),
            "{h}"
        );
    }
}
