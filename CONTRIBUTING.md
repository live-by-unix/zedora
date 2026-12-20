# Contributing to Zedora

Thanks for your interest! Zedora is developed in the open.

## Setup

```bash
cargo build --workspace
```

Requires Rust (stable) and `clang`/`llvm` for native builds.

## Layout

- `crates/z*` — compiler front-end and backends
- `src/` — `zedora` CLI
- `zpm/`, `zdoc/`, `zls/` — package manager, doc generator, language server
- `runtime/` — C runtime linked into every native binary
- `std/` — standard library (`.zda` modules)
- `tests/`, `examples/` — test programs and samples

## Checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace
zedora test tests
```

## Language changes

1. Update the lexer/parser/AST first, then semantics, then both backends
   (`zvm` interpreter and `zgen` LLVM IR) — they must stay in sync.
2. Tag constants in `crates/zgen` must match `runtime/zrt.h`.
3. Document syntax in `docs/language-spec.md`.

## Style

- Rust: `cargo fmt`, idiomatic, minimal comments.
- Zedora: see `docs/style.md`.
