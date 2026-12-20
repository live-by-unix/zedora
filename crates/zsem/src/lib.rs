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
}

#[derive(Clone, Debug)]
pub struct EnumInfo {
    pub name: String,
    pub type_params: Vec<String>,
    pub variants: Vec<VariantInfo>,
    pub module: usize,
    pub doc: Option<String>,
    pub methods: Vec<usize>,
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
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            search_dirs: Vec::new(),
            stdlib: PathBuf::from("std"),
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
    Ok(TProgram {
        modules: cx.modules,
        registry: cx.registry,
        entry: 0,
        synthetic_funcs: syn_tfuncs,
        diags: cx.diags,
        map: cx.map,
    })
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
        // Second pass: build function signatures.
        for mi in 0..self.raw.len() {
            self.register_funcs(mi);
        }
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
                        // user generic struct/enum
                        if let Some(&sid) = self.registry.struct_by_name.get(name) {
                            Type::Struct(sid)
                        } else if let Some(&eid) = self.registry.enum_by_name.get(name) {
                            Type::Enum(eid)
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
                    // fill in fields now that types can resolve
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
                sig_idx
                    .and_then(|si| c.cx.registry.funcs[si].self_type)
                    .map(|id| {
                        if c.cx.registry.enums.get(id as usize).is_some() {
                            Type::Enum(id)
                        } else {
                            Type::Struct(id)
                        }
                    })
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
        // match by name + param count among funcs of this module
        self.registry.funcs.iter().position(|s| {
            s.module == mi
                && s.name == f.name
                && s.params.len() == f.params.len()
                && (self_ty.is_none() || s.is_method)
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
        self.cx.resolve_type_ref(tr, &[], self.module)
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
            Pattern::Struct { name, fields } => {
                // resolve struct by name
                let id = self.cx.registry.struct_by_name.get(name).copied();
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
                let eid = self.cx.registry.enum_by_name.get(name).copied();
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
                    UnOp::Deref | UnOp::Ref => inner.ty.clone(),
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
                let rty = r.ty.clone();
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
                let ty = match &r.ty {
                    Type::Array(t) => (**t).clone(),
                    Type::Str => Type::Char,
                    Type::Tuple(ts) => ts.first().cloned().unwrap_or(Type::Dyn),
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
                let ty = match &r.ty {
                    Type::Str => Type::Str,
                    Type::Array(t) => Type::Array(t.clone()),
                    Type::Tuple(ts) => Type::Tuple(ts.clone()),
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
                type_args: _,
                fields,
            } => {
                let id = self.cx.registry.struct_by_name.get(name).copied();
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
                variant,
                args,
            } => {
                let eid = self.cx.registry.enum_by_name.get(name).copied();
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
                self.err(span, "Z0424", "async/await is not yet implemented");
                self.expr(inner)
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
            for (i, (p, a)) in sig.params.iter().zip(tes.iter()).enumerate() {
                self.check_assignable(
                    &p.1,
                    &a.ty,
                    a.span,
                    &format!("argument {} type mismatch", i + 1),
                );
            }
        }
        let ret_ty = sig_idx
            .map(|si| self.cx.registry.funcs[si].ret.clone())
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
        // find method on receiver type
        let sig_idx = match &r.ty {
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
                for (i, (p, a)) in sig.params.iter().skip(1).zip(tes.iter()).enumerate() {
                    self.check_assignable(
                        &p.1,
                        &a.ty,
                        a.span,
                        &format!("argument {} type mismatch", i + 1),
                    );
                }
                TExpr {
                    kind: TExprKind::MethodCall {
                        recv: Box::new(r),
                        method: method.to_string(),
                        args: tes,
                        func_sig: si,
                    },
                    ty: sig.ret,
                    span,
                }
            }
            None => {
                // Builtin methods on primitive/container types.
                if let Some(ret_ty) = builtin_method_ret(&r.ty, method, tes.len()) {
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
        let methods = if is_struct {
            self.cx.registry.structs.get(id).map(|s| s.methods.clone())
        } else {
            self.cx.registry.enums.get(id).map(|e| e.methods.clone())
        };
        methods.and_then(|ms| {
            ms.into_iter().find(|&mi| {
                self.cx
                    .registry
                    .funcs
                    .get(mi)
                    .map(|s| s.name == name)
                    .unwrap_or(false)
            })
        })
    }

    fn find_prelude_method(&self, _kind: &str, _name: &str) -> Option<usize> {
        // std methods resolved at runtime via builtin dispatch — return None for now
        None
    }

    // ----- type helpers -----

    fn unify(&mut self, a: &Type, b: &Type, span: Span, ctx: &str) {
        self.check_assignable(a, b, span, ctx);
    }

    fn check_assignable(&mut self, expected: &Type, actual: &Type, span: Span, ctx: &str) {
        if type_compatible(expected, actual) {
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
        | "assert" | "assert_eq" | "len" | "type_name" => Some(name.to_string()),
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
