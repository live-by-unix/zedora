//! Tree-walking interpreter for Zedora (`zedora run`, `zedora test`).
//!
//! Values mirror the native runtime's semantics: scalars inline, aggregates
//! reference-shared through `Rc<RefCell<..>>`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, Write};
use std::rc::Rc;

use zast::{BinOp, UnOp};
use zsem::*;

// Option/Result sentinel enum ids (must match zsem call_expr).
pub const OPT_ID: u32 = u32::MAX;
pub const RES_ID: u32 = u32::MAX - 1;

#[derive(Clone, Debug)]
pub enum V {
    Void,
    Bool(bool),
    Char(char),
    Int(i64),
    F32(f32),
    F64(f64),
    Str(Rc<String>),
    Arr(Rc<RefCell<Vec<V>>>),
    Strukt(Rc<RefCell<StructV>>),
    En(Rc<RefCell<EnumV>>),
    Tup(Rc<RefCell<Vec<V>>>),
    /// function value: funcs index + captured environment (None = plain
    /// func). The env is shared mutable state — writes to captured vars
    /// inside the closure persist across calls.
    Func(usize, Option<Rc<RefCell<Vec<V>>>>),
    /// channel: FIFO queue; `cap == 0` means unbounded. The interpreter is
    /// single-threaded so sends never block — a full bounded channel panics.
    Chan(Rc<RefCell<ChanV>>),
    /// mutex: cooperative lock flag (eager tasks share the Rc).
    Mutex(Rc<RefCell<MutexV>>),
    Null,
}

#[derive(Debug)]
pub struct ChanV {
    pub buf: std::collections::VecDeque<V>,
    /// 0 = unbounded; >0 = bounded capacity.
    pub cap: usize,
    pub closed: bool,
}

#[derive(Debug)]
pub struct MutexV {
    pub locked: bool,
}

#[derive(Clone, Debug)]
pub struct StructV {
    pub type_id: u32,
    pub fields: Vec<V>,
}

#[derive(Clone, Debug)]
pub struct EnumV {
    pub enum_id: u32,
    pub variant: usize,
    pub payload: Vec<V>,
}

impl V {
    fn truthy(&self) -> bool {
        match self {
            V::Void | V::Null => false,
            V::Bool(b) => *b,
            V::Char(c) => *c != '\0',
            V::Int(i) => *i != 0,
            V::F32(f) => *f != 0.0,
            V::F64(f) => *f != 0.0,
            V::Str(s) => !s.is_empty(),
            _ => true,
        }
    }
    fn to_f64(&self) -> f64 {
        match self {
            V::Int(i) => *i as f64,
            V::F32(f) => *f as f64,
            V::F64(f) => *f,
            V::Bool(b) => {
                if *b {
                    1.0
                } else {
                    0.0
                }
            }
            V::Char(c) => *c as u32 as f64,
            _ => 0.0,
        }
    }
    fn to_i64(&self) -> i64 {
        match self {
            V::Int(i) => *i,
            V::F32(f) => *f as i64,
            V::F64(f) => *f as i64,
            V::Bool(b) => {
                if *b {
                    1
                } else {
                    0
                }
            }
            V::Char(c) => *c as u32 as i64,
            _ => 0,
        }
    }
    fn is_float(&self) -> bool {
        matches!(self, V::F32(_) | V::F64(_))
    }
    fn is_num(&self) -> bool {
        matches!(
            self,
            V::Int(_) | V::F32(_) | V::F64(_) | V::Bool(_) | V::Char(_)
        )
    }
}

fn opt_some(v: &V) -> V {
    V::En(Rc::new(RefCell::new(EnumV {
        enum_id: OPT_ID,
        variant: 0,
        payload: vec![v.clone()],
    })))
}
fn opt_none() -> V {
    V::En(Rc::new(RefCell::new(EnumV {
        enum_id: OPT_ID,
        variant: 1,
        payload: vec![],
    })))
}
fn vstr(s: impl Into<String>) -> V {
    V::Str(Rc::new(s.into()))
}

fn stringify(v: &V) -> String {
    match v {
        V::Void => "void".into(),
        V::Bool(b) => b.to_string(),
        V::Char(c) => c.to_string(),
        V::Int(i) => i.to_string(),
        V::F32(f) => fmt_float(*f as f64, true),
        V::F64(f) => fmt_float(*f, false),
        V::Str(s) => (**s).clone(),
        V::Null => "null".into(),
        V::Arr(a) => {
            let items: Vec<String> = a.borrow().iter().map(stringify).collect();
            format!("[{}]", items.join(", "))
        }
        V::Tup(t) => {
            let items: Vec<String> = t.borrow().iter().map(stringify).collect();
            format!("({})", items.join(", "))
        }
        V::Strukt(s) => {
            let s = s.borrow();
            let items: Vec<String> = s.fields.iter().map(stringify).collect();
            format!("Struct#{}{{{}}}", s.type_id, items.join(", "))
        }
        V::En(e) => {
            let e = e.borrow();
            let items: Vec<String> = e.payload.iter().map(stringify).collect();
            // Option/Result sentinels print as Some(x)/None/Ok(x)/Err(e)
            if e.enum_id == OPT_ID {
                return if e.variant == 1 {
                    "None".into()
                } else {
                    format!("Some({})", items.join(", "))
                };
            }
            if e.enum_id == RES_ID {
                return if e.variant == 1 {
                    format!("Err({})", items.join(", "))
                } else {
                    format!("Ok({})", items.join(", "))
                };
            }
            format!("Enum#{}.V{}({})", e.enum_id, e.variant, items.join(", "))
        }
        V::Func(..) => "<function>".into(),
        V::Chan(_) => "<channel>".into(),
        V::Mutex(_) => "<mutex>".into(),
    }
}

/// i64 conversion for casts — parses strings like `strtoll`.
fn cast_i64(v: &V) -> i64 {
    if let V::Str(s) = v {
        let t = s.trim_start();
        let (sign, rest) = if let Some(r) = t.strip_prefix('-') {
            (-1i64, r)
        } else {
            (1i64, t.strip_prefix('+').unwrap_or(t))
        };
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        return sign * digits.parse::<i64>().unwrap_or(0);
    }
    v.to_i64()
}

/// `x as T` — numeric/bool/char/string conversions.
fn cast_val(v: V, ty: &Type) -> V {
    match ty {
        Type::Bool => V::Bool(v.truthy()),
        Type::Char => match char::from_u32((v.to_i64() as u64 & 0x10FFFF) as u32) {
            Some(c) => V::Char(c),
            None => V::Char('\0'),
        },
        Type::Str => vstr(stringify(&v)),
        Type::Float => V::F32(v.to_f64() as f32),
        Type::Double => V::F64(v.to_f64()),
        Type::Int | Type::I64 | Type::I128 | Type::U64 | Type::U128 => V::Int(cast_i64(&v)),
        Type::I8 => V::Int(cast_i64(&v) as i8 as i64),
        Type::I16 => V::Int(cast_i64(&v) as i16 as i64),
        Type::I32 => V::Int(cast_i64(&v) as i32 as i64),
        Type::U8 => V::Int(cast_i64(&v) as u8 as i64),
        Type::U16 => V::Int(cast_i64(&v) as u16 as i64),
        Type::U32 => V::Int(cast_i64(&v) as u32 as i64),
        _ => v,
    }
}

