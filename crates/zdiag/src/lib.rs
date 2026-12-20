//! Diagnostics, source files, and spans for the Zedora toolchain.

use std::fmt;
use std::path::{Path, PathBuf};

/// A byte offset range into a source file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
    pub fn point(pos: usize) -> Self {
        Self {
            start: pos,
            end: pos,
        }
    }
    pub fn merge(self, other: Span) -> Span {
        Span::new(self.start.min(other.start), self.end.max(other.end))
    }
    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

/// A source file tracked by the compiler.
#[derive(Clone, Debug)]
pub struct SourceFile {
    pub name: String,
    pub path: PathBuf,
    pub src: String,
    /// Byte offset of the start of each line.
    line_starts: Vec<usize>,
}

impl SourceFile {
    pub fn new(name: impl Into<String>, path: PathBuf, src: String) -> Self {
        let mut line_starts = vec![0];
        for (i, b) in src.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self {
            name: name.into(),
            path,
            src,
            line_starts,
        }
    }

    pub fn len(&self) -> usize {
        self.src.len()
    }

    /// 1-based line/column for a byte offset.
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.src.len());
        let line = match self.line_starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        let line_start = self.line_starts[line];
        let col = self.src[line_start..offset].chars().count() + 1;
        (line + 1, col)
    }

    /// The full line text containing `offset`.
    pub fn line_text(&self, offset: usize) -> &str {
        let (line, _) = self.line_col(offset);
        let start = self.line_starts[line - 1];
        let end = self.src[start..]
            .find('\n')
            .map(|i| start + i)
            .unwrap_or(self.src.len());
        &self.src[start..end]
    }

    /// Extract the source text covered by a span.
    pub fn slice(&self, span: Span) -> &str {
        &self.src[span.start.min(self.src.len())..span.end.min(self.src.len())]
    }
}

/// A collection of source files addressable by index.
#[derive(Default, Debug, Clone)]
pub struct SourceMap {
    pub files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn add(&mut self, file: SourceFile) -> usize {
        self.files.push(file);
        self.files.len() - 1
    }
    pub fn get(&self, idx: usize) -> Option<&SourceFile> {
        self.files.get(idx)
    }
}

/// Severity of a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Note,
    Help,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Severity::Error => write!(f, "error"),
            Severity::Warning => write!(f, "warning"),
            Severity::Note => write!(f, "note"),
            Severity::Help => write!(f, "help"),
        }
    }
}

/// A single diagnostic message attached to a span in a source file.
#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Stable machine-readable code, e.g. "Z0001".
    pub code: String,
    pub message: String,
    pub file: usize,
    pub span: Span,
    /// Optional secondary labels: (file, span, message).
    pub labels: Vec<(usize, Span, String)>,
    /// Optional suggestion text shown as a help line.
    pub suggestion: Option<String>,
}

impl Diagnostic {
    pub fn error(file: usize, span: Span, code: &str, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            code: code.to_string(),
            message: message.into(),
            file,
            span,
            labels: Vec::new(),
            suggestion: None,
        }
    }
    pub fn warning(file: usize, span: Span, code: &str, message: impl Into<String>) -> Self {
        let mut d = Self::error(file, span, code, message);
        d.severity = Severity::Warning;
        d
    }
    pub fn note(file: usize, span: Span, message: impl Into<String>) -> Self {
        let mut d = Self::error(file, span, "Z-note", message);
        d.severity = Severity::Note;
        d
    }
    pub fn with_label(mut self, file: usize, span: Span, msg: impl Into<String>) -> Self {
        self.labels.push((file, span, msg.into()));
        self
    }
    pub fn with_suggestion(mut self, msg: impl Into<String>) -> Self {
        self.suggestion = Some(msg.into());
        self
    }
}

/// Accumulates diagnostics during compilation.
#[derive(Default, Debug, Clone)]
pub struct Diagnostics {
    pub items: Vec<Diagnostic>,
}

impl Diagnostics {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn error(&mut self, d: Diagnostic) {
        self.items.push(d);
    }
    pub fn has_errors(&self) -> bool {
        self.items.iter().any(|d| d.severity == Severity::Error)
    }
    pub fn warnings(&self) -> usize {
        self.items
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count()
    }
    pub fn errors(&self) -> usize {
        self.items
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }
    /// Render all diagnostics with source excerpts.
    pub fn render(&self, map: &SourceMap) -> String {
        let mut out = String::new();
        for d in &self.items {
            render_diagnostic(&mut out, map, d);
        }
        out
    }
    /// Emit diagnostics to stderr in rendered form; returns true if errors exist.
    pub fn emit(&self, map: &SourceMap) -> bool {
        eprint!("{}", self.render(map));
        self.has_errors()
    }
}

fn render_diagnostic(out: &mut String, map: &SourceMap, d: &Diagnostic) {
    let file = map.get(d.file);
    let (line, col) = file.map(|f| f.line_col(d.span.start)).unwrap_or((0, 0));
    let fname = file
        .map(|f| f.name.clone())
        .unwrap_or_else(|| "<unknown>".into());
    let path: &Path = file
        .map(|f| f.path.as_path())
        .unwrap_or_else(|| Path::new(""));

    out.push_str(&format!(
        "{}: {} [{}]\n  --> {}:{}:{}\n",
        d.severity,
        d.message,
        d.code,
        if path.as_os_str().is_empty() {
            fname.clone()
        } else {
            path.display().to_string()
        },
        line,
        col
    ));

    if let Some(f) = file {
        let text = f.line_text(d.span.start);
        let (_, col0) = f.line_col(d.span.start);
        let len = d.span.end.saturating_sub(d.span.start).max(1);
        out.push_str(&format!(
            "   |\n{:>4} | {}\n   | {}{}\n",
            line,
            text,
            " ".repeat(col0.saturating_sub(1)),
            "^".repeat(len.min(60))
        ));
        for (lf, lspan, msg) in &d.labels {
            if let Some(lf) = map.get(*lf) {
                let (ll, lc) = lf.line_col(lspan.start);
                out.push_str(&format!(
                    "   = note: {} at {}:{}:{} ({})\n",
                    msg,
                    lf.name,
                    ll,
                    lc,
                    lf.slice(*lspan)
                ));
            }
        }
    }
    if let Some(s) = &d.suggestion {
        out.push_str(&format!("   = help: {}\n", s));
    }
    out.push('\n');
}
