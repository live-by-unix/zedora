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
- [ ] `zedora lint`, `zedora doc` subcommands
- [x] closure captures (enclosing locals, by value)
- [ ] generics monomorphization, trait dispatch, async/await backends
- [ ] ownership/borrow checking

## Known bugs / limitations
- Closures capture by value (snapshot semantics); no capture-by-reference/mutable-capture escape hatch yet
- `async/await`, traits dispatch, generics monomorphization are parsed/partially checked but not fully implemented in backends
- `i128/u128` etc. exist in type system but runtime ops treat all ints as i64
- `zrt_truthy` declared `i1` in IR while C returns i64 0/1 (works; values are 0/1)
- String slicing is byte-based in the native backend, char-based in zvm (identical for ASCII)
- `.repeat()`/builtin methods don't type-check argument types (count only)
- Ownership/borrow checking is NOT implemented — no move/borrow semantics yet (documented limitation)
- Warnings: dead-code warnings in zsem/zgen/zvm (non-blocking)