fn fmt_float(f: f64, is_f32: bool) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f < 0.0 { "-inf".into() } else { "inf".into() };
    }
    if is_f32 {
        format!("{:.9}", f as f32)
    } else {
        format!("{:.17}", f)
    }
    .trim_end_matches('0')
    .trim_end_matches('.')
    .to_string()
}

#[derive(Debug)]
enum Flow {
    Normal,
    Ret(V),
    Break,
    Cont,
    /// `?` propagation — carries the value to return from the function.
    Propagate(V),
}

pub struct Vm<'p> {
    prog: &'p TProgram,
    /// (module_idx, item_idx) -> &TFunc plus synthetic funcs appended
    funcs: Vec<&'p TFunc>,
    /// sig_index -> funcs index
    sig_to_func: HashMap<usize, usize>,
    scopes: Vec<HashMap<String, V>>,
    /// value of the most recently evaluated expression statement
    last_ret: V,
    /// pending `?` propagation value
    propagate: Option<V>,
    /// non-local flow (return/break/continue) raised inside a block
    /// *expression* — picked up by the enclosing exec_block
    expr_flow: Option<Flow>,
    /// index into `funcs` where synthetic (closure) funcs begin
    syn_base: usize,
    /// completed spawn() results, keyed by task id (interpreter executes
    /// spawned tasks eagerly — values are Rc-shared and cannot cross threads)
    tasks: HashMap<i64, V>,
    next_task: i64,
    pub output: String,
    pub had_error: Option<String>,
}

