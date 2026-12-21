# Changelog

## 1.1.0 — Generics, Traits, Concurrency & More

### Language
- **Generics monomorphization** — `func f<T>(x: T)` instantiated per concrete call site with inferred type arguments (no turbofish); nested generic calls, generic methods, field/method access on type parameters
- **Generic aggregates** — `struct Pair<T>` / `enum Either<L,R>` specialize per concrete use (`Pair<int>`); works in signatures, literals, patterns, and inside generic bodies (spec-id remapping through monomorphization)
- **Traits** — `trait` declarations with bodyless signatures; `impl Trait for Type` validates required methods (Z0450–Z0454); static dispatch through generic instantiations
- **Where clauses** — `func f<T>(x: T) where T: Greet` enforced at instantiation (Z0456); multiple bounds supported
- **Classes** — `class` + `new Type(args)` positional constructors; single inheritance via `extends` (parent fields form layout prefix, methods resolve up the chain; Z0457/Z0458)
- **Ownership/borrow checking** — definite-assignment (Z0504), immutable assignment (Z0509), borrow conflicts (Z0505/6/8); `&T` types as `Ref` with auto-deref. No move semantics — runtime values are shared references
- **Async/await** — `async func` + postfix `expr.await`; eager run-to-completion semantics (no scheduler yet)
- **Channels** — `chan(cap)`, `send`, `recv`, `try_recv`, `close`; real pthread blocking/condvars natively, eager queues in zvm
- **Mutexes** — `mutex`, `acquire`, `release`, `try_acquire`; pthread-backed natively
- **Integer width checks** — literals range-checked per type incl. negated literals (Z0459); lexer accepts alphanumeric suffixes (`12i8`)

### Fixes
- `==` now compares across all int-width tags by value (`12i8 == 12`)
- Suffix literals like `12i8` no longer lex as `12i` + `8`
- Inherited class fields/methods work across multi-level chains; `new` constructors resolve inherited fields

### Tooling
- **`zedora lint`** — Z0501 unused-var / Z0502 unneeded-mut warnings
- **`zedora doc`** — wraps the zdoc generator (now a lib+bin)

## 1.0.6 — Unicode-Correct Strings

### Fixes
- **String indexing & slicing are now codepoint-based in native builds**: `"héllo"[1]` returned a garbage char and `"héllo"[0..2]` produced invalid UTF-8 (`h\uFFFD`) — the runtime indexed/sliced raw bytes while `len()`, `chars()`, and the interpreter were already codepoint-aware. Added UTF-8 helpers (`utf8_count`, `utf8_byte_off`, `utf8_decode_at`) so `s[i]`, `s[a..b]`, and `s[a..=b]` match zvm semantics exactly on non-ASCII text

## 1.0.5 — Real Casts & IR Fixes

### Language
- **`as` casts now convert**: `f as int`, `65 as char`, `'A' as int`, `1 as bool`, `42 as string`, `"42" as int`, `300 as u8` — previously a no-op in both backends (`1.9 as int` returned `1.9`). New `zrt_cast` runtime function covers bool/char/int-family/float/double/string with C-style truncation, sign/zero extension, and width masking; zvm converts values directly

### Fixes
- **`??` codegen**: the null-coalescing operator emitted its result `alloca` *after* a conditional branch terminator — invalid LLVM IR for any native build using `??`. Allocas now emit before the branch
- **Regression suite**: new `tests/regressions.test.zda` covering struct+enum coexistence, `?`, string/array `contains`, `starts_with`/`ends_with`, for-`continue`, block expressions, casts, `??`, `typeof`, `sizeof`

## 1.0.4 — Correctness Fixes

### Fixes
- **`self` type resolution**: struct `impl` methods no longer resolve `self` to an enum when both exist — struct/enum id spaces are separate and the bare-id check was ambiguous (broke any program combining struct methods + enums)
- **`?` operator codegen**: `let x = f()?` produced invalid LLVM IR (`ptr 257`, `%v%v261`) — native builds using `?` failed to compile
- **`try_expr` missing terminator**: the success path had no branch to the join label — invalid IR for any `?` use
- **String `contains`**: now dispatches on the runtime value tag — works on strings *and* arrays (was array-only, always false on strings)
- **`starts_with`/`ends_with`**: were both aliases for `contains` — now real prefix/suffix checks via `zrt_starts_with`/`zrt_ends_with`

## 1.0.3 — Block Closures & Persistent Captures

