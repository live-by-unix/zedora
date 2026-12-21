//! Semantic analysis and type checking for Zedora.
//!
//! Pipeline: parse all modules -> build symbol tables -> type-check each
//! function body -> emit a typed AST (`TProgram`) used by the interpreter
//! and the LLVM backend.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use zast::*;
use zdiag::{Diagnostic, Diagnostics, SourceFile, Span};

// ===================== Types =====================

/// A resolved Zedora type.
#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Void,
    Bool,
    Char,
    Str,
    /// Default integer type (i64).
    Int,
    I8,
    I16,
    I32,
    I64,
    I128,
    U8,
    U16,
    U32,
    U64,
    U128,
    Float,  // f32
    Double, // f64
    /// Dynamic array `Array<T>` / `[T]`.
    Array(Box<Type>),
    Tuple(Vec<Type>),
    /// User-defined struct/class (index into registry).
    Struct(u32),
    /// User-defined enum (index into registry).
    Enum(u32),
    /// Function type.
    Fn(Vec<Type>, Box<Type>),
    /// `Option<T>`
    Option(Box<Type>),
    /// `Result<T, E>`
    Result(Box<Type>, Box<Type>),
    /// `T?` nullable reference (alias for Option<T> in most positions).
    Ref(Box<Type>),
    Ptr(Box<Type>),
    /// Type parameter inside a generic definition (erased at runtime).
    Param(String),
    /// Inference variable (resolved before codegen).
    Var(u32),
    /// `null` literal type — unifies with any reference type.
    Null,
    /// `dynamic` / unknown — used for erased generics at runtime boundaries.
    Dyn,
    Unit,
}

impl Type {
    /// Types with move semantics (non-`Copy` owned values).
    /// References, raw pointers, type params and dynamic types are
    /// treated permissively (not moved) by the ownership checker.
    pub fn is_move(&self) -> bool {
        !self.is_copy()
            && !matches!(
                self,
                Type::Ref(_)
                    | Type::Ptr(_)
                    | Type::Param(_)
                    | Type::Var(_)
                    | Type::Dyn
                    | Type::Null
                    | Type::Unit
            )
    }
}

impl Type {
    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            Type::Int
                | Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::I128
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::U128
                | Type::Float
                | Type::Double
        )
    }
    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            Type::Int
                | Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::I128
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::U128
        )
    }
    pub fn is_float(&self) -> bool {
        matches!(self, Type::Float | Type::Double)
    }
    pub fn is_copy(&self) -> bool {
        matches!(
            self,
            Type::Void
                | Type::Bool
                | Type::Char
                | Type::Int
                | Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::I128
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::U128
                | Type::Float
                | Type::Double
                | Type::Unit
        )
    }
    pub fn display(&self, reg: &Registry) -> String {
        match self {
            Type::Void => "void".into(),
            Type::Bool => "bool".into(),
            Type::Char => "char".into(),
            Type::Str => "string".into(),
            Type::Int => "int".into(),
            Type::I8 => "i8".into(),
            Type::I16 => "i16".into(),
            Type::I32 => "i32".into(),
            Type::I64 => "i64".into(),
            Type::I128 => "i128".into(),
            Type::U8 => "u8".into(),
            Type::U16 => "u16".into(),
            Type::U32 => "u32".into(),
            Type::U64 => "u64".into(),
            Type::U128 => "u128".into(),
            Type::Float => "float".into(),
            Type::Double => "double".into(),
            Type::Array(t) => format!("Array<{}>", t.display(reg)),
            Type::Tuple(ts) => format!(
                "({})",
                ts.iter()
                    .map(|t| t.display(reg))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Type::Struct(i) => reg.struct_name(*i).unwrap_or_else(|| "struct".into()),
            Type::Enum(i) => reg.enum_name(*i).unwrap_or_else(|| "enum".into()),
            Type::Fn(ps, r) => format!(
                "func({}) -> {}",
                ps.iter()
                    .map(|t| t.display(reg))
                    .collect::<Vec<_>>()
                    .join(", "),
                r.display(reg)
            ),
            Type::Option(t) => format!("{}?", t.display(reg)),
            Type::Result(t, e) => format!("Result<{}, {}>", t.display(reg), e.display(reg)),
            Type::Ref(t) => format!("&{}", t.display(reg)),
            Type::Ptr(t) => format!("*{}", t.display(reg)),
            Type::Param(n) => n.clone(),
            Type::Var(v) => format!("?{}", v),
            Type::Null => "null".into(),
            Type::Dyn => "dynamic".into(),
            Type::Unit => "()".into(),
        }
    }
}

// ===================== Registry =====================

#[derive(Clone, Debug)]
pub struct StructInfo {
    pub name: String,
    pub type_params: Vec<String>,
    pub fields: Vec<(String, Type)>,
    pub field_vis: Vec<Visibility>,
    pub module: usize,
    pub is_class: bool,
    pub doc: Option<String>,
    /// Methods: function item indices within module items.
    pub methods: Vec<usize>,
    /// For monomorphized specializations (`Pair<int>`): the base generic
    /// name (`Pair`). `None` for ordinary declarations.
    pub origin: Option<String>,
    /// Concrete type arguments of a specialization (empty for base decls).
    pub spec_args: Vec<Type>,
    /// `extends` parent struct id (single inheritance, non-generic parents).
    pub extends: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct EnumInfo {
    pub name: String,
    pub type_params: Vec<String>,
    pub variants: Vec<VariantInfo>,
    pub module: usize,
    pub doc: Option<String>,
    pub methods: Vec<usize>,
    /// For monomorphized specializations: the base generic name.
    pub origin: Option<String>,
    /// Concrete type arguments of a specialization.
    pub spec_args: Vec<Type>,
}

#[derive(Clone, Debug)]
pub struct VariantInfo {
    pub name: String,
    /// Positional payload types, or named fields encoded as (name, ty) pairs
    /// in `named` — we store named fields flattened: `fields` positional and
    /// `named_fields` optional.
    pub fields: Vec<Type>,
    pub named_fields: Vec<(String, Type)>,
    pub index: usize,
}

#[derive(Clone, Debug)]
pub struct FuncSig {
    pub name: String,
    pub type_params: Vec<String>,
    pub params: Vec<(String, Type)>,
    pub ret: Type,
    pub module: usize,
    pub is_method: bool,
    pub self_type: Option<u32>, // Struct/Enum id for `self`
    pub span: Span,
    pub doc: Option<String>,
    /// `where` clause predicates (trait bounds on type parameters).
    pub where_clause: Vec<WherePred>,
}

/// Global type registry shared by all modules.
#[derive(Default, Debug, Clone)]
pub struct Registry {
    pub structs: Vec<StructInfo>,
    pub enums: Vec<EnumInfo>,
    pub funcs: Vec<FuncSig>,
    /// (module, name) -> func index, for qualified lookup `mod.func`
    pub module_funcs: HashMap<(usize, String), usize>,
    /// struct name -> id (per-module resolution handled by resolver)
    pub struct_by_name: HashMap<String, u32>,
    pub enum_by_name: HashMap<String, u32>,
    pub aliases: HashMap<String, TypeRefAst>,
    /// trait name -> method signatures (params include `self` first)
    pub traits: HashMap<String, TraitSig>,
    /// (trait_name, type_name) pairs from `impl Trait for Type`
    pub trait_impls: Vec<(String, String)>,
    /// Monomorphized aggregate cache: "S:Pair<int>" / "E:Opt2<int, string>"
    /// -> struct/enum id.
    pub agg_spec: HashMap<String, u32>,
}

/// Signature of a trait method declaration.
#[derive(Clone, Debug)]
pub struct TraitMethod {
    pub name: String,
    pub params: Vec<Type>,
    pub ret: Type,
}

/// A registered trait/interface.
#[derive(Clone, Debug)]
pub struct TraitSig {
    pub name: String,
    pub methods: Vec<TraitMethod>,
}

/// Type alias kept as AST type for lazy resolution.
#[derive(Clone, Debug)]
pub struct TypeRefAst(pub TypeRef);

/// Sentinel enum ids for Option/Result in patterns (u32::MAX / u32::MAX-1).
pub const OPT_SENT: u32 = u32::MAX;
pub const RES_SENT: u32 = u32::MAX - 1;

impl Registry {
    pub fn struct_name(&self, id: u32) -> Option<String> {
        self.structs.get(id as usize).map(|s| s.name.clone())
    }
    pub fn enum_name(&self, id: u32) -> Option<String> {
        self.enums.get(id as usize).map(|e| e.name.clone())
    }
}

// ===================== Typed AST =====================

#[derive(Clone, Debug)]
pub struct TProgram {
    pub modules: Vec<TModule>,
    pub registry: Registry,
    /// Entry module index (the root file).
    pub entry: usize,
    /// Synthetic functions (closures) — `TExprKind::Closure{func}` indexes this.
    pub synthetic_funcs: Vec<TFunc>,
    pub diags: Diagnostics,
    /// Source map for diagnostic rendering.
    pub map: zdiag::SourceMap,
}

/// Compilation failure carrying diagnostics plus the source map.
#[derive(Debug)]
pub struct CompileError {
    pub diags: Diagnostics,
    pub map: zdiag::SourceMap,
}

#[derive(Clone, Debug)]
pub struct TModule {
    pub name: String,
    pub path: PathBuf,
    pub file_idx: usize,
    pub items: Vec<TItem>,
    /// module alias -> module index for imports
    pub imports: HashMap<String, usize>,
    /// selective imports: name -> (module, original_name)
    pub use_names: HashMap<String, (usize, String)>,
}

#[derive(Clone, Debug)]
pub enum TItem {
    Func(TFunc),
    Struct(u32),
    Enum(u32),
    Const {
        name: String,
        ty: Type,
        value: TExpr,
        span: Span,
    },
    TypeAlias {
        name: String,
        ty: TypeRef,
    },
}

#[derive(Clone, Debug)]
pub struct TFunc {
    pub name: String,
    pub full_name: String, // module-qualified unique name for codegen
    pub type_params: Vec<String>,
    pub params: Vec<TParam>,
    pub ret: Type,
    pub body: TBlock,
    pub module: usize,
    pub span: Span,
    pub doc: Option<String>,
    pub is_method: bool,
    /// index into registry.funcs
    pub sig_index: usize,
    /// number of local slots (params + declared vars) for codegen
    pub slot_count: u32,
    /// leading params that are captured environment values (closures)
    pub n_captures: u32,
}

#[derive(Clone, Debug)]
pub struct TParam {
    pub name: String,
    pub ty: Type,
    pub is_mut: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TBlock {
    pub stmts: Vec<TStmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TStmt {
    pub kind: TStmtKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TStmtKind {
    Let {
        name: String,
        ty: Type,
        init: Option<TExpr>,
        is_mut: bool,
        is_const: bool,
        slot: u32,
    },
    Assign {
        target: TExpr,
        op: Option<BinOp>,
        value: TExpr,
    },
    Expr(TExpr),
    If {
        cond: TExpr,
        then: TBlock,
        else_: Option<TElse>,
    },
    While {
        cond: TExpr,
        body: TBlock,
    },
    For {
        var: String,
        var_ty: Type,
        iter: TExpr,
        body: TBlock,
        var_slot: u32,
    },
    Loop {
        body: TBlock,
    },
    Return(Option<TExpr>),
    Break,
    Continue,
    Match {
        scrutinee: TExpr,
        scrut_ty: Type,
        arms: Vec<TMatchArm>,
    },
    Block(TBlock),
    Defer(TExpr),
}

#[derive(Clone, Debug)]
pub enum TElse {
    Block(TBlock),
    If(Box<TStmt>),
}

#[derive(Clone, Debug)]
pub struct TMatchArm {
    pub pat: TPat,
    pub guard: Option<TExpr>,
    pub body: TBlock,
}

#[derive(Clone, Debug)]
pub enum TPat {
    Wildcard,
    Lit(TLit),
    Bind {
        name: String,
        ty: Type,
        slot: u32,
    },
    Tuple(Vec<TPat>),
    Struct {
        id: u32,
        fields: Vec<(usize, TPat)>,
    }, // field index
    Enum {
        id: u32,
        variant: usize,
        fields: Vec<TPat>,
    },
    Or(Vec<TPat>),
    Range(Option<TExpr>, Option<TExpr>),
}

#[derive(Clone, Debug)]
pub enum TLit {
    Int(i128),
    Float(f64),
    Str(String),
    Char(char),
    Bool(bool),
    Null,
}

#[derive(Clone, Debug)]
pub struct TExpr {
    pub kind: TExprKind,
    pub ty: Type,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TExprKind {
    Lit(TLit),
    Var {
        name: String,
        slot: u32,
    },
    /// module-qualified function/const reference
    Global {
        name: String,
        func: Option<usize>,
        module: usize,
    },
    Unary {
        op: UnOp,
        expr: Box<TExpr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<TExpr>,
        rhs: Box<TExpr>,
    },
    Call {
        func: Box<TExpr>,
        args: Vec<TExpr>,
        func_sig: usize,
    },
    MethodCall {
        recv: Box<TExpr>,
        method: String,
        args: Vec<TExpr>,
        func_sig: usize,
    },
    Field {
        recv: Box<TExpr>,
        field: usize,
        name: String,
    },
    Index {
        recv: Box<TExpr>,
        index: Box<TExpr>,
    },
    Slice {
        recv: Box<TExpr>,
        start: Option<Box<TExpr>>,
        end: Option<Box<TExpr>>,
        end_inclusive: bool,
    },
    ArrayLit(Vec<TExpr>),
    StructLit {
        id: u32,
        fields: Vec<(usize, TExpr)>,
    },
    EnumLit {
        id: u32,
        variant: usize,
        args: Vec<TExpr>,
    },
    Closure {
        func: usize,
        /// captured values, evaluated in the enclosing function's context;
        /// prepended to user args when the closure is called
        env: Vec<TExpr>,
    }, // index into program funcs (synthetic)
    /// `{ stmts; tail }` block expression — value is `tail` (or Void)
    Block {
        block: TBlock,
        tail: Option<Box<TExpr>>,
    },
    IfExpr {
        cond: Box<TExpr>,
        then: Box<TExpr>,
        else_: Box<TExpr>,
    },
    MatchExpr {
        scrutinee: Box<TExpr>,
        arms: Vec<TMatchArm>,
    },
    Try(Box<TExpr>),
    Await(Box<TExpr>),
    Cast {
        expr: Box<TExpr>,
        ty: Type,
    },
    Sizeof(Type),
    Typeof(Box<TExpr>),
    New {
        id: u32,
        args: Vec<TExpr>,
    },
    Range {
        start: Box<TExpr>,
        end: Box<TExpr>,
        inclusive: bool,
    },
    TupleLit(Vec<TExpr>),
    /// Interpolated string: parts evaluated and concatenated.
    InterpStr {
        parts: Vec<InterpPart>,
    },
    /// Builtin print helper value
    Builtin(String),
}

#[derive(Clone, Debug)]
pub enum InterpPart {
    Lit(String),
    Expr(TExpr),
}

// ===================== Driver =====================

pub struct CompileOptions {
    /// Roots to compile: (name, path). First is entry.
    pub roots: Vec<(String, PathBuf)>,
    /// Extra module search dirs (for `import foo` → foo.zda or foo/mod.zda).
    pub search_dirs: Vec<PathBuf>,
    /// Stdlib root containing `std/*.zda` modules.
    pub stdlib: PathBuf,
    /// Enable extra lint warnings (unused variables, unused `mut`).
    pub lint: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            search_dirs: Vec::new(),
            stdlib: PathBuf::from("std"),
            lint: false,
        }
    }
}

/// Compile a set of source files into a typed program.
pub fn compile(opts: &CompileOptions) -> Result<TProgram, CompileError> {
    let mut cx = Context::new(opts);
    if let Err(d) = cx.load_roots() {
        return Err(CompileError {
            diags: d,
            map: cx.map.clone(),
        });
    }
    if let Err(d) = cx.resolve_imports() {
        return Err(CompileError {
            diags: d,
            map: cx.map.clone(),
        });
    }
    if let Err(d) = cx.collect_items() {
        return Err(CompileError {
            diags: d,
            map: cx.map.clone(),
        });
    }
    // Check synthetic (closure) functions. Closures capture enclosing
    // locals by value: the creation site records the visible variables and
    // they become hidden leading params of the synthetic function.
    // Processed as a worklist so closures nested inside closures work.
    let mut pending: Vec<RawFunc> = std::mem::take(&mut cx.synthetic_funcs);
    let mut syn_tfuncs = Vec::new();
    let mut i = 0;
    while i < pending.len() {
        let sf = pending[i].clone();
        let (imports, use_names) = cx.module_import_maps(sf.module);
        if let Some(tf) =
            cx.check_synthetic(sf.module, &sf.func, &sf.capture_env, &imports, &use_names)
        {
            syn_tfuncs.push(tf);
        }
        // closures created while checking this body append to
        // cx.synthetic_funcs — drain them into the worklist
        pending.extend(std::mem::take(&mut cx.synthetic_funcs));
        i += 1;
    }
    if cx.diags.has_errors() {
        return Err(CompileError {
            diags: cx.diags,
            map: cx.map,
        });
    }
    let mut prog = TProgram {
        modules: cx.modules,
        registry: cx.registry,
        entry: 0,
        synthetic_funcs: syn_tfuncs,
        diags: cx.diags,
        map: cx.map,
    };
    // Generics monomorphization: instantiate generic functions at each
    // concrete call site so both backends emit fully-typed code.
    monomorphize(&mut prog);
    // Ownership / borrow checking over the (now concrete) typed program.
    let own_diags = {
        let mut d = Diagnostics::new();
        ownership_check(&prog, &mut d);
        d
    };
    prog.diags.items.extend(own_diags.items);
    // Optional lint warnings (zedora lint).
    if opts.lint {
        let mut d = Diagnostics::new();
        lint_program(&prog, &mut d);
        prog.diags.items.extend(d.items);
    }
    if prog.diags.has_errors() {
        return Err(CompileError {
            diags: prog.diags,
            map: prog.map,
        });
    }
    Ok(prog)
}

// ===================== Context =====================

struct ModuleData {
    name: String,
    path: PathBuf,
    file_idx: usize,
    src: SourceFile,
    ast: Program,
    /// dotted path e.g. ["std","io"]
    path_segs: Vec<String>,
}

struct Context<'a> {
    opts: &'a CompileOptions,
    diags: Diagnostics,
    map: zdiag::SourceMap,
    modules: Vec<TModule>,
    /// raw parsed modules
    raw: Vec<ModuleData>,
    /// canonical path string -> module index
    path_to_mod: HashMap<String, usize>,
    /// alias/name -> module index per importing module
    registry: Registry,
    next_var: u32,
    /// synthetic functions (closures)
    synthetic_funcs: Vec<RawFunc>,
    /// monotonically increasing synthetic func index (== position in
    /// TProgram.synthetic_funcs)
    next_synthetic: usize,
}

#[derive(Clone)]
struct RawFunc {
    module: usize,
    name: String,
    func: Func,
    /// variables visible at the closure's creation site, captured by value:
    /// (name, type, slot-in-enclosing-function, is_mut)
    capture_env: Vec<(String, Type, u32, bool)>,
}

impl<'a> Context<'a> {
    fn new(opts: &'a CompileOptions) -> Self {
        Self {
            opts,
            diags: Diagnostics::new(),
            map: zdiag::SourceMap::default(),
            modules: Vec::new(),
            raw: Vec::new(),
            path_to_mod: HashMap::new(),
            registry: Registry::default(),
            next_var: 0,
            synthetic_funcs: Vec::new(),
            next_synthetic: 0,
        }
    }

    fn file_idx_for(&mut self, name: &str, path: &Path, src: String) -> usize {
        self.map.add(SourceFile::new(name, path.to_path_buf(), src))
    }

