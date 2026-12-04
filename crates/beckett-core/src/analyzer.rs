//! Two-pass analyzer implementing the probed rule set (SPEC §5.3).
//!
//! Pass 1 is the project model (parsed classes, §project). Pass 2 —
//! this module — walks every class body with a scope stack, resolving
//! names through locals → own class chain (script bases, then the
//! native chain) → autoloads/singletons → global scope, typing
//! expressions bottom-up, and emitting exactly the diagnostics the
//! engine's analyzer was observed to emit on the census corpus and
//! the probe projects. Where the engine was observed to be silent,
//! this analyzer is silent too (documented leniency, SPEC §5.3).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use crate::ast::*;
use crate::project::{ClassInfo, MemberKind, Project};
use crate::span::{Diagnostic, Span};
use crate::types::{AssignCheck, Type};

/// Analyze every file in the project. Diagnostics per file are sorted
/// by (start, end, severity, message) — the determinism contract.
pub fn analyze_project(project: &Project) -> BTreeMap<PathBuf, Vec<Diagnostic>> {
    let mut out = BTreeMap::new();
    for file in project.files() {
        out.insert(file.path.clone(), analyze_file(project, file));
    }
    out
}

/// Analyze one file: its parse errors plus body diagnostics for the
/// root class and every inner class.
pub fn analyze_file(project: &Project, file: &crate::project::FileUnit) -> Vec<Diagnostic> {
    let mut cx = FileCx {
        project,
        diags: Vec::new(),
        member_refs: HashSet::new(),
        signal_refs: HashSet::new(),
        global_enum_values: build_global_enum_values(project),
    };
    cx.diags.extend(file.parse_errors.iter().cloned());
    let mut class_keys = vec![file.class_name.clone()];
    collect_inner_keys(project, &file.class_name, &mut class_keys);
    for key in &class_keys {
        if let Some(decl) = find_class_decl(&file.ast, key, &file.class_name) {
            analyze_class(&mut cx, key, decl);
        }
    }
    // Unused-member rules run after all bodies in the file were walked.
    for key in &class_keys {
        if let Some(ci) = project.class(key) {
            check_unused_members(&mut cx, ci);
        }
    }
    cx.diags.sort_by(|a, b| {
        (a.span.start, a.span.end, a.severity, &a.message).cmp(&(
            b.span.start,
            b.span.end,
            b.severity,
            &b.message,
        ))
    });
    cx.diags.dedup();
    cx.diags
}

fn collect_inner_keys(project: &Project, key: &str, out: &mut Vec<String>) {
    if let Some(ci) = project.class(key) {
        for (name, mi) in &ci.members {
            if let MemberKind::InnerClass { .. } = mi.kind {
                let inner = format!("{key}.{name}");
                out.push(inner.clone());
                collect_inner_keys(project, &inner, out);
            }
        }
    }
}

/// Find the ClassDecl for a registry key inside a file's AST
/// (root = the file class; `Outer.Inner` = nested).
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

fn build_global_enum_values(project: &Project) -> HashMap<String, String> {
    // value name -> enum name, for bare `KEY_A`-style identifiers.
    let mut map = HashMap::new();
    let mut enums: Vec<(&String, &Vec<String>)> = project.native().global_enums_iter().collect();
    enums.sort();
    for (ename, values) in enums {
        for v in values {
            map.entry(v.clone()).or_insert_with(|| ename.clone());
        }
    }
    map
}

/// Per-file analysis state.
struct FileCx<'p> {
    project: &'p Project,
    diags: Vec<Diagnostic>,
    /// (owner class key, member name) referenced from that class's own
    /// code — reads and writes both count (probed).
    member_refs: HashSet<(String, String)>,
    /// (owner class key, signal name) referenced from that class's own
    /// code in this file (probed: cross-file use does not count).
    signal_refs: HashSet<(String, String)>,
    global_enum_values: HashMap<String, String>,
}

impl<'p> FileCx<'p> {
    fn error(&mut self, span: Span, message: String) {
        self.diags.push(Diagnostic::error(span, message));
    }
    fn warning(&mut self, span: Span, message: String) {
        self.diags.push(Diagnostic::warning(span, message));
    }

    /// Walk the script-class chain starting at `key` (inclusive),
    /// nearest first. Bounded and cycle-safe.
    fn script_chain(&self, key: &str) -> Vec<String> {
        let mut chain = Vec::new();
        let mut cur = Some(key.to_string());
        let mut seen = HashSet::new();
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

    /// Native chain for a class key: its native root's chain, or the
    /// chain of the key itself when the key is a native class.
    fn native_chain(&self, key: &str) -> Vec<String> {
        let native = self.project.native();
        if native.is_class(key) {
            return native.class_chain(key);
        }
        match self.project.class(key) {
            Some(ci) => match self.project.native_base(ci) {
                Some(root) => native.class_chain(&root),
                None => Vec::new(),
            },
            None => Vec::new(),
        }
    }
}

/// A resolved member, from either the script world or the native one.
enum MemberHit {
    ScriptVar { ty: Type, owner: String },
    ScriptConst { ty: Type, owner: String },
    ScriptSignal { owner: String },
    ScriptFunc { sig: ResolvedSig },
    ScriptEnum { owner: String, name: String },
    ScriptInnerClass { key: String },
    NativeProperty { ty: Type },
    NativeMethod { ret: Type },
    NativeEnum { owner: String, name: String },
    NativeConstant { ty: Type },
    NativeSignal,
}

/// A script function's signature with types resolved in its declaring
/// class's context.
#[derive(Clone)]
struct ResolvedSig {
    name: String,
    params: Vec<Type>,
    ret: Type,
}

impl<'p> FileCx<'p> {
    fn resolve_sig(&self, owner_key: &str, name: &str) -> Option<ResolvedSig> {
        let ci = self.project.class(owner_key)?;
        let fs = ci.funcs.get(name)?;
        let params = fs
            .params
            .iter()
            .map(|(_, t)| {
                t.as_ref()
                    .map(|tr| self.project.resolve_type(tr, Some(owner_key)))
                    .unwrap_or(Type::Variant)
            })
            .collect();
        let ret = fs
            .return_ty
            .as_ref()
            .map(|tr| self.project.resolve_type(tr, Some(owner_key)))
            .unwrap_or(Type::Variant);
        Some(ResolvedSig {
            name: name.to_string(),
            params,
            ret,
        })
    }

