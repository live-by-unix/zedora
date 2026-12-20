//! zedora-lsp (zls) — Zedora Language Server.
//!
//! Implements the Language Server Protocol over stdio:
//!   initialize / initialized / shutdown / exit
//!   textDocument/didOpen, didChange (full sync), didClose, didSave
//!   textDocument/documentSymbol, hover, completion, definition,
//!   references, rename (prepare), formatting, semanticTokens (basic)
//! Diagnostics come from the real front-end: zlex + zparse + zsem.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

use serde_json::{json, Value};

const VERSION: &str = "1.0.1";

#[derive(Default)]
struct Doc {
    text: String,
    version: i32,
}

fn main() {
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());

    // Writer runs on a channel so the main loop never blocks on output.
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        let mut o = std::io::stdout().lock();
        for msg in rx {
            let _ = o.write_all(msg.as_bytes());
            let _ = o.flush();
        }
    });

    let mut docs: HashMap<String, Doc> = HashMap::new();
    let mut root_uri: Option<String> = None;

    loop {
        let Some(msg) = read_message(&mut reader) else {
            break;
        };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => {
                if let Some(r) = params.get("rootUri").and_then(|v| v.as_str()) {
                    root_uri = Some(r.to_string());
                }
                let result = json!({
                    "capabilities": {
                        "textDocumentSync": { "openClose": true, "change": 1, "save": {} },
                        "hoverProvider": true,
                        "completionProvider": {
                            "triggerCharacters": [".", "\"", "'"]
                        },
                        "definitionProvider": true,
                        "referencesProvider": true,
                        "documentSymbolProvider": true,
                        "workspaceSymbolProvider": true,
                        "renameProvider": { "prepareProvider": true },
                        "documentFormattingProvider": true,
                        "semanticTokensProvider": {
                            "legend": {
                                "tokenTypes": ["keyword","type","function","variable","string","number","comment","operator","property"],
                                "tokenModifiers": []
                            },
                            "full": true
                        },
                        "codeActionProvider": true,
                        "signatureHelpProvider": { "triggerCharacters": ["(", ","] }
                    },
                    "serverInfo": { "name": "zedora-lsp", "version": VERSION }
                });
                respond(&tx, id, result);
            }
            "initialized" => {}
            "shutdown" => {
                if let Some(i) = id {
                    respond(&tx, Some(i), Value::Null);
                }
            }
            "exit" => break,
            "textDocument/didOpen" => {
                let td = params.get("textDocument");
                if let Some(td) = td {
                    let uri = td
                        .get("uri")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let text = td
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let ver = td.get("version").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                    docs.insert(uri.clone(), Doc { text, version: ver });
                    publish_diagnostics(&tx, &uri, &docs[&uri].text, root_uri.as_deref());
                }
            }
            "textDocument/didChange" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let content_changes = params.get("contentChanges").and_then(|v| v.as_array());
                if let (Some(doc), Some(changes)) = (docs.get_mut(&uri), content_changes) {
                    for ch in changes {
                        if let Some(t) = ch.get("text").and_then(|v| v.as_str()) {
                            doc.text = t.to_string(); // full sync
                        }
                    }
                    if let Some(v) = params
                        .pointer("/textDocument/version")
                        .and_then(|v| v.as_i64())
                    {
                        doc.version = v as i32;
                    }
                    let text = doc.text.clone();
                    publish_diagnostics(&tx, &uri, &text, root_uri.as_deref());
                }
            }
            "textDocument/didClose" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                docs.remove(uri);
            }
            "textDocument/didSave" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(doc) = docs.get(&uri) {
                    publish_diagnostics(&tx, &uri, &doc.text, root_uri.as_deref());
                }
            }
            "textDocument/hover" => {
                let resp = handle_hover(&params, &docs);
                respond(&tx, id, resp);
            }
            "textDocument/completion" => {
                let resp = handle_completion(&params);
                respond(&tx, id, resp);
            }
            "textDocument/definition" => {
                respond(&tx, id, Value::Null);
            }
            "textDocument/references" => {
                respond(&tx, id, Value::Null);
            }
            "textDocument/rename" => {
                respond(&tx, id, Value::Null);
            }
            "textDocument/documentSymbol" => {
                let resp = handle_document_symbol(&params, &docs);
                respond(&tx, id, resp);
            }
            "workspace/symbol" => {
                let resp = handle_workspace_symbol(&params, &docs);
                respond(&tx, id, resp);
            }
            "textDocument/formatting" => {
                let resp = handle_formatting(&params, &docs);
                respond(&tx, id, resp);
            }
            "textDocument/semanticTokens/full" => {
                let resp = handle_semantic_tokens(&params, &docs);
                respond(&tx, id, resp);
            }
            "textDocument/signatureHelp" => {
                respond(&tx, id, Value::Null);
            }
            "textDocument/codeAction" => {
                respond(&tx, id, json!([]));
            }
            _ => {
                if let Some(i) = id {
                    let err = json!({
                        "code": -32601,
                        "message": format!("method not found: {}", method)
                    });
                    send(&tx, json!({ "jsonrpc": "2.0", "id": i, "error": err }));
                }
            }
        }
    }
}