### Language
- **Block-bodied closures**: `|x: int| { let y = x * 2; y + 1 }` — closure bodies can now be full blocks with local bindings, statements, and a trailing expression
- **Block expressions**: `{ stmts; tail_expr }` usable anywhere an expression is expected; the value is the trailing expression (Void if absent)
- **Mutable persistent captures**: captured variables can be assigned inside closures and mutations persist across calls — `let c = { let mut n = 0; |i| { n = n + i; n } }` behaves like a proper stateful closure in both backends
- **Closure factories**: functions returning closures keep the captured environment alive (`fn adder(n: int) -> fn(int) -> int { |x| x + n }`)

### Fixes
- `continue` inside `for` loops no longer skips the increment — previously caused an infinite loop in native builds (interpreter was unaffected)
- Function signature convention: closures now take a hidden `ptr %env` parameter; capture slots alias the persistent environment directly (no per-call copying)

## 1.0.2 — Closure Captures

### Language
- **Closures capture enclosing locals by value**: `let f = |a| a + x` now works — every local visible at the closure's creation site is snapshotted into a hidden environment (leading params of the synthetic function). Works in both the interpreter and native AOT, including nested closures, closures in loops (per-iteration snapshots), aggregate captures, and immediately-invoked closure literals `(|x| x + y)(3)`
- **`|| expr` empty-parameter closures** now parse correctly (`||` lexes as a single token)
- **Parenthesized closure literals** `(|x| expr)` parse and can be called immediately — fixes a parser bug where the closing `)` was left unconsumed
- **Implicit tail return**: functions with a declared return type now return the last expression-statement's value in native builds, matching interpreter semantics (`fn f(n: int) -> int { n + 1 }`)

### Fixes
- Parser: error recovery no longer overflows the stack on unexpected EOF
- Function values (`let g = some_fn`) now go through the closure runtime path (`ZClosure`), fixing indirect calls of plain functions
- Synthetic closure functions no longer claim a real signature index

## 1.0.1 — Language Expansion

### Language
- **Slicing**: `s[a..b]`, `s[a..]`, `s[..b]`, `s[..]`, `s[a..=b]` on strings, arrays, and tuples; negative bounds count from the end; out-of-range bounds clamp
- **Char methods**: `to_upper`, `to_lower`, `is_digit`, `is_alpha`, `is_alnum`, `is_whitespace`, `is_upper`, `is_lower`
- **Universal stringify**: `.to_string()`, `.str()`, `.stringify()` on any type
- **String repetition**: `"ab" * 3`, `3 * "ab"`, and `"ab".repeat(3)`
- **Array concatenation**: `[1,2] + [3]`
- **Deep equality**: `==`/`!=` now compare arrays, structs, enums, and tuples structurally (both interpreter and native backend)
- **Option helpers**: `is_some()`, `is_none()`, `unwrap()`, `unwrap_or(d)`; bare `None` literal
- **Result helpers**: `is_ok()`, `is_err()`, `unwrap()`, `unwrap_or(d)`
- **Pretty printing**: `Option`/`Result` display as `Some(x)`/`None`/`Ok(x)`/`Err(e)` in the interpreter
- Range `..` is now lowest-precedence, fixing parses like `s[-5..]` and `0..n+1`

## 1.0.0 — First Stable Release

### Language
- Static type system: primitives (`int`, `double`, `float`, `bool`, `char`, `string`, `void`), arrays, tuples, structs, classes, enums, traits, generics (partial), `Option<T>`/`Result<T,E>`
- Functions, closures (`|x: int| expr`), recursion, methods via `impl`
- Control flow: `if/else`, `while`, `for x in iter`, `loop`, `break`, `continue`, `match` with payload patterns
- Error handling: `?` operator, `Result`/`Option` types
- String interpolation `"value: {expr}"`

### Compiler
- Modular Rust workspace: `zdiag`, `zlex`, `zast`, `zparse`, `zsem`, `zvm`, `zgen`, `zrt`
- Native AOT backend: emits LLVM IR, assembled and linked with `clang` against the C runtime (`runtime/zrt.c`)
- Optimization flags `-O0..-O3`, `--release`, debug info `-g`, `--emit-object`, `--target`
- Source-level diagnostics with codes, snippets, and suggestions
- Cross-module imports (`import foo.bar`, `import foo as f`)

### Tools
- `zedora` CLI: `new build run check test clean fmt emit-ir version help`
- `zpm` package manager: `init add remove install update list tree outdated info search publish audit clean doctor`
- `zdoc` documentation generator (Markdown API reference from `///` comments)
- `zedora-lsp` language server: diagnostics, completion, hover, symbols, formatting, semantic tokens

### Runtime
- C runtime (`runtime/zrt.c`): boxed aggregates, strings, arrays, structs, enums, IO, panic

### Known limitations
- Closures cannot capture enclosing locals
- No ownership/borrow checking yet (memory managed by runtime GC-free arena model — see docs)
- `async/await`, trait dynamic dispatch, and generics monomorphization are partial
- 128-bit ints map to i64 at runtime