    /// Look up `name` as a member of class `key`: script chain first,
    /// then the native chain of the chain's native root.
    fn lookup_member(&self, key: &str, name: &str) -> Option<MemberHit> {
        let native = self.project.native();
        if native.is_class(key) {
            return self.lookup_native_member(key, name);
        }
        for k in self.script_chain(key) {
            if let Some(ci) = self.project.class(&k)
                && let Some(mi) = ci.members.get(name)
            {
                let hit = match &mi.kind {
                    MemberKind::Var { ty, .. } => MemberHit::ScriptVar {
                        ty: ty
                            .as_ref()
                            .map(|tr| self.project.resolve_type(tr, Some(&k)))
                            .unwrap_or(Type::Variant),
                        owner: k.clone(),
                    },
                    MemberKind::Const { ty } => MemberHit::ScriptConst {
                        ty: ty
                            .as_ref()
                            .map(|tr| self.project.resolve_type(tr, Some(&k)))
                            .unwrap_or(Type::Variant),
                        owner: k.clone(),
                    },
                    MemberKind::Signal { .. } => MemberHit::ScriptSignal { owner: k.clone() },
                    MemberKind::Func => {
                        let sig = self.resolve_sig(&k, name)?;
                        MemberHit::ScriptFunc { sig }
                    }
                    MemberKind::Enum { named: true, .. } => MemberHit::ScriptEnum {
                        owner: k.clone(),
                        name: name.to_string(),
                    },
                    MemberKind::Enum { named: false, .. } => {
                        return None;
                    }
                    MemberKind::InnerClass { class_key } => MemberHit::ScriptInnerClass {
                        key: class_key.clone(),
                    },
                };
                return Some(hit);
            }
        }
        // Native chain of the root.
        if let Some(root) = self
            .project
            .class(key)
            .and_then(|ci| self.project.native_base(ci))
        {
            return self.lookup_native_member(&root, name);
        }
        None
    }

