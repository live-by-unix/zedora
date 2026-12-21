//! Recursive-descent parser for Zedora.

use zast::*;
use zdiag::{Diagnostic, Diagnostics, SourceFile, Span};
use zlex::{Keyword, Token, TokenKind};

pub struct Parser<'a> {
    file: &'a SourceFile,
    file_idx: usize,
    tokens: Vec<Token>,
    pos: usize,
    pub diags: Diagnostics,
    /// Pending doc comments to attach to the next item.
    pending_docs: Vec<String>,
}

pub fn parse(file: &SourceFile, file_idx: usize, tokens: Vec<Token>) -> (Program, Diagnostics) {
    let mut p = Parser {
        file,
        file_idx,
        tokens,
        pos: 0,
        diags: Diagnostics::new(),
        pending_docs: Vec::new(),
    };
    let mut items = Vec::new();
    while !p.at_eof() {
        p.skip_semis();
        if p.at_eof() {
            break;
        }
        match p.parse_item() {
            Some(item) => items.push(item),
            None => p.synchronize(),
        }
    }
    (Program { items }, p.diags)
}

impl<'a> Parser<'a> {
    fn tok(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }
    fn peek(&self, n: usize) -> &Token {
        &self.tokens[(self.pos + n).min(self.tokens.len() - 1)]
    }
    fn at_eof(&self) -> bool {
        matches!(self.tok().kind, TokenKind::Eof)
    }
    fn span(&self) -> Span {
        self.tok().span
    }
    fn bump(&mut self) -> Token {
        let t = self.tok().clone();
        if !self.at_eof() {
            self.pos += 1;
        }
        t
    }
    fn check(&self, k: &TokenKind) -> bool {
        std::mem::discriminant(&self.tok().kind) == std::mem::discriminant(k)
    }
    fn check_kw(&self, kw: Keyword) -> bool {
        matches!(self.tok().kind, TokenKind::Keyword(k) if k == kw)
    }
    fn eat(&mut self, k: &TokenKind) -> bool {
        if self.check(k) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn eat_kw(&mut self, kw: Keyword) -> bool {
        if self.check_kw(kw) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, k: &TokenKind, what: &str) -> Option<Token> {
        if self.check(k) {
            Some(self.bump())
        } else {
            let t = self.tok();
            self.diags.error(Diagnostic::error(
                self.file_idx,
                t.span,
                "Z0201",
                format!("expected {}, found {}", what, describe(&t.kind)),
            ));
            None
        }
    }
    fn expect_kw(&mut self, kw: Keyword, what: &str) -> bool {
        self.eat_kw(kw)
    }
    fn error(&mut self, span: Span, msg: impl Into<String>) {
        self.diags
            .error(Diagnostic::error(self.file_idx, span, "Z0202", msg));
    }

    fn skip_semis(&mut self) {
        while matches!(self.tok().kind, TokenKind::Semi) {
            self.bump();
        }
    }

    /// Recover by skipping to the next likely item/statement boundary.
    fn synchronize(&mut self) {
        loop {
            match &self.tok().kind {
                TokenKind::Eof => break,
                TokenKind::Semi => {
                    self.bump();
                    break;
                }
                TokenKind::Keyword(
                    Keyword::Func
                    | Keyword::Struct
                    | Keyword::Enum
                    | Keyword::Impl
                    | Keyword::Import
                    | Keyword::Type
                    | Keyword::Const
                    | Keyword::Trait
                    | Keyword::Class
                    | Keyword::Namespace
                    | Keyword::Module
                    | Keyword::Pub
                    | Keyword::Priv
                    | Keyword::Static
                    | Keyword::Extern
                    | Keyword::Async
                    | Keyword::Unsafe
                    | Keyword::Let
                    | Keyword::Var
                    | Keyword::If
                    | Keyword::While
                    | Keyword::For
                    | Keyword::Return
                    | Keyword::Break
                    | Keyword::Continue
                    | Keyword::Match
                    | Keyword::Loop
                    | Keyword::Do
                    | Keyword::Defer
                    | Keyword::Try
                    | Keyword::New
                    | Keyword::Switch
                    | Keyword::Select,
                ) => break,
                TokenKind::RBrace => {
                    self.bump();
                    break;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    // ---------------- Items ----------------

    fn parse_item(&mut self) -> Option<Item> {
        let mut vis = Visibility::Public;
        let mut is_async = false;
        let mut is_static = false;
        let mut is_extern = false;
        let mut is_unsafe = false;
        let mut docs: Vec<String> = Vec::new();
        loop {
            match &self.tok().kind {
                TokenKind::DocComment(d) => {
                    docs.push(d.clone());
                    self.bump();
                }
                TokenKind::Keyword(Keyword::Pub) => {
                    vis = Visibility::Public;
                    self.bump();
                }
                TokenKind::Keyword(Keyword::Priv) => {
                    vis = Visibility::Private;
                    self.bump();
                }
                TokenKind::Keyword(Keyword::Static) => {
                    is_static = true;
                    self.bump();
                }
                TokenKind::Keyword(Keyword::Async) => {
                    is_async = true;
                    self.bump();
                }
                TokenKind::Keyword(Keyword::Extern) => {
                    is_extern = true;
                    self.bump();
                }
                TokenKind::Keyword(Keyword::Unsafe) => {
                    is_unsafe = true;
                    self.bump();
                }
                _ => break,
            }
        }
        let _ = (is_static, is_extern, is_unsafe);
        let start = self.span();
        let kind = match &self.tok().kind {
            TokenKind::Keyword(Keyword::Import) => ItemKind::Import(self.parse_import()),
            TokenKind::Keyword(Keyword::Func) => {
                let mut f = self.parse_func(false, is_async, false);
                f.is_extern = is_extern;
                ItemKind::Func(f)
            }
            TokenKind::Keyword(Keyword::Struct) => ItemKind::Struct(self.parse_struct(false)),
            TokenKind::Keyword(Keyword::Class) => ItemKind::Struct(self.parse_struct(true)),
            TokenKind::Keyword(Keyword::Enum) => ItemKind::Enum(self.parse_enum()),
            TokenKind::Keyword(Keyword::Impl) => ItemKind::Impl(self.parse_impl()),
            TokenKind::Keyword(Keyword::Trait) | TokenKind::Keyword(Keyword::Interface) => {
                ItemKind::Trait(self.parse_trait())
            }
            TokenKind::Keyword(Keyword::Type) => ItemKind::TypeAlias(self.parse_type_alias()),
            TokenKind::Keyword(Keyword::Const) => ItemKind::Const(self.parse_const()),
            TokenKind::Keyword(Keyword::Namespace) | TokenKind::Keyword(Keyword::Module) => {
                ItemKind::Module(self.parse_module())
            }
            TokenKind::Ident(name) => {
                // Possibly `name = value;` top-level const or a type alias without `type`.
                let save = self.pos;
                let ident = name.clone();
                self.bump();
                if self.eat(&TokenKind::Eq) {
                    let value = self.parse_expr();
                    self.skip_semis();
                    ItemKind::Const(ConstDef {
                        name: ident,
                        ty: None,
                        value,
                        is_mut: false,
                    })
                } else {
                    self.pos = save;
                    self.error(
                        self.span(),
                        "expected item (func, struct, enum, impl, import, ...)",
                    );
                    self.bump();
                    return None;
                }
            }
            _ => {
                let t = self.tok().clone();
                self.error(
                    t.span,
                    format!("expected item, found {}", describe(&t.kind)),
                );
                return None;
            }
        };
        let doc = if docs.is_empty() {
            None
        } else {
            Some(docs.join("\n"))
        };
        Some(Item {
            kind,
            span: start.merge(self.span()),
            doc,
            vis,
        })
    }

    fn parse_import(&mut self) -> Import {
        let kw = self.bump(); // import
        let mut path = Vec::new();
        loop {
            match &self.tok().kind {
                TokenKind::Ident(s) => {
                    path.push(s.clone());
                    self.bump();
                }
                TokenKind::Keyword(Keyword::As) => break,
                TokenKind::LBrace => break,
                _ => {
                    if path.is_empty() {
                        self.error(self.span(), "expected module path after 'import'");
                    }
                    break;
                }
            }
            if !self.eat(&TokenKind::Dot) {
                break;
            }
        }
        let mut alias = None;
        if self.eat_kw(Keyword::As) {
            if let TokenKind::Ident(s) = &self.tok().kind {
                alias = Some(s.clone());
                self.bump();
            } else {
                self.error(self.span(), "expected alias name after 'as'");
            }
        }
        let mut selective = Vec::new();
        if self.eat(&TokenKind::LBrace) {
            loop {
                if self.eat(&TokenKind::RBrace) {
                    break;
                }
                if let TokenKind::Ident(s) = &self.tok().kind {
                    let name = s.clone();
                    self.bump();
                    let mut sel_alias = None;
                    if self.eat_kw(Keyword::As) {
                        if let TokenKind::Ident(a) = &self.tok().kind {
                            sel_alias = Some(a.clone());
                            self.bump();
                        }
                    }
                    selective.push((name, sel_alias));
                } else {
                    self.error(self.span(), "expected identifier in import list");
                    self.bump();
                }
                if !self.eat(&TokenKind::Comma) {
                    self.expect(&TokenKind::RBrace, "'}'");
                    break;
                }
            }
        }
        self.skip_semis();
        Import {
            path,
            alias,
            selective,
            span: kw.span,
        }
    }

    fn parse_type_params(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        if self.eat(&TokenKind::Lt) {
            loop {
                if self.eat(&TokenKind::Gt) {
                    break;
                }
                if let TokenKind::Ident(s) = &self.tok().kind {
                    out.push(s.clone());
                    self.bump();
                } else {
                    self.error(self.span(), "expected type parameter name");
                    self.bump();
                }
                if !self.eat(&TokenKind::Comma) {
                    self.expect(&TokenKind::Gt, "'>'");
                    break;
                }
            }
        }
        out
    }

    fn parse_where_clause(&mut self) -> Vec<WherePred> {
        let mut preds = Vec::new();
        if !self.eat_kw(Keyword::Where) {
            return preds;
        }
        loop {
            let ty = self.parse_type();
            let mut bounds = Vec::new();
            loop {
                match &self.tok().kind {
                    TokenKind::Colon => {
                        self.bump();
                    }
                    TokenKind::Plus => {
                        self.bump();
                    }
                    TokenKind::Ident(_) | TokenKind::Keyword(_) => {
                        bounds.push(self.tok_text());
                        self.bump();
                    }
                    _ => break,
                }
            }
            preds.push(WherePred { ty, bounds });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        preds
    }

    fn tok_text(&self) -> String {
        match &self.tok().kind {
            TokenKind::Ident(s) => s.clone(),
            TokenKind::Keyword(k) => format!("{:?}", k).to_lowercase(),
            other => format!("{:?}", other),
        }
    }

    fn parse_func(&mut self, is_method: bool, is_async: bool, sig_only: bool) -> Func {
        self.expect_kw(Keyword::Func, "'func'");
        let mut name = String::new();
        if let TokenKind::Ident(s) = &self.tok().kind {
            name = s.clone();
            self.bump();
        } else if self.check_kw(Keyword::New) {
            name = "new".into();
            self.bump();
        } else {
            self.error(self.span(), "expected function name");
        }
        let type_params = self.parse_type_params();
        self.expect(&TokenKind::LParen, "'('");
        let mut params = Vec::new();
        let mut is_mut_self = false;
        if !self.eat(&TokenKind::RParen) {
            loop {
                if self.eat(&TokenKind::RParen) {
                    break;
                }
                let pspan = self.span();
                let mut is_mut = false;
                let mut is_ref = false;
                // `self`, `mut self`, `ref self`
                if self.check_kw(Keyword::SelfKw) || self.check_kw(Keyword::This) {
                    self.bump();
                    if self.eat_kw(Keyword::Mut) {
                        is_mut = true;
                    }
                    params.push(Param {
                        name: "self".into(),
                        ty: None,
                        span: pspan,
                        is_mut,
                        is_ref: false,
                    });
                    is_mut_self = is_mut;
                } else {
                    if self.eat_kw(Keyword::Mut) {
                        is_mut = true;
                    }
                    if self.eat_kw(Keyword::Ref) {
                        is_ref = true;
                    }
                    let pname = if let TokenKind::Ident(s) = &self.tok().kind {
                        let s = s.clone();
                        self.bump();
                        s
                    } else {
                        self.error(self.span(), "expected parameter name");
                        self.bump();
                        String::new()
                    };
                    let ty = if self.eat(&TokenKind::Colon) {
                        Some(self.parse_type())
                    } else {
                        None
                    };
                    params.push(Param {
                        name: pname,
                        ty,
                        span: pspan,
                        is_mut,
                        is_ref,
                    });
                }
                if !self.eat(&TokenKind::Comma) {
                    self.expect(&TokenKind::RParen, "',' or ')'");
                    break;
                }
            }
        }
        let _ = is_mut_self;
        let ret = if self.eat(&TokenKind::Arrow) || self.eat(&TokenKind::Minus) {
            // `->` token is Arrow; handle `-` `>` fallback
            if self.check(&TokenKind::Gt) {
                self.bump();
            }
            Some(self.parse_type())
        } else if self.check(&TokenKind::Colon) {
            self.bump();
            let t = self.parse_type();
            if matches!(t, TypeRef::Named(ref s) if s == "void") {
                None
            } else {
                Some(t)
            }
        } else {
            None
        };
        let where_clause = self.parse_where_clause();
        let body = if sig_only && !self.check(&TokenKind::LBrace) {
            Block {
                stmts: Vec::new(),
                span: self.span(),
            }
        } else {
            self.parse_block()
        };
        Func {
            name,
            type_params,
            params,
            ret,
            body,
            is_extern: false,
            is_async,
            is_method,
            self_type: None,
            where_clause,
        }
    }

    fn parse_struct(&mut self, is_class: bool) -> StructDef {
        self.expect_kw(
            if is_class {
                Keyword::Class
            } else {
                Keyword::Struct
            },
            "type keyword",
        );
        let mut name = String::new();
        if let TokenKind::Ident(s) = &self.tok().kind {
            name = s.clone();
            self.bump();
        } else {
            self.error(self.span(), "expected struct name");
        }
        let type_params = self.parse_type_params();
        let extends = if self.eat_kw(Keyword::Extends) {
            Some(self.parse_type())
        } else {
            None
        };
        let mut fields = Vec::new();
        if self.eat(&TokenKind::LBrace) {
            loop {
                if self.eat(&TokenKind::RBrace) {
                    break;
                }
                if self.at_eof() {
                    break;
                }
                let vis = if self.eat_kw(Keyword::Pub) {
                    Visibility::Public
                } else if self.eat_kw(Keyword::Priv) {
                    Visibility::Private
                } else {
                    Visibility::Public
                };
                let fname = if let TokenKind::Ident(s) = &self.tok().kind {
                    let s = s.clone();
                    self.bump();
                    s
                } else {
                    self.error(self.span(), "expected field name");
                    self.bump();
                    String::new()
                };
                let fspan = self.span();
                let ty = if self.eat(&TokenKind::Colon) {
                    self.parse_type()
                } else {
                    self.error(self.span(), "expected ':' before field type");
                    TypeRef::Infer
                };
                let default = if self.eat(&TokenKind::Eq) {
                    Some(self.parse_expr())
                } else {
                    None
                };
                fields.push(Field {
                    name: fname,
                    ty,
                    span: fspan,
                    vis,
                    default,
                });
                self.eat(&TokenKind::Semi);
                if !self.eat(&TokenKind::Comma) {
                    if self.check(&TokenKind::RBrace) {
                        self.bump();
                        break;
                    }
                    self.expect(&TokenKind::Comma, "',' or '}'");
                    if self.check(&TokenKind::RBrace) {
                        self.bump();
                        break;
                    }
                }
            }
        } else {
            self.expect(&TokenKind::LBrace, "'{' before struct fields");
        }
        let where_clause = self.parse_where_clause();
        StructDef {
            name,
            type_params,
            fields,
            is_class,
            extends,
            where_clause,
        }
    }

    fn parse_enum(&mut self) -> EnumDef {
        self.expect_kw(Keyword::Enum, "'enum'");
        let mut name = String::new();
        if let TokenKind::Ident(s) = &self.tok().kind {
            name = s.clone();
            self.bump();
        } else {
            self.error(self.span(), "expected enum name");
        }
        let type_params = self.parse_type_params();
        let mut variants = Vec::new();
        self.expect(&TokenKind::LBrace, "'{'");
        loop {
            if self.eat(&TokenKind::RBrace) {
                break;
            }
            if self.at_eof() {
                break;
            }
            let vspan = self.span();
            let vname = if let TokenKind::Ident(s) = &self.tok().kind {
                let s = s.clone();
                self.bump();
                s
            } else {
                self.error(self.span(), "expected variant name");
                self.bump();
                String::new()
            };
            let mut fields = Vec::new();
            if self.eat(&TokenKind::LParen) {
                loop {
                    if self.eat(&TokenKind::RParen) {
                        break;
                    }
                    fields.push(self.parse_type());
                    if !self.eat(&TokenKind::Comma) {
                        self.expect(&TokenKind::RParen, "')'");
                        break;
                    }
                }
            } else if self.eat(&TokenKind::LBrace) {
                // struct-like variant: Name { a: T, b: T }
                loop {
                    if self.eat(&TokenKind::RBrace) {
                        break;
                    }
                    let fname = if let TokenKind::Ident(s) = &self.tok().kind {
                        let s = s.clone();
                        self.bump();
                        s
                    } else {
                        self.bump();
                        String::new()
                    };
                    self.expect(&TokenKind::Colon, "':'");
                    let ty = self.parse_type();
                    // encode as named field via path type hack: store as tuple? keep simple:
                    fields.push(TypeRef::Generic {
                        name: format!("{}:{}", fname, type_name(&ty)),
                        args: vec![],
                    });
                    self.eat(&TokenKind::Comma);
                    if self.check(&TokenKind::RBrace) {
                        self.bump();
                        break;
                    }
                }
            }
            variants.push(Variant {
                name: vname,
                fields,
                span: vspan,
            });
            self.eat(&TokenKind::Comma);
            if self.check(&TokenKind::RBrace) {
                self.bump();
                break;
            }
        }
        let where_clause = self.parse_where_clause();
        EnumDef {
            name,
            type_params,
            variants,
            where_clause,
        }
    }

    fn parse_impl(&mut self) -> ImplBlock {
        self.expect_kw(Keyword::Impl, "'impl'");
        let mut type_name = String::new();
        let mut trait_name = None;
        // `impl Trait for Type` or `impl Type`
        let first = if let TokenKind::Ident(s) = &self.tok().kind {
            s.clone()
        } else {
            String::new()
        };
        self.bump();
        if self.eat_kw(Keyword::For) {
            trait_name = Some(first);
            type_name = self.parse_type_name();
        } else {
            type_name = first;
            // handle generic args `impl Foo<T>`
            if self.check(&TokenKind::Lt) {
                self.parse_type_params();
            }
        }
        let mut items = Vec::new();
        self.expect(&TokenKind::LBrace, "'{'");
        loop {
            if self.eat(&TokenKind::RBrace) {
                break;
            }
            if self.at_eof() {
                break;
            }
            // collect doc comments inside impl
            while matches!(self.tok().kind, TokenKind::DocComment(_)) {
                self.bump();
            }
            if self.check_kw(Keyword::Func) {
                let mut f = self.parse_func(true, false, false);
                f.is_method = true;
                items.push(Item {
                    kind: ItemKind::Func(f),
                    span: self.span(),
                    doc: None,
                    vis: Visibility::Public,
                });
            } else {
                self.error(self.span(), "expected 'func' inside impl block");
                self.bump();
            }
            self.skip_semis();
        }
        ImplBlock {
            type_name,
            trait_name,
            items,
        }
    }

    fn parse_type_name(&mut self) -> String {
        let mut s = String::new();
        if let TokenKind::Ident(n) = &self.tok().kind {
            s = n.clone();
            self.bump();
        }
        s
    }

    fn parse_trait(&mut self) -> TraitDef {
        self.bump(); // trait/interface
        let mut name = String::new();
        if let TokenKind::Ident(s) = &self.tok().kind {
            name = s.clone();
            self.bump();
        } else {
            self.error(self.span(), "expected trait name");
        }
        let type_params = self.parse_type_params();
        let mut items = Vec::new();
        if self.eat(&TokenKind::Colon) {
            // supertraits — skip for now
            while !matches!(self.tok().kind, TokenKind::LBrace | TokenKind::Eof) {
                self.bump();
            }
        }
        self.expect(&TokenKind::LBrace, "'{'");
        while !self.check(&TokenKind::RBrace) && !self.at_eof() {
            while matches!(self.tok().kind, TokenKind::DocComment(_)) {
                self.bump();
            }
            if self.check_kw(Keyword::Func) {
                let f = self.parse_func(false, false, true);
                items.push(Item {
                    kind: ItemKind::Func(f),
                    span: self.span(),
                    doc: None,
                    vis: Visibility::Public,
                });
            } else {
                self.error(self.span(), "expected 'func' signature in trait");
                self.bump();
            }
            self.skip_semis();
        }
        self.eat(&TokenKind::RBrace);
        TraitDef {
            name,
            type_params,
            items,
        }
    }

    fn parse_type_alias(&mut self) -> TypeAlias {
        self.expect_kw(Keyword::Type, "'type'");
        let mut name = String::new();
        if let TokenKind::Ident(s) = &self.tok().kind {
            name = s.clone();
            self.bump();
        } else {
            self.error(self.span(), "expected type alias name");
        }
        let type_params = self.parse_type_params();
        self.expect(&TokenKind::Eq, "'='");
        let ty = self.parse_type();
        self.skip_semis();
        TypeAlias {
            name,
            ty,
            type_params,
        }
    }

    fn parse_const(&mut self) -> ConstDef {
        self.expect_kw(Keyword::Const, "'const'");
        let is_mut = self.eat_kw(Keyword::Mut);
        let name = if let TokenKind::Ident(s) = &self.tok().kind {
            let s = s.clone();
            self.bump();
            s
        } else {
            self.error(self.span(), "expected constant name");
            self.bump();
            String::new()
        };
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type())
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "'='");
        let value = self.parse_expr();
        self.skip_semis();
        ConstDef {
            name,
            ty,
            value,
            is_mut,
        }
    }

    fn parse_module(&mut self) -> ModuleDecl {
        self.bump();
        let name = if let TokenKind::Ident(s) = &self.tok().kind {
            let s = s.clone();
            self.bump();
            s
        } else {
            self.error(self.span(), "expected module name");
            self.bump();
            String::new()
        };
        let mut items = Vec::new();
        self.expect(&TokenKind::LBrace, "'{'");
        while !self.check(&TokenKind::RBrace) && !self.at_eof() {
            if let Some(it) = self.parse_item() {
                items.push(it);
            } else {
                self.synchronize();
            }
            self.skip_semis();
        }
        self.eat(&TokenKind::RBrace);
        ModuleDecl { name, items }
    }

    // ---------------- Types ----------------

    fn parse_type(&mut self) -> TypeRef {
        let mut ty = self.parse_type_atom();
        loop {
            if self.eat(&TokenKind::Question) {
                ty = TypeRef::Option(Box::new(ty));
            } else if self.check(&TokenKind::LBracket) {
                // suffix `?` handled; `[T]` array type in prefix position only
                break;
            } else {
                break;
            }
        }
        ty
    }

    fn parse_type_atom(&mut self) -> TypeRef {
        match self.tok().kind.clone() {
            TokenKind::Ident(name) => {
                self.bump();
                // generic args: Name<T, U>
                if self.check(&TokenKind::Lt) {
                    // lookahead: `>>` tokens are single Shr — lexer produces Shr for `>>`!
                    // Handle by checking for Gt or Shr.
                    let args = self.parse_generic_args();
                    return TypeRef::Generic { name, args };
                }
                // path: a.b.c
                if self.check(&TokenKind::Dot) {
                    let mut path = vec![name.clone()];
                    while self.eat(&TokenKind::Dot) {
                        if let TokenKind::Ident(s) = &self.tok().kind {
                            path.push(s.clone());
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    if path.len() > 1 {
                        return TypeRef::Path(path);
                    }
                }
                TypeRef::Named(name)
            }
            TokenKind::LParen => {
                self.bump();
                if self.eat(&TokenKind::RParen) {
                    return TypeRef::Unit;
                }
                let mut tys = vec![self.parse_type()];
                while self.eat(&TokenKind::Comma) {
                    tys.push(self.parse_type());
                }
                self.expect(&TokenKind::RParen, "')'");
                if tys.len() == 1 {
                    tys.pop().unwrap()
                } else {
                    TypeRef::Tuple(tys)
                }
            }
            TokenKind::LBracket => {
                self.bump();
                let inner = self.parse_type();
                self.expect(&TokenKind::RBracket, "']'");
                TypeRef::Array(Box::new(inner))
            }
            TokenKind::Star => {
                self.bump();
                TypeRef::Ptr(Box::new(self.parse_type_atom()))
            }
            TokenKind::Amp => {
                self.bump();
                let mut inner = self.parse_type_atom();
                if self.eat_kw(Keyword::Mut) {}
                TypeRef::Ref(Box::new(inner))
            }
            TokenKind::Keyword(Keyword::Func) => {
                self.bump();
                self.expect(&TokenKind::LParen, "'('");
                let mut params = Vec::new();
                if !self.eat(&TokenKind::RParen) {
                    loop {
                        params.push(self.parse_type());
                        if !self.eat(&TokenKind::Comma) {
                            self.expect(&TokenKind::RParen, "')'");
                            break;
                        }
                    }
                }
                let ret = if self.eat(&TokenKind::Arrow) {
                    self.parse_type()
                } else {
                    TypeRef::Unit
                };
                TypeRef::Fn {
                    params,
                    ret: Box::new(ret),
                }
            }
            _ => {
                self.error(
                    self.span(),
                    format!("expected type, found {}", describe(&self.tok().kind)),
                );
                self.bump();
                TypeRef::Infer
            }
        }
    }

    /// Parse `<T, U>` possibly split across `>` `>` (Shr token) boundaries.
    fn parse_generic_args(&mut self) -> Vec<TypeRef> {
        let mut args = Vec::new();
        // current token is Lt
        self.bump();
        let mut depth_close_shr = 0usize;
        loop {
            // end conditions: Gt, or Shr (which closes two levels)
            if self.check(&TokenKind::Gt) {
                self.bump();
                if depth_close_shr > 0 {
                    depth_close_shr -= 1;
                    if depth_close_shr == 0 { /* still inside outer */ }
                }
                break;
            }
            if self.check(&TokenKind::Shr) {
                self.bump();
                depth_close_shr += 1;
                break;
            }
            if self.at_eof() {
                self.error(self.span(), "unterminated generic argument list");
                break;
            }
            args.push(self.parse_type());
            if self.eat(&TokenKind::Comma) {
                continue;
            }
            // expect closing
            if self.check(&TokenKind::Gt) {
                self.bump();
                break;
            }
            if self.check(&TokenKind::Shr) {
                self.bump();
                break;
            }
            self.error(self.span(), "expected ',' or '>' in generic arguments");
            break;
        }
        args
    }

    // ---------------- Statements ----------------

    fn parse_block(&mut self) -> Block {
        let start = self.span();
        let mut stmts = Vec::new();
        if !self.eat(&TokenKind::LBrace) {
            self.error(self.span(), "expected '{' to start block");
            return Block { stmts, span: start };
        }
        loop {
            self.skip_semis();
            if self.eat(&TokenKind::RBrace) {
                break;
            }
            if self.at_eof() {
                self.error(self.span(), "unterminated block");
                break;
            }
            if let Some(s) = self.parse_stmt() {
                stmts.push(s);
            } else {
                self.synchronize();
            }
        }
        Block {
            stmts,
            span: start.merge(self.span()),
        }
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        let start = self.span();
        let kind = match &self.tok().kind {
            TokenKind::Keyword(Keyword::Let) | TokenKind::Keyword(Keyword::Var) => {
                let is_var = matches!(self.tok().kind, TokenKind::Keyword(Keyword::Var));
                self.bump();
                let mut is_mut = is_var;
                // `let mut x`
                if self.eat_kw(Keyword::Mut) {
                    is_mut = true;
                }
                let name = if let TokenKind::Ident(s) = &self.tok().kind {
                    let s = s.clone();
                    self.bump();
                    s
                } else {
                    self.error(self.span(), "expected variable name");
                    self.bump();
                    String::new()
                };
                let ty = if self.eat(&TokenKind::Colon) {
                    Some(self.parse_type())
                } else {
                    None
                };
                let init = if self.eat(&TokenKind::Eq) {
                    Some(self.parse_expr())
                } else {
                    None
                };
                self.skip_semis();
                StmtKind::Let {
                    name,
                    ty,
                    init,
                    is_mut,
                    is_const: false,
                    span: start,
                }
            }
            TokenKind::Keyword(Keyword::Const) => {
                self.bump();
                let name = if let TokenKind::Ident(s) = &self.tok().kind {
                    let s = s.clone();
                    self.bump();
                    s
                } else {
                    self.error(self.span(), "expected constant name");
                    self.bump();
                    String::new()
                };
                let ty = if self.eat(&TokenKind::Colon) {
                    Some(self.parse_type())
                } else {
                    None
                };
                let init = if self.eat(&TokenKind::Eq) {
                    Some(self.parse_expr())
                } else {
                    None
                };
                self.skip_semis();
                StmtKind::Let {
                    name,
                    ty,
                    init,
                    is_mut: false,
                    is_const: true,
                    span: start,
                }
            }
            TokenKind::Keyword(Keyword::If) => {
                self.bump();
                self.expect(&TokenKind::LParen, "'('");
                let cond = self.parse_expr();
                self.expect(&TokenKind::RParen, "')'");
                let then = self.parse_block();
                let else_ = if self.eat_kw(Keyword::Else) {
                    if self.check_kw(Keyword::If) {
                        // else if — wrap as statement
                        let inner = self.parse_stmt().unwrap();
                        Some(ElseBranch::If(Box::new(inner)))
                    } else {
                        Some(ElseBranch::Block(self.parse_block()))
                    }
                } else {
                    None
                };
                StmtKind::If { cond, then, else_ }
            }
            TokenKind::Keyword(Keyword::While) => {
                self.bump();
                self.expect(&TokenKind::LParen, "'('");
                let cond = self.parse_expr();
                self.expect(&TokenKind::RParen, "')'");
                let body = self.parse_block();
                StmtKind::While { cond, body }
            }
            TokenKind::Keyword(Keyword::For) => self.parse_for(),
            TokenKind::Keyword(Keyword::Loop) => {
                self.bump();
                let body = self.parse_block();
                StmtKind::Loop { body }
            }
            TokenKind::Keyword(Keyword::Return) => {
                self.bump();
                let expr = if matches!(
                    self.tok().kind,
                    TokenKind::Semi | TokenKind::RBrace | TokenKind::Eof
                ) {
                    None
                } else {
                    Some(self.parse_expr())
                };
                self.skip_semis();
                StmtKind::Return(expr)
            }
            TokenKind::Keyword(Keyword::Break) => {
                self.bump();
                self.skip_semis();
                StmtKind::Break
            }
            TokenKind::Keyword(Keyword::Continue) => {
                self.bump();
                self.skip_semis();
                StmtKind::Continue
            }
            TokenKind::Keyword(Keyword::Match) => {
                self.bump();
                self.expect(&TokenKind::LParen, "'('");
                let scrutinee = self.parse_expr();
                self.expect(&TokenKind::RParen, "')'");
                let arms = self.parse_match_arms();
                StmtKind::Match { scrutinee, arms }
            }
            TokenKind::Keyword(Keyword::Defer) => {
                self.bump();
                let e = self.parse_expr();
                self.skip_semis();
                StmtKind::Defer(e)
            }
            TokenKind::LBrace => {
                let b = self.parse_block();
                StmtKind::Block(b)
            }
            _ => {
                // expression statement or assignment
                let expr = self.parse_expr();
                // check for assignment
                let op = match self.tok().kind {
                    TokenKind::Eq => Some(BinOp::Assign),
                    TokenKind::PlusEq => Some(BinOp::AddAssign),
                    TokenKind::MinusEq => Some(BinOp::SubAssign),
                    TokenKind::StarEq => Some(BinOp::MulAssign),
                    TokenKind::SlashEq => Some(BinOp::DivAssign),
                    TokenKind::PercentEq => Some(BinOp::ModAssign),
                    _ => None,
                };
                if let Some(op) = op {
                    self.bump();
                    let value = self.parse_expr();
                    self.skip_semis();
                    StmtKind::Assign {
                        target: expr,
                        op: Some(op),
                        value,
                    }
                } else {
                    self.skip_semis();
                    StmtKind::Expr(expr)
                }
            }
        };
        Some(Stmt {
            kind,
            span: start.merge(self.span()),
        })
    }

    fn parse_for(&mut self) -> StmtKind {
        let start = self.span();
        self.expect_kw(Keyword::For, "'for'");
        let var = if let TokenKind::Ident(s) = &self.tok().kind {
            let s = s.clone();
            self.bump();
            s
        } else {
            self.error(self.span(), "expected loop variable");
            self.bump();
            String::new()
        };
        self.expect_kw(Keyword::In, "'in'");
        // `a..b` / `a..=b` parse as ExprKind::Range via the expression parser.
        let iter = self.parse_expr();
        self.expect(&TokenKind::LBrace, "'{'");
        // parse body manually to allow `in` expr without parens
        let mut stmts = Vec::new();
        loop {
            self.skip_semis();
            if self.eat(&TokenKind::RBrace) {
                break;
            }
            if self.at_eof() {
                self.error(self.span(), "unterminated for body");
                break;
            }
            if let Some(s) = self.parse_stmt() {
                stmts.push(s);
            } else {
                self.synchronize();
            }
        }
        let body = Block {
            stmts,
            span: start.merge(self.span()),
        };
        StmtKind::For {
            var,
            iter,
            body,
            range: None,
        }
    }

    fn parse_match_arms(&mut self) -> Vec<MatchArm> {
        let mut arms = Vec::new();
        self.expect(&TokenKind::LBrace, "'{'");
        loop {
            self.skip_semis();
            if self.eat(&TokenKind::RBrace) {
                break;
            }
            if self.at_eof() {
                self.error(self.span(), "unterminated match");
                break;
            }
            // `|`-separated or-patterns allowed at arm start
            let pat = self.parse_pattern();
            let guard = if self.eat_kw(Keyword::If) {
                Some(self.parse_expr())
            } else {
                None
            };
            self.expect(&TokenKind::FatArrow, "'=>'");
            let body = if self.check(&TokenKind::LBrace) {
                self.parse_block()
            } else {
                // single expression arm
                let e = self.parse_expr();
                self.skip_semis();
                Block {
                    stmts: vec![Stmt {
                        kind: StmtKind::Expr(e),
                        span: start_span(&self.tokens[self.pos.saturating_sub(1)]),
                    }],
                    span: Span::default(),
                }
            };
            arms.push(MatchArm { pat, guard, body });
            self.eat(&TokenKind::Comma);
            if self.check(&TokenKind::RBrace) {
                self.bump();
                break;
            }
        }
        arms
    }

    fn parse_pattern(&mut self) -> Pattern {
        let start = self.span();
        let pat = match self.tok().kind.clone() {
            TokenKind::Ident(s) => {
                self.bump();
                // Generic aggregate pattern prefix: `Name<T, ..>` — only
                // committed when followed by `::` (enum variant) or `{`
                // (struct pattern); otherwise backtrack.
                let mut targs: Vec<TypeRef> = Vec::new();
                if self.check(&TokenKind::Lt) {
                    let save = self.pos;
                    let save_diags = self.diags.items.len();
                    targs = self.parse_generic_args();
                    if !(self.check(&TokenKind::DoubleColon) || self.check(&TokenKind::LBrace)) {
                        self.pos = save;
                        self.diags.items.truncate(save_diags);
                        targs = Vec::new();
                    }
                }
                // struct/enum pattern `Name::Variant` or `Name { .. }` or `Name(..)`
                if self.check(&TokenKind::DoubleColon) {
                    self.bump();
                    if let TokenKind::Ident(v) = &self.tok().kind {
                        let v = v.clone();
                        self.bump();
                        let mut fields = Vec::new();
                        if self.eat(&TokenKind::LParen) {
                            loop {
                                if self.eat(&TokenKind::RParen) {
                                    break;
                                }
                                fields.push(self.parse_pattern());
                                if !self.eat(&TokenKind::Comma) {
                                    self.expect(&TokenKind::RParen, "')'");
                                    break;
                                }
                            }
                        }
                        Pattern::Enum {
                            name: s,
                            type_args: targs,
                            variant: v,
                            fields,
                        }
                    } else {
                        Pattern::Ident(s)
                    }
                } else if self.check(&TokenKind::LBrace) {
                    self.bump();
                    let mut fields = Vec::new();
                    loop {
                        if self.eat(&TokenKind::RBrace) {
                            break;
                        }
                        let fname = if let TokenKind::Ident(f) = &self.tok().kind {
                            let f = f.clone();
                            self.bump();
                            f
                        } else {
                            self.error(self.span(), "expected field name in pattern");
                            self.bump();
                            String::new()
                        };
                        self.expect(&TokenKind::Colon, "':'");
                        let sub = self.parse_pattern();
                        fields.push((fname, sub));
                        if !self.eat(&TokenKind::Comma) {
                            self.expect(&TokenKind::RBrace, "'}'");
                            break;
                        }
                    }
                    Pattern::Struct {
                        name: s,
                        type_args: targs,
                        fields,
                    }
                } else if self.check(&TokenKind::LParen) {
                    self.bump();
                    let mut fields = Vec::new();
                    loop {
                        if self.eat(&TokenKind::RParen) {
                            break;
                        }
                        fields.push(self.parse_pattern());
                        if !self.eat(&TokenKind::Comma) {
                            self.expect(&TokenKind::RParen, "')'");
                            break;
                        }
                    }
                    Pattern::Enum {
                        name: String::new(),
                        type_args: Vec::new(),
                        variant: s,
                        fields,
                    }
                } else {
                    // literal-ish ident: true/false/null or binding
                    match s.as_str() {
                        "_" => Pattern::Wildcard,
                        "true" | "false" | "null" => Pattern::Lit(match s.as_str() {
                            "true" => Lit::Bool(true),
                            "false" => Lit::Bool(false),
                            _ => Lit::Null,
                        }),
                        _ => Pattern::Ident(s),
                    }
                }
            }
            TokenKind::IntLit { text, .. } => {
                self.bump();
                Pattern::Lit(Lit::Int {
                    value: text.parse().unwrap_or(0),
                    suffix: None,
                })
            }
            TokenKind::FloatLit { text, .. } => {
                self.bump();
                Pattern::Lit(Lit::Float {
                    value: text.parse().unwrap_or(0.0),
                    suffix: None,
                })
            }
            TokenKind::StrLit { cooked } => {
                self.bump();
                Pattern::Lit(Lit::Str(cooked))
            }
            TokenKind::CharLit(c) => {
                self.bump();
                Pattern::Lit(Lit::Char(c))
            }
            TokenKind::Keyword(Keyword::True) => {
                self.bump();
                Pattern::Lit(Lit::Bool(true))
            }
            TokenKind::Keyword(Keyword::False) => {
                self.bump();
                Pattern::Lit(Lit::Bool(false))
            }
            TokenKind::Keyword(Keyword::Null) => {
                self.bump();
                Pattern::Lit(Lit::Null)
            }
            TokenKind::Minus => {
                self.bump();
                if let TokenKind::IntLit { text, .. } = self.tok().kind.clone() {
                    self.bump();
                    Pattern::Lit(Lit::Int {
                        value: -text.parse::<i128>().unwrap_or(0),
                        suffix: None,
                    })
                } else {
                    Pattern::Wildcard
                }
            }
            TokenKind::LParen => {
                self.bump();
                let mut pats = vec![self.parse_pattern()];
                while self.eat(&TokenKind::Comma) {
                    if self.check(&TokenKind::RParen) {
                        break;
                    }
                    pats.push(self.parse_pattern());
                }
                self.expect(&TokenKind::RParen, "')'");
                if pats.len() == 1 {
                    pats.pop().unwrap()
                } else {
                    Pattern::Tuple(pats)
                }
            }
            TokenKind::LBracket => {
                self.bump();
                let mut pats = Vec::new();
                loop {
                    if self.eat(&TokenKind::RBracket) {
                        break;
                    }
                    pats.push(self.parse_pattern());
                    if !self.eat(&TokenKind::Comma) {
                        self.expect(&TokenKind::RBracket, "']'");
                        break;
                    }
                }
                Pattern::Tuple(pats)
            }
            _ => {
                // `_` wildcard or `..` rest or range
                if matches!(self.tok().kind, TokenKind::DotDot | TokenKind::DotDotEq) {
                    self.bump();
                    Pattern::Range(None, None)
                } else {
                    self.error(
                        self.span(),
                        format!("expected pattern, found {}", describe(&self.tok().kind)),
                    );
                    self.bump();
                    Pattern::Wildcard
                }
            }
        };
        let _ = start;
        pat
    }

    // ---------------- Expressions (Pratt) ----------------

    fn parse_expr(&mut self) -> Expr {
        self.parse_expr_bp(0)
    }

    fn parse_expr_bp(&mut self, min_bp: u8) -> Expr {
        let mut lhs = self.parse_prefix();
        loop {
            // range expression `a..b` / `a..=b` — lowest precedence, so it
            // is only recognized when not parsing a tight-binding operand
            // (e.g. the operand of unary `-`).
            if min_bp <= 2 && matches!(self.tok().kind, TokenKind::DotDot | TokenKind::DotDotEq) {
                let inclusive = matches!(self.tok().kind, TokenKind::DotDotEq);
                self.bump();
                // `a..]` / `a..=]` — open-ended range, only valid inside `[]`
                // (converted to a slice by the index parser).
                if matches!(self.tok().kind, TokenKind::RBracket) {
                    let span = lhs.span.merge(self.span());
                    lhs = Expr {
                        kind: ExprKind::RangeTail {
                            start: Box::new(lhs),
                            inclusive,
                        },
                        span,
                        interpolations: vec![],
                    };
                    continue;
                }
                let rhs = self.parse_expr_bp(5);
                let span = lhs.span.merge(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Range {
                        start: Box::new(lhs),
                        end: Box::new(rhs),
                        inclusive,
                    },
                    span,
                    interpolations: vec![],
                };
                continue;
            }
            let (l_bp, r_bp, op) = match infix_bp(&self.tok().kind) {
                Some(x) => x,
                None => break,
            };
            if l_bp < min_bp {
                break;
            }
            // consume operator
            let optok = self.bump();
            let op = op;
            // assignment is right-assoc and lowest
            let next_min = if matches!(
                op,
                BinOp::Assign
                    | BinOp::AddAssign
                    | BinOp::SubAssign
                    | BinOp::MulAssign
                    | BinOp::DivAssign
                    | BinOp::ModAssign
            ) {
                l_bp
            } else {
                r_bp
            };
            let rhs = self.parse_expr_bp(next_min);
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
                interpolations: vec![],
            };
            let _ = optok;
        }
        lhs
    }

    fn parse_prefix(&mut self) -> Expr {
        let start = self.span();
        let mut expr = match self.tok().kind.clone() {
            TokenKind::IntLit { text, suffix } => {
                self.bump();
                let v = parse_int_lit(&text).unwrap_or(0);
                mk_expr(
                    ExprKind::Lit(Lit::Int { value: v, suffix }),
                    start.merge(self.span()),
                )
            }
            TokenKind::FloatLit { text, suffix } => {
                self.bump();
                let v: f64 = text.parse().unwrap_or(0.0);
                mk_expr(
                    ExprKind::Lit(Lit::Float { value: v, suffix }),
                    start.merge(self.span()),
                )
            }
            TokenKind::StrLit { cooked } => {
                self.bump();
                let span = start.merge(self.span());
                // String interpolation: `{expr}` segments inside the cooked text.
                // `\{`/`\}` were cooked to private-use sentinels by the lexer.
                let mut parts = Vec::new();
                let mut lit_start = 0usize;
                let mut i = 0usize;
                let mut depth = 0usize;
                let mut expr_start = 0usize;
                while i < cooked.len() {
                    let c = cooked[i..].chars().next().unwrap();
                    let w = c.len_utf8();
                    if depth == 0 && c == '{' {
                        if i > lit_start {
                            parts.push(InterpolatedPart::Lit {
                                start: lit_start,
                                end: i,
                            });
                        }
                        depth = 1;
                        expr_start = i + w;
                        i += w;
                        continue;
                    }
                    if depth > 0 {
                        if c == '{' {
                            depth += 1;
                        } else if c == '}' {
                            depth -= 1;
                            if depth == 0 {
                                let sub = cooked[expr_start..i].to_string();
                                parts.push(InterpolatedPart::Expr(parse_interp_expr(&sub)));
                                i += w;
                                lit_start = i;
                                continue;
                            }
                        }
                    }
                    i += w;
                }
                if lit_start < cooked.len() {
                    parts.push(InterpolatedPart::Lit {
                        start: lit_start,
                        end: cooked.len(),
                    });
                }
                Expr {
                    kind: ExprKind::Lit(Lit::Str(cooked)),
                    span,
                    interpolations: parts,
                }
            }
            TokenKind::CharLit(c) => {
                self.bump();
                mk_expr(ExprKind::Lit(Lit::Char(c)), start.merge(self.span()))
            }
            TokenKind::Keyword(Keyword::True) => {
                self.bump();
                mk_expr(ExprKind::Lit(Lit::Bool(true)), start.merge(self.span()))
            }
            TokenKind::Keyword(Keyword::False) => {
                self.bump();
                mk_expr(ExprKind::Lit(Lit::Bool(false)), start.merge(self.span()))
            }
            TokenKind::Keyword(Keyword::Null) => {
                self.bump();
                mk_expr(ExprKind::Lit(Lit::Null), start.merge(self.span()))
            }
            TokenKind::Keyword(Keyword::New) => {
                self.bump();
                let ty = self.parse_type();
                let mut args = Vec::new();
                if self.eat(&TokenKind::LParen) {
                    if !self.eat(&TokenKind::RParen) {
                        loop {
                            args.push(self.parse_expr());
                            if !self.eat(&TokenKind::Comma) {
                                self.expect(&TokenKind::RParen, "')'");
                                break;
                            }
                        }
                    }
                }
                Expr {
                    kind: ExprKind::New { ty, args },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Ident(name) => {
                self.bump();
                self.parse_postfix(Expr {
                    kind: ExprKind::Ident(name),
                    span: start.merge(self.span()),
                    interpolations: vec![],
                })
            }
            TokenKind::Keyword(Keyword::SelfKw) | TokenKind::Keyword(Keyword::This) => {
                self.bump();
                self.parse_postfix(Expr {
                    kind: ExprKind::Ident("self".into()),
                    span: start.merge(self.span()),
                    interpolations: vec![],
                })
            }
            TokenKind::Minus => {
                self.bump();
                let e = self.parse_expr_bp(70);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnOp::Neg,
                        expr: Box::new(e),
                    },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Plus => {
                self.bump();
                self.parse_expr_bp(70)
            }
            TokenKind::Not => {
                self.bump();
                let e = self.parse_expr_bp(70);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnOp::Not,
                        expr: Box::new(e),
                    },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Tilde => {
                self.bump();
                let e = self.parse_expr_bp(70);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnOp::BitNot,
                        expr: Box::new(e),
                    },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Amp => {
                self.bump();
                let e = self.parse_expr_bp(70);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnOp::Ref,
                        expr: Box::new(e),
                    },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Star => {
                self.bump();
                let e = self.parse_expr_bp(70);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnOp::Deref,
                        expr: Box::new(e),
                    },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::OrOr => {
                // `|| expr` — empty-parameter closure (|| lexes as one token)
                self.bump();
                let body = self.parse_expr_bp(0);
                Expr {
                    kind: ExprKind::Closure {
                        params: vec![],
                        body: Box::new(body),
                        ret: None,
                    },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Pipe => {
                // lambda `|x, y: int| expr` or `|| expr`
                self.bump();
                let mut params = Vec::new();
                if !self.eat(&TokenKind::Pipe) {
                    loop {
                        let pname = if let TokenKind::Ident(s) = &self.tok().kind {
                            let s = s.clone();
                            self.bump();
                            s
                        } else {
                            self.error(self.span(), "expected closure parameter");
                            self.bump();
                            String::new()
                        };
                        let ty = if self.eat(&TokenKind::Colon) {
                            Some(self.parse_type())
                        } else {
                            None
                        };
                        params.push(Param {
                            name: pname,
                            ty,
                            span: start,
                            is_mut: false,
                            is_ref: false,
                        });
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::Pipe, "'|'");
                }
                let body = self.parse_expr_bp(0);
                Expr {
                    kind: ExprKind::Closure {
                        params,
                        body: Box::new(body),
                        ret: None,
                    },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::LParen => {
                self.bump();
                // lambda `|x| ...` / `(|| ...)` or `(a, b)` tuple or parenthesized
                if self.check(&TokenKind::Pipe) || self.check(&TokenKind::OrOr) {
                    // closure
                    let mut params = Vec::new();
                    if self.eat(&TokenKind::OrOr) {
                        // `(|| body)` — empty params
                    } else {
                        self.bump();
                        if !self.eat(&TokenKind::Pipe) {
                            loop {
                                let pname = if let TokenKind::Ident(s) = &self.tok().kind {
                                    let s = s.clone();
                                    self.bump();
                                    s
                                } else {
                                    self.error(self.span(), "expected closure parameter");
                                    self.bump();
                                    String::new()
                                };
                                let ty = if self.eat(&TokenKind::Colon) {
                                    Some(self.parse_type())
                                } else {
                                    None
                                };
                                params.push(Param {
                                    name: pname,
                                    ty,
                                    span: start,
                                    is_mut: false,
                                    is_ref: false,
                                });
                                if !self.eat(&TokenKind::Comma) {
                                    break;
                                }
                            }
                            self.expect(&TokenKind::Pipe, "'|'");
                        }
                    }
                    let body = self.parse_expr();
                    self.expect(&TokenKind::RParen, "')'");
                    let expr = Expr {
                        kind: ExprKind::Closure {
                            params,
                            body: Box::new(body),
                            ret: None,
                        },
                        span: start.merge(self.span()),
                        interpolations: vec![],
                    };
                    return self.parse_postfix(expr);
                }
                let first = self.parse_expr();
                if self.eat(&TokenKind::Comma) {
                    let mut elems = vec![first];
                    loop {
                        elems.push(self.parse_expr());
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RParen) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "')'");
                    Expr {
                        kind: ExprKind::TupleLit(elems),
                        span: start.merge(self.span()),
                        interpolations: vec![],
                    }
                } else {
                    self.expect(&TokenKind::RParen, "')'");
                    Expr {
                        kind: ExprKind::Paren(Box::new(first)),
                        span: start.merge(self.span()),
                        interpolations: vec![],
                    }
                }
            }
            TokenKind::LBracket => {
                self.bump();
                let mut elems = Vec::new();
                if !self.eat(&TokenKind::RBracket) {
                    loop {
                        elems.push(self.parse_expr());
                        if !self.eat(&TokenKind::Comma) {
                            self.expect(&TokenKind::RBracket, "']'");
                            break;
                        }
                        if self.check(&TokenKind::RBracket) {
                            self.bump();
                            break;
                        }
                    }
                }
                Expr {
                    kind: ExprKind::ArrayLit(elems),
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Keyword(Keyword::If) => {
                self.bump();
                self.expect(&TokenKind::LParen, "'('");
                let cond = self.parse_expr();
                self.expect(&TokenKind::RParen, "')'");
                let then = self.parse_expr();
                self.expect_kw(Keyword::Else, "'else'");
                let els = self.parse_expr();
                Expr {
                    kind: ExprKind::IfExpr {
                        cond: Box::new(cond),
                        then: Box::new(then),
                        else_: Box::new(els),
                    },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Keyword(Keyword::Match) => {
                self.bump();
                self.expect(&TokenKind::LParen, "'('");
                let scrutinee = self.parse_expr();
                self.expect(&TokenKind::RParen, "')'");
                let arms = self.parse_match_arms();
                Expr {
                    kind: ExprKind::MatchExpr {
                        scrutinee: Box::new(scrutinee),
                        arms,
                    },
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Keyword(Keyword::Sizeof) => {
                self.bump();
                self.expect(&TokenKind::LParen, "'('");
                let ty = self.parse_type();
                self.expect(&TokenKind::RParen, "')'");
                Expr {
                    kind: ExprKind::Sizeof(ty),
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Keyword(Keyword::Typeof) => {
                self.bump();
                self.expect(&TokenKind::LParen, "'('");
                let e = self.parse_expr();
                self.expect(&TokenKind::RParen, "')'");
                Expr {
                    kind: ExprKind::Typeof(Box::new(e)),
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::LBrace => {
                // block expression `{ stmts; tail }`
                let b = self.parse_block();
                Expr {
                    kind: ExprKind::BlockExpr(b),
                    span: start.merge(self.span()),
                    interpolations: vec![],
                }
            }
            TokenKind::Question => {
                self.error(start, "unexpected '?'");
                self.bump();
                return self.parse_prefix();
            }
            _ => {
                self.error(
                    start,
                    format!("expected expression, found {}", describe(&self.tok().kind)),
                );
                if self.at_eof() {
                    // bump() does not advance past EOF — recursing here
                    // would loop forever
                    return Expr {
                        kind: ExprKind::Lit(Lit::Int {
                            value: 0,
                            suffix: None,
                        }),
                        span: start,
                        interpolations: vec![],
                    };
                }
                self.bump();
                return self.parse_prefix();
            }
        };
        // postfix: calls, method calls, field access, indexing, ?, await, ++/--
        self.parse_postfix(expr)
    }

    /// Parse `name: expr, ... }` inside a struct literal — the opening
    /// `{` has already been consumed.
    fn parse_struct_fields(&mut self) -> Vec<(String, Expr)> {
        let mut fields = Vec::new();
        loop {
            if self.eat(&TokenKind::RBrace) {
                break;
            }
            let fname = if let TokenKind::Ident(f) = self.tok().kind.clone() {
                self.bump();
                f
            } else {
                self.error(self.span(), "expected field name in struct literal");
                self.bump();
                String::new()
            };
            self.expect(&TokenKind::Colon, "':' after field name");
            let fe = self.parse_expr();
            fields.push((fname, fe));
            if !self.eat(&TokenKind::Comma) {
                self.expect(&TokenKind::RBrace, "'}'");
                break;
            }
            if self.check(&TokenKind::RBrace) {
                self.bump();
                break;
            }
        }
        fields
    }

    fn parse_postfix(&mut self, mut expr: Expr) -> Expr {
        loop {
            let span = expr.span;
            match self.tok().kind.clone() {
                TokenKind::Lt => {
                    // Possible generic application `Name<T>` — ambiguous with
                    // `<` comparison, so speculate: only commit when the token
                    // after `>` is `{` (struct literal) or `::` (enum literal).
                    let is_ident = matches!(expr.kind, ExprKind::Ident(_) | ExprKind::Path(_));
                    if !is_ident {
                        break;
                    }
                    let save = self.pos;
                    let save_diags = self.diags.items.len();
                    let targs = self.parse_generic_args();
                    let committed = match self.tok().kind.clone() {
                        TokenKind::LBrace => {
                            let looks_like_fields = matches!(self.peek(1).kind, TokenKind::RBrace)
                                || (matches!(self.peek(1).kind, TokenKind::Ident(_))
                                    && matches!(self.peek(2).kind, TokenKind::Colon));
                            if !looks_like_fields {
                                false
                            } else {
                                self.bump(); // '{'
                                let fields = self.parse_struct_fields();
                                let name = match &expr.kind {
                                    ExprKind::Ident(n) => n.clone(),
                                    ExprKind::Path(p) => p.join("."),
                                    _ => String::new(),
                                };
                                expr = Expr {
                                    kind: ExprKind::StructLit {
                                        name,
                                        type_args: targs,
                                        fields,
                                    },
                                    span: span.merge(self.span()),
                                    interpolations: vec![],
                                };
                                true
                            }
                        }
                        TokenKind::DoubleColon => {
                            self.bump();
                            let var = if let TokenKind::Ident(v) = self.tok().kind.clone() {
                                self.bump();
                                v
                            } else {
                                self.error(self.span(), "expected variant name after '::'");
                                String::new()
                            };
                            let base = match &expr.kind {
                                ExprKind::Ident(n) => n.clone(),
                                ExprKind::Path(p) => p.join("."),
                                _ => String::new(),
                            };
                            expr = Expr {
                                kind: ExprKind::EnumLit {
                                    name: base,
                                    type_args: targs,
                                    variant: var,
                                    args: vec![],
                                },
                                span: span.merge(self.span()),
                                interpolations: vec![],
                            };
                            true
                        }
                        _ => false,
                    };
                    if !committed {
                        self.pos = save;
                        self.diags.items.truncate(save_diags);
                        break;
                    }
                }
                TokenKind::DoubleColon => {
                    // `Name::Variant` possibly with (args) handled by next LParen iter
                    self.bump();
                    let var = if let TokenKind::Ident(v) = self.tok().kind.clone() {
                        self.bump();
                        v
                    } else {
                        self.error(self.span(), "expected variant name after '::'");
                        String::new()
                    };
                    let base = match &expr.kind {
                        ExprKind::Ident(n) => n.clone(),
                        ExprKind::Path(p) => p.join("."),
                        _ => String::new(),
                    };
                    expr = Expr {
                        kind: ExprKind::EnumLit {
                            name: base,
                            type_args: vec![],
                            variant: var,
                            args: vec![],
                        },
                        span: span.merge(self.span()),
                        interpolations: vec![],
                    };
                }
                TokenKind::LBrace => {
                    // struct literal `Name { field: expr, ... }` — only when expr is Ident/Path
                    // and the brace is followed by `ident:` or `}` (avoids `for x in xs {` ambiguity)
                    let is_ident = matches!(expr.kind, ExprKind::Ident(_) | ExprKind::Path(_));
                    let looks_like_fields = matches!(self.peek(1).kind, TokenKind::RBrace)
                        || (matches!(self.peek(1).kind, TokenKind::Ident(_))
                            && matches!(self.peek(2).kind, TokenKind::Colon));
                    if !is_ident || !looks_like_fields {
                        break;
                    }
                    self.bump();
                    let fields = self.parse_struct_fields();
                    let name = match &expr.kind {
                        ExprKind::Ident(n) => n.clone(),
                        ExprKind::Path(p) => p.join("."),
                        _ => String::new(),
                    };
                    expr = Expr {
                        kind: ExprKind::StructLit {
                            name,
                            type_args: vec![],
                            fields,
                        },
                        span: span.merge(self.span()),
                        interpolations: vec![],
                    };
                }
                TokenKind::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    let mut type_args = Vec::new();
                    if !self.eat(&TokenKind::RParen) {
                        loop {
                            // named arg `name = expr`? skip — treat as expr
                            args.push(self.parse_expr());
                            if !self.eat(&TokenKind::Comma) {
                                self.expect(&TokenKind::RParen, "')'");
                                break;
                            }
                            if self.check(&TokenKind::RParen) {
                                self.bump();
                                break;
                            }
                        }
                    }
                    // fold call args into pending EnumLit
                    if let ExprKind::EnumLit {
                        name,
                        type_args,
                        variant,
                        args: eargs,
                    } = &expr.kind
                    {
                        if eargs.is_empty() {
                            expr = Expr {
                                kind: ExprKind::EnumLit {
                                    name: name.clone(),
                                    type_args: type_args.clone(),
                                    variant: variant.clone(),
                                    args,
                                },
                                span: span.merge(self.span()),
                                interpolations: vec![],
                            };
                            continue;
                        }
                    }
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                            type_args,
                        },
                        span: span.merge(self.span()),
                        interpolations: vec![],
                    };
                }
                TokenKind::Dot => {
                    self.bump();
                    // method call or field
                    if let TokenKind::Ident(name) = self.tok().kind.clone() {
                        self.bump();
                        if self.check(&TokenKind::LParen) || self.check(&TokenKind::Lt) {
                            // method call (possibly generic)
                            let mut type_args = Vec::new();
                            if self.check(&TokenKind::Lt) {
                                // could be comparison; assume generic args
                                type_args = self.parse_generic_args();
                            }
                            self.expect(&TokenKind::LParen, "'('");
                            let mut args = Vec::new();
                            if !self.eat(&TokenKind::RParen) {
                                loop {
                                    args.push(self.parse_expr());
                                    if !self.eat(&TokenKind::Comma) {
                                        self.expect(&TokenKind::RParen, "')'");
                                        break;
                                    }
                                    if self.check(&TokenKind::RParen) {
                                        self.bump();
                                        break;
                                    }
                                }
                            }
                            expr = Expr {
                                kind: ExprKind::MethodCall {
                                    recv: Box::new(expr),
                                    method: name,
                                    args,
                                    type_args,
                                },
                                span: span.merge(self.span()),
                                interpolations: vec![],
                            };
                        } else {
                            expr = Expr {
                                kind: ExprKind::Field {
                                    recv: Box::new(expr),
                                    field: name,
                                },
                                span: span.merge(self.span()),
                                interpolations: vec![],
                            };
                        }
                    } else {
                        self.error(self.span(), "expected field or method name after '.'");
                        break;
                    }
                }
                TokenKind::LBracket => {
                    self.bump();
                    let kind = if matches!(self.tok().kind, TokenKind::DotDot | TokenKind::DotDotEq)
                    {
                        // `recv[..end]` / `recv[..]` / `recv[..=end]`
                        let incl = matches!(self.tok().kind, TokenKind::DotDotEq);
                        self.bump();
                        if matches!(self.tok().kind, TokenKind::RBracket) {
                            ExprKind::Slice {
                                recv: Box::new(expr),
                                start: None,
                                end: None,
                                end_inclusive: incl,
                            }
                        } else {
                            let end = self.parse_expr();
                            ExprKind::Slice {
                                recv: Box::new(expr),
                                start: None,
                                end: Some(Box::new(end)),
                                end_inclusive: incl,
                            }
                        }
                    } else {
                        let idx = self.parse_expr();
                        match idx.kind {
                            ExprKind::Range {
                                start,
                                end,
                                inclusive,
                            } => ExprKind::Slice {
                                recv: Box::new(expr),
                                start: Some(start),
                                end: Some(end),
                                end_inclusive: inclusive,
                            },
                            ExprKind::RangeTail { start, inclusive } => ExprKind::Slice {
                                recv: Box::new(expr),
                                start: Some(start),
                                end: None,
                                end_inclusive: inclusive,
                            },
                            _ => ExprKind::Index {
                                recv: Box::new(expr),
                                index: Box::new(idx),
                            },
                        }
                    };
                    self.expect(&TokenKind::RBracket, "']'");
                    expr = Expr {
                        kind,
                        span: span.merge(self.span()),
                        interpolations: vec![],
                    };
                }
                TokenKind::Question => {
                    self.bump();
                    expr = Expr {
                        kind: ExprKind::Try(Box::new(expr)),
                        span: span.merge(self.span()),
                        interpolations: vec![],
                    };
                }
                TokenKind::Keyword(Keyword::Await) => {
                    self.bump();
                    expr = Expr {
                        kind: ExprKind::Await(Box::new(expr)),
                        span: span.merge(self.span()),
                        interpolations: vec![],
                    };
                }
                TokenKind::Keyword(Keyword::As) => {
                    // `expr as Type` cast
                    self.bump();
                    let ty = self.parse_type();
                    expr = Expr {
                        kind: ExprKind::Cast {
                            expr: Box::new(expr),
                            ty,
                        },
                        span: span.merge(self.span()),
                        interpolations: vec![],
                    };
                }
                TokenKind::Plus | TokenKind::Minus => {
                    // postfix ++/--? we don't have those tokens; skip
                    break;
                }
                _ => break,
            }
        }
        expr
    }
}

fn start_span(t: &Token) -> Span {
    t.span
}

fn mk_expr(kind: ExprKind, span: Span) -> Expr {
    Expr {
        kind,
        span,
        interpolations: vec![],
    }
}

/// Parse a string-interpolation expression by wrapping it as `fn _(){ return EXPR; }`-like
/// — actually we wrap it in parentheses inside a synthetic function body.
pub fn parse_interp_expr(src: &str) -> Expr {
    // Wrap: `func __i() { return (SRC); }` won't work as expression; instead parse
    // SRC as a full program containing an expression statement is not possible since
    // our grammar requires statements. Use a synthetic `let __x = (SRC);` inside func.
    let wrapped = format!("func __interp() {{ let __x = ({}); return __x; }}", src);
    let file = SourceFile::new("<interp>", Default::default(), wrapped);
    let mut diags = Diagnostics::new();
    let toks = zlex::lex(&file, 0, &mut diags);
    let (prog, _) = parse(&file, 0, toks);
    // extract the init expr of the let
    if let Some(Item {
        kind: ItemKind::Func(f),
        ..
    }) = prog.items.into_iter().next()
    {
        if let Some(Stmt {
            kind: StmtKind::Let { init: Some(e), .. },
            ..
        }) = f.body.stmts.into_iter().next()
        {
            return e;
        }
    }
    Expr {
        kind: ExprKind::Lit(Lit::Str(String::new())),
        span: Span::default(),
        interpolations: vec![],
    }
}

pub fn parse_program_str(src: &str) -> (Program, Diagnostics) {
    let file = SourceFile::new("<string>", Default::default(), src.to_string());
    let mut diags = Diagnostics::new();
    let toks = zlex::lex(&file, 0, &mut diags);
    let (prog, pdiags) = parse(&file, 0, toks);
    let mut all = diags;
    all.items.extend(pdiags.items);
    (prog, all)
}

fn type_name(t: &TypeRef) -> String {
    format!("{:?}", t)
}

/// Parse an integer literal body (prefixes 0x/0b/0o, underscores already stripped).
fn parse_int_lit(text: &str) -> Option<i128> {
    let t = text.replace('_', "");
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i128::from_str_radix(h, 16).ok()
    } else if let Some(b) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        i128::from_str_radix(b, 2).ok()
    } else if let Some(o) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
        i128::from_str_radix(o, 8).ok()
    } else {
        t.parse::<i128>().ok()
    }
}

fn describe(k: &TokenKind) -> String {
    match k {
        TokenKind::Eof => "end of file".into(),
        TokenKind::Ident(s) => format!("'{}'", s),
        TokenKind::Keyword(kw) => format!("'{:?}'", kw).to_lowercase(),
        TokenKind::IntLit { .. } => "integer literal".into(),
        TokenKind::FloatLit { .. } => "float literal".into(),
        TokenKind::StrLit { .. } => "string literal".into(),
        TokenKind::CharLit(_) => "character literal".into(),
        TokenKind::DocComment(_) => "doc comment".into(),
        other => format!("{:?}", other),
    }
}

/// Pratt binding powers: (left_bp, right_bp). Higher binds tighter.
fn infix_bp(k: &TokenKind) -> Option<(u8, u8, BinOp)> {
    use TokenKind::*;
    Some(match k {
        Eq => (1, 2, BinOp::Assign),
        PlusEq => (1, 2, BinOp::AddAssign),
        MinusEq => (1, 2, BinOp::SubAssign),
        StarEq => (1, 2, BinOp::MulAssign),
        SlashEq => (1, 2, BinOp::DivAssign),
        PercentEq => (1, 2, BinOp::ModAssign),
        OrOr => (10, 11, BinOp::Or),
        AndAnd => (20, 21, BinOp::And),
        Pipe => (25, 26, BinOp::BitOr),
        Caret => (30, 31, BinOp::BitXor),
        Amp => (35, 36, BinOp::BitAnd),
        EqEq => (40, 41, BinOp::Eq),
        NotEq => (40, 41, BinOp::NotEq),
        Lt => (45, 46, BinOp::Lt),
        LtEq => (45, 46, BinOp::LtEq),
        Gt => (45, 46, BinOp::Gt),
        GtEq => (45, 46, BinOp::GtEq),
        Shl => (50, 51, BinOp::Shl),
        Shr => (50, 51, BinOp::Shr),
        Plus => (60, 61, BinOp::Add),
        Minus => (60, 61, BinOp::Sub),
        Star => (70, 71, BinOp::Mul),
        Slash => (70, 71, BinOp::Div),
        Percent => (70, 71, BinOp::Mod),
        QuestionQuestion => (15, 16, BinOp::NullCoalesce),
        TokenKind::Keyword(zlex::Keyword::And) => (20, 21, BinOp::And),
        TokenKind::Keyword(zlex::Keyword::Or) => (10, 11, BinOp::Or),
        TokenKind::Keyword(zlex::Keyword::Is) => (42, 43, BinOp::Is),
        TokenKind::Keyword(zlex::Keyword::IsNot) => (42, 43, BinOp::IsNot),
        _ => return None,
    })
}
