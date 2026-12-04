//! Recursive-descent parser for the censused GDScript subset (SPEC §2.2),
//! producing the AST in [`crate::ast`] plus parse diagnostics.
//!
//! Error handling: a parse error is recorded and the parser recovers at
//! the next statement/member boundary. Exact engine parser message
//! strings are a named later tranche (SPEC §5.1 tolerance); messages
//! here are descriptive and always severity-1.

use crate::ast::*;
use crate::lexer::{Tok, Token};
use crate::span::{Diagnostic, LineIndex, Span};

/// Maximum expression recursion depth (Tiger bound).
const EXPR_DEPTH_MAX: usize = 200;
/// Maximum block nesting depth (Tiger bound).
const BLOCK_DEPTH_MAX: usize = 100;

pub struct ParseOutput {
    pub class: ClassDecl,
    pub errors: Vec<Diagnostic>,
}

pub fn parse(tokens: Vec<Token>, lines: &LineIndex) -> ParseOutput {
    let mut p = Parser {
        toks: tokens,
        pos: 0,
        errors: Vec::new(),
        expr_depth: 0,
        block_depth: 0,
        flat_depth: 0,
        lines: lines.clone(),
    };
    let class = p.parse_file();
    ParseOutput {
        class,
        errors: p.errors,
    }
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    errors: Vec<Diagnostic>,
    expr_depth: usize,
    block_depth: usize,
    /// >0 while parsing a flat (in-bracket) suite.
    flat_depth: usize,
    /// Source line index, used only to delimit suites inside
    /// brackets (where the lexer suppresses Newline/Indent).
    lines: LineIndex,
}

impl Parser {
    // ---------- token cursor ----------

    fn peek(&self) -> &Tok {
        &self.toks[self.pos.min(self.toks.len() - 1)].kind
    }

    fn peek_at(&self, n: usize) -> &Tok {
        let i = (self.pos + n).min(self.toks.len() - 1);
        &self.toks[i].kind
    }