    fn lookup_native_member(&self, class: &str, name: &str) -> Option<MemberHit> {
        let native = self.project.native();
        if let Some((type_name, declarer)) = native.find_property(class, name) {
            // Enum-typed property bindings win over the flattened type.
            let _ = declarer;
            if let Some(enum_ty) = native.enum_property_type(class, name) {
                return Some(MemberHit::NativeProperty { ty: enum_ty });
            }
            return Some(MemberHit::NativeProperty {
                ty: native.type_from_api(&type_name),
            });
        }
        if let Some(sig) = native.find_method(class, name) {
            return Some(MemberHit::NativeMethod {
                ret: native.type_from_api(&sig.return_type),
            });
        }
        for ancestor in native.class_chain(class) {
            if let Some(nc) = native.class(&ancestor) {
                if nc.enums.contains_key(name) {
                    return Some(MemberHit::NativeEnum {
                        owner: ancestor.clone(),
                        name: name.to_string(),
                    });
                }
                if let Some(v) = nc.constants.get(name) {
                    let ty = if v.is_i64() || v.is_u64() {
                        Type::Int
                    } else if v.is_f64() {
                        Type::Float
                    } else if v.is_string() {
                        Type::Str
                    } else {
                        Type::Variant
                    };
                    return Some(MemberHit::NativeConstant { ty });
                }
                if nc.signals.iter().any(|s| s == name) {
                    return Some(MemberHit::NativeSignal);
                }
            }
        }
        None
    }
}

/// The result of resolving a member access: its type, plus callable
/// information when the member is a function.
struct MemberResult {
    ty: Type,
    script_sig: Option<ResolvedSig>,
    native_ret: Option<Type>,
}

impl MemberResult {
    fn plain(ty: Type) -> MemberResult {
        MemberResult {
            ty,
            script_sig: None,
            native_ret: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Class and function walking
// ---------------------------------------------------------------------------

fn analyze_class(cx: &mut FileCx, class_key: &str, decl: &ClassDecl) {
    // Class-level initializers and const values, in an empty scope.
    for m in &decl.members {
        match m {
            Member::Var {
                init: Some(init), ..
            } => {
                let mut fx = FuncCx::new(cx, class_key);
                fx.expr(init);
            }
            Member::Const { value, .. } => {
                let mut fx = FuncCx::new(cx, class_key);
                fx.expr(value);
            }
            Member::Enum { variants, .. } => {
                for (_, _, value) in variants {
                    if let Some(value) = value {
                        let mut fx = FuncCx::new(cx, class_key);
                        fx.expr(value);
                    }
                }
            }
            _ => {}
        }
    }
    for m in &decl.members {
        match m {
            Member::Func(f) => analyze_func(cx, class_key, f),
            Member::Var { setter, getter, .. } => {
                if let Some(setter) = setter {
                    analyze_func(cx, class_key, setter);
                }
                if let Some(getter) = getter {
                    analyze_func(cx, class_key, getter);
                }
            }
            _ => {}
        }
    }
}

fn analyze_func(cx: &mut FileCx, class_key: &str, f: &FuncDecl) {
    let return_ty = f
        .return_ty
        .as_ref()
        .map(|tr| cx.project.resolve_type(tr, Some(class_key)));
    let mut fx = FuncCx::new(cx, class_key);
    fx.return_ty = return_ty;
    fx.func_name = f.name.clone();
    fx.push_scope();
    for p in &f.params {
        fx.declare_param(p);
    }
    for s in &f.body {
        fx.stmt(s);
    }
    fx.pop_scope();
}

/// The unused-member rules, run once per class after its file's
/// bodies were walked.
fn check_unused_members(cx: &mut FileCx, ci: &ClassInfo) {
    for (name, mi) in &ci.members {
        match &mi.kind {
            MemberKind::Signal { .. } => {
                if !cx.signal_refs.contains(&(ci.key.clone(), name.clone())) {
                    cx.warning(
                        mi.name_span,
                        format!(
                            "(UNUSED_SIGNAL): The signal \"{name}\" is declared but never explicitly used in the class."
                        ),
                    );
                }
            }
            MemberKind::Var { .. }
                if name.starts_with('_')
                    && !cx.member_refs.contains(&(ci.key.clone(), name.clone())) =>
            {
                cx.warning(
                        mi.name_span,
                        format!(
                            "(UNUSED_PRIVATE_CLASS_VARIABLE): The class variable \"{name}\" is declared but never used in the class."
                        ),
                    );
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum LocalKind {
    Param,
    Var,
    /// For-loop variables and match bindings: exempt from the unused
    /// rules (probed for loop variables).
    Exempt,
    Const,
}

struct Local {
    name: String,
    ty: Type,
    kind: LocalKind,
    /// Span the unused rules report (declaration statement for vars,
    /// name span for params).
    report_span: Span,
    name_span: Span,
    used_read: bool,
}

/// Per-function analysis state: a scope stack over a local arena.
struct FuncCx<'x, 'p> {
    cx: &'x mut FileCx<'p>,
    class_key: String,
    locals: Vec<Local>,
    scopes: Vec<Vec<usize>>,
    return_ty: Option<Type>,
    func_name: String,
}

impl<'x, 'p> FuncCx<'x, 'p> {
    fn new(cx: &'x mut FileCx<'p>, class_key: &str) -> FuncCx<'x, 'p> {
        FuncCx {
            cx,
            class_key: class_key.to_string(),
            locals: Vec::new(),
            scopes: Vec::new(),
            return_ty: None,
            func_name: String::new(),
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        if let Some(frame) = self.scopes.pop() {
            for id in frame {
                let l = &self.locals[id];
                match l.kind {
                    LocalKind::Param => {
                        if !l.used_read && !l.name.starts_with('_') {
                            let msg = format!(
                                "(UNUSED_PARAMETER): The parameter \"{}\" is never used in the function \"{}()\". If this is intended, prefix it with an underscore: \"_{}\".",
                                l.name, self.func_name, l.name
                            );
                            let span = l.name_span;
                            self.cx.warning(span, msg);
                        }
                    }
                    LocalKind::Var => {
                        if !l.used_read && !l.name.starts_with('_') {
                            let msg = format!(
                                "(UNUSED_VARIABLE): The local variable \"{}\" is declared but never used in the block. If this is intended, prefix it with an underscore: \"_{}\".",
                                l.name, l.name
                            );
                            let span = l.report_span;
                            self.cx.warning(span, msg);
                        }
                    }
                    LocalKind::Exempt | LocalKind::Const => {}
                }
            }
        }
    }

    fn find_local(&self, name: &str) -> Option<usize> {
        for frame in self.scopes.iter().rev() {
            for &id in frame.iter().rev() {
                if self.locals[id].name == name {
                    return Some(id);
                }
            }
        }
        None
    }

    fn declare(
        &mut self,
        name: &str,
        name_span: Span,
        ty: Type,
        kind: LocalKind,
        report_span: Span,
    ) -> usize {
        self.check_shadowing(name, name_span, kind);
        let id = self.locals.len();
        self.locals.push(Local {
            name: name.to_string(),
            ty,
            kind,
            report_span,
            name_span,
            used_read: false,
        });
        if let Some(frame) = self.scopes.last_mut() {
            frame.push(id);
        }
        id
    }

    fn declare_param(&mut self, p: &Param) {
        if let Some(default) = &p.default {
            self.expr(default);
        }
        let ty =
            p.ty.as_ref()
                .map(|tr| self.cx.project.resolve_type(tr, Some(&self.class_key)))
                .unwrap_or(Type::Variant);
        self.declare(&p.name, p.name_span, ty, LocalKind::Param, p.name_span);
    }

    /// SHADOWED_VARIABLE / SHADOWED_VARIABLE_BASE_CLASS at a
    /// parameter or local declaration.
    fn check_shadowing(&mut self, name: &str, name_span: Span, kind: LocalKind) {
        if kind == LocalKind::Const || kind == LocalKind::Exempt {
            return;
        }
        let who = if kind == LocalKind::Param {
            "function parameter"
        } else {
            "variable"
        };
        // Own chain's variables and constants first.
        for k in self.cx.script_chain(&self.class_key) {
            if let Some(ci) = self.cx.project.class(&k)
                && let Some(mi) = ci.members.get(name)
            {
                let (noun, line) = match &mi.kind {
                    MemberKind::Var { .. } => ("variable", mi.decl_line),
                    MemberKind::Const { .. } => ("constant", mi.decl_line),
                    _ => continue,
                };
                self.cx.warning(
                        name_span,
                        format!(
                            "(SHADOWED_VARIABLE): The local {who} \"{name}\" is shadowing an already-declared {noun} at line {line} in the current class."
                        ),
                    );
                return;
            }
        }
        // Then native properties anywhere in the chain.
        let chain = self.cx.native_chain(&self.class_key);
        if let Some(first) = chain.first()
            && let Some((_, declarer)) = self.cx.project.native().find_property(first, name)
        {
            self.cx.warning(
                    name_span,
                    format!(
                        "(SHADOWED_VARIABLE_BASE_CLASS): The local {who} \"{name}\" is shadowing an already-declared property in the base class \"{declarer}\"."
                    ),
                );
        }
    }

    // -----------------------------------------------------------------
    // Statements
    // -----------------------------------------------------------------

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Pass(_) | Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::Expr(e) => {
                self.expr(e);
            }
            Stmt::VarDecl {
                name,
                name_span,
                ty,
                init,
                inferred,
                span,
            } => {
                let init_ty = init.as_ref().map(|e| self.expr(e));
                let declared = ty
                    .as_ref()
                    .map(|tr| self.cx.project.resolve_type(tr, Some(&self.class_key)));
                if let (Some(dt), Some(it), Some(init_expr)) = (&declared, &init_ty, init) {
                    self.check_assignment(dt, it, init_expr.span, Some(name));
                }
                // Probed: a plain `=` declaration does not lock the
                // type; only an annotation or `:=` does.
                let var_ty = match declared {
                    Some(dt) => dt,
                    None if *inferred => init_ty.unwrap_or(Type::Variant),
                    None => Type::Variant,
                };
                self.declare(name, *name_span, var_ty, LocalKind::Var, *span);
            }
            Stmt::ConstDecl {
                name,
                name_span,
                ty,
                value,
                ..
            } => {
                let value_ty = self.expr(value);
                let const_ty = ty
                    .as_ref()
                    .map(|tr| self.cx.project.resolve_type(tr, Some(&self.class_key)))
                    .unwrap_or(value_ty);
                self.declare(name, *name_span, const_ty, LocalKind::Const, *name_span);
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let target_ty = self.assign_target_type(target);
                let value_ty = self.expr(value);
                if *op == AssignOp::Set
                    && let Some(tt) = target_ty
                {
                    let target_name = match &target.kind {
                        ExprKind::Ident(n) => Some(n.as_str()),
                        _ => None,
                    };
                    self.check_assignment(&tt, &value_ty, value.span, target_name);
                }
            }
            Stmt::If {
                cond,
                then_body,
                elifs,
                else_body,
                ..
            } => {
                self.expr(cond);
                self.push_scope();
                for s2 in then_body {
                    self.stmt(s2);
                }
                self.pop_scope();
                for (cond, body) in elifs {
                    self.expr(cond);
                    self.push_scope();
                    for s2 in body {
                        self.stmt(s2);
                    }
                    self.pop_scope();
                }
                if let Some(body) = else_body {
                    self.push_scope();
                    for s2 in body {
                        self.stmt(s2);
                    }
                    self.pop_scope();
                }
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.push_scope();
                for s2 in body {
                    self.stmt(s2);
                }
                self.pop_scope();
            }
            Stmt::For {
                var,
                var_span,
                var_ty,
                iter,
                body,
                ..
            } => {
                let iter_ty = self.expr(iter);
                let elem = match &iter_ty {
                    Type::ArrayOf(inner) => (**inner).clone(),
                    Type::Str => Type::Str,
                    _ => Type::Variant,
                };
                let var_type = var_ty
                    .as_ref()
                    .map(|tr| self.cx.project.resolve_type(tr, Some(&self.class_key)))
                    .unwrap_or(elem);
                self.push_scope();
                self.declare(var, *var_span, var_type, LocalKind::Exempt, *var_span);
                for s2 in body {
                    self.stmt(s2);
                }
                self.pop_scope();
            }
            Stmt::Match { subject, arms, .. } => {
                self.expr(subject);
                for arm in arms {
                    self.push_scope();
                    for pat in &arm.patterns {
                        self.pattern(pat);
                    }
                    for s2 in &arm.body {
                        self.stmt(s2);
                    }
                    self.pop_scope();
                }
            }
            Stmt::Return { value, span } => {
                let value_ty = value.as_ref().map(|e| self.expr(e));
                if let (Some(rt), Some(vt), Some(v)) = (&self.return_ty, &value_ty, value) {
                    let rt = rt.clone();
                    if !matches!(rt, Type::Variant | Type::Void)
                        && let AssignCheck::Mismatch = AssignCheck::of(&rt, vt)
                    {
                        self.cx.error(
                            v.span,
                            format!(
                                "Cannot return a value of type \"{}\" as \"{}\".",
                                vt.display(),
                                rt.display()
                            ),
                        );
                        self.cx.error(
                                *span,
                                format!(
                                    "Cannot return value of type \"{}\" because the function return type is \"{}\".",
                                    vt.display(),
                                    rt.display()
                                ),
                            );
                    }
                }
            }
            Stmt::Assert { cond, message, .. } => {
                self.expr(cond);
                if let Some(m) = message {
                    self.expr(m);
                }
            }
        }
    }

    fn pattern(&mut self, p: &Pattern) {
        match p {
            Pattern::Binding(name, span) => {
                self.declare(name, *span, Type::Variant, LocalKind::Exempt, *span);
            }
            Pattern::Literal(e) | Pattern::Expr(e) => {
                self.expr(e);
            }
            Pattern::Array(parts, _) => {
                for part in parts {
                    self.pattern(part);
                }
            }
            Pattern::Dict(pairs, _) => {
                for (k, v) in pairs {
                    self.pattern(k);
                    self.pattern(v);
                }
            }
            Pattern::Wildcard(_) => {}
        }
    }

    /// The type of an assignment target; marks references the way the
    /// probes showed (a write to a member counts as a use; a write to
    /// a local does not count as a read).
    fn assign_target_type(&mut self, target: &Expr) -> Option<Type> {
        match &target.kind {
            ExprKind::Ident(name) => {
                if let Some(id) = self.find_local(name) {
                    return Some(self.locals[id].ty.clone());
                }
                let key = self.class_key.clone();
                match self.cx.lookup_member(&key, name) {
                    Some(hit) => Some(self.hit_result(hit, name).ty),
                    None => {
                        if !self.is_known_global(name) {
                            self.cx.error(
                                target.span,
                                format!("Identifier \"{name}\" not declared in the current scope."),
                            );
                        }
                        None
                    }
                }
            }
            ExprKind::Member(recv, name, _) => Some(self.member_access(recv, name).ty),
            ExprKind::Index(base, index) => {
                let base_ty = self.expr(base);
                self.expr(index);
                Some(match base_ty {
                    Type::ArrayOf(inner) => *inner,
                    Type::Str => Type::Str,
                    _ => Type::Variant,
                })
            }
            _ => {
                self.expr(target);
                None
            }
        }
    }

    /// The assignment compatibility checks, with the engine's
    /// diagnostic shapes (SPEC §5.3).
    fn check_assignment(
        &mut self,
        target: &Type,
        value: &Type,
        value_span: Span,
        target_name: Option<&str>,
    ) {
        match AssignCheck::of(target, value) {
            AssignCheck::Ok => {}
            AssignCheck::Narrowing => {
                self.cx.warning(
                    value_span,
                    "(NARROWING_CONVERSION): Narrowing conversion (float is converted to int and loses precision)."
                        .to_string(),
                );
            }
            AssignCheck::IntAsEnum => {
                self.cx.warning(
                    value_span,
                    "(INT_AS_ENUM_WITHOUT_CAST): Integer used when an enum value is expected. If this is intended, cast the integer to the enum type using the \"as\" keyword.".to_string(),
                );
            }
            AssignCheck::Mismatch => {
                self.cx.error(
                    value_span,
                    format!(
                        "Cannot assign a value of type \"{}\" as \"{}\".",
                        value.display(),
                        target.display()
                    ),
                );
                if let Some(name) = target_name {
                    self.cx.error(
                        value_span,
                        format!(
                            "Cannot assign a value of type {} to variable \"{}\" with specified type {}.",
                            value.display(),
                            name,
                            target.display()
                        ),
                    );
                }
            }
        }
    }

    fn is_known_global(&self, name: &str) -> bool {
        let native = self.cx.project.native();
        native.is_singleton(name)
            || native.is_global_constant(name)
            || native.utility(name).is_some()
            || self.cx.project.autoload_class(name).is_some()
            || self.cx.global_enum_values.contains_key(name)
    }
}

// ---------------------------------------------------------------------------
// Expressions
// ---------------------------------------------------------------------------

/// A receiver used as a static base (no instance value is read).
enum StaticBase {
    This,
    Super,
    /// Script class key, native class name, or builtin type name.
    ClassKey(String),
    /// An enum type used as a value.
    EnumTy(Type),
}

impl<'x, 'p> FuncCx<'x, 'p> {
    /// Convert a resolved member into a value result, recording the
    /// reference when the member belongs to the class being analyzed
    /// (probed: uses count only from the declaring class's own code).
    fn hit_result(&mut self, hit: MemberHit, name: &str) -> MemberResult {
        match hit {
            MemberHit::ScriptVar { ty, owner, .. } => {
                if owner == self.class_key {
                    self.cx
                        .member_refs
                        .insert((owner.clone(), name.to_string()));
                }
                MemberResult::plain(ty)
            }
            MemberHit::ScriptConst { ty, owner, .. } => {
                if owner == self.class_key {
                    self.cx
                        .member_refs
                        .insert((owner.clone(), name.to_string()));
                }
                MemberResult::plain(ty)
            }
            MemberHit::ScriptSignal { owner } => {
                if owner == self.class_key {
                    self.cx
                        .signal_refs
                        .insert((owner.clone(), name.to_string()));
                }
                MemberResult::plain(Type::Builtin("Signal".to_string()))
            }
            MemberHit::ScriptFunc { sig, .. } => MemberResult {
                ty: Type::Builtin("Callable".to_string()),
                script_sig: Some(sig),
                native_ret: None,
            },
            MemberHit::ScriptEnum { owner, name } => MemberResult::plain(Type::EnumClass {
                owner: Some(owner),
                name,
            }),
            MemberHit::ScriptInnerClass { .. } => MemberResult::plain(Type::Variant),
            MemberHit::NativeProperty { ty, .. } => MemberResult::plain(ty),
            MemberHit::NativeMethod { ret, .. } => MemberResult {
                ty: Type::Builtin("Callable".to_string()),
                script_sig: None,
                native_ret: Some(ret),
            },
            MemberHit::NativeEnum { owner, name } => MemberResult::plain(Type::EnumClass {
                owner: Some(owner),
                name,
            }),
            MemberHit::NativeConstant { ty } => MemberResult::plain(ty),
            MemberHit::NativeSignal => MemberResult::plain(Type::Builtin("Signal".to_string())),
        }
    }

    /// If `e` is usable as a static base, classify it without walking
    /// it as a value. Only called on non-`Member` receivers (member
    /// chains recurse through [`Self::member_access`] directly).
    fn static_base(&mut self, e: &Expr) -> Option<StaticBase> {
        match &e.kind {
            ExprKind::Self_ => Some(StaticBase::This),
            ExprKind::Super => Some(StaticBase::Super),
            ExprKind::Ident(name) => {
                if self.find_local(name).is_some() {
                    return None;
                }
                match self.cx.lookup_member(&self.class_key, name) {
                    Some(MemberHit::ScriptEnum { owner, name: en }) => {
                        return Some(StaticBase::EnumTy(Type::Enum {
                            owner: Some(owner),
                            name: en,
                        }));
                    }
                    Some(MemberHit::ScriptInnerClass { key }) => {
                        return Some(StaticBase::ClassKey(key));
                    }
                    Some(_) => return None,
                    None => {}
                }
                let project = self.cx.project;
                if project.class(name).is_some()
                    || project.native().is_class(name)
                    || project.native().is_builtin(name)
                {
                    return Some(StaticBase::ClassKey(name.clone()));
                }
                if project.native().global_enum(name) {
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

    /// Resolve `recv.name`: its type, plus callable info for calls.
    fn member_access(&mut self, recv: &Expr, name: &str) -> MemberResult {
        // Member chains recurse structurally, so each link is walked
        // exactly once.
        if let ExprKind::Member(recv2, name2, _) = &recv.kind {
            let inner = self.member_access(recv2, name2);
            return self.member_on_type(&inner.ty, name);
        }
        if let Some(base) = self.static_base(recv) {
            return match base {
                StaticBase::This => {
                    let key = self.class_key.clone();
                    match self.cx.lookup_member(&key, name) {
                        Some(hit) => self.hit_result(hit, name),
                        None => MemberResult::plain(Type::Variant),
                    }
                }
                StaticBase::Super => {
                    let base_key = self.cx.project.class(&self.class_key).and_then(|ci| {
                        self.cx
                            .project
                            .script_base_key(ci)
                            .or_else(|| self.cx.project.native_base(ci))
                    });
                    match base_key {
                        Some(bk) => match self.cx.lookup_member(&bk, name) {
                            Some(hit) => self.hit_result(hit, name),
                            None => MemberResult::plain(Type::Variant),
                        },
                        None => MemberResult::plain(Type::Variant),
                    }
                }
                StaticBase::ClassKey(key) => self.static_member(&key, name),
                StaticBase::EnumTy(t) => MemberResult::plain(t),
            };
        }
        let recv_ty = self.expr(recv);
        self.member_on_type(&recv_ty, name)
    }

    fn static_member(&mut self, key: &str, name: &str) -> MemberResult {
        let project = self.cx.project;
        if project.native().is_builtin(key) && project.class(key).is_none() {
            return self.builtin_member(key, name);
        }
        match self.cx.lookup_member(key, name) {
            Some(hit) => self.hit_result(hit, name),
            None => MemberResult::plain(Type::Variant),
        }
    }

    /// Member access on a builtin-typed value (`Vector2.x`, `v.length()`).
    fn builtin_member(&mut self, builtin: &str, name: &str) -> MemberResult {
        let native = self.cx.project.native();
        if let Some(b) = native.builtin(builtin) {
            if let Some(t) = b.members.get(name) {
                return MemberResult::plain(native.type_from_api(t));
            }
            if let Some(sig) = b.methods.get(name) {
                return MemberResult {
                    ty: Type::Builtin("Callable".to_string()),
                    script_sig: None,
                    native_ret: Some(native.type_from_api(&sig.return_type)),
                };
            }
            if b.enums.contains_key(name) {
                return MemberResult::plain(Type::EnumClass {
                    owner: Some(builtin.to_string()),
                    name: name.to_string(),
                });
            }
            if b.constants.contains_key(name) {
                return MemberResult::plain(Type::Builtin(builtin.to_string()));
            }
        }
        MemberResult::plain(Type::Variant)
    }

    /// Member access on an instance value of the given type.
    fn member_on_type(&mut self, ty: &Type, name: &str) -> MemberResult {
        match ty {
            Type::Object(class) => {
                let class = class.clone();
                match self.cx.lookup_member(&class, name) {
                    Some(hit) => self.hit_result(hit, name),
                    None => MemberResult::plain(Type::Variant),
                }
            }
            Type::Builtin(b) => self.builtin_member(b, name),
            Type::ArrayOf(_) => self.builtin_member("Array", name),
            Type::EnumClass { owner, name: en } => MemberResult::plain(Type::Enum {
                owner: owner.clone(),
                name: en.clone(),
            }),
            _ => MemberResult::plain(Type::Variant),
        }
    }

    /// Type of a bare identifier, with the engine's resolution order.
    fn ident_type(&mut self, name: &str, span: Span) -> Type {
        if let Some(id) = self.find_local(name) {
            self.locals[id].used_read = true;
            return self.locals[id].ty.clone();
        }
        let key = self.class_key.clone();
        if let Some(hit) = self.cx.lookup_member(&key, name) {
            return self.hit_result(hit, name).ty;
        }
        let project = self.cx.project;
        if let Some(class_key) = project.autoload_class(name) {
            return Type::Object(class_key.to_string());
        }
        let native = project.native();
        if native.is_singleton(name) {
            return Type::Object(name.to_string());
        }
        if project.class(name).is_some() || native.is_class(name) || native.is_builtin(name) {
            return Type::Variant; // a class used as a value
        }
        if let Some(t) = native.global_constant_type(name) {
            return t;
        }
        if let Some(enum_name) = self.cx.global_enum_values.get(name) {
            return Type::Enum {
                owner: None,
                name: enum_name.clone(),
            };
        }
        if native.utility(name).is_some() {
            return Type::Builtin("Callable".to_string());
        }
        self.cx.error(
            span,
            format!("Identifier \"{name}\" not declared in the current scope."),
        );
        Type::Error
    }

    fn expr(&mut self, e: &Expr) -> Type {
        match &e.kind {
            ExprKind::Int(_) => Type::Int,
            ExprKind::Float(_) => Type::Float,
            ExprKind::Str(_) => Type::Str,
            ExprKind::StringName(_) => Type::StringName,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Null => Type::Null,
            ExprKind::Self_ => Type::Object(self.class_key.clone()),
            ExprKind::Super => Type::Variant,
            ExprKind::NodePath(_) | ExprKind::UniqueNode(_) => Type::Variant,
            ExprKind::Ident(name) => self.ident_type(name, e.span),
            ExprKind::Array(parts) => {
                let mut elem: Option<Type> = None;
                let mut uniform = true;
                for p in parts {
                    let t = self.expr(p);
                    match &elem {
                        None => elem = Some(t),
                        Some(prev) => {
                            if *prev != t {
                                uniform = false;
                            }
                        }
                    }
                }
                match elem {
                    Some(t) if uniform && !matches!(t, Type::Variant | Type::Error) => {
                        Type::ArrayOf(Box::new(t))
                    }
                    _ => Type::Builtin("Array".to_string()),
                }
            }
            ExprKind::Dict(pairs) => {
                for (k, v) in pairs {
                    self.expr(k);
                    self.expr(v);
                }
                Type::Builtin("Dictionary".to_string())
            }
            ExprKind::Unary(op, operand) => {
                let t = self.expr(operand);
                match op {
                    UnOp::Not => Type::Bool,
                    UnOp::Neg => match t {
                        Type::Int => Type::Int,
                        Type::Float => Type::Float,
                        Type::Enum { .. } => Type::Int,
                        Type::Builtin(_) => t,
                        _ => Type::Variant,
                    },
                    UnOp::BitNot => match t {
                        Type::Int => Type::Int,
                        Type::Enum { .. } => Type::Int,
                        _ => Type::Variant,
                    },
                }
            }
            ExprKind::Binary(op, lhs, rhs) => {
                let lt = self.expr(lhs);
                let rt = self.expr(rhs);
                if *op == BinOp::Div && lt.is_int_like() && rt.is_int_like() {
                    self.cx.warning(
                        e.span,
                        "(INTEGER_DIVISION): Integer division. Decimal part will be discarded."
                            .to_string(),
                    );
                }
                binary_result(*op, &lt, &rt)
            }
            ExprKind::Ternary(cond, if_true, if_false) => {
                self.expr(cond);
                let a = self.expr(if_true);
                let b = self.expr(if_false);
                join_types(&a, &b)
            }
            ExprKind::Member(recv, name, _) => self.member_access(recv, name).ty,
            ExprKind::Index(base, index) => {
                let base_ty = self.expr(base);
                self.expr(index);
                match base_ty {
                    Type::ArrayOf(inner) => *inner,
                    Type::Str => Type::Str,
                    _ => Type::Variant,
                }
            }
            ExprKind::Call(callee, args) => self.call(callee, args),
            ExprKind::Await(inner) => {
                self.expr(inner);
                Type::Variant
            }
            ExprKind::Cast(value, ty) => {
                self.expr(value);
                self.cx.project.resolve_type(ty, Some(&self.class_key))
            }
            ExprKind::Is(value, _) => {
                self.expr(value);
                Type::Bool
            }
            ExprKind::Lambda(lam) => {
                let saved_ret = self.return_ty.take();
                let saved_name = std::mem::take(&mut self.func_name);
                self.push_scope();
                for p in &lam.params {
                    self.declare_param(p);
                }
                if let Some(body_expr) = &lam.expr_body {
                    self.expr(body_expr);
                }
                for s in &lam.stmt_body {
                    self.stmt(s);
                }
                self.pop_scope();
                self.return_ty = saved_ret;
                self.func_name = saved_name;
                Type::Builtin("Callable".to_string())
            }
        }
    }

    fn type_args(&mut self, args: &[Expr]) {
        for a in args {
            self.expr(a);
        }
    }

    /// Check arguments against a script function's signature, with
    /// the engine's diagnostic shapes (SPEC §5.3).
    fn check_call_args(&mut self, sig: &ResolvedSig, args: &[Expr]) {
        for (i, arg) in args.iter().enumerate() {
            let arg_ty = self.expr(arg);
            let Some(param_ty) = sig.params.get(i) else {
                continue;
            };
            match AssignCheck::of(param_ty, &arg_ty) {
                AssignCheck::Mismatch => {
                    self.cx.error(
                        arg.span,
                        format!(
                            "Cannot pass a value of type \"{}\" as \"{}\".",
                            arg_ty.display(),
                            param_ty.display()
                        ),
                    );
                    self.cx.error(
                        arg.span,
                        format!(
                            "Invalid argument for \"{}()\" function: argument {} should be \"{}\" but is \"{}\".",
                            sig.name,
                            i + 1,
                            param_ty.display(),
                            arg_ty.display()
                        ),
                    );
                }
                AssignCheck::IntAsEnum
                    // Probed asymmetry: for arguments, only a constant
                    // integer expression draws the warning.
                    if self.is_const_expr(arg) => {
                        self.cx.warning(
                            arg.span,
                            "(INT_AS_ENUM_WITHOUT_CAST): Integer used when an enum value is expected. If this is intended, cast the integer to the enum type using the \"as\" keyword.".to_string(),
                        );
                    }
                _ => {}
            }
        }
    }

    fn is_const_expr(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Bool(_)
            | ExprKind::Null => true,
            ExprKind::Unary(_, operand) => self.is_const_expr(operand),
            ExprKind::Binary(_, lhs, rhs) => self.is_const_expr(lhs) && self.is_const_expr(rhs),
            ExprKind::Member(recv, _, _) => self.chain_root_is_type(recv),
            ExprKind::Ident(name) => {
                if let Some(id) = self.find_local(name) {
                    return self.locals[id].kind == LocalKind::Const;
                }
                matches!(
                    self.cx.lookup_member(&self.class_key, name),
                    Some(MemberHit::ScriptConst { .. })
                )
            }
            _ => false,
        }
    }

    /// True when a member chain is rooted at a type-like value (a
    /// class, an enum, or `self`) rather than an instance — used only
    /// by the constant-expression test, never by typing.
    fn chain_root_is_type(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Self_ => true,
            ExprKind::Ident(name) => {
                if self.find_local(name).is_some() {
                    return false;
                }
                let project = self.cx.project;
                project.class(name).is_some()
                    || project.native().is_class(name)
                    || project.native().is_builtin(name)
                    || matches!(
                        self.cx.lookup_member(&self.class_key, name),
                        Some(MemberHit::ScriptEnum { .. })
                            | Some(MemberHit::ScriptInnerClass { .. })
                    )
            }
            ExprKind::Member(recv, _, _) => self.chain_root_is_type(recv),
            _ => false,
        }
    }

    fn call(&mut self, callee: &Expr, args: &[Expr]) -> Type {
        match &callee.kind {
            ExprKind::Member(recv, name, _) => {
                // `Class.new()` — construction.
                if name == "new"
                    && let Some(StaticBase::ClassKey(key)) = self.static_base(recv)
                {
                    self.type_args(args);
                    let project = self.cx.project;
                    return if project.native().is_builtin(&key) {
                        Type::Builtin(key)
                    } else {
                        Type::Object(key)
                    };
                }
                let mr = self.member_access(recv, name);
                if let Some(sig) = &mr.script_sig {
                    let sig = sig.clone();
                    self.check_call_args(&sig, args);
                    return sig.ret.clone();
                }
                self.type_args(args);
                mr.native_ret.unwrap_or(Type::Variant)
            }
            ExprKind::Super => {
                // `super(args)`: the base implementation of this function.
                self.type_args(args);
                self.return_ty.clone().unwrap_or(Type::Variant)
            }
            ExprKind::Ident(name) => {
                match name.as_str() {
                    "preload" => {
                        self.type_args(args);
                        return Type::Builtin("Resource".to_string());
                    }
                    "load" => {
                        self.type_args(args);
                        return Type::Variant;
                    }
                    _ => {}
                }
                if let Some(id) = self.find_local(name) {
                    self.locals[id].used_read = true;
                    self.type_args(args);
                    return Type::Variant;
                }
                let key = self.class_key.clone();
                if let Some(hit) = self.cx.lookup_member(&key, name) {
                    match hit {
                        MemberHit::ScriptFunc { sig, .. } => {
                            self.check_call_args(&sig, args);
                            return sig.ret.clone();
                        }
                        MemberHit::NativeMethod { ret, .. } => {
                            self.type_args(args);
                            return ret;
                        }
                        other => {
                            let _ = self.hit_result(other, name);
                            self.type_args(args);
                            return Type::Variant;
                        }
                    }
                }
                let project = self.cx.project;
                let native = project.native();
                if native.is_builtin(name) {
                    self.type_args(args);
                    return native.type_from_api(name);
                }
                if native.is_class(name) || project.class(name).is_some() {
                    self.type_args(args);
                    return Type::Variant;
                }
                if let Some(util) = native.utility(name) {
                    let ret = native.type_from_api(&util.return_type);
                    self.type_args(args);
                    return ret;
                }
                if name == "range" {
                    self.type_args(args);
                    return Type::Builtin("Array".to_string());
                }
                self.cx.error(
                    callee.span,
                    format!("Function \"{name}()\" not found in base self."),
                );
                self.type_args(args);
                Type::Error
            }
            _ => {
                self.expr(callee);
                self.type_args(args);
                Type::Variant
            }
        }
    }
}

fn join_types(a: &Type, b: &Type) -> Type {
    if a == b {
        return a.clone();
    }
    match (a, b) {
        (Type::Error, _) => b.clone(),
        (_, Type::Error) => a.clone(),
        (Type::Int, Type::Float) | (Type::Float, Type::Int) => Type::Float,
        (Type::Enum { .. }, Type::Float) | (Type::Float, Type::Enum { .. }) => Type::Float,
        (Type::Null, Type::Object(o)) | (Type::Object(o), Type::Null) => Type::Object(o.clone()),
        _ => Type::Variant,
    }
}

fn binary_result(op: BinOp, lt: &Type, rt: &Type) -> Type {
    use BinOp::*;
    match op {
        Or | And | Eq | NotEq | Lt | LtEq | Gt | GtEq | In => Type::Bool,
        BitOr | BitXor | BitAnd | Shl | Shr => {
            if lt.is_int_like() && rt.is_int_like() {
                Type::Int
            } else {
                Type::Variant
            }
        }
        Add => match (lt, rt) {
            (Type::Str, Type::Str) => Type::Str,
            (Type::StringName, Type::StringName) => Type::StringName,
            (Type::Builtin(a), Type::Builtin(b)) if a == b => Type::Builtin(a.clone()),
            _ => numeric_result(lt, rt),
        },
        Sub | Mul => match (lt, rt) {
            (Type::Builtin(a), Type::Builtin(b)) if a == b => Type::Builtin(a.clone()),
            (Type::Builtin(a), t) | (t, Type::Builtin(a))
                if matches!(t, Type::Int | Type::Float) =>
            {
                Type::Builtin(a.clone())
            }
            _ => numeric_result(lt, rt),
        },
        Div => match (lt, rt) {
            (Type::Builtin(a), Type::Builtin(b)) if a == b => Type::Builtin(a.clone()),
            (Type::Builtin(a), t) | (t, Type::Builtin(a))
                if matches!(t, Type::Int | Type::Float) =>
            {
                Type::Builtin(a.clone())
            }
            _ => {
                if lt.is_int_like() && rt.is_int_like() {
                    Type::Int
                } else {
                    numeric_result(lt, rt)
                }
            }
        },
        Mod => {
            if lt.is_int_like() && rt.is_int_like() {
                Type::Int
            } else {
                numeric_result(lt, rt)
            }
        }
        Pow => {
            if lt.is_int_like() && rt.is_int_like() {
                Type::Int
            } else {
                numeric_result(lt, rt)
            }
        }
    }
}

fn numeric_result(lt: &Type, rt: &Type) -> Type {
    let numeric = |t: &Type| matches!(t, Type::Int | Type::Float | Type::Enum { .. });
    if !numeric(lt) || !numeric(rt) {
        return Type::Variant;
    }
    if matches!(lt, Type::Float) || matches!(rt, Type::Float) {
        Type::Float
    } else {
        Type::Int
    }
}