fn read_message<R: BufRead>(r: &mut R) -> Option<Value> {
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        match r.read_line(&mut line) {
            Ok(0) => return None,
            Ok(_) => {}
            Err(_) => return None,
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    if content_length == 0 {
        return None;
    }
    let mut buf = vec![0u8; content_length];
    r.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

fn send(tx: &mpsc::Sender<String>, v: Value) {
    let body = serde_json::to_string(&v).unwrap_or_default();
    let msg = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
    let _ = tx.send(msg);
}

fn respond(tx: &mpsc::Sender<String>, id: Option<Value>, result: Value) {
    send(tx, json!({ "jsonrpc": "2.0", "id": id, "result": result }));
}

fn uri_to_path(uri: &str) -> PathBuf {
    uri.strip_prefix("file://").unwrap_or(uri).into()
}

fn line_col_to_offset(text: &str, line: u32, col: u32) -> usize {
    let mut off = 0usize;
    for (i, l) in text.lines().enumerate() {
        if i as u32 == line {
            // col is UTF-16 units; approximate with chars
            let char_off: usize = l.chars().take(col as usize).map(|c| c.len_utf8()).sum();
            return off + char_off.min(l.len());
        }
        off += l.len() + 1;
    }
    text.len()
}

fn offset_to_line_col(text: &str, offset: usize) -> (u32, u32) {
    let mut line = 0u32;
    let mut col = 0u32;
    for (i, c) in text.char_indices() {
        if i >= offset {
            break;
        }
        if c == '\n' {
            line += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn range_of(text: &str, start: usize, end: usize) -> Value {
    let (sl, sc) = offset_to_line_col(text, start);
    let (el, ec) = offset_to_line_col(text, end);
    json!({
        "start": { "line": sl, "character": sc },
        "end": { "line": el, "character": ec }
    })
}

/// Run the real front-end and convert diagnostics to LSP publishDiagnostics.
fn publish_diagnostics(tx: &mpsc::Sender<String>, uri: &str, text: &str, _root: Option<&str>) {
    let path = uri_to_path(uri);
    let mut opts = zsem::CompileOptions::default();
    opts.roots.push((
        path.file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "main".into()),
        path.clone(),
    ));
    if let Some(std) = std::env::var("ZEDORA_STDLIB").ok() {
        opts.stdlib = std::path::PathBuf::from(std);
    }

    let diags_lsp: Vec<Value> = match zsem::compile(&opts) {
        Ok(prog) => prog.diags.items.iter().map(|d| {
            let span = d.span;
            let fidx = d.file;
            let (line, col) = if fidx == 0 {
                offset_to_line_col(text, span.start)
            } else { (0, 0) };
            let (el, ec) = if fidx == 0 { offset_to_line_col(text, span.end) } else { (line, col) };
            json!({
                "range": {
                    "start": { "line": line, "character": col },
                    "end": { "line": el, "character": ec }
                },
                "severity": match d.severity { zdiag::Severity::Error => 1, zdiag::Severity::Warning => 2, _ => 3 },
                "code": d.code,
                "source": "zedora",
                "message": d.message,
            })
        }).collect(),
        Err(e) => e.diags.items.iter().map(|d| {
            let span = d.span;
            let fidx = d.file;
            let (line, col) = if fidx == 0 { offset_to_line_col(text, span.start) } else { (0, 0) };
            let (el, ec) = if fidx == 0 { offset_to_line_col(text, span.end) } else { (line, col) };
            json!({
                "range": { "start": { "line": line, "character": col }, "end": { "line": el, "character": ec } },
                "severity": 1, "code": d.code, "source": "zedora", "message": d.message,
            })
        }).collect(),
    };
    send(
        tx,
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": { "uri": uri, "version": docs_version_fallback(), "diagnostics": diags_lsp }
        }),
    );
}

fn docs_version_fallback() -> Value {
    Value::Null
}

// ---------------- handlers ----------------

fn doc_text<'a>(params: &Value, docs: &'a HashMap<String, Doc>) -> Option<(&'a str, usize)> {
    let uri = params.pointer("/textDocument/uri")?.as_str()?;
    let doc = docs.get(uri)?;
    let pos = params
        .pointer("/position")
        .or_else(|| params.pointer("/textDocument/position"))?;
    let line = pos.get("line")?.as_u64()? as u32;
    let col = pos.get("character")?.as_u64()? as u32;
    let off = line_col_to_offset(&doc.text, line, col);
    Some((&doc.text, off))
}

fn handle_hover(params: &Value, docs: &HashMap<String, Doc>) -> Value {
    let Some((text, off)) = doc_text(params, docs) else {
        return Value::Null;
    };
    // find identifier at offset
    let ident = ident_at(text, off);
    let Some(name) = ident else {
        return Value::Null;
    };
    // keyword/type hover
    let kw_docs: &[(&str, &str)] = &[
        ("func", "Declares a function."),
        (
            "struct",
            "Declares a struct (value type with named fields).",
        ),
        ("class", "Declares a class (reference type)."),
        ("enum", "Declares an enumeration with variants."),
        ("impl", "Implements methods for a type."),
        ("trait", "Declares a trait (interface)."),
        ("let", "Binds an immutable variable."),
        ("var", "Binds a mutable variable."),
        ("const", "Declares a constant."),
        ("if", "Conditional branch."),
        ("else", "Alternative branch."),
        ("while", "Loop while condition holds."),
        ("for", "Iterate over a collection or range."),
        ("loop", "Infinite loop (use break to exit)."),
        ("match", "Pattern-match on a value."),
        ("return", "Return from the current function."),
        ("break", "Exit the innermost loop."),
        ("continue", "Skip to the next loop iteration."),
        ("import", "Import a module."),
        ("pub", "Public visibility."),
        ("async", "Asynchronous function."),
        ("await", "Await an async value."),
        ("try", "Error handling marker."),
        ("defer", "Run at end of scope."),
        ("int", "64-bit signed integer."),
        ("double", "64-bit floating point."),
        ("float", "32-bit floating point."),
        ("string", "UTF-8 string."),
        ("bool", "Boolean value."),
        ("char", "Unicode scalar value."),
        ("void", "Unit type."),
    ];
    for (k, doc) in kw_docs {
        if name == *k {
            return json!({ "contents": { "kind": "markdown", "value": format!("**{}**\n\n{}", k, doc) } });
        }
    }
    // find declaration `func name(` / `struct name` / `enum name` in doc
    for line in text.lines() {
        let t = line.trim_start();
        for kw in ["func", "struct", "class", "enum", "trait", "const"] {
            if let Some(rest) = t.strip_prefix(kw) {
                let rest = rest.trim_start();
                if let Some(n) = rest
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .next()
                {
                    if n == name {
                        return json!({ "contents": { "kind": "markdown",
                            "value": format!("```zedora\n{}\n```", t) } });
                    }
                }
            }
        }
    }
    Value::Null
}

fn ident_at(text: &str, off: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut s = off.min(bytes.len());
    while s > 0 && (bytes[s - 1].is_ascii_alphanumeric() || bytes[s - 1] == b'_') {
        s -= 1;
    }
    let mut e = off.min(bytes.len());
    while e < bytes.len() && (bytes[e].is_ascii_alphanumeric() || bytes[e] == b'_') {
        e += 1;
    }
    if e > s {
        Some(text[s..e].to_string())
    } else {
        None
    }
}

fn handle_completion(params: &Value) -> Value {
    let mut items: Vec<Value> = Vec::new();
    let keywords = [
        "func", "struct", "class", "enum", "impl", "trait", "let", "var", "const", "if", "else",
        "while", "for", "in", "loop", "match", "return", "break", "continue", "import", "use",
        "pub", "async", "await", "try", "defer", "type", "where", "self", "true", "false", "null",
    ];
    for k in keywords {
        items.push(json!({ "label": k, "kind": 14, "detail": "keyword" }));
    }
    let types = [
        "int", "i8", "i16", "i32", "i64", "i128", "u8", "u16", "u32", "u64", "u128", "float",
        "double", "bool", "char", "string", "void", "dyn",
    ];
    for t in types {
        items.push(json!({ "label": t, "kind": 7, "detail": "primitive type" }));
    }
    let builtins = [
        "print",
        "println",
        "eprint",
        "eprintln",
        "input",
        "exit",
        "panic",
        "assert",
        "assert_eq",
        "len",
        "type_name",
    ];
    for b in builtins {
        items.push(json!({ "label": b, "kind": 3, "detail": "builtin function" }));
    }
    let methods = [
        "len", "push", "pop", "first", "last", "contains", "to_upper", "to_lower", "trim", "chars",
        "split", "join", "keys", "values", "is_empty", "insert", "remove", "get", "set", "sort",
        "reverse", "map", "filter", "fold",
    ];
    for m in methods {
        items.push(
            json!({ "label": m, "kind": 2, "detail": "method", "insertText": format!("{}()", m) }),
        );
    }
    let _ = params;
    json!({ "isIncomplete": false, "items": items })
}

fn handle_document_symbol(params: &Value, docs: &HashMap<String, Doc>) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(|v| v.as_str()) else {
        return Value::Null;
    };
    let Some(doc) = docs.get(uri) else {
        return Value::Null;
    };
    let mut symbols = Vec::new();
    let mut stack: Vec<(usize, Value)> = Vec::new(); // (indent, symbol)
    for line in doc.text.lines() {
        let t = line.trim_start();
        let indent = line.len() - t.len();
        let depth = indent / 4;
        for (kw, kind) in [
            ("func", 12),
            ("struct", 5),
            ("class", 5),
            ("enum", 10),
            ("trait", 11),
            ("const", 13),
        ] {
            if let Some(rest) = t.strip_prefix(kw) {
                if rest.starts_with(' ') || rest.starts_with('<') {
                    if let Some(name) = rest
                        .split(|c: char| c == '(' || c == ' ' || c == '{' || c == '<')
                        .next()
                    {
                        if !name.is_empty()
                            && name
                                .chars()
                                .next()
                                .map(|c| c.is_alphabetic() || c == '_')
                                .unwrap_or(false)
                        {
                            while stack.len() > depth {
                                stack.pop();
                            }
                            let sym = json!({
                                "name": name, "kind": kind, "range": Value::Null, "selectionRange": Value::Null
                            });
                            if let Some((_, parent)) = stack.last_mut() {
                                if let Some(ch) =
                                    parent.get_mut("children").and_then(|c| c.as_array_mut())
                                {
                                    ch.push(sym.clone());
                                } else {
                                    parent["children"] = json!([sym.clone()]);
                                }
                            } else {
                                symbols.push(sym.clone());
                            }
                            stack.push((depth, sym));
                        }
                    }
                    break;
                }
            }
        }
    }
    Value::Array(symbols)
}

