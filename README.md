# ⚡ Zedora

**A modern, statically typed systems language with a complete Rust toolchain.**

Zedora combines the readability of Python, the performance of native AOT
compilation, and the ergonomics of modern tooling — in one coherent language.

[![License: BSD-3-Clause](https://img.shields.io/badge/License-BSD--3--Clause-blue.svg)](LICENSE)

**📖 Documentation: https://zedora-docs.pages.dev/**

## Features

- **Native AOT compilation** — LLVM IR backend, linked with `clang` into real executables
- **Rich type system** — structs, classes, enums, traits, generics, `Option`/`Result`, pattern matching
- **Expressive syntax** — curly-brace blocks, optional semicolons, string interpolation, closures
- **Great diagnostics** — stable error codes, source snippets, suggestions
- **Full toolchain** — `zedora` CLI, `zpm` package manager, `zdoc`, `zedora-lsp`
- **Editor support** — VS Code extension + Zed extension
- **Standard library** — `std.math`, `std.string`, `std.convert`, and growing

## Quick start

```bash
# build the compiler (requires Rust stable + clang/LLVM)
git clone https://github.com/live-by-unix/zedora
cd zedora
cargo build --release

# create a project
./target/release/zedora new MyApp
cd MyApp

# write src/main.zda, then:
zedora run        # build natively and execute
zedora build -O3  # optimized release binary
zedora check      # type-check only
zedora test       # run tests/
```

```zedora
import std.math

func fib(n: int) -> int {
    if (n < 2) { return n }
    return fib(n - 1) + fib(n - 2)
}

func main() {
    for i in 0..10 {
        println("fib({i}) = {fib(i)}")
    }
}
```

## Repository layout

| Path | Contents |
|---|---|
| `crates/z*` | Compiler crates: diagnostics, lexer, AST, parser, semantics, VM, LLVM backend, runtime consts |
| `src/` | `zedora` CLI |
| `runtime/` | C runtime (`zrt.c`/`zrt.h`) linked into every binary |
| `std/` | Standard library (`.zda` modules) |
| `zpm/` | Package manager |
| `zdoc/` | Documentation generator |
| `zls/` | Language server (`zedora-lsp`) |
| `editors/` | VS Code + Zed extensions |
| `website/` | Documentation website (deployed at https://zedora-docs.pages.dev/) |
| `tests/`, `examples/` | Test programs and samples |
| `docs/` | Language specification |

## Commands

```bash
zedora new <name>      # scaffold a project
zedora build [file]    # AOT native build (-O0..-O3, --release, -g, --emit-object, --target)
zedora run [file]      # build + run
zedora check [file]    # type-check only
zedora test [dir]      # run .zda tests
zedora fmt             # canonical formatter
zedora clean           # remove artifacts
zedora emit-ir [file]  # dump LLVM IR
zedora lint [file]     # warnings (unused vars, unneeded mut)
zedora doc [path]      # generate Markdown API docs

zpm init|add|remove|install|update|list|tree|outdated|info|search|publish|audit|clean|doctor
zedora-lsp              # language server (stdio)
```

## Status

Zedora 1.0.0 is a working language: the compiler produces native binaries,
the interpreter runs `check`/`test`, and the toolchain (zpm, zdoc, LSP)
is functional. See [DEVELOPMENT_STATUS.md](DEVELOPMENT_STATUS.md) for the
honest, current state including known limitations.

## License

BSD-3-Clause — see [LICENSE](LICENSE).
