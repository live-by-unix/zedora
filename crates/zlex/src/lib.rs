//! Lexer for the Zedora programming language.

use zdiag::{Diagnostic, Diagnostics, SourceFile, Span};

/// Keywords recognized by the lexer. Soft/contextual keywords are lexed as
/// identifiers and disambiguated by the parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Keyword {
    Import,
    As,
    Func,
    Let,
    Var,
    Const,
    If,
    Else,
    While,
    For,
    In,
    Return,
    Break,
    Continue,
    Struct,
    Enum,
    Impl,
    Class,
    Trait,
    Interface,
    Match,
    Type,
    Where,
    True,
    False,
    Null,
    Pub,
    Priv,
    Static,
    Async,
    Await,
    Unsafe,
    Extern,
    New,
    SelfKw,
    This,
    Move,
    Ref,
    Mut,
    Defer,
    Try,
    Catch,
    Throw,
    Sizeof,
    Typeof,
    Is,
    Not,
    And,
    Or,
    Extends,
    Final,
    Override,
    Virtual,
    Abstract,
    Namespace,
    Using,
    Module,
    Select,
    Case,
    Default,
    Loop,
    Do,
    Switch,
    Goto,
    Get,
    Set,
    Yield,
    From,
    With,
    Lock,
    Fixed,
    Checked,
    Unchecked,
    Operator,
    Partial,
    Record,
    Init,
    Del,
    Global,
    Alignof,
    Base,
    Until,
    On,
    Mod,
    Xor,
    Imp,
    Like,
    IsNot,
    AsType,
}

/// Token kinds produced by the lexer.
#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Keyword(Keyword),
    IntLit {
        text: String,
        suffix: Option<String>,
    },
    FloatLit {
        text: String,
        suffix: Option<String>,
    },
    StrLit {
        cooked: String,
    },
    CharLit(char),
    Lifetime(String),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Colon,
    DoubleColon,
    Dot,
    DotDot,
    DotDotEq,
    Arrow,
    FatArrow,
    Question,
    QuestionQuestion,
    At,
    Hash,
    Dollar,
    Backslash,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    Amp,
    Pipe,
    Tilde,
    Eq,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    AndAnd,
    OrOr,
    Not,
    Shl,
    Shr,
    ShlEq,
    ShrEq,
    /// `///` or `//!` doc comment (text without the marker).
    DocComment(String),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    /// 1-based line of the token start.
    pub line: usize,
}

pub struct LexResult {
    pub tokens: Vec<Token>,
    pub diags: Diagnostics,
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic() || c == '$'
}
fn is_ident_cont(c: char) -> bool {
    c == '_' || c.is_alphanumeric() || c == '$'
}

const KEYWORDS: &[(&str, Keyword)] = &[
    ("import", Keyword::Import),
    ("as", Keyword::As),
    ("func", Keyword::Func),
    ("fn", Keyword::Func),
    ("let", Keyword::Let),
    ("var", Keyword::Var),
    ("const", Keyword::Const),
    ("if", Keyword::If),
    ("else", Keyword::Else),
    ("while", Keyword::While),
    ("for", Keyword::For),
    ("in", Keyword::In),
    ("return", Keyword::Return),
    ("break", Keyword::Break),
    ("continue", Keyword::Continue),
    ("struct", Keyword::Struct),
    ("enum", Keyword::Enum),
    ("impl", Keyword::Impl),
    ("class", Keyword::Class),
    ("trait", Keyword::Trait),
    ("interface", Keyword::Interface),
    ("match", Keyword::Match),
    ("type", Keyword::Type),
    ("where", Keyword::Where),
    ("true", Keyword::True),
    ("false", Keyword::False),
    ("null", Keyword::Null),
    ("pub", Keyword::Pub),
    ("public", Keyword::Pub),
    ("priv", Keyword::Priv),
    ("private", Keyword::Priv),
    ("static", Keyword::Static),
    ("async", Keyword::Async),
    ("await", Keyword::Await),
    ("unsafe", Keyword::Unsafe),
    ("extern", Keyword::Extern),
    ("new", Keyword::New),
    ("self", Keyword::SelfKw),
    ("this", Keyword::This),
    ("me", Keyword::This),
    ("move", Keyword::Move),
    ("ref", Keyword::Ref),
    ("mut", Keyword::Mut),
    ("defer", Keyword::Defer),
    ("try", Keyword::Try),
    ("catch", Keyword::Catch),
    ("throw", Keyword::Throw),
    ("sizeof", Keyword::Sizeof),
    ("alignof", Keyword::Alignof),
    ("typeof", Keyword::Typeof),
    ("is", Keyword::Is),
    ("isnot", Keyword::IsNot),
    ("not", Keyword::Not),
    ("and", Keyword::And),
    ("andalso", Keyword::And),
    ("or", Keyword::Or),
    ("orelse", Keyword::Or),
    ("extends", Keyword::Extends),
    ("final", Keyword::Final),
    ("override", Keyword::Override),
    ("virtual", Keyword::Virtual),
    ("abstract", Keyword::Abstract),
    ("namespace", Keyword::Namespace),
    ("region", Keyword::Namespace),
    ("using", Keyword::Using),
    ("module", Keyword::Module),
    ("select", Keyword::Select),
    ("case", Keyword::Case),
    ("default", Keyword::Default),
    ("loop", Keyword::Loop),
    ("do", Keyword::Do),
    ("until", Keyword::Until),
    ("switch", Keyword::Switch),
    ("goto", Keyword::Goto),
    ("get", Keyword::Get),
    ("set", Keyword::Set),
    ("yield", Keyword::Yield),
    ("from", Keyword::From),
    ("with", Keyword::With),
    ("lock", Keyword::Lock),
    ("fixed", Keyword::Fixed),
    ("checked", Keyword::Checked),
    ("unchecked", Keyword::Unchecked),
    ("operator", Keyword::Operator),
    ("partial", Keyword::Partial),
    ("record", Keyword::Record),
    ("init", Keyword::Init),
    ("del", Keyword::Del),
    ("global", Keyword::Global),
    ("base", Keyword::Base),
    ("mybase", Keyword::Base),
    ("myclass", Keyword::Class),
    ("mod", Keyword::Mod),
    ("xor", Keyword::Xor),
    ("imp", Keyword::Imp),
    ("like", Keyword::Like),
    ("astype", Keyword::AsType),
    ("on", Keyword::On),
];

