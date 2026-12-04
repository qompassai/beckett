//! Typed syntax tree for the censused GDScript subset (SPEC §2.2).
//! Every node carries a [`Span`]; the analyzer never re-reads source text.

use crate::span::Span;

/// A type as written: dotted path plus optional generic arguments,
/// e.g. `Array[int]`, `Dictionary`, `FileAccess.ModeFlags`.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeRef {
    pub path: Vec<String>,
    pub args: Vec<TypeRef>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub name_span: Span,
    pub ty: Option<TypeRef>,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FuncDecl {
    pub name: String,
    pub name_span: Span,
    pub params: Vec<Param>,
    pub return_ty: Option<TypeRef>,
    pub body: Vec<Stmt>,
    pub is_static: bool,
    pub annotations: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Member {
    Signal {
        name: String,
        name_span: Span,
        params: Vec<Param>,
        span: Span,
    },
    Enum {
        /// `None` for an anonymous enum (its values live in the class
        /// namespace and its type is `int`).
        name: Option<String>,
        name_span: Span,
        variants: Vec<(String, Span, Option<Expr>)>,
        span: Span,
    },
    Const {
        name: String,
        name_span: Span,
        ty: Option<TypeRef>,
        value: Expr,
        span: Span,
    },
    Var {
        name: String,
        name_span: Span,
        ty: Option<TypeRef>,
        init: Option<Expr>,
        /// `set(param): body` / `get: body` accessor bodies, when present.
        setter: Option<Box<FuncDecl>>,
        getter: Option<Box<FuncDecl>>,
        is_static: bool,
        annotations: Vec<String>,
        span: Span,
    },
    Func(FuncDecl),
    InnerClass {
        name: String,
        name_span: Span,
        decl: Box<ClassDecl>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassDecl {
    pub class_name: Option<(String, Span)>,
    pub extends: Option<TypeRef>,
    pub members: Vec<Member>,
    pub annotations: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    VarDecl {
        name: String,
        name_span: Span,
        ty: Option<TypeRef>,
        init: Option<Expr>,
        /// True when declared with `:=` (hard inference); a plain `=`
        /// declaration does not lock the type (probed, SPEC 5.3).
        inferred: bool,
        /// Whole declaration statement (the UNUSED_VARIABLE range).
        span: Span,
    },
    ConstDecl {
        name: String,
        name_span: Span,
        ty: Option<TypeRef>,
        value: Expr,
        span: Span,
    },
    Expr(Expr),
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        elifs: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    For {
        var: String,
        var_span: Span,
        var_ty: Option<TypeRef>,
        iter: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    Match {
        subject: Expr,
        arms: Vec<MatchArm>,
        span: Span,
    },
    Return {
        value: Option<Expr>,
        span: Span,
    },
    Break(Span),
    Continue(Span),
    Pass(Span),
    Assert {
        cond: Expr,
        message: Option<Expr>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub patterns: Vec<Pattern>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Wildcard(Span),
    /// A name bound by the match (does not resolve outward).
    Binding(String, Span),
    /// Literal or constant-expression pattern.
    Literal(Expr),
    /// Any other expression pattern (enum access, member, call-free).
    Expr(Expr),
    Array(Vec<Pattern>, Span),
    Dict(Vec<(Pattern, Pattern)>, Span),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
    In,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Str(String),
    StringName(String),
    Bool(bool),
    Null,
    Ident(String),
    Self_,
    Super,
    NodePath(String),
    UniqueNode(String),
    Array(Vec<Expr>),
    Dict(Vec<(Expr, Expr)>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// (condition, value_if_true, value_if_false)
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    /// (receiver, member name, member name span)
    Member(Box<Expr>, String, Span),
    Index(Box<Expr>, Box<Expr>),
    Await(Box<Expr>),
    Lambda(Box<LambdaDecl>),
    Cast(Box<Expr>, TypeRef),
    Is(Box<Expr>, TypeRef),
}

/// A lambda: `func(params) -> Type: body`. The body is either a single
/// expression (stored as a one-statement synthetic body is *not* used;
/// `expr_body` keeps it distinct) or a statement suite.
#[derive(Debug, Clone, PartialEq)]
pub struct LambdaDecl {
    pub params: Vec<Param>,
    pub return_ty: Option<TypeRef>,
    pub expr_body: Option<Expr>,
    pub stmt_body: Vec<Stmt>,
    pub span: Span,
}