    fn load_file(&mut self, path: &Path, segs: &[String]) -> Option<usize> {
        let canon = segs.join(".");
        if let Some(&i) = self.path_to_mod.get(&canon) {
            return Some(i);
        }
        let src = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                self.diags.error(Diagnostic::error(
                    0,
                    Span::default(),
                    "Z0301",
                    format!("cannot read {}: {}", path.display(), e),
                ));
                return None;
            }
        };
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| canon.clone());
        let fidx = self.file_idx_for(&name, path, src.clone());
        let file = self.map.files[fidx].clone();
        let mut lex_diags = Diagnostics::new();
        let toks = zlex::lex(&file, fidx, &mut lex_diags);
        let (ast, pdiags) = zparse::parse(&file, fidx, toks);
        let mut all = Diagnostics::new();
        all.items.extend(lex_diags.items);
        all.items.extend(pdiags.items);
        // remap file index 0 -> fidx for diagnostics that reference this file
        for d in all.items.iter_mut() {
            if d.file == usize::MAX || d.file == 0 {
                // heuristics: diagnostics created with file 0 meant "this file"
                d.file = fidx;
            }
        }
        self.diags.items.extend(all.items);
        let mi = self.raw.len();
        self.raw.push(ModuleData {
            name: canon.clone(),
            path: path.to_path_buf(),
            file_idx: fidx,
            src: file,
            ast,
            path_segs: segs.to_vec(),
        });
        self.path_to_mod.insert(canon, mi);
        Some(mi)
    }

    fn load_roots(&mut self) -> Result<(), Diagnostics> {
        for (name, path) in &self.opts.roots {
            let segs: Vec<String> = name.split('.').map(|s| s.to_string()).collect();
            self.load_file(path, &segs);
        }
        if self.raw.is_empty() {
            self.diags.error(Diagnostic::error(
                0,
                Span::default(),
                "Z0302",
                "no input files",
            ));
        }
        if self.diags.has_errors() {
            return Err(self.diags.clone());
        }
        Ok(())
    }

    /// Find a module file for dotted path segments.
    fn find_module(&self, segs: &[String], from: &ModuleData) -> Option<PathBuf> {
        // 1. relative to importing file's directory
        let mut dir = from
            .path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        for s in &segs[..segs.len().saturating_sub(1)] {
            dir = dir.join(s);
        }
        let last = segs.last()?;
        let mut candidates = vec![
            dir.join(format!("{}.zda", last)),
            dir.join(last).join("mod.zda"),
            dir.join(format!("{}.zda", segs.join("/"))),
        ];
        // 2. search dirs
        for sd in &self.opts.search_dirs {
            let mut d = sd.clone();
            for s in segs {
                d = d.join(s);
            }
            candidates.push(d.with_extension("zda"));
            candidates.push(d.join("mod.zda"));
        }
        // 3. stdlib: std/<segs>.zda or std/<segs>/mod.zda
        let mut sd = self.opts.stdlib.clone();
        for s in segs {
            sd = sd.join(s);
        }
        candidates.push(sd.with_extension("zda"));
        candidates.push(sd.join("mod.zda"));
        // also treat first seg "std" -> stdlib/std/...
        candidates.iter().find(|p| p.exists()).cloned()
    }

    fn resolve_imports(&mut self) -> Result<(), Diagnostics> {
        let mut i = 0;
        while i < self.raw.len() {
            // clone import list to satisfy borrowck
            let imports: Vec<Import> = self.raw[i]
                .ast
                .items
                .iter()
                .filter_map(|it| {
                    if let ItemKind::Import(im) = &it.kind {
                        Some(im.clone())
                    } else {
                        None
                    }
                })
                .collect();
            for imp in imports {
                if imp.path.is_empty() {
                    continue;
                }
                // resolve path: if starts with "std" treat as stdlib absolute;
                // else try relative to current module dir first, then search dirs.
                let path = self.find_module(&imp.path, &self.raw[i]);
                match path {
                    Some(p) => {
                        let canon = imp.path.join(".");
                        if !self.path_to_mod.contains_key(&canon) {
                            self.load_file(&p, &imp.path);
                        }
                    }
                    None => {
                        let fidx = self.raw[i].file_idx;
                        self.diags.error(
                            Diagnostic::error(
                                fidx,
                                imp.span,
                                "Z0303",
                                format!("cannot find module '{}'", imp.path.join(".")),
                            )
                            .with_suggestion("check the module path and search directories"),
                        );
                    }
                }
            }
            i += 1;
        }
        if self.diags.has_errors() {
            return Err(self.diags.clone());
        }
        Ok(())
    }

    // ---------- item collection ----------

    fn collect_items(&mut self) -> Result<(), Diagnostics> {
        // First pass: register struct/enum/type names so signatures resolve.
        for mi in 0..self.raw.len() {
            self.register_type_decls(mi);
        }
        // Second pass: register traits, then build function signatures.
        for mi in 0..self.raw.len() {
            self.register_traits(mi);
            self.register_funcs(mi);
        }
        // Resolve struct fields / enum variants up front so generic
        // aggregate specialization during body checking sees them.
        for mi in 0..self.raw.len() {
            self.fill_type_fields(mi);
        }
        // Merge `extends` parents into child field lists (parent fields
        // form a prefix so inherited methods keep valid field indices).
        self.merge_inherited_fields();
        // Specs created while registering signatures (e.g. `Pair<T>` in a
        // parameter list) predate field resolution — refill them now that
        // base decls are complete.
        refill_specs(&mut self.registry);
        // Third pass: type-check bodies.
        for mi in 0..self.raw.len() {
            self.check_module(mi);
        }
        Ok(())
    }

    fn register_type_decls(&mut self, mi: usize) {
        let items = self.raw[mi].ast.items.clone();
        for item in &items {
            match &item.kind {
                ItemKind::Struct(sd) => {
                    let id = self.registry.structs.len() as u32;
                    self.registry.structs.push(StructInfo {
                        name: sd.name.clone(),
                        type_params: sd.type_params.clone(),
                        fields: vec![],
                        field_vis: vec![],
                        module: mi,
                        is_class: sd.is_class,
                        doc: item.doc.clone(),
                        methods: vec![],
                        origin: None,
                        spec_args: vec![],
                        extends: None,
                    });
                    self.registry.struct_by_name.insert(sd.name.clone(), id);
                }
                ItemKind::Enum(ed) => {
                    let id = self.registry.enums.len() as u32;
                    self.registry.enums.push(EnumInfo {
                        name: ed.name.clone(),
                        type_params: ed.type_params.clone(),
                        variants: vec![],
                        module: mi,
                        doc: item.doc.clone(),
                        methods: vec![],
                        origin: None,
                        spec_args: vec![],
                    });
                    self.registry.enum_by_name.insert(ed.name.clone(), id);
                }
                ItemKind::TypeAlias(ta) => {
                    self.registry
                        .aliases
                        .insert(ta.name.clone(), TypeRefAst(ta.ty.clone()));
                }
                _ => {}
            }
        }
    }

    /// Populate struct fields and enum variants for a module. Idempotent —
    /// runs once before body checking (and the check_module loop re-fills
    /// the same values harmlessly).
    fn fill_type_fields(&mut self, mi: usize) {
        let items = self.raw[mi].ast.items.clone();
        for item in &items {
            match &item.kind {
                ItemKind::Struct(sd) => {
                    if let Some(&sid) = self.registry.struct_by_name.get(&sd.name) {
                        let fields: Vec<(String, Type)> = sd
                            .fields
                            .iter()
                            .map(|f| {
                                (
                                    f.name.clone(),
                                    self.resolve_type_ref(&f.ty, &sd.type_params, mi),
                                )
                            })
                            .collect();
                        let vis = sd.fields.iter().map(|f| f.vis).collect();
                        self.registry.structs[sid as usize].fields = fields;
                        self.registry.structs[sid as usize].field_vis = vis;
                    }
                }
                ItemKind::Enum(ed) => {
                    if let Some(&eid) = self.registry.enum_by_name.get(&ed.name) {
                        let variants: Vec<VariantInfo> = ed
                            .variants
                            .iter()
                            .enumerate()
                            .map(|(i, v)| VariantInfo {
                                name: v.name.clone(),
                                fields: v
                                    .fields
                                    .iter()
                                    .map(|t| self.resolve_type_ref(t, &ed.type_params, mi))
                                    .collect(),
                                named_fields: vec![],
                                index: i,
                            })
                            .collect();
                        self.registry.enums[eid as usize].variants = variants;
                    }
                }
                _ => {}
            }
        }
    }

    /// Resolve `extends` clauses and merge parent fields into each child.
    /// Parent fields form a prefix of the child's field list so methods
    /// compiled against the parent keep valid field indices; a child field
    /// redeclaring a parent name overwrites the inherited slot.
    fn merge_inherited_fields(&mut self) {
        // (struct id, parent name, parent is generic, file idx)
        let mut links: Vec<(u32, String, bool, usize)> = Vec::new();
        for mi in 0..self.raw.len() {
            let fidx = self.raw[mi].file_idx;
            for item in &self.raw[mi].ast.items {
                let ItemKind::Struct(sd) = &item.kind else {
                    continue;
                };
                let Some(tr) = &sd.extends else { continue };
                let Some(&sid) = self.registry.struct_by_name.get(&sd.name) else {
                    continue;
                };
                let (pname, gen) = match tr {
                    TypeRef::Named(n) => (n.clone(), false),
                    TypeRef::Path(segs) => match segs.last() {
                        Some(n) => (n.clone(), false),
                        None => continue,
                    },
                    TypeRef::Generic { name, args } => (name.clone(), !args.is_empty()),
                    _ => {
                        self.diags.error(Diagnostic::error(
                            fidx,
                            item.span,
                            "Z0457",
                            "extends requires a plain type name".to_string(),
                        ));
                        continue;
                    }
                };
                links.push((sid, pname, gen, fidx));
            }
        }
        for (sid, pname, gen, fidx) in links {
            let Some(&pid) = self.registry.struct_by_name.get(&pname) else {
                self.diags.error(Diagnostic::error(
                    fidx,
                    Span::default(),
                    "Z0457",
                    format!("cannot find parent struct '{}' in extends clause", pname),
                ));
                continue;
            };
            if pid == sid {
                self.diags.error(Diagnostic::error(
                    fidx,
                    Span::default(),
                    "Z0458",
                    format!("struct '{}' cannot extend itself", pname),
                ));
                continue;
            }
            let pinfo = self.registry.structs[pid as usize].clone();
            if pinfo.type_params.is_empty() == false {
                self.diags.error(Diagnostic::error(
                    fidx,
                    Span::default(),
                    "Z0457",
                    format!("generic parent '{}' is not supported in extends", pname),
                ));
                continue;
            }
            if gen {
                self.diags.error(Diagnostic::error(
                    fidx,
                    Span::default(),
                    "Z0457",
                    "generic type arguments are not supported in extends".to_string(),
                ));
                continue;
            }
            self.registry.structs[sid as usize].extends = Some(pid);
        }
        // Compute merged field lists for every struct (parents first via
        // recursion), then write them back so reads during the compute
        // phase always see the pre-merge (own) fields.
        let n = self.registry.structs.len();
        let mut merged: HashMap<u32, Vec<(String, Type, Visibility)>> = HashMap::new();
        for sid in 0..n as u32 {
            let mut stack = vec![sid];
            self.compute_merged_fields(sid, &mut stack, &mut merged);
        }
        for (sid, fields) in merged {
            if let Some(info) = self.registry.structs.get_mut(sid as usize) {
                info.fields = fields
                    .iter()
                    .map(|(n, t, _)| (n.clone(), t.clone()))
                    .collect();
                info.field_vis = fields.iter().map(|(_, _, v)| *v).collect();
            }
        }
    }

    /// Recursively compute the merged (parent-prefix) field list for `sid`.
    /// `merged` memoizes results; `stack` detects inheritance cycles.
    fn compute_merged_fields(
        &mut self,
        sid: u32,
        stack: &mut Vec<u32>,
        merged: &mut HashMap<u32, Vec<(String, Type, Visibility)>>,
    ) -> Vec<(String, Type, Visibility)> {
        if let Some(f) = merged.get(&sid) {
            return f.clone();
        }
        if stack.iter().filter(|&&s| s == sid).count() > 1 {
            let fidx = self
                .registry
                .structs
                .get(sid as usize)
                .map(|s| self.raw.get(s.module).map(|m| m.file_idx).unwrap_or(0))
                .unwrap_or(0);
            self.diags.error(Diagnostic::error(
                fidx,
                Span::default(),
                "Z0458",
                "cyclic inheritance chain detected".to_string(),
            ));
            return vec![];
        }
        let info = match self.registry.structs.get(sid as usize) {
            Some(i) => i.clone(),
            None => return vec![],
        };
        let mut out: Vec<(String, Type, Visibility)> = match info.extends {
            Some(pid) => {
                stack.push(sid);
                let p = self.compute_merged_fields(pid, stack, merged);
                stack.pop();
                p
            }
            None => vec![],
        };
        for ((n, t), v) in info
            .fields
            .iter()
            .cloned()
            .zip(info.field_vis.iter().cloned())
        {
            if let Some(slot) = out.iter_mut().find(|(mn, _, _)| *mn == n) {
                *slot = (n, t, v);
            } else {
                out.push((n, t, v));
            }
        }
        merged.insert(sid, out.clone());
        out
    }

    /// Register trait/interface declarations so `impl Trait for Type`
    /// blocks can be validated against the required method set.
    fn register_traits(&mut self, mi: usize) {
        let items = self.raw[mi].ast.items.clone();
        for item in &items {
            if let ItemKind::Trait(td) = &item.kind {
                let mut methods = Vec::new();
                for sub in &td.items {
                    if let ItemKind::Func(f) = &sub.kind {
                        let params: Vec<Type> = f
                            .params
                            .iter()
                            .map(|p| {
                                p.ty.as_ref()
                                    .map(|t| self.resolve_type_ref(t, &td.type_params, mi))
                                    .unwrap_or(Type::Dyn)
                            })
                            .collect();
                        let ret = f
                            .ret
                            .as_ref()
                            .map(|t| self.resolve_type_ref(t, &td.type_params, mi))
                            .unwrap_or(Type::Void);
                        methods.push(TraitMethod {
                            name: f.name.clone(),
                            params,
                            ret,
                        });
                    }
                }
                self.registry.traits.insert(
                    td.name.clone(),
                    TraitSig {
                        name: td.name.clone(),
                        methods,
                    },
                );
            }
        }
    }

    /// Verify that `impl TraitName for TypeName` provides every method the
    /// trait declares, with a compatible signature. Emits Z045x errors.
    fn check_trait_impl(&mut self, mi: usize, ib: &ImplBlock, fidx: usize) {
        let Some(tname) = &ib.trait_name else { return };
        let Some(tsig) = self.registry.traits.get(tname).cloned() else {
            self.diags.error(Diagnostic::error(
                fidx,
                Span::default(),
                "Z0450",
                format!("unknown trait '{}' in impl block", tname),
            ));
            return;
        };
        self.registry
            .trait_impls
            .push((tname.clone(), ib.type_name.clone()));
        // impl methods registered for this type (self_type is a struct or
        // enum id; match by name since the id spaces overlap)
        let impl_sigs: Vec<&FuncSig> = self
            .registry
            .funcs
            .iter()
            .filter(|s| {
                if !(s.module == mi && s.is_method) {
                    return false;
                }
                match s.self_type {
                    Some(id) => {
                        self.registry
                            .structs
                            .get(id as usize)
                            .map(|x| x.name == ib.type_name)
                            .unwrap_or(false)
                            || self
                                .registry
                                .enums
                                .get(id as usize)
                                .map(|x| x.name == ib.type_name)
                                .unwrap_or(false)
                    }
                    None => false,
                }
            })
            .collect();
        for tm in &tsig.methods {
            let found = impl_sigs.iter().find(|s| s.name == tm.name);
            match found {
                None => {
                    self.diags.error(Diagnostic::error(
                        fidx,
                        Span::default(),
                        "Z0451",
                        format!(
                            "impl {} for {} is missing required method '{}'",
                            tname, ib.type_name, tm.name
                        ),
                    ));
                }
                Some(sig) => {
                    // params include self at [0]; compare arity and rough types
                    let want = tm.params.len();
                    let got = sig.params.len();
                    if want != got {
                        self.diags.error(Diagnostic::error(
                            fidx,
                            Span::default(),
                            "Z0452",
                            format!(
                                "method '{}': trait expects {} param(s), impl has {}",
                                tm.name, want, got
                            ),
                        ));
                    } else {
                        for (i, (wp, gp)) in tm.params.iter().zip(sig.params.iter()).enumerate() {
                            if !type_compatible(wp, &gp.1) {
                                self.diags.error(Diagnostic::error(
                                    fidx,
                                    Span::default(),
                                    "Z0453",
                                    format!(
                                        "method '{}': param {} type mismatch (trait {}, impl {})",
                                        tm.name,
                                        i + 1,
                                        wp.display(&self.registry),
                                        gp.1.display(&self.registry)
                                    ),
                                ));
                            }
                        }
                        if !type_compatible(&tm.ret, &sig.ret) {
                            self.diags.error(Diagnostic::error(
                                fidx,
                                Span::default(),
                                "Z0454",
                                format!(
                                    "method '{}': return type mismatch (trait {}, impl {})",
                                    tm.name,
                                    tm.ret.display(&self.registry),
                                    sig.ret.display(&self.registry)
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }

    fn register_funcs(&mut self, mi: usize) {
        let items = self.raw[mi].ast.items.clone();
        for item in &items {
            match &item.kind {
                ItemKind::Func(f) => {
                    let sig = self.func_sig(mi, f, item.doc.clone(), None);
                    let idx = self.registry.funcs.len();
                    self.registry.funcs.push(sig);
                    self.registry.module_funcs.insert((mi, f.name.clone()), idx);
                }
                ItemKind::Impl(ib) => {
                    for sub in &ib.items {
                        if let ItemKind::Func(f) = &sub.kind {
                            let sig =
                                self.func_sig(mi, f, sub.doc.clone(), Some(ib.type_name.clone()));
                            let idx = self.registry.funcs.len();
                            self.registry.funcs.push(sig.clone());
                            // attach to struct/enum
                            if let Some(&sid) = self.registry.struct_by_name.get(&ib.type_name) {
                                self.registry.structs[sid as usize].methods.push(idx);
                            }
                            if let Some(&eid) = self.registry.enum_by_name.get(&ib.type_name) {
                                self.registry.enums[eid as usize].methods.push(idx);
                            }
                            let _ = sig;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn func_sig(
        &mut self,
        mi: usize,
        f: &Func,
        doc: Option<String>,
        self_ty_name: Option<String>,
    ) -> FuncSig {
        let mut param_tys = Vec::new();
        let mut self_type = None;
        for p in &f.params {
            if p.name == "self" {
                if let Some(tn) = &self_ty_name {
                    if let Some(&sid) = self.registry.struct_by_name.get(tn) {
                        self_type = Some(sid);
                        param_tys.push(("self".into(), Type::Struct(sid)));
                        continue;
                    }
                    if let Some(&eid) = self.registry.enum_by_name.get(tn) {
                        self_type = Some(eid);
                        param_tys.push(("self".into(), Type::Enum(eid)));
                        continue;
                    }
                }
                param_tys.push((p.name.clone(), Type::Dyn));
                continue;
            }
            let ty =
                p.ty.as_ref()
                    .map(|t| self.resolve_type_ref(t, &f.type_params, mi))
                    .unwrap_or(Type::Dyn);
            param_tys.push((p.name.clone(), ty));
        }
        let ret = f
            .ret
            .as_ref()
            .map(|t| self.resolve_type_ref(t, &f.type_params, mi))
            .unwrap_or(Type::Void);
        FuncSig {
            name: f.name.clone(),
            type_params: f.type_params.clone(),
            params: param_tys,
            ret,
            module: mi,
            is_method: f.is_method || self_ty_name.is_some(),
            self_type,
            span: Span::default(),
            doc,
            where_clause: f.where_clause.clone(),
        }
    }

    /// Resolve a TypeRef to a Type. `type_params` maps names to Type::Param.
    fn resolve_type_ref(&mut self, tr: &TypeRef, tps: &[String], mi: usize) -> Type {
        match tr {
            TypeRef::Named(n) => self.named_type(n, tps),
            TypeRef::Path(segs) => {
                if segs.len() == 1 {
                    return self.named_type(&segs[0], tps);
                }
                // qualified: module.Type — resolve module then member
                let head = &segs[0];
                // find module by alias in this module's imports — approximate:
                // search all modules whose last seg matches head
                for (canon, &modi) in self.path_to_mod.iter() {
                    let parts: Vec<&str> = canon.split('.').collect();
                    if parts.last() == Some(&head.as_str()) {
                        let rest = &segs[1..];
                        let mut full = parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
                        full.extend(rest.iter().cloned());
                        let key = full.join(".");
                        if let Some(&m2) = self.path_to_mod.get(&key) {
                            let _ = m2;
                        }
                        let _ = modi;
                    }
                }
                // fallback: treat last segment as type name
                self.named_type(segs.last().unwrap(), tps)
            }
            TypeRef::Generic { name, args } => {
                let resolved_args: Vec<Type> = args
                    .iter()
                    .map(|a| self.resolve_type_ref(a, tps, mi))
                    .collect();
                match name.as_str() {
                    "Option" | "Some" => Type::Option(Box::new(
                        resolved_args.first().cloned().unwrap_or(Type::Dyn),
                    )),
                    "Result" => Type::Result(
                        Box::new(resolved_args.first().cloned().unwrap_or(Type::Dyn)),
                        Box::new(resolved_args.get(1).cloned().unwrap_or(Type::Str)),
                    ),
                    "Array" | "Vec" | "List" => Type::Array(Box::new(
                        resolved_args.first().cloned().unwrap_or(Type::Dyn),
                    )),
                    "Tuple" => Type::Tuple(resolved_args),
                    _ => {
                        // user generic struct/enum — monomorphize
                        if let Some(&sid) = self.registry.struct_by_name.get(name) {
                            self.specialize_agg(true, name, resolved_args, mi)
                        } else if let Some(&eid) = self.registry.enum_by_name.get(name) {
                            self.specialize_agg(false, name, resolved_args, mi)
                        } else {
                            self.named_type(name, tps)
                        }
                    }
                }
            }
            TypeRef::Option(inner) => Type::Option(Box::new(self.resolve_type_ref(inner, tps, mi))),
            TypeRef::Result(t, e) => Type::Result(
                Box::new(self.resolve_type_ref(t, tps, mi)),
                Box::new(self.resolve_type_ref(e, tps, mi)),
            ),
            TypeRef::Array(inner) => Type::Array(Box::new(self.resolve_type_ref(inner, tps, mi))),
            TypeRef::Tuple(ts) => Type::Tuple(
                ts.iter()
                    .map(|t| self.resolve_type_ref(t, tps, mi))
                    .collect(),
            ),
            TypeRef::Fn { params, ret } => Type::Fn(
                params
                    .iter()
                    .map(|t| self.resolve_type_ref(t, tps, mi))
                    .collect(),
                Box::new(self.resolve_type_ref(ret, tps, mi)),
            ),
            TypeRef::Ref(inner) => Type::Ref(Box::new(self.resolve_type_ref(inner, tps, mi))),
            TypeRef::Ptr(inner) => Type::Ptr(Box::new(self.resolve_type_ref(inner, tps, mi))),
            TypeRef::Dyn => Type::Dyn,
            TypeRef::Infer => Type::Dyn,
            TypeRef::Unit => Type::Unit,
        }
    }

    fn named_type(&mut self, n: &str, tps: &[String]) -> Type {
        if tps.contains(&n.to_string()) {
            return Type::Param(n.to_string());
        }
        match n {
            "void" | "unit" | "()" => Type::Void,
            "bool" | "boolean" => Type::Bool,
            "char" => Type::Char,
            "string" | "str" | "String" => Type::Str,
            "int" | "i64" | "long" => Type::Int,
            "i8" => Type::I8,
            "i16" => Type::I16,
            "i32" => Type::I32,
            "i128" => Type::I128,
            "u8" => Type::U8,
            "u16" => Type::U16,
            "u32" => Type::U32,
            "u64" => Type::U64,
            "u128" => Type::U128,
            "float" | "f32" => Type::Float,
            "double" | "f64" => Type::Double,
            "dynamic" | "dyn" | "any" | "object" => Type::Dyn,
            "Option" => Type::Option(Box::new(Type::Dyn)),
            _ => {
                if let Some(&sid) = self.registry.struct_by_name.get(n) {
                    Type::Struct(sid)
                } else if let Some(&eid) = self.registry.enum_by_name.get(n) {
                    Type::Enum(eid)
                } else if let Some(alias) = self.registry.aliases.get(n).cloned() {
                    self.resolve_type_ref(&alias.0, tps, 0)
                } else {
                    // unknown type name — record error lazily at use site;
                    // return Dyn so checking can continue
                    Type::Dyn
                }
            }
        }
    }

    /// Monomorphize a generic struct/enum at concrete type arguments.
    /// Returns `Type::Struct`/`Type::Enum` of the specialized declaration;
    /// non-generic declarations are returned unchanged (args ignored).
    fn specialize_agg(
        &mut self,
        is_struct: bool,
        base_name: &str,
        args: Vec<Type>,
        mi: usize,
    ) -> Type {
        let file_idx = self.raw.get(mi).map(|m| m.file_idx).unwrap_or(0);
        let kind = if is_struct { 'S' } else { 'E' };
        let arg_str = args
            .iter()
            .map(|t| t.display(&self.registry))
            .collect::<Vec<_>>()
            .join(", ");
        let key = format!("{}:{}<{}>", kind, base_name, arg_str);
        if let Some(&id) = self.registry.agg_spec.get(&key) {
            return if is_struct {
                Type::Struct(id)
            } else {
                Type::Enum(id)
            };
        }
        macro_rules! agg_err {
            ($code:expr, $msg:expr) => {{
                self.diags
                    .error(Diagnostic::error(file_idx, Span::default(), $code, $msg));
            }};
        }
        if is_struct {
            let Some(base) = self.registry.struct_by_name.get(base_name).copied() else {
                return Type::Dyn;
            };
            let binfo = self.registry.structs[base as usize].clone();
            if binfo.type_params.is_empty() {
                return Type::Struct(base);
            }
            if args.len() != binfo.type_params.len() {
                agg_err!(
                    "Z0455",
                    format!(
                        "struct '{}' expects {} type argument(s), got {}",
                        base_name,
                        binfo.type_params.len(),
                        args.len()
                    )
                );
                return Type::Struct(base);
            }
            let nid = create_agg_spec(&mut self.registry, true, base_name, base, args);
            return Type::Struct(nid);
        } else {
            let Some(base) = self.registry.enum_by_name.get(base_name).copied() else {
                return Type::Dyn;
            };
            let binfo = self.registry.enums[base as usize].clone();
            if binfo.type_params.is_empty() {
                return Type::Enum(base);
            }
            if args.len() != binfo.type_params.len() {
                agg_err!(
                    "Z0455",
                    format!(
                        "enum '{}' expects {} type argument(s), got {}",
                        base_name,
                        binfo.type_params.len(),
                        args.len()
                    )
                );
                return Type::Enum(base);
            }
            let nid = create_agg_spec(&mut self.registry, false, base_name, base, args);
            return Type::Enum(nid);
        }
    }

    // ---------- body checking ----------

    /// Rebuild the import/use maps for a module (same logic as check_module
    /// uses for item checking). Needed again when checking synthetic
    /// (closure) functions after all modules are processed.
    fn module_import_maps(
        &self,
        mi: usize,
    ) -> (HashMap<String, usize>, HashMap<String, (usize, String)>) {
        let mut imports = HashMap::new();
        let mut use_names = HashMap::new();
        for item in &self.raw[mi].ast.items {
            if let ItemKind::Import(im) = &item.kind {
                if let Some(&target) = self.path_to_mod.get(&im.path.join(".")) {
                    let alias = im.alias.clone().or_else(|| im.path.last().cloned());
                    if let Some(a) = alias {
                        imports.insert(a, target);
                    }
                    for (name, sel_alias) in &im.selective {
                        use_names.insert(
                            sel_alias.clone().unwrap_or_else(|| name.clone()),
                            (target, name.clone()),
                        );
                    }
                }
            }
        }
        (imports, use_names)
    }

    fn check_module(&mut self, mi: usize) {
        let items = self.raw[mi].ast.items.clone();
        let mut titems = Vec::new();
        // build import maps for this module
        let (imports, use_names) = self.module_import_maps(mi);
        for item in items {
            match item.kind {
                ItemKind::Func(f) => {
                    let tf = self.check_func(
                        mi,
                        &f,
                        item.doc.clone(),
                        None,
                        &imports,
                        &use_names,
                        false,
                        &[],
                    );
                    if let Some(tf) = tf {
                        // update signature index link
                        let full = format!("{}.{}", self.raw[mi].name, tf.name);
                        titems.push(TItem::Func(TFunc {
                            full_name: full,
                            ..tf
                        }));
                    }
                }
                ItemKind::Impl(ib) => {
                    self.check_trait_impl(mi, &ib, self.raw[mi].file_idx);
                    for sub in &ib.items {
                        if let ItemKind::Func(f) = &sub.kind {
                            if let Some(tf) = self.check_func(
                                mi,
                                f,
                                sub.doc.clone(),
                                Some(ib.type_name.clone()),
                                &imports,
                                &use_names,
                                false,
                                &[],
                            ) {
                                let full =
                                    format!("{}.{}::{}", self.raw[mi].name, ib.type_name, tf.name);
                                titems.push(TItem::Func(TFunc {
                                    full_name: full,
                                    ..tf
                                }));
                            }
                        }
                    }
                }
                ItemKind::Struct(sd) => {
                    // fill in fields now that types can resolve — skip
                    // structs with a resolved `extends` parent: their field
                    // list was already merged (parent prefix + own fields)
                    // by merge_inherited_fields.
                    if let Some(&sid) = self.registry.struct_by_name.get(&sd.name) {
                        if self.registry.structs[sid as usize].extends.is_none() {
                            let fields: Vec<(String, Type)> = sd
                                .fields
                                .iter()
                                .map(|f| {
                                    (
                                        f.name.clone(),
                                        self.resolve_type_ref(&f.ty, &sd.type_params, mi),
                                    )
                                })
                                .collect();
                            let vis = sd.fields.iter().map(|f| f.vis).collect();
                            self.registry.structs[sid as usize].fields = fields;
                            self.registry.structs[sid as usize].field_vis = vis;
                        }
                    }
                    if let Some(&sid) = self.registry.struct_by_name.get(&sd.name) {
                        titems.push(TItem::Struct(sid));
                    }
                }
                ItemKind::Enum(ed) => {
                    if let Some(&eid) = self.registry.enum_by_name.get(&ed.name) {
                        let variants: Vec<VariantInfo> = ed
                            .variants
                            .iter()
                            .enumerate()
                            .map(|(i, v)| {
                                let fields = v
                                    .fields
                                    .iter()
                                    .map(|t| self.resolve_type_ref(t, &ed.type_params, mi))
                                    .collect();
                                VariantInfo {
                                    name: v.name.clone(),
                                    fields,
                                    named_fields: vec![],
                                    index: i,
                                }
                            })
                            .collect();
                        self.registry.enums[eid as usize].variants = variants;
                        titems.push(TItem::Enum(eid));
                    }
                }
                ItemKind::Const(cd) => {
                    let fidx = self.raw[mi].file_idx;
                    let mut c = Checker::new(self, mi, fidx, &imports, &use_names);
                    let ty = cd
                        .ty
                        .as_ref()
                        .map(|t| c.resolve_type(t))
                        .unwrap_or(Type::Dyn);
                    let v = c.expr(&cd.value);
                    let vty = v.ty.clone();
                    c.unify(&ty, &vty, cd.value.span, "constant type mismatch");
                    titems.push(TItem::Const {
                        name: cd.name.clone(),
                        ty,
                        value: v,
                        span: cd.value.span,
                    });
                }
                ItemKind::TypeAlias(ta) => {
                    titems.push(TItem::TypeAlias {
                        name: ta.name.clone(),
                        ty: ta.ty.clone(),
                    });
                }
                _ => {}
            }
        }
        let name = self.raw[mi].name.clone();
        let path = self.raw[mi].path.clone();
        let file_idx = self.raw[mi].file_idx;
        let segs = self.raw[mi].path_segs.clone();
        self.modules.push(TModule {
            name,
            path,
            file_idx,
            items: titems,
            imports,
            use_names,
        });
        let _ = segs;
    }

    fn check_func(
        &mut self,
        mi: usize,
        f: &Func,
        doc: Option<String>,
        self_ty: Option<String>,
        imports: &HashMap<String, usize>,
        use_names: &HashMap<String, (usize, String)>,
        infer_ret: bool,
        pre_params: &[(String, Type, bool)],
    ) -> Option<TFunc> {
        let fidx = self.raw[mi].file_idx;
        let sig_idx = self.find_sig(mi, f, self_ty.as_deref());
        let mut c = Checker::new(self, mi, fidx, imports, use_names);
        c.tparams = f.type_params.clone();
        // params — captured environment values come first (closures only)
        let mut params: Vec<TParam> = pre_params
            .iter()
            .map(|(name, ty, is_mut)| TParam {
                name: name.clone(),
                ty: ty.clone(),
                is_mut: *is_mut,
                span: f.body.span,
            })
            .collect();
        for (i, p) in f.params.iter().enumerate() {
            let ty = if p.name == "self" {
                // the registered signature already records whether self is a
                // struct or enum — struct/enum id spaces are separate, so
                // re-deriving from the bare id is ambiguous
                sig_idx
                    .and_then(|si| c.cx.registry.funcs[si].params.get(i))
                    .map(|(_, t)| t.clone())
                    .unwrap_or(Type::Dyn)
            } else {
                p.ty.as_ref()
                    .map(|t| c.resolve_type(t))
                    .unwrap_or(Type::Dyn)
            };
            params.push(TParam {
                name: p.name.clone(),
                ty,
                is_mut: p.is_mut,
                span: p.span,
            });
            let _ = i;
        }
        let ret = f
            .ret
            .as_ref()
            .map(|t| c.resolve_type(t))
            .unwrap_or(if infer_ret { Type::Dyn } else { Type::Void });
        // declare params in the function's top scope and set return type
        c.ret_ty = ret.clone();
        for p in &params {
            c.declare(&p.name, p.ty.clone(), p.is_mut);
        }
        // body
        let body = c.block(&f.body);
        let slot_count = c.func_next_slot;
        // check return type compatibility loosely
        Some(TFunc {
            name: f.name.clone(),
            full_name: String::new(),
            type_params: f.type_params.clone(),
            params,
            ret,
            body,
            module: mi,
            span: f.body.span,
            doc,
            is_method: f.is_method || self_ty.is_some(),
            sig_index: sig_idx.unwrap_or(0),
            slot_count,
            n_captures: pre_params.len() as u32,
        })
    }

    fn check_synthetic(
        &mut self,
        mi: usize,
        f: &Func,
        captures: &[(String, Type, u32, bool)],
        imports: &HashMap<String, usize>,
        use_names: &HashMap<String, (usize, String)>,
    ) -> Option<TFunc> {
        let pre: Vec<(String, Type, bool)> = captures
            .iter()
            .map(|(n, t, _, m)| (n.clone(), t.clone(), *m))
            .collect();
        let mut tf =
            self.check_func(mi, f, None, None, imports, use_names, f.ret.is_none(), &pre)?;
        // synthetic funcs are only reachable through closure values —
        // they must not claim a real signature index
        tf.sig_index = usize::MAX;
        if f.ret.is_none() {
            // infer return type from top-level return statements
            let mut ret = Type::Void;
            for st in &tf.body.stmts {
                if let TStmtKind::Return(Some(e)) = &st.kind {
                    ret = e.ty.clone();
                    break;
                }
            }
            tf.ret = ret;
        }
        Some(tf)
    }

    fn find_sig(&self, mi: usize, f: &Func, self_ty: Option<&str>) -> Option<usize> {
        // match by name + param count among funcs of this module; for
        // methods additionally match the impl self type (struct/enum name)
        // since different types may define same-named methods
        self.registry.funcs.iter().position(|s| {
            if !(s.module == mi && s.name == f.name && s.params.len() == f.params.len()) {
                return false;
            }
            match self_ty {
                Some(tn) => s
                    .self_type
                    .map(|id| {
                        self.registry
                            .structs
                            .get(id as usize)
                            .map(|x| x.name == tn)
                            .unwrap_or(false)
                            || self
                                .registry
                                .enums
                                .get(id as usize)
                                .map(|x| x.name == tn)
                                .unwrap_or(false)
                    })
                    .unwrap_or(false),
                None => true,
            }
        })
    }
}

// ===================== Checker =====================

struct Scope {
    vars: HashMap<String, (Type, u32, bool)>, // name -> (type, slot, is_mut)
    next_slot: u32,
}

struct Checker<'a, 'b> {
    cx: &'a mut Context<'b>,
    module: usize,
    file_idx: usize,
    scopes: Vec<Scope>,
    imports: &'a HashMap<String, usize>,
    use_names: &'a HashMap<String, (usize, String)>,
    ret_ty: Type,
    loop_depth: u32,
    /// pending `?` propagation handled implicitly via Try exprs
    in_try: bool,
    /// monotonically increasing local slot counter for this function
    func_next_slot: u32,
    /// type parameters of the function being checked (`func f<T>`)
    tparams: Vec<String>,
}

impl<'a, 'b> Checker<'a, 'b> {
    fn new(
        cx: &'a mut Context<'b>,
        module: usize,
        file_idx: usize,
        imports: &'a HashMap<String, usize>,
        use_names: &'a HashMap<String, (usize, String)>,
    ) -> Self {
        Self {
            cx,
            module,
            file_idx,
            scopes: vec![Scope {
                vars: HashMap::new(),
                next_slot: 0,
            }],
            imports,
            use_names,
            ret_ty: Type::Void,
            loop_depth: 0,
            in_try: false,
            func_next_slot: 0,
            tparams: Vec::new(),
        }
    }

    fn err(&mut self, span: Span, code: &str, msg: impl Into<String>) -> Type {
        self.cx
            .diags
            .error(Diagnostic::error(self.file_idx, span, code, msg));
        Type::Dyn
    }

    fn push_scope(&mut self) {
        let next = self.scopes.last().map(|s| s.next_slot).unwrap_or(0);
        self.scopes.push(Scope {
            vars: HashMap::new(),
            next_slot: next,
        });
    }
    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn declare(&mut self, name: &str, ty: Type, is_mut: bool) -> u32 {
        let slot = self.func_next_slot;
        self.func_next_slot += 1;
        self.scopes
            .last_mut()
            .unwrap()
            .vars
            .insert(name.to_string(), (ty.clone(), slot, is_mut));
        slot
    }

    fn lookup(&self, name: &str) -> Option<(Type, u32, bool)> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.vars.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn resolve_type(&mut self, tr: &TypeRef) -> Type {
        let tps = self.tparams.clone();
        self.cx.resolve_type_ref(tr, &tps, self.module)
    }

    // ----- statements -----

    fn block(&mut self, b: &Block) -> TBlock {
        self.push_scope();
        let mut stmts = Vec::new();
        for s in &b.stmts {
            if let Some(ts) = self.stmt(s) {
                stmts.push(ts);
            }
        }
        self.pop_scope();
        TBlock {
            stmts,
            span: b.span,
        }
    }

    fn stmt(&mut self, s: &Stmt) -> Option<TStmt> {
        let span = s.span;
        let kind = match &s.kind {
            StmtKind::Let {
                name,
                ty,
                init,
                is_mut,
                is_const,
                ..
            } => {
                let declared = ty.as_ref().map(|t| self.resolve_type(t));
                let init_te = init.as_ref().map(|e| self.expr(e));
                let ty = match (&declared, &init_te) {
                    (Some(d), Some(i)) => {
                        self.unify(d, &i.ty, span, "type mismatch in declaration");
                        d.clone()
                    }
                    (Some(d), None) => d.clone(),
                    (None, Some(i)) => i.ty.clone(),
                    (None, None) => self.err(
                        span,
                        "Z0401",
                        format!("cannot infer type of '{}' — add a type annotation", name),
                    ),
                };
                if let Some(i) = &init_te {
                    if let Some(d) = &declared {
                        self.check_assignable(d, &i.ty, i.span, "initializer type mismatch");
                        self.check_int_literal(d, i);
                    }
                }
                let slot = self.declare(name, ty.clone(), *is_mut);
                TStmtKind::Let {
                    name: name.clone(),
                    ty,
                    init: init_te,
                    is_mut: *is_mut,
                    is_const: *is_const,
                    slot,
                }
            }
            StmtKind::Assign { target, op, value } => {
                let t = self.expr(target);
                let v = self.expr(value);
                if let Some(op) = op {
                    // compound: target op= value  =>  target = target op value
                    let binop = match op {
                        BinOp::AddAssign => BinOp::Add,
                        BinOp::SubAssign => BinOp::Sub,
                        BinOp::MulAssign => BinOp::Mul,
                        BinOp::DivAssign => BinOp::Div,
                        BinOp::ModAssign => BinOp::Mod,
                        _ => *op,
                    };
                    let res = self.binary_type(binop, &t.ty, &v.ty, span);
                    self.check_assignable(&t.ty, &res, span, "compound assignment type mismatch");
                } else {
                    self.check_assignable(&t.ty, &v.ty, v.span, "assignment type mismatch");
                    self.check_int_literal(&t.ty, &v);
                }
                TStmtKind::Assign {
                    target: t,
                    op: *op,
                    value: v,
                }
            }
            StmtKind::Expr(e) => TStmtKind::Expr(self.expr(e)),
            StmtKind::If { cond, then, else_ } => {
                let c = self.expr(cond);
                self.expect_bool(&c.ty, c.span, "if condition");
                let t = self.block(then);
                let e = else_.as_ref().map(|eb| match eb {
                    ElseBranch::Block(b) => TElse::Block(self.block(b)),
                    ElseBranch::If(st) => {
                        let inner = self.stmt(st);
                        inner
                            .map(|st| TElse::If(Box::new(st)))
                            .unwrap_or(TElse::Block(TBlock {
                                stmts: vec![],
                                span: Span::default(),
                            }))
                    }
                });
                TStmtKind::If {
                    cond: c,
                    then: t,
                    else_: e,
                }
            }
            StmtKind::While { cond, body } => {
                let c = self.expr(cond);
                self.expect_bool(&c.ty, c.span, "while condition");
                self.loop_depth += 1;
                let b = self.block(body);
                self.loop_depth -= 1;
                TStmtKind::While { cond: c, body: b }
            }
            StmtKind::For {
                var, iter, body, ..
            } => {
                let it = self.expr(iter);
                // determine element type
                let elem_ty = match &it.ty {
                    Type::Array(t) => (**t).clone(),
                    Type::Str => Type::Char,
                    Type::Param(_) | Type::Dyn | Type::Var(_) => Type::Dyn,
                    other => {
                        // range type? `a..b` produces Range expr typed as Array<Int>?
                        self.err(
                            it.span,
                            "Z0402",
                            format!(
                                "cannot iterate over type {}",
                                other.display(&self.cx.registry)
                            ),
                        );
                        Type::Dyn
                    }
                };
                let var_slot = self.declare(var, elem_ty.clone(), true);
                self.loop_depth += 1;
                let b = self.block(body);
                self.loop_depth -= 1;
                TStmtKind::For {
                    var: var.clone(),
                    var_ty: elem_ty,
                    iter: it,
                    body: b,
                    var_slot,
                }
            }
            StmtKind::Loop { body } => {
                self.loop_depth += 1;
                let b = self.block(body);
                self.loop_depth -= 1;
                TStmtKind::Loop { body: b }
            }
            StmtKind::Return(e) => {
                let te = e.as_ref().map(|x| self.expr(x));
                if let Some(t) = &te {
                    {
                        let rt = self.ret_ty.clone();
                        self.check_assignable(&rt, &t.ty, t.span, "return type mismatch");
                        self.check_int_literal(&rt, t);
                    }
                } else if self.ret_ty != Type::Void {
                    self.cx.diags.error(Diagnostic::error(
                        self.file_idx,
                        span,
                        "Z0403",
                        format!(
                            "expected return value of type {}",
                            self.ret_ty.display(&self.cx.registry)
                        ),
                    ));
                }
                TStmtKind::Return(te)
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    self.cx.diags.error(Diagnostic::error(
                        self.file_idx,
                        span,
                        "Z0404",
                        "'break' outside loop",
                    ));
                }
                TStmtKind::Break
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    self.cx.diags.error(Diagnostic::error(
                        self.file_idx,
                        span,
                        "Z0405",
                        "'continue' outside loop",
                    ));
                }
                TStmtKind::Continue
            }
            StmtKind::Match { scrutinee, arms } => {
                let sc = self.expr(scrutinee);
                let scty = sc.ty.clone();
                let arms = self.check_arms(&scty, arms);
                TStmtKind::Match {
                    scrutinee: sc,
                    scrut_ty: scty,
                    arms,
                }
            }
            StmtKind::Block(b) => TStmtKind::Block(self.block(b)),
            StmtKind::Defer(e) => TStmtKind::Defer(self.expr(e)),
        };
        Some(TStmt { kind, span })
    }

    fn check_arms(&mut self, scrut_ty: &Type, arms: &[MatchArm]) -> Vec<TMatchArm> {
        let mut out = Vec::new();
        for arm in arms {
            self.push_scope();
            let pat = self.pat(&arm.pat, scrut_ty);
            let guard = arm.guard.as_ref().map(|g| self.expr(g));
            if let Some(g) = &guard {
                self.expect_bool(&g.ty, g.span, "match guard");
            }
            let body = self.block(&arm.body);
            self.pop_scope();
            out.push(TMatchArm { pat, guard, body });
        }
        out
    }

    /// Resolve the aggregate id for a struct/enum pattern. When the
    /// scrutinee's type is a specialization (or decl) of the named base,
    /// prefer it so `Opt2::V` and `Opt2<int>::V` both match an `Opt2<int>`
    /// value; explicit `type_args` force specialization otherwise.
    fn pattern_agg_id(
        &mut self,
        name: &str,
        type_args: &[TypeRef],
        scrut_ty: &Type,
        is_struct: bool,
    ) -> Option<u32> {
        let scrut_id = match (is_struct, scrut_ty) {
            (true, Type::Struct(sid)) => Some(*sid),
            (false, Type::Enum(eid)) => Some(*eid),
            _ => None,
        };
        if let Some(sid) = scrut_id {
            let base = if is_struct {
                self.cx
                    .registry
                    .structs
                    .get(sid as usize)
                    .map(|s| s.origin.clone().unwrap_or_else(|| s.name.clone()))
            } else {
                self.cx
                    .registry
                    .enums
                    .get(sid as usize)
                    .map(|e| e.origin.clone().unwrap_or_else(|| e.name.clone()))
            };
            if base.as_deref() == Some(name) {
                return Some(sid);
            }
        }
        if type_args.is_empty() {
            return if is_struct {
                self.cx.registry.struct_by_name.get(name).copied()
            } else {
                self.cx.registry.enum_by_name.get(name).copied()
            };
        }
        let args: Vec<Type> = type_args.iter().map(|t| self.resolve_type(t)).collect();
        match self.cx.specialize_agg(is_struct, name, args, self.module) {
            Type::Struct(sid) => Some(sid),
            Type::Enum(eid) => Some(eid),
            _ => None,
        }
    }

    fn pat(&mut self, p: &Pattern, scrut_ty: &Type) -> TPat {
        match p {
            Pattern::Wildcard => TPat::Wildcard,
            Pattern::Lit(l) => TPat::Lit(match l {
                Lit::Int { value, .. } => TLit::Int(*value),
                Lit::Float { value, .. } => TLit::Float(*value),
                Lit::Str(s) => TLit::Str(unbrace(s)),
                Lit::Char(c) => TLit::Char(*c),
                Lit::Bool(b) => TLit::Bool(*b),
                Lit::Null => TLit::Null,
            }),
            Pattern::Ident(name) => {
                if name == "_" {
                    return TPat::Wildcard;
                }
                // "None"/"Some"/"Ok"/"Err" bare idents are enum patterns, not binds
                if matches!(name.as_str(), "None" | "Some" | "Ok" | "Err") {
                    return self.option_result_pat(name, scrut_ty);
                }
                let slot = self.declare(name, scrut_ty.clone(), false);
                TPat::Bind {
                    name: name.clone(),
                    ty: scrut_ty.clone(),
                    slot,
                }
            }
            Pattern::Tuple(ps) => {
                let elem_ty = match scrut_ty {
                    Type::Tuple(ts) => ts.clone(),
                    Type::Array(t) => vec![(**t).clone(); ps.len()],
                    _ => vec![Type::Dyn; ps.len()],
                };
                let pats = ps
                    .iter()
                    .enumerate()
                    .map(|(i, sp)| {
                        let et = elem_ty.get(i).cloned().unwrap_or(Type::Dyn);
                        self.pat(sp, &et)
                    })
                    .collect();
                TPat::Tuple(pats)
            }
            Pattern::Struct {
                name,
                type_args,
                fields,
            } => {
                // resolve struct by name (or specialize `Name<T>`)
                let id = self.pattern_agg_id(name, type_args, scrut_ty, true);
                match id {
                    Some(sid) => {
                        let sfields = self.cx.registry.structs[sid as usize].fields.clone();
                        let mut out = Vec::new();
                        for (fname, sub) in fields {
                            if let Some((idx, fty)) =
                                sfields.iter().enumerate().find(|(_, (n, _))| n == fname)
                            {
                                out.push((idx, self.pat(sub, &fty.1)));
                            } else {
                                self.cx.diags.error(Diagnostic::error(
                                    self.file_idx,
                                    Span::default(),
                                    "Z0406",
                                    format!("no field '{}' on struct '{}'", fname, name),
                                ));
                            }
                        }
                        TPat::Struct {
                            id: sid,
                            fields: out,
                        }
                    }
                    None => {
                        self.err(
                            Span::default(),
                            "Z0407",
                            format!("unknown struct '{}' in pattern", name),
                        );
                        TPat::Wildcard
                    }
                }
            }
            Pattern::Enum {
                name,
                type_args,
                variant,
                fields,
            } => {
                if name.is_empty() {
                    // bare variant: `Some(x)`, `Ok(v)`, `Err(e)`, or unqualified `Variant(..)`
                    let ftys: Vec<Type> = match variant.as_str() {
                        "Some" => vec![match scrut_ty {
                            Type::Option(t) => (**t).clone(),
                            _ => Type::Dyn,
                        }],
                        "Ok" => vec![match scrut_ty {
                            Type::Result(t, _) => (**t).clone(),
                            _ => Type::Dyn,
                        }],
                        "Err" => vec![match scrut_ty {
                            Type::Result(_, e) => (**e).clone(),
                            _ => Type::Dyn,
                        }],
                        _ => vec![Type::Dyn; fields.len()],
                    };
                    if matches!(variant.as_str(), "Some" | "Ok" | "Err") {
                        let (id, vi) = match variant.as_str() {
                            "Some" => (OPT_SENT, 0usize),
                            "Ok" => (RES_SENT, 0),
                            _ => (RES_SENT, 1),
                        };
                        let pats = fields
                            .iter()
                            .enumerate()
                            .map(|(i, fp)| {
                                let ft = ftys.get(i).cloned().unwrap_or(Type::Dyn);
                                self.pat(fp, &ft)
                            })
                            .collect();
                        return TPat::Enum {
                            id,
                            variant: vi,
                            fields: pats,
                        };
                    }
                    // unqualified user enum variant: find enum containing it
                    for (ei, einfo) in self.cx.registry.enums.iter().enumerate() {
                        if let Some(vi) = einfo.variants.iter().position(|v| v.name == *variant) {
                            let vinfo = einfo.variants[vi].clone();
                            let pats = fields
                                .iter()
                                .enumerate()
                                .map(|(i, fp)| {
                                    let fty = vinfo.fields.get(i).cloned().unwrap_or(Type::Dyn);
                                    self.pat(fp, &fty)
                                })
                                .collect();
                            return TPat::Enum {
                                id: ei as u32,
                                variant: vi,
                                fields: pats,
                            };
                        }
                    }
                    self.err(
                        Span::default(),
                        "Z0409",
                        format!("unknown variant '{}' in pattern", variant),
                    );
                    return TPat::Wildcard;
                }
                let eid = self.pattern_agg_id(name, type_args, scrut_ty, false);
                match eid {
                    Some(id) => {
                        let info = self.cx.registry.enums[id as usize].clone();
                        if let Some(vi) = info.variants.iter().position(|v| v.name == *variant) {
                            let vinfo = &info.variants[vi];
                            let pats = fields
                                .iter()
                                .enumerate()
                                .map(|(i, fp)| {
                                    let fty = vinfo.fields.get(i).cloned().unwrap_or(Type::Dyn);
                                    self.pat(fp, &fty)
                                })
                                .collect();
                            TPat::Enum {
                                id,
                                variant: vi,
                                fields: pats,
                            }
                        } else {
                            self.err(
                                Span::default(),
                                "Z0408",
                                format!("enum '{}' has no variant '{}'", name, variant),
                            );
                            TPat::Wildcard
                        }
                    }
                    None => {
                        self.err(
                            Span::default(),
                            "Z0409",
                            format!("unknown enum '{}' in pattern", name),
                        );
                        TPat::Wildcard
                    }
                }
            }
            Pattern::Or(ps) => {
                // Convert first alternative normally (declares its binds), then
                // reuse those slots for same-named binds in later alternatives so
                // codegen sees a consistent binding layout.
                let mut alts: Vec<TPat> = Vec::new();
                let mut slot_map: HashMap<String, u32> = HashMap::new();
                for (i, sp) in ps.iter().enumerate() {
                    if i == 0 {
                        let tp = self.pat(sp, scrut_ty);
                        collect_bind_slots(&tp, &mut slot_map);
                        alts.push(tp);
                    } else {
                        alts.push(self.pat_with_slots(sp, scrut_ty, &slot_map));
                    }
                }
                TPat::Or(alts)
            }
            Pattern::Range(lo, hi) => TPat::Range(
                lo.as_ref().map(|e| self.expr(e)),
                hi.as_ref().map(|e| self.expr(e)),
            ),
        }
    }

    /// Pattern conversion that reuses slots from `slot_map` for bound names.
    fn pat_with_slots(
        &mut self,
        p: &Pattern,
        scrut_ty: &Type,
        slot_map: &HashMap<String, u32>,
    ) -> TPat {
        // For composite patterns delegate to pat() but pre-seed identical binds:
        // simplest correct approach — convert with pat(), then remap Bind slots
        // for names present in slot_map.
        let tp = self.pat(p, scrut_ty);
        remap_pat_slots(&tp, slot_map)
    }

    /// `None` / bare `Some`-style idents as enum patterns for Option/Result.
    fn option_result_pat(&mut self, name: &str, scrut_ty: &Type) -> TPat {
        match name {
            "None" => TPat::Enum {
                id: OPT_SENT,
                variant: 1,
                fields: vec![],
            },
            "Some" => TPat::Enum {
                id: OPT_SENT,
                variant: 0,
                fields: vec![],
            },
            "Ok" => TPat::Enum {
                id: RES_SENT,
                variant: 0,
                fields: vec![],
            },
            "Err" => TPat::Enum {
                id: RES_SENT,
                variant: 1,
                fields: vec![],
            },
            _ => TPat::Wildcard,
        }
    }

    // ----- expressions -----

    fn expr(&mut self, e: &Expr) -> TExpr {
        let span = e.span;
        macro_rules! te {
            ($k:expr, $t:expr) => {
                TExpr {
                    kind: $k,
                    ty: $t,
                    span,
                }
            };
        }
        match &e.kind {
            ExprKind::Lit(l) => {
                if !e.interpolations.is_empty() {
                    if let Lit::Str(s) = l {
                        let parts = self.interp_parts(s, &e.interpolations);
                        return TExpr {
                            kind: TExprKind::InterpStr { parts },
                            ty: Type::Str,
                            span,
                        };
                    }
                }
                let lit = match l {
                    Lit::Int { value, .. } => TLit::Int(*value),
                    Lit::Float { value, .. } => TLit::Float(*value),
                    Lit::Str(s) => TLit::Str(unbrace(s)),
                    Lit::Char(c) => TLit::Char(*c),
                    Lit::Bool(b) => TLit::Bool(*b),
                    Lit::Null => TLit::Null,
                };
                let ty = match l {
                    Lit::Int {
                        suffix: Some(s), ..
                    } => int_suffix_type(s).unwrap_or(Type::Int),
                    Lit::Float {
                        suffix: Some(s), ..
                    } => {
                        if s == "f32" || s == "float" {
                            Type::Float
                        } else {
                            Type::Double
                        }
                    }
                    Lit::Int { .. } => Type::Int,
                    Lit::Float { .. } => Type::Double,
                    Lit::Str(_) => Type::Str,
                    Lit::Char(_) => Type::Char,
                    Lit::Bool(_) => Type::Bool,
                    Lit::Null => Type::Null,
                };
                // Range-check suffixed integer literals (`300i8` etc.).
                if let Lit::Int { value, .. } = l {
                    check_int_literal_value(&mut self.cx.diags, self.file_idx, span, *value, &ty);
                }
                te!(TExprKind::Lit(lit), ty)
            }
            ExprKind::Ident(name) => {
                if let Some((ty, slot, _)) = self.lookup(name) {
                    te!(
                        TExprKind::Var {
                            name: name.clone(),
                            slot
                        },
                        ty
                    )
                } else {
                    match self.resolve_global(name) {
                        Some(g) => {
                            let ty = match &g {
                                TExprKind::Global { func: Some(fi), .. } => {
                                    self.cx.registry.funcs[*fi].ret.clone()
                                }
                                _ => Type::Dyn,
                            };
                            // a bare function name used as value -> its fn type
                            let ty = if let TExprKind::Global { func: Some(fi), .. } = &g {
                                let sig = &self.cx.registry.funcs[*fi];
                                Type::Fn(
                                    sig.params.iter().map(|p| p.1.clone()).collect(),
                                    Box::new(sig.ret.clone()),
                                )
                            } else {
                                ty
                            };
                            te!(g, ty)
                        }
                        None => {
                            if name == "None" {
                                // bare `None` literal — Option<?>::None
                                te!(
                                    TExprKind::EnumLit {
                                        id: u32::MAX,
                                        variant: 1,
                                        args: vec![],
                                    },
                                    Type::Option(Box::new(Type::Dyn))
                                )
                            } else if let Some(k) = builtin_name(name) {
                                te!(TExprKind::Builtin(k), Type::Dyn)
                            } else {
                                self.err(span, "Z0410", format!("undefined identifier '{}'", name));
                                te!(TExprKind::Lit(TLit::Null), Type::Dyn)
                            }
                        }
                    }
                }
            }
            ExprKind::Path(segs) => {
                let k = self.path_expr(segs, span);
                te!(k, Type::Dyn)
            }
            ExprKind::Unary { op, expr } => {
                let inner = self.expr(expr);
                let ty = match op {
                    UnOp::Neg => {
                        if !inner.ty.is_numeric() {
                            self.err(
                                span,
                                "Z0411",
                                format!("cannot negate {}", inner.ty.display(&self.cx.registry)),
                            );
                        }
                        // `-<lit>` where the literal has an unsigned type is
                        // always out of range.
                        if let TExprKind::Lit(TLit::Int(v)) = &inner.kind {
                            if let Some((0, _)) = int_range(&inner.ty) {
                                if *v != 0 {
                                    self.cx.diags.error(Diagnostic::error(
                                        self.file_idx,
                                        span,
                                        "Z0459",
                                        format!("cannot negate unsigned literal {}", v),
                                    ));
                                }
                            }
                        }
                        inner.ty.clone()
                    }
                    UnOp::Not => {
                        self.expect_bool(&inner.ty, span, "'!' operand");
                        Type::Bool
                    }
                    UnOp::BitNot => {
                        if !inner.ty.is_integer() {
                            self.err(span, "Z0412", "'~' requires integer");
                        }
                        inner.ty.clone()
                    }
                    UnOp::Deref => match &inner.ty {
                        Type::Ref(t) | Type::Ptr(t) => (**t).clone(),
                        t => t.clone(),
                    },
                    UnOp::Ref => Type::Ref(Box::new(inner.ty.clone())),
                    UnOp::PreInc | UnOp::PreDec => inner.ty.clone(),
                };
                te!(
                    TExprKind::Unary {
                        op: *op,
                        expr: Box::new(inner)
                    },
                    ty
                )
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if *op == BinOp::Is || *op == BinOp::IsNot {
                    let l = self.expr(lhs);
                    let r = self.expr(rhs);
                    te!(
                        TExprKind::Binary {
                            op: *op,
                            lhs: Box::new(l),
                            rhs: Box::new(r)
                        },
                        Type::Bool
                    )
                } else if *op == BinOp::Assign {
                    let l = self.expr(lhs);
                    let r = self.expr(rhs);
                    self.check_assignable(&l.ty, &r.ty, r.span, "assignment type mismatch");
                    te!(
                        TExprKind::Binary {
                            op: *op,
                            lhs: Box::new(l),
                            rhs: Box::new(r)
                        },
                        Type::Void
                    )
                } else {
                    let l = self.expr(lhs);
                    let r = self.expr(rhs);
                    let ty = self.binary_type(*op, &l.ty, &r.ty, span);
                    self.check_binary_operands(*op, &l.ty, &r.ty, span);
                    te!(
                        TExprKind::Binary {
                            op: *op,
                            lhs: Box::new(l),
                            rhs: Box::new(r)
                        },
                        ty
                    )
                }
            }
            ExprKind::Call {
                callee,
                args,
                type_args,
            } => self.call_expr(callee, args, type_args, span),
            ExprKind::MethodCall {
                recv,
                method,
                args,
                type_args,
            } => self.method_call_expr(recv, method, args, type_args, span),
            ExprKind::Field { recv, field } => {
                let r = self.expr(recv);
                let rty = peel_ref(&r.ty);
                match &rty {
                    Type::Struct(sid) => {
                        let sfields = self.cx.registry.structs[*sid as usize].fields.clone();
                        if let Some((idx, fty)) =
                            sfields.iter().enumerate().find(|(_, (n, _))| n == field)
                        {
                            te!(
                                TExprKind::Field {
                                    recv: Box::new(r),
                                    field: idx,
                                    name: field.clone()
                                },
                                fty.1.clone()
                            )
                        } else {
                            self.err(span, "Z0413", format!("struct has no field '{}'", field));
                            te!(TExprKind::Lit(TLit::Null), Type::Dyn)
                        }
                    }
                    Type::Tuple(ts) => {
                        if let Ok(i) = field.parse::<usize>() {
                            if i < ts.len() {
                                te!(
                                    TExprKind::Index {
                                        recv: Box::new(r),
                                        index: Box::new(te!(
                                            TExprKind::Lit(TLit::Int(i as i128)),
                                            Type::Int
                                        )),
                                    },
                                    ts[i].clone()
                                )
                            } else {
                                self.err(span, "Z0415", "tuple index out of range");
                                te!(TExprKind::Lit(TLit::Null), Type::Dyn)
                            }
                        } else {
                            self.err(span, "Z0416", "expected numeric field on tuple");
                            te!(TExprKind::Lit(TLit::Null), Type::Dyn)
                        }
                    }
                    // Field access on a generic parameter defers to
                    // monomorphization; emit a dynamic field read.
                    Type::Param(_) | Type::Dyn => te!(
                        TExprKind::Field {
                            recv: Box::new(r),
                            field: usize::MAX,
                            name: field.clone()
                        },
                        Type::Dyn
                    ),
                    _ => {
                        self.err(
                            span,
                            "Z0417",
                            format!(
                                "cannot access field '{}' on {}",
                                field,
                                r.ty.display(&self.cx.registry)
                            ),
                        );
                        te!(TExprKind::Lit(TLit::Null), Type::Dyn)
                    }
                }
            }
            ExprKind::Index { recv, index } => {
                let r = self.expr(recv);
                let i = self.expr(index);
                self.expect_int_like(&i.ty, i.span, "index");
                let rty = peel_ref(&r.ty);
                let ty = match &rty {
                    Type::Array(t) => (**t).clone(),
                    Type::Str => Type::Char,
                    Type::Tuple(ts) => ts.first().cloned().unwrap_or(Type::Dyn),
                    // Generic parameters defer element typing to
                    // monomorphization; the runtime is dynamically typed.
                    Type::Param(_) | Type::Dyn => Type::Dyn,
                    _ => {
                        self.err(
                            span,
                            "Z0418",
                            format!("cannot index into {}", r.ty.display(&self.cx.registry)),
                        );
                        Type::Dyn
                    }
                };
                te!(
                    TExprKind::Index {
                        recv: Box::new(r),
                        index: Box::new(i)
                    },
                    ty
                )
            }
            ExprKind::Slice {
                recv,
                start,
                end,
                end_inclusive,
            } => {
                let r = self.expr(recv);
                let st = start.as_ref().map(|e| self.expr(e));
                let en = end.as_ref().map(|e| self.expr(e));
                for b in st.iter().chain(en.iter()) {
                    self.expect_int_like(&b.ty, b.span, "slice bound");
                }
                let rty = peel_ref(&r.ty);
                let ty = match &rty {
                    Type::Str => Type::Str,
                    Type::Array(t) => Type::Array(t.clone()),
                    Type::Tuple(ts) => Type::Tuple(ts.clone()),
                    // Slicing a generic parameter yields the same type.
                    Type::Param(_) => rty.clone(),
                    Type::Dyn => Type::Dyn,
                    _ => {
                        self.err(
                            span,
                            "Z0418",
                            format!("cannot slice {}", r.ty.display(&self.cx.registry)),
                        );
                        Type::Dyn
                    }
                };
                te!(
                    TExprKind::Slice {
                        recv: Box::new(r),
                        start: st.map(Box::new),
                        end: en.map(Box::new),
                        end_inclusive: *end_inclusive,
                    },
                    ty
                )
            }
            ExprKind::RangeTail { .. } => {
                self.err(span, "Z0426", "open-ended range is only valid inside `[]`");
                te!(TExprKind::Lit(TLit::Null), Type::Dyn)
            }
            ExprKind::ArrayLit(elems) => {
                let mut tes = Vec::new();
                let mut ety: Option<Type> = None;
                for el in elems {
                    let t = self.expr(el);
                    match &ety {
                        None => ety = Some(t.ty.clone()),
                        Some(e0) => {
                            self.unify(e0, &t.ty, t.span, "array elements must have the same type")
                        }
                    }
                    tes.push(t);
                }
                te!(
                    TExprKind::ArrayLit(tes),
                    Type::Array(Box::new(ety.unwrap_or(Type::Dyn)))
                )
            }
            ExprKind::StructLit {
                name,
                type_args,
                fields,
            } => {
                let id = if !type_args.is_empty() {
                    let tys: Vec<Type> = type_args.iter().map(|t| self.resolve_type(t)).collect();
                    match self.cx.specialize_agg(true, name, tys, self.module) {
                        Type::Struct(sid) => Some(sid),
                        _ => None,
                    }
                } else {
                    self.cx.registry.struct_by_name.get(name).copied()
                };
                match id {
                    Some(sid) => {
                        let sinfo = self.cx.registry.structs[sid as usize].clone();
                        let mut out = Vec::new();
                        for (fname, fexpr) in fields {
                            if let Some((idx, fty)) = sinfo
                                .fields
                                .iter()
                                .enumerate()
                                .find(|(_, (n, _))| n == fname)
                            {
                                let fe = self.expr(fexpr);
                                self.check_assignable(
                                    &fty.1,
                                    &fe.ty,
                                    fe.span,
                                    "field type mismatch",
                                );
                                out.push((idx, fe));
                            } else {
                                self.err(
                                    fexpr.span,
                                    "Z0419",
                                    format!("struct '{}' has no field '{}'", name, fname),
                                );
                            }
                        }
                        te!(
                            TExprKind::StructLit {
                                id: sid,
                                fields: out
                            },
                            Type::Struct(sid)
                        )
                    }
                    None => {
                        self.err(span, "Z0420", format!("unknown struct '{}'", name));
                        te!(TExprKind::Lit(TLit::Null), Type::Dyn)
                    }
                }
            }
            ExprKind::EnumLit {
                name,
                type_args,
                variant,
                args,
            } => {
                let eid = if !type_args.is_empty() {
                    let tys: Vec<Type> = type_args.iter().map(|t| self.resolve_type(t)).collect();
                    match self.cx.specialize_agg(false, name, tys, self.module) {
                        Type::Enum(id) => Some(id),
                        _ => None,
                    }
                } else {
                    self.cx.registry.enum_by_name.get(name).copied()
                };
                match eid {
                    Some(id) => {
                        let einfo = self.cx.registry.enums[id as usize].clone();
                        if let Some(vi) = einfo.variants.iter().position(|v| v.name == *variant) {
                            let vinfo = einfo.variants[vi].clone();
                            let mut tes = Vec::new();
                            for (i, a) in args.iter().enumerate() {
                                let fty = vinfo.fields.get(i).cloned().unwrap_or(Type::Dyn);
                                let te2 = self.expr(a);
                                self.check_assignable(
                                    &fty,
                                    &te2.ty,
                                    te2.span,
                                    "variant payload type mismatch",
                                );
                                tes.push(te2);
                            }
                            te!(
                                TExprKind::EnumLit {
                                    id,
                                    variant: vi,
                                    args: tes
                                },
                                Type::Enum(id)
                            )
                        } else {
                            self.err(
                                span,
                                "Z0421",
                                format!("enum '{}' has no variant '{}'", name, variant),
                            );
                            te!(TExprKind::Lit(TLit::Null), Type::Dyn)
                        }
                    }
                    None => {
                        self.err(span, "Z0422", format!("unknown enum '{}'", name));
                        te!(TExprKind::Lit(TLit::Null), Type::Dyn)
                    }
                }
            }
            ExprKind::Closure { params, body, ret } => {
                let mut cparams = Vec::new();
                for p in params {
                    let ty =
                        p.ty.as_ref()
                            .map(|t| self.resolve_type(t))
                            .unwrap_or(Type::Dyn);
                    cparams.push(TParam {
                        name: p.name.clone(),
                        ty,
                        is_mut: false,
                        span: p.span,
                    });
                }
                // Capture every local visible at the creation site by
                // value. Inner scopes shadow outer ones; the sorted-by-slot
                // order is shared by the env exprs below and the hidden
                // leading params of the synthetic function.
                let mut caps: Vec<(String, Type, u32, bool)> = Vec::new();
                {
                    let mut seen = std::collections::HashSet::new();
                    for sc in self.scopes.iter().rev() {
                        for (name, (ty, slot, is_mut)) in &sc.vars {
                            if seen.insert(name.clone()) {
                                caps.push((name.clone(), ty.clone(), *slot, *is_mut));
                            }
                        }
                    }
                    caps.sort_by_key(|c| c.2);
                }
                let env: Vec<TExpr> = caps
                    .iter()
                    .map(|(name, ty, slot, _)| TExpr {
                        kind: TExprKind::Var {
                            name: name.clone(),
                            slot: *slot,
                        },
                        ty: ty.clone(),
                        span,
                    })
                    .collect();
                let fret = ret
                    .as_ref()
                    .map(|t| self.resolve_type(t))
                    .unwrap_or(Type::Dyn);
                let idx = self.cx.next_synthetic;
                self.cx.next_synthetic += 1;
                let fname = format!("__closure_{}", idx);
                self.cx.synthetic_funcs.push(RawFunc {
                    module: self.module,
                    name: fname.clone(),
                    capture_env: caps,
                    func: Func {
                        name: fname,
                        type_params: vec![],
                        params: params.clone(),
                        ret: ret.clone(),
                        body: Block {
                            stmts: vec![Stmt {
                                kind: StmtKind::Return(Some((**body).clone())),
                                span: body.span,
                            }],
                            span: body.span,
                        },
                        is_extern: false,
                        is_async: false,
                        is_method: false,
                        self_type: None,
                        where_clause: vec![],
                    },
                });
                te!(
                    TExprKind::Closure { func: idx, env },
                    Type::Fn(
                        cparams.iter().map(|p| p.ty.clone()).collect(),
                        Box::new(fret)
                    )
                )
            }
            ExprKind::BlockExpr(b) => {
                let mut tb = self.block(b);
                // a trailing expression-statement is the block's value
                let tail = if matches!(tb.stmts.last().map(|s| &s.kind), Some(TStmtKind::Expr(_))) {
                    match tb.stmts.pop().unwrap().kind {
                        TStmtKind::Expr(e) => Some(Box::new(e)),
                        _ => None,
                    }
                } else {
                    None
                };
                let ty = tail.as_ref().map(|t| t.ty.clone()).unwrap_or(Type::Void);
                te!(TExprKind::Block { block: tb, tail }, ty)
            }
            ExprKind::IfExpr { cond, then, else_ } => {
                let c = self.expr(cond);
                self.expect_bool(&c.ty, c.span, "if condition");
                let t = self.expr(then);
                let el = self.expr(else_);
                self.unify(&t.ty, &el.ty, span, "if branches must have the same type");
                let tty = t.ty.clone();
                te!(
                    TExprKind::IfExpr {
                        cond: Box::new(c),
                        then: Box::new(t),
                        else_: Box::new(el),
                    },
                    tty
                )
            }
            ExprKind::MatchExpr { scrutinee, arms } => {
                let sc = self.expr(scrutinee);
                let arms = self.check_arms(&sc.ty, arms);
                te!(
                    TExprKind::MatchExpr {
                        scrutinee: Box::new(sc),
                        arms
                    },
                    Type::Dyn
                )
            }
            ExprKind::Try(inner) => {
                let i = self.expr(inner);
                let ty = match &i.ty {
                    Type::Result(t, _) => (**t).clone(),
                    Type::Option(t) => (**t).clone(),
                    _ => {
                        self.err(
                            span,
                            "Z0423",
                            format!(
                                "'?' requires Result or Option, found {}",
                                i.ty.display(&self.cx.registry)
                            ),
                        );
                        i.ty.clone()
                    }
                };
                te!(TExprKind::Try(Box::new(i)), ty)
            }
            ExprKind::Await(inner) => {
                // async/await uses eager run-to-completion semantics:
                // calling an `async func` evaluates its body immediately and
                // `await` yields the produced value. True scheduling is
                // provided by the concurrency primitives (spawn/sleep/join).
                let i = self.expr(inner);
                let ity = i.ty.clone();
                te!(TExprKind::Await(Box::new(i)), ity)
            }
            ExprKind::Cast { expr, ty } => {
                let inner = self.expr(expr);
                let target = self.resolve_type(ty);
                te!(
                    TExprKind::Cast {
                        expr: Box::new(inner),
                        ty: target.clone()
                    },
                    target
                )
            }
            ExprKind::Sizeof(ty) => {
                let t = self.resolve_type(ty);
                te!(TExprKind::Sizeof(t.clone()), Type::Int)
            }
            ExprKind::Typeof(inner) => {
                let i = self.expr(inner);
                te!(TExprKind::Typeof(Box::new(i)), Type::Str)
            }
            ExprKind::New { ty, args } => {
                let t = self.resolve_type(ty);
                match t {
                    Type::Struct(sid) => {
                        let sinfo = self.cx.registry.structs[sid as usize].clone();
                        let mut tes = Vec::new();
                        for (i, a) in args.iter().enumerate() {
                            let fty = sinfo
                                .fields
                                .get(i)
                                .map(|(_, t)| t.clone())
                                .unwrap_or(Type::Dyn);
                            let te2 = self.expr(a);
                            self.check_assignable(
                                &fty,
                                &te2.ty,
                                te2.span,
                                "constructor arg type mismatch",
                            );
                            tes.push(te2);
                        }
                        te!(TExprKind::New { id: sid, args: tes }, Type::Struct(sid))
                    }
                    Type::Enum(eid) => {
                        let einfo = self.cx.registry.enums[eid as usize].clone();
                        let mut tes = Vec::new();
                        for (i, a) in args.iter().enumerate() {
                            let fty = einfo
                                .variants
                                .first()
                                .and_then(|v| v.fields.get(i))
                                .cloned()
                                .unwrap_or(Type::Dyn);
                            let te2 = self.expr(a);
                            self.check_assignable(
                                &fty,
                                &te2.ty,
                                te2.span,
                                "constructor arg type mismatch",
                            );
                            tes.push(te2);
                        }
                        te!(
                            TExprKind::EnumLit {
                                id: eid,
                                variant: 0,
                                args: tes
                            },
                            Type::Enum(eid)
                        )
                    }
                    _ => {
                        self.err(span, "Z0425", "new requires struct or enum type");
                        te!(TExprKind::Lit(TLit::Null), Type::Dyn)
                    }
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s = self.expr(start);
                let e2 = self.expr(end);
                self.expect_int_like(&s.ty, s.span, "range start");
                self.expect_int_like(&e2.ty, e2.span, "range end");
                te!(
                    TExprKind::Range {
                        start: Box::new(s),
                        end: Box::new(e2),
                        inclusive: *inclusive,
                    },
                    Type::Array(Box::new(Type::Int))
                )
            }
            ExprKind::TupleLit(elems) => {
                let tes: Vec<TExpr> = elems.iter().map(|e| self.expr(e)).collect();
                let tys = tes.iter().map(|t| t.ty.clone()).collect();
                te!(TExprKind::TupleLit(tes), Type::Tuple(tys))
            }
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Lambda { body } => {
                let b = self.expr(body);
                te!(
                    TExprKind::Closure {
                        func: usize::MAX,
                        env: vec![]
                    },
                    Type::Fn(vec![], Box::new(b.ty.clone()))
                )
            }
        }
    }

    fn interp_parts(&mut self, cooked: &str, parts: &[InterpolatedPart]) -> Vec<InterpPart> {
        // parts reference byte ranges in cooked; Lit parts need unbrace()
        let mut out = Vec::new();
        for p in parts {
            match p {
                InterpolatedPart::Lit { start, end } => {
                    let s = cooked.get(*start..*end).unwrap_or("");
                    out.push(InterpPart::Lit(unbrace(s)));
                }
                InterpolatedPart::Expr(e) => {
                    out.push(InterpPart::Expr(self.expr(e)));
                }
            }
        }
        out
    }

    fn resolve_global(&mut self, name: &str) -> Option<TExprKind> {
        // local module const
        // check current module items for const
        // (consts are in TModule items; search raw ast too via registry? we stored consts as TItem)
        // Search all modules' use_names and own items:
        // 1. own module consts — we don't have them indexed; search registry? For v1,
        //    consts are resolved through module items at TModule level. Here we look
        //    up functions by (module, name) and consts via a side table.
        if let Some(&fi) = self
            .cx
            .registry
            .module_funcs
            .get(&(self.module, name.to_string()))
        {
            return Some(TExprKind::Global {
                name: name.to_string(),
                func: Some(fi),
                module: self.module,
            });
        }
        // imported module function? `name` alone can't be qualified; selective imports:
        if let Some(&(m, ref orig)) = self.use_names.get(name) {
            if let Some(&fi) = self.cx.registry.module_funcs.get(&(m, orig.clone())) {
                return Some(TExprKind::Global {
                    name: name.to_string(),
                    func: Some(fi),
                    module: m,
                });
            }
        }
        // consts declared in this module (raw AST)
        let const_hit = self.cx.raw[self.module]
            .ast
            .items
            .iter()
            .any(|item| matches!(&item.kind, ItemKind::Const(cd) if cd.name == name));
        if const_hit {
            return Some(TExprKind::Global {
                name: name.to_string(),
                func: None,
                module: self.module,
            });
        }
        // prelude/builtin types constructors handled by caller
        None
    }

    fn path_expr(&mut self, segs: &[String], span: Span) -> TExprKind {
        // a.b.c — first seg may be import alias or module name
        if segs.len() >= 2 {
            let head = &segs[0];
            // import alias?
            if let Some(&target_mod) = self.imports.get(head) {
                // remaining path: module.member(.member)
                let rest = &segs[1..];
                // function in module
                let fname = rest.join(".");
                // try (module, last) function
                if let Some(last) = rest.last() {
                    if let Some(&fi) = self
                        .cx
                        .registry
                        .module_funcs
                        .get(&(target_mod, last.clone()))
                    {
                        return TExprKind::Global {
                            name: fname,
                            func: Some(fi),
                            module: target_mod,
                        };
                    }
                }
                // const in module
                for item in &self.cx.raw[target_mod].ast.items {
                    if let ItemKind::Const(cd) = &item.kind {
                        if cd.name == *rest.last().unwrap() {
                            return TExprKind::Global {
                                name: fname,
                                func: None,
                                module: target_mod,
                            };
                        }
                    }
                }
                self.err(
                    span,
                    "Z0426",
                    format!("module '{}' has no member '{}'", head, rest.join(".")),
                );
                return TExprKind::Lit(TLit::Null);
            }
            // maybe TypeName.staticMember or TypeName.Variant
            if let Some(&sid) = self.cx.registry.struct_by_name.get(head) {
                if let Some(last) = segs.last() {
                    // associated const or variant
                    let _ = (sid, last);
                }
            }
            if let Some(&eid) = self.cx.registry.enum_by_name.get(head) {
                if segs.len() == 2 {
                    // EnumName.Variant — as expression value needs args; treat as variant ref
                    let einfo = self.cx.registry.enums[eid as usize].clone();
                    if let Some(vi) = einfo.variants.iter().position(|v| v.name == segs[1]) {
                        return TExprKind::EnumLit {
                            id: eid,
                            variant: vi,
                            args: vec![],
                        };
                    }
                }
            }
        }
        // fallback: treat as nested field access on ident
        if segs.is_empty() {
            return TExprKind::Lit(TLit::Null);
        }
        let mut cur = self.expr(&Expr {
            kind: ExprKind::Ident(segs[0].clone()),
            span,
            interpolations: vec![],
        });
        for seg in &segs[1..] {
            let rty = cur.ty.clone();
            match rty {
                Type::Struct(sid) => {
                    let sfields = self.cx.registry.structs[sid as usize].fields.clone();
                    if let Some((idx, fty)) =
                        sfields.iter().enumerate().find(|(_, (n, _))| n == seg)
                    {
                        let fty = fty.1.clone();
                        cur = TExpr {
                            kind: TExprKind::Field {
                                recv: Box::new(cur),
                                field: idx,
                                name: seg.clone(),
                            },
                            ty: fty,
                            span,
                        };
                    } else {
                        self.err(span, "Z0428", format!("no field '{}'", seg));
                        cur = TExpr {
                            kind: TExprKind::Lit(TLit::Null),
                            ty: Type::Dyn,
                            span,
                        };
                    }
                }
                _ => {
                    self.err(
                        span,
                        "Z0429",
                        format!(
                            "cannot access field '{}' on {}",
                            seg,
                            rty.display(&self.cx.registry)
                        ),
                    );
                    cur = TExpr {
                        kind: TExprKind::Lit(TLit::Null),
                        ty: Type::Dyn,
                        span,
                    };
                }
            }
        }
        cur.kind
    }

    fn call_expr(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        type_args: &[TypeRef],
        span: Span,
    ) -> TExpr {
        // builtin constructors: Some(x), Ok(x), Err(e), print(...)
        if let ExprKind::Ident(name) = &callee.kind {
            match name.as_str() {
                "Some" => {
                    let a = args.first().map(|e| self.expr(e)).unwrap_or(TExpr {
                        kind: TExprKind::Lit(TLit::Null),
                        ty: Type::Dyn,
                        span,
                    });
                    return TExpr {
                        kind: TExprKind::EnumLit {
                            id: u32::MAX,
                            variant: 0,
                            args: vec![a.clone()],
                        },
                        ty: Type::Option(Box::new(a.ty.clone())),
                        span,
                    };
                }
                "None" => {
                    return TExpr {
                        kind: TExprKind::EnumLit {
                            id: u32::MAX,
                            variant: 1,
                            args: vec![],
                        },
                        ty: Type::Option(Box::new(Type::Dyn)),
                        span,
                    };
                }
                "Ok" => {
                    let a = args.first().map(|e| self.expr(e)).unwrap_or(TExpr {
                        kind: TExprKind::Lit(TLit::Null),
                        ty: Type::Dyn,
                        span,
                    });
                    return TExpr {
                        kind: TExprKind::EnumLit {
                            id: u32::MAX - 1,
                            variant: 0,
                            args: vec![a.clone()],
                        },
                        ty: Type::Result(Box::new(a.ty.clone()), Box::new(Type::Str)),
                        span,
                    };
                }
                "Err" => {
                    let a = args.first().map(|e| self.expr(e)).unwrap_or(TExpr {
                        kind: TExprKind::Lit(TLit::Null),
                        ty: Type::Dyn,
                        span,
                    });
                    return TExpr {
                        kind: TExprKind::EnumLit {
                            id: u32::MAX - 1,
                            variant: 1,
                            args: vec![a.clone()],
                        },
                        ty: Type::Result(Box::new(Type::Dyn), Box::new(a.ty.clone())),
                        span,
                    };
                }
                "print" | "println" | "eprint" | "eprintln" => {
                    let mut tes = Vec::new();
                    for a in args {
                        tes.push(self.expr(a));
                    }
                    return TExpr {
                        kind: TExprKind::Call {
                            func: Box::new(TExpr {
                                kind: TExprKind::Builtin(name.to_string()),
                                ty: Type::Fn(vec![], Box::new(Type::Void)),
                                span,
                            }),
                            args: tes,
                            func_sig: usize::MAX,
                        },
                        ty: Type::Void,
                        span,
                    };
                }
                _ => {}
            }
        }
        let c = self.expr(callee);
        let mut tes = Vec::new();
        for a in args {
            tes.push(self.expr(a));
        }
        // resolve signature
        let sig_idx = match &c.kind {
            TExprKind::Global { func: Some(fi), .. } => Some(*fi),
            TExprKind::Var { .. } => None, // closure call — sig unknown
            _ => None,
        };
        // check arg count if sig known
        let mut subst: HashMap<String, Type> = HashMap::new();
        if let Some(si) = sig_idx {
            let sig = self.cx.registry.funcs[si].clone();
            if sig.params.len() != tes.len() && !sig.is_method {
                self.cx.diags.error(Diagnostic::error(
                    self.file_idx,
                    span,
                    "Z0430",
                    format!(
                        "function '{}' expects {} argument(s), got {}",
                        sig.name,
                        sig.params.len(),
                        tes.len()
                    ),
                ));
            }
            // Infer generic type arguments from the call's argument types so
            // the call site gets a concrete return type.
            if !sig.type_params.is_empty() {
                for (p, a) in sig.params.iter().zip(tes.iter()) {
                    unify_param(&p.1, &a.ty, &mut subst, &self.cx.registry);
                }
            }
            for (i, (p, a)) in sig.params.iter().zip(tes.iter()).enumerate() {
                let pt = subst_ty(&p.1, &subst);
                self.check_assignable(
                    &pt,
                    &a.ty,
                    a.span,
                    &format!("argument {} type mismatch", i + 1),
                );
                self.check_int_literal(&pt, a);
            }
        }
        let ret_ty = sig_idx
            .map(|si| {
                let r = self.cx.registry.funcs[si].ret.clone();
                subst_ty(&r, &subst)
            })
            .unwrap_or(Type::Dyn);
        TExpr {
            kind: TExprKind::Call {
                func: Box::new(c),
                args: tes,
                func_sig: sig_idx.unwrap_or(usize::MAX),
            },
            ty: ret_ty,
            span,
        }
    }

    fn method_call_expr(
        &mut self,
        recv: &Expr,
        method: &str,
        args: &[Expr],
        type_args: &[TypeRef],
        span: Span,
    ) -> TExpr {
        // `module.func(args)` — receiver is an imported module alias
        if let ExprKind::Ident(mod_name) = &recv.kind {
            if self.imports.contains_key(mod_name) {
                let callee = Expr {
                    kind: ExprKind::Path(vec![mod_name.clone(), method.to_string()]),
                    span,
                    interpolations: vec![],
                };
                return self.call_expr(&callee, args, type_args, span);
            }
        }
        let _ = type_args;
        let r = self.expr(recv);
        let mut tes = Vec::new();
        for a in args {
            tes.push(self.expr(a));
        }
        // find method on receiver type (auto-deref through references)
        let rty = peel_ref(&r.ty);
        let sig_idx = match &rty {
            Type::Struct(sid) => self.find_method(*sid as usize, true, method),
            Type::Enum(eid) => self.find_method(*eid as usize, false, method),
            Type::Str => self.find_prelude_method("string", method),
            Type::Array(_) => self.find_prelude_method("array", method),
            _ => None,
        };
        match sig_idx {
            Some(si) => {
                let sig = self.cx.registry.funcs[si].clone();
                // sig.params includes self
                let expected = sig.params.len().saturating_sub(1);
                if expected != tes.len() {
                    self.cx.diags.error(Diagnostic::error(
                        self.file_idx,
                        span,
                        "Z0431",
                        format!(
                            "method '{}' expects {} argument(s), got {}",
                            method,
                            expected,
                            tes.len()
                        ),
                    ));
                }
                // Infer generic type arguments (self param unifies with the
                // receiver type) so the call site gets a concrete return type.
                let mut subst: HashMap<String, Type> = HashMap::new();
                if !sig.type_params.is_empty() {
                    if let Some(pt) = sig.params.first() {
                        unify_param(&pt.1, &rty, &mut subst, &self.cx.registry);
                    }
                    for (p, a) in sig.params.iter().skip(1).zip(tes.iter()) {
                        unify_param(&p.1, &a.ty, &mut subst, &self.cx.registry);
                    }
                }
                for (i, (p, a)) in sig.params.iter().skip(1).zip(tes.iter()).enumerate() {
                    let pt = subst_ty(&p.1, &subst);
                    self.check_assignable(
                        &pt,
                        &a.ty,
                        a.span,
                        &format!("argument {} type mismatch", i + 1),
                    );
                    self.check_int_literal(&pt, a);
                }
                let ret = subst_ty(&sig.ret, &subst);
                TExpr {
                    kind: TExprKind::MethodCall {
                        recv: Box::new(r),
                        method: method.to_string(),
                        args: tes,
                        func_sig: si,
                    },
                    ty: ret,
                    span,
                }
            }
            None => {
                // Receiver of generic/dynamic type: emit a dynamically
                // dispatched builtin call (`bm.dyn`) resolved at runtime.
                if matches!(rty, Type::Param(_) | Type::Dyn) {
                    let mname = TExpr {
                        kind: TExprKind::Lit(TLit::Str(method.to_string())),
                        ty: Type::Str,
                        span,
                    };
                    let mut all = Vec::with_capacity(tes.len() + 2);
                    all.push(r);
                    all.push(mname);
                    all.extend(tes);
                    return TExpr {
                        kind: TExprKind::Call {
                            func: Box::new(TExpr {
                                kind: TExprKind::Builtin("bm.dyn".to_string()),
                                ty: Type::Fn(vec![], Box::new(Type::Void)),
                                span,
                            }),
                            args: all,
                            func_sig: usize::MAX,
                        },
                        ty: Type::Dyn,
                        span,
                    };
                }
                // Builtin methods on primitive/container types.
                if let Some(ret_ty) = builtin_method_ret(&rty, method, tes.len()) {
                    let mut all = Vec::with_capacity(tes.len() + 1);
                    all.push(r);
                    all.extend(tes);
                    // char methods get a distinct prefix so backends can emit
                    // char-specific runtime calls.
                    let bp = if matches!(all[0].ty, Type::Char) {
                        "bc"
                    } else {
                        "bm"
                    };
                    return TExpr {
                        kind: TExprKind::Call {
                            func: Box::new(TExpr {
                                kind: TExprKind::Builtin(format!("{}.{}", bp, method)),
                                ty: Type::Fn(vec![], Box::new(Type::Void)),
                                span,
                            }),
                            args: all,
                            func_sig: usize::MAX,
                        },
                        ty: ret_ty,
                        span,
                    };
                }
                self.err(
                    span,
                    "Z0432",
                    format!(
                        "no method '{}' on {}",
                        method,
                        r.ty.display(&self.cx.registry)
                    ),
                );
                TExpr {
                    kind: TExprKind::MethodCall {
                        recv: Box::new(r),
                        method: method.to_string(),
                        args: tes,
                        func_sig: usize::MAX,
                    },
                    ty: Type::Dyn,
                    span,
                }
            }
        }
    }

    fn find_method(&self, id: usize, is_struct: bool, name: &str) -> Option<usize> {
        // Walk the `extends` chain so inherited methods resolve on
        // subclasses. Parent fields are a prefix of the child's layout, so
        // the parent's compiled field indices stay valid.
        let mut cur = Some((id as u32, is_struct));
        let mut depth = 0usize;
        while let Some((cid, cstruct)) = cur {
            depth += 1;
            if depth > 64 {
                return None;
            }
            let methods = if cstruct {
                self.cx
                    .registry
                    .structs
                    .get(cid as usize)
                    .map(|s| s.methods.clone())
            } else {
                self.cx
                    .registry
                    .enums
                    .get(cid as usize)
                    .map(|e| e.methods.clone())
            };
            if let Some(ms) = methods {
                if let Some(mi) = ms.into_iter().find(|&mi| {
                    self.cx
                        .registry
                        .funcs
                        .get(mi)
                        .map(|s| s.name == name)
                        .unwrap_or(false)
                }) {
                    return Some(mi);
                }
            }
            cur = if cstruct {
                self.cx
                    .registry
                    .structs
                    .get(cid as usize)
                    .and_then(|s| s.extends)
                    .map(|p| (p, true))
            } else {
                None
            };
        }
        None
    }

    fn find_prelude_method(&self, _kind: &str, _name: &str) -> Option<usize> {
        // std methods resolved at runtime via builtin dispatch — return None for now
        None
    }

    // ----- type helpers -----

    fn unify(&mut self, a: &Type, b: &Type, span: Span, ctx: &str) {
        self.check_assignable(a, b, span, ctx);
    }

    /// Two aggregate types are compatible when they are the same
    /// declaration, or specializations of the same generic base whose
    /// concrete arguments are compatible. A bare generic (`Pair`) is
    /// compatible with any of its specializations (`Pair<int>`).
    fn aggregate_compatible(&self, a: &Type, b: &Type) -> bool {
        fn agg_key<'r>(reg: &'r Registry, t: &Type) -> Option<(char, &'r str, &'r [Type], bool)> {
            match t {
                Type::Struct(id) => reg.structs.get(*id as usize).map(|s| {
                    (
                        'S',
                        s.origin.as_deref().unwrap_or(s.name.as_str()),
                        s.spec_args.as_slice(),
                        !s.type_params.is_empty(),
                    )
                }),
                Type::Enum(id) => reg.enums.get(*id as usize).map(|e| {
                    (
                        'E',
                        e.origin.as_deref().unwrap_or(e.name.as_str()),
                        e.spec_args.as_slice(),
                        !e.type_params.is_empty(),
                    )
                }),
                _ => None,
            }
        }
        let (Some((ak, an, aa, ag)), Some((bk, bn, ba, bg))) =
            (agg_key(&self.cx.registry, a), agg_key(&self.cx.registry, b))
        else {
            return false;
        };
        if ak != bk || an != bn {
            return false;
        }
        // bare generic decl is compatible with any specialization
        if ag || bg {
            return true;
        }
        aa.len() == ba.len() && aa.iter().zip(ba.iter()).all(|(x, y)| type_compatible(x, y))
    }

    fn check_assignable(&mut self, expected: &Type, actual: &Type, span: Span, ctx: &str) {
        if type_compatible(expected, actual) {
            return;
        }
        if self.aggregate_compatible(expected, actual) {
            return;
        }
        // numeric coercion allowed
        if expected.is_numeric() && actual.is_numeric() {
            return;
        }
        // Null assignable to ref types
        if matches!(actual, Type::Null)
            && !matches!(
                expected,
                Type::Int | Type::Float | Type::Double | Type::Bool | Type::Char
            )
        {
            return;
        }
        if matches!(expected, Type::Dyn) || matches!(actual, Type::Dyn) {
            return;
        }
        if matches!(expected, Type::Param(_)) || matches!(actual, Type::Param(_)) {
            return;
        }
        self.cx.diags.error(Diagnostic::error(
            self.file_idx,
            span,
            "Z0440",
            format!(
                "{}: expected {}, found {}",
                ctx,
                expected.display(&self.cx.registry),
                actual.display(&self.cx.registry)
            ),
        ));
    }

    /// If `e` is an integer literal and `target` is a fixed-width integer
    /// type, verify the literal fits the target's range (Z0459).
    fn check_int_literal(&mut self, target: &Type, e: &TExpr) {
        match &e.kind {
            TExprKind::Lit(TLit::Int(v)) => {
                check_int_literal_value(&mut self.cx.diags, self.file_idx, e.span, *v, target);
            }
            // `-<lit>` is a unary expr, not part of the literal — check the
            // negated value against the target range.
            TExprKind::Unary {
                op: UnOp::Neg,
                expr: inner,
                ..
            } => {
                if let TExprKind::Lit(TLit::Int(v)) = &inner.kind {
                    check_int_literal_value(
                        &mut self.cx.diags,
                        self.file_idx,
                        e.span,
                        v.saturating_neg(),
                        target,
                    );
                }
            }
            _ => {}
        }
    }

    fn expect_bool(&mut self, ty: &Type, span: Span, what: &str) {
        if !matches!(ty, Type::Bool | Type::Dyn | Type::Param(_) | Type::Var(_)) {
            self.cx.diags.error(Diagnostic::error(
                self.file_idx,
                span,
                "Z0441",
                format!(
                    "{} must be bool, found {}",
                    what,
                    ty.display(&self.cx.registry)
                ),
            ));
        }
    }

    fn expect_int_like(&mut self, ty: &Type, span: Span, what: &str) {
        if !(ty.is_integer() || matches!(ty, Type::Dyn | Type::Param(_) | Type::Var(_))) {
            self.cx.diags.error(Diagnostic::error(
                self.file_idx,
                span,
                "Z0442",
                format!(
                    "{} must be an integer type, found {}",
                    what,
                    ty.display(&self.cx.registry)
                ),
            ));
        }
    }

    fn check_binary_operands(&mut self, op: BinOp, l: &Type, r: &Type, span: Span) {
        use BinOp::*;
        match op {
            Add | Sub | Mul | Div | Mod => {
                let ok = (l.is_numeric() && r.is_numeric())
                    || (op == Add && matches!(l, Type::Str) && matches!(r, Type::Str))
                    || (op == Add && matches!(l, Type::Array(_)) && matches!(r, Type::Array(_)))
                    || (op == Mul
                        && ((matches!(l, Type::Str) && r.is_integer())
                            || (matches!(r, Type::Str) && l.is_integer())));
                if !ok
                    && !matches!(l, Type::Dyn | Type::Param(_) | Type::Var(_))
                    && !matches!(r, Type::Dyn | Type::Param(_) | Type::Var(_))
                {
                    self.cx.diags.error(Diagnostic::error(
                        self.file_idx,
                        span,
                        "Z0443",
                        format!(
                            "operator {:?} not defined for {} and {}",
                            op,
                            l.display(&self.cx.registry),
                            r.display(&self.cx.registry)
                        ),
                    ));
                }
            }
            Eq | NotEq | Lt | LtEq | Gt | GtEq => {
                let ok = (l.is_numeric() && r.is_numeric())
                    || matches!(l, Type::Bool) && matches!(r, Type::Bool)
                    || matches!(l, Type::Str) && matches!(r, Type::Str)
                    || matches!(l, Type::Char) && matches!(r, Type::Char)
                    || type_compatible(l, r);
                if !ok
                    && !matches!(l, Type::Dyn | Type::Param(_) | Type::Var(_))
                    && !matches!(r, Type::Dyn | Type::Param(_) | Type::Var(_))
                {
                    self.cx.diags.error(Diagnostic::error(
                        self.file_idx,
                        span,
                        "Z0444",
                        format!(
                            "cannot compare {} and {}",
                            l.display(&self.cx.registry),
                            r.display(&self.cx.registry)
                        ),
                    ));
                }
            }
            And | Or => {
                self.expect_bool(l, span, "left operand");
                self.expect_bool(r, span, "right operand");
            }
            BitAnd | BitOr | BitXor | Shl | Shr => {
                if !(l.is_integer() && r.is_integer())
                    && !matches!(l, Type::Dyn | Type::Param(_) | Type::Var(_))
                    && !matches!(r, Type::Dyn | Type::Param(_) | Type::Var(_))
                {
                    self.cx.diags.error(Diagnostic::error(
                        self.file_idx,
                        span,
                        "Z0445",
                        format!("bitwise operator {:?} requires integers", op),
                    ));
                }
            }
            _ => {}
        }
    }

    fn binary_type(&mut self, op: BinOp, l: &Type, r: &Type, _span: Span) -> Type {
        use BinOp::*;
        match op {
            Eq | NotEq | Lt | LtEq | Gt | GtEq | And | Or | Is | IsNot => Type::Bool,
            Add => {
                if matches!(l, Type::Str) || matches!(r, Type::Str) {
                    Type::Str
                } else if let (Type::Array(a), Type::Array(b)) = (l, r) {
                    self.unify(a, b, _span, "array element types must match for +");
                    Type::Array(a.clone())
                } else {
                    numeric_promote(l, r)
                }
            }
            Mul => {
                if matches!(l, Type::Str) || matches!(r, Type::Str) {
                    Type::Str
                } else {
                    numeric_promote(l, r)
                }
            }
            Sub | Div | Mod | BitAnd | BitOr | BitXor | Shl | Shr => numeric_promote(l, r),
            Assign | AddAssign | SubAssign | MulAssign | DivAssign | ModAssign | NullCoalesce => {
                l.clone()
            }
        }
    }
}

fn suffix_unused(_l: &Lit) {}

fn int_suffix_type(s: &str) -> Option<Type> {
    Some(match s {
        "i8" => Type::I8,
        "i16" => Type::I16,
        "i32" => Type::I32,
        "i64" => Type::I64,
        "i128" => Type::I128,
        "u8" => Type::U8,
        "u16" => Type::U16,
        "u32" => Type::U32,
        "u64" => Type::U64,
        "u128" => Type::U128,
        _ => return None,
    })
}

fn type_compatible(a: &Type, b: &Type) -> bool {
    match (a, b) {
        (Type::Var(_), _) | (_, Type::Var(_)) => true,
        (Type::Param(_), _) | (_, Type::Param(_)) => true,
        (Type::Dyn, _) | (_, Type::Dyn) => true,
        (Type::Null, _) | (_, Type::Null) => true,
        (Type::Array(x), Type::Array(y)) => type_compatible(x, y),
        (Type::Tuple(xs), Type::Tuple(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| type_compatible(x, y))
        }
        (Type::Option(x), Type::Option(y)) => type_compatible(x, y),
        (Type::Result(t1, e1), Type::Result(t2, e2)) => {
            type_compatible(t1, t2) && type_compatible(e1, e2)
        }
        (Type::Struct(x), Type::Struct(y)) => x == y,
        (Type::Enum(x), Type::Enum(y)) => x == y,
        (Type::Fn(p1, r1), Type::Fn(p2, r2)) => {
            p1.len() == p2.len()
                && p1.iter().zip(p2.iter()).all(|(x, y)| type_compatible(x, y))
                && type_compatible(r1, r2)
        }
        _ => a == b,
    }
}

fn numeric_promote(l: &Type, r: &Type) -> Type {
    // float > double? double widest; promote to double if either is double
    if matches!(l, Type::Double) || matches!(r, Type::Double) {
        return Type::Double;
    }
    if matches!(l, Type::Float) || matches!(r, Type::Float) {
        return Type::Float;
    }
    // integer: if either non-i64 use wider? simplify: if both same keep, else Int
    if l == r {
        return l.clone();
    }
    if l.is_integer() && r.is_integer() {
        return Type::Int;
    }
    l.clone()
}

/// Resolve a `where` predicate type to a concrete `Type` during
/// monomorphization. Type parameters map through `subst`; aggregate type
/// arguments are ignored for bound checking (impls register under the
/// base name anyway).
fn resolve_where_ty(
    tr: &TypeRef,
    tparams: &[String],
    subst: &HashMap<String, Type>,
    reg: &Registry,
) -> Option<Type> {
    match tr {
        TypeRef::Named(n) => {
            if let Some(t) = subst.get(n) {
                return Some(t.clone());
            }
            if tparams.contains(n) {
                return Some(Type::Param(n.clone()));
            }
            Some(named_type_simple(n, reg))
        }
        TypeRef::Path(segs) => segs.last().and_then(|n| {
            if let Some(t) = subst.get(n) {
                Some(t.clone())
            } else {
                Some(named_type_simple(n, reg))
            }
        }),
        TypeRef::Generic { name, .. } => Some(named_type_simple(name, reg)),
        TypeRef::Option(inner) => {
            resolve_where_ty(inner, tparams, subst, reg).map(|t| Type::Option(Box::new(t)))
        }
        TypeRef::Result(t, e) => Some(Type::Result(
            Box::new(resolve_where_ty(t, tparams, subst, reg)?),
            Box::new(resolve_where_ty(e, tparams, subst, reg)?),
        )),
        TypeRef::Array(inner) => {
            resolve_where_ty(inner, tparams, subst, reg).map(|t| Type::Array(Box::new(t)))
        }
        TypeRef::Tuple(ts) => Some(Type::Tuple(
            ts.iter()
                .map(|t| resolve_where_ty(t, tparams, subst, reg))
                .collect::<Option<Vec<_>>>()?,
        )),
        TypeRef::Ref(inner) => {
            resolve_where_ty(inner, tparams, subst, reg).map(|t| Type::Ref(Box::new(t)))
        }
        TypeRef::Ptr(inner) => {
            resolve_where_ty(inner, tparams, subst, reg).map(|t| Type::Ptr(Box::new(t)))
        }
        TypeRef::Fn { params, ret } => Some(Type::Fn(
            params
                .iter()
                .map(|t| resolve_where_ty(t, tparams, subst, reg))
                .collect::<Option<Vec<_>>>()?,
            Box::new(resolve_where_ty(ret, tparams, subst, reg)?),
        )),
        TypeRef::Dyn | TypeRef::Infer => Some(Type::Dyn),
        TypeRef::Unit => Some(Type::Unit),
    }
}

fn named_type_simple(n: &str, reg: &Registry) -> Type {
    match n {
        "void" | "unit" | "()" => Type::Void,
        "bool" | "boolean" => Type::Bool,
        "char" => Type::Char,
        "string" | "str" | "String" => Type::Str,
        "int" | "i64" | "long" => Type::Int,
        "i8" => Type::I8,
        "i16" => Type::I16,
        "i32" => Type::I32,
        "i128" => Type::I128,
        "u8" => Type::U8,
        "u16" => Type::U16,
        "u32" => Type::U32,
        "u64" => Type::U64,
        "u128" => Type::U128,
        "float" | "f32" => Type::Float,
        "double" | "f64" => Type::Double,
        "dynamic" | "dyn" | "any" | "object" => Type::Dyn,
        "Option" => Type::Option(Box::new(Type::Dyn)),
        _ => {
            if let Some(&sid) = reg.struct_by_name.get(n) {
                Type::Struct(sid)
            } else if let Some(&eid) = reg.enum_by_name.get(n) {
                Type::Enum(eid)
            } else {
                Type::Dyn
            }
        }
    }
}

/// The name under which `impl Trait for Type` registers `ty` — matches
/// `trait_impls` entries. Specializations report their base name.
fn bound_type_name(ty: &Type, reg: &Registry) -> Option<String> {
    Some(match ty {
        Type::Bool => "bool".into(),
        Type::Char => "char".into(),
        Type::Str => "string".into(),
        Type::Int | Type::I64 => "int".into(),
        Type::I8 => "i8".into(),
        Type::I16 => "i16".into(),
        Type::I32 => "i32".into(),
        Type::I128 => "i128".into(),
        Type::U8 => "u8".into(),
        Type::U16 => "u16".into(),
        Type::U32 => "u32".into(),
        Type::U64 => "u64".into(),
        Type::U128 => "u128".into(),
        Type::Float => "float".into(),
        Type::Double => "double".into(),
        Type::Struct(id) => reg
            .structs
            .get(*id as usize)
            .map(|s| s.origin.clone().unwrap_or_else(|| s.name.clone()))?,
        Type::Enum(id) => reg
            .enums
            .get(*id as usize)
            .map(|e| e.origin.clone().unwrap_or_else(|| e.name.clone()))?,
        _ => return None,
    })
}

/// Enforce `where` clause trait bounds on concrete type arguments during
/// monomorphization. Bounds naming undeclared traits are ignored (builtin
/// bounds like `Copy`/`Clone` are not yet modeled).
fn check_where_clause(
    sig: &FuncSig,
    subst: &HashMap<String, Type>,
    reg: &Registry,
    diags: &mut Diagnostics,
    file_idx: usize,
    span: Span,
) {
    if sig.where_clause.is_empty() {
        return;
    }
    for pred in &sig.where_clause {
        let Some(ty) = resolve_where_ty(&pred.ty, &sig.type_params, subst, reg) else {
            continue;
        };
        if ty_has_param(&ty) || matches!(ty, Type::Dyn | Type::Param(_)) {
            continue;
        }
        let Some(tname) = bound_type_name(&ty, reg) else {
            continue;
        };
        for bound in &pred.bounds {
            if !reg.traits.contains_key(bound) {
                continue;
            }
            let ok = reg
                .trait_impls
                .iter()
                .any(|(t, n)| t == bound && n == &tname);
            if !ok {
                diags.error(Diagnostic::error(
                    file_idx,
                    span,
                    "Z0456",
                    format!(
                        "type '{}' does not implement trait '{}' required by where clause",
                        tname, bound
                    ),
                ));
            }
        }
    }
}

/// Create (or fetch from the `agg_spec` cache) a monomorphized aggregate
/// specialization `Base<args..>` and return its struct/enum id. The caller
/// must have validated that `base_id` is generic and `args` matches its
/// arity.
fn create_agg_spec(
    reg: &mut Registry,
    is_struct: bool,
    base_name: &str,
    base_id: u32,
    args: Vec<Type>,
) -> u32 {
    let kind = if is_struct { 'S' } else { 'E' };
    let arg_str = args
        .iter()
        .map(|t| t.display(reg))
        .collect::<Vec<_>>()
        .join(", ");
    let key = format!("{}:{}<{}>", kind, base_name, arg_str);
    if let Some(&id) = reg.agg_spec.get(&key) {
        return id;
    }
    let new_name = format!("{}<{}>", base_name, arg_str);
    if is_struct {
        let binfo = reg.structs[base_id as usize].clone();
        let subst: HashMap<String, Type> = binfo
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        let fields: Vec<(String, Type)> = binfo
            .fields
            .iter()
            .map(|(n, t)| (n.clone(), subst_ty(t, &subst)))
            .collect();
        let nid = reg.structs.len() as u32;
        reg.structs.push(StructInfo {
            name: new_name.clone(),
            type_params: vec![],
            fields,
            field_vis: binfo.field_vis.clone(),
            module: binfo.module,
            is_class: binfo.is_class,
            doc: None,
            methods: binfo.methods.clone(),
            origin: Some(base_name.to_string()),
            spec_args: args.clone(),
            extends: binfo.extends,
        });
        reg.struct_by_name.insert(new_name, nid);
        reg.agg_spec.insert(key, nid);
        nid
    } else {
        let binfo = reg.enums[base_id as usize].clone();
        let subst: HashMap<String, Type> = binfo
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        let variants: Vec<VariantInfo> = binfo
            .variants
            .iter()
            .map(|v| VariantInfo {
                name: v.name.clone(),
                fields: v.fields.iter().map(|t| subst_ty(t, &subst)).collect(),
                named_fields: v
                    .named_fields
                    .iter()
                    .map(|(n, t)| (n.clone(), subst_ty(t, &subst)))
                    .collect(),
                index: v.index,
            })
            .collect();
        let nid = reg.enums.len() as u32;
        reg.enums.push(EnumInfo {
            name: new_name.clone(),
            type_params: vec![],
            variants,
            module: binfo.module,
            doc: None,
            methods: binfo.methods.clone(),
            origin: Some(base_name.to_string()),
            spec_args: args.clone(),
        });
        reg.enum_by_name.insert(new_name, nid);
        reg.agg_spec.insert(key, nid);
        nid
    }
}

/// After monomorphization substitution, rewrite aggregate specialization
/// ids whose `spec_args` still contain type parameters (e.g. the `Pair<T>`
/// spec inside `fn swap<T>`) to the concrete specialization (`Pair<int>`).
/// Returns `None` when the id needs no remapping.
fn remap_spec_id(
    reg: &mut Registry,
    is_struct: bool,
    id: u32,
    subst: &HashMap<String, Type>,
) -> Option<u32> {
    let (origin, args) = if is_struct {
        let info = reg.structs.get(id as usize)?;
        (info.origin.clone()?, info.spec_args.clone())
    } else {
        let info = reg.enums.get(id as usize)?;
        (info.origin.clone()?, info.spec_args.clone())
    };
    if args.is_empty() {
        return None;
    }
    // Remap recursively so nested specs (`Wrapper<Pair<T>>`) resolve their
    // inner argument to the concrete specialization too.
    let new_args: Vec<Type> = args.iter().map(|a| remap_agg_ty(a, subst, reg)).collect();
    if new_args == args || new_args.iter().any(|t| ty_has_param(t)) {
        return None;
    }
    // Locate the base decl id for create_agg_spec.
    let base_id = if is_struct {
        *reg.struct_by_name.get(&origin)?
    } else {
        *reg.enum_by_name.get(&origin)?
    };
    // struct_by_name may now map the spec name too — origin is the base
    // name so this resolves to the generic decl.
    Some(create_agg_spec(reg, is_struct, &origin, base_id, new_args))
}

/// Apply `remap_spec_id` throughout a `Type`.
fn remap_agg_ty(ty: &Type, subst: &HashMap<String, Type>, reg: &mut Registry) -> Type {
    match ty {
        Type::Struct(id) => remap_spec_id(reg, true, *id, subst)
            .map(Type::Struct)
            .unwrap_or_else(|| ty.clone()),
        Type::Enum(id) => remap_spec_id(reg, false, *id, subst)
            .map(Type::Enum)
            .unwrap_or_else(|| ty.clone()),
        Type::Array(t) => Type::Array(Box::new(remap_agg_ty(t, subst, reg))),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| remap_agg_ty(t, subst, reg)).collect()),
        Type::Option(t) => Type::Option(Box::new(remap_agg_ty(t, subst, reg))),
        Type::Result(a, b) => Type::Result(
            Box::new(remap_agg_ty(a, subst, reg)),
            Box::new(remap_agg_ty(b, subst, reg)),
        ),
        Type::Ref(t) => Type::Ref(Box::new(remap_agg_ty(t, subst, reg))),
        Type::Ptr(t) => Type::Ptr(Box::new(remap_agg_ty(t, subst, reg))),
        Type::Fn(ps, r) => Type::Fn(
            ps.iter().map(|t| remap_agg_ty(t, subst, reg)).collect(),
            Box::new(remap_agg_ty(r, subst, reg)),
        ),
        _ => ty.clone(),
    }
}

/// Recompute fields/variants for aggregate specializations created before
/// the base declarations were fully populated (signature registration runs
/// ahead of `fill_type_fields`).
fn refill_specs(reg: &mut Registry) {
    for i in 0..reg.structs.len() {
        let Some(base_name) = reg.structs[i].origin.clone() else {
            continue;
        };
        let args = reg.structs[i].spec_args.clone();
        let Some(&bid) = reg.struct_by_name.get(&base_name) else {
            continue;
        };
        let binfo = reg.structs[bid as usize].clone();
        let subst: HashMap<String, Type> = binfo
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        reg.structs[i].fields = binfo
            .fields
            .iter()
            .map(|(n, t)| (n.clone(), subst_ty(t, &subst)))
            .collect();
        reg.structs[i].field_vis = binfo.field_vis.clone();
        reg.structs[i].extends = binfo.extends;
        reg.structs[i].methods = binfo.methods.clone();
    }
    for i in 0..reg.enums.len() {
        let Some(base_name) = reg.enums[i].origin.clone() else {
            continue;
        };
        let args = reg.enums[i].spec_args.clone();
        let Some(&bid) = reg.enum_by_name.get(&base_name) else {
            continue;
        };
        let binfo = reg.enums[bid as usize].clone();
        let subst: HashMap<String, Type> = binfo
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        reg.enums[i].variants = binfo
            .variants
            .iter()
            .map(|v| VariantInfo {
                name: v.name.clone(),
                fields: v.fields.iter().map(|t| subst_ty(t, &subst)).collect(),
                named_fields: v
                    .named_fields
                    .iter()
                    .map(|(n, t)| (n.clone(), subst_ty(t, &subst)))
                    .collect(),
                index: v.index,
            })
            .collect();
        reg.enums[i].methods = binfo.methods.clone();
    }
}

/// Rewrite spec aggregate ids inside pattern types (`TPat::Struct/Enum`).
fn remap_pat_agg(p: &mut TPat, subst: &HashMap<String, Type>, reg: &mut Registry) {
    match p {
        TPat::Tuple(ps) => ps.iter_mut().for_each(|x| remap_pat_agg(x, subst, reg)),
        TPat::Struct { id, fields, .. } => {
            if let Some(nid) = remap_spec_id(reg, true, *id, subst) {
                *id = nid;
            }
            for (_, x) in fields {
                remap_pat_agg(x, subst, reg);
            }
        }
        TPat::Enum { id, fields, .. } => {
            if *id != OPT_SENT && *id != RES_SENT {
                if let Some(nid) = remap_spec_id(reg, false, *id, subst) {
                    *id = nid;
                }
            }
            for x in fields {
                remap_pat_agg(x, subst, reg);
            }
        }
        TPat::Or(ps) => ps.iter_mut().for_each(|x| remap_pat_agg(x, subst, reg)),
        TPat::Range(lo, hi) => for _ in lo.iter_mut().chain(hi.iter_mut()) {},
        _ => {}
    }
}

/// After `subst_ty` has replaced type parameters in a monomorphized
/// function, rewrite any aggregate specialization ids that still refer to
/// parameterized specs (`Pair<T>`) to the concrete ones (`Pair<int>`).
fn remap_agg_in_tfunc(tf: &mut TFunc, subst: &HashMap<String, Type>, reg: &mut Registry) {
    for p in &mut tf.params {
        p.ty = remap_agg_ty(&p.ty, subst, reg);
    }
    tf.ret = remap_agg_ty(&tf.ret, subst, reg);
    for st in &mut tf.body.stmts {
        visit_stmt_exprs_mut(st, &mut |e| {
            e.ty = remap_agg_ty(&e.ty, subst, reg);
            match &mut e.kind {
                TExprKind::Cast { ty, .. } => *ty = remap_agg_ty(ty, subst, reg),
                TExprKind::Sizeof(t) => *t = remap_agg_ty(t, subst, reg),
                TExprKind::StructLit { id, .. } => {
                    if let Some(nid) = remap_spec_id(reg, true, *id, subst) {
                        *id = nid;
                    }
                }
                TExprKind::EnumLit { id, .. } | TExprKind::New { id, .. } => {
                    if *id != OPT_SENT && *id != RES_SENT {
                        if let Some(nid) = remap_spec_id(reg, false, *id, subst) {
                            *id = nid;
                        }
                    }
                }
                _ => {}
            }
        });
        // Patterns carry aggregate ids too.
        remap_stmt_pats(st, subst, reg);
    }
}

fn remap_stmt_pats(s: &mut TStmt, subst: &HashMap<String, Type>, reg: &mut Registry) {
    match &mut s.kind {
        TStmtKind::Match { arms, .. } => {
            for a in arms {
                remap_pat_agg(&mut a.pat, subst, reg);
            }
        }
        TStmtKind::Let { .. } => {}
        _ => {}
    }
    // MatchExpr arms inside expressions.
    visit_stmt_exprs_mut(s, &mut |e| {
        if let TExprKind::MatchExpr { arms, .. } = &mut e.kind {
            for a in arms {
                remap_pat_agg(&mut a.pat, subst, reg);
            }
        }
    });
}

/// Inclusive value range for fixed-width integer types. `u128` literals
/// are stored as `i128`, so its upper bound is `i128::MAX`.
fn int_range(ty: &Type) -> Option<(i128, i128)> {
    Some(match ty {
        Type::I8 => (i8::MIN as i128, i8::MAX as i128),
        Type::I16 => (i16::MIN as i128, i16::MAX as i128),
        Type::I32 => (i32::MIN as i128, i32::MAX as i128),
        Type::I64 => (i64::MIN as i128, i64::MAX as i128),
        Type::I128 => (i128::MIN, i128::MAX),
        Type::U8 => (0, u8::MAX as i128),
        Type::U16 => (0, u16::MAX as i128),
        Type::U32 => (0, u32::MAX as i128),
        Type::U64 => (0, u64::MAX as i128),
        Type::U128 => (0, i128::MAX),
        _ => return None,
    })
}

fn int_ty_name(ty: &Type) -> &'static str {
    match ty {
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::I128 => "i128",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        Type::U128 => "u128",
        _ => "int",
    }
}

/// Emit Z0459 when `value` does not fit `target`'s fixed-width range.
/// No-op for non-fixed-width targets (`int`, `float`, aggregates, ...).
fn check_int_literal_value(
    diags: &mut Diagnostics,
    file_idx: usize,
    span: Span,
    value: i128,
    target: &Type,
) {
    let Some((lo, hi)) = int_range(target) else {
        return;
    };
    if value < lo || value > hi {
        diags.error(Diagnostic::error(
            file_idx,
            span,
            "Z0459",
            format!(
                "integer literal {} out of range for {}",
                value,
                int_ty_name(target)
            ),
        ));
    }
}

fn expr_name(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Ident(s) => s.clone(),
        ExprKind::Path(ps) => ps.join("."),
        _ => String::new(),
    }
}

fn builtin_name(name: &str) -> Option<String> {
    match name {
        "print" | "println" | "eprint" | "eprintln" | "input" | "read_line" | "exit" | "panic"
        | "assert" | "assert_eq" | "len" | "type_name" | "spawn" | "sleep" | "join" | "chan"
        | "send" | "recv" | "try_recv" | "close" | "mutex" | "acquire" | "release"
        | "try_acquire" => Some(name.to_string()),
        _ => None,
    }
}

/// Replace \u{E000}/\u{E001} sentinels with literal braces.
pub fn unbrace(s: &str) -> String {
    s.replace('\u{E000}', "{").replace('\u{E001}', "}")
}

fn collect_bind_slots(p: &TPat, map: &mut HashMap<String, u32>) {
    match p {
        TPat::Bind { name, slot, .. } => {
            map.insert(name.clone(), *slot);
        }
        TPat::Tuple(ps) => {
            for x in ps {
                collect_bind_slots(x, map);
            }
        }
        TPat::Struct { fields, .. } => {
            for (_, x) in fields {
                collect_bind_slots(x, map);
            }
        }
        TPat::Enum { fields, .. } => {
            for x in fields {
                collect_bind_slots(x, map);
            }
        }
        TPat::Or(ps) => {
            for x in ps {
                collect_bind_slots(x, map);
            }
        }
        _ => {}
    }
}

/// Return a TPat with Bind slots replaced by slot_map values where the name
/// is present. Bindings not in the map keep fresh slots (they'll be dead).
fn remap_pat_slots(p: &TPat, map: &HashMap<String, u32>) -> TPat {
    match p {
        TPat::Bind { name, ty, slot } => {
            let s = map.get(name).copied().unwrap_or(*slot);
            // also need scope entry — handled by caller's declare; approximate:
            TPat::Bind {
                name: name.clone(),
                ty: ty.clone(),
                slot: s,
            }
        }
        TPat::Tuple(ps) => TPat::Tuple(ps.iter().map(|x| remap_pat_slots(x, map)).collect()),
        TPat::Struct { id, fields } => TPat::Struct {
            id: *id,
            fields: fields
                .iter()
                .map(|(i, x)| (*i, remap_pat_slots(x, map)))
                .collect(),
        },
        TPat::Enum {
            id,
            variant,
            fields,
        } => TPat::Enum {
            id: *id,
            variant: *variant,
            fields: fields.iter().map(|x| remap_pat_slots(x, map)).collect(),
        },
        TPat::Or(ps) => TPat::Or(ps.iter().map(|x| remap_pat_slots(x, map)).collect()),
        other => other.clone(),
    }
}

/// Return type for builtin methods on primitive/container types, or None.
/// `nargs` excludes the receiver.
/// Peel `&T`/`*T` layers — the runtime represents references transparently,
/// so member access auto-dereferences.
fn peel_ref(ty: &Type) -> Type {
    match ty {
        Type::Ref(t) | Type::Ptr(t) => peel_ref(t),
        t => t.clone(),
    }
}

fn builtin_method_ret(ty: &Type, m: &str, nargs: usize) -> Option<Type> {
    let int = Type::Int;
    let boolean = Type::Bool;
    let string = Type::Str;
    match (ty, m) {
        (Type::Str, "len") | (Type::Str, "length") if nargs == 0 => Some(int),
        (Type::Str, "is_empty") if nargs == 0 => Some(boolean),
        (Type::Str, "contains") if nargs == 1 => Some(boolean),
        (Type::Str, "starts_with") | (Type::Str, "ends_with") if nargs == 1 => Some(boolean),
        (Type::Str, "to_upper") | (Type::Str, "to_lower") | (Type::Str, "trim") if nargs == 0 => {
            Some(string)
        }
        (Type::Str, "repeat") if nargs == 1 => Some(string),
        (Type::Array(_), "len") | (Type::Array(_), "length") if nargs == 0 => Some(int),
        (Type::Array(_), "is_empty") if nargs == 0 => Some(boolean),
        (Type::Array(t), "push") if nargs == 1 => {
            let _ = t;
            Some(Type::Void)
        }
        (Type::Array(t), "pop") if nargs == 0 => Some((**t).clone()),
        (Type::Array(t), "first") | (Type::Array(t), "last") if nargs == 0 => {
            Some(Type::Option(Box::new((**t).clone())))
        }
        (Type::Array(t), "contains") if nargs == 1 => {
            let _ = t;
            Some(boolean)
        }
        (Type::Array(_), "clear") if nargs == 0 => Some(Type::Void),
        (Type::Tuple(ts), "len") if nargs == 0 && ts.len() == 0 => Some(int),
        // char methods
        (Type::Char, "to_upper") | (Type::Char, "to_lower") if nargs == 0 => Some(Type::Char),
        (Type::Char, "is_digit")
        | (Type::Char, "is_alpha")
        | (Type::Char, "is_alnum")
        | (Type::Char, "is_whitespace")
        | (Type::Char, "is_upper")
        | (Type::Char, "is_lower")
            if nargs == 0 =>
        {
            Some(boolean)
        }
        // Option methods
        (Type::Option(t), "is_some") | (Type::Option(t), "is_none") if nargs == 0 => {
            let _ = t;
            Some(boolean)
        }
        (Type::Option(t), "unwrap") if nargs == 0 => Some((**t).clone()),
        (Type::Option(t), "unwrap_or") if nargs == 1 => Some((**t).clone()),
        // Result methods
        (Type::Result(t, _), "is_ok") | (Type::Result(t, _), "is_err") if nargs == 0 => {
            let _ = t;
            Some(boolean)
        }
        (Type::Result(t, _), "unwrap") if nargs == 0 => Some((**t).clone()),
        (Type::Result(t, _), "unwrap_or") if nargs == 1 => Some((**t).clone()),
        // universal stringify — any type can be rendered as a string
        (_, "to_string") | (_, "str") | (_, "stringify") if nargs == 0 => Some(string),
        _ => None,
    }
}

// ===================== Generics monomorphization =====================

/// Where a TFunc lives inside a TProgram.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum FuncLoc {
    Mod(usize, usize), // (module index, item index)
    Syn(usize),        // synthetic_funcs index
}

fn prog_func_at<'a>(prog: &'a TProgram, loc: FuncLoc) -> Option<&'a TFunc> {
    match loc {
        FuncLoc::Mod(mi, ii) => match prog.modules.get(mi)?.items.get(ii)? {
            TItem::Func(f) => Some(f),
            _ => None,
        },
        FuncLoc::Syn(i) => prog.synthetic_funcs.get(i),
    }
}

fn prog_func_at_mut<'a>(prog: &'a mut TProgram, loc: FuncLoc) -> Option<&'a mut TFunc> {
    match loc {
        FuncLoc::Mod(mi, ii) => match prog.modules.get_mut(mi)?.items.get_mut(ii)? {
            TItem::Func(f) => Some(f),
            _ => None,
        },
        FuncLoc::Syn(i) => prog.synthetic_funcs.get_mut(i),
    }
}

/// Does `ty` still contain an unresolved type parameter/inference var?
fn ty_has_param(ty: &Type) -> bool {
    match ty {
        Type::Param(_) | Type::Var(_) => true,
        Type::Array(t) | Type::Option(t) | Type::Ref(t) | Type::Ptr(t) => ty_has_param(t),
        Type::Result(a, b) => ty_has_param(a) || ty_has_param(b),
        Type::Tuple(ts) | Type::Fn(ts, _) => ts.iter().any(ty_has_param),
        Type::Fn(_, r) => ty_has_param(r),
        _ => false,
    }
}

/// Substitute `Type::Param(name)` occurrences using `map`.
fn subst_ty(ty: &Type, map: &HashMap<String, Type>) -> Type {
    match ty {
        Type::Param(n) => map.get(n).cloned().unwrap_or_else(|| ty.clone()),
        Type::Array(t) => Type::Array(Box::new(subst_ty(t, map))),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| subst_ty(t, map)).collect()),
        Type::Option(t) => Type::Option(Box::new(subst_ty(t, map))),
        Type::Result(a, b) => Type::Result(Box::new(subst_ty(a, map)), Box::new(subst_ty(b, map))),
        Type::Fn(ps, r) => Type::Fn(
            ps.iter().map(|t| subst_ty(t, map)).collect(),
            Box::new(subst_ty(r, map)),
        ),
        Type::Ref(t) => Type::Ref(Box::new(subst_ty(t, map))),
        Type::Ptr(t) => Type::Ptr(Box::new(subst_ty(t, map))),
        other => other.clone(),
    }
}