impl<'p> Vm<'p> {
    pub fn new(prog: &'p TProgram) -> Self {
        let mut funcs: Vec<&TFunc> = Vec::new();
        let mut sig_to_func = HashMap::new();
        for m in &prog.modules {
            for it in &m.items {
                if let TItem::Func(f) = it {
                    sig_to_func.insert(f.sig_index, funcs.len());
                    funcs.push(f);
                }
            }
        }
        let syn_base = funcs.len();
        for f in &prog.synthetic_funcs {
            sig_to_func.insert(f.sig_index, funcs.len());
            funcs.push(f);
        }
        Vm {
            prog,
            funcs,
            sig_to_func,
            scopes: vec![HashMap::new()],
            last_ret: V::Void,
            propagate: None,
            expr_flow: None,
            syn_base,
            tasks: HashMap::new(),
            next_task: 0,
            output: String::new(),
            had_error: None,
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }
    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn declare(&mut self, name: &str, v: V) {
        self.scopes.last_mut().unwrap().insert(name.to_string(), v);
    }
    fn lookup(&self, name: &str) -> Option<V> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    /// Run `main` (or the named function) to completion.
    pub fn run_main(&mut self) -> i32 {
        // find main in entry module
        let entry = &self.prog.modules[self.prog.entry];
        let main_idx = entry
            .items
            .iter()
            .position(|it| matches!(it, TItem::Func(f) if f.name == "main"));
        let fi = match main_idx {
            Some(i) => match &entry.items[i] {
                TItem::Func(f) => f,
                _ => unreachable!(),
            },
            None => {
                eprintln!("error: no `func main` found in entry module");
                return 1;
            }
        };
        let args: Vec<V> = std::env::args().skip(1).map(|a| vstr(a)).collect();
        match self.call_tfunc(fi, &args, None) {
            Flow::Ret(v) => {
                // only honor an integer exit code when main declares a return type
                let declared = !matches!(fi.ret, zsem::Type::Void);
                if declared {
                    if let V::Int(i) = v {
                        i as i32
                    } else {
                        0
                    }
                } else {
                    0
                }
            }
            Flow::Normal => 0,
            Flow::Propagate(v) => {
                eprintln!("error: uncaught error value: {}", stringify(&v));
                1
            }
            _ => 0,
        }
    }

    fn call_tfunc(&mut self, f: &TFunc, args: &[V], env: Option<Rc<RefCell<Vec<V>>>>) -> Flow {
        self.push_scope();
        for (p, a) in f.params.iter().zip(args.iter()) {
            self.declare(&p.name, a.clone());
        }
        // pad missing args with void
        for p in f.params.iter().skip(args.len()) {
            self.declare(&p.name, V::Void);
        }
        self.last_ret = V::Void;
        let flow = self.exec_block(&f.body);
        // write mutated captures back into the closure's persistent env
        // (capture params are the leading n_captures params)
        if let Some(rc) = env {
            if f.n_captures > 0 {
                let mut borrowed = rc.borrow_mut();
                for i in 0..f.n_captures as usize {
                    if let Some(p) = f.params.get(i) {
                        let v = self.lookup(&p.name).unwrap_or(V::Void);
                        if let Some(slot) = borrowed.get_mut(i) {
                            *slot = v;
                        }
                    }
                }
            }
        }
        self.pop_scope();
        if let Some(p) = self.propagate.take() {
            return Flow::Ret(p);
        }
        match flow {
            Flow::Normal => Flow::Ret(std::mem::replace(&mut self.last_ret, V::Void)),
            other => other,
        }
    }

    fn exec_block(&mut self, b: &TBlock) -> Flow {
        self.push_scope();
        for s in &b.stmts {
            match self.exec_stmt(s) {
                Flow::Normal => {}
                f => {
                    self.pop_scope();
                    return f;
                }
            }
            if self.propagate.is_some() {
                self.pop_scope();
                return Flow::Normal;
            }
            if let Some(f) = self.expr_flow.take() {
                self.pop_scope();
                return f;
            }
        }
        self.pop_scope();
        Flow::Normal
    }

    fn exec_stmt(&mut self, s: &TStmt) -> Flow {
        match &s.kind {
            TStmtKind::Let {
                name,
                init,
                is_const: _,
                ..
            } => {
                let v = match init {
                    Some(e) => self.expr(e),
                    None => V::Void,
                };
                self.declare(name, v);
                Flow::Normal
            }
            TStmtKind::Assign { target, op, value } => {
                let v = self.expr(value);
                let assigned = if let Some(op) = op {
                    let base = match op {
                        BinOp::AddAssign => BinOp::Add,
                        BinOp::SubAssign => BinOp::Sub,
                        BinOp::MulAssign => BinOp::Mul,
                        BinOp::DivAssign => BinOp::Div,
                        BinOp::ModAssign => BinOp::Mod,
                        _ => *op,
                    };
                    let cur = self.place_value(target);
                    self.binary_val(base, &cur, &v)
                } else {
                    v
                };
                self.assign_place(target, assigned);
                Flow::Normal
            }
            TStmtKind::Expr(e) => {
                let v = self.expr(e);
                self.last_ret = v;
                Flow::Normal
            }
            TStmtKind::If { cond, then, else_ } => {
                let c = self.expr(cond);
                if c.truthy() {
                    self.exec_block(then)
                } else {
                    match else_ {
                        Some(TElse::Block(b)) => self.exec_block(b),
                        Some(TElse::If(st)) => self.exec_stmt(st),
                        None => Flow::Normal,
                    }
                }
            }
            TStmtKind::While { cond, body } => {
                loop {
                    let c = self.expr(cond);
                    if !c.truthy() {
                        break;
                    }
                    match self.exec_block(body) {
                        Flow::Normal | Flow::Cont => {}
                        Flow::Break => break,
                        f => return f,
                    }
                }
                Flow::Normal
            }
            TStmtKind::For {
                var, iter, body, ..
            } => {
                let it = self.expr(iter);
                let items = self.iter_items(&it);
                for item in items {
                    self.push_scope();
                    self.declare(var, item);
                    match self.exec_block(body) {
                        Flow::Normal | Flow::Cont => {}
                        Flow::Break => {
                            self.pop_scope();
                            break;
                        }
                        f => {
                            self.pop_scope();
                            return f;
                        }
                    }
                    self.pop_scope();
                }
                Flow::Normal
            }
            TStmtKind::Loop { body } => {
                loop {
                    match self.exec_block(body) {
                        Flow::Normal | Flow::Cont => {}
                        Flow::Break => break,
                        f => return f,
                    }
                }
                Flow::Normal
            }
            TStmtKind::Return(e) => {
                let v = match e {
                    Some(x) => self.expr(x),
                    None => V::Void,
                };
                Flow::Ret(v)
            }
            TStmtKind::Break => Flow::Break,
            TStmtKind::Continue => Flow::Cont,
            TStmtKind::Match {
                scrutinee, arms, ..
            } => {
                let sc = self.expr(scrutinee);
                for arm in arms {
                    self.push_scope();
                    let matched = self.match_pat(&arm.pat, &sc);
                    if matched.is_some() {
                        let guard_ok = match &arm.guard {
                            Some(g) => self.expr(g).truthy(),
                            None => true,
                        };
                        if guard_ok {
                            let f = self.exec_block(&arm.body);
                            self.pop_scope();
                            return f;
                        }
                    }
                    self.pop_scope();
                }
                Flow::Normal
            }
            TStmtKind::Block(b) => self.exec_block(b),
            TStmtKind::Defer(_) => Flow::Normal, // defer unsupported in interpreter v1
        }
    }

    fn iter_items(&self, v: &V) -> Vec<V> {
        match v {
            V::Arr(a) => a.borrow().clone(),
            V::Str(s) => s.chars().map(V::Char).collect(),
            V::Tup(t) => t.borrow().clone(),
            _ => vec![],
        }
    }

    // ----- places (assignable locations) -----

    fn place_value(&mut self, e: &TExpr) -> V {
        match &e.kind {
            TExprKind::Var { name, .. } => self.lookup(name).unwrap_or(V::Void),
            TExprKind::Field { recv, field, .. } => {
                let r = self.expr(recv);
                if let V::Strukt(s) = r {
                    s.borrow().fields.get(*field).cloned().unwrap_or(V::Void)
                } else {
                    V::Void
                }
            }
            TExprKind::Index { recv, index } => {
                let r = self.expr(recv);
                let i = self.expr(index);
                index_get(&r, &i)
            }
            _ => self.expr(e),
        }
    }

    fn assign_place(&mut self, e: &TExpr, v: V) {
        match &e.kind {
            TExprKind::Var { name, .. } => {
                // update the nearest existing binding; declare only if new
                for sc in self.scopes.iter_mut().rev() {
                    if sc.contains_key(name) {
                        sc.insert(name.clone(), v.clone());
                        return;
                    }
                }
                self.declare(name, v);
            }
            TExprKind::Field { recv, field, .. } => {
                let r = self.expr(recv);
                if let V::Strukt(s) = r {
                    let mut b = s.borrow_mut();
                    if *field < b.fields.len() {
                        b.fields[*field] = v;
                    }
                }
            }
            TExprKind::Index { recv, index } => {
                let r = self.expr(recv);
                let i = self.expr(index);
                index_set(&r, &i, v);
            }
            _ => {}
        }
    }

    // ----- patterns -----

    /// Returns Some(()) if pattern matches (bindings already declared).
    fn match_pat(&mut self, p: &TPat, v: &V) -> Option<()> {
        match p {
            TPat::Wildcard => Some(()),
            TPat::Lit(l) => {
                let lv = lit_to_v(l);
                if val_eq(&lv, v) {
                    Some(())
                } else {
                    None
                }
            }
            TPat::Bind { name, ty, slot: _ } => {
                self.declare(name, v.clone());
                Some(())
            }
            TPat::Tuple(pats) => {
                let items = match v {
                    V::Tup(t) => t.borrow().clone(),
                    V::Arr(a) => a.borrow().clone(),
                    _ => return None,
                };
                if items.len() != pats.len() {
                    return None;
                }
                for (pat, item) in pats.iter().zip(items.iter()) {
                    self.match_pat(pat, item)?;
                }
                Some(())
            }
            TPat::Struct { id, fields } => {
                if let V::Strukt(s) = v {
                    let sref = s.borrow();
                    if sref.type_id != *id {
                        return None;
                    }
                    for (idx, pat) in fields {
                        self.match_pat(pat, &sref.fields[*idx])?;
                    }
                    Some(())
                } else {
                    None
                }
            }
            TPat::Enum {
                id,
                variant,
                fields,
            } => {
                if let V::En(e) = v {
                    let eref = e.borrow();
                    let want_id: u32 = if *id == OPT_ID_U {
                        OPT_ID
                    } else if *id == RES_ID_U {
                        RES_ID
                    } else {
                        *id
                    };
                    if eref.enum_id != want_id || eref.variant != *variant {
                        return None;
                    }
                    for (i, pat) in fields.iter().enumerate() {
                        self.match_pat(pat, &eref.payload[i])?;
                    }
                    Some(())
                } else {
                    None
                }
            }
            TPat::Or(pats) => {
                for pat in pats {
                    self.push_scope();
                    if self.match_pat(pat, v).is_some() {
                        // keep bindings: merge into current scope
                        if let Some(top) = self.scopes.pop() {
                            self.scopes.last_mut().unwrap().extend(top);
                        }
                        return Some(());
                    }
                    self.pop_scope();
                }
                None
            }
            TPat::Range(lo, hi) => {
                if let V::Int(i) = v {
                    if let Some(l) = lo {
                        let lv = self.expr(l);
                        if i < &lv.to_i64() {
                            return None;
                        }
                    }
                    if let Some(h) = hi {
                        let hv = self.expr(h);
                        if i > &hv.to_i64() {
                            return None;
                        }
                    }
                    Some(())
                } else {
                    None
                }
            }
        }
    }

    // ----- expressions -----

    fn expr(&mut self, e: &TExpr) -> V {
        match &e.kind {
            TExprKind::Lit(l) => lit_to_v(l),
            TExprKind::Var { name, .. } => self.lookup(name).unwrap_or(V::Void),
            TExprKind::Global { func: Some(fi), .. } => V::Func(
                self.sig_to_func.get(fi).copied().unwrap_or(usize::MAX),
                None,
            ),
            TExprKind::Global { func: None, .. } => {
                // module const — evaluate lazily each access (consts are pure)
                self.eval_const(e)
            }
            TExprKind::Builtin(_) => V::Void,
            TExprKind::Unary { op, expr } => {
                let v = self.expr(expr);
                match op {
                    UnOp::Neg => match v {
                        V::Int(i) => V::Int(-i),
                        V::F32(f) => V::F32(-f),
                        V::F64(f) => V::F64(-f),
                        _ => V::Int(0),
                    },
                    UnOp::Not => V::Bool(!v.truthy()),
                    UnOp::BitNot => V::Int(!v.to_i64()),
                    UnOp::Deref | UnOp::Ref => v,
                    _ => v,
                }
            }
            TExprKind::Binary { op, lhs, rhs } => {
                // short-circuit
                if *op == BinOp::And {
                    let l = self.expr(lhs);
                    if !l.truthy() {
                        return V::Bool(false);
                    }
                    let r = self.expr(rhs);
                    return V::Bool(r.truthy());
                }
                if *op == BinOp::Or {
                    let l = self.expr(lhs);
                    if l.truthy() {
                        return V::Bool(true);
                    }
                    let r = self.expr(rhs);
                    return V::Bool(r.truthy());
                }
                let l = self.expr(lhs);
                let r = self.expr(rhs);
                match op {
                    BinOp::Assign => return self.assign_value(lhs, r),
                    BinOp::AddAssign
                    | BinOp::SubAssign
                    | BinOp::MulAssign
                    | BinOp::DivAssign
                    | BinOp::ModAssign => {
                        let base = match op {
                            BinOp::AddAssign => BinOp::Add,
                            BinOp::SubAssign => BinOp::Sub,
                            BinOp::MulAssign => BinOp::Mul,
                            BinOp::DivAssign => BinOp::Div,
                            _ => BinOp::Mod,
                        };
                        let combined = self.binary_val(base, &l, &r);
                        return self.assign_value(lhs, combined);
                    }
                    _ => {}
                }
                self.binary_val(*op, &l, &r)
            }
            TExprKind::Call {
                func,
                args,
                func_sig,
            } => {
                if let TExprKind::Builtin(name) = &func.kind {
                    let mut vs = Vec::new();
                    for a in args {
                        let av = self.expr(a);
                        if self.propagate.is_some() {
                            return V::Void;
                        }
                        vs.push(av);
                    }
                    return self.call_builtin(name, &vs);
                }
                let f = self.expr(func);
                let mut vs = Vec::new();
                for a in args {
                    let av = self.expr(a);
                    if self.propagate.is_some() {
                        return V::Void;
                    }
                    vs.push(av);
                }
                self.call_value(&f, &vs, *func_sig)
            }
            TExprKind::MethodCall {
                recv,
                method: _,
                args,
                func_sig,
            } => {
                let r = self.expr(recv);
                let mut vs = vec![r];
                for a in args {
                    vs.push(self.expr(a));
                }
                self.call_sig(*func_sig, &vs)
            }
            TExprKind::Field { recv, field, name } => {
                let r = self.expr(recv);
                match r {
                    V::Strukt(s) => {
                        // Deferred (name-based) field access cannot be
                        // resolved: struct values store fields positionally.
                        // Monomorphization rewrites these to indices.
                        if *field != usize::MAX {
                            s.borrow().fields.get(*field).cloned().unwrap_or(V::Void)
                        } else {
                            V::Void
                        }
                    }
                    V::Tup(t) => {
                        if *field != usize::MAX {
                            t.borrow().get(*field).cloned().unwrap_or(V::Void)
                        } else if let Ok(i) = name.parse::<usize>() {
                            t.borrow().get(i).cloned().unwrap_or(V::Void)
                        } else {
                            V::Void
                        }
                    }
                    _ => V::Void,
                }
            }
            TExprKind::Index { recv, index } => {
                let r = self.expr(recv);
                let i = self.expr(index);
                index_get(&r, &i)
            }
            TExprKind::Slice {
                recv,
                start,
                end,
                end_inclusive,
            } => {
                let r = self.expr(recv);
                let lo = start.as_ref().map(|e| self.expr(e).to_i64());
                let hi = end.as_ref().map(|e| self.expr(e).to_i64());
                slice_val(&r, lo, hi, *end_inclusive)
            }
            TExprKind::ArrayLit(items) => {
                let v = V::Arr(Rc::new(RefCell::new(Vec::new())));
                for it in items {
                    let iv = self.expr(it);
                    if let V::Arr(a) = &v {
                        a.borrow_mut().push(iv);
                    }
                }
                v
            }
            TExprKind::StructLit { id, fields } => {
                let nfields = self
                    .prog
                    .registry
                    .structs
                    .get(*id as usize)
                    .map(|s| s.fields.len())
                    .unwrap_or(0);
                let mut vals = vec![V::Void; nfields];
                for (idx, fe) in fields {
                    let fv = self.expr(fe);
                    if *idx < vals.len() {
                        vals[*idx] = fv;
                    }
                }
                V::Strukt(Rc::new(RefCell::new(StructV {
                    type_id: *id,
                    fields: vals,
                })))
            }
            TExprKind::EnumLit { id, variant, args } => {
                let mut payload = Vec::new();
                for a in args {
                    payload.push(self.expr(a));
                }
                V::En(Rc::new(RefCell::new(EnumV {
                    enum_id: *id,
                    variant: *variant,
                    payload,
                })))
            }
            TExprKind::Closure { func, env } => {
                let vals: Vec<V> = env.iter().map(|e| self.expr(e)).collect();
                V::Func(
                    self.syn_base + *func,
                    if vals.is_empty() {
                        None
                    } else {
                        Some(Rc::new(RefCell::new(vals)))
                    },
                )
            }
            TExprKind::Block { block, tail } => {
                // evaluate statements in a fresh scope; a trailing
                // expression-statement provides the value. Non-local flow
                // (return/break/continue) is forwarded via expr_flow.
                self.push_scope();
                let mut flow = Flow::Normal;
                for st in &block.stmts {
                    flow = self.exec_stmt(st);
                    if !matches!(flow, Flow::Normal)
                        || self.propagate.is_some()
                        || self.expr_flow.is_some()
                    {
                        break;
                    }
                }
                let v = if matches!(flow, Flow::Normal)
                    && self.propagate.is_none()
                    && self.expr_flow.is_none()
                {
                    match tail {
                        Some(t) => self.expr(t),
                        None => V::Void,
                    }
                } else {
                    V::Void
                };
                if !matches!(flow, Flow::Normal) && self.expr_flow.is_none() {
                    self.expr_flow = Some(flow);
                }
                self.pop_scope();
                v
            }
            TExprKind::IfExpr { cond, then, else_ } => {
                let c = self.expr(cond);
                if c.truthy() {
                    self.expr(then)
                } else {
                    self.expr(else_)
                }
            }
            TExprKind::MatchExpr { scrutinee, arms } => {
                let sc = self.expr(scrutinee);
                for arm in arms {
                    self.push_scope();
                    let matched = self.match_pat(&arm.pat, &sc);
                    if matched.is_some() {
                        let guard_ok = match &arm.guard {
                            Some(g) => self.expr(g).truthy(),
                            None => true,
                        };
                        if guard_ok {
                            // block value = last expr value; execute stmts
                            let mut val = V::Void;
                            for st in &arm.body.stmts {
                                match self.exec_stmt(st) {
                                    Flow::Normal => {
                                        if let TStmtKind::Expr(_) = &st.kind {
                                            val = self.last_ret.clone();
                                        }
                                    }
                                    Flow::Ret(v) => {
                                        val = v;
                                        break;
                                    }
                                    _ => break,
                                }
                            }
                            self.pop_scope();
                            return val;
                        }
                    }
                    self.pop_scope();
                }
                V::Void
            }
            TExprKind::Try(inner) => {
                let v = self.expr(inner);
                match v {
                    V::En(e) => {
                        let eref = e.borrow();
                        if eref.enum_id as u32 == RES_ID && eref.variant == 1 {
                            // Err(e) -> propagate Err(e)
                            let err = eref.payload.get(0).cloned().unwrap_or(V::Null);
                            drop(eref);
                            let res = V::En(Rc::new(RefCell::new(EnumV {
                                enum_id: RES_ID,
                                variant: 1,
                                payload: vec![err],
                            })));
                            self.propagate = Some(res);
                            return V::Void;
                        } else if eref.enum_id as u32 == RES_ID && eref.variant == 0 {
                            eref.payload.get(0).cloned().unwrap_or(V::Void)
                        } else if eref.enum_id as u32 == OPT_ID && eref.variant == 1 {
                            // None -> propagate None
                            drop(eref);
                            let none = V::En(Rc::new(RefCell::new(EnumV {
                                enum_id: OPT_ID,
                                variant: 1,
                                payload: vec![],
                            })));
                            self.propagate = Some(none);
                            return V::Void;
                        } else if eref.enum_id as u32 == OPT_ID && eref.variant == 0 {
                            eref.payload.get(0).cloned().unwrap_or(V::Void)
                        } else {
                            V::Void
                        }
                    }
                    _ => V::Void,
                }
            }
            TExprKind::Await(inner) => self.expr(inner),
            TExprKind::Cast { expr, ty } => {
                let v = self.expr(expr);
                cast_val(v, ty)
            }
            TExprKind::Sizeof(_) => V::Int(16), // ZVal size
            TExprKind::Typeof(inner) => {
                let v = self.expr(inner);
                vstr(type_name_of(&v))
            }
            TExprKind::New { id, args } => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.expr(a));
                }
                V::Strukt(Rc::new(RefCell::new(StructV {
                    type_id: *id,
                    fields: vals,
                })))
            }
            TExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let s = self.expr(start).to_i64();
                let e2 = self.expr(end).to_i64();
                let v = V::Arr(Rc::new(RefCell::new(Vec::new())));
                if let V::Arr(a) = &v {
                    let mut b = a.borrow_mut();
                    let n = if *inclusive { e2 - s + 1 } else { e2 - s };
                    for i in 0..n.max(0) {
                        b.push(V::Int(s + i));
                    }
                }
                v
            }
            TExprKind::TupleLit(items) => {
                let mut vals = Vec::new();
                for it in items {
                    vals.push(self.expr(it));
                }
                V::Tup(Rc::new(RefCell::new(vals)))
            }
            TExprKind::InterpStr { parts } => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        InterpPart::Lit(s) => out.push_str(s),
                        InterpPart::Expr(e) => out.push_str(&stringify(&self.expr(e))),
                    }
                }
                vstr(out)
            }
        }
    }

    fn assign_value(&mut self, target: &TExpr, v: V) -> V {
        // `a = b` used as expression: assign then yield v
        self.assign_place(target, v.clone());
        v
    }

    fn binary_val(&mut self, op: BinOp, l: &V, r: &V) -> V {
        use BinOp::*;
        match op {
            Add => {
                if matches!(l, V::Str(_)) || matches!(r, V::Str(_)) {
                    return vstr(format!("{}{}", stringify(l), stringify(r)));
                }
                if let (V::Arr(a), V::Arr(b)) = (l, r) {
                    let mut out = a.borrow().clone();
                    out.extend(b.borrow().iter().cloned());
                    return V::Arr(Rc::new(RefCell::new(out)));
                }
                if l.is_float() || r.is_float() {
                    let d = l.to_f64() + r.to_f64();
                    if matches!(l, V::F32(_)) && matches!(r, V::F32(_)) {
                        V::F32(d as f32)
                    } else {
                        V::F64(d)
                    }
                } else {
                    V::Int(l.to_i64().wrapping_add(r.to_i64()))
                }
            }
            Sub => {
                if l.is_float() || r.is_float() {
                    V::F64(l.to_f64() - r.to_f64())
                } else {
                    V::Int(l.to_i64().wrapping_sub(r.to_i64()))
                }
            }
            Mul => {
                // string repetition: "ab" * 3 or 3 * "ab"
                if let V::Str(s) = l {
                    if !r.is_float() {
                        let n = r.to_i64();
                        if n <= 0 {
                            return vstr(String::new());
                        }
                        return vstr(s.repeat(n as usize));
                    }
                }
                if let V::Str(s) = r {
                    if !l.is_float() {
                        let n = l.to_i64();
                        if n <= 0 {
                            return vstr(String::new());
                        }
                        return vstr(s.repeat(n as usize));
                    }
                }
                if l.is_float() || r.is_float() {
                    V::F64(l.to_f64() * r.to_f64())
                } else {
                    V::Int(l.to_i64().wrapping_mul(r.to_i64()))
                }
            }
            Div => {
                if l.is_float() || r.is_float() {
                    let d = r.to_f64();
                    if d == 0.0 {
                        panic!("division by zero");
                    }
                    V::F64(l.to_f64() / d)
                } else {
                    let d = r.to_i64();
                    if d == 0 {
                        panic!("division by zero");
                    }
                    V::Int(l.to_i64() / d)
                }
            }
            Mod => {
                if l.is_float() || r.is_float() {
                    let d = r.to_f64();
                    if d == 0.0 {
                        panic!("division by zero");
                    }
                    V::F64(l.to_f64() % d)
                } else {
                    let d = r.to_i64();
                    if d == 0 {
                        panic!("division by zero");
                    }
                    V::Int(l.to_i64() % d)
                }
            }
            Eq => V::Bool(val_eq(l, r)),
            NotEq => V::Bool(!val_eq(l, r)),
            Lt => V::Bool(val_cmp(l, r).is_lt()),
            LtEq => V::Bool(val_cmp(l, r).is_le()),
            Gt => V::Bool(val_cmp(l, r).is_gt()),
            GtEq => V::Bool(val_cmp(l, r).is_ge()),
            And => V::Bool(l.truthy() && r.truthy()),
            Or => V::Bool(l.truthy() || r.truthy()),
            BitAnd => V::Int(l.to_i64() & r.to_i64()),
            BitOr => V::Int(l.to_i64() | r.to_i64()),
            BitXor => V::Int(l.to_i64() ^ r.to_i64()),
            Shl => V::Int(l.to_i64().wrapping_shl(r.to_i64() as u32)),
            Shr => V::Int(l.to_i64().wrapping_shr(r.to_i64() as u32)),
            NullCoalesce => {
                if matches!(l, V::Null) {
                    r.clone()
                } else {
                    l.clone()
                }
            }
            Is | IsNot => {
                // `x is T` — rhs evaluated as expr (type name became ident→Dyn)
                // approximate: check tag compatibility via type name string
                let lname = type_name_of(l);
                let rname = stringify(r);
                let eq = lname == rname;
                V::Bool(if op == Is { eq } else { !eq })
            }
            Assign | AddAssign | SubAssign | MulAssign | DivAssign | ModAssign => V::Void,
        }
    }

    fn call_value(&mut self, f: &V, args: &[V], sig: usize) -> V {
        match f {
            V::Func(idx, env) => {
                if *idx == usize::MAX || *idx >= self.funcs.len() {
                    panic!("call of invalid function value");
                }
                // funcs are &TFunc borrowed from prog — need owned clone of ref
                let tf = self.funcs[*idx];
                // captured values lead the argument list (hidden params);
                // the env cell is passed so mutations write back
                let full_args;
                let args = match env {
                    Some(e) => {
                        full_args = e
                            .borrow()
                            .iter()
                            .cloned()
                            .chain(args.iter().cloned())
                            .collect::<Vec<_>>();
                        &full_args
                    }
                    None => args,
                };
                match self.call_tfunc(tf, args, env.clone()) {
                    Flow::Ret(v) => {
                        if let Some(p) = self.propagate.take() {
                            self.propagate = Some(p);
                        }
                        v
                    }
                    Flow::Propagate(v) => {
                        self.propagate = Some(v);
                        V::Void
                    }
                    _ => V::Void,
                }
            }
            _ => {
                // builtin value call
                if let V::Str(s) = f {
                    let _ = s;
                }
                panic!("attempt to call non-function value")
            }
        }
    }

    fn call_sig(&mut self, sig: usize, args: &[V]) -> V {
        if sig == usize::MAX {
            return V::Void;
        }
        let fi = match self.sig_to_func.get(&sig) {
            Some(&i) => i,
            None => return V::Void,
        };
        let tf = self.funcs[fi];
        match self.call_tfunc(tf, args, None) {
            Flow::Ret(v) => v,
            Flow::Propagate(v) => {
                self.propagate = Some(v);
                V::Void
            }
            _ => V::Void,
        }
    }

    /// Builtin functions: print family, input, exit, panic, assert, len, typeof.
    fn call_builtin(&mut self, name: &str, args: &[V]) -> V {
        let base = name.split(':').next().unwrap_or(name);
        match base {
            "print" | "println" | "eprint" | "eprintln" => {
                let mut out = String::new();
                for a in args {
                    out.push_str(&stringify(a));
                }
                let to_err = base.starts_with('e');
                if to_err {
                    eprint!("{}", out);
                    if base == "eprintln" {
                        eprintln!();
                    }
                } else {
                    print!("{}", out);
                    if base == "println" {
                        println!();
                    }
                }
                let _ = io::stdout().flush();
                let _ = io::stderr().flush();
                V::Void
            }
            "input" | "read_line" => {
                let mut line = String::new();
                let _ = io::stdin().read_line(&mut line);
                while line.ends_with('\n') || line.ends_with('\r') {
                    line.pop();
                }
                vstr(line)
            }
            "exit" => {
                let code = args.first().map(|v| v.to_i64()).unwrap_or(0);
                std::process::exit(code as i32);
            }
            "panic" => {
                let msg = args
                    .first()
                    .map(stringify)
                    .unwrap_or_else(|| "panic".into());
                panic!("{}", msg);
            }
            "sleep" => {
                let ms = args.first().map(|v| v.to_i64()).unwrap_or(0);
                if ms > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(ms as u64));
                }
                V::Void
            }
            "spawn" => {
                // Eager task: run the closure now and stash its result.
                // (The interpreter cannot share Rc values across threads;
                // the native backend uses real pthreads.)
                let f = args.first().cloned().unwrap_or(V::Void);
                let r = self.call_value(&f, &[], usize::MAX);
                let id = self.next_task;
                self.next_task += 1;
                self.tasks.insert(id, r);
                V::Int(id)
            }
            "join" => {
                let id = args.first().map(|v| v.to_i64()).unwrap_or(-1);
                self.tasks.remove(&id).unwrap_or(V::Void)
            }
            "chan" => {
                let cap = args.first().map(|v| v.to_i64()).unwrap_or(0).max(0) as usize;
                V::Chan(Rc::new(RefCell::new(ChanV {
                    buf: std::collections::VecDeque::new(),
                    cap,
                    closed: false,
                })))
            }
            "send" => {
                if let (Some(V::Chan(c)), Some(v)) = (args.first(), args.get(1)) {
                    let mut c = c.borrow_mut();
                    if c.closed {
                        panic!("send on closed channel");
                    }
                    if c.cap > 0 && c.buf.len() >= c.cap {
                        panic!("send on full channel (capacity {})", c.cap);
                    }
                    c.buf.push_back(v.clone());
                }
                V::Void
            }
            "recv" | "try_recv" => {
                if let Some(V::Chan(c)) = args.first() {
                    let mut c = c.borrow_mut();
                    if let Some(v) = c.buf.pop_front() {
                        return v;
                    }
                    if c.closed || base == "try_recv" {
                        return V::Null;
                    }
                    panic!("recv on empty channel");
                }
                V::Null
            }
            "close" => {
                if let Some(V::Chan(c)) = args.first() {
                    c.borrow_mut().closed = true;
                }
                V::Void
            }
            "mutex" => V::Mutex(Rc::new(RefCell::new(MutexV { locked: false }))),
            "acquire" => {
                if let Some(V::Mutex(m)) = args.first() {
                    let mut m = m.borrow_mut();
                    if m.locked {
                        panic!("deadlock: mutex already locked");
                    }
                    m.locked = true;
                }
                V::Void
            }
            "release" => {
                if let Some(V::Mutex(m)) = args.first() {
                    let mut m = m.borrow_mut();
                    if !m.locked {
                        panic!("unlock of unlocked mutex");
                    }
                    m.locked = false;
                }
                V::Void
            }
            "try_acquire" => {
                if let Some(V::Mutex(m)) = args.first() {
                    let mut m = m.borrow_mut();
                    if m.locked {
                        return V::Bool(false);
                    }
                    m.locked = true;
                    return V::Bool(true);
                }
                V::Bool(false)
            }
            "assert" | "assert_eq" => {
                let ok = if base == "assert" {
                    args.first().map(|v| v.truthy()).unwrap_or(false)
                } else {
                    args.len() >= 2 && val_eq(&args[0], &args[1])
                };
                if !ok {
                    let msg = args
                        .get(2)
                        .map(stringify)
                        .or_else(|| args.get(1).map(stringify))
                        .unwrap_or_else(|| "assertion failed".into());
                    panic!("{}", msg);
                }
                V::Void
            }
            "len" => {
                let v = args.first().cloned().unwrap_or(V::Void);
                let n = match &v {
                    V::Arr(a) => a.borrow().len() as i64,
                    V::Str(s) => s.chars().count() as i64,
                    V::Tup(t) => t.borrow().len() as i64,
                    _ => 0,
                };
                V::Int(n)
            }
            "bm.dyn" => {
                // Dynamic dispatch for generic/dynamic receivers:
                // args = [recv, method-name-string, call args...]
                let recv = args.first().cloned().unwrap_or(V::Void);
                let m = args.get(1).map(stringify).unwrap_or_default();
                let rest = if args.len() > 2 { &args[2..] } else { &[][..] };
                let mut vs = Vec::with_capacity(rest.len() + 1);
                vs.push(recv);
                vs.extend(rest.iter().cloned());
                // char predicates only exist under the `bc.` prefix
                let prefix = if matches!(
                    m.as_str(),
                    "is_digit"
                        | "is_alpha"
                        | "is_alnum"
                        | "is_whitespace"
                        | "is_upper"
                        | "is_lower"
                ) {
                    "bc."
                } else {
                    "bm."
                };
                self.call_builtin(&format!("{}{}", prefix, m), &vs)
            }
            "bm.len" | "bm.length" => {
                let v = args.first().cloned().unwrap_or(V::Void);
                let n = match &v {
                    V::Arr(a) => a.borrow().len() as i64,
                    V::Str(s) => s.chars().count() as i64,
                    V::Tup(t) => t.borrow().len() as i64,
                    _ => 0,
                };
                V::Int(n)
            }
            "bm.is_empty" => {
                let v = args.first().cloned().unwrap_or(V::Void);
                let n = match &v {
                    V::Arr(a) => a.borrow().is_empty(),
                    V::Str(s) => s.is_empty(),
                    V::Tup(t) => t.borrow().is_empty(),
                    _ => true,
                };
                V::Bool(n)
            }
            "bm.push" => {
                if let Some(V::Arr(a)) = args.first() {
                    a.borrow_mut().push(args.get(1).cloned().unwrap_or(V::Void));
                }
                V::Void
            }
            "bm.pop" => match args.first() {
                Some(V::Arr(a)) => a.borrow_mut().pop().unwrap_or(V::Null),
                _ => V::Null,
            },
            "bm.first" | "bm.last" => {
                let idx_first = base == "bm.first";
                match args.first() {
                    Some(V::Arr(a)) => {
                        let b = a.borrow();
                        let i = if idx_first {
                            0
                        } else {
                            b.len().wrapping_sub(1)
                        };
                        b.get(i)
                            .cloned()
                            .map(|v| opt_some(&v))
                            .unwrap_or_else(|| opt_none())
                    }
                    Some(V::Str(s)) => {
                        let cs: Vec<char> = s.chars().collect();
                        let i = if idx_first {
                            0
                        } else {
                            cs.len().wrapping_sub(1)
                        };
                        cs.get(i)
                            .map(|c| opt_some(&V::Char(*c)))
                            .unwrap_or_else(|| opt_none())
                    }
                    _ => opt_none(),
                }
            }
            "bm.contains" => {
                let a = args.first().cloned().unwrap_or(V::Void);
                let needle = args.get(1).cloned().unwrap_or(V::Void);
                let found = match &a {
                    V::Arr(arr) => arr.borrow().iter().any(|x| val_eq(x, &needle)),
                    V::Str(s) => s.contains(&stringify(&needle)),
                    _ => false,
                };
                V::Bool(found)
            }
            "bm.clear" => {
                if let Some(V::Arr(a)) = args.first() {
                    a.borrow_mut().clear();
                }
                V::Void
            }
            "bm.repeat" => {
                let s = stringify(args.first().unwrap_or(&V::Void));
                let n = args.get(1).map(|v| v.to_i64()).unwrap_or(0);
                if n <= 0 {
                    vstr(String::new())
                } else {
                    vstr(s.repeat(n as usize))
                }
            }
            "bm.to_upper" => vstr(stringify(args.first().unwrap_or(&V::Void)).to_uppercase()),
            "bm.to_lower" => vstr(stringify(args.first().unwrap_or(&V::Void)).to_lowercase()),
            "bm.trim" => vstr(
                stringify(args.first().unwrap_or(&V::Void))
                    .trim()
                    .to_string(),
            ),
            "bm.starts_with" => {
                let s = stringify(args.first().unwrap_or(&V::Void));
                let p = stringify(args.get(1).unwrap_or(&V::Void));
                V::Bool(s.starts_with(&p))
            }
            "bm.ends_with" => {
                let s = stringify(args.first().unwrap_or(&V::Void));
                let p = stringify(args.get(1).unwrap_or(&V::Void));
                V::Bool(s.ends_with(&p))
            }
            "bm.to_string" | "bm.str" | "bm.stringify" => {
                vstr(stringify(args.first().unwrap_or(&V::Void)))
            }
            "bc.to_string" | "bc.str" | "bc.stringify" => {
                vstr(stringify(args.first().unwrap_or(&V::Void)))
            }
            "bc.to_upper" => match args.first() {
                Some(V::Char(c)) => V::Char(c.to_uppercase().next().unwrap_or(*c)),
                _ => V::Char('\0'),
            },
            "bc.to_lower" => match args.first() {
                Some(V::Char(c)) => V::Char(c.to_lowercase().next().unwrap_or(*c)),
                _ => V::Char('\0'),
            },
            "bc.is_digit" | "bc.is_alpha" | "bc.is_alnum" | "bc.is_whitespace" | "bc.is_upper"
            | "bc.is_lower" => {
                let kind = match base {
                    "bc.is_digit" => 0,
                    "bc.is_alpha" => 1,
                    "bc.is_alnum" => 2,
                    "bc.is_whitespace" => 3,
                    "bc.is_upper" => 4,
                    _ => 5,
                };
                match args.first() {
                    Some(V::Char(c)) => V::Bool(char_is(*c, kind)),
                    _ => V::Bool(false),
                }
            }
            "bm.is_some" | "bm.is_none" | "bm.is_ok" | "bm.is_err" => {
                let (want_id, want_var) = match base {
                    "bm.is_some" => (OPT_ID, 1usize),
                    "bm.is_none" => (OPT_ID, 2usize),
                    "bm.is_ok" => (RES_ID, 1usize),
                    _ => (RES_ID, 2usize),
                };
                let v = args.first().cloned().unwrap_or(V::Void);
                let ok = match &v {
                    V::En(e) => {
                        let e = e.borrow();
                        e.enum_id == want_id
                            && e.variant as usize == if want_var == 1 { 0 } else { 1 }
                    }
                    _ => false,
                };
                V::Bool(ok)
            }
            "bm.unwrap" => {
                let v = args.first().cloned().unwrap_or(V::Void);
                match &v {
                    V::En(e) => {
                        let e = e.borrow();
                        if e.variant == 0 && !e.payload.is_empty() {
                            e.payload[0].clone()
                        } else {
                            panic!("called unwrap on none/err value")
                        }
                    }
                    _ => panic!("called unwrap on non-enum value"),
                }
            }
            "bm.unwrap_or" => {
                let v = args.first().cloned().unwrap_or(V::Void);
                let d = args.get(1).cloned().unwrap_or(V::Void);
                match &v {
                    V::En(e) => {
                        let e = e.borrow();
                        if e.variant == 0 && !e.payload.is_empty() {
                            e.payload[0].clone()
                        } else {
                            d
                        }
                    }
                    _ => d,
                }
            }
            "type_name" | "typeof" => {
                let v = args.first().cloned().unwrap_or(V::Void);
                vstr(type_name_of(&v))
            }
            _ => V::Void,
        }
    }

    fn eval_const(&mut self, e: &TExpr) -> V {
        // Global const without func — look up by name in the module's items.
        if let TExprKind::Global { name, module, .. } = &e.kind {
            if let Some(m) = self.prog.modules.get(*module) {
                for it in &m.items {
                    if let TItem::Const {
                        name: cn, value, ..
                    } = it
                    {
                        if cn == name {
                            return self.expr(value);
                        }
                    }
                }
            }
        }
        V::Void
    }
}