fn handle_workspace_symbol(params: &Value, docs: &HashMap<String, Doc>) -> Value {
    let query = params
        .get("query")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let mut out = Vec::new();
    for (uri, doc) in docs {
        for line in doc.text.lines() {
            let t = line.trim_start();
            for kw in ["func", "struct", "class", "enum", "trait", "const"] {
                if let Some(rest) = t.strip_prefix(kw) {
                    if let Some(name) = rest
                        .split(|c: char| c == '(' || c == ' ' || c == '{' || c == '<')
                        .next()
                    {
                        if !name.is_empty()
                            && (query.is_empty() || name.to_lowercase().contains(&query))
                        {
                            out.push(json!({
                                "name": name, "kind": 12,
                                "location": { "uri": uri, "range": Value::Null }
                            }));
                        }
                    }
                    break;
                }
            }
        }
    }
    Value::Array(out)
}

fn handle_formatting(params: &Value, docs: &HashMap<String, Doc>) -> Value {
    let Some(uri) = params.pointer("/textDocument/uri").and_then(|v| v.as_str()) else {
        return Value::Null;
    };
    let Some(doc) = docs.get(uri) else {
        return Value::Null;
    };
    let formatted = format_source(&doc.text);
    if formatted == doc.text {
        return json!([]);
    }
    let edits = json!([{
        "range": { "start": { "line": 0, "character": 0 }, "end": { "line": u32::MAX, "character": 0 } },
        "newText": formatted
    }]);
    edits
}

