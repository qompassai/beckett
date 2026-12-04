//! Spans, line indexing, and the diagnostic type shared by every face of
//! the crate. Positions inside the core are byte offsets; the LSP-facing
//! conversion (0-based line, UTF-16 character) happens through
//! [`LineIndex`].

/// A byte-offset range in one source file. `start <= end` always.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Span {
        debug_assert!(start <= end);
        Span { start, end }
    }

    /// Whether `offset` lies inside the span (end-exclusive).
    pub fn contains(&self, offset: usize) -> bool {
        offset >= self.start && offset < self.end
    }

    /// The span covering both `self` and `other`.
    pub fn join(self, other: Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

/// Diagnostic severity, mirroring LSP: 1 = error, 2 = warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error = 1,
    Warning = 2,
}

/// One analyzer finding. `message` carries the full text exactly as the
/// engine's analyzer phrases it for the implemented rule set (SPEC §5.3);
/// warning messages embed their `(CODE):` prefix, as the engine's LSP
/// does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Span,
    pub severity: Severity,
    pub message: String,
}

impl Diagnostic {
    pub fn error(span: Span, message: String) -> Diagnostic {
        Diagnostic {
            span,
            severity: Severity::Error,
            message,
        }
    }
    pub fn warning(span: Span, message: String) -> Diagnostic {
        Diagnostic {
            span,
            severity: Severity::Warning,
            message,
        }
    }
}

/// Maps byte offsets to (0-based line, 0-based UTF-16 character) pairs.
#[derive(Debug, Clone)]
pub struct LineIndex {
    /// Byte offset of the start of each line; line 0 starts at 0.
    line_starts: Vec<usize>,
    text: String,
}

impl LineIndex {
    pub fn new(text: &str) -> LineIndex {
        let mut line_starts = vec![0usize];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        LineIndex {
            line_starts,
            text: text.to_string(),
        }
    }

    /// (line, utf16_character) for a byte offset, clamped to the text.
    pub fn position(&self, offset: usize) -> (u32, u32) {
        let offset = offset.min(self.text.len());
        let line = match self.line_starts.binary_search(&offset) {
            Ok(l) => l,
            Err(l) => l - 1,
        };
        let line_start = self.line_starts[line];
        let mut utf16_col: u32 = 0;
        for ch in self.text[line_start..offset].chars() {
            utf16_col += ch.len_utf16() as u32;
        }
        (line as u32, utf16_col)
    }

    /// The byte offset of a (line, utf16_character) position - the
    /// inverse of `position`, clamped to the end of the line's text.
    pub fn offset(&self, line: u32, utf16_char: u32) -> usize {
        let Some(&line_start) = self.line_starts.get(line as usize) else {
            return self.text.len();
        };
        let mut line_end = self
            .line_starts
            .get(line as usize + 1)
            .copied()
            .unwrap_or(self.text.len());
        if line_end > line_start && self.text.as_bytes()[line_end - 1] == b'\n' {
            line_end -= 1;
        }
        let mut used: u32 = 0;
        let mut i = line_start;
        for ch in self.text[line_start..line_end].chars() {
            if used >= utf16_char {
                break;
            }
            used += ch.len_utf16() as u32;
            i += ch.len_utf8();
        }
        i
    }

    /// Number of lines in the indexed text.
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_zero_based() {
        let idx = LineIndex::new("ab\ncd\n");
        assert_eq!(idx.position(0), (0, 0));
        assert_eq!(idx.position(3), (1, 0));
        assert_eq!(idx.position(4), (1, 1));
    }

    #[test]
    fn tab_counts_as_one_character() {
        let idx = LineIndex::new("\treturn 1\n");
        assert_eq!(idx.position(1), (0, 1));
        assert_eq!(idx.position(8), (0, 8));
    }
}
