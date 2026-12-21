//! zgen — LLVM IR backend for Zedora.
//!
//! Emits LLVM IR text which is assembled and linked by `clang` together with
//! the C runtime (`runtime/zrt.c`). Every Zedora value is the 16-byte
//! `ZVal { i32 tag, i32 pad, i64 payload }`, passed and returned by value.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use zast::{BinOp, UnOp};
use zsem::*;

/// LLVM literal struct type matching C `ZVal`.
/// LLVM-side ZVal: packed as {i64 tag|pad, i64 payload} so that LLVM's
/// struct expansion matches the C ABI (two eightbytes -> rdi:rsi / rax:rdx).
const ZVAL: &str = "{ i64, i64 }";

mod tag {
    pub const VOID: i32 = 0;
    pub const BOOL: i32 = 1;
    pub const CHAR: i32 = 2;
    pub const INT: i32 = 3;
    pub const I8: i32 = 4;
    pub const I16: i32 = 5;
    pub const I32: i32 = 6;
    pub const I64: i32 = 7;
    pub const I128: i32 = 8;
    pub const U8: i32 = 9;
    pub const U16: i32 = 10;
    pub const U32: i32 = 11;
    pub const U64: i32 = 12;
    pub const U128: i32 = 13;
    pub const FLOAT: i32 = 14;
    pub const DOUBLE: i32 = 15;
    pub const STR: i32 = 16;
    pub const ARRAY: i32 = 17;
    pub const STRUCT: i32 = 18;
    pub const ENUM: i32 = 19;
    pub const TUPLE: i32 = 20;
    pub const FUNC: i32 = 21;
    pub const NULL: i32 = 22;
    pub const RANGE: i32 = 23;
}

fn ty_tag(ty: &Type) -> i32 {
    match ty {
        Type::Bool => tag::BOOL,
        Type::Char => tag::CHAR,
        Type::Str => tag::STR,
        Type::Float => tag::FLOAT,
        Type::Double => tag::DOUBLE,
        Type::Void => tag::VOID,
        t if matches!(
            t,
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
        ) =>
        {
            int_tag(t)
        }
        _ => tag::VOID,
    }
}

fn int_tag(ty: &Type) -> i32 {
    match ty {
        Type::I8 => tag::I8,
        Type::I16 => tag::I16,
        Type::I32 => tag::I32,
        Type::I64 => tag::I64,
        Type::I128 => tag::I128,
        Type::U8 => tag::U8,
        Type::U16 => tag::U16,
        Type::U32 => tag::U32,
        Type::U64 => tag::U64,
        Type::U128 => tag::U128,
        _ => tag::INT,
    }
}

/// Compile a typed program to LLVM IR source text.
pub fn compile_ir(prog: &TProgram) -> String {
    let mut g = Gen::new(prog);
    g.run();
    g.finish()
}

struct FuncRef<'a> {
    tf: &'a TFunc,
    /// LLVM function name
    name: String,
    /// index into synthetic_funcs (None for module functions)
    synth: Option<usize>,
}

struct Gen<'a> {
    prog: &'a TProgram,
    funcs: Vec<FuncRef<'a>>,
    /// number of module (non-synthetic) funcs; synthetic funcs start here
    module_func_count: usize,
    /// sig_index -> funcs index (for direct calls)
    sig_to_fn: HashMap<usize, usize>,
    tramp_needed: HashSet<usize>,
    globals: String,
    out: String,
    n: u32,
    lbl: u32,
    strn: u32,
    /// module consts to initialize in @__zconst_init
    consts: Vec<(usize, String, TExpr)>, // (module_idx, name, expr)
    const_globals: HashMap<(usize, String), String>,
    defer_stack: Vec<Vec<TExpr>>,
    break_lbl: Vec<Option<String>>,
    cont_lbl: Vec<Option<String>>,
    /// true when the current LLVM block already ended with a terminator
    term: bool,
    /// SSA value of the most recent expression statement — functions
    /// implicitly return it (matches the interpreter's last_ret semantics)
    last_expr: Option<String>,
}

impl<'a> Gen<'a> {
    fn new(prog: &'a TProgram) -> Self {
        let mut funcs = Vec::new();
        for m in &prog.modules {
            for it in &m.items {
                if let TItem::Func(tf) = it {
                    funcs.push(FuncRef {
                        tf,
                        name: llvm_name(&tf.full_name, tf.module, &tf.name),
                        synth: None,
                    });
                }
            }
        }
        let module_func_count = funcs.len();
        for (i, tf) in prog.synthetic_funcs.iter().enumerate() {
            funcs.push(FuncRef {
                tf,
                name: format!("__closure_{}", i),
                synth: Some(i),
            });
        }
        let mut sig_to_fn = HashMap::new();
        for (i, f) in funcs.iter().enumerate() {
            if f.tf.sig_index != usize::MAX {
                sig_to_fn.entry(f.tf.sig_index).or_insert(i);
            }
        }
        Self {
            prog,
            funcs,
            module_func_count,
            sig_to_fn,
            tramp_needed: HashSet::new(),
            globals: String::new(),
            out: String::new(),
            n: 0,
            lbl: 0,
            strn: 0,
            consts: Vec::new(),
            const_globals: HashMap::new(),
            defer_stack: Vec::new(),
            break_lbl: Vec::new(),
            cont_lbl: Vec::new(),
            term: false,
            last_expr: None,
        }
    }

    fn run(&mut self) {
        // collect consts
        for (mi, m) in self.prog.modules.iter().enumerate() {
            for it in &m.items {
                if let TItem::Const { name, value, .. } = it {
                    let gname = format!("@__zconst_{}_{}", mi, name);
                    self.const_globals.insert((mi, name.clone()), gname.clone());
                    self.consts.push((mi, name.clone(), value.clone()));
                    self.globals
                        .push_str(&format!("{} = global {} zeroinitializer\n", gname, ZVAL));
                }
            }
        }
        // definitions (LLVM IR resolves forward references automatically)
        for i in 0..self.funcs.len() {
            let name = self.funcs[i].name.clone();
            let tf0 = self.funcs[i].tf;
            let ncap = tf0.n_captures as usize;
            // user-facing params exclude the hidden capture prefix
            let nuser = tf0.params.len() - ncap;
            let nslots = tf0.slot_count.max(tf0.params.len() as u32) as usize;
            // closures take a hidden `ptr %env` first param — capture slots
            // alias the closure's persistent environment directly, so
            // mutations inside the body write back to the closure
            self.out.push_str(&format!("define {} @{}(", ZVAL, name));
            let mut first = true;
            if ncap > 0 {
                self.out.push_str("ptr %env");
                first = false;
            }
            for j in 0..nuser {
                if !first {
                    self.out.push_str(", ");
                }
                first = false;
                let _ = write!(self.out, "{} %a{}", ZVAL, j);
            }
            self.out.push_str(") {\n  entry:\n");
            for s in ncap..nslots {
                let _ = writeln!(self.out, "  %slot.{} = alloca {}, align 8", s, ZVAL);
            }
            for i in 0..ncap {
                let _ = writeln!(
                    self.out,
                    "  %slot.{} = getelementptr {}, ptr %env, i64 {}",
                    i, ZVAL, i
                );
            }
            for j in 0..nuser {
                let _ = writeln!(self.out, "  store {} %a{}, ptr %slot.{}", ZVAL, j, ncap + j);
            }
            self.defer_stack.clear();
            self.defer_stack.push(Vec::new());
            self.break_lbl.clear();
            self.cont_lbl.clear();
            self.term = false;
            self.last_expr = None;
            // clone stmt list pointer: emit from prog data (immutable borrow ok
            // since funcs hold &'a TFunc)
            let tf = self.funcs[i].tf;
            for st in &tf.body.stmts {
                if self.term {
                    break;
                }
                self.exec_stmt(st);
            }
            self.run_defers();
            if !self.term {
                // implicit return: last expression-statement value, but only
                // for functions with a declared non-void return type
                let implicit = if matches!(tf.ret, Type::Void) {
                    None
                } else {
                    self.last_expr.take()
                };
                match implicit {
                    Some(v) => {
                        let _ = writeln!(self.out, "  ret {} {}", ZVAL, v);
                    }
                    None => {
                        self.out.push_str("  ret { i64, i64 } zeroinitializer\n");
                    }
                }
            }
            self.out.push_str("}\n\n");
        }
        // trampolines for function values
        let needed: Vec<usize> = self.tramp_needed.iter().copied().collect();
        for fi in needed {
            self.emit_trampoline(fi);
        }
        // const initializer + C main
        self.emit_const_init();
        self.emit_c_main();
    }

    fn finish(&self) -> String {
        let mut out = String::new();
        out.push_str("; Generated by zgen — Zedora LLVM IR backend\n\n");
        out.push_str("%zval = type { i64, i64 }\n");
        out.push_str("%ZStr = type { i64, i64, ptr }\n");
        out.push_str("%ZArr = type { i64, i64, ptr }\n");
        out.push_str("%ZStructT = type { i64, i64, ptr }\n");
        out.push_str("%ZEnumT = type { i64, i64, i64, ptr }\n");
        out.push_str("%ZTupleT = type { i64, ptr }\n\n");
        out.push_str(RUNTIME_DECLS);
        out.push('\n');
        out.push_str(&self.globals);
        out.push('\n');
        out.push_str(&self.out);
        out
    }

    // ---------------- expressions ----------------