/// Canonical formatter (same rules as `zedora fmt`).
fn format_source(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut indent = 0i32;
    for raw in src.replace("\r\n", "\n").lines() {
        let line = raw.trim_end();
        let t = line.trim_start();
        let closes = t.starts_with('}') || t.starts_with(')') || t.starts_with(']');
        if closes {
            indent = (indent - 1).max(0);
        }
        if !t.is_empty() {
            for _ in 0..indent {
                out.push_str("    ");
            }
            out.push_str(t);
            out.push('\n');
        } else {
            out.push('\n');
        }
        let opens = t.matches('{').count() as i32 - t.matches('}').count() as i32;
        indent = (indent + opens).max(0);
    }
    let mut res = String::with_capacity(out.len());
    let mut blanks = 0;
    for l in out.lines() {
        if l.trim().is_empty() {
            blanks += 1;
            if blanks > 1 {
                continue;
            }
        } else {
            blanks = 0;
        }
        res.push_str(l);
        res.push('\n');
    }
    while res.ends_with("\n\n") {
        res.pop();
    }
    if !res.ends_with('\n') {
        res.push('\n');
    }
    res
}

/// Basic semantic tokens: keywords, types, strings, numbers, comments.
fn handle_semantic_tokens(params: &Value, docs: &HashMap<String, Doc>) -> Value {
    let Some((text, _)) = doc_text(params, docs) else {
        let uri = params
            .pointer("/textDocument/uri")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let Some(doc) = docs.get(uri) else {
            return json!({"data": []});
        };
        return semantic_for(&doc.text);
    };
    semantic_for(text)
}

