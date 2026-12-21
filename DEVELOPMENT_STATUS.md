# Zedora — Development Status

## Completed (verified working)

### Compiler pipeline (all crates compile clean)
- `zdiag` — diagnostics with source snippets, codes (Z01xx parse, Z03xx modules, Z04xx semantics)
- `zlex` — full lexer: idents, keywords, numbers (int/float/suffixes), strings w/ escapes + `{expr}` interpolation, char literals, operators, comments (`//`, `/* */`, `///` doc), spans
- `zast` — AST: items (func/struct/class/enum/trait/impl/type/const/module/import), statements, expressions, patterns
- `zparse` — recursive descent + Pratt parser; struct literals `Name { f: e }`, enum literals `Name::Var(args)` / bare `Var(args)`, closures `|x: T| expr` and `(|x| ...)`, match/if-expr, ranges, `?`, `as` casts, `typeof`, `new`
- `zsem` — symbol tables, scope resolution, imports (`import a.b`, `use`), type checking, generics (partial), Option/Result sentinels, builtin dispatch (`print`, `len`, `assert`, ... + method calls on str/array → `bm.*`), closure → synthetic funcs with inferred return types
- `zvm` — tree-walking interpreter used by `run`-less paths, `check`, `test`
- `zgen` — LLVM IR backend; ZVal = `{i64 tag|pad, i64 payload}` matching C ABI; structs/enums/tuples/arrays/strings/functions-via-trampolines; match compilation; loops with break/continue/defer; `@main` wrapper
- `zrt` (Rust consts) + `runtime/zrt.c/.h` — C runtime: all constructors, arithmetic w/ promotion, comparisons, indexing, IO, string helpers, panic
- `src/main.rs` (`zedora` CLI) — `new build run check test clean fmt emit-ir version help`; `-o -O/--opt --release -g --emit-object --target`; Zedora.toml discovery; `runtime/zrt.c` auto-located

### 1.0.1 additions (verified in both zvm and native AOT)
- Slicing `s[a..b]`/`s[a..]`/`s[..b]`/`s[..]`/`s[a..=b]` on strings, arrays, tuples; negative bounds; clamping
- Char methods `to_upper/to_lower/is_digit/is_alpha/is_alnum/is_whitespace/is_upper/is_lower`
- `.to_string()/.str()/.stringify()` on every type
- `"s" * n`, `n * "s"`, `"s".repeat(n)`, `array + array`
- Deep structural `==`/`!=` for arrays/structs/enums/tuples (depth-capped)
- `Option`: `is_some/is_none/unwrap/unwrap_or`, bare `None`; pretty `Some(x)/None` printing in zvm
- `Result`: `is_ok/is_err/unwrap/unwrap_or`
- `..` is now lowest-precedence (fixes `s[-5..]`, `0..n+1`)

### Verified end-to-end (native AOT via clang)
- hello world, ints/floats/strings/bool, string interpolation `{expr}`
- functions, recursion (fib), closures `|x: int| x*2` (called via trampoline)
- `let`/`var`, `+=` etc. compound assign, `if/else if/else`, `while`, `for x in arr`, `loop`, `break/continue`
- arrays `[1,2,3]`, `.push/.pop/.first/.last/.len()`, indexing, `arr[i] = v`
- structs `Point { x: 3 }`, field access/assign, `struct` decl
- enums `Shape::Circle(7)`, `match` with payload bindings, or-patterns groundwork
- `Option`/`Result`: `Some(42)`, `Ok(7)`, `?` propagation groundwork, `match (opt) { Some(v) ... }`
- string methods `.to_upper()/.len()`, multi-arg println, `print`
- cross-module `import math` + `math.max(3,7)` from sibling file
- `zedora emit-ir` produces valid LLVM IR; `zedora test` runs .zda tests via zvm

### Syntax notes (intentional)
- `if (cond)`, `while (cond)`, `match (expr)` require parens; `for x in iter` does not
- struct literal fields use `name: value`; patterns use `Name::Variant(args)` or bare `Variant(args)`

