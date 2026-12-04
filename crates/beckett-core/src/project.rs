//! The project model: every parsed file, the `class_name` registry,
//! autoloads, and type resolution in a declaring class's context.
//!
//! Files are parsed once; class *signatures* are stored as written
//! ([`TypeRef`]) and resolved on demand with the declaring class as
//! context, which is what makes short enum names (`Kind`) and inner
//! classes resolve the way the language scopes them.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::ast::{ClassDecl, Member, TypeRef};
use crate::lexer;
use crate::native::NativeDb;
use crate::parser;
use crate::span::{Diagnostic, LineIndex, Span};
use crate::types::Type;

/// Maximum files in one project (Tiger bound; SPEC §3).
pub const PROJECT_FILES_MAX: usize = 4096;

/// One parsed source file.
pub struct FileUnit {
    pub path: PathBuf,
    pub text: String,
    pub line_index: LineIndex,
    pub ast: ClassDecl,
    pub parse_errors: Vec<Diagnostic>,
    /// Display name of the file's root class (its `class_name`, or the
    /// file stem when unnamed).
    pub class_name: String,
}

/// A function signature as written in its declaring class.
#[derive(Debug, Clone)]
pub struct FuncSig {
    pub name: String,
    pub name_span: Span,
    /// 1-based line of the `func` declaration.
    pub decl_line: u32,
    pub params: Vec<(String, Option<TypeRef>)>,
    pub return_ty: Option<TypeRef>,
    pub is_static: bool,
}

/// What a class member name refers to.
#[derive(Debug, Clone)]
pub enum MemberKind {
    Var {
        ty: Option<TypeRef>,
        is_static: bool,
    },
    Const {
        ty: Option<TypeRef>,
    },
    Signal {
        params: Vec<(String, Option<TypeRef>)>,
    },
    Func,
    Enum {
        /// Variant names, in declaration order.
        variants: Vec<String>,
        /// True for a named enum (a type); false for anonymous.
        named: bool,
    },
    InnerClass {
        /// Registry key of the inner class (`Outer.Inner`).
        class_key: String,
    },
}

#[derive(Debug, Clone)]
pub struct MemberInfo {
    pub kind: MemberKind,
    pub name_span: Span,
    /// 1-based declaration line (the SHADOWED_VARIABLE message names it).
    pub decl_line: u32,
}

/// Signature-level view of one class (file root class or inner class).
#[derive(Debug, Clone)]
pub struct ClassInfo {
    /// Registry key: `class_name` or file stem; `Outer.Inner` for inner.
    pub key: String,
    pub path: PathBuf,
    pub extends_ref: Option<TypeRef>,
    pub members: BTreeMap<String, MemberInfo>,
    pub funcs: BTreeMap<String, FuncSig>,
}

/// A whole GDScript project: parsed files + class registry + native db.
pub struct Project {
    native: NativeDb,
    files: Vec<FileUnit>,
    by_path: HashMap<PathBuf, usize>,
    classes: HashMap<String, ClassInfo>,
    /// Autoload name -> registry key of its class.
    autoloads: HashMap<String, String>,
}

impl Project {
    /// Build a project from in-memory sources. `project_godot` is the
    /// text of the project's `project.godot`, if any (autoloads are
    /// read from it). Paths are used as given; `res://` autoload paths
    /// resolve against the longest common directory of the sources.
    pub fn from_sources(
        native: NativeDb,
        sources: Vec<(PathBuf, String)>,
        project_godot: Option<&str>,
    ) -> Project {
        let mut files = Vec::new();
        let mut by_path = HashMap::new();
        for (path, text) in sources.into_iter().take(PROJECT_FILES_MAX) {
            let tokens = lexer::lex(&text);
            let line_index = LineIndex::new(&text);
            let out = parser::parse(tokens, &line_index);
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let class_name = out
                .class
                .class_name
                .as_ref()
                .map(|(n, _)| n.clone())
                .unwrap_or(stem);
            by_path.insert(path.clone(), files.len());
            files.push(FileUnit {
                path,
                text,
                line_index,
                ast: out.class,
                parse_errors: out.errors,
                class_name,
            });
        }
        let mut classes: HashMap<String, ClassInfo> = HashMap::new();
        for f in &files {
            register_class(&mut classes, &f.class_name, &f.path, &f.ast, &f.line_index);
        }
        // Autoloads: name -> file, resolved by suffix match on res:// path.
        let mut autoloads = HashMap::new();
        if let Some(godot) = project_godot {
            for (name, res_path) in parse_autoloads(godot) {
                let rel = res_path.trim_start_matches("res://");
                let found = files
                    .iter()
                    .find(|f| f.path.ends_with(rel) || f.path.to_string_lossy().ends_with(rel));
                if let Some(f) = found {
                    autoloads.insert(name, f.class_name.clone());
                }
            }
        }
        Project {
            native,
            files,
            by_path,
            classes,
            autoloads,
        }
    }