    /// Emit expression; returns SSA name ("%vN") of a %zval.
    fn expr(&mut self, e: &TExpr) -> String {
        match &e.kind {
            TExprKind::Lit(l) => self.lit(e, l),
            TExprKind::Var { slot, .. } => {
                let v = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr %slot.{}", v, ZVAL, slot);
                format!("%v{}", v)
            }
            TExprKind::Global { name, func, module } => {
                if let Some(fi) = func {
                    if let Some(&fi2) = self.sig_to_fn.get(fi) {
                        self.tramp_needed.insert(fi2);
                        let tname = format!("__tramp_{}", self.funcs[fi2].name);
                        let p = self.fresh();
                        let _ = writeln!(self.out, "  %v{} = ptrtoint ptr @{} to i64", p, tname);
                        let r = self.fresh();
                        let _ =
                            writeln!(self.out, "  %v{} = call {} @zrt_func(i64 %v{})", r, ZVAL, p);
                        return format!("%v{}", r);
                    }
                }
                let g = self
                    .const_globals
                    .get(&(*module, name.clone()))
                    .cloned()
                    .unwrap_or_else(|| "@__zconst_0_0".into());
                let v = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", v, ZVAL, g);
                format!("%v{}", v)
            }
            TExprKind::Unary { op, expr } => {
                let v = self.expr(expr);
                let f = match op {
                    UnOp::Neg => "zrt_neg",
                    UnOp::Not => "zrt_not",
                    UnOp::BitNot => "zrt_bnot",
                    _ => return v,
                };
                let r = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call {} @{}({} {})", r, ZVAL, f, ZVAL, v);
                format!("%v{}", r)
            }
            TExprKind::Binary { op, lhs, rhs } => self.binary(op, lhs, rhs, e),
            TExprKind::Call { func, args, .. } => self.call(func, args),
            TExprKind::MethodCall {
                recv,
                args,
                func_sig,
                ..
            } => self.method_call(recv, args, *func_sig),
            TExprKind::Field { recv, field, .. } => {
                let base = self.expr(recv);
                self.field_read(&base, *field)
            }
            TExprKind::Index { recv, index } => {
                let c = self.expr(recv);
                let i = self.expr(index);
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_index({} {}, {} {})",
                    r, ZVAL, ZVAL, c, ZVAL, i
                );
                format!("%v{}", r)
            }
            TExprKind::Slice {
                recv,
                start,
                end,
                end_inclusive,
            } => {
                let c = self.expr(recv);
                let lo = match start {
                    Some(e) => self.expr(e),
                    None => {
                        let n = self.fresh();
                        let _ = writeln!(self.out, "  %v{} = call {} @zrt_null()", n, ZVAL);
                        format!("%v{}", n)
                    }
                };
                let hi = match end {
                    Some(e) => self.expr(e),
                    None => {
                        let n = self.fresh();
                        let _ = writeln!(self.out, "  %v{} = call {} @zrt_null()", n, ZVAL);
                        format!("%v{}", n)
                    }
                };
                let incl = if *end_inclusive { 1 } else { 0 };
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_slice({} {}, {} {}, {} {}, i64 {})",
                    r, ZVAL, ZVAL, c, ZVAL, lo, ZVAL, hi, incl
                );
                format!("%v{}", r)
            }
            TExprKind::ArrayLit(items) => {
                let arr = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_array_with_cap(i64 {})",
                    arr,
                    ZVAL,
                    items.len()
                );
                let slot = self.fresh();
                let _ = writeln!(self.out, "  %v{} = alloca {}", slot, ZVAL);
                let _ = writeln!(self.out, "  store {} %v{}, ptr %v{}", ZVAL, arr, slot);
                for it in items {
                    let iv = self.expr(it);
                    let _ = writeln!(
                        self.out,
                        "  call void @zrt_arr_push(ptr %v{}, {} {})",
                        slot, ZVAL, iv
                    );
                }
                let r = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", r, ZVAL, slot);
                format!("%v{}", r)
            }
            TExprKind::StructLit { id, fields } => {
                self.struct_like(*id, fields.iter().map(|(i, e)| (*i, e)))
            }
            TExprKind::New { id, args } => {
                self.struct_like(*id, args.iter().enumerate().map(|(i, e)| (i, e)))
            }
            TExprKind::EnumLit { id, variant, args } => {
                let vals: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
                let e1 = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_enum_new(i64 {}, i64 {}, i64 {})",
                    e1,
                    ZVAL,
                    *id as i64,
                    *variant as i64,
                    vals.len()
                );
                let eslot = self.fresh();
                let _ = writeln!(self.out, "  %v{} = alloca {}", eslot, ZVAL);
                let _ = writeln!(self.out, "  store {} %v{}, ptr %v{}", ZVAL, e1, eslot);
                for (i, v) in vals.iter().enumerate() {
                    let fp = self.enum_payload_ptr(&format!("%v{}", eslot), i);
                    let _ = writeln!(self.out, "  store {} {}, ptr {}", ZVAL, v, fp);
                }
                format!("%v{}", e1)
            }
            TExprKind::Closure { func, env } => {
                // synthetic func index -> funcs vec position
                let pos = self.module_func_count + func;
                self.tramp_needed.insert(pos);
                let tname = format!("__tramp_{}", self.funcs[pos].name);
                let p = self.fresh();
                let _ = writeln!(self.out, "  %v{} = ptrtoint ptr @{} to i64", p, tname);
                // pack captured values into a ZVal array
                let nenv = env.len() as i64;
                let earr = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = alloca {}, i64 {}",
                    earr,
                    ZVAL,
                    nenv.max(1)
                );
                for (i, ev) in env.iter().enumerate() {
                    let v = self.expr(ev);
                    let gp = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = getelementptr {}, ptr %v{}, i64 {}",
                        gp, ZVAL, earr, i
                    );
                    let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, v, gp);
                }
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_func_env(i64 %v{}, ptr %v{}, i64 {})",
                    r, ZVAL, p, earr, nenv
                );
                format!("%v{}", r)
            }
            TExprKind::Block { block, tail } => {
                self.exec_block(block);
                if self.term {
                    // a terminator (return/break) ended the block — start a
                    // dead block so following emissions stay valid IR
                    let dl = self.label();
                    let _ = writeln!(self.out, "{}:", dl);
                    self.term = false;
                }
                match tail {
                    Some(t) => self.expr(t),
                    None => self.zero_zval(),
                }
            }
            TExprKind::IfExpr { cond, then, else_ } => {
                let res = self.fresh();
                let _ = writeln!(self.out, "  %v{} = alloca {}", res, ZVAL);
                let c = self.expr(cond);
                let cv = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call i1 @zrt_truthy({} {})", cv, ZVAL, c);
                let lt = self.label();
                let le = self.label();
                let lj = self.label();
                let _ = writeln!(self.out, "  br i1 %v{}, label %{}, label %{}", cv, lt, le);
                let _ = writeln!(self.out, "{}:", lt);
                let tv = self.expr(then);
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, tv, res);
                let _ = writeln!(self.out, "  br label %{}", lj);
                let _ = writeln!(self.out, "{}:", le);
                let ev = self.expr(else_);
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, ev, res);
                let _ = writeln!(self.out, "  br label %{}", lj);
                let _ = writeln!(self.out, "{}:", lj);
                let r = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", r, ZVAL, res);
                format!("%v{}", r)
            }
            TExprKind::MatchExpr { scrutinee, arms } => {
                let res = self.fresh();
                let _ = writeln!(self.out, "  %v{} = alloca {}", res, ZVAL);
                self.exec_match(scrutinee, arms, Some(format!("%v{}", res)));
                let r = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", r, ZVAL, res);
                format!("%v{}", r)
            }
            TExprKind::Try(inner) => self.try_expr(inner),
            TExprKind::Await(inner) => self.expr(inner),
            TExprKind::Cast { expr: inner, ty } => {
                let v = self.expr(inner);
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_cast({} {}, i64 {})",
                    r,
                    ZVAL,
                    ZVAL,
                    v,
                    ty_tag(ty) as i64
                );
                format!("%v{}", r)
            }
            TExprKind::Sizeof(_) => {
                let v = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{}.0 = insertvalue {} zeroinitializer, i64 {}, 0",
                    v,
                    ZVAL,
                    tag::INT as i64
                );
                let _ = writeln!(
                    self.out,
                    "  %v{}.1 = insertvalue {} %v{}.0, i64 16, 1",
                    v, ZVAL, v
                );
                format!("%v{}.1", v)
            }
            TExprKind::Typeof(inner) => {
                let v = self.expr(inner);
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_typeof({} {})",
                    r, ZVAL, ZVAL, v
                );
                format!("%v{}", r)
            }
            TExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s = self.expr(start);
                let en = self.expr(end);
                let sp = self.fresh();
                let ep = self.fresh();
                let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 1", sp, ZVAL, s);
                let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 1", ep, ZVAL, en);
                let inc = if *inclusive { 1 } else { 0 };
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_range(i64 %v{}, i64 %v{}, i64 {})",
                    r, ZVAL, sp, ep, inc
                );
                format!("%v{}", r)
            }
            TExprKind::TupleLit(items) => {
                let vals: Vec<String> = items.iter().map(|i| self.expr(i)).collect();
                let t = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_tuple_new(i64 {})",
                    t,
                    ZVAL,
                    vals.len()
                );
                for (i, v) in vals.iter().enumerate() {
                    // %ZTupleT = { i64, ptr }; items at field 1
                    let tp = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = extractvalue {} %v{}, 1", tp, ZVAL, t);
                    let tpp = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = inttoptr i64 %v{} to ptr", tpp, tp);
                    let ip = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = getelementptr %ZTupleT, ptr %v{}, i32 0, i32 1",
                        ip, tpp
                    );
                    let items_p = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = load ptr, ptr %v{}", items_p, ip);
                    let slot = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = getelementptr {}, ptr %v{}, i64 {}",
                        slot, ZVAL, items_p, i
                    );
                    let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, v, slot);
                }
                format!("%v{}", t)
            }
            TExprKind::InterpStr { parts } => self.interp_str(parts),
            TExprKind::Builtin(name) => {
                // bare builtin used as value — return void
                let _ = name;
                self.zero_zval()
            }
        }
    }

    fn lit(&mut self, e: &TExpr, l: &TLit) -> String {
        match l {
            TLit::Int(i) => self.zval_const(int_tag(&e.ty), &format!("i64 {}", *i as i64)),
            TLit::Float(f) => {
                if matches!(e.ty, Type::Float) {
                    self.zval_const(tag::FLOAT, &format!("i64 {}", (*f as f32).to_bits() as i64))
                } else {
                    self.zval_const(tag::DOUBLE, &format!("i64 {}", f.to_bits() as i64))
                }
            }
            TLit::Char(c) => self.zval_const(tag::CHAR, &format!("i64 {}", *c as u32 as i64)),
            TLit::Bool(b) => self.zval_const(tag::BOOL, &format!("i64 {}", if *b { 1 } else { 0 })),
            TLit::Null => self.zval_const(tag::NULL, "i64 0"),
            TLit::Str(s) => {
                let text = unbrace(s);
                let g = self.str_global(&text);
                let p = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = getelementptr [{} x i8], ptr {}, i64 0, i64 0",
                    p,
                    text.len(),
                    g
                );
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_str_new_len(ptr %v{}, i64 {})",
                    r,
                    ZVAL,
                    p,
                    text.len() as i64
                );
                format!("%v{}", r)
            }
        }
    }

    fn str_global(&mut self, s: &str) -> String {
        self.strn += 1;
        let name = format!("@zs.{}", self.strn);
        let bytes = llvm_cstr(s);
        let _ = writeln!(
            self.globals,
            "{} = private unnamed_addr constant [{} x i8] c\"{}\"",
            name,
            s.len(),
            bytes
        );
        name
    }

    /// `a ?? b` — null coalescing (checks ZV_NULL only, matching zvm).
    fn binary(&mut self, op: &BinOp, lhs: &TExpr, rhs: &TExpr, _e: &TExpr) -> String {
        use BinOp::*;
        match op {
            Assign => {
                self.exec_assign(lhs, None, rhs);
                self.zero_zval()
            }
            AddAssign | SubAssign | MulAssign | DivAssign | ModAssign => {
                let base = match op {
                    AddAssign => Add,
                    SubAssign => Sub,
                    MulAssign => Mul,
                    DivAssign => Div,
                    _ => Mod,
                };
                self.exec_assign(lhs, Some(&base), rhs);
                self.zero_zval()
            }
            And | Or => {
                let res = self.fresh();
                let _ = writeln!(self.out, "  %v{} = alloca {}", res, ZVAL);
                let l = self.expr(lhs);
                let lv = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call i1 @zrt_truthy({} {})", lv, ZVAL, l);
                let (ltrue, lfalse) = (self.label(), self.label());
                let short_circuit = if *op == And {
                    lfalse.clone()
                } else {
                    ltrue.clone()
                };
                let eval_rhs = if *op == And {
                    ltrue.clone()
                } else {
                    lfalse.clone()
                };
                // And: true -> eval rhs, false -> short-circuit(0)
                // Or:  true -> short-circuit(1), false -> eval rhs
                let (bt, bf) = if *op == And {
                    (eval_rhs.clone(), short_circuit.clone())
                } else {
                    (short_circuit.clone(), eval_rhs.clone())
                };
                let _ = writeln!(self.out, "  br i1 %v{}, label %{}, label %{}", lv, bt, bf);
                // short-circuit result = l's truthiness as bool
                let _ = writeln!(self.out, "{}:", short_circuit);
                let sc = self.zval_const(
                    tag::BOOL,
                    &format!("i64 {}", if *op == And { 0 } else { 1 }),
                );
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, sc, res);
                let join1 = self.label();
                let _ = writeln!(self.out, "  br label %{}", join1);
                let _ = writeln!(self.out, "{}:", eval_rhs);
                let r = self.expr(rhs);
                let rv = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call i1 @zrt_truthy({} {})", rv, ZVAL, r);
                let (t1, t0) = (self.label(), self.label());
                let join2 = self.label();
                let _ = writeln!(self.out, "  br i1 %v{}, label %{}, label %{}", rv, t1, t0);
                let _ = writeln!(self.out, "{}:", t1);
                let bt = self.zval_const(tag::BOOL, "i64 1");
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, bt, res);
                let _ = writeln!(self.out, "  br label %{}", join2);
                let _ = writeln!(self.out, "{}:", t0);
                let bf = self.zval_const(tag::BOOL, "i64 0");
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, bf, res);
                let _ = writeln!(self.out, "  br label %{}", join2);
                // join1 is dead path merge — actually short_circuit br'd to join1
                // which must reach join2; emit join1 -> join2
                let _ = writeln!(self.out, "{}:", join1);
                let _ = writeln!(self.out, "  br label %{}", join2);
                let _ = writeln!(self.out, "{}:", join2);
                let out = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", out, ZVAL, res);
                format!("%v{}", out)
            }
            NullCoalesce => {
                let l = self.expr(lhs);
                let lt = self.fresh();
                let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 0", lt, ZVAL, l);
                let isnull = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = icmp eq i64 %v{}, {}",
                    isnull,
                    lt,
                    tag::NULL as i64
                );
                let (lnull, lkeep, ljoin) = (self.label(), self.label(), self.label());
                let res = self.fresh();
                let _ = writeln!(self.out, "  %v{} = alloca {}", res, ZVAL);
                let _ = writeln!(
                    self.out,
                    "  br i1 %v{}, label %{}, label %{}",
                    isnull, lnull, lkeep
                );
                let _ = writeln!(self.out, "{}:", lnull);
                let r = self.expr(rhs);
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, r, res);
                let _ = writeln!(self.out, "  br label %{}", ljoin);
                let _ = writeln!(self.out, "{}:", lkeep);
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, l, res);
                let _ = writeln!(self.out, "  br label %{}", ljoin);
                let _ = writeln!(self.out, "{}:", ljoin);
                let out = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", out, ZVAL, res);
                format!("%v{}", out)
            }
            Is | IsNot => {
                let l = self.expr(lhs);
                let r = self.expr(rhs);
                let tof = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_typeof({} {})",
                    tof, ZVAL, ZVAL, l
                );
                let eq = self.binop_call(&BinOp::Eq, &format!("%v{}", tof), &r);
                if *op == IsNot {
                    let n = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @zrt_not({} {})",
                        n, ZVAL, ZVAL, eq
                    );
                    format!("%v{}", n)
                } else {
                    eq
                }
            }
            _ => {
                let l = self.expr(lhs);
                let r = self.expr(rhs);
                self.binop_call(op, &l, &r)
            }
        }
    }

    /// Direct or indirect call.
    fn call(&mut self, func: &TExpr, args: &[TExpr]) -> String {
        // builtin?
        if let TExprKind::Builtin(name) = &func.kind {
            let vals: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
            return self.builtin_call(name, &vals);
        }
        // direct: Global{func:Some} or Closure
        // (closure literals called immediately still need their captured
        //  environment prepended to the argument list)
        let direct: Option<(usize, &[TExpr])> = match &func.kind {
            TExprKind::Global { func: Some(fi), .. } => {
                self.sig_to_fn.get(fi).copied().map(|i| (i, &[][..]))
            }
            TExprKind::Closure { func, env } => {
                Some((self.module_func_count + func, env.as_slice()))
            }
            _ => None,
        };
        if let Some((fi, env_exprs)) = direct {
            let fname = self.funcs[fi].name.clone();
            let ncap = self.funcs[fi].tf.n_captures as usize;
            // closures take a hidden env pointer — materialize the captured
            // values into a temporary array (mutations during an immediate
            // call are discarded, matching snapshot semantics there)
            let env_ptr = if ncap > 0 {
                let nenv = env_exprs.len() as i64;
                let earr = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = alloca {}, i64 {}",
                    earr,
                    ZVAL,
                    nenv.max(1)
                );
                for (i, ev) in env_exprs.iter().enumerate() {
                    let v = self.expr(ev);
                    let gp = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = getelementptr {}, ptr %v{}, i64 {}",
                        gp, ZVAL, earr, i
                    );
                    let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, v, gp);
                }
                Some(earr)
            } else {
                None
            };
            let mut vals: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
            let mut arglist = String::new();
            if let Some(ep) = env_ptr {
                arglist.push_str(&format!("ptr %v{}, ", ep));
            }
            arglist.push_str(
                &vals
                    .iter()
                    .map(|v| format!("{} {}", ZVAL, v))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            let arglist = arglist.trim_end_matches(", ").to_string();
            let r = self.fresh();
            if arglist.is_empty() {
                let _ = writeln!(self.out, "  %v{} = call {} @{}()", r, ZVAL, fname);
            } else {
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @{}({})",
                    r, ZVAL, fname, arglist
                );
            }
            return format!("%v{}", r);
        }
        // indirect call — dispatch through the runtime so closure
        // environments are prepended to the argument vector automatically
        let fv = self.expr(func);
        // build argv
        let argc = args.len() as i64;
        let argv = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = alloca {}, i64 {}",
            argv,
            ZVAL,
            argc.max(1)
        );
        for (i, a) in args.iter().enumerate() {
            let av = self.expr(a);
            let gp = self.fresh();
            let _ = writeln!(
                self.out,
                "  %v{} = getelementptr {}, ptr %v{}, i64 {}",
                gp, ZVAL, argv, i
            );
            let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, av, gp);
        }
        let r = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = call {} @zrt_invoke({} {}, ptr %v{}, i64 {})",
            r, ZVAL, ZVAL, fv, argv, argc
        );
        format!("%v{}", r)
    }

    fn method_call(&mut self, recv: &TExpr, args: &[TExpr], func_sig: usize) -> String {
        if func_sig == usize::MAX {
            // shouldn't happen (builtin methods became Call); degrade gracefully
            return self.expr(recv);
        }
        let fi = match self.sig_to_fn.get(&func_sig) {
            Some(&i) => i,
            None => return self.zero_zval(),
        };
        let fname = self.funcs[fi].name.clone();
        let mut vals = vec![self.expr(recv)];
        for a in args {
            vals.push(self.expr(a));
        }
        let arglist = vals
            .iter()
            .map(|v| format!("{} {}", ZVAL, v))
            .collect::<Vec<_>>()
            .join(", ");
        let r = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = call {} @{}({})",
            r, ZVAL, fname, arglist
        );
        format!("%v{}", r)
    }

    fn builtin_call(&mut self, name: &str, args: &[String]) -> String {
        // name forms: "print:N", "bm.len", "bc.is_digit", "exit", etc.
        if let Some(bc) = name.strip_prefix("bc.") {
            return self.builtin_char(bc, args);
        }
        if let Some(bm) = name.strip_prefix("bm.") {
            return self.builtin_method(bm, args);
        }
        let base = name.split(':').next().unwrap_or(name);
        let argc = args.len() as i64;
        match base {
            "print" | "eprint" | "println" | "eprintln" => {
                let newline = base == "println" || base == "eprintln";
                let n = args.len();
                for (i, a) in args.iter().enumerate() {
                    // last arg of println family uses the *_println variant
                    let f = if newline && i == n - 1 {
                        format!("zrt_{}", base)
                    } else {
                        format!("zrt_{}", base.trim_end_matches("ln"))
                    };
                    let _ = writeln!(self.out, "  call void @{}({} {})", f, ZVAL, a);
                }
                if newline && n == 0 {
                    let f = if base == "eprintln" {
                        "zrt_enewline"
                    } else {
                        "zrt_newline"
                    };
                    let _ = writeln!(self.out, "  call void @{}()", f);
                }
                self.zero_zval()
            }
            "input" | "read_line" => {
                let r = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call {} @zrt_read_line()", r, ZVAL);
                format!("%v{}", r)
            }
            "sleep" => {
                // arg is a ZVal; extract the integer payload as i64 ms
                let ms = args
                    .first()
                    .map(|a| {
                        let p = self.fresh();
                        let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 1", p, ZVAL, a);
                        format!("%v{}", p)
                    })
                    .unwrap_or_else(|| "0".to_string());
                let _ = writeln!(self.out, "  call void @zrt_sleep(i64 {})", ms);
                self.zero_zval()
            }
            "spawn" => {
                let f = args.first().cloned().unwrap_or_else(|| self.zero_zval());
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_spawn({} {})",
                    r, ZVAL, ZVAL, f
                );
                format!("%v{}", r)
            }
            "join" => {
                let h = args.first().cloned().unwrap_or_else(|| self.zero_zval());
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_join({} {})",
                    r, ZVAL, ZVAL, h
                );
                format!("%v{}", r)
            }
            "exit" => {
                let code = args
                    .first()
                    .map(|a| {
                        let p = self.fresh();
                        let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 1", p, ZVAL, a);
                        format!("%v{}", p)
                    })
                    .unwrap_or_else(|| "0".to_string());
                let _ = writeln!(self.out, "  call void @zrt_exit(i64 {})", code);
                self.zero_zval()
            }
            "panic" => {
                if let Some(a) = args.first() {
                    let _ = writeln!(self.out, "  call void @zrt_panic_val({} {})", ZVAL, a);
                } else {
                    let _ = writeln!(self.out, "  call void @zrt_panic(ptr null)");
                }
                self.zero_zval()
            }
            "assert" | "assert_eq" => {
                let cond = if base == "assert" {
                    args.first().cloned().unwrap_or_else(|| self.zero_zval())
                } else if args.len() >= 2 {
                    self.binop_call(&BinOp::Eq, &args[0], &args[1])
                } else {
                    self.zero_zval()
                };
                let msg = args
                    .get(if base == "assert" { 1 } else { 2 })
                    .cloned()
                    .unwrap_or_else(|| self.zero_zval());
                let _ = writeln!(
                    self.out,
                    "  call void @zrt_assert({} {}, {} {})",
                    ZVAL, cond, ZVAL, msg
                );
                self.zero_zval()
            }
            "len" => {
                let a = args.first().cloned().unwrap_or_else(|| self.zero_zval());
                let n = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call i64 @zrt_len({} {})", n, ZVAL, a);
                self.zval_const(tag::INT, &format!("i64 %v{}", n))
            }
            "type_name" | "typeof" => {
                let a = args.first().cloned().unwrap_or_else(|| self.zero_zval());
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_typeof({} {})",
                    r, ZVAL, ZVAL, a
                );
                format!("%v{}", r)
            }
            "chan" => {
                // chan(cap) — cap <= 0 means unbounded
                let cap = args
                    .first()
                    .map(|a| {
                        let p = self.fresh();
                        let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 1", p, ZVAL, a);
                        format!("%v{}", p)
                    })
                    .unwrap_or_else(|| "0".to_string());
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_chan_new(i64 {})",
                    r, ZVAL, cap
                );
                format!("%v{}", r)
            }
            "send" | "recv" | "try_recv" | "close" => {
                let ch = args.first().cloned().unwrap_or_else(|| self.zero_zval());
                let fname = match base {
                    "send" => "zrt_chan_send",
                    "recv" => "zrt_chan_recv",
                    "try_recv" => "zrt_chan_try_recv",
                    _ => "zrt_chan_close",
                };
                if base == "send" {
                    let v = args.get(1).cloned().unwrap_or_else(|| self.zero_zval());
                    let _ = writeln!(
                        self.out,
                        "  call void @{}({} {}, {} {})",
                        fname, ZVAL, ch, ZVAL, v
                    );
                } else if base == "close" {
                    let _ = writeln!(self.out, "  call void @{}({} {})", fname, ZVAL, ch);
                } else {
                    let r = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @{}({} {})",
                        r, ZVAL, fname, ZVAL, ch
                    );
                    return format!("%v{}", r);
                }
                self.zero_zval()
            }
            "mutex" => {
                let r = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call {} @zrt_mutex_new()", r, ZVAL);
                format!("%v{}", r)
            }
            "acquire" | "release" => {
                let m = args.first().cloned().unwrap_or_else(|| self.zero_zval());
                let fname = if base == "acquire" {
                    "zrt_mutex_acquire"
                } else {
                    "zrt_mutex_release"
                };
                let _ = writeln!(self.out, "  call void @{}({} {})", fname, ZVAL, m);
                self.zero_zval()
            }
            "try_acquire" => {
                let m = args.first().cloned().unwrap_or_else(|| self.zero_zval());
                let n = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call i64 @zrt_mutex_try_acquire({} {})",
                    n, ZVAL, m
                );
                self.zval_const(tag::BOOL, &format!("i64 %v{}", n))
            }
            _ => {
                let _ = argc;
                self.zero_zval()
            }
        }
    }

    fn builtin_method(&mut self, m: &str, args: &[String]) -> String {
        let recv = args.first().cloned().unwrap_or_else(|| self.zero_zval());
        let arg1 = args.get(1).cloned();
        if m == "dyn" {
            // args: [recv, method-name-zval, call args...]
            // Dispatch through zrt_dyn_method at runtime.
            let name = arg1.clone().unwrap_or_else(|| self.zero_zval());
            let rest = &args[2.min(args.len())..];
            let n = rest.len();
            let (arrp, aptr) = if n > 0 {
                let arr = self.fresh();
                let _ = writeln!(self.out, "  %v{} = alloca [{} x {}]", arr, n, ZVAL);
                for (i, a) in rest.iter().enumerate() {
                    let slot = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = getelementptr [{} x {}], ptr %v{}, i64 0, i64 {}",
                        slot, n, ZVAL, arr, i
                    );
                    let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, a, slot);
                }
                let p = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = getelementptr [{} x {}], ptr %v{}, i64 0, i64 0",
                    p, n, ZVAL, arr
                );
                (Some(format!("%v{}", arr)), format!("%v{}", p))
            } else {
                (None, "null".to_string())
            };
            let _ = arrp;
            let r = self.fresh();
            let _ = writeln!(
                self.out,
                "  %v{} = call {} @zrt_dyn_method({} {}, {} {}, ptr {}, i64 {})",
                r, ZVAL, ZVAL, recv, ZVAL, name, aptr, n
            );
            return format!("%v{}", r);
        }
        match m {
            "len" | "length" => {
                let n = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call i64 @zrt_len({} {})", n, ZVAL, recv);
                self.zval_const(tag::INT, &format!("i64 %v{}", n))
            }
            "is_empty" => {
                let n = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call i64 @zrt_len({} {})", n, ZVAL, recv);
                let z = self.fresh();
                let _ = writeln!(self.out, "  %v{} = icmp eq i64 %v{}, 0", z, n);
                let zi = self.fresh();
                let _ = writeln!(self.out, "  %v{} = zext i1 %v{} to i64", zi, z);
                self.zval_const(tag::BOOL, &format!("i64 %v{}", zi))
            }
            "push" => {
                if let Some(v) = arg1 {
                    let slot = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = alloca {}", slot, ZVAL);
                    let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, recv, slot);
                    let _ = writeln!(
                        self.out,
                        "  call void @zrt_arr_push(ptr %v{}, {} {})",
                        slot, ZVAL, v
                    );
                }
                self.zero_zval()
            }
            "pop" => {
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_arr_pop({} {})",
                    r, ZVAL, ZVAL, recv
                );
                format!("%v{}", r)
            }
            "first" | "last" => {
                // Option: index 0 or len-1; null if empty -> use zrt_index guarded
                // Simplify: build via zrt_index on arr/str/tup; empty -> NULL
                let isfirst = m == "first";
                let len = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call i64 @zrt_len({} {})",
                    len, ZVAL, recv
                );
                let idx = if isfirst {
                    "0".to_string()
                } else {
                    let t = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = sub i64 %v{}, 1", t, len);
                    format!("%v{}", t)
                };
                let nonempty = self.fresh();
                let _ = writeln!(self.out, "  %v{} = icmp sgt i64 %v{}, 0", nonempty, len);
                let (lok, lempty, ljoin) = (self.label(), self.label(), self.label());
                let res = self.fresh();
                let _ = writeln!(self.out, "  %v{} = alloca {}", res, ZVAL);
                let _ = writeln!(
                    self.out,
                    "  br i1 %v{}, label %{}, label %{}",
                    nonempty, lok, lempty
                );
                let _ = writeln!(self.out, "{}:", lok);
                // idx zval
                let iz = if isfirst {
                    self.zval_const(tag::INT, "i64 0")
                } else {
                    let p = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 1", p, ZVAL, recv);
                    let _ = p;
                    self.zero_zval()
                };
                let _ = iz;
                // simpler: use idx SSA i64 -> wrap in zval const via insertvalue
                let izb = self.zval_const(tag::INT, &format!("i64 {}", idx));
                let item = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_index({} {}, {} {})",
                    item, ZVAL, ZVAL, recv, ZVAL, izb
                );
                // wrap in Option Some: zrt_enum_new(OPT_ID, 0, 1) + store payload
                let some = self.enum_new_some(&format!("%v{}", item));
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, some, res);
                let _ = writeln!(self.out, "  br label %{}", ljoin);
                let _ = writeln!(self.out, "{}:", lempty);
                let none = self.enum_new_none();
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, none, res);
                let _ = writeln!(self.out, "  br label %{}", ljoin);
                let _ = writeln!(self.out, "{}:", ljoin);
                let out = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", out, ZVAL, res);
                format!("%v{}", out)
            }
            "contains" => {
                if let Some(v) = arg1 {
                    let r = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @zrt_contains({} {}, {} {})",
                        r, ZVAL, ZVAL, recv, ZVAL, v
                    );
                    format!("%v{}", r)
                } else {
                    self.zero_zval()
                }
            }
            "clear" => self.zero_zval(),
            "is_some" | "is_none" | "is_ok" | "is_err" => {
                let (eid, var) = match m {
                    "is_some" => (u32::MAX as i64, 0),
                    "is_none" => (u32::MAX as i64, 1),
                    "is_ok" => (u32::MAX as i64 - 1, 0),
                    _ => (u32::MAX as i64 - 1, 1),
                };
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_is_variant({} {}, i64 {}, i64 {})",
                    r, ZVAL, ZVAL, recv, eid, var
                );
                format!("%v{}", r)
            }
            "unwrap" => self.str_map(recv, "zrt_unwrap"),
            "unwrap_or" => {
                if let Some(d) = arg1 {
                    let r = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @zrt_unwrap_or({} {}, {} {})",
                        r, ZVAL, ZVAL, recv, ZVAL, d
                    );
                    format!("%v{}", r)
                } else {
                    self.str_map(recv, "zrt_unwrap")
                }
            }
            "to_string" | "str" | "stringify" => self.str_map(recv, "zrt_str_from_val"),
            "repeat" => {
                if let Some(v) = arg1 {
                    let p = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 1", p, ZVAL, v);
                    let r = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @zrt_str_repeat({} {}, i64 %v{})",
                        r, ZVAL, ZVAL, recv, p
                    );
                    format!("%v{}", r)
                } else {
                    self.zero_zval()
                }
            }
            "to_upper" => self.str_map(recv, "zrt_str_upper"),
            "to_lower" => self.str_map(recv, "zrt_str_lower"),
            "trim" => self.str_map(recv, "zrt_str_trim"),
            "starts_with" | "ends_with" => {
                if let Some(v) = arg1 {
                    let f = if m == "starts_with" {
                        "zrt_starts_with"
                    } else {
                        "zrt_ends_with"
                    };
                    let r = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @{}({} {}, {} {})",
                        r, ZVAL, f, ZVAL, recv, ZVAL, v
                    );
                    format!("%v{}", r)
                } else {
                    self.zero_zval()
                }
            }
            _ => self.zero_zval(),
        }
    }

    fn builtin_char(&mut self, m: &str, args: &[String]) -> String {
        let recv = args.first().cloned().unwrap_or_else(|| self.zero_zval());
        match m {
            "to_string" | "str" | "stringify" => self.str_map(recv, "zrt_str_from_val"),
            "to_upper" => self.str_map(recv, "zrt_char_upper"),
            "to_lower" => self.str_map(recv, "zrt_char_lower"),
            "is_digit" | "is_alpha" | "is_alnum" | "is_whitespace" | "is_upper" | "is_lower" => {
                let kind = match m {
                    "is_digit" => 0,
                    "is_alpha" => 1,
                    "is_alnum" => 2,
                    "is_whitespace" => 3,
                    "is_upper" => 4,
                    _ => 5,
                };
                let r = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = call {} @zrt_char_is({} {}, i64 {})",
                    r, ZVAL, ZVAL, recv, kind
                );
                format!("%v{}", r)
            }
            _ => self.zero_zval(),
        }
    }

    fn str_map(&mut self, recv: String, f: &str) -> String {
        let r = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = call {} @{}({} {})",
            r, ZVAL, f, ZVAL, recv
        );
        format!("%v{}", r)
    }

    fn enum_new_some(&mut self, item: &str) -> String {
        // Option::Some(x) = enum id ZOPT_ID(4294967295), variant 0, 1 payload
        let e = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = call {} @zrt_enum_new(i64 {}, i64 0, i64 1)",
            e,
            ZVAL,
            u32::MAX as i64
        );
        let es = self.fresh();
        let _ = writeln!(self.out, "  %v{} = alloca {}", es, ZVAL);
        let _ = writeln!(self.out, "  store {} %v{}, ptr %v{}", ZVAL, e, es);
        let fp = self.enum_payload_ptr(&format!("%v{}", es), 0);
        let _ = writeln!(self.out, "  store {} {}, ptr {}", ZVAL, item, fp);
        format!("%v{}", e)
    }

    fn enum_new_none(&mut self) -> String {
        let e = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = call {} @zrt_enum_new(i64 {}, i64 1, i64 0)",
            e,
            ZVAL,
            u32::MAX as i64
        );
        format!("%v{}", e)
    }

    // ---------------- composite constructors ----------------

    fn struct_like<'b, I>(&mut self, id: u32, fields: I) -> String
    where
        I: Iterator<Item = (usize, &'b TExpr)>,
    {
        // determine field count from registry
        let nfields = self
            .prog
            .registry
            .structs
            .get(id as usize)
            .map(|s| s.fields.len())
            .unwrap_or(0);
        let n = nfields.max(0) as i64;
        let s = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = call {} @zrt_struct_new(i64 {}, i64 {})",
            s, ZVAL, id as i64, n
        );
        // store into alloca for field writes
        let slot = self.fresh();
        let _ = writeln!(self.out, "  %v{} = alloca {}", slot, ZVAL);
        let _ = writeln!(self.out, "  store {} %v{}, ptr %v{}", ZVAL, s, slot);
        for (idx, fe) in fields {
            let fv = self.expr(fe);
            let fp = self.struct_field_ptr(&format!("%v{}", slot), idx);
            let _ = writeln!(self.out, "  store {} {}, ptr {}", ZVAL, fv, fp);
        }
        let r = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", r, ZVAL, slot);
        format!("%v{}", r)
    }

    // ---------------- strings ----------------

    fn interp_str(&mut self, parts: &[InterpPart]) -> String {
        let mut acc: Option<String> = None;
        for p in parts {
            let pv = match p {
                InterpPart::Lit(s) => {
                    if s.is_empty() {
                        continue;
                    }
                    let text = unbrace(s);
                    let g = self.str_global(&text);
                    let ptr = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = getelementptr [{} x i8], ptr {}, i64 0, i64 0",
                        ptr,
                        text.len(),
                        g
                    );
                    let r = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @zrt_str_new_len(ptr %v{}, i64 {})",
                        r,
                        ZVAL,
                        ptr,
                        text.len() as i64
                    );
                    format!("%v{}", r)
                }
                InterpPart::Expr(e) => {
                    let v = self.expr(e);
                    let r = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @zrt_str_from_val({} {})",
                        r, ZVAL, ZVAL, v
                    );
                    format!("%v{}", r)
                }
            };
            acc = Some(match acc {
                None => pv,
                Some(a) => {
                    let r = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @zrt_str_concat({} {}, {} {})",
                        r, ZVAL, ZVAL, a, ZVAL, pv
                    );
                    format!("%v{}", r)
                }
            });
        }
        acc.unwrap_or_else(|| self.zero_zval())
    }

    // ---------------- ? operator ----------------

    fn try_expr(&mut self, inner: &TExpr) -> String {
        // Evaluate inner (Option/Result enum). If Err/None variant -> ret it;
        // else yield payload[0]. Works for both containers at runtime.
        let v = self.expr(inner);
        let vp = self.fresh();
        let _ = writeln!(self.out, "  %v{} = alloca {}", vp, ZVAL);
        let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, v, vp);
        let (eid, evar) = self.load_enum_ids(&format!("%v{}", vp));
        // is_err = (id==RES_SENT && var==1) ; is_none = (id==OPT_SENT && var==1)
        let c_res = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = icmp eq i64 {}, {}",
            c_res, eid, RES_SENT_I64
        );
        let c_opt = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = icmp eq i64 {}, {}",
            c_opt, eid, OPT_SENT_I64
        );
        let v1 = self.fresh();
        let _ = writeln!(self.out, "  %v{} = icmp eq i64 {}, 1", v1, evar);
        let a1 = self.fresh();
        let a2 = self.fresh();
        let prop = self.fresh();
        let _ = writeln!(self.out, "  %v{} = and i1 %v{}, %v{}", a1, c_res, v1);
        let _ = writeln!(self.out, "  %v{} = and i1 %v{}, %v{}", a2, c_opt, v1);
        let _ = writeln!(self.out, "  %v{} = or i1 %v{}, %v{}", prop, a1, a2);
        let (lprop, lok) = (self.label(), self.label());
        let _ = writeln!(
            self.out,
            "  br i1 %v{}, label %{}, label %{}",
            prop, lprop, lok
        );
        let _ = writeln!(self.out, "{}:", lprop);
        let rv = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", rv, ZVAL, vp);
        let _ = writeln!(self.out, "  ret {} %v{}", ZVAL, rv);
        let _ = writeln!(self.out, "{}:", lok);
        // payload[0]
        let fp = self.enum_payload_ptr(&format!("%v{}", vp), 0);
        let out = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", out, ZVAL, fp);
        let res = self.fresh();
        let _ = writeln!(self.out, "  %v{} = alloca {}", res, ZVAL);
        let _ = writeln!(self.out, "  store {} %v{}, ptr %v{}", ZVAL, out, res);
        let fin = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", fin, ZVAL, res);
        format!("%v{}", fin)
    }

    // ---------------- match ----------------

    fn exec_match(&mut self, scrutinee: &TExpr, arms: &[TMatchArm], result_slot: Option<String>) {
        let sv = self.expr(scrutinee);
        let sp = self.fresh();
        let _ = writeln!(self.out, "  %v{} = alloca {}", sp, ZVAL);
        let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, sv, sp);
        let vp = format!("%v{}", sp);
        let end = self.label();
        let mut arm_deads: Vec<bool> = Vec::new();
        // pre-generate check labels
        let checks: Vec<String> = (0..arms.len()).map(|_| self.label()).collect();
        let _ = writeln!(self.out, "  br label %{}", checks[0]);
        for (i, arm) in arms.iter().enumerate() {
            let fail = if i + 1 < arms.len() {
                checks[i + 1].clone()
            } else {
                end.clone()
            };
            let guard_lbl = self.label();
            let body_lbl = self.label();
            let _ = writeln!(self.out, "{}:", checks[i]);
            self.pat_branch(&arm.pat, &vp, &guard_lbl, &fail);
            let _ = writeln!(self.out, "{}:", guard_lbl);
            match &arm.guard {
                Some(g) => {
                    let gv = self.expr(g);
                    let gvv = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call i1 @zrt_truthy({} {})",
                        gvv, ZVAL, gv
                    );
                    let _ = writeln!(
                        self.out,
                        "  br i1 %v{}, label %{}, label %{}",
                        gvv, body_lbl, fail
                    );
                }
                None => {
                    let _ = writeln!(self.out, "  br label %{}", body_lbl);
                }
            }
            let _ = writeln!(self.out, "{}:", body_lbl);
            self.defer_stack.push(Vec::new());
            let mut last_val: Option<String> = None;
            for st in &arm.body.stmts {
                if let TStmtKind::Expr(e) = &st.kind {
                    last_val = Some(self.expr(e));
                } else {
                    self.exec_stmt(st);
                }
            }
            if let Some(rs) = &result_slot {
                let val = last_val.unwrap_or_else(|| self.zero_zval());
                let _ = writeln!(self.out, "  store {} {}, ptr {}", ZVAL, val, rs);
            }
            self.run_defers();
            self.defer_stack.pop();
            let arm_dead = self.term;
            self.term = false;
            if !arm_dead {
                let _ = writeln!(self.out, "  br label %{}", end);
            }
            arm_deads.push(arm_dead);
        }
        let all_dead = !arm_deads.is_empty() && arm_deads.iter().all(|d| *d);
        let _ = writeln!(self.out, "{}:", end);
        self.term = all_dead && result_slot.is_none();
        let _ = &arm_deads;
    }

    /// Pattern test: br success on match, br fail otherwise.
    /// `vp` = SSA name of pointer to %zval alloca.
    fn pat_branch(&mut self, pat: &TPat, vp: &str, success: &str, fail: &str) {
        match pat {
            TPat::Wildcard | TPat::Range(..) => {
                let _ = writeln!(self.out, "  br label %{}", success);
            }
            TPat::Lit(l) => {
                let dummy = TExpr {
                    kind: TExprKind::Lit(l.clone()),
                    ty: Type::Dyn,
                    span: Default::default(),
                };
                let lv = self.lit(&dummy, l);
                let cv = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", cv, ZVAL, vp);
                let eq = self.binop_call(&BinOp::Eq, &format!("%v{}", cv), &lv);
                let t = self.fresh();
                let _ = writeln!(self.out, "  %v{} = call i1 @zrt_truthy({} {})", t, ZVAL, eq);
                let _ = writeln!(
                    self.out,
                    "  br i1 %v{}, label %{}, label %{}",
                    t, success, fail
                );
            }
            TPat::Bind { slot, .. } => {
                let cv = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", cv, ZVAL, vp);
                let _ = writeln!(self.out, "  store {} %v{}, ptr %slot.{}", ZVAL, cv, slot);
                let _ = writeln!(self.out, "  br label %{}", success);
            }
            TPat::Tuple(ps) => {
                if ps.is_empty() {
                    let _ = writeln!(self.out, "  br label %{}", success);
                    return;
                }
                for (i, sub) in ps.iter().enumerate() {
                    let cv = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", cv, ZVAL, vp);
                    let idx = self.zval_const(tag::INT, &format!("i64 {}", i));
                    let item = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @zrt_index({} {}, {} {})",
                        item,
                        ZVAL,
                        ZVAL,
                        &format!("%v{}", cv),
                        ZVAL,
                        idx
                    );
                    let ip = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = alloca {}", ip, ZVAL);
                    let _ = writeln!(self.out, "  store {} %v{}, ptr %v{}", ZVAL, item, ip);
                    let nxt = if i + 1 == ps.len() {
                        success.to_string()
                    } else {
                        self.label()
                    };
                    self.pat_branch(sub, &format!("%v{}", ip), &nxt, fail);
                    if i + 1 < ps.len() {
                        let _ = writeln!(self.out, "{}:", nxt);
                    }
                }
            }
            TPat::Struct { id, fields } => {
                let tid = self.load_struct_typeid(vp);
                let eq = self.fresh();
                let _ = writeln!(self.out, "  %v{} = icmp eq i64 {}, {}", eq, tid, *id as i64);
                let ok = self.label();
                let _ = writeln!(self.out, "  br i1 %v{}, label %{}, label %{}", eq, ok, fail);
                let _ = writeln!(self.out, "{}:", ok);
                if fields.is_empty() {
                    let _ = writeln!(self.out, "  br label %{}", success);
                    return;
                }
                for (fi, (fidx, sub)) in fields.iter().enumerate() {
                    let fp = self.struct_field_ptr(vp, *fidx);
                    let cv = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", cv, ZVAL, fp);
                    let ip = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = alloca {}", ip, ZVAL);
                    let _ = writeln!(self.out, "  store {} %v{}, ptr %v{}", ZVAL, cv, ip);
                    let nxt = if fi + 1 == fields.len() {
                        success.to_string()
                    } else {
                        self.label()
                    };
                    self.pat_branch(sub, &format!("%v{}", ip), &nxt, fail);
                    if fi + 1 < fields.len() {
                        let _ = writeln!(self.out, "{}:", nxt);
                    }
                }
            }
            TPat::Enum {
                id,
                variant,
                fields,
            } => {
                let (eid, evar) = self.load_enum_ids(vp);
                let c1 = self.fresh();
                let _ = writeln!(self.out, "  %v{} = icmp eq i64 {}, {}", c1, eid, *id as i64);
                let c2 = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = icmp eq i64 {}, {}",
                    c2, evar, *variant as i64
                );
                let both = self.fresh();
                let _ = writeln!(self.out, "  %v{} = and i1 %v{}, %v{}", both, c1, c2);
                let ok = self.label();
                let _ = writeln!(
                    self.out,
                    "  br i1 %v{}, label %{}, label %{}",
                    both, ok, fail
                );
                let _ = writeln!(self.out, "{}:", ok);
                if fields.is_empty() {
                    let _ = writeln!(self.out, "  br label %{}", success);
                    return;
                }
                for (i, sub) in fields.iter().enumerate() {
                    let fp = self.enum_payload_ptr(vp, i);
                    let cv = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", cv, ZVAL, fp);
                    let ip = self.fresh();
                    let _ = writeln!(self.out, "  %v{} = alloca {}", ip, ZVAL);
                    let _ = writeln!(self.out, "  store {} %v{}, ptr %v{}", ZVAL, cv, ip);
                    let nxt = if i + 1 == fields.len() {
                        success.to_string()
                    } else {
                        self.label()
                    };
                    self.pat_branch(sub, &format!("%v{}", ip), &nxt, fail);
                    if i + 1 < fields.len() {
                        let _ = writeln!(self.out, "{}:", nxt);
                    }
                }
            }
            TPat::Or(alts) => {
                for (i, alt) in alts.iter().enumerate() {
                    let nxtfail = if i + 1 < alts.len() {
                        self.label()
                    } else {
                        fail.to_string()
                    };
                    self.pat_branch(alt, vp, success, &nxtfail);
                    if i + 1 < alts.len() {
                        let _ = writeln!(self.out, "{}:", nxtfail);
                    }
                }
            }
        }
    }

    // ---------------- payload accessors ----------------

    fn load_struct_typeid(&mut self, vp: &str) -> String {
        let cv = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", cv, ZVAL, vp);
        let p = self.fresh();
        let _ = writeln!(self.out, "  %v{} = extractvalue {} %v{}, 1", p, ZVAL, cv);
        let pp = self.fresh();
        let _ = writeln!(self.out, "  %v{} = inttoptr i64 %v{} to ptr", pp, p);
        let tid = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load i64, ptr %v{}, align 8", tid, pp);
        format!("%v{}", tid)
    }

    /// Returns SSA ptr (to %zval) of struct field — loads fresh each call.
    fn struct_field_ptr(&mut self, vp_or_base: &str, fidx: usize) -> String {
        // vp_or_base may be an alloca ptr name (%vN pointing to zval) — load zval,
        // extract payload, GEP into fields.
        let cv = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", cv, ZVAL, vp_or_base);
        let p = self.fresh();
        let _ = writeln!(self.out, "  %v{} = extractvalue {} %v{}, 1", p, ZVAL, cv);
        let pp = self.fresh();
        let _ = writeln!(self.out, "  %v{} = inttoptr i64 %v{} to ptr", pp, p);
        let fp = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = getelementptr %ZStructT, ptr %v{}, i32 0, i32 2",
            fp, pp
        );
        let fptr = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load ptr, ptr %v{}", fptr, fp);
        let slot = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = getelementptr {}, ptr %v{}, i64 {}",
            slot, ZVAL, fptr, fidx
        );
        format!("%v{}", slot)
    }

    /// For Field expr on an SSA zval (not alloca ptr).
    fn field_read(&mut self, base: &str, field: usize) -> String {
        let p = self.fresh();
        let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 1", p, ZVAL, base);
        let pp = self.fresh();
        let _ = writeln!(self.out, "  %v{} = inttoptr i64 %v{} to ptr", pp, p);
        let fp = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = getelementptr %ZStructT, ptr %v{}, i32 0, i32 2",
            fp, pp
        );
        let fptr = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load ptr, ptr %v{}", fptr, fp);
        let slot = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = getelementptr {}, ptr %v{}, i64 {}",
            slot, ZVAL, fptr, field
        );
        let r = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", r, ZVAL, slot);
        format!("%v{}", r)
    }

    fn load_enum_ids(&mut self, vp: &str) -> (String, String) {
        let cv = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", cv, ZVAL, vp);
        let p = self.fresh();
        let _ = writeln!(self.out, "  %v{} = extractvalue {} %v{}, 1", p, ZVAL, cv);
        let pp = self.fresh();
        let _ = writeln!(self.out, "  %v{} = inttoptr i64 %v{} to ptr", pp, p);
        let eid = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load i64, ptr %v{}, align 8", eid, pp);
        let evar = self.fresh();
        let vp1 = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = getelementptr %ZEnumT, ptr %v{}, i32 0, i32 1",
            vp1, pp
        );
        let _ = writeln!(self.out, "  %v{} = load i64, ptr %v{}, align 8", evar, vp1);
        (format!("%v{}", eid), format!("%v{}", evar))
    }

    /// vp = alloca ptr to zval (enum). Returns SSA ptr to payload[i].
    fn enum_payload_ptr(&mut self, vp: &str, idx: usize) -> String {
        let cv = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr {}", cv, ZVAL, vp);
        let p = self.fresh();
        let _ = writeln!(self.out, "  %v{} = extractvalue {} %v{}, 1", p, ZVAL, cv);
        let pp = self.fresh();
        let _ = writeln!(self.out, "  %v{} = inttoptr i64 %v{} to ptr", pp, p);
        let pp2 = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = getelementptr %ZEnumT, ptr %v{}, i32 0, i32 3",
            pp2, pp
        );
        let payload = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load ptr, ptr %v{}", payload, pp2);
        let slot = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = getelementptr {}, ptr %v{}, i64 {}",
            slot, ZVAL, payload, idx
        );
        format!("%v{}", slot)
    }

    // ---------------- statements ----------------

    fn exec_stmt(&mut self, st: &TStmt) {
        match &st.kind {
            TStmtKind::Let { init, slot, .. } => {
                if let Some(i) = init {
                    let v = self.expr(i);
                    let _ = writeln!(self.out, "  store {} {}, ptr %slot.{}", ZVAL, v, slot);
                } else {
                    let _ = writeln!(
                        self.out,
                        "  store {} zeroinitializer, ptr %slot.{}",
                        ZVAL, slot
                    );
                }
            }
            TStmtKind::Assign { target, op, value } => self.exec_assign(target, op.as_ref(), value),
            TStmtKind::Expr(e) => {
                let v = self.expr(e);
                self.last_expr = Some(v);
            }
            TStmtKind::Return(v) => {
                let r = match v {
                    Some(e) => self.expr(e),
                    None => self.zero_zval(),
                };
                let _ = writeln!(self.out, "  ret {} {}", ZVAL, r);
                self.term = true;
            }
            TStmtKind::Break => {
                if let Some(Some(l)) = self.break_lbl.last() {
                    let _ = writeln!(self.out, "  br label %{}", l);
                    self.term = true;
                }
            }
            TStmtKind::Continue => {
                if let Some(Some(l)) = self.cont_lbl.last() {
                    let _ = writeln!(self.out, "  br label %{}", l);
                    self.term = true;
                }
            }
            TStmtKind::If { cond, then, else_ } => self.exec_if(cond, then, else_.as_ref()),
            TStmtKind::While { cond, body } => self.exec_while(cond, body),
            TStmtKind::For {
                var_slot,
                iter,
                body,
                ..
            } => self.exec_for(*var_slot, iter, body),
            TStmtKind::Loop { body } => {
                let start = self.label();
                let end = self.label();
                let _ = writeln!(self.out, "  br label %{}", start);
                let _ = writeln!(self.out, "{}:", start);
                self.break_lbl.push(Some(end.clone()));
                self.cont_lbl.push(Some(start.clone()));
                self.defer_stack.push(Vec::new());
                self.exec_block(body);
                self.run_defers();
                self.defer_stack.pop();
                let body_dead = self.term;
                self.term = false;
                if !body_dead {
                    let _ = writeln!(self.out, "  br label %{}", start);
                }
                let _ = writeln!(self.out, "{}:", end);
                self.break_lbl.pop();
                self.cont_lbl.pop();
            }
            TStmtKind::Match {
                scrutinee, arms, ..
            } => {
                if !arms.is_empty() {
                    self.exec_match(scrutinee, arms, None);
                } else {
                    let _ = self.expr(scrutinee);
                }
            }
            TStmtKind::Block(b) => {
                self.defer_stack.push(Vec::new());
                self.exec_block(b);
                self.run_defers();
                self.defer_stack.pop();
            }
            TStmtKind::Defer(e) => {
                self.defer_stack.last_mut().unwrap().push(e.clone());
            }
        }
    }

    fn exec_block(&mut self, b: &TBlock) {
        for st in &b.stmts {
            if self.term {
                break;
            }
            self.exec_stmt(st);
        }
    }

    fn run_defers(&mut self) {
        let defs = self.defer_stack.last().cloned().unwrap_or_default();
        for d in defs.iter().rev() {
            let _ = self.expr(d);
        }
    }

    fn exec_assign(&mut self, target: &TExpr, op: Option<&BinOp>, value: &TExpr) {
        match &target.kind {
            TExprKind::Var { slot, .. } => {
                let v = self.expr(value);
                let stored = if let Some(o) = op {
                    let cur = self.expr(target);
                    self.binop_call(o, &cur, &v)
                } else {
                    v
                };
                let _ = writeln!(self.out, "  store {} {}, ptr %slot.{}", ZVAL, stored, slot);
            }
            TExprKind::Index { recv, index } => {
                let c = self.expr(recv);
                let i = self.expr(index);
                let v = self.expr(value);
                let vv = if let Some(o) = op {
                    let cur = self.fresh();
                    let _ = writeln!(
                        self.out,
                        "  %v{} = call {} @zrt_index({} {}, {} {})",
                        cur, ZVAL, ZVAL, c, ZVAL, i
                    );
                    self.binop_call(o, &format!("%v{}", cur), &v)
                } else {
                    v
                };
                let _ = writeln!(
                    self.out,
                    "  call void @zrt_index_set({} {}, {} {}, {} {})",
                    ZVAL, c, ZVAL, i, ZVAL, vv
                );
            }
            TExprKind::Field { recv, field, .. } => {
                let base = self.expr(recv);
                let v = self.expr(value);
                let vv = if let Some(o) = op {
                    let cur = self.field_read(&base, *field);
                    self.binop_call(o, &cur, &v)
                } else {
                    v
                };
                // write via alloca ptr trick: field_write expects base SSA zval
                let p = self.fresh();
                let _ = writeln!(self.out, "  %v{} = extractvalue {} {}, 1", p, ZVAL, base);
                let pp = self.fresh();
                let _ = writeln!(self.out, "  %v{} = inttoptr i64 %v{} to ptr", pp, p);
                let fp = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = getelementptr %ZStructT, ptr %v{}, i32 0, i32 2",
                    fp, pp
                );
                let fptr = self.fresh();
                let _ = writeln!(self.out, "  %v{} = load ptr, ptr %v{}", fptr, fp);
                let slot = self.fresh();
                let _ = writeln!(
                    self.out,
                    "  %v{} = getelementptr {}, ptr %v{}, i64 {}",
                    slot, ZVAL, fptr, field
                );
                let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, vv, slot);
            }
            _ => {
                let _ = self.expr(value);
            }
        }
    }

    fn exec_if(&mut self, cond: &TExpr, then: &TBlock, else_: Option<&TElse>) {
        let c = self.expr(cond);
        let cv = self.fresh();
        let _ = writeln!(self.out, "  %v{} = call i1 @zrt_truthy({} {})", cv, ZVAL, c);
        let lt = self.label();
        let le = self.label();
        let lj = self.label();
        let _ = writeln!(self.out, "  br i1 %v{}, label %{}, label %{}", cv, lt, le);
        let _ = writeln!(self.out, "{}:", lt);
        self.defer_stack.push(Vec::new());
        self.exec_block(then);
        self.run_defers();
        self.defer_stack.pop();
        let then_dead = self.term;
        self.term = false;
        if !then_dead {
            let _ = writeln!(self.out, "  br label %{}", lj);
        }
        let _ = writeln!(self.out, "{}:", le);
        match else_ {
            Some(TElse::Block(b)) => {
                self.defer_stack.push(Vec::new());
                self.exec_block(b);
                self.run_defers();
                self.defer_stack.pop();
            }
            Some(TElse::If(inner)) => self.exec_stmt(inner),
            None => {}
        }
        let else_dead = self.term;
        self.term = false;
        if !else_dead {
            let _ = writeln!(self.out, "  br label %{}", lj);
        }
        let _ = writeln!(self.out, "{}:", lj);
        self.term = then_dead && else_dead;
    }

    fn exec_while(&mut self, cond: &TExpr, body: &TBlock) {
        let lc = self.label();
        let lb = self.label();
        let li = self.label();
        let le = self.label();
        let _ = writeln!(self.out, "  br label %{}", lc);
        let _ = writeln!(self.out, "{}:", lc);
        let c = self.expr(cond);
        let cv = self.fresh();
        let _ = writeln!(self.out, "  %v{} = call i1 @zrt_truthy({} {})", cv, ZVAL, c);
        let _ = writeln!(self.out, "  br i1 %v{}, label %{}, label %{}", cv, lb, le);
        let _ = writeln!(self.out, "{}:", lb);
        self.break_lbl.push(Some(le.clone()));
        self.cont_lbl.push(Some(lc.clone()));
        self.defer_stack.push(Vec::new());
        self.exec_block(body);
        self.run_defers();
        self.defer_stack.pop();
        let body_dead = self.term;
        self.term = false;
        if !body_dead {
            let _ = writeln!(self.out, "  br label %{}", lc);
        }
        let _ = writeln!(self.out, "{}:", le);
        self.break_lbl.pop();
        self.cont_lbl.pop();
    }

    fn exec_for(&mut self, var_slot: u32, iter: &TExpr, body: &TBlock) {
        let it = self.expr(iter);
        let iter_val = if matches!(iter.ty, Type::Str) {
            let r = self.fresh();
            let _ = writeln!(
                self.out,
                "  %v{} = call {} @zrt_str_chars({} {})",
                r, ZVAL, ZVAL, it
            );
            format!("%v{}", r)
        } else {
            it
        };
        let it_slot = self.fresh();
        let _ = writeln!(self.out, "  %v{} = alloca {}", it_slot, ZVAL);
        let _ = writeln!(self.out, "  store {} {}, ptr %v{}", ZVAL, iter_val, it_slot);
        let islot = self.fresh();
        let _ = writeln!(self.out, "  %v{} = alloca i64", islot);
        let _ = writeln!(self.out, "  store i64 0, ptr %v{}", islot);
        let lc = self.label();
        let lb = self.label();
        let li = self.label();
        let le = self.label();
        let _ = writeln!(self.out, "  br label %{}", lc);
        let _ = writeln!(self.out, "{}:", lc);
        let iv = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load i64, ptr %v{}", iv, islot);
        let itl = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", itl, ZVAL, it_slot);
        let len = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = call i64 @zrt_arr_len({} {})",
            len,
            ZVAL,
            &format!("%v{}", itl)
        );
        let cmp = self.fresh();
        let _ = writeln!(self.out, "  %v{} = icmp slt i64 %v{}, %v{}", cmp, iv, len);
        let _ = writeln!(self.out, "  br i1 %v{}, label %{}, label %{}", cmp, lb, le);
        let _ = writeln!(self.out, "{}:", lb);
        let idxz = self.zval_const(tag::INT, &format!("i64 %v{}", iv));
        let item = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = call {} @zrt_index({} {}, {} {})",
            item,
            ZVAL,
            ZVAL,
            &format!("%v{}", itl),
            ZVAL,
            idxz
        );
        let _ = writeln!(
            self.out,
            "  store {} %v{}, ptr %slot.{}",
            ZVAL, item, var_slot
        );
        self.break_lbl.push(Some(le.clone()));
        // `continue` must run the increment — it targets li, not the
        // loop-condition label lc (which would skip the increment and
        // loop forever)
        self.cont_lbl.push(Some(li.clone()));
        self.defer_stack.push(Vec::new());
        self.exec_block(body);
        self.run_defers();
        self.defer_stack.pop();
        let body_dead = self.term;
        self.term = false;
        if !body_dead {
            // connect the body's final block to the increment block
            let _ = writeln!(self.out, "  br label %{}", li);
        }
        // increment block — reached by fallthrough/br or `continue`;
        // dead code when every body path terminated
        let _ = writeln!(self.out, "{}:", li);
        let iv2 = self.fresh();
        let _ = writeln!(self.out, "  %v{} = load i64, ptr %v{}", iv2, islot);
        let iv3 = self.fresh();
        let _ = writeln!(self.out, "  %v{} = add i64 %v{}, 1", iv3, iv2);
        let _ = writeln!(self.out, "  store i64 %v{}, ptr %v{}", iv3, islot);
        let _ = writeln!(self.out, "  br label %{}", lc);
        let _ = writeln!(self.out, "{}:", le);
        self.break_lbl.pop();
        self.cont_lbl.pop();
    }

    // ---------------- binops ----------------

    fn binop_call(&mut self, op: &BinOp, l: &str, r: &str) -> String {
        let f = match op {
            BinOp::Add => "zrt_add",
            BinOp::Sub => "zrt_sub",
            BinOp::Mul => "zrt_mul",
            BinOp::Div => "zrt_div",
            BinOp::Mod => "zrt_mod",
            BinOp::Eq => "zrt_eq",
            BinOp::NotEq => "zrt_ne",
            BinOp::Lt => "zrt_lt",
            BinOp::LtEq => "zrt_le",
            BinOp::Gt => "zrt_gt",
            BinOp::GtEq => "zrt_ge",
            BinOp::BitAnd => "zrt_band",
            BinOp::BitOr => "zrt_bor",
            BinOp::BitXor => "zrt_bxor",
            BinOp::Shl => "zrt_shl",
            BinOp::Shr => "zrt_shr",
            BinOp::NullCoalesce => "zrt_add",
            BinOp::Is => "zrt_eq",
            BinOp::IsNot => "zrt_ne",
            _ => "zrt_add",
        };
        let v = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{} = call {} @{}({} {}, {} {})",
            v, ZVAL, f, ZVAL, l, ZVAL, r
        );
        format!("%v{}", v)
    }

    // ---------------- misc emitters ----------------

    fn zval_const(&mut self, t: i32, payload: &str) -> String {
        // payload like "i64 42" or "%v3"(i64) — we always treat as i64
        let pbits: Vec<&str> = payload.splitn(2, ' ').collect();
        let (pty, pop) = if pbits.len() == 2 && pbits[0].starts_with("i") {
            (pbits[0], pbits[1])
        } else {
            ("i64", payload)
        };
        let a = self.fresh();
        let _ = writeln!(
            self.out,
            "  %v{}.0 = insertvalue {} zeroinitializer, i64 {}, 0",
            a, ZVAL, t as i64
        );
        let _ = writeln!(
            self.out,
            "  %v{}.1 = insertvalue {} %v{}.0, {} {}, 1",
            a, ZVAL, a, pty, pop
        );
        format!("%v{}.1", a)
    }

    fn zero_zval(&mut self) -> String {
        self.zval_const(tag::VOID, "i64 0")
    }

    fn emit_trampoline(&mut self, fi: usize) {
        let (tname, fname, nargs, ncap) = {
            let f = &self.funcs[fi];
            (
                format!("__tramp_{}", f.name),
                f.name.clone(),
                f.tf.params.len() - f.tf.n_captures as usize,
                f.tf.n_captures as usize,
            )
        };
        self.out.push_str(&format!(
            "define {} @{}(i64 %argc, ptr %argv, ptr %env) {{\n  entry:\n",
            ZVAL, tname
        ));
        let mut argnames: Vec<String> = Vec::new();
        if ncap > 0 {
            argnames.push("ptr %env".to_string());
        }
        for i in 0..nargs {
            let gp = self.fresh();
            let _ = writeln!(
                self.out,
                "  %v{} = getelementptr {}, ptr %argv, i64 {}",
                gp, ZVAL, i
            );
            let av = self.fresh();
            let _ = writeln!(self.out, "  %v{} = load {}, ptr %v{}", av, ZVAL, gp);
            argnames.push(format!("{} %v{}", ZVAL, av));
        }
        let arglist = argnames.join(", ");
        let r = self.fresh();
        if arglist.is_empty() {
            let _ = writeln!(self.out, "  %v{} = call {} @{}()", r, ZVAL, fname);
        } else {
            let _ = writeln!(
                self.out,
                "  %v{} = call {} @{}({})",
                r, ZVAL, fname, arglist
            );
        }
        let _ = writeln!(self.out, "  ret {} %v{}", ZVAL, r);
        self.out.push_str("}\n\n");
    }

    fn emit_const_init(&mut self) {
        if self.consts.is_empty() {
            return;
        }
        self.out
            .push_str("define void @__zconst_init() {\n  entry:\n");
        for (mi, name, expr) in self.consts.clone() {
            // NOTE: expr() uses self.out — currently inside init fn. But expr may
            // reference Global consts -> loads globals (possibly not yet init).
            let v = self.expr(&expr);
            let g = self
                .const_globals
                .get(&(mi, name))
                .cloned()
                .unwrap_or_default();
            let _ = writeln!(self.out, "  store {} {}, ptr {}", ZVAL, v, g);
        }
        self.out.push_str("  ret void\n}\n\n");
    }

    fn emit_c_main(&mut self) {
        let entry_name = self.prog.modules[self.prog.entry].name.clone();
        let main_idx = self.funcs.iter().position(|f| {
            f.tf.name == "main"
                && f.tf.params.is_empty()
                && f.tf.module < self.prog.modules.len()
                && self.prog.modules[f.tf.module].name == entry_name
        });
        self.out.push_str("define i32 @main() {\n  entry:\n");
        if !self.consts.is_empty() {
            self.out.push_str("  call void @__zconst_init()\n");
        }
        match main_idx {
            Some(mi) => {
                let fname = self.funcs[mi].name.clone();
                self.out
                    .push_str(&format!("  %r = call {} @{}()\n", ZVAL, fname));
                let p = self.fresh();
                let _ = writeln!(self.out, "  %v{} = extractvalue {} %r, 1", p, ZVAL);
                let _ = writeln!(self.out, "  %i = trunc i64 %v{} to i32", p);
                self.out.push_str("  ret i32 %i\n}\n\n");
            }
            None => {
                self.out.push_str("  ret i32 0\n}\n\n");
            }
        }
    }

    // ---------------- helpers ----------------

    fn fresh(&mut self) -> u32 {
        self.n += 1;
        self.n
    }

    fn label(&mut self) -> String {
        self.lbl += 1;
        format!("L{}", self.lbl)
    }
}

