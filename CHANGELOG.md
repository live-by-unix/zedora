# Changelog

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
