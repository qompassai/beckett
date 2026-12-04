//! Indentation-aware tokenizer for GDScript (Godot 4.7 dialect).
//!
//! Emits a flat token stream with explicit `Newline` / `Indent` /
//! `Dedent` tokens, Python-style. Bracket depth suppresses newline and
//! indentation processing, which is what makes multi-line literals and
//! argument lists work. The lexer never fails: characters it cannot
//! place become `Tok::Invalid` and are reported by the parser layer as
//! ordinary parse errors, keeping one error channel.

use crate::span::Span;

/// Token kinds. Keywords are lexed as `Ident` and matched by text in the
/// parser; only punctuation and literals get dedicated kinds.
#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),
    StringName(String),
    /// `$Path/To/Node` or `$"quoted path"` — text is the path.
    NodePath(String),
    /// `%UniqueName` — text is the node name.
    UniqueNode(String),
    Annotation(String),
    Newline,
    Indent,
    Dedent,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    ColonEq,
    Semicolon,
    Dot,
    Ellipsis,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    StarStar,
    Eq,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Amp,
    Pipe,
    Caret,
    Tilde,
    Bang,
    Shl,
    Shr,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    StarStarEq,
    AmpEq,
    PipeEq,
    CaretEq,
    ShlEq,
    ShrEq,
    Arrow,
    Invalid(char),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: Tok,
    pub span: Span,
}

impl Token {
    fn new(kind: Tok, start: usize, end: usize) -> Token {
        Token {
            kind,
            span: Span::new(start, end),
        }
    }
}

/// Maximum source size the lexer accepts (Tiger bound; SPEC §3).
pub const SOURCE_BYTES_MAX: usize = 4 * 1024 * 1024;

struct Lexer<'a> {
    src: &'a [u8],
    text: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    /// Indentation prefixes (raw whitespace strings), stack of levels.
    indents: Vec<String>,
    /// Open bracket depth: (), [], {} — newlines are whitespace while > 0.
    bracket_depth: usize,
    /// True when the previous emitted token ends a logical line's content
    /// (i.e. a Newline is owed at the next line start).
    line_has_content: bool,
    /// Set when a logical line ended with a backslash continuation.
    at_line_start: bool,
}

pub fn lex(text: &str) -> Vec<Token> {
    let mut lx = Lexer {
        src: text.as_bytes(),
        text,
        pos: 0,
        tokens: Vec::new(),
        indents: vec![String::new()],
        bracket_depth: 0,
        line_has_content: false,
        at_line_start: true,
    };
    lx.run();
    lx.tokens
}

impl<'a> Lexer<'a> {
    fn run(&mut self) {
        while self.pos < self.src.len() {
            if self.at_line_start && self.bracket_depth == 0 {
                self.handle_line_start();
                continue;
            }
            self.lex_token();
        }
        // End of input: close the final logical line and all blocks.
        if self.line_has_content {
            self.push(Tok::Newline, self.pos, self.pos);
        }
        while self.indents.len() > 1 {
            self.indents.pop();
            self.push(Tok::Dedent, self.pos, self.pos);
        }
        self.push(Tok::Eof, self.pos, self.pos);
    }

    fn push(&mut self, kind: Tok, start: usize, end: usize) {
        self.tokens.push(Token::new(kind, start, end));
    }