fn v_or_void(v: &V) -> V {
    v.clone()
}

const OPT_ID_U: u32 = OPT_ID;
const RES_ID_U: u32 = RES_ID;

fn lit_to_v(l: &TLit) -> V {
    match l {
        TLit::Int(i) => V::Int(*i as i64),
        TLit::Float(f) => V::F64(*f),
        TLit::Str(s) => vstr(s.clone()),
        TLit::Char(c) => V::Char(*c),
        TLit::Bool(b) => V::Bool(*b),
        TLit::Null => V::Null,
    }
}

fn type_name_of(v: &V) -> &'static str {
    match v {
        V::Void => "void",
        V::Bool(_) => "bool",
        V::Char(_) => "char",
        V::Int(_) => "int",
        V::F32(_) => "float",
        V::F64(_) => "double",
        V::Str(_) => "string",
        V::Arr(_) => "array",
        V::Strukt(_) => "struct",
        V::En(_) => "enum",
        V::Tup(_) => "tuple",
        V::Func(..) => "function",
        V::Chan(_) => "channel",
        V::Mutex(_) => "mutex",
        V::Null => "null",
    }
}

#[derive(PartialEq)]
enum Ord3 {
    Lt,
    Eq,
    Gt,
}
impl Ord3 {
    fn is_lt(&self) -> bool {
        *self == Ord3::Lt
    }
    fn is_le(&self) -> bool {
        *self != Ord3::Gt
    }
    fn is_gt(&self) -> bool {
        *self == Ord3::Gt
    }
    fn is_ge(&self) -> bool {
        *self != Ord3::Lt
    }
}