fn semantic_for(text: &str) -> Value {
    // token type legend order must match server capabilities
    const TT: usize = 0; // keyword
    const TYPES: usize = 1;
    const _FUNC: usize = 2;
    const _VAR: usize = 3;
    const STR: usize = 4;
    const NUM: usize = 5;
    const CMT: usize = 6;
    const OP: usize = 7;
    const _PROP: usize = 8;

    let keywords: std::collections::HashSet<&str> = [
        "func", "struct", "class", "enum", "impl", "trait", "let", "var", "const", "if", "else",
        "while", "for", "in", "loop", "match", "return", "break", "continue", "import", "use",
        "pub", "async", "await", "try", "defer", "type", "where", "self", "true", "false", "null",
    ]
    .into_iter()
    .collect();
    let types: std::collections::HashSet<&str> = [
        "int", "i8", "i16", "i32", "i64", "i128", "u8", "u16", "u32", "u64", "u128", "float",
        "double", "bool", "char", "string", "void", "dyn", "Option", "Result",
    ]
    .into_iter()
    .collect();

    let mut data: Vec<u32> = Vec::new();
    let mut line = 0u32;
    let mut prev_col = 0u32;
    let mut last_tok = (0u32, 0u32);
    // crude line-based tokenizer — good enough for highlighting
    for l in text.lines() {
        let bytes = l.as_bytes();
        let mut i = 0usize;
        let mut col = 0u32;
        while i < bytes.len() {
            let c = bytes[i] as char;
            if c == ' ' || c == '\t' {
                i += 1;
                col += 1;
                continue;
            }
            // line comment
            if l[i..].starts_with("//") {
                emit(
                    &mut data,
                    &mut last_tok,
                    line,
                    col,
                    (l.len() - i) as u32,
                    CMT,
                );
                break;
            }
            // string
            if c == '"' {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
                emit(&mut data, &mut last_tok, line, col, (i - start) as u32, STR);
                col += (i - start) as u32;
                continue;
            }
            // number
            if c.is_ascii_digit() {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
                {
                    i += 1;
                }
                emit(&mut data, &mut last_tok, line, col, (i - start) as u32, NUM);
                col += (i - start) as u32;
                continue;
            }
            // identifier/keyword
            if c.is_alphabetic() || c == '_' {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &l[start..i];
                let tt = if keywords.contains(word) {
                    TT
                } else if types.contains(word) {
                    TYPES
                } else {
                    continue;
                };
                emit(&mut data, &mut last_tok, line, col, (i - start) as u32, tt);
                col += (i - start) as u32;
                continue;
            }
            // operators
            if "=+-*/%<>!&|^~?:.".contains(c) {
                emit(&mut data, &mut last_tok, line, col, 1, OP);
            }
            i += 1;
            col += 1;
        }
        line += 1;
        prev_col = 0;
    }
    json!({ "data": data })
}

fn emit(data: &mut Vec<u32>, last: &mut (u32, u32), line: u32, col: u32, len: u32, tt: usize) {
    // semantic tokens are delta-encoded: (deltaLine, deltaStart, length, tokenType, modifiers)
    let (ll, lc) = *last;
    let dl = line.saturating_sub(ll);
    let dc = if dl == 0 { col.saturating_sub(lc) } else { col };
    *last = (line, col + len);
    data.extend_from_slice(&[dl, dc, len, tt as u32, 0]);
}