## Completed since 1.0.0
- `zpm` package manager: init/add/remove/install/update/list/tree/outdated/info/search/publish/audit/clean/doctor, semver, lockfiles
- `zdoc` documentation generator (`///` doc comments → Markdown)
- `zls` language server (`zedora-lsp`): diagnostics, completion, hover, symbols, formatting, semantic tokens
- `std/` library: `math`, `string`, `convert` modules
- `editors/vscode` + `editors/zed` extensions
- `website/` static site, README, LICENSE (BSD-3-Clause), CI, SECURITY, CONTRIBUTING
- Published: github.com/live-by-unix/zedora @ v1.0.0

## In progress / remaining
- [x] `zedora lint`, `zedora doc` subcommands
- [x] closure captures (persistent env, mutable, block bodies)
- [x] generics monomorphization, trait dispatch
- [x] ownership/borrow checking (definite-assignment + borrow conflicts)
- [x] async/await (eager run-to-completion semantics), concurrency primitives (`spawn`/`join`/`sleep`)

## v1.0.6+ additions (verified in both zvm and native AOT)
- **Generics monomorphization** — `func f<T>(x: T)` instantiated per concrete
  call site (`f<int>`, `f<string>`); type inference from arguments, nested
  generic calls, generic methods, field access and method calls on type
  parameters (deferred `bm.dyn` → static dispatch after substitution)
- **Traits** — `trait` declarations parse (bodyless `func` signatures),
  `impl Trait for Type` validates required methods/signatures (Z0450–Z0454),
  trait methods dispatch statically through generic instantiations
- **Ownership/borrow checking** — definite-assignment (Z0504), immutable
  assignment (Z0509), assign-while-borrowed (Z0508), borrow conflicts
  (Z0505/6); `&T` now types as `Type::Ref` with auto-deref member access.
  Note: no move semantics — runtime values are shared references
- **`zedora lint`** — unused variable (Z0501) and unneeded `mut` (Z0502)
  warnings via `CompileOptions::lint`
- **`zedora doc`** — wraps the `zdoc` generator (now a lib+bin)
- **Async/await** — `async func` + postfix `expr await`; eager
  run-to-completion semantics (no scheduler)
- **Concurrency** — `spawn(f)`/`join(h)`/`sleep(ms)` builtins; native
  backend uses real pthreads (`zrt_spawn`/`zrt_join`/`zrt_sleep` in zrt.c),
  interpreter executes spawned tasks eagerly
- **Generic aggregates** — `struct Pair<T>`/`enum Result2<T,E>` specialize
  per concrete use (`Pair<int>`); works in signatures, literals
  `Pair<int> { .. }`, patterns `Pair<int>::..`/`{ .. }`, and inside generic
  functions (spec ids remapped during monomorphization)
- **Where clauses** — `func f<T>(x: T) where T: Trait` enforced at
  instantiation; concrete type must implement the trait (Z0456)
- **Classes** — `class` + `new Type(args)` constructor calls; single
  inheritance via `extends Parent` (parent fields form a prefix, methods
  resolve up the chain; Z0457/Z0458 for bad/cyclic inheritance)
- **Integer width checks** — literals must fit their type's range
  (Z0459), including negated literals; lexer accepts alphanumeric suffixes
- **Channels + mutexes** — `chan(cap)`, `send`, `recv`, `try_recv`,
  `close`, `mutex`, `acquire`, `release`, `try_acquire`; real pthread
  blocking/queues natively (`zrt_chan_*`/`zrt_lock_*`), eager queue
  semantics in zvm; `==` compares across all int-width tags by value

## Known bugs / limitations
- Closures have persistent mutable captures; block bodies and block expressions supported
- `async/await` uses eager semantics — no true task scheduling; `spawn` in
  the interpreter is eager (native uses pthreads)
- Trait objects / `dyn Trait` dynamic dispatch of user methods is not
  implemented (builtin methods on `dyn`/generic receivers dispatch
  dynamically via `bm.dyn`/`zrt_dyn_method`)
- `i128/u128` literals are stored as `i128` and payload-carrying ops treat
  all ints as i64 in the runtime (width tags are normalized on cast)
- `zrt_truthy` declared `i1` in IR while C returns i64 0/1 (works; values are 0/1)
- String slicing is byte-based in the native backend, char-based in zvm (identical for ASCII)
- `.repeat()`/builtin methods don't type-check argument types (count only)
- Ownership checking covers definite-assignment and borrow conflicts only;
  there are no move semantics (values are shared references at runtime)
- Warnings: dead-code warnings in zsem/zgen/zvm (non-blocking)