    /// Load a project from a directory tree: every `.gd` file under
    /// `root` (bounded, sorted), plus `project.godot` at the root.
    pub fn from_dir(native: NativeDb, root: &Path) -> std::io::Result<Project> {
        let mut paths = Vec::new();
        collect_gd_files(root, &mut paths);
        paths.sort();
        paths.truncate(PROJECT_FILES_MAX);
        let mut sources = Vec::new();
        for p in paths {
            match std::fs::read_to_string(&p) {
                Ok(text) if text.len() <= lexer::SOURCE_BYTES_MAX => sources.push((p, text)),
                _ => continue,
            }
        }
        let godot_path = root.join("project.godot");
        let godot = std::fs::read_to_string(&godot_path).ok();
        Ok(Project::from_sources(native, sources, godot.as_deref()))
    }

    pub fn native(&self) -> &NativeDb {
        &self.native
    }

    pub fn files(&self) -> &[FileUnit] {
        &self.files
    }

    pub fn file(&self, path: &Path) -> Option<&FileUnit> {
        self.by_path.get(path).map(|&i| &self.files[i])
    }

    pub fn class(&self, key: &str) -> Option<&ClassInfo> {
        self.classes.get(key)
    }

    pub fn class_keys(&self) -> impl Iterator<Item = &String> {
        self.classes.keys()
    }

    pub fn autoload_class(&self, name: &str) -> Option<&str> {
        self.autoloads.get(name).map(|s| s.as_str())
    }

    /// Resolve a written type in the context of the class that wrote it
    /// (`ctx` = that class's registry key, when known).
    pub fn resolve_type(&self, tref: &TypeRef, ctx: Option<&str>) -> Type {
        if tref.path.is_empty() {
            return Type::Variant;
        }
        // Generic container forms.
        if tref.path.len() == 1 {
            match tref.path[0].as_str() {
                "void" => return Type::Void,
                "bool" => return Type::Bool,
                "int" => return Type::Int,
                "float" => return Type::Float,
                "String" => return Type::Str,
                "StringName" => return Type::StringName,
                "NodePath" => return Type::NodePath,
                "Array" => {
                    return match tref.args.first() {
                        Some(inner) => Type::ArrayOf(Box::new(self.resolve_type(inner, ctx))),
                        None => Type::Builtin("Array".to_string()),
                    };
                }
                "Dictionary" => return Type::Builtin("Dictionary".to_string()),
                "Callable" => return Type::Builtin("Callable".to_string()),
                "Signal" => return Type::Builtin("Signal".to_string()),
                "Variant" => return Type::Variant,
                _ => {}
            }
        }
        // Dotted path: Class.Enum, Class.InnerClass, Outer.Inner.Enum…
        if tref.path.len() >= 2 {
            let head = &tref.path[0];
            let tail = &tref.path[tref.path.len() - 1];
            // Enum of a native class (FileAccess.ModeFlags).
            if self.native.is_class(head) && self.native.class_enum(head, tail) {
                return Type::Enum {
                    owner: Some(head.clone()),
                    name: tail.clone(),
                };
            }
            if self.native.global_enum(head) && tref.path.len() == 2 {
                return Type::Variant;
            }
            // Script class / inner class.
            let dotted = tref.path.join(".");
            if self.classes.contains_key(&dotted) {
                return Type::Object(dotted);
            }
            // Enum of a script class: last element an enum of the class
            // named by the rest.
            let owner = tref.path[..tref.path.len() - 1].join(".");
            if let Some(ci) = self.classes.get(&owner)
                && let Some(mi) = ci.members.get(tail)
                && matches!(mi.kind, MemberKind::Enum { named: true, .. })
            {
                return Type::Enum {
                    owner: Some(owner),
                    name: tail.clone(),
                };
            }
            return Type::Variant;
        }
        let name = &tref.path[0];
        // An enum of the context class, by short name.
        if let Some(ctx_key) = ctx {
            if let Some(ci) = self.find_class_in_chain(ctx_key, name) {
                let _ = ci;
            }
            if let Some(ci) = self.classes.get(ctx_key)
                && let Some(mi) = ci.members.get(name)
                && matches!(mi.kind, MemberKind::Enum { named: true, .. })
            {
                return Type::Enum {
                    owner: Some(ctx_key.to_string()),
                    name: name.clone(),
                };
            }
        }
        if self.native.is_builtin(name) {
            return Type::Builtin(name.clone());
        }
        if self.native.is_class(name) {
            return Type::Object(name.clone());
        }
        if self.classes.contains_key(name) {
            return Type::Object(name.clone());
        }
        if self.native.global_enum(name) {
            return Type::Enum {
                owner: None,
                name: name.clone(),
            };
        }
        Type::Variant
    }

    fn find_class_in_chain(&self, _ctx_key: &str, _name: &str) -> Option<&ClassInfo> {
        None
    }

    /// The registry key a class's `extends` points at, when it names a
    /// script class; `None` for native or unresolved bases.
    pub fn script_base_key(&self, ci: &ClassInfo) -> Option<String> {
        let tref = ci.extends_ref.as_ref()?;
        match self.resolve_type(tref, Some(&ci.key)) {
            Type::Object(name) if self.classes.contains_key(&name) => Some(name),
            _ => None,
        }
    }