    fn span(&self) -> Span {
        self.toks[self.pos.min(self.toks.len() - 1)].span
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek(), Tok::Eof)
    }

    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos.min(self.toks.len() - 1)].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, kind: &Tok) -> bool {
        if self.peek() == kind {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat_ident(&mut self, name: &str) -> bool {
        if matches!(self.peek(), Tok::Ident(n) if n == name) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn peek_ident(&self, name: &str) -> bool {
        matches!(self.peek(), Tok::Ident(n) if n == name)
    }

    fn expect(&mut self, kind: &Tok, what: &str) -> bool {
        if self.eat(kind) {
            true
        } else {
            let sp = self.span();
            self.error(sp, format!("Expected {what}."));
            false
        }
    }

    fn error(&mut self, span: Span, message: String) {
        self.errors.push(Diagnostic::error(span, message));
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Tok::Newline) {
            self.bump();
        }
    }

    /// Skip to just past the next Newline at the current nesting, or EOF.
    fn recover_to_newline(&mut self) {
        while !self.at_eof() {
            if matches!(self.peek(), Tok::Newline) {
                self.bump();
                return;
            }
            if matches!(self.peek(), Tok::Dedent) {
                return;
            }
            self.bump();
        }
    }

    // ---------- file / class level ----------

    fn parse_file(&mut self) -> ClassDecl {
        let start = self.span();
        let mut class_name = None;
        let mut extends = None;
        let mut annotations: Vec<String> = Vec::new();
        let mut members = Vec::new();
        loop {
            self.skip_newlines();
            if self.at_eof() {
                break;
            }
            if let Tok::Annotation(name) = self.peek().clone() {
                annotations.push(name);
                self.bump();
                continue;
            }
            if self.peek_ident("class_name") {
                self.bump();
                if let Tok::Ident(name) = self.peek().clone() {
                    let sp = self.span();
                    class_name = Some((name, sp));
                    self.bump();
                } else {
                    let sp = self.span();
                    self.error(
                        sp,
                        "Expected a class name after \"class_name\".".to_string(),
                    );
                }
                continue;
            }
            if self.peek_ident("extends") {
                self.bump();
                extends = Some(self.parse_type_ref());
                continue;
            }
            match self.parse_member(&mut annotations) {
                Some(m) => members.push(m),
                None => {
                    if self.at_eof() {
                        break;
                    }
                    self.recover_to_newline();
                }
            }
        }
        ClassDecl {
            class_name,
            extends,
            members,
            annotations,
            span: start.join(self.span()),
        }
    }

    /// Parse the member list of an indented inner-class body.
    fn parse_member_list(&mut self) -> Vec<Member> {
        let mut members = Vec::new();
        let mut annotations: Vec<String> = Vec::new();
        loop {
            self.skip_newlines();
            if self.at_eof() || matches!(self.peek(), Tok::Dedent) {
                break;
            }
            if let Tok::Annotation(name) = self.peek().clone() {
                annotations.push(name);
                self.bump();
                continue;
            }
            match self.parse_member(&mut annotations) {
                Some(m) => members.push(m),
                None => {
                    if self.at_eof() || matches!(self.peek(), Tok::Dedent) {
                        break;
                    }
                    self.recover_to_newline();
                }
            }
        }
        members
    }

    fn parse_member(&mut self, annotations: &mut Vec<String>) -> Option<Member> {
        let start = self.span();
        let mut anns = std::mem::take(annotations);
        // Annotations may also sit directly on the member line.
        while let Tok::Annotation(name) = self.peek().clone() {
            anns.push(name);
            self.bump();
        }
        let is_static = self.eat_ident("static");
        if self.peek_ident("func") {
            let mut f = self.parse_func_decl(is_static, anns)?;
            f.span = start.join(f.span);
            return Some(Member::Func(f));
        }
        if is_static && self.peek_ident("var") {
            return self.parse_var_member(true, anns, start);
        }
        if self.peek_ident("var") {
            return self.parse_var_member(false, anns, start);
        }
        if self.peek_ident("const") {
            self.bump();
            let (name, name_span) = self.parse_name("constant")?;
            let ty = if self.eat(&Tok::Colon) {
                Some(self.parse_type_ref())
            } else {
                None
            };
            self.expect(&Tok::Eq, "\"=\" in constant declaration");
            let value = self.parse_expr()?;
            return Some(Member::Const {
                name,
                name_span,
                ty,
                value,
                span: start.join(self.span()),
            });
        }
        if self.peek_ident("signal") {
            self.bump();
            let (name, name_span) = self.parse_name("signal")?;
            let params = if matches!(self.peek(), Tok::LParen) {
                self.parse_params()
            } else {
                Vec::new()
            };
            return Some(Member::Signal {
                name,
                name_span,
                params,
                span: start.join(self.span()),
            });
        }
        if self.peek_ident("enum") {
            return self.parse_enum_member(start);
        }
        if self.peek_ident("class") {
            self.bump();
            let (name, name_span) = self.parse_name("class")?;
            let mut inner_extends = None;
            if self.eat_ident("extends") {
                inner_extends = Some(self.parse_type_ref());
            }
            self.expect(&Tok::Colon, "\":\" after class header");
            let body = self.parse_indented_members();
            let span = start.join(self.span());
            return Some(Member::InnerClass {
                name,
                name_span,
                decl: Box::new(ClassDecl {
                    class_name: None,
                    extends: inner_extends,
                    members: body,
                    annotations: anns,
                    span,
                }),
                span,
            });
        }
        if self.peek_ident("extends") {
            // `extends` after members (unusual order): attach by ignoring;
            // the file-level loop owns it, so signal "not a member".
            return None;
        }
        let sp = self.span();
        self.error(sp, "Expected a class member declaration.".to_string());
        None
    }

    fn parse_indented_members(&mut self) -> Vec<Member> {
        self.skip_newlines();
        if !self.eat(&Tok::Indent) {
            let sp = self.span();
            self.error(sp, "Expected an indented block.".to_string());
            return Vec::new();
        }
        let members = self.parse_member_list();
        self.eat(&Tok::Dedent);
        members
    }

    fn parse_var_member(
        &mut self,
        is_static: bool,
        anns: Vec<String>,
        start: Span,
    ) -> Option<Member> {
        self.bump(); // `var`
        let (name, name_span) = self.parse_name("variable")?;
        // `var name:` + newline = accessor block with no type annotation;
        // `var name: Type` = typed. Decide before consuming the colon.
        let bare_colon =
            matches!(self.peek(), Tok::Colon) && matches!(self.peek_at(1), Tok::Newline);
        let ty = if !bare_colon && self.eat(&Tok::Colon) {
            Some(self.parse_type_ref())
        } else {
            None
        };
        let init = if self.eat(&Tok::Eq) || self.eat(&Tok::ColonEq) {
            Some(self.parse_expr()?)
        } else {
            None
        };
        // Accessor block: `:` then an indented set/get suite.
        let mut setter = None;
        let mut getter = None;
        if matches!(self.peek(), Tok::Colon) {
            self.bump();
            self.skip_newlines();
            if self.eat(&Tok::Indent) {
                loop {
                    self.skip_newlines();
                    if self.at_eof() || matches!(self.peek(), Tok::Dedent) {
                        break;
                    }
                    if self.peek_ident("set") {
                        self.bump();
                        let params = if matches!(self.peek(), Tok::LParen) {
                            self.parse_params()
                        } else {
                            Vec::new()
                        };
                        if self.eat(&Tok::Eq) {
                            // `set = some_function` — referenced, not a body.
                            let _ = self.parse_expr();
                        } else {
                            self.expect(&Tok::Colon, "\":\" after setter header");
                            let body = self.parse_suite();
                            setter = Some(Box::new(FuncDecl {
                                name: "<setter>".to_string(),
                                name_span,
                                params,
                                return_ty: None,
                                body,
                                is_static: false,
                                annotations: Vec::new(),
                                span: name_span,
                            }));
                        }
                    } else if self.peek_ident("get") {
                        self.bump();
                        if self.eat(&Tok::Eq) {
                            let _ = self.parse_expr();
                        } else {
                            self.expect(&Tok::Colon, "\":\" after getter header");
                            let body = self.parse_suite();
                            getter = Some(Box::new(FuncDecl {
                                name: "<getter>".to_string(),
                                name_span,
                                params: Vec::new(),
                                return_ty: ty.clone(),
                                body,
                                is_static: false,
                                annotations: Vec::new(),
                                span: name_span,
                            }));
                        }
                    } else {
                        self.recover_to_newline();
                    }
                }
                self.eat(&Tok::Dedent);
            }
        }
        Some(Member::Var {
            name,
            name_span,
            ty,
            init,
            setter,
            getter,
            is_static,
            annotations: anns,
            span: start.join(self.span()),
        })
    }

    fn parse_enum_member(&mut self, start: Span) -> Option<Member> {
        self.bump(); // `enum`
        let (name, name_span) = if matches!(self.peek(), Tok::Ident(_)) {
            let (n, s) = self.parse_name("enum")?;
            (Some(n), s)
        } else {
            (None, start)
        };
        self.expect(&Tok::LBrace, "\"{\" in enum declaration");
        let mut variants = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(&Tok::RBrace) || self.at_eof() {
                break;
            }
            match self.peek().clone() {
                Tok::Ident(vname) => {
                    let vspan = self.span();
                    self.bump();
                    let value = if self.eat(&Tok::Eq) {
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    variants.push((vname, vspan, value));
                }
                _ => {
                    let sp = self.span();
                    self.error(sp, "Expected an enum element name.".to_string());
                    self.bump();
                }
            }
            if !self.eat(&Tok::Comma) {
                self.skip_newlines();
                if !self.eat(&Tok::RBrace) {
                    // tolerate a missing comma before the next element
                    if !matches!(self.peek(), Tok::Ident(_)) {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        Some(Member::Enum {
            name,
            name_span,
            variants,
            span: start.join(self.span()),
        })
    }

    fn parse_name(&mut self, what: &str) -> Option<(String, Span)> {
        match self.peek().clone() {
            Tok::Ident(name) => {
                let sp = self.span();
                self.bump();
                Some((name, sp))
            }
            _ => {
                let sp = self.span();
                self.error(sp, format!("Expected a {what} name."));
                None
            }
        }
    }

    fn parse_func_decl(&mut self, is_static: bool, anns: Vec<String>) -> Option<FuncDecl> {
        let start = self.span();
        self.bump(); // `func`
        let (name, name_span) = self.parse_name("function")?;
        let params = self.parse_params();
        let return_ty = if self.eat(&Tok::Arrow) {
            Some(self.parse_type_ref())
        } else {
            None
        };
        self.expect(&Tok::Colon, "\":\" after function header");
        let body = self.parse_suite();
        Some(FuncDecl {
            name,
            name_span,
            params,
            return_ty,
            body,
            is_static,
            annotations: anns,
            span: start.join(self.span()),
        })
    }

    fn parse_params(&mut self) -> Vec<Param> {
        let mut params = Vec::new();
        if !self.eat(&Tok::LParen) {
            let sp = self.span();
            self.error(sp, "Expected \"(\" in parameter list.".to_string());
            return params;
        }
        loop {
            if self.eat(&Tok::RParen) || self.at_eof() {
                break;
            }
            let pstart = self.span();
            match self.peek().clone() {
                Tok::Ident(name) => {
                    let name_span = self.span();
                    self.bump();
                    let ty = if self.eat(&Tok::Colon) {
                        Some(self.parse_type_ref())
                    } else {
                        None
                    };
                    let default = if self.eat(&Tok::Eq) {
                        self.parse_expr()
                    } else {
                        None
                    };
                    params.push(Param {
                        name,
                        name_span,
                        ty,
                        default,
                        span: pstart.join(self.span()),
                    });
                }
                _ => {
                    let sp = self.span();
                    self.error(sp, "Expected a parameter name.".to_string());
                    self.bump();
                }
            }
            if !self.eat(&Tok::Comma) {
                if self.eat(&Tok::RParen) {
                    break;
                }
                if self.at_eof() {
                    break;
                }
            }
        }
        params
    }

    fn parse_type_ref(&mut self) -> TypeRef {
        let start = self.span();
        let mut path = Vec::new();
        match self.peek().clone() {
            Tok::Ident(name) => {
                path.push(name);
                self.bump();
            }
            _ => {
                let sp = self.span();
                self.error(sp, "Expected a type name.".to_string());
                return TypeRef {
                    path,
                    args: Vec::new(),
                    span: start,
                };
            }
        }
        while self.eat(&Tok::Dot) {
            match self.peek().clone() {
                Tok::Ident(name) => {
                    path.push(name);
                    self.bump();
                }
                _ => break,
            }
        }
        let mut args = Vec::new();
        if self.eat(&Tok::LBracket) {
            loop {
                args.push(self.parse_type_ref());
                if self.eat(&Tok::Comma) {
                    continue;
                }
                self.expect(&Tok::RBracket, "\"]\" after type arguments");
                break;
            }
        }
        TypeRef {
            path,
            args,
            span: start.join(self.span()),
        }
    }

    // ---------- suites and statements ----------

    /// Parse a suite: the body after a `:`. Either an indented block or
    /// same-line statements separated by `;`.
    /// (line, column) of the token at `idx`, via the line index.
    fn line_col_at(&self, idx: usize) -> (u32, u32) {
        let tok = &self.toks[idx.min(self.toks.len() - 1)];
        self.lines.position(tok.span.start)
    }

    /// True when the next token starts on a later source line than
    /// the last consumed token - the signature of a suite inside
    /// brackets (e.g. a lambda body in a call's argument list).
    fn peek_starts_later_line(&self) -> bool {
        if self.pos == 0 || self.pos >= self.toks.len() {
            return false;
        }
        if matches!(
            self.peek(),
            Tok::Newline | Tok::Indent | Tok::Dedent | Tok::Eof
        ) {
            return false;
        }
        self.line_col_at(self.pos).0 > self.line_col_at(self.pos - 1).0
    }

    /// A suite inside brackets: the lexer suppresses Newline/Indent
    /// there, so statements are delimited by source lines. The
    /// suite's statements share one start column; a different
    /// column or an expression-resuming token ends the suite.
    /// Nested suites recurse through parse_stmt.
    fn parse_flat_suite(&mut self) -> Vec<Stmt> {
        self.flat_depth += 1;
        let mut stmts = Vec::new();
        let mut suite_col: Option<u32> = None;
        loop {
            if self.at_eof()
                || matches!(
                    self.peek(),
                    Tok::Comma | Tok::RParen | Tok::RBracket | Tok::RBrace | Tok::Dedent
                )
            {
                break;
            }
            let (_, col) = self.line_col_at(self.pos);
            match suite_col {
                None => suite_col = Some(col),
                Some(c) => {
                    if col != c {
                        break;
                    }
                }
            }
            let before = self.pos;
            match self.parse_stmt() {
                Some(s) => stmts.push(s),
                None => break,
            }
            if self.pos == before {
                // No progress: never spin.
                break;
            }
            while self.eat(&Tok::Semicolon) {
                match self.parse_stmt() {
                    Some(s) => stmts.push(s),
                    None => break,
                }
            }
        }
        self.flat_depth -= 1;
        stmts
    }

    fn parse_suite(&mut self) -> Vec<Stmt> {
        if self.block_depth >= BLOCK_DEPTH_MAX {
            let sp = self.span();
            self.error(sp, "Block nesting is too deep.".to_string());
            return Vec::new();
        }
        self.block_depth += 1;
        let body = if matches!(self.peek(), Tok::Newline) {
            self.bump();
            if self.eat(&Tok::Indent) {
                let stmts = self.parse_block();
                self.eat(&Tok::Dedent);
                stmts
            } else {
                let sp = self.span();
                self.error(sp, "Expected an indented block.".to_string());
                Vec::new()
            }
        } else if self.peek_starts_later_line() {
            self.parse_flat_suite()
        } else {
            // Same-line suite: statements until Newline.
            let mut stmts = Vec::new();
            while let Some(s) = self.parse_stmt() {
                stmts.push(s);
                if !self.eat(&Tok::Semicolon) {
                    break;
                }
            }
            stmts
        };
        self.block_depth -= 1;
        body
    }

    /// Parse statements until Dedent/Eof (the caller consumed Indent).
    fn parse_block(&mut self) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        loop {
            self.skip_newlines();
            if self.at_eof() || matches!(self.peek(), Tok::Dedent) {
                break;
            }
            match self.parse_stmt() {
                Some(s) => stmts.push(s),
                None => {
                    if self.at_eof() || matches!(self.peek(), Tok::Dedent) {
                        break;
                    }
                    self.recover_to_newline();
                }
            }
            // Same-line separators.
            while self.eat(&Tok::Semicolon) {
                self.skip_newlines();
                if self.at_eof() || matches!(self.peek(), Tok::Dedent) {
                    break;
                }
                match self.parse_stmt() {
                    Some(s) => stmts.push(s),
                    None => break,
                }
            }
        }
        stmts
    }

    /// Lookahead: are the tokens after any newlines `elif`/`else`?
    fn peek_past_newlines_is(&self, word: &str) -> bool {
        let mut i = self.pos;
        while i < self.toks.len() && matches!(self.toks[i].kind, Tok::Newline) {
            i += 1;
        }
        matches!(&self.toks[i.min(self.toks.len()-1)].kind, Tok::Ident(n) if n == word)
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        let start = self.span();
        if self.peek_ident("var") {
            self.bump();
            let (name, name_span) = self.parse_name("variable")?;
            let ty = if self.eat(&Tok::Colon) {
                Some(self.parse_type_ref())
            } else {
                None
            };
            let mut inferred = false;
            let init = if self.eat(&Tok::ColonEq) {
                inferred = true;
                Some(self.parse_expr()?)
            } else if self.eat(&Tok::Eq) {
                Some(self.parse_expr()?)
            } else {
                None
            };
            // Local property accessors are not valid; nothing follows.
            return Some(Stmt::VarDecl {
                name,
                name_span,
                ty,
                init,
                inferred,
                span: start.join(self.prev_span()),
            });
        }
        if self.peek_ident("const") {
            self.bump();
            let (name, name_span) = self.parse_name("constant")?;
            let ty = if self.eat(&Tok::Colon) {
                Some(self.parse_type_ref())
            } else {
                None
            };
            self.expect(&Tok::Eq, "\"=\" in constant declaration");
            let value = self.parse_expr()?;
            return Some(Stmt::ConstDecl {
                name,
                name_span,
                ty,
                value,
                span: start.join(self.prev_span()),
            });
        }
        if self.peek_ident("if") {
            return self.parse_if();
        }
        if self.peek_ident("while") {
            self.bump();
            let cond = self.parse_expr()?;
            self.expect(&Tok::Colon, "\":\" after while condition");
            let body = self.parse_suite();
            return Some(Stmt::While {
                cond,
                body,
                span: start.join(self.prev_span()),
            });
        }
        if self.peek_ident("for") {
            self.bump();
            let (var, var_span) = self.parse_name("loop variable")?;
            let var_ty = if self.eat(&Tok::Colon) {
                Some(self.parse_type_ref())
            } else {
                None
            };
            if !self.eat_ident("in") {
                let sp = self.span();
                self.error(sp, "Expected \"in\" in for statement.".to_string());
            }
            let iter = self.parse_expr()?;
            self.expect(&Tok::Colon, "\":\" after for header");
            let body = self.parse_suite();
            return Some(Stmt::For {
                var,
                var_span,
                var_ty,
                iter,
                body,
                span: start.join(self.prev_span()),
            });
        }
        if self.peek_ident("match") {
            return self.parse_match();
        }
        if self.peek_ident("return") {
            self.bump();
            let value = if matches!(
                self.peek(),
                Tok::Newline | Tok::Semicolon | Tok::Dedent | Tok::Eof
            ) {
                None
            } else {
                self.parse_expr()
            };
            return Some(Stmt::Return {
                value,
                span: start.join(self.prev_span()),
            });
        }
        if self.peek_ident("break") {
            self.bump();
            return Some(Stmt::Break(start));
        }
        if self.peek_ident("continue") {
            self.bump();
            return Some(Stmt::Continue(start));
        }
        if self.peek_ident("pass") {
            self.bump();
            return Some(Stmt::Pass(start));
        }
        if self.peek_ident("assert") {
            self.bump();
            self.expect(&Tok::LParen, "\"(\" after assert");
            let cond = self.parse_expr()?;
            let message = if self.eat(&Tok::Comma) {
                self.parse_expr()
            } else {
                None
            };
            self.expect(&Tok::RParen, "\")\" after assert arguments");
            return Some(Stmt::Assert {
                cond,
                message,
                span: start.join(self.prev_span()),
            });
        }
        // Expression statement or assignment.
        let target = self.parse_expr()?;
        let op = match self.peek() {
            Tok::Eq => Some(AssignOp::Set),
            Tok::PlusEq => Some(AssignOp::Add),
            Tok::MinusEq => Some(AssignOp::Sub),
            Tok::StarEq => Some(AssignOp::Mul),
            Tok::SlashEq => Some(AssignOp::Div),
            Tok::PercentEq => Some(AssignOp::Mod),
            Tok::StarStarEq => Some(AssignOp::Pow),
            Tok::AmpEq => Some(AssignOp::BitAnd),
            Tok::PipeEq => Some(AssignOp::BitOr),
            Tok::CaretEq => Some(AssignOp::BitXor),
            Tok::ShlEq => Some(AssignOp::Shl),
            Tok::ShrEq => Some(AssignOp::Shr),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let value = self.parse_expr()?;
            return Some(Stmt::Assign {
                target,
                op,
                value,
                span: start.join(self.prev_span()),
            });
        }
        Some(Stmt::Expr(target))
    }

    fn prev_span(&self) -> Span {
        if self.pos == 0 {
            self.span()
        } else {
            self.toks[self.pos - 1].span
        }
    }

    fn parse_if(&mut self) -> Option<Stmt> {
        let start = self.span();
        self.bump(); // `if`
        let cond = self.parse_expr()?;
        self.expect(&Tok::Colon, "\":\" after if condition");
        let then_body = self.parse_suite();
        let mut elifs = Vec::new();
        let mut else_body = None;
        loop {
            if self.peek_past_newlines_is("elif") {
                self.skip_newlines();
                self.bump(); // `elif`
                let c = self.parse_expr()?;
                self.expect(&Tok::Colon, "\":\" after elif condition");
                let b = self.parse_suite();
                elifs.push((c, b));
                continue;
            }
            if self.peek_past_newlines_is("else") {
                self.skip_newlines();
                self.bump(); // `else`
                self.expect(&Tok::Colon, "\":\" after else");
                else_body = Some(self.parse_suite());
            }
            break;
        }
        Some(Stmt::If {
            cond,
            then_body,
            elifs,
            else_body,
            span: start.join(self.prev_span()),
        })
    }

    fn parse_match(&mut self) -> Option<Stmt> {
        let start = self.span();
        self.bump(); // `match`
        let subject = self.parse_expr()?;
        self.expect(&Tok::Colon, "\":\" after match subject");
        let mut arms = Vec::new();
        if matches!(self.peek(), Tok::Newline) {
            self.bump();
            if self.eat(&Tok::Indent) {
                loop {
                    self.skip_newlines();
                    if self.at_eof() || matches!(self.peek(), Tok::Dedent) {
                        break;
                    }
                    let arm_start = self.span();
                    let mut patterns = Vec::new();
                    loop {
                        patterns.push(self.parse_pattern());
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(&Tok::Colon, "\":\" after match pattern");
                    let body = self.parse_suite();
                    arms.push(MatchArm {
                        patterns,
                        body,
                        span: arm_start.join(self.prev_span()),
                    });
                }
                self.eat(&Tok::Dedent);
            } else {
                let sp = self.span();
                self.error(sp, "Expected an indented block after match.".to_string());
            }
        }
        Some(Stmt::Match {
            subject,
            arms,
            span: start.join(self.prev_span()),
        })
    }

    fn parse_pattern(&mut self) -> Pattern {
        let start = self.span();
        match self.peek().clone() {
            Tok::Ident(name) if name == "_" => {
                self.bump();
                Pattern::Wildcard(start)
            }
            Tok::LBracket => {
                self.bump();
                let mut pats = Vec::new();
                loop {
                    if self.eat(&Tok::RBracket) || self.at_eof() {
                        break;
                    }
                    pats.push(self.parse_pattern());
                    if !self.eat(&Tok::Comma) {
                        self.eat(&Tok::RBracket);
                        break;
                    }
                }
                Pattern::Array(pats, start.join(self.prev_span()))
            }
            Tok::LBrace => {
                self.bump();
                let mut pairs = Vec::new();
                loop {
                    if self.eat(&Tok::RBrace) || self.at_eof() {
                        break;
                    }
                    let k = self.parse_pattern();
                    self.expect(&Tok::Colon, "\":\" in dictionary pattern");
                    let v = self.parse_pattern();
                    pairs.push((k, v));
                    if !self.eat(&Tok::Comma) {
                        self.eat(&Tok::RBrace);
                        break;
                    }
                }
                Pattern::Dict(pairs, start.join(self.prev_span()))
            }
            Tok::Ident(name) => {
                // A lone identifier binds; a dotted path is an expression
                // pattern (enum value, constant).
                if matches!(self.peek_at(1), Tok::Dot) {
                    match self.parse_expr() {
                        Some(e) => Pattern::Expr(e),
                        None => Pattern::Wildcard(start),
                    }
                } else if matches!(self.peek_at(1), Tok::Colon | Tok::Comma) {
                    self.bump();
                    Pattern::Binding(name, start)
                } else {
                    match self.parse_expr() {
                        Some(e) => Pattern::Literal(e),
                        None => Pattern::Wildcard(start),
                    }
                }
            }
            _ => match self.parse_expr() {
                Some(e) => Pattern::Literal(e),
                None => Pattern::Wildcard(start),
            },
        }
    }
}

// ---------- expressions ----------

impl Parser {
    fn parse_expr(&mut self) -> Option<Expr> {
        if self.expr_depth >= EXPR_DEPTH_MAX {
            let sp = self.span();
            self.error(sp, "Expression is nested too deeply.".to_string());
            return None;
        }
        self.expr_depth += 1;
        let e = self.parse_ternary();
        self.expr_depth -= 1;
        e
    }

    fn parse_ternary(&mut self) -> Option<Expr> {
        let first = self.parse_or()?;
        // Inside a flat suite, an `if` on a later line starts the
        // next statement - it is not a ternary operator.
        if self.peek_ident("if") && (self.flat_depth == 0 || !self.peek_starts_later_line()) {
            self.bump();
            let cond = self.parse_or()?;
            if !self.eat_ident("else") {
                let sp = self.span();
                self.error(sp, "Expected \"else\" in ternary expression.".to_string());
                return Some(first);
            }
            let second = self.parse_ternary()?;
            let span = first.span.join(second.span);
            return Some(Expr {
                kind: ExprKind::Ternary(Box::new(cond), Box::new(first), Box::new(second)),
                span,
            });
        }
        Some(first)
    }

    fn parse_or(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_and()?;
        loop {
            let is_or = self.peek_ident("or")
                || (matches!(self.peek(), Tok::Pipe) && matches!(self.peek_at(1), Tok::Pipe));
            if !is_or {
                break;
            }
            if self.peek_ident("or") {
                self.bump();
            } else {
                self.bump();
                self.bump();
            }
            let rhs = self.parse_and()?;
            let span = lhs.span.join(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        Some(lhs)
    }

    fn parse_and(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_comparison()?;
        loop {
            let is_and = self.peek_ident("and")
                || (matches!(self.peek(), Tok::Amp) && matches!(self.peek_at(1), Tok::Amp));
            if !is_and {
                break;
            }
            if self.peek_ident("and") {
                self.bump();
            } else {
                self.bump();
                self.bump();
            }
            let rhs = self.parse_comparison()?;
            let span = lhs.span.join(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(BinOp::And, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        Some(lhs)
    }

    fn parse_comparison(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_bitor()?;
        loop {
            let simple = match self.peek() {
                Tok::EqEq => Some(BinOp::Eq),
                Tok::NotEq => Some(BinOp::NotEq),
                Tok::Lt => Some(BinOp::Lt),
                Tok::LtEq => Some(BinOp::LtEq),
                Tok::Gt => Some(BinOp::Gt),
                Tok::GtEq => Some(BinOp::GtEq),
                _ => None,
            };
            if let Some(op) = simple {
                self.bump();
                let rhs = self.parse_bitor()?;
                let span = lhs.span.join(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                    span,
                };
                continue;
            }
            if self.peek_ident("in") {
                self.bump();
                let rhs = self.parse_bitor()?;
                let span = lhs.span.join(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Binary(BinOp::In, Box::new(lhs), Box::new(rhs)),
                    span,
                };
                continue;
            }
            if self.peek_ident("is") {
                self.bump();
                let ty = self.parse_type_ref();
                let span = lhs.span.join(ty.span);
                lhs = Expr {
                    kind: ExprKind::Is(Box::new(lhs), ty),
                    span,
                };
                continue;
            }
            if self.peek_ident("as") {
                self.bump();
                let ty = self.parse_type_ref();
                let span = lhs.span.join(ty.span);
                lhs = Expr {
                    kind: ExprKind::Cast(Box::new(lhs), ty),
                    span,
                };
                continue;
            }
            break;
        }
        Some(lhs)
    }

    fn parse_bitor(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_bitxor()?;
        loop {
            // A single `|` (not `||`, already handled one level up).
            if matches!(self.peek(), Tok::Pipe) && !matches!(self.peek_at(1), Tok::Pipe) {
                self.bump();
                let rhs = self.parse_bitxor()?;
                let span = lhs.span.join(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Binary(BinOp::BitOr, Box::new(lhs), Box::new(rhs)),
                    span,
                };
            } else {
                break;
            }
        }
        Some(lhs)
    }

    fn parse_bitxor(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_bitand()?;
        while matches!(self.peek(), Tok::Caret) {
            self.bump();
            let rhs = self.parse_bitand()?;
            let span = lhs.span.join(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(BinOp::BitXor, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        Some(lhs)
    }

    fn parse_bitand(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_shift()?;
        loop {
            if matches!(self.peek(), Tok::Amp) && !matches!(self.peek_at(1), Tok::Amp) {
                self.bump();
                let rhs = self.parse_shift()?;
                let span = lhs.span.join(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Binary(BinOp::BitAnd, Box::new(lhs), Box::new(rhs)),
                    span,
                };
            } else {
                break;
            }
        }
        Some(lhs)
    }

    fn parse_shift(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_additive()?;
        loop {
            let op = match self.peek() {
                Tok::Shl => BinOp::Shl,
                Tok::Shr => BinOp::Shr,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_additive()?;
            let span = lhs.span.join(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        Some(lhs)
    }

    fn parse_additive(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_multiplicative()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_multiplicative()?;
            let span = lhs.span.join(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        Some(lhs)
    }

    fn parse_multiplicative(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Mod,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary()?;
            let span = lhs.span.join(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<Expr> {
        let start = self.span();
        if self.eat(&Tok::Minus) {
            let inner = self.parse_unary()?;
            let span = start.join(inner.span);
            return Some(Expr {
                kind: ExprKind::Unary(UnOp::Neg, Box::new(inner)),
                span,
            });
        }
        if self.eat(&Tok::Plus) {
            return self.parse_unary();
        }
        if self.eat(&Tok::Bang) || self.eat_ident("not") {
            let inner = self.parse_comparison()?;
            let span = start.join(inner.span);
            return Some(Expr {
                kind: ExprKind::Unary(UnOp::Not, Box::new(inner)),
                span,
            });
        }
        if self.eat(&Tok::Tilde) {
            let inner = self.parse_unary()?;
            let span = start.join(inner.span);
            return Some(Expr {
                kind: ExprKind::Unary(UnOp::BitNot, Box::new(inner)),
                span,
            });
        }
        if self.eat_ident("await") {
            let inner = self.parse_unary()?;
            let span = start.join(inner.span);
            return Some(Expr {
                kind: ExprKind::Await(Box::new(inner)),
                span,
            });
        }
        self.parse_pow()
    }

    fn parse_pow(&mut self) -> Option<Expr> {
        let mut lhs = self.parse_postfix()?;
        if matches!(self.peek(), Tok::StarStar) {
            self.bump();
            let rhs = self.parse_unary()?;
            let span = lhs.span.join(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(BinOp::Pow, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        Some(lhs)
    }

    fn parse_postfix(&mut self) -> Option<Expr> {
        let mut e = self.parse_primary()?;
        loop {
            match self.peek().clone() {
                Tok::Dot => {
                    self.bump();
                    match self.peek().clone() {
                        Tok::Ident(name) => {
                            let name_span = self.span();
                            self.bump();
                            let span = e.span.join(name_span);
                            e = Expr {
                                kind: ExprKind::Member(Box::new(e), name, name_span),
                                span,
                            };
                        }
                        _ => {
                            let sp = self.span();
                            self.error(sp, "Expected a member name after \".\".".to_string());
                            break;
                        }
                    }
                }
                Tok::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    loop {
                        if self.eat(&Tok::RParen) || self.at_eof() {
                            break;
                        }
                        match self.parse_expr() {
                            Some(a) => args.push(a),
                            None => break,
                        }
                        if !self.eat(&Tok::Comma) {
                            self.expect(&Tok::RParen, "\")\" after call arguments");
                            break;
                        }
                    }
                    let span = e.span.join(self.prev_span());
                    e = Expr {
                        kind: ExprKind::Call(Box::new(e), args),
                        span,
                    };
                }
                Tok::LBracket => {
                    self.bump();
                    let idx = self.parse_expr()?;
                    self.expect(&Tok::RBracket, "\"]\" after index");
                    let span = e.span.join(self.prev_span());
                    e = Expr {
                        kind: ExprKind::Index(Box::new(e), Box::new(idx)),
                        span,
                    };
                }
                _ => break,
            }
        }
        Some(e)
    }

    fn parse_primary(&mut self) -> Option<Expr> {
        let start = self.span();
        match self.peek().clone() {
            Tok::Int(v) => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::Int(v),
                    span: start,
                })
            }
            Tok::Float(v) => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::Float(v),
                    span: start,
                })
            }
            Tok::Str(s) => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::Str(s),
                    span: start,
                })
            }
            Tok::StringName(s) => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::StringName(s),
                    span: start,
                })
            }
            Tok::NodePath(s) => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::NodePath(s),
                    span: start,
                })
            }
            Tok::UniqueNode(s) => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::UniqueNode(s),
                    span: start,
                })
            }
            Tok::LParen => {
                self.bump();
                let inner = self.parse_expr()?;
                if !self.eat(&Tok::RParen) {
                    // The engine reports this at the last operand
                    // token (observed); the current token is already
                    // the next statement's.
                    let sp = self.prev_span();
                    self.error(
                        sp,
                        "Expected closing \")\" after grouping expression.".to_string(),
                    );
                }
                Some(inner)
            }
            Tok::LBracket => {
                self.bump();
                let mut items = Vec::new();
                loop {
                    if self.eat(&Tok::RBracket) || self.at_eof() {
                        break;
                    }
                    items.push(self.parse_expr()?);
                    if !self.eat(&Tok::Comma) {
                        self.expect(&Tok::RBracket, "\"]\" after array elements");
                        break;
                    }
                }
                Some(Expr {
                    kind: ExprKind::Array(items),
                    span: start.join(self.prev_span()),
                })
            }
            Tok::LBrace => {
                self.bump();
                let mut pairs = Vec::new();
                loop {
                    if self.eat(&Tok::RBrace) || self.at_eof() {
                        break;
                    }
                    let k = self.parse_expr()?;
                    self.expect(&Tok::Colon, "\":\" in dictionary literal");
                    let v = self.parse_expr()?;
                    pairs.push((k, v));
                    if !self.eat(&Tok::Comma) {
                        self.expect(&Tok::RBrace, "\"}\" after dictionary elements");
                        break;
                    }
                }
                Some(Expr {
                    kind: ExprKind::Dict(pairs),
                    span: start.join(self.prev_span()),
                })
            }
            Tok::Ident(name) => match name.as_str() {
                "true" => {
                    self.bump();
                    Some(Expr {
                        kind: ExprKind::Bool(true),
                        span: start,
                    })
                }
                "false" => {
                    self.bump();
                    Some(Expr {
                        kind: ExprKind::Bool(false),
                        span: start,
                    })
                }
                "null" => {
                    self.bump();
                    Some(Expr {
                        kind: ExprKind::Null,
                        span: start,
                    })
                }
                "self" => {
                    self.bump();
                    Some(Expr {
                        kind: ExprKind::Self_,
                        span: start,
                    })
                }
                "super" => {
                    self.bump();
                    Some(Expr {
                        kind: ExprKind::Super,
                        span: start,
                    })
                }
                "func" => self.parse_lambda(),
                _ => {
                    self.bump();
                    Some(Expr {
                        kind: ExprKind::Ident(name),
                        span: start,
                    })
                }
            },
            _ => {
                self.error(start, "Expected an expression.".to_string());
                // Consume one token to guarantee progress, unless at a
                // structural boundary.
                if !matches!(
                    self.peek(),
                    Tok::Newline
                        | Tok::Dedent
                        | Tok::Eof
                        | Tok::RParen
                        | Tok::RBracket
                        | Tok::RBrace
                ) {
                    self.bump();
                }
                None
            }
        }
    }

    fn parse_lambda(&mut self) -> Option<Expr> {
        let start = self.span();
        self.bump(); // `func`
        let params = self.parse_params();
        let return_ty = if self.eat(&Tok::Arrow) {
            Some(self.parse_type_ref())
        } else {
            None
        };
        self.expect(&Tok::Colon, "\":\" after lambda header");
        if matches!(self.peek(), Tok::Newline) || self.peek_starts_later_line() {
            let body = self.parse_suite();
            return Some(Expr {
                kind: ExprKind::Lambda(Box::new(LambdaDecl {
                    params,
                    return_ty,
                    expr_body: None,
                    stmt_body: body,
                    span: start.join(self.prev_span()),
                })),
                span: start.join(self.prev_span()),
            });
        }
        // Same-line body: a single statement.
        match self.parse_stmt() {
            Some(Stmt::Expr(e)) => Some(Expr {
                kind: ExprKind::Lambda(Box::new(LambdaDecl {
                    params,
                    return_ty,
                    expr_body: Some(e),
                    stmt_body: Vec::new(),
                    span: start.join(self.prev_span()),
                })),
                span: start.join(self.prev_span()),
            }),
            Some(s) => Some(Expr {
                kind: ExprKind::Lambda(Box::new(LambdaDecl {
                    params,
                    return_ty,
                    expr_body: None,
                    stmt_body: vec![s],
                    span: start.join(self.prev_span()),
                })),
                span: start.join(self.prev_span()),
            }),
            None => None,
        }
    }
}