    /// At a physical line start (bracket depth 0): consume indentation,
    /// skip blank/comment-only lines, and emit Newline/Indent/Dedent.
    fn handle_line_start(&mut self) {
        let line_begin = self.pos;
        // Read the raw indent prefix.
        let mut i = self.pos;
        while i < self.src.len() && (self.src[i] == b' ' || self.src[i] == b'\t') {
            i += 1;
        }
        // Blank or comment-only line: skip entirely.
        if i >= self.src.len()
            || self.src[i] == b'\n'
            || self.src[i] == b'\r'
            || self.src[i] == b'#'
        {
            while self.pos < self.src.len() && self.src[self.pos] != b'\n' {
                self.pos += 1;
            }
            if self.pos < self.src.len() {
                self.pos += 1; // consume the newline itself
            }
            return;
        }
        let prefix = self.text[line_begin..i].to_string();
        self.pos = i;
        self.at_line_start = false;
        let current = self.indents.last().cloned().unwrap_or_default();
        if prefix == current {
            if self.line_has_content {
                self.push(Tok::Newline, line_begin, line_begin);
            }
        } else if prefix.len() > current.len() && prefix.starts_with(&current) {
            if self.line_has_content {
                self.push(Tok::Newline, line_begin, line_begin);
            }
            self.indents.push(prefix);
            self.push(Tok::Indent, line_begin, i);
        } else {
            if self.line_has_content {
                self.push(Tok::Newline, line_begin, line_begin);
            }
            // Pop until a level matches; an unmatched prefix snaps to the
            // closest shallower level (the parser reports structure, the
            // lexer only guarantees progress).
            while self.indents.len() > 1 {
                let top = self.indents.last().cloned().unwrap_or_default();
                if top == prefix {
                    break;
                }
                if top.len() < prefix.len() && prefix.starts_with(&top) {
                    break;
                }
                self.indents.pop();
                self.push(Tok::Dedent, line_begin, line_begin);
            }
        }
        self.line_has_content = false;
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek2(&self) -> Option<u8> {
        self.src.get(self.pos + 1).copied()
    }

    fn lex_token(&mut self) {
        let start = self.pos;
        let c = self.src[self.pos];
        match c {
            b'\n' => {
                self.pos += 1;
                if self.bracket_depth == 0 {
                    self.at_line_start = true;
                }
            }
            b'\r' => {
                self.pos += 1;
            }
            b' ' | b'\t' => {
                self.pos += 1;
            }
            b'#' => {
                // Comment: to end of line (the newline is handled next).
                while self.pos < self.src.len() && self.src[self.pos] != b'\n' {
                    self.pos += 1;
                }
            }
            b'\\' => {
                // Line continuation only when directly before a newline.
                if self.peek2() == Some(b'\n') {
                    self.pos += 2;
                    self.at_line_start = false;
                } else {
                    self.pos += 1;
                    self.push(Tok::Invalid('\\'), start, self.pos);
                    self.line_has_content = true;
                }
            }
            b'0'..=b'9' => self.lex_number(),
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => self.lex_ident(),
            b'"' | b'\'' => self.lex_string(false),
            b'&' => {
                if self.peek2() == Some(b'"') || self.peek2() == Some(b'\'') {
                    self.pos += 1; // consume '&'; string body follows
                    self.lex_string(true);
                } else if self.peek2() == Some(b'=') {
                    self.pos += 2;
                    self.emit(Tok::AmpEq, start);
                } else {
                    self.pos += 1;
                    self.emit(Tok::Amp, start);
                }
            }
            b'@' => {
                self.pos += 1;
                let name_start = self.pos;
                while self.pos < self.src.len()
                    && (self.src[self.pos].is_ascii_alphanumeric() || self.src[self.pos] == b'_')
                {
                    self.pos += 1;
                }
                let name = self.text[name_start..self.pos].to_string();
                self.emit(Tok::Annotation(name), start);
            }
            b'$' => self.lex_node_path(),
            b'%' => {
                // `%Name` unique-node shorthand vs `%` modulo: a glued
                // identifier/quote after `%` in operand position is the
                // shorthand; after an operand it is the operator.
                let next = self.peek2();
                let glued = matches!(next, Some(b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'"' | b'\''));
                if glued && !self.prev_is_operand() {
                    self.pos += 1;
                    if self.peek() == Some(b'"') || self.peek() == Some(b'\'') {
                        let s = self.read_string_body();
                        self.emit(Tok::UniqueNode(s), start);
                    } else {
                        let ns = self.pos;
                        while self.pos < self.src.len()
                            && (self.src[self.pos].is_ascii_alphanumeric()
                                || self.src[self.pos] == b'_')
                        {
                            self.pos += 1;
                        }
                        let name = self.text[ns..self.pos].to_string();
                        self.emit(Tok::UniqueNode(name), start);
                    }
                } else if self.peek2() == Some(b'=') {
                    self.pos += 2;
                    self.emit(Tok::PercentEq, start);
                } else {
                    self.pos += 1;
                    self.emit(Tok::Percent, start);
                }
            }
            _ => self.lex_punct(),
        }
    }

    fn emit(&mut self, kind: Tok, start: usize) {
        let end = self.pos;
        self.push(kind, start, end);
        self.line_has_content = true;
    }

    /// Was the previous significant token an operand end (value, `)`, `]`,
    /// `}`)? Used only for the `%` disambiguation.
    fn prev_is_operand(&self) -> bool {
        match self.tokens.last().map(|t| &t.kind) {
            Some(Tok::Ident(name)) => {
                // Keywords that introduce an expression are not operands.
                !matches!(
                    name.as_str(),
                    "return"
                        | "if"
                        | "elif"
                        | "while"
                        | "for"
                        | "in"
                        | "is"
                        | "as"
                        | "and"
                        | "or"
                        | "not"
                        | "await"
                        | "match"
                        | "assert"
                )
            }
            Some(Tok::Int(_))
            | Some(Tok::Float(_))
            | Some(Tok::Str(_))
            | Some(Tok::StringName(_))
            | Some(Tok::NodePath(_))
            | Some(Tok::UniqueNode(_))
            | Some(Tok::RParen)
            | Some(Tok::RBracket)
            | Some(Tok::RBrace) => true,
            _ => false,
        }
    }

    fn lex_number(&mut self) {
        let start = self.pos;
        let text = self.text;
        if self.peek() == Some(b'0')
            && matches!(self.peek2(), Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O'))
        {
            let radix = match self.peek2() {
                Some(b'x' | b'X') => 16,
                Some(b'b' | b'B') => 2,
                _ => 8,
            };
            self.pos += 2;
            let ds = self.pos;
            while self.pos < self.src.len()
                && (self.src[self.pos].is_ascii_alphanumeric() || self.src[self.pos] == b'_')
            {
                self.pos += 1;
            }
            let digits: String = text[ds..self.pos].chars().filter(|&ch| ch != '_').collect();
            let value = i64::from_str_radix(&digits, radix).unwrap_or(0);
            self.emit(Tok::Int(value), start);
            return;
        }
        while self.pos < self.src.len()
            && (self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'_')
        {
            self.pos += 1;
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') && self.peek2().map(|b| b.is_ascii_digit()).unwrap_or(false) {
            is_float = true;
            self.pos += 1;
            while self.pos < self.src.len()
                && (self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'_')
            {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            let save = self.pos;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if self.peek().map(|b| b.is_ascii_digit()).unwrap_or(false) {
                is_float = true;
                while self.pos < self.src.len() && self.src[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            } else {
                self.pos = save;
            }
        }
        let raw: String = text[start..self.pos]
            .chars()
            .filter(|&ch| ch != '_')
            .collect();
        if is_float {
            let value: f64 = raw.parse().unwrap_or(0.0);
            self.emit(Tok::Float(value), start);
        } else {
            let value: i64 = raw.parse().unwrap_or(i64::MAX);
            self.emit(Tok::Int(value), start);
        }
    }

    fn lex_ident(&mut self) {
        let start = self.pos;
        while self.pos < self.src.len() {
            let ch = self.text[self.pos..].chars().next().unwrap_or('\0');
            if ch.is_alphanumeric() || ch == '_' {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        let name = self.text[start..self.pos].to_string();
        self.emit(Tok::Ident(name), start);
    }

    /// Reads a string body starting at the current quote character and
    /// returns the decoded contents. Advances past the closing quote.
    fn read_string_body(&mut self) -> String {
        let quote = self.src[self.pos];
        // Triple-quoted?
        if self.peek2() == Some(quote) && self.src.get(self.pos + 2).copied() == Some(quote) {
            self.pos += 3;
            let mut out = String::new();
            while self.pos < self.src.len() {
                if self.src[self.pos] == quote
                    && self.src.get(self.pos + 1).copied() == Some(quote)
                    && self.src.get(self.pos + 2).copied() == Some(quote)
                {
                    self.pos += 3;
                    return out;
                }
                let ch = self.text[self.pos..].chars().next().unwrap_or('\0');
                out.push(ch);
                self.pos += ch.len_utf8();
            }
            return out;
        }
        self.pos += 1; // opening quote
        let mut out = String::new();
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b == quote {
                self.pos += 1;
                return out;
            }
            if b == b'\n' {
                // Unterminated single-line string: stop before the newline
                // and let the parser report it.
                return out;
            }
            if b == b'\\' && self.pos + 1 < self.src.len() {
                let e = self.src[self.pos + 1];
                self.pos += 2;
                match e {
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    b'\\' => out.push('\\'),
                    b'"' => out.push('"'),
                    b'\'' => out.push('\''),
                    b'0' => out.push('\0'),
                    b'u' | b'U' => {
                        let n = if e == b'u' { 4 } else { 6 };
                        let mut val: u32 = 0;
                        let mut read = 0;
                        while read < n && self.pos < self.src.len() {
                            let h = self.src[self.pos] as char;
                            match h.to_digit(16) {
                                Some(d) => {
                                    val = val * 16 + d;
                                    self.pos += 1;
                                    read += 1;
                                }
                                None => break,
                            }
                        }
                        if let Some(ch) = char::from_u32(val) {
                            out.push(ch);
                        }
                    }
                    other => out.push(other as char),
                }
                continue;
            }
            let ch = self.text[self.pos..].chars().next().unwrap_or('\0');
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        out
    }

    fn lex_string(&mut self, is_string_name: bool) {
        let start = self.pos;
        let value = self.read_string_body();
        if is_string_name {
            self.emit(Tok::StringName(value), start);
        } else {
            self.emit(Tok::Str(value), start);
        }
    }

    fn lex_node_path(&mut self) {
        let start = self.pos;
        self.pos += 1; // '$'
        if self.peek() == Some(b'"') || self.peek() == Some(b'\'') {
            let s = self.read_string_body();
            self.emit(Tok::NodePath(s), start);
            return;
        }
        let ns = self.pos;
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'/' | b'.') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let path = self.text[ns..self.pos].to_string();
        self.emit(Tok::NodePath(path), start);
    }

    fn lex_punct(&mut self) {
        let start = self.pos;
        let c = self.src[self.pos];
        let c2 = self.peek2();
        let c3 = self.src.get(self.pos + 2).copied();
        let (kind, len): (Tok, usize) = match (c, c2, c3) {
            (b'(', _, _) => (Tok::LParen, 1),
            (b')', _, _) => (Tok::RParen, 1),
            (b'[', _, _) => (Tok::LBracket, 1),
            (b']', _, _) => (Tok::RBracket, 1),
            (b'{', _, _) => (Tok::LBrace, 1),
            (b'}', _, _) => (Tok::RBrace, 1),
            (b',', _, _) => (Tok::Comma, 1),
            (b';', _, _) => (Tok::Semicolon, 1),
            (b':', Some(b'='), _) => (Tok::ColonEq, 2),
            (b':', _, _) => (Tok::Colon, 1),
            (b'.', Some(b'.'), Some(b'.')) => (Tok::Ellipsis, 3),
            (b'.', _, _) => (Tok::Dot, 1),
            (b'+', Some(b'='), _) => (Tok::PlusEq, 2),
            (b'+', _, _) => (Tok::Plus, 1),
            (b'-', Some(b'>'), _) => (Tok::Arrow, 2),
            (b'-', Some(b'='), _) => (Tok::MinusEq, 2),
            (b'-', _, _) => (Tok::Minus, 1),
            (b'*', Some(b'*'), Some(b'=')) => (Tok::StarStarEq, 3),
            (b'*', Some(b'*'), _) => (Tok::StarStar, 2),
            (b'*', Some(b'='), _) => (Tok::StarEq, 2),
            (b'*', _, _) => (Tok::Star, 1),
            (b'/', Some(b'='), _) => (Tok::SlashEq, 2),
            (b'/', _, _) => (Tok::Slash, 1),
            (b'=', Some(b'='), _) => (Tok::EqEq, 2),
            (b'=', _, _) => (Tok::Eq, 1),
            (b'!', Some(b'='), _) => (Tok::NotEq, 2),
            (b'!', _, _) => (Tok::Bang, 1),
            (b'<', Some(b'<'), Some(b'=')) => (Tok::ShlEq, 3),
            (b'<', Some(b'<'), _) => (Tok::Shl, 2),
            (b'<', Some(b'='), _) => (Tok::LtEq, 2),
            (b'<', _, _) => (Tok::Lt, 1),
            (b'>', Some(b'>'), Some(b'=')) => (Tok::ShrEq, 3),
            (b'>', Some(b'>'), _) => (Tok::Shr, 2),
            (b'>', Some(b'='), _) => (Tok::GtEq, 2),
            (b'>', _, _) => (Tok::Gt, 1),
            (b'|', Some(b'='), _) => (Tok::PipeEq, 2),
            (b'|', Some(b'|'), _) => (Tok::Pipe, 1), // `||` lexes as two pipes; parser accepts
            (b'|', _, _) => (Tok::Pipe, 1),
            (b'^', Some(b'='), _) => (Tok::CaretEq, 2),
            (b'^', _, _) => (Tok::Caret, 1),
            (b'~', _, _) => (Tok::Tilde, 1),
            _ => {
                self.pos += 1;
                self.push(Tok::Invalid(c as char), start, self.pos);
                self.line_has_content = true;
                return;
            }
        };
        match kind {
            Tok::LParen | Tok::LBracket | Tok::LBrace => self.bracket_depth += 1,
            Tok::RParen | Tok::RBracket | Tok::RBrace => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1)
            }
            _ => {}
        }
        self.pos += len;
        self.emit(kind, start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Tok> {
        lex(src).into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn indents_and_dedents() {
        let ks = kinds("extends Node\nfunc go() -> void:\n\tpass\n\tif true:\n\t\tpass\n");
        assert!(ks.contains(&Tok::Indent));
        assert!(ks.contains(&Tok::Dedent));
        assert_eq!(ks.last(), Some(&Tok::Eof));
    }

    #[test]
    fn brackets_suppress_newlines() {
        let ks = kinds("var x: Array = [\n1,\n2,\n]\n");
        let newlines = ks.iter().filter(|k| **k == Tok::Newline).count();
        assert_eq!(newlines, 1);
    }

    #[test]
    fn percent_disambiguation() {
        let ks = kinds("var a: int = 7 % 2\nvar b: Node = %Unique\n");
        assert!(ks.contains(&Tok::Percent));
        assert!(ks.contains(&Tok::UniqueNode("Unique".to_string())));
    }

    #[test]
    fn string_name_and_node_path() {
        let ks = kinds("var s: StringName = &\"play\"\nvar n: Node = $Body/Sprite\n");
        assert!(ks.contains(&Tok::StringName("play".to_string())));
        assert!(ks.contains(&Tok::NodePath("Body/Sprite".to_string())));
    }
}