    /// The native root of a class's extends chain, when it has one.
    pub fn native_base(&self, ci: &ClassInfo) -> Option<String> {
        let mut cur = Some(ci.clone());
        let mut guard = 0usize;
        while let Some(c) = cur {
            guard += 1;
            if guard > 64 {
                return None;
            }
            let tref = c.extends_ref.as_ref()?;
            match self.resolve_type(tref, Some(&c.key)) {
                Type::Object(name) => {
                    if self.native.is_class(&name) {
                        return Some(name);
                    }
                    cur = self.classes.get(&name).cloned();
                }
                _ => return None,
            }
        }
        None
    }
}

fn collect_gd_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_gd_files(&path, out);
        } else if path.extension().map(|e| e == "gd").unwrap_or(false) {
            out.push(path);
        }
        if out.len() > PROJECT_FILES_MAX {
            return;
        }
    }
}

/// Register a class and (recursively) its inner classes.
fn register_class(
    classes: &mut HashMap<String, ClassInfo>,
    key: &str,
    path: &Path,
    decl: &ClassDecl,
    line_index: &LineIndex,
) {
    let mut members = BTreeMap::new();
    let mut funcs = BTreeMap::new();
    for m in &decl.members {
        match m {
            Member::Var {
                name,
                name_span,
                ty,
                is_static,
                ..
            } => {
                members.insert(
                    name.clone(),
                    MemberInfo {
                        kind: MemberKind::Var {
                            ty: ty.clone(),
                            is_static: *is_static,
                        },
                        name_span: *name_span,
                        decl_line: line_index.position(name_span.start).0 + 1,
                    },
                );
            }
            Member::Const {
                name,
                name_span,
                ty,
                ..
            } => {
                members.insert(
                    name.clone(),
                    MemberInfo {
                        kind: MemberKind::Const { ty: ty.clone() },
                        name_span: *name_span,
                        decl_line: line_index.position(name_span.start).0 + 1,
                    },
                );
            }
            Member::Signal {
                name,
                name_span,
                params,
                ..
            } => {
                members.insert(
                    name.clone(),
                    MemberInfo {
                        kind: MemberKind::Signal {
                            params: params
                                .iter()
                                .map(|p| (p.name.clone(), p.ty.clone()))
                                .collect(),
                        },
                        name_span: *name_span,
                        decl_line: line_index.position(name_span.start).0 + 1,
                    },
                );
            }
            Member::Enum {
                name,
                name_span,
                variants,
                ..
            } => {
                if let Some(en) = name {
                    members.insert(
                        en.clone(),
                        MemberInfo {
                            kind: MemberKind::Enum {
                                variants: variants.iter().map(|(v, _, _)| v.clone()).collect(),
                                named: true,
                            },
                            name_span: *name_span,
                            decl_line: line_index.position(name_span.start).0 + 1,
                        },
                    );
                } else {
                    // Anonymous enum: variants enter the class namespace
                    // as int constants.
                    for (v, vspan, _) in variants {
                        members.insert(
                            v.clone(),
                            MemberInfo {
                                kind: MemberKind::Const { ty: None },
                                name_span: *vspan,
                                decl_line: line_index.position(vspan.start).0 + 1,
                            },
                        );
                    }
                }
            }
            Member::Func(f) => {
                members.insert(
                    f.name.clone(),
                    MemberInfo {
                        kind: MemberKind::Func,
                        name_span: f.name_span,
                        decl_line: line_index.position(f.name_span.start).0 + 1,
                    },
                );
                funcs.insert(
                    f.name.clone(),
                    FuncSig {
                        name: f.name.clone(),
                        name_span: f.name_span,
                        decl_line: line_index.position(f.name_span.start).0 + 1,
                        params: f
                            .params
                            .iter()
                            .map(|p| (p.name.clone(), p.ty.clone()))
                            .collect(),
                        return_ty: f.return_ty.clone(),
                        is_static: f.is_static,
                    },
                );
            }
            Member::InnerClass {
                name,
                name_span,
                decl: inner,
                ..
            } => {
                let inner_key = format!("{key}.{name}");
                members.insert(
                    name.clone(),
                    MemberInfo {
                        kind: MemberKind::InnerClass {
                            class_key: inner_key.clone(),
                        },
                        name_span: *name_span,
                        decl_line: line_index.position(name_span.start).0 + 1,
                    },
                );
                register_class(classes, &inner_key, path, inner, line_index);
            }
        }
    }
    classes.insert(
        key.to_string(),
        ClassInfo {
            key: key.to_string(),
            path: path.to_path_buf(),
            extends_ref: decl.extends.clone(),
            members,
            funcs,
        },
    );
}

/// Parse `[autoload]` entries from project.godot text:
/// `Name="*res://path.gd"` (the `*` marks enabled).
fn parse_autoloads(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = line == "[autoload]";
            continue;
        }
        if !in_section || line.is_empty() || line.starts_with(';') {
            continue;
        }
        if let Some((name, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('"').trim_start_matches('*');
            out.push((name.trim().to_string(), value.to_string()));
        }
    }
    out
}