/// Lex `src` into tokens, reporting diagnostics into `diags`.
pub fn lex(file: &SourceFile, _file_idx: usize, diags: &mut Diagnostics) -> Vec<Token> {
    let src = file.src.as_bytes();
    let mut i = 0usize;
    let mut tokens = Vec::new();
    let mut line = 1usize;

    macro_rules! push {
        ($kind:expr, $start:expr, $end:expr) => {{
            tokens.push(Token {
                kind: $kind,
                span: Span::new($start, $end),
                line,
            });
        }};
    }

    while i < src.len() {
        let b = src[i];
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            continue;
        }
        if b == b'\n' {
            i += 1;
            line += 1;
            continue;
        }

        // comments
        if b == b'/' && i + 1 < src.len() && src[i + 1] == b'/' {
            let start = i;
            let doc = i + 2 < src.len() && (src[i + 2] == b'/' || src[i + 2] == b'!');
            while i < src.len() && src[i] != b'\n' {
                i += 1;
            }
            if doc {
                let text = file.src[start + 3..i].trim().to_string();
                push!(TokenKind::DocComment(text), start, i);
            }
            continue;
        }
        if b == b'/' && i + 1 < src.len() && src[i + 1] == b'*' {
            let start = i;
            let mut depth = 1usize;
            i += 2;
            while i < src.len() && depth > 0 {
                if i + 1 < src.len() && src[i] == b'/' && src[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if i + 1 < src.len() && src[i] == b'*' && src[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    if src[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
            if depth > 0 {
                diags.error(Diagnostic::error(
                    0,
                    Span::new(start, i),
                    "Z0101",
                    "unterminated block comment",
                ));
            }
            continue;
        }

        // identifiers / keywords (ASCII fast path; unicode alpha -> error below)
        if b.is_ascii() && is_ident_start(b as char) {
            let start = i;
            while i < src.len() && is_ident_cont(src[i] as char) && src[i].is_ascii() {
                i += 1;
            }
            let text = &file.src[start..i];
            let kind = KEYWORDS
                .iter()
                .find(|(k, _)| *k == text)
                .map(|(_, kw)| TokenKind::Keyword(*kw))
                .unwrap_or_else(|| TokenKind::Ident(text.to_string()));
            push!(kind, start, i);
            continue;
        }

        // numbers
        if b.is_ascii_digit() || (b == b'.' && i + 1 < src.len() && src[i + 1].is_ascii_digit()) {
            let start = i;
            let mut is_float = false;
            if b == b'0'
                && i + 1 < src.len()
                && matches!(src[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
            {
                i += 2;
                while i < src.len() && (src[i].is_ascii_alphanumeric() || src[i] == b'_') {
                    i += 1;
                }
            } else {
                while i < src.len() && (src[i].is_ascii_digit() || src[i] == b'_') {
                    i += 1;
                }
                if i < src.len() && src[i] == b'.' && !(i + 1 < src.len() && src[i + 1] == b'.') {
                    is_float = true;
                    i += 1;
                    while i < src.len() && (src[i].is_ascii_digit() || src[i] == b'_') {
                        i += 1;
                    }
                }
                if i < src.len() && (src[i] == b'e' || src[i] == b'E') {
                    let mut j = i + 1;
                    if j < src.len() && (src[j] == b'+' || src[j] == b'-') {
                        j += 1;
                    }
                    if j < src.len() && src[j].is_ascii_digit() {
                        is_float = true;
                        i = j;
                        while i < src.len() && (src[i].is_ascii_digit() || src[i] == b'_') {
                            i += 1;
                        }
                    }
                }
            }
            let mut suffix = String::new();
            // Suffixes may contain digits (`i8`, `u128`, `f32`), but must
            // start with an ASCII letter.
            while i < src.len() && (src[i].is_ascii_alphanumeric() || src[i] == b'_') {
                suffix.push(src[i] as char);
                i += 1;
            }
            let text = file.src[start..i - suffix.len()].replace('_', "");
            let sfx = if suffix.is_empty() {
                None
            } else {
                Some(suffix)
            };
            if is_float {
                push!(TokenKind::FloatLit { text, suffix: sfx }, start, i);
            } else {
                push!(TokenKind::IntLit { text, suffix: sfx }, start, i);
            }
            continue;
        }

        // string literal
        if b == b'"' {
            let start = i;
            i += 1;
            let mut cooked = String::new();
            let mut ok = false;
            while i < src.len() {
                let ch = src[i];
                if ch == b'"' {
                    i += 1;
                    ok = true;
                    break;
                }
                if ch == b'\n' {
                    break;
                }
                if ch == b'\\' && i + 1 < src.len() {
                    let n = src[i + 1];
                    match n {
                        b'n' => {
                            cooked.push('\n');
                            i += 2;
                        }
                        b't' => {
                            cooked.push('\t');
                            i += 2;
                        }
                        b'r' => {
                            cooked.push('\r');
                            i += 2;
                        }
                        b'0' => {
                            cooked.push('\0');
                            i += 2;
                        }
                        b'\\' => {
                            cooked.push('\\');
                            i += 2;
                        }
                        b'"' => {
                            cooked.push('"');
                            i += 2;
                        }
                        b'\'' => {
                            cooked.push('\'');
                            i += 2;
                        }
                        b'{' => {
                            cooked.push('\u{E000}');
                            i += 2;
                        }
                        b'}' => {
                            cooked.push('\u{E001}');
                            i += 2;
                        }
                        b'u' if i + 2 < src.len() && src[i + 2] == b'{' => {
                            let mut j = i + 3;
                            let mut hex = String::new();
                            while j < src.len() && src[j] != b'}' && hex.len() < 8 {
                                hex.push(src[j] as char);
                                j += 1;
                            }
                            if j < src.len() && src[j] == b'}' {
                                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                                    Some(c) => cooked.push(c),
                                    None => diags.error(Diagnostic::error(
                                        0,
                                        Span::new(start, j + 1),
                                        "Z0102",
                                        "invalid unicode escape",
                                    )),
                                }
                                i = j + 1;
                                continue;
                            }
                            diags.error(Diagnostic::error(
                                0,
                                Span::new(i, i + 2),
                                "Z0102",
                                "malformed unicode escape",
                            ));
                            i += 2;
                        }
                        _ => {
                            diags.error(Diagnostic::error(
                                0,
                                Span::new(i, i + 2),
                                "Z0102",
                                format!("unknown escape sequence '\\{}'", n as char),
                            ));
                            cooked.push(n as char);
                            i += 2;
                        }
                    }
                    continue;
                }
                let ch_len = utf8_len(src[i]);
                cooked.push_str(&file.src[i..(i + ch_len).min(file.src.len())]);
                i += ch_len;
            }
            if !ok {
                diags.error(Diagnostic::error(
                    0,
                    Span::new(start, i),
                    "Z0103",
                    "unterminated string literal",
                ));
            }
            push!(TokenKind::StrLit { cooked }, start, i);
            continue;
        }

        // char literal or lifetime
        if b == b'\'' {
            // Look ahead: a char literal has a closing quote within a few bytes.
            let mut j = i + 1;
            let mut is_char = false;
            let mut steps = 0;
            while j < src.len() && steps < 12 {
                if src[j] == b'\'' {
                    is_char = true;
                    break;
                }
                if src[j] == b'\n' {
                    break;
                }
                if src[j] == b'\\' {
                    j += 2;
                    steps += 2;
                    continue;
                }
                j += 1;
                steps += 1;
            }
            if is_char {
                let start = i;
                i += 1;
                let mut val: Option<char> = None;
                if i < src.len() && src[i] == b'\\' && i + 1 < src.len() {
                    let c = match src[i + 1] {
                        b'n' => Some('\n'),
                        b't' => Some('\t'),
                        b'r' => Some('\r'),
                        b'0' => Some('\0'),
                        b'\\' => Some('\\'),
                        b'\'' => Some('\''),
                        b'"' => Some('"'),
                        _ => None,
                    };
                    if let Some(c) = c {
                        val = Some(c);
                        i += 2;
                    }
                } else if i < src.len() {
                    let len = utf8_len(src[i]);
                    let s = &file.src[i..(i + len).min(file.src.len())];
                    val = s.chars().next();
                    i += len;
                }
                if i < src.len() && src[i] == b'\'' {
                    i += 1;
                }
                match val {
                    Some(c) => push!(TokenKind::CharLit(c), start, i),
                    None => {
                        diags.error(Diagnostic::error(
                            0,
                            Span::new(start, i),
                            "Z0104",
                            "invalid character literal",
                        ));
                        push!(TokenKind::CharLit(' '), start, i);
                    }
                }
            } else {
                let start = i;
                i += 1;
                while i < src.len() && is_ident_cont(src[i] as char) && src[i].is_ascii() {
                    i += 1;
                }
                push!(
                    TokenKind::Lifetime(file.src[start..i].to_string()),
                    start,
                    i
                );
            }
            continue;
        }

        // multi-char operators
        let rest = &file.src[i..];
        if rest.starts_with("<<=") {
            push!(TokenKind::ShlEq, i, i + 3);
            i += 3;
            continue;
        }
        if rest.starts_with(">>=") {
            push!(TokenKind::ShrEq, i, i + 3);
            i += 3;
            continue;
        }
        if rest.starts_with("..=") {
            push!(TokenKind::DotDotEq, i, i + 3);
            i += 3;
            continue;
        }
        let two = rest.get(..2).unwrap_or("");
        let two_kind = match two {
            "==" => Some(TokenKind::EqEq),
            "!=" => Some(TokenKind::NotEq),
            "<=" => Some(TokenKind::LtEq),
            ">=" => Some(TokenKind::GtEq),
            "+=" => Some(TokenKind::PlusEq),
            "-=" => Some(TokenKind::MinusEq),
            "*=" => Some(TokenKind::StarEq),
            "/=" => Some(TokenKind::SlashEq),
            "%=" => Some(TokenKind::PercentEq),
            "&&" => Some(TokenKind::AndAnd),
            "||" => Some(TokenKind::OrOr),
            "<<" => Some(TokenKind::Shl),
            ">>" => Some(TokenKind::Shr),
            ".." => Some(TokenKind::DotDot),
            "->" => Some(TokenKind::Arrow),
            "=>" => Some(TokenKind::FatArrow),
            "::" => Some(TokenKind::DoubleColon),
            "??" => Some(TokenKind::QuestionQuestion),
            _ => None,
        };
        if let Some(k) = two_kind {
            push!(k, i, i + 2);
            i += 2;
            continue;
        }
        let one_kind = match b {
            b'(' => Some(TokenKind::LParen),
            b')' => Some(TokenKind::RParen),
            b'{' => Some(TokenKind::LBrace),
            b'}' => Some(TokenKind::RBrace),
            b'[' => Some(TokenKind::LBracket),
            b']' => Some(TokenKind::RBracket),
            b',' => Some(TokenKind::Comma),
            b';' => Some(TokenKind::Semi),
            b':' => Some(TokenKind::Colon),
            b'.' => Some(TokenKind::Dot),
            b'?' => Some(TokenKind::Question),
            b'@' => Some(TokenKind::At),
            b'#' => Some(TokenKind::Hash),
            b'$' => Some(TokenKind::Dollar),
            b'\\' => Some(TokenKind::Backslash),
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            b'%' => Some(TokenKind::Percent),
            b'^' => Some(TokenKind::Caret),
            b'&' => Some(TokenKind::Amp),
            b'|' => Some(TokenKind::Pipe),
            b'~' => Some(TokenKind::Tilde),
            b'=' => Some(TokenKind::Eq),
            b'<' => Some(TokenKind::Lt),
            b'>' => Some(TokenKind::Gt),
            b'!' => Some(TokenKind::Not),
            _ => None,
        };
        if let Some(k) = one_kind {
            push!(k, i, i + 1);
            i += 1;
            continue;
        }
        let ch_len = utf8_len(b);
        let ch = &file.src[i..(i + ch_len).min(file.src.len())];
        diags.error(Diagnostic::error(
            0,
            Span::new(i, i + ch_len),
            "Z0106",
            format!("unexpected character '{}'", ch),
        ));
        i += ch_len;
    }
    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span::point(src.len()),
        line,
    });
    tokens
}

fn utf8_len(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b >> 5 == 0b110 {
        2
    } else if b >> 4 == 0b1110 {
        3
    } else {
        4
    }
}
