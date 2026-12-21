//! Abstract syntax tree for Zedora.

use zdiag::Span;

#[derive(Clone, Debug)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: ItemKind,
    pub span: Span,
    pub doc: Option<String>,
    pub vis: Visibility,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Private,
    /// `pub(crate)`-style restricted visibility (treated as private for now).
    Restricted,
}

#[derive(Clone, Debug)]
pub enum ItemKind {
    Import(Import),
    Func(Func),
    Struct(StructDef),
    Enum(EnumDef),
    Impl(ImplBlock),
    Trait(TraitDef),
    TypeAlias(TypeAlias),
    Const(ConstDef),
    Module(ModuleDecl),
}

#[derive(Clone, Debug)]
pub struct Import {
    /// Dotted path segments, e.g. ["std", "io"].
    pub path: Vec<String>,
    /// `import a.b.c` brings `c` into scope; `import a.b.c as x` binds `x`.
    pub alias: Option<String>,
    /// Items selectively imported: `import a.b { x, y as z }`.
    pub selective: Vec<(String, Option<String>)>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Func {
    pub name: String,
    pub type_params: Vec<String>,
    pub params: Vec<Param>,
    pub ret: Option<TypeRef>,
    pub body: Block,
    pub is_extern: bool,
    pub is_async: bool,
    pub is_method: bool,
    /// Receiver type for methods (`self` param implicit).
    pub self_type: Option<String>,
    pub where_clause: Vec<WherePred>,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub ty: Option<TypeRef>,
    pub span: Span,
    pub is_mut: bool,
    pub is_ref: bool,
}

#[derive(Clone, Debug)]
pub struct WherePred {
    pub ty: TypeRef,
    pub bounds: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct StructDef {
    pub name: String,
    pub type_params: Vec<String>,
    pub fields: Vec<Field>,
    pub is_class: bool,
    /// `extends Parent` — single non-generic parent type.
    pub extends: Option<TypeRef>,
    pub where_clause: Vec<WherePred>,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub ty: TypeRef,
    pub span: Span,
    pub vis: Visibility,
    pub default: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct EnumDef {
    pub name: String,
    pub type_params: Vec<String>,
    pub variants: Vec<Variant>,
    pub where_clause: Vec<WherePred>,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: String,
    pub fields: Vec<TypeRef>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ImplBlock {
    pub type_name: String,
    pub trait_name: Option<String>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub struct TraitDef {
    pub name: String,
    pub type_params: Vec<String>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub struct TypeAlias {
    pub name: String,
    pub ty: TypeRef,
    pub type_params: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ConstDef {
    pub name: String,
    pub ty: Option<TypeRef>,
    pub value: Expr,
    pub is_mut: bool,
}

#[derive(Clone, Debug)]
pub struct ModuleDecl {
    pub name: String,
    pub items: Vec<Item>,
}

// ---- Statements ----

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Let {
        name: String,
        ty: Option<TypeRef>,
        init: Option<Expr>,
        is_mut: bool,
        is_const: bool,
        span: Span,
    },
    Assign {
        target: Expr,
        op: Option<BinOp>, // compound assignment: += etc.
        value: Expr,
    },
    Expr(Expr),
    If {
        cond: Expr,
        then: Block,
        else_: Option<ElseBranch>,
    },
    While {
        cond: Expr,
        body: Block,
    },
    For {
        var: String,
        iter: Expr,
        body: Block,
        /// `for i in 0..n` range form
        range: Option<(Expr, Expr)>,
    },
    Loop {
        body: Block,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    Match {
        scrutinee: Expr,
        arms: Vec<MatchArm>,
    },
    Block(Block),
    Defer(Expr),
}

#[derive(Clone, Debug)]
pub enum ElseBranch {
    Block(Block),
    If(Box<Stmt>), // else if
}

#[derive(Clone, Debug)]
pub struct MatchArm {
    pub pat: Pattern,
    pub guard: Option<Expr>,
    pub body: Block,
}

#[derive(Clone, Debug)]
pub enum Pattern {
    Wildcard,
    Lit(Lit),
    Ident(String),
    Tuple(Vec<Pattern>),
    Struct {
        name: String,
        /// `Pair<int> { .. }` — concrete type arguments for generic
        /// aggregates (empty for ordinary patterns).
        type_args: Vec<TypeRef>,
        fields: Vec<(String, Pattern)>,
    },
    Enum {
        name: String,
        /// `Opt<int>::Some(x)` — concrete type arguments.
        type_args: Vec<TypeRef>,
        variant: String,
        fields: Vec<Pattern>,
    },
    Or(Vec<Pattern>),
    Range(Option<Expr>, Option<Expr>),
}

// ---- Expressions ----

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
    /// Set for string literals containing `{...}` interpolations.
    pub interpolations: Vec<InterpolatedPart>,
}

#[derive(Clone, Debug)]
pub enum InterpolatedPart {
    /// Byte range within cooked string of literal text.
    Lit {
        start: usize,
        end: usize,
    },
    Expr(Expr),
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Lit(Lit),
    Ident(String),
    Path(Vec<String>),
    Unary {
        op: UnOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        type_args: Vec<TypeRef>,
    },
    MethodCall {
        recv: Box<Expr>,
        method: String,
        args: Vec<Expr>,
        type_args: Vec<TypeRef>,
    },
    Field {
        recv: Box<Expr>,
        field: String,
    },
    Index {
        recv: Box<Expr>,
        index: Box<Expr>,
    },
    /// `recv[start..end]`, `recv[start..]`, `recv[..end]`, `recv[..]`.
    /// `end_inclusive` is true for `..=`.
    Slice {
        recv: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
        end_inclusive: bool,
    },
    /// Internal marker: `start..` or `start..=` with the end missing
    /// (only produced inside `[...]`; converted to `Slice` by the parser).
    RangeTail {
        start: Box<Expr>,
        inclusive: bool,
    },
    ArrayLit(Vec<Expr>),
    StructLit {
        name: String,
        type_args: Vec<TypeRef>,
        fields: Vec<(String, Expr)>,
    },
    EnumLit {
        name: String,
        /// Explicit type arguments for generic enums (`Opt<int>::Some(x)`).
        type_args: Vec<TypeRef>,
        variant: String,
        args: Vec<Expr>,
    },
    Closure {
        params: Vec<Param>,
        body: Box<Expr>,
        ret: Option<TypeRef>,
    },
    /// `{ stmts; tail_expr }` — a block used as an expression; its value is
    /// the trailing expression-statement (Void if absent)
    BlockExpr(Block),
    IfExpr {
        cond: Box<Expr>,
        then: Box<Expr>,
        else_: Box<Expr>,
    },
    MatchExpr {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Try(Box<Expr>), // expr?
    Await(Box<Expr>),
    Cast {
        expr: Box<Expr>,
        ty: TypeRef,
    },
    Sizeof(TypeRef),
    Typeof(Box<Expr>),
    New {
        ty: TypeRef,
        args: Vec<Expr>,
    },
    Range {
        start: Box<Expr>,
        end: Box<Expr>,
        inclusive: bool,
    },
    Lambda {
        body: Box<Expr>,
    }, // `|x| expr` shorthand
    Paren(Box<Expr>),
    TupleLit(Vec<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Lit {
    Int { value: i128, suffix: Option<String> },
    Float { value: f64, suffix: Option<String> },
    Str(String),
    Char(char),
    Bool(bool),
    Null,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
    Deref,
    Ref,
    PreInc,
    PreDec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
    NullCoalesce,
    Is,
    IsNot,
}

// ---- Types ----

#[derive(Clone, Debug, PartialEq)]
pub enum TypeRef {
    Named(String),
    Path(Vec<String>),
    Generic {
        name: String,
        args: Vec<TypeRef>,
    },
    Option(Box<TypeRef>),
    Result(Box<TypeRef>, Box<TypeRef>),
    Array(Box<TypeRef>),
    Tuple(Vec<TypeRef>),
    Fn {
        params: Vec<TypeRef>,
        ret: Box<TypeRef>,
    },
    Ref(Box<TypeRef>),
    Ptr(Box<TypeRef>),
    Dyn,
    Infer,
    Unit,
}