fn val_cmp(l: &V, r: &V) -> Ord3 {
    if l.is_num() && r.is_num() {
        if l.is_float() || r.is_float() {
            let (a, b) = (l.to_f64(), r.to_f64());
            return if a < b {
                Ord3::Lt
            } else if a > b {
                Ord3::Gt
            } else {
                Ord3::Eq
            };
        }
        let (a, b) = (l.to_i64(), r.to_i64());
        return if a < b {
            Ord3::Lt
        } else if a > b {
            Ord3::Gt
        } else {
            Ord3::Eq
        };
    }
    if let (V::Str(a), V::Str(b)) = (l, r) {
        return match a.as_str().cmp(b.as_str()) {
            std::cmp::Ordering::Less => Ord3::Lt,
            std::cmp::Ordering::Greater => Ord3::Gt,
            std::cmp::Ordering::Equal => Ord3::Eq,
        };
    }
    Ord3::Eq
}

fn val_eq(l: &V, r: &V) -> bool {
    val_eq_d(l, r, 0)
}

/// Structural equality; aggregates compare by contents. A depth cap keeps
/// cyclic structures from recursing forever (degrades to identity).
fn val_eq_d(l: &V, r: &V, depth: u32) -> bool {
    if depth > 32 {
        return std::ptr::eq(l, r);
    }
    match (l, r) {
        (V::Str(a), V::Str(b)) => a == b,
        (V::Arr(a), V::Arr(b)) => {
            if Rc::ptr_eq(a, b) {
                return true;
            }
            let x = a.borrow();
            let y = b.borrow();
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|(p, q)| val_eq_d(p, q, depth + 1))
        }
        (V::Strukt(a), V::Strukt(b)) => {
            if Rc::ptr_eq(a, b) {
                return true;
            }
            let x = a.borrow();
            let y = b.borrow();
            x.type_id == y.type_id
                && x.fields.len() == y.fields.len()
                && x.fields
                    .iter()
                    .zip(y.fields.iter())
                    .all(|(p, q)| val_eq_d(p, q, depth + 1))
        }
        (V::En(a), V::En(b)) => {
            if Rc::ptr_eq(a, b) {
                return true;
            }
            let x = a.borrow();
            let y = b.borrow();
            x.enum_id == y.enum_id
                && x.variant == y.variant
                && x.payload.len() == y.payload.len()
                && x.payload
                    .iter()
                    .zip(y.payload.iter())
                    .all(|(p, q)| val_eq_d(p, q, depth + 1))
        }
        (V::Tup(a), V::Tup(b)) => {
            if Rc::ptr_eq(a, b) {
                return true;
            }
            let x = a.borrow();
            let y = b.borrow();
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|(p, q)| val_eq_d(p, q, depth + 1))
        }
        (V::Func(a, ea), V::Func(b, eb)) => {
            a == b
                && match (ea, eb) {
                    (None, None) => true,
                    (Some(x), Some(y)) => Rc::ptr_eq(x, y),
                    _ => false,
                }
        }
        _ => {
            format!("{:?}", l) == format!("{:?}", r)
                || l.to_i64() == r.to_i64() && l.is_num() && r.is_num()
        }
    }
}