/// Unify a generic parameter type `pat` with a concrete argument type
/// `act`, recording bindings for `Type::Param` names.
fn unify_param(pat: &Type, act: &Type, map: &mut HashMap<String, Type>, reg: &Registry) {
    match (pat, act) {
        (Type::Param(n), t) => {
            map.entry(n.clone()).or_insert_with(|| t.clone());
        }
        (Type::Array(a), Type::Array(b)) => unify_param(a, b, map, reg),
        (Type::Option(a), Type::Option(b)) => unify_param(a, b, map, reg),
        (Type::Result(a1, b1), Type::Result(a2, b2)) => {
            unify_param(a1, a2, map, reg);
            unify_param(b1, b2, map, reg);
        }
        (Type::Tuple(xs), Type::Tuple(ys)) => {
            for (x, y) in xs.iter().zip(ys.iter()) {
                unify_param(x, y, map, reg);
            }
        }
        (Type::Fn(p1, r1), Type::Fn(p2, r2)) => {
            for (x, y) in p1.iter().zip(p2.iter()) {
                unify_param(x, y, map, reg);
            }
            unify_param(r1, r2, map, reg);
        }
        (Type::Ref(a), Type::Ref(b)) | (Type::Ptr(a), Type::Ptr(b)) => unify_param(a, b, map, reg),
        // Specializations of the same generic base unify argument-wise:
        // `Pair<T>` against `Pair<int>` binds `T = int`.
        (Type::Struct(a), Type::Struct(b)) => {
            if let (Some(xi), Some(yi)) =
                (reg.structs.get(*a as usize), reg.structs.get(*b as usize))
            {
                if xi.origin.is_some() && xi.origin == yi.origin {
                    for (x, y) in xi.spec_args.iter().zip(yi.spec_args.iter()) {
                        unify_param(x, y, map, reg);
                    }
                }
            }
        }
        (Type::Enum(a), Type::Enum(b)) => {
            if let (Some(xi), Some(yi)) = (reg.enums.get(*a as usize), reg.enums.get(*b as usize)) {
                if xi.origin.is_some() && xi.origin == yi.origin {
                    for (x, y) in xi.spec_args.iter().zip(yi.spec_args.iter()) {
                        unify_param(x, y, map, reg);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Apply `subst` to every type carried by a typed AST node.
fn subst_expr_ty(e: &mut TExpr, map: &HashMap<String, Type>) {
    visit_exprs_mut(e, &mut |x| {
        x.ty = subst_ty(&x.ty, map);
        match &mut x.kind {
            TExprKind::Cast { ty, .. } => *ty = subst_ty(ty, map),
            TExprKind::Sizeof(t) => *t = subst_ty(t, map),
            _ => {}
        }
    });
}

fn subst_block_ty(b: &mut TBlock, map: &HashMap<String, Type>) {
    for s in &mut b.stmts {
        subst_stmt_ty(s, map);
    }
}

fn subst_stmt_ty(s: &mut TStmt, map: &HashMap<String, Type>) {
    match &mut s.kind {
        TStmtKind::Let { ty, init, .. } => {
            *ty = subst_ty(ty, map);
            if let Some(i) = init {
                subst_expr_ty(i, map);
            }
        }
        TStmtKind::Assign { target, value, .. } => {
            subst_expr_ty(target, map);
            subst_expr_ty(value, map);
        }
        TStmtKind::Expr(e) => subst_expr_ty(e, map),
        TStmtKind::If { cond, then, else_ } => {
            subst_expr_ty(cond, map);
            subst_block_ty(then, map);
            if let Some(el) = else_ {
                match el {
                    TElse::Block(b) => subst_block_ty(b, map),
                    TElse::If(st) => subst_stmt_ty(st, map),
                }
            }
        }
        TStmtKind::While { cond, body } => {
            subst_expr_ty(cond, map);
            subst_block_ty(body, map);
        }
        TStmtKind::For {
            var_ty, iter, body, ..
        } => {
            *var_ty = subst_ty(var_ty, map);
            subst_expr_ty(iter, map);
            subst_block_ty(body, map);
        }
        TStmtKind::Loop { body } => subst_block_ty(body, map),
        TStmtKind::Return(e) => {
            if let Some(x) = e {
                subst_expr_ty(x, map);
            }
        }
        TStmtKind::Match {
            scrutinee,
            scrut_ty,
            arms,
        } => {
            subst_expr_ty(scrutinee, map);
            *scrut_ty = subst_ty(scrut_ty, map);
            for a in arms {
                subst_pat_ty(&mut a.pat, map);
                if let Some(g) = &mut a.guard {
                    subst_expr_ty(g, map);
                }
                subst_block_ty(&mut a.body, map);
            }
        }
        TStmtKind::Block(b) => subst_block_ty(b, map),
        TStmtKind::Defer(e) => subst_expr_ty(e, map),
        _ => {}
    }
}

fn subst_pat_ty(p: &mut TPat, map: &HashMap<String, Type>) {
    match p {
        TPat::Bind { ty, .. } => *ty = subst_ty(ty, map),
        TPat::Tuple(ps) => ps.iter_mut().for_each(|x| subst_pat_ty(x, map)),
        TPat::Struct { fields, .. } => fields.iter_mut().for_each(|(_, x)| subst_pat_ty(x, map)),
        TPat::Enum { fields, .. } => fields.iter_mut().for_each(|x| subst_pat_ty(x, map)),
        TPat::Or(ps) => ps.iter_mut().for_each(|x| subst_pat_ty(x, map)),
        TPat::Range(lo, hi) => {
            for e in lo.iter_mut().chain(hi.iter_mut()) {
                subst_expr_ty(e, map);
            }
        }
        _ => {}
    }
}

fn subst_expr_full(e: &mut TExpr, map: &HashMap<String, Type>) {
    subst_expr_ty(e, map);
    match &mut e.kind {
        TExprKind::Unary { expr, .. } => subst_expr_full(expr, map),
        TExprKind::Binary { lhs, rhs, .. } => {
            subst_expr_full(lhs, map);
            subst_expr_full(rhs, map);
        }
        TExprKind::Call { func, args, .. } => {
            subst_expr_full(func, map);
            for a in args {
                subst_expr_full(a, map);
            }
        }
        TExprKind::MethodCall { recv, args, .. } => {
            subst_expr_full(recv, map);
            for a in args {
                subst_expr_full(a, map);
            }
        }
        TExprKind::Field { recv, .. } => subst_expr_full(recv, map),
        TExprKind::Index { recv, index } => {
            subst_expr_full(recv, map);
            subst_expr_full(index, map);
        }
        TExprKind::Slice {
            recv, start, end, ..
        } => {
            subst_expr_full(recv, map);
            if let Some(s) = start {
                subst_expr_full(s, map);
            }
            if let Some(en) = end {
                subst_expr_full(en, map);
            }
        }
        TExprKind::ArrayLit(items) | TExprKind::TupleLit(items) => {
            for i in items {
                subst_expr_full(i, map);
            }
        }
        TExprKind::StructLit { fields, .. } => {
            for (_, fe) in fields {
                subst_expr_full(fe, map);
            }
        }
        TExprKind::EnumLit { args, .. } | TExprKind::New { args, .. } => {
            for a in args {
                subst_expr_full(a, map);
            }
        }
        TExprKind::Closure { env, .. } => {
            for e2 in env {
                subst_expr_full(e2, map);
            }
        }
        TExprKind::Block { block, tail } => {
            subst_block_ty(block, map);
            if let Some(t) = tail {
                subst_expr_full(t, map);
            }
        }
        TExprKind::IfExpr { cond, then, else_ } => {
            subst_expr_full(cond, map);
            subst_expr_full(then, map);
            subst_expr_full(else_, map);
        }
        TExprKind::MatchExpr { scrutinee, arms } => {
            subst_expr_full(scrutinee, map);
            for a in arms {
                subst_pat_ty(&mut a.pat, map);
                if let Some(g) = &mut a.guard {
                    subst_expr_full(g, map);
                }
                subst_block_ty(&mut a.body, map);
            }
        }
        TExprKind::Try(inner) | TExprKind::Await(inner) | TExprKind::Typeof(inner) => {
            subst_expr_full(inner, map)
        }
        TExprKind::Range { start, end, .. } => {
            subst_expr_full(start, map);
            subst_expr_full(end, map);
        }
        TExprKind::InterpStr { parts } => {
            for p in parts {
                if let InterpPart::Expr(e2) = p {
                    subst_expr_full(e2, map);
                }
            }
        }
        _ => {}
    }
}

/// Visit every TExpr in a function body (mutable), calling `f` on each.
fn visit_exprs_mut(e: &mut TExpr, f: &mut impl FnMut(&mut TExpr)) {
    f(e);
    match &mut e.kind {
        TExprKind::Unary { expr, .. } => visit_exprs_mut(expr, f),
        TExprKind::Binary { lhs, rhs, .. } => {
            visit_exprs_mut(lhs, f);
            visit_exprs_mut(rhs, f);
        }
        TExprKind::Call { func, args, .. } => {
            visit_exprs_mut(func, f);
            for a in args {
                visit_exprs_mut(a, f);
            }
        }
        TExprKind::MethodCall { recv, args, .. } => {
            visit_exprs_mut(recv, f);
            for a in args {
                visit_exprs_mut(a, f);
            }
        }
        TExprKind::Field { recv, .. } => visit_exprs_mut(recv, f),
        TExprKind::Index { recv, index } => {
            visit_exprs_mut(recv, f);
            visit_exprs_mut(index, f);
        }
        TExprKind::Slice {
            recv, start, end, ..
        } => {
            visit_exprs_mut(recv, f);
            if let Some(s) = start {
                visit_exprs_mut(s, f);
            }
            if let Some(en) = end {
                visit_exprs_mut(en, f);
            }
        }
        TExprKind::ArrayLit(items) | TExprKind::TupleLit(items) => {
            for i in items {
                visit_exprs_mut(i, f);
            }
        }
        TExprKind::StructLit { fields, .. } => {
            for (_, fe) in fields {
                visit_exprs_mut(fe, f);
            }
        }
        TExprKind::EnumLit { args, .. } | TExprKind::New { args, .. } => {
            for a in args {
                visit_exprs_mut(a, f);
            }
        }
        TExprKind::Closure { env, .. } => {
            for e2 in env {
                visit_exprs_mut(e2, f);
            }
        }
        TExprKind::Block { block, tail } => {
            visit_block_exprs_mut(block, f);
            if let Some(t) = tail {
                visit_exprs_mut(t, f);
            }
        }
        TExprKind::IfExpr { cond, then, else_ } => {
            visit_exprs_mut(cond, f);
            visit_exprs_mut(then, f);
            visit_exprs_mut(else_, f);
        }
        TExprKind::MatchExpr { scrutinee, arms } => {
            visit_exprs_mut(scrutinee, f);
            for a in arms {
                if let Some(g) = &mut a.guard {
                    visit_exprs_mut(g, f);
                }
                visit_block_exprs_mut(&mut a.body, f);
                for p in [&mut a.pat] {
                    visit_pat_exprs_mut(p, f);
                }
            }
        }
        TExprKind::Try(inner) | TExprKind::Await(inner) | TExprKind::Typeof(inner) => {
            visit_exprs_mut(inner, f)
        }
        TExprKind::Cast { expr, .. } => visit_exprs_mut(expr, f),
        TExprKind::Range { start, end, .. } => {
            visit_exprs_mut(start, f);
            visit_exprs_mut(end, f);
        }
        TExprKind::InterpStr { parts } => {
            for p in parts {
                if let InterpPart::Expr(e2) = p {
                    visit_exprs_mut(e2, f);
                }
            }
        }
        _ => {}
    }
}

fn visit_block_exprs_mut(b: &mut TBlock, f: &mut impl FnMut(&mut TExpr)) {
    for s in &mut b.stmts {
        visit_stmt_exprs_mut(s, f);
    }
}

fn visit_stmt_exprs_mut(s: &mut TStmt, f: &mut impl FnMut(&mut TExpr)) {
    match &mut s.kind {
        TStmtKind::Let { init, .. } => {
            if let Some(i) = init {
                visit_exprs_mut(i, f);
            }
        }
        TStmtKind::Assign { target, value, .. } => {
            visit_exprs_mut(target, f);
            visit_exprs_mut(value, f);
        }
        TStmtKind::Expr(e) => visit_exprs_mut(e, f),
        TStmtKind::If { cond, then, else_ } => {
            visit_exprs_mut(cond, f);
            visit_block_exprs_mut(then, f);
            if let Some(el) = else_ {
                match el {
                    TElse::Block(b) => visit_block_exprs_mut(b, f),
                    TElse::If(st) => visit_stmt_exprs_mut(st, f),
                }
            }
        }
        TStmtKind::While { cond, body } => {
            visit_exprs_mut(cond, f);
            visit_block_exprs_mut(body, f);
        }
        TStmtKind::For { iter, body, .. } => {
            visit_exprs_mut(iter, f);
            visit_block_exprs_mut(body, f);
        }
        TStmtKind::Loop { body } => visit_block_exprs_mut(body, f),
        TStmtKind::Return(e) => {
            if let Some(x) = e {
                visit_exprs_mut(x, f);
            }
        }
        TStmtKind::Match {
            scrutinee, arms, ..
        } => {
            visit_exprs_mut(scrutinee, f);
            for a in arms {
                if let Some(g) = &mut a.guard {
                    visit_exprs_mut(g, f);
                }
                visit_block_exprs_mut(&mut a.body, f);
                visit_pat_exprs_mut(&mut a.pat, f);
            }
        }
        TStmtKind::Block(b) => visit_block_exprs_mut(b, f),
        TStmtKind::Defer(e) => visit_exprs_mut(e, f),
        _ => {}
    }
}

fn visit_pat_exprs_mut(p: &mut TPat, f: &mut impl FnMut(&mut TExpr)) {
    match p {
        TPat::Tuple(ps) => ps.iter_mut().for_each(|x| visit_pat_exprs_mut(x, f)),
        TPat::Struct { fields, .. } => fields
            .iter_mut()
            .for_each(|(_, x)| visit_pat_exprs_mut(x, f)),
        TPat::Enum { fields, .. } => fields.iter_mut().for_each(|x| visit_pat_exprs_mut(x, f)),
        TPat::Or(ps) => ps.iter_mut().for_each(|x| visit_pat_exprs_mut(x, f)),
        TPat::Range(lo, hi) => {
            for e in lo.iter_mut().chain(hi.iter_mut()) {
                visit_exprs_mut(e, f);
            }
        }
        _ => {}
    }
}

/// Monomorphize generic functions: for every call to a function whose
/// signature has type parameters, infer the concrete type arguments and
/// emit a specialized copy of the function body. Both backends consume the
/// resulting `TProgram`, so they get monomorphized code for free.
pub fn monomorphize(prog: &mut TProgram) {
    // Snapshot of all function bodies for cloning callee definitions.
    let mut snapshot: Vec<TFunc> = Vec::new();
    let mut sig_to_snap: HashMap<usize, usize> = HashMap::new();
    for m in &prog.modules {
        for it in &m.items {
            if let TItem::Func(f) = it {
                if f.sig_index != usize::MAX {
                    sig_to_snap.insert(f.sig_index, snapshot.len());
                }
                snapshot.push(f.clone());
            }
        }
    }
    let syn_base = snapshot.len();
    for f in &prog.synthetic_funcs {
        if f.sig_index != usize::MAX {
            sig_to_snap.insert(f.sig_index, snapshot.len());
        }
        snapshot.push(f.clone());
    }
    let _ = syn_base;

    // Worklist of function locations to scan for generic calls.
    let mut queue: Vec<FuncLoc> = Vec::new();
    for (mi, m) in prog.modules.iter().enumerate() {
        for (ii, it) in m.items.iter().enumerate() {
            if matches!(it, TItem::Func(_)) {
                queue.push(FuncLoc::Mod(mi, ii));
            }
        }
    }
    for i in 0..prog.synthetic_funcs.len() {
        queue.push(FuncLoc::Syn(i));
    }

    // (generic sig index, concrete type args rendered) -> new sig index
    let mut instances: HashMap<(usize, String), usize> = HashMap::new();
    let mut qi = 0;
    let mut guard = 0usize;
    while qi < queue.len() {
        guard += 1;
        if guard > 100_000 {
            break; // pathological recursion guard
        }
        let loc = queue[qi];
        qi += 1;
        let caller_file = match loc {
            FuncLoc::Mod(mi, _) => prog.modules[mi].file_idx,
            FuncLoc::Syn(i) => prog
                .synthetic_funcs
                .get(i)
                .map(|f| prog.modules[f.module].file_idx)
                .unwrap_or(0),
        };
        // Skip functions that are themselves still generic — their bodies
        // are unreachable after instantiation anyway.
        let is_generic = prog_func_at(prog, loc)
            .map(|f| !f.type_params.is_empty())
            .unwrap_or(true);
        if is_generic {
            continue;
        }
        // Take the function out so we can push new synthetic funcs while
        // walking its body; it is put back at the end of the iteration.
        let mut tf = match loc {
            FuncLoc::Mod(mi, ii) => match &mut prog.modules[mi].items[ii] {
                TItem::Func(f) => std::mem::replace(f, dummy_tfunc()),
                _ => continue,
            },
            FuncLoc::Syn(i) => std::mem::replace(&mut prog.synthetic_funcs[i], dummy_tfunc()),
        };
        // Walk all exprs in the body, resolving generic calls to concrete
        // monomorphized instances.
        for st in &mut tf.body.stmts {
            visit_stmt_exprs_mut(st, &mut |e| {
                let (sig_idx, arg_tys, recv_ty) = match &e.kind {
                    TExprKind::Call { args, func_sig, .. } => (
                        *func_sig,
                        args.iter().map(|a| a.ty.clone()).collect::<Vec<_>>(),
                        None,
                    ),
                    TExprKind::MethodCall {
                        recv,
                        args,
                        func_sig,
                        ..
                    } => (
                        *func_sig,
                        args.iter().map(|a| a.ty.clone()).collect::<Vec<_>>(),
                        Some(recv.ty.clone()),
                    ),
                    _ => return,
                };
                if sig_idx == usize::MAX {
                    return;
                }
                let Some(sig) = prog.registry.funcs.get(sig_idx).cloned() else {
                    return;
                };
                if sig.type_params.is_empty() {
                    return;
                }
                if std::env::var("ZDEBUG_MONO").is_ok() {
                    eprintln!(
                        "[mono] call to generic sig {} '{}' args={:?}",
                        sig_idx,
                        sig.name,
                        arg_tys
                            .iter()
                            .map(|t| t.display(&prog.registry))
                            .collect::<Vec<_>>()
                    );
                }
                // Infer type arguments.
                let mut map: HashMap<String, Type> = HashMap::new();
                if let Some(rt) = &recv_ty {
                    if let Some(pt) = sig.params.first() {
                        unify_param(&pt.1, rt, &mut map, &prog.registry);
                    }
                    for (p, a) in sig.params.iter().skip(1).zip(arg_tys.iter()) {
                        unify_param(&p.1, a, &mut map, &prog.registry);
                    }
                } else {
                    for (p, a) in sig.params.iter().zip(arg_tys.iter()) {
                        unify_param(&p.1, a, &mut map, &prog.registry);
                    }
                }
                let tys: Vec<Type> = sig
                    .type_params
                    .iter()
                    .map(|n| map.get(n).cloned().unwrap_or(Type::Dyn))
                    .collect();
                // Skip if any type argument is still generic/dynamic-erased.
                if tys.iter().any(|t| ty_has_param(t)) {
                    return;
                }
                let tys_key = tys
                    .iter()
                    .map(|t| t.display(&prog.registry))
                    .collect::<Vec<_>>()
                    .join(",");
                let call_subst: HashMap<String, Type> = sig
                    .type_params
                    .iter()
                    .cloned()
                    .zip(tys.iter().cloned())
                    .collect();
                let key = (sig_idx, tys_key.clone());
                let new_si = match instances.get(&key) {
                    Some(&si) => si,
                    None => {
                        // Build the specialized signature + body.
                        let Some(snap_idx) = sig_to_snap.get(&sig_idx).copied() else {
                            return;
                        };
                        let base = snapshot[snap_idx].clone();
                        let subst: HashMap<String, Type> = sig
                            .type_params
                            .iter()
                            .cloned()
                            .zip(tys.iter().cloned())
                            .collect();
                        // Enforce `where` clause trait bounds on the
                        // concrete type arguments.
                        check_where_clause(
                            &sig,
                            &subst,
                            &prog.registry,
                            &mut prog.diags,
                            caller_file,
                            e.span,
                        );
                        let mangled = format!("{}<{}>", sig.name, tys_key);
                        let mut new_sig = sig.clone();
                        new_sig.name = mangled.clone();
                        new_sig.type_params = vec![];
                        new_sig.params = new_sig
                            .params
                            .iter()
                            .map(|(n, t)| (n.clone(), subst_ty(t, &subst)))
                            .collect();
                        new_sig.ret = subst_ty(&new_sig.ret, &subst);
                        // Rewrite aggregate specialization ids that still
                        // carry type parameters (`Pair<T>`) to the concrete
                        // specialization (`Pair<int>`).
                        for (_, t) in &mut new_sig.params {
                            *t = remap_agg_ty(t, &subst, &mut prog.registry);
                        }
                        new_sig.ret = remap_agg_ty(&new_sig.ret, &subst, &mut prog.registry);
                        let new_si = prog.registry.funcs.len();
                        prog.registry.funcs.push(new_sig);
                        let mut ntf = base;
                        ntf.name = mangled.clone();
                        ntf.full_name = format!("{}.{}", ntf.module, mangled);
                        ntf.type_params = vec![];
                        for p in &mut ntf.params {
                            p.ty = subst_ty(&p.ty, &subst);
                        }
                        ntf.ret = subst_ty(&ntf.ret, &subst);
                        ntf.sig_index = new_si;
                        subst_block_ty(&mut ntf.body, &subst);
                        // Resolve field accesses and deferred dynamic
                        // method calls that were emitted while the receiver
                        // had a generic parameter type.
                        for st in &mut ntf.body.stmts {
                            visit_stmt_exprs_mut(st, &mut |x| {
                                resolve_dyn_field(x, &prog.registry);
                                resolve_dyn_call(x, &prog.registry);
                            });
                        }
                        remap_agg_in_tfunc(&mut ntf, &subst, &mut prog.registry);
                        prog.synthetic_funcs.push(ntf);
                        if std::env::var("ZDEBUG_MONO").is_ok() {
                            eprintln!("[mono] instantiated {} as sig {}", mangled, new_si);
                        }
                        let new_loc = FuncLoc::Syn(prog.synthetic_funcs.len() - 1);
                        queue.push(new_loc);
                        instances.insert(key.clone(), new_si);
                        new_si
                    }
                };
                // Rewrite this call site to the specialized signature,
                // including the callee's `Global.func` sig index which the
                // backends use to resolve the function value.
                match &mut e.kind {
                    TExprKind::Call { func, func_sig, .. } => {
                        *func_sig = new_si;
                        if let TExprKind::Global { func: f, .. } = &mut func.kind {
                            *f = Some(new_si);
                        }
                    }
                    TExprKind::MethodCall { recv, func_sig, .. } => {
                        *func_sig = new_si;
                        recv.ty = remap_agg_ty(&recv.ty, &call_subst, &mut prog.registry);
                    }
                    _ => {}
                }
                // The call's own type may reference a parameterized
                // aggregate spec (e.g. `Pair<T>` as the return type).
                e.ty = remap_agg_ty(&e.ty, &call_subst, &mut prog.registry);
            });
        }
        // Put the function back.
        match loc {
            FuncLoc::Mod(mi, ii) => {
                if let TItem::Func(slot) = &mut prog.modules[mi].items[ii] {
                    *slot = tf;
                }
            }
            FuncLoc::Syn(i) => prog.synthetic_funcs[i] = tf,
        }
    }
}

/// Resolve a `Field` access that was emitted with `field == usize::MAX`
/// (deferred because the receiver had a generic parameter type) now that
/// substitution has made the receiver type concrete.
fn resolve_dyn_field(e: &mut TExpr, reg: &Registry) {
    let mut fix: Option<(usize, Type)> = None;
    if let TExprKind::Field { recv, field, name } = &e.kind {
        if *field == usize::MAX {
            if let Type::Struct(sid) = &recv.ty {
                let sfields = &reg.structs[*sid as usize].fields;
                if let Some((idx, (_, fty))) =
                    sfields.iter().enumerate().find(|(_, (n, _))| n == name)
                {
                    fix = Some((idx, fty.clone()));
                }
            }
        }
    }
    if let Some((idx, fty)) = fix {
        if let TExprKind::Field { field, .. } = &mut e.kind {
            *field = idx;
        }
        e.ty = fty;
    }
}

/// Rewrite a deferred `bm.dyn` builtin call into a static `MethodCall`
/// when the receiver's type became concrete after substitution. This is
/// how trait/impl methods dispatch inside monomorphized generics.
fn resolve_dyn_call(e: &mut TExpr, reg: &Registry) {
    let is_dyn = matches!(
        &e.kind,
        TExprKind::Call { func, .. }
            if matches!(&func.kind, TExprKind::Builtin(n) if n == "bm.dyn")
    );
    if !is_dyn {
        return;
    }
    let TExprKind::Call { args, .. } = &e.kind else {
        return;
    };
    if args.len() < 2 {
        return;
    }
    let recv = args[0].clone();
    let mname = match &args[1].kind {
        TExprKind::Lit(TLit::Str(s)) => s.clone(),
        _ => return,
    };
    let cargs = args[2..].to_vec();
    let rty = peel_ref(&recv.ty);
    let (id, is_struct) = match rty {
        Type::Struct(s) => (s, true),
        Type::Enum(s) => (s, false),
        _ => return,
    };
    let methods = if is_struct {
        &reg.structs[id as usize].methods
    } else {
        &reg.enums[id as usize].methods
    };
    let Some(&si) = methods
        .iter()
        .find(|&&si| reg.funcs.get(si).map(|s| s.name == mname).unwrap_or(false))
    else {
        return;
    };
    let ret = reg.funcs[si].ret.clone();
    if std::env::var("ZDEBUG_MONO").is_ok() {
        eprintln!(
            "[mono] dyn call '{}' on {} -> sig {}",
            mname,
            rty.display(reg),
            si
        );
    }
    e.kind = TExprKind::MethodCall {
        recv: Box::new(recv),
        method: mname,
        args: cargs,
        func_sig: si,
    };
    e.ty = ret;
}

fn dummy_tfunc() -> TFunc {
    TFunc {
        name: String::new(),
        full_name: String::new(),
        type_params: vec![],
        params: vec![],
        ret: Type::Void,
        body: TBlock {
            stmts: vec![],
            span: Span::default(),
        },
        module: 0,
        span: Span::default(),
        doc: None,
        is_method: false,
        sig_index: usize::MAX,
        slot_count: 0,
        n_captures: 0,
    }
}

// ===================== Ownership / borrow checking =====================

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum InitState {
    Uninit,
    Live,
    Moved,
}

#[derive(Clone, Debug, Default)]
struct BorrState {
    /// shared borrows: (block_depth, stmt_id); stmt_id == u64::MAX means
    /// promoted — lives until the enclosing block ends
    shared: Vec<(u32, u64)>,
    /// exclusive borrow
    excl: Option<(u32, u64)>,
}

impl BorrState {
    fn active(&self) -> bool {
        !self.shared.is_empty() || self.excl.is_some()
    }
}

struct OwnFn<'a> {
    prog: &'a TProgram,
    file_idx: usize,
    diags: &'a mut Diagnostics,
    /// slot -> (type, is_mut, name)
    slots: HashMap<u32, (Type, bool, String)>,
    init: HashMap<u32, InitState>,
    borr: HashMap<u32, BorrState>,
    /// current block depth / statement counter for borrow regions
    depth: u32,
    stmt_id: u64,
    /// slots borrowed during the current statement (for promotion)
    stmt_borrows: Vec<u32>,
}

fn own_err(diags: &mut Diagnostics, file: usize, span: Span, code: &str, msg: String) {
    diags.error(Diagnostic::error(file, span, code, msg));
}

/// Run ownership/borrow checking over every function in the program.
pub fn ownership_check(prog: &TProgram, diags: &mut Diagnostics) {
    for m in &prog.modules {
        for it in &m.items {
            if let TItem::Func(f) = it {
                own_func(prog, f, diags);
            }
        }
    }
    for f in &prog.synthetic_funcs {
        own_func(prog, f, diags);
    }
}

fn own_func(prog: &TProgram, f: &TFunc, diags: &mut Diagnostics) {
    let file_idx = prog.modules.get(f.module).map(|m| m.file_idx).unwrap_or(0);
    let mut oc = OwnFn {
        prog,
        file_idx,
        diags,
        slots: HashMap::new(),
        init: HashMap::new(),
        borr: HashMap::new(),
        depth: 0,
        stmt_id: 0,
        stmt_borrows: Vec::new(),
    };
    // params occupy slots 0..n in declaration order
    for (i, p) in f.params.iter().enumerate() {
        oc.slots
            .insert(i as u32, (p.ty.clone(), p.is_mut, p.name.clone()));
        oc.init.insert(i as u32, InitState::Live);
    }
    // collect all binding slots in the body
    collect_bindings(&f.body, &mut oc.slots, &mut oc.init);
    oc.block(&f.body);
}

fn collect_bindings(
    b: &TBlock,
    slots: &mut HashMap<u32, (Type, bool, String)>,
    init: &mut HashMap<u32, InitState>,
) {
    for s in &b.stmts {
        match &s.kind {
            TStmtKind::Let {
                name,
                ty,
                init: ie,
                is_mut,
                slot,
                ..
            } => {
                slots.insert(*slot, (ty.clone(), *is_mut, name.clone()));
                init.insert(
                    *slot,
                    if ie.is_some() {
                        InitState::Live
                    } else {
                        InitState::Uninit
                    },
                );
            }
            TStmtKind::For {
                var,
                var_ty,
                var_slot,
                ..
            } => {
                slots.insert(*var_slot, (var_ty.clone(), true, var.clone()));
                init.insert(*var_slot, InitState::Live);
            }
            TStmtKind::If { then, else_, .. } => {
                collect_bindings(then, slots, init);
                if let Some(el) = else_ {
                    match el {
                        TElse::Block(b2) => collect_bindings(b2, slots, init),
                        TElse::If(st) => collect_stmt_bindings(st, slots, init),
                    }
                }
            }
            TStmtKind::While { body, .. } | TStmtKind::Loop { body } => {
                collect_bindings(body, slots, init)
            }
            TStmtKind::Match { arms, .. } => {
                for a in arms {
                    collect_pat_binds(&a.pat, slots, init);
                    collect_bindings(&a.body, slots, init);
                }
            }
            TStmtKind::Block(b2) => collect_bindings(b2, slots, init),
            _ => {}
        }
        collect_stmt_exprs(s, slots, init);
    }
}

/// Scan a statement's expressions for nested blocks/matches that declare
/// bindings (block expressions, match expressions).
fn collect_stmt_exprs(
    s: &TStmt,
    slots: &mut HashMap<u32, (Type, bool, String)>,
    init: &mut HashMap<u32, InitState>,
) {
    match &s.kind {
        TStmtKind::Let { init: ie, .. } => {
            if let Some(i) = ie {
                collect_expr_bindings(i, slots, init);
            }
        }
        TStmtKind::Assign { target, value, .. } => {
            collect_expr_bindings(target, slots, init);
            collect_expr_bindings(value, slots, init);
        }
        TStmtKind::Expr(e) | TStmtKind::Defer(e) => collect_expr_bindings(e, slots, init),
        TStmtKind::If { cond, .. } | TStmtKind::While { cond, .. } => {
            collect_expr_bindings(cond, slots, init)
        }
        TStmtKind::For { iter, .. } => collect_expr_bindings(iter, slots, init),
        TStmtKind::Return(Some(e)) => collect_expr_bindings(e, slots, init),
        TStmtKind::Match {
            scrutinee, arms, ..
        } => {
            collect_expr_bindings(scrutinee, slots, init);
            for a in arms {
                if let Some(g) = &a.guard {
                    collect_expr_bindings(g, slots, init);
                }
            }
        }
        _ => {}
    }
}

fn collect_expr_bindings(
    e: &TExpr,
    slots: &mut HashMap<u32, (Type, bool, String)>,
    init: &mut HashMap<u32, InitState>,
) {
    match &e.kind {
        TExprKind::Block { block, tail } => {
            collect_bindings(block, slots, init);
            if let Some(t) = tail {
                collect_expr_bindings(t, slots, init);
            }
        }
        TExprKind::MatchExpr { scrutinee, arms } => {
            collect_expr_bindings(scrutinee, slots, init);
            for a in arms {
                if let Some(g) = &a.guard {
                    collect_expr_bindings(g, slots, init);
                }
                collect_bindings(&a.body, slots, init);
            }
        }
        TExprKind::IfExpr { cond, then, else_ } => {
            collect_expr_bindings(cond, slots, init);
            collect_expr_bindings(then, slots, init);
            collect_expr_bindings(else_, slots, init);
        }
        TExprKind::Unary { expr, .. }
        | TExprKind::Try(expr)
        | TExprKind::Await(expr)
        | TExprKind::Cast { expr, .. }
        | TExprKind::Typeof(expr) => collect_expr_bindings(expr, slots, init),
        TExprKind::Binary { lhs, rhs, .. } => {
            collect_expr_bindings(lhs, slots, init);
            collect_expr_bindings(rhs, slots, init);
        }
        TExprKind::Call { func, args, .. } => {
            collect_expr_bindings(func, slots, init);
            for a in args {
                collect_expr_bindings(a, slots, init);
            }
        }
        TExprKind::MethodCall { recv, args, .. } => {
            collect_expr_bindings(recv, slots, init);
            for a in args {
                collect_expr_bindings(a, slots, init);
            }
        }
        TExprKind::Field { recv, .. } => collect_expr_bindings(recv, slots, init),
        TExprKind::Index { recv, index } => {
            collect_expr_bindings(recv, slots, init);
            collect_expr_bindings(index, slots, init);
        }
        TExprKind::Slice {
            recv, start, end, ..
        } => {
            collect_expr_bindings(recv, slots, init);
            if let Some(s) = start {
                collect_expr_bindings(s, slots, init);
            }
            if let Some(en) = end {
                collect_expr_bindings(en, slots, init);
            }
        }
        TExprKind::ArrayLit(items) | TExprKind::TupleLit(items) => {
            for i in items {
                collect_expr_bindings(i, slots, init);
            }
        }
        TExprKind::StructLit { fields, .. } => {
            for (_, fe) in fields {
                collect_expr_bindings(fe, slots, init);
            }
        }
        TExprKind::EnumLit { args, .. } | TExprKind::New { args, .. } => {
            for a in args {
                collect_expr_bindings(a, slots, init);
            }
        }
        TExprKind::Closure { env, .. } => {
            for e2 in env {
                collect_expr_bindings(e2, slots, init);
            }
        }
        TExprKind::Range { start, end, .. } => {
            collect_expr_bindings(start, slots, init);
            collect_expr_bindings(end, slots, init);
        }
        TExprKind::InterpStr { parts } => {
            for p in parts {
                if let InterpPart::Expr(e2) = p {
                    collect_expr_bindings(e2, slots, init);
                }
            }
        }
        _ => {}
    }
}

fn collect_stmt_bindings(
    s: &TStmt,
    slots: &mut HashMap<u32, (Type, bool, String)>,
    init: &mut HashMap<u32, InitState>,
) {
    match &s.kind {
        TStmtKind::If { then, else_, .. } => {
            collect_bindings(then, slots, init);
            if let Some(el) = else_ {
                match el {
                    TElse::Block(b) => collect_bindings(b, slots, init),
                    TElse::If(st) => collect_stmt_bindings(st, slots, init),
                }
            }
        }
        TStmtKind::While { body, .. } | TStmtKind::Loop { body } => {
            collect_bindings(body, slots, init)
        }
        TStmtKind::Match { arms, .. } => {
            for a in arms {
                collect_pat_binds(&a.pat, slots, init);
                collect_bindings(&a.body, slots, init);
            }
        }
        TStmtKind::Block(b) => collect_bindings(b, slots, init),
        _ => {}
    }
    collect_stmt_exprs(s, slots, init);
}

fn collect_pat_binds(
    p: &TPat,
    slots: &mut HashMap<u32, (Type, bool, String)>,
    init: &mut HashMap<u32, InitState>,
) {
    match p {
        TPat::Bind { name, ty, slot } => {
            slots.insert(*slot, (ty.clone(), false, name.clone()));
            init.insert(*slot, InitState::Live);
        }
        TPat::Tuple(ps) => ps.iter().for_each(|x| collect_pat_binds(x, slots, init)),
        TPat::Struct { fields, .. } => fields
            .iter()
            .for_each(|(_, x)| collect_pat_binds(x, slots, init)),
        TPat::Enum { fields, .. } => fields
            .iter()
            .for_each(|x| collect_pat_binds(x, slots, init)),
        TPat::Or(ps) => ps.iter().for_each(|x| collect_pat_binds(x, slots, init)),
        _ => {}
    }
}

impl<'a> OwnFn<'a> {
    fn borr_active(&self, slot: u32) -> bool {
        self.borr.get(&slot).map(|b| b.active()).unwrap_or(false)
    }

    /// Read (borrow) a slot's value.
    fn read(&mut self, slot: u32, span: Span) {
        match self.init.get(&slot).copied().unwrap_or(InitState::Uninit) {
            InitState::Moved => own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0503",
                format!(
                    "use of moved value `{}`",
                    self.slots
                        .get(&slot)
                        .map(|s| s.2.clone())
                        .unwrap_or_default()
                ),
            ),
            InitState::Uninit => own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0504",
                format!(
                    "use of possibly-uninitialized variable `{}`",
                    self.slots
                        .get(&slot)
                        .map(|s| s.2.clone())
                        .unwrap_or_default()
                ),
            ),
            InitState::Live => {}
        }
    }

    /// Move (consume) a slot's value.
    fn consume(&mut self, slot: u32, span: Span) {
        let st = self.init.get(&slot).copied().unwrap_or(InitState::Uninit);
        match st {
            InitState::Moved => own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0503",
                format!(
                    "use of moved value `{}`",
                    self.slots
                        .get(&slot)
                        .map(|s| s.2.clone())
                        .unwrap_or_default()
                ),
            ),
            InitState::Uninit => own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0504",
                format!(
                    "use of possibly-uninitialized variable `{}`",
                    self.slots
                        .get(&slot)
                        .map(|s| s.2.clone())
                        .unwrap_or_default()
                ),
            ),
            InitState::Live => {
                let name = self
                    .slots
                    .get(&slot)
                    .map(|s| s.2.clone())
                    .unwrap_or_default();
                if self.borr_active(slot) {
                    own_err(
                        self.diags,
                        self.file_idx,
                        span,
                        "Z0505",
                        format!("cannot move out of `{}` because it is borrowed", name),
                    );
                    return;
                }
                // Zedora values are shared references at runtime (Rc/GC
                // style), so "moving" a value never invalidates the source —
                // there is no unique ownership to enforce. Uses are tracked
                // for definite-assignment and borrow conflicts only.
                let _ = name;
            }
        }
    }

    /// Record a shared borrow of `slot` (from `&x`).
    fn borrow_shared(&mut self, slot: u32, span: Span) {
        match self.init.get(&slot).copied().unwrap_or(InitState::Uninit) {
            InitState::Moved => own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0503",
                format!("cannot borrow moved value `{}`", slot),
            ),
            InitState::Uninit => own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0504",
                format!("cannot borrow possibly-uninitialized variable `{}`", slot),
            ),
            InitState::Live => {}
        }
        let b = self.borr.entry(slot).or_default();
        if b.excl.is_some() {
            own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0506",
                format!(
                    "cannot borrow `{}` as shared because it is mutably borrowed",
                    slot
                ),
            );
            return;
        }
        b.shared.push((self.depth, self.stmt_id));
        self.stmt_borrows.push(slot);
    }

    /// Check that `slot` may be assigned to (mutable, initialized-or-movable,
    /// not borrowed).
    fn check_assignable_slot(&mut self, slot: u32, span: Span) {
        let name = self
            .slots
            .get(&slot)
            .map(|s| s.2.clone())
            .unwrap_or_default();
        let is_mut = self.slots.get(&slot).map(|s| s.1).unwrap_or(false);
        let st = self.init.get(&slot).copied().unwrap_or(InitState::Uninit);
        if st == InitState::Moved {
            own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0507",
                format!("cannot assign to moved value `{}`", name),
            );
            return;
        }
        if self.borr_active(slot) {
            own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0508",
                format!("cannot assign to `{}` because it is borrowed", name),
            );
            return;
        }
        if st == InitState::Live && !is_mut {
            own_err(
                self.diags,
                self.file_idx,
                span,
                "Z0509",
                format!("cannot assign to immutable variable `{}`", name),
            );
        }
    }

    /// Process a block; returns early on diverging statements.
    fn block(&mut self, b: &TBlock) {
        self.depth += 1;
        let saved_stmt = self.stmt_id;
        for s in &b.stmts {
            self.stmt_id += 1;
            self.stmt_borrows.clear();
            let diverge = self.stmt(s);
            self.end_stmt();
            if diverge {
                break;
            }
        }
        // borrows created inside this block die with it
        self.depth -= 1;
        self.borr.retain(|_, bs| {
            bs.shared.retain(|&(d, _)| d < self.depth + 1);
            if let Some((d, _)) = bs.excl {
                if d >= self.depth + 1 {
                    bs.excl = None;
                }
            }
            bs.active()
        });
        self.stmt_id = saved_stmt;
    }

    /// End-of-statement borrow bookkeeping: temporary borrows (not promoted
    /// by a `let r = &x` binding) are released.
    fn end_stmt(&mut self) {
        // stmt_borrows were already consumed by promotion logic in stmt();
        // anything left with stmt_id == current and not promoted is dropped.
        let cur = self.stmt_id;
        self.borr.retain(|_, bs| {
            bs.shared.retain(|&(_, sid)| sid == u64::MAX || sid != cur);
            if let Some((_, sid)) = bs.excl {
                if sid == cur {
                    bs.excl = None;
                }
            }
            bs.active()
        });
    }

    /// Returns true if the statement diverges (return/break/continue).
    fn stmt(&mut self, s: &TStmt) -> bool {
        match &s.kind {
            TStmtKind::Let { ty, init, slot, .. } => {
                if let Some(i) = init {
                    self.expr_move(i);
                }
                // `let r = &x` promotes the borrow to the block's lifetime
                let promote = matches!(ty, Type::Ref(_)) && !self.stmt_borrows.is_empty();
                if promote {
                    for &sl in &self.stmt_borrows {
                        if let Some(b) = self.borr.get_mut(&sl) {
                            for e in b.shared.iter_mut() {
                                if e.1 == self.stmt_id {
                                    e.1 = u64::MAX;
                                }
                            }
                        }
                    }
                }
                let _ = slot;
                false
            }
            TStmtKind::Assign { target, op, value } => {
                self.expr_move(value);
                match &target.kind {
                    TExprKind::Var { slot, .. } => {
                        if op.is_some() {
                            self.read(*slot, target.span);
                        }
                        self.check_assignable_slot(*slot, target.span);
                        if self.init.get(slot) == Some(&InitState::Uninit) {
                            self.init.insert(*slot, InitState::Live);
                        } else if self.init.get(slot) == Some(&InitState::Moved) {
                            self.init.insert(*slot, InitState::Live);
                        }
                    }
                    _ => {
                        // field/index assign: evaluate place exprs, then check
                        // the root variable
                        self.expr_read(target);
                        if let Some(rs) = root_slot(target) {
                            self.check_assignable_slot(rs, target.span);
                        }
                    }
                }
                false
            }
            TStmtKind::Expr(e) => {
                self.expr_read(e);
                false
            }
            TStmtKind::If { cond, then, else_ } => {
                self.expr_read(cond);
                let saved = self.clone_state();
                self.block(then);
                let then_st = self.clone_state();
                self.restore_state(saved);
                match else_ {
                    Some(TElse::Block(b)) => {
                        self.block(b);
                    }
                    Some(TElse::If(st)) => {
                        // else-if is a statement; approximate with a block
                        let fake = TBlock {
                            stmts: vec![(**st).clone()],
                            span: st.span,
                        };
                        self.block(&fake);
                    }
                    None => {}
                }
                let else_st = self.clone_state();
                self.restore_state(then_st);
                self.join_state(&else_st);
                false
            }
            TStmtKind::While { cond, body } => {
                self.expr_read(cond);
                self.loop_body(body, false);
                false
            }
            TStmtKind::For {
                iter,
                body,
                var_slot,
                ..
            } => {
                self.expr_read(iter);
                self.init.insert(*var_slot, InitState::Live);
                // two passes: second catches move-then-use-next-iteration
                let entry = self.clone_state();
                self.loop_body(body, true);
                let e1 = self.clone_state();
                self.restore_state(entry);
                self.init.insert(*var_slot, InitState::Live);
                self.loop_body(body, true);
                let _ = e1;
                false
            }
            TStmtKind::Loop { body } => {
                self.loop_body(body, true);
                false
            }
            TStmtKind::Return(e) => {
                if let Some(x) = e {
                    self.expr_move(x);
                }
                true
            }
            TStmtKind::Break | TStmtKind::Continue => true,
            TStmtKind::Match {
                scrutinee, arms, ..
            } => {
                self.expr_read(scrutinee);
                let entry = self.clone_state();
                let mut exits: Vec<State> = Vec::new();
                let mut catchall = false;
                for arm in arms {
                    if matches!(arm.pat, TPat::Wildcard | TPat::Bind { .. }) {
                        catchall = true;
                    }
                    self.restore_state(entry.clone());
                    // pattern bindings become live slots
                    let mut binds = Vec::new();
                    collect_pat_bind_list(&arm.pat, &mut binds);
                    for (slot, ty, name) in binds {
                        self.slots.insert(slot, (ty, false, name));
                        self.init.insert(slot, InitState::Live);
                    }
                    if let Some(g) = &arm.guard {
                        self.expr_read(g);
                    }
                    self.block(&arm.body);
                    exits.push(self.clone_state());
                }
                // merge arm exits; include entry state when the match may
                // fall through (no catch-all pattern)
                if !catchall {
                    exits.push(entry.clone());
                }
                self.restore_state(entry);
                for st in &exits {
                    self.join_state(st);
                }
                false
            }
            TStmtKind::Block(b) => {
                self.block(b);
                false
            }
            TStmtKind::Defer(e) => {
                self.expr_read(e);
                false
            }
        }
    }

    /// Analyze a loop body with the entry state; afterwards merge so that
    /// anything moved inside the body is treated as moved after the loop.
    fn loop_body(&mut self, body: &TBlock, _may_repeat: bool) {
        let entry = self.clone_state();
        self.block(body);
        let exit = self.clone_state();
        // merge entry and exit: moved-inside => moved after; live stays live
        self.restore_state(entry);
        self.join_state(&exit);
    }

    fn clone_state(&self) -> State {
        State {
            init: self.init.clone(),
            borr: self.borr.clone(),
        }
    }
    fn restore_state(&mut self, st: State) {
        self.init = st.init;
        self.borr = st.borr;
    }
    fn join_state(&mut self, other: &State) {
        // pointwise join over union of slots
        let keys: std::collections::HashSet<u32> =
            self.init.keys().chain(other.init.keys()).copied().collect();
        for k in keys {
            let a = self.init.get(&k).copied().unwrap_or(InitState::Uninit);
            let b = other.init.get(&k).copied().unwrap_or(InitState::Uninit);
            let j = join_init(a, b);
            self.init.insert(k, j);
        }
        // borrows: keep the union (conservative)
        for (k, bs) in &other.borr {
            let e = self.borr.entry(*k).or_default();
            for s in &bs.shared {
                if !e.shared.contains(s) {
                    e.shared.push(*s);
                }
            }
            if bs.excl.is_some() {
                e.excl = bs.excl;
            }
        }
    }

    /// Expression in read (borrow) context.
    fn expr_read(&mut self, e: &TExpr) {
        self.expr_ctx(e, false);
    }
    /// Expression in move (consume) context.
    fn expr_move(&mut self, e: &TExpr) {
        self.expr_ctx(e, true);
    }

    fn expr_ctx(&mut self, e: &TExpr, mv: bool) {
        match &e.kind {
            TExprKind::Var { slot, .. } => {
                if mv {
                    self.consume(*slot, e.span);
                } else {
                    self.read(*slot, e.span);
                }
            }
            TExprKind::Unary { op, expr } => {
                if *op == UnOp::Ref {
                    if let TExprKind::Var { slot, .. } = &expr.kind {
                        self.borrow_shared(*slot, e.span);
                        return;
                    }
                }
                self.expr_ctx(expr, false);
            }
            TExprKind::Binary { op, lhs, rhs } => {
                // `=` inside an expression: rhs moves, lhs is a place
                if matches!(
                    op,
                    BinOp::Assign
                        | BinOp::AddAssign
                        | BinOp::SubAssign
                        | BinOp::MulAssign
                        | BinOp::DivAssign
                        | BinOp::ModAssign
                ) {
                    self.expr_ctx(rhs, true);
                    match &lhs.kind {
                        TExprKind::Var { slot, .. } => {
                            self.check_assignable_slot(*slot, lhs.span);
                        }
                        _ => self.expr_ctx(lhs, false),
                    }
                    return;
                }
                self.expr_ctx(lhs, false);
                self.expr_ctx(rhs, false);
            }
            TExprKind::Call {
                func,
                args,
                func_sig,
            } => {
                self.expr_ctx(func, false);
                // builtin / unknown signature: all args are borrows
                let param_tys: Option<Vec<Type>> = if *func_sig == usize::MAX {
                    None
                } else {
                    self.prog
                        .registry
                        .funcs
                        .get(*func_sig)
                        .map(|s| s.params.iter().map(|p| p.1.clone()).collect())
                };
                for (i, a) in args.iter().enumerate() {
                    let arg_mv = match &param_tys {
                        Some(pts) => pts
                            .get(i)
                            .map(|pt| !matches!(pt, Type::Ref(_)) && a.ty.is_move())
                            .unwrap_or(false),
                        None => false,
                    };
                    self.expr_ctx(a, arg_mv || (mv && a.ty.is_move() && param_tys.is_none()));
                }
            }
            TExprKind::MethodCall {
                recv,
                args,
                func_sig,
                ..
            } => {
                self.expr_ctx(recv, false); // self is always borrowed
                let param_tys: Option<Vec<Type>> = if *func_sig == usize::MAX {
                    None
                } else {
                    self.prog
                        .registry
                        .funcs
                        .get(*func_sig)
                        .map(|s| s.params.iter().skip(1).map(|p| p.1.clone()).collect())
                };
                for (i, a) in args.iter().enumerate() {
                    let arg_mv = match &param_tys {
                        Some(pts) => pts
                            .get(i)
                            .map(|pt| !matches!(pt, Type::Ref(_)) && a.ty.is_move())
                            .unwrap_or(false),
                        None => false,
                    };
                    self.expr_ctx(a, arg_mv);
                }
            }
            TExprKind::Field { recv, .. } => self.expr_ctx(recv, false),
            TExprKind::Index { recv, index } => {
                self.expr_ctx(recv, false);
                self.expr_ctx(index, false);
            }
            TExprKind::Slice {
                recv, start, end, ..
            } => {
                self.expr_ctx(recv, false);
                if let Some(s) = start {
                    self.expr_ctx(s, false);
                }
                if let Some(en) = end {
                    self.expr_ctx(en, false);
                }
            }
            TExprKind::ArrayLit(items) | TExprKind::TupleLit(items) => {
                for i in items {
                    self.expr_ctx(i, true);
                }
            }
            TExprKind::StructLit { fields, .. } => {
                for (_, fe) in fields {
                    self.expr_ctx(fe, true);
                }
            }
            TExprKind::EnumLit { args, .. } | TExprKind::New { args, .. } => {
                for a in args {
                    self.expr_ctx(a, true);
                }
            }
            TExprKind::Closure { env, .. } => {
                for e2 in env {
                    self.expr_ctx(e2, false); // captures are shared
                }
            }
            TExprKind::Block { block, tail } => {
                let saved = self.clone_state();
                self.block(block);
                let _ = saved;
                if let Some(t) = tail {
                    self.expr_ctx(t, mv);
                }
            }
            TExprKind::IfExpr { cond, then, else_ } => {
                self.expr_ctx(cond, false);
                let saved = self.clone_state();
                self.expr_ctx(then, mv);
                let then_st = self.clone_state();
                self.restore_state(saved);
                self.expr_ctx(else_, mv);
                let else_st = self.clone_state();
                self.restore_state(then_st);
                self.join_state(&else_st);
            }
            TExprKind::MatchExpr { scrutinee, arms } => {
                self.expr_ctx(scrutinee, false);
                let entry = self.clone_state();
                let mut exits = Vec::new();
                let mut catchall = false;
                for arm in arms {
                    if matches!(arm.pat, TPat::Wildcard | TPat::Bind { .. }) {
                        catchall = true;
                    }
                    self.restore_state(entry.clone());
                    let mut binds = Vec::new();
                    collect_pat_bind_list(&arm.pat, &mut binds);
                    for (slot, ty, name) in binds {
                        self.slots.insert(slot, (ty, false, name));
                        self.init.insert(slot, InitState::Live);
                    }
                    if let Some(g) = &arm.guard {
                        self.expr_ctx(g, false);
                    }
                    self.block(&arm.body);
                    exits.push(self.clone_state());
                }
                if !catchall {
                    exits.push(entry.clone());
                }
                self.restore_state(entry);
                for st in &exits {
                    self.join_state(st);
                }
            }
            TExprKind::Try(inner) | TExprKind::Await(inner) => self.expr_ctx(inner, true),
            TExprKind::Cast { expr, .. } | TExprKind::Typeof(expr) => self.expr_ctx(expr, false),
            TExprKind::Range { start, end, .. } => {
                self.expr_ctx(start, false);
                self.expr_ctx(end, false);
            }
            TExprKind::InterpStr { parts } => {
                for p in parts {
                    if let InterpPart::Expr(e2) = p {
                        self.expr_ctx(e2, false);
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone)]
struct State {
    init: HashMap<u32, InitState>,
    borr: HashMap<u32, BorrState>,
}

fn join_init(a: InitState, b: InitState) -> InitState {
    use InitState::*;
    match (a, b) {
        (x, y) if x == y => x,
        (Moved, _) | (_, Moved) => Moved,
        (Uninit, _) | (_, Uninit) => Uninit,
        _ => Live,
    }
}

/// Find the root variable slot of an assignable place expression.
fn root_slot(e: &TExpr) -> Option<u32> {
    match &e.kind {
        TExprKind::Var { slot, .. } => Some(*slot),
        TExprKind::Field { recv, .. } => root_slot(recv),
        TExprKind::Index { recv, .. } => root_slot(recv),
        TExprKind::Slice { recv, .. } => root_slot(recv),
        _ => None,
    }
}

fn collect_pat_bind_list(p: &TPat, out: &mut Vec<(u32, Type, String)>) {
    match p {
        TPat::Bind { name, ty, slot } => out.push((*slot, ty.clone(), name.clone())),
        TPat::Tuple(ps) => ps.iter().for_each(|x| collect_pat_bind_list(x, out)),
        TPat::Struct { fields, .. } => fields
            .iter()
            .for_each(|(_, x)| collect_pat_bind_list(x, out)),
        TPat::Enum { fields, .. } => fields.iter().for_each(|x| collect_pat_bind_list(x, out)),
        TPat::Or(ps) => ps.iter().for_each(|x| collect_pat_bind_list(x, out)),
        _ => {}
    }
}

// ===================== Lint pass =====================

/// Lint warnings: unused variables and unnecessary `mut`.
pub fn lint_program(prog: &TProgram, diags: &mut Diagnostics) {
    for m in &prog.modules {
        for it in &m.items {
            if let TItem::Func(f) = it {
                lint_func(prog, f, diags);
            }
        }
    }
    for f in &prog.synthetic_funcs {
        lint_func(prog, f, diags);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum BindKind {
    Param,
    Local,
    ForVar,
    Pat,
}

fn lint_func(prog: &TProgram, f: &TFunc, diags: &mut Diagnostics) {
    let file_idx = prog.modules.get(f.module).map(|m| m.file_idx).unwrap_or(0);
    // defs: slot -> (name, span, is_mut, kind)
    let mut defs: HashMap<u32, (String, Span, bool, BindKind)> = HashMap::new();
    let mut reads: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut writes: std::collections::HashSet<u32> = std::collections::HashSet::new();

    for (i, p) in f.params.iter().enumerate() {
        defs.insert(
            i as u32,
            (p.name.clone(), p.span, p.is_mut, BindKind::Param),
        );
    }
    lint_block(&f.body, f.body.span, &mut defs, &mut reads, &mut writes);

    for (slot, (name, span, is_mut, kind)) in &defs {
        if name == "_" || name.starts_with("__") {
            continue;
        }
        if !reads.contains(slot) {
            diags.error(Diagnostic::warning(
                file_idx,
                *span,
                "Z0501",
                format!("unused variable `{}`", name),
            ));
        }
        if *is_mut && *kind == BindKind::Local && !writes.contains(slot) {
            diags.error(Diagnostic::warning(
                file_idx,
                *span,
                "Z0502",
                format!("variable `{}` does not need to be mutable", name),
            ));
        }
    }
}

fn lint_block(
    b: &TBlock,
    span: Span,
    defs: &mut HashMap<u32, (String, Span, bool, BindKind)>,
    reads: &mut std::collections::HashSet<u32>,
    writes: &mut std::collections::HashSet<u32>,
) {
    for s in &b.stmts {
        lint_stmt(s, span, defs, reads, writes);
    }
}

fn lint_stmt(
    s: &TStmt,
    span: Span,
    defs: &mut HashMap<u32, (String, Span, bool, BindKind)>,
    reads: &mut std::collections::HashSet<u32>,
    writes: &mut std::collections::HashSet<u32>,
) {
    match &s.kind {
        TStmtKind::Let {
            name,
            is_mut,
            init,
            slot,
            ..
        } => {
            defs.insert(*slot, (name.clone(), s.span, *is_mut, BindKind::Local));
            if let Some(i) = init {
                lint_expr(i, defs, reads, writes);
            }
        }
        TStmtKind::Assign { target, op, value } => {
            lint_expr(value, defs, reads, writes);
            // plain `x = v`: the target var is written, not read
            if op.is_none() {
                if let TExprKind::Var { slot, .. } = &target.kind {
                    writes.insert(*slot);
                } else {
                    lint_expr(target, defs, reads, writes);
                    if let Some(rs) = root_slot(target) {
                        writes.insert(rs);
                    }
                }
            } else {
                lint_expr(target, defs, reads, writes);
                if let Some(rs) = root_slot(target) {
                    reads.insert(rs);
                    writes.insert(rs);
                }
            }
        }
        TStmtKind::Expr(e) => lint_expr(e, defs, reads, writes),
        TStmtKind::If { cond, then, else_ } => {
            lint_expr(cond, defs, reads, writes);
            lint_block(then, span, defs, reads, writes);
            if let Some(el) = else_ {
                match el {
                    TElse::Block(b) => lint_block(b, span, defs, reads, writes),
                    TElse::If(st) => lint_stmt(st, span, defs, reads, writes),
                }
            }
        }
        TStmtKind::While { cond, body } => {
            lint_expr(cond, defs, reads, writes);
            lint_block(body, span, defs, reads, writes);
        }
        TStmtKind::For {
            var,
            var_slot,
            iter,
            body,
            var_ty,
            ..
        } => {
            defs.insert(*var_slot, (var.clone(), s.span, true, BindKind::ForVar));
            let _ = var_ty;
            lint_expr(iter, defs, reads, writes);
            lint_block(body, span, defs, reads, writes);
        }
        TStmtKind::Loop { body } => lint_block(body, span, defs, reads, writes),
        TStmtKind::Return(e) => {
            if let Some(x) = e {
                lint_expr(x, defs, reads, writes);
            }
        }
        TStmtKind::Match {
            scrutinee, arms, ..
        } => {
            lint_expr(scrutinee, defs, reads, writes);
            for a in arms {
                lint_pat(&a.pat, s.span, defs);
                if let Some(g) = &a.guard {
                    lint_expr(g, defs, reads, writes);
                }
                lint_block(&a.body, span, defs, reads, writes);
            }
        }
        TStmtKind::Block(b) => lint_block(b, span, defs, reads, writes),
        TStmtKind::Defer(e) => lint_expr(e, defs, reads, writes),
        _ => {}
    }
}

fn lint_pat(p: &TPat, span: Span, defs: &mut HashMap<u32, (String, Span, bool, BindKind)>) {
    match p {
        TPat::Bind { name, ty: _, slot } => {
            defs.insert(*slot, (name.clone(), span, false, BindKind::Pat));
        }
        TPat::Tuple(ps) => ps.iter().for_each(|x| lint_pat(x, span, defs)),
        TPat::Struct { fields, .. } => fields.iter().for_each(|(_, x)| lint_pat(x, span, defs)),
        TPat::Enum { fields, .. } => fields.iter().for_each(|x| lint_pat(x, span, defs)),
        TPat::Or(ps) => ps.iter().for_each(|x| lint_pat(x, span, defs)),
        TPat::Range(lo, hi) => {
            let _ = (lo, hi);
        }
        _ => {}
    }
}

fn lint_expr(
    e: &TExpr,
    defs: &mut HashMap<u32, (String, Span, bool, BindKind)>,
    reads: &mut std::collections::HashSet<u32>,
    writes: &mut std::collections::HashSet<u32>,
) {
    // pre-order: record var reads, then recurse
    if let TExprKind::Var { slot, .. } = &e.kind {
        reads.insert(*slot);
    }
    match &e.kind {
        TExprKind::Unary { expr, .. } => lint_expr(expr, defs, reads, writes),
        TExprKind::Binary { lhs, rhs, .. } => {
            lint_expr(lhs, defs, reads, writes);
            lint_expr(rhs, defs, reads, writes);
        }
        TExprKind::Call { func, args, .. } => {
            lint_expr(func, defs, reads, writes);
            for a in args {
                lint_expr(a, defs, reads, writes);
            }
        }
        TExprKind::MethodCall { recv, args, .. } => {
            lint_expr(recv, defs, reads, writes);
            for a in args {
                lint_expr(a, defs, reads, writes);
            }
        }
        TExprKind::Field { recv, .. } => lint_expr(recv, defs, reads, writes),
        TExprKind::Index { recv, index } => {
            lint_expr(recv, defs, reads, writes);
            lint_expr(index, defs, reads, writes);
        }
        TExprKind::Slice {
            recv, start, end, ..
        } => {
            lint_expr(recv, defs, reads, writes);
            if let Some(s) = start {
                lint_expr(s, defs, reads, writes);
            }
            if let Some(en) = end {
                lint_expr(en, defs, reads, writes);
            }
        }
        TExprKind::ArrayLit(items) | TExprKind::TupleLit(items) => {
            for i in items {
                lint_expr(i, defs, reads, writes);
            }
        }
        TExprKind::StructLit { fields, .. } => {
            for (_, fe) in fields {
                lint_expr(fe, defs, reads, writes);
            }
        }
        TExprKind::EnumLit { args, .. } | TExprKind::New { args, .. } => {
            for a in args {
                lint_expr(a, defs, reads, writes);
            }
        }
        TExprKind::Closure { env, .. } => {
            for e2 in env {
                lint_expr(e2, defs, reads, writes);
            }
        }
        TExprKind::Block { block, tail } => {
            lint_block(block, e.span, defs, reads, writes);
            if let Some(t) = tail {
                lint_expr(t, defs, reads, writes);
            }
        }
        TExprKind::IfExpr { cond, then, else_ } => {
            lint_expr(cond, defs, reads, writes);
            lint_expr(then, defs, reads, writes);
            lint_expr(else_, defs, reads, writes);
        }
        TExprKind::MatchExpr { scrutinee, arms } => {
            lint_expr(scrutinee, defs, reads, writes);
            for a in arms {
                lint_pat(&a.pat, e.span, defs);
                if let Some(g) = &a.guard {
                    lint_expr(g, defs, reads, writes);
                }
                lint_block(&a.body, e.span, defs, reads, writes);
            }
        }
        TExprKind::Try(inner) | TExprKind::Await(inner) | TExprKind::Typeof(inner) => {
            lint_expr(inner, defs, reads, writes)
        }
        TExprKind::Cast { expr, .. } => lint_expr(expr, defs, reads, writes),
        TExprKind::Range { start, end, .. } => {
            lint_expr(start, defs, reads, writes);
            lint_expr(end, defs, reads, writes);
        }
        TExprKind::InterpStr { parts } => {
            for p in parts {
                if let InterpPart::Expr(e2) = p {
                    lint_expr(e2, defs, reads, writes);
                }
            }
        }
        _ => {}
    }
}