const OPT_SENT_I64: i64 = u32::MAX as i64;
const RES_SENT_I64: i64 = (u32::MAX - 1) as i64;

fn llvm_name(full: &str, module: usize, name: &str) -> String {
    let base = if full.is_empty() {
        format!("m{}_{}", module, name)
    } else {
        full.to_string()
    };
    let s: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.chars()
        .next()
        .map(|c| c.is_ascii_digit())
        .unwrap_or(false)
    {
        format!("f_{}", s)
    } else {
        s
    }
}

fn llvm_cstr(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'"' => out.push_str("\\22"),
            b'\\' => out.push_str("\\5C"),
            0x20..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{:02X}", b);
            }
        }
    }
    out
}

const RUNTIME_DECLS: &str = r#"; ---- Zedora runtime declarations ----
declare %zval @zrt_void()
declare %zval @zrt_bool(i64)
declare %zval @zrt_char(i64)
declare %zval @zrt_int(i64)
declare %zval @zrt_double(double)
declare %zval @zrt_null()
declare %zval @zrt_str_new_len(ptr, i64)
declare %zval @zrt_str_concat(%zval, %zval)
declare %zval @zrt_str_from_val(%zval)
declare %zval @zrt_cast(%zval, i64)
declare i64 @zrt_str_len(%zval)
declare i64 @zrt_str_eq(%zval, %zval)
declare i64 @zrt_strcmp(%zval, %zval)
declare %zval @zrt_array_new()
declare %zval @zrt_array_with_cap(i64)
declare void @zrt_arr_push(ptr, %zval)
declare i64 @zrt_arr_len(%zval)
declare i64 @zrt_len(%zval)
declare %zval @zrt_index(%zval, %zval)
declare void @zrt_index_set(%zval, %zval, %zval)
declare %zval @zrt_arr_pop(%zval)
declare %zval @zrt_contains(%zval, %zval)
declare %zval @zrt_starts_with(%zval, %zval)
declare %zval @zrt_ends_with(%zval, %zval)
declare %zval @zrt_str_chars(%zval)
declare %zval @zrt_str_contains(%zval, %zval)
declare %zval @zrt_str_upper(%zval)
declare %zval @zrt_str_lower(%zval)
declare %zval @zrt_str_trim(%zval)
declare %zval @zrt_slice(%zval, %zval, %zval, i64)
declare %zval @zrt_str_repeat(%zval, i64)
declare %zval @zrt_char_upper(%zval)
declare %zval @zrt_char_lower(%zval)
declare %zval @zrt_char_is(%zval, i64)
declare %zval @zrt_is_variant(%zval, i64, i64)
declare %zval @zrt_unwrap(%zval)
declare %zval @zrt_unwrap_or(%zval, %zval)
declare %zval @zrt_dyn_method(%zval, %zval, ptr, i64)
declare %zval @zrt_spawn(%zval)
declare %zval @zrt_join(%zval)
declare void @zrt_sleep(i64)
declare %zval @zrt_chan_new(i64)
declare void @zrt_chan_send(%zval, %zval)
declare %zval @zrt_chan_recv(%zval)
declare %zval @zrt_chan_try_recv(%zval)
declare void @zrt_chan_close(%zval)
declare %zval @zrt_mutex_new()
declare void @zrt_mutex_acquire(%zval)
declare void @zrt_mutex_release(%zval)
declare i64 @zrt_mutex_try_acquire(%zval)
declare %zval @zrt_struct_new(i64, i64)
declare %zval @zrt_enum_new(i64, i64, i64)
declare %zval @zrt_tuple_new(i64)
declare %zval @zrt_range(i64, i64, i64)
declare %zval @zrt_func(i64)
declare %zval @zrt_func_env(i64, ptr, i64)
declare %zval @zrt_invoke(%zval, ptr, i64)
declare %zval @zrt_add(%zval, %zval)
declare %zval @zrt_sub(%zval, %zval)
declare %zval @zrt_mul(%zval, %zval)
declare %zval @zrt_div(%zval, %zval)
declare %zval @zrt_mod(%zval, %zval)
declare %zval @zrt_neg(%zval)
declare %zval @zrt_bnot(%zval)
declare %zval @zrt_not(%zval)
declare %zval @zrt_eq(%zval, %zval)
declare %zval @zrt_ne(%zval, %zval)
declare %zval @zrt_lt(%zval, %zval)
declare %zval @zrt_le(%zval, %zval)
declare %zval @zrt_gt(%zval, %zval)
declare %zval @zrt_ge(%zval, %zval)
declare %zval @zrt_band(%zval, %zval)
declare %zval @zrt_bor(%zval, %zval)
declare %zval @zrt_bxor(%zval, %zval)
declare %zval @zrt_shl(%zval, %zval)
declare %zval @zrt_shr(%zval, %zval)
declare i1 @zrt_truthy(%zval)
declare i64 @zrt_is_int(%zval)
declare i64 @zrt_is_float(%zval)
declare void @zrt_print(%zval)
declare void @zrt_println(%zval)
declare void @zrt_eprint(%zval)
declare void @zrt_eprintln(%zval)
declare void @zrt_newline()
declare void @zrt_enewline()
declare %zval @zrt_read_line()
declare void @zrt_exit(i64)
declare void @zrt_assert(%zval, %zval)
declare %zval @zrt_typeof(%zval)
declare void @zrt_panic_val(%zval)
declare void @zrt_panic(ptr)
"#;