fn index_get(c: &V, i: &V) -> V {
    let idx = i.to_i64();
    match c {
        V::Arr(a) => a
            .borrow()
            .get(idx as usize)
            .cloned()
            .unwrap_or_else(|| panic!("array index out of bounds: {}", idx)),
        V::Str(s) => {
            let ch = s
                .chars()
                .nth(idx as usize)
                .unwrap_or_else(|| panic!("string index out of bounds: {}", idx));
            V::Char(ch)
        }
        V::Tup(t) => t
            .borrow()
            .get(idx as usize)
            .cloned()
            .unwrap_or_else(|| panic!("tuple index out of bounds")),
        _ => panic!("cannot index this value"),
    }
}

/// char classification for `bc.is_*` methods. kind: 0 digit, 1 alpha,
/// 2 alnum, 3 whitespace, 4 upper, 5 lower.
fn char_is(c: char, kind: i64) -> bool {
    let u = c as u32;
    let is_lower = (97..=122).contains(&u) || ((0xE0..=0xFE).contains(&u) && u != 0xF7);
    let is_upper = (65..=90).contains(&u) || (0xC0..=0xDE).contains(&u) && u != 0xD7;
    let is_alpha = is_lower
        || is_upper
        || (0xAA..=0xB4).contains(&u)
        || (0xB5..=0xB6).contains(&u)
        || (0xBA..=0xBF).contains(&u)
        || (0xC0..=0xD6).contains(&u)
        || (0xD8..=0xF6).contains(&u)
        || (0xF8..=0xFF).contains(&u)
        || u >= 0x100;
    let is_digit = (u >= '0' as u32 && u <= '9' as u32)
        || (0x660..=0x669).contains(&u)
        || (0x6F0..=0x6F9).contains(&u);
    let is_alnum = is_alpha || is_digit;
    let is_ws = c.is_whitespace();
    match kind {
        0 => is_digit,
        1 => is_alpha,
        2 => is_alnum,
        3 => is_ws,
        4 => is_upper,
        _ => is_lower,
    }
}

/// `recv[lo..hi]` — negative bounds count from the end, `hi_inclusive`
/// includes the `hi` element. Missing bounds default to the edges.
fn slice_val(c: &V, lo: Option<i64>, hi: Option<i64>, hi_inclusive: bool) -> V {
    fn norm(b: Option<i64>, len: usize, dflt: usize) -> usize {
        let mut i = match b {
            None => dflt as i64,
            Some(x) => {
                let mut v = x;
                if v < 0 {
                    v += len as i64;
                }
                v
            }
        };
        if i < 0 {
            i = 0;
        }
        if i > len as i64 {
            i = len as i64;
        }
        i as usize
    }
    match c {
        V::Str(s) => {
            let chars: Vec<char> = s.chars().collect();
            let n = chars.len();
            let a = norm(lo, n, 0);
            let mut b = norm(hi, n, n);
            if hi_inclusive && hi.is_some() && b < n {
                b += 1;
            }
            if b < a {
                b = a;
            }
            V::Str(Rc::new(chars[a..b].iter().collect::<String>()))
        }
        V::Arr(arr) => {
            let b = arr.borrow();
            let n = b.len();
            let a = norm(lo, n, 0);
            let mut e = norm(hi, n, n);
            if hi_inclusive && hi.is_some() && e < n {
                e += 1;
            }
            if e < a {
                e = a;
            }
            V::Arr(Rc::new(RefCell::new(b[a..e].to_vec())))
        }
        V::Tup(t) => {
            let b = t.borrow();
            let n = b.len();
            let a = norm(lo, n, 0);
            let mut e = norm(hi, n, n);
            if hi_inclusive && hi.is_some() && e < n {
                e += 1;
            }
            if e < a {
                e = a;
            }
            V::Tup(Rc::new(RefCell::new(b[a..e].to_vec())))
        }
        _ => panic!("cannot slice this value"),
    }
}

fn index_set(c: &V, i: &V, v: V) {
    let idx = i.to_i64() as usize;
    match c {
        V::Arr(a) => {
            let mut b = a.borrow_mut();
            if idx >= b.len() {
                panic!("array index out of bounds: {}", idx);
            }
            b[idx] = v;
        }
        V::Tup(t) => {
            let mut b = t.borrow_mut();
            if idx >= b.len() {
                panic!("tuple index out of bounds");
            }
            b[idx] = v;
        }
        _ => panic!("cannot assign through index of this type"),
    }
}
