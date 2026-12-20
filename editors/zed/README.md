# Zedora for Zed

Zed extension for the Zedora language.

## Components

- `extension.toml` — extension manifest
- `grammars/zedora.scm` — tree-sitter grammar placeholder (highlighting is
  primarily delivered through `zedora-lsp` semantic tokens)
- `languages/zedora/` — language config, indent rules, highlight queries
- Language server: `zedora-lsp` (built from this repo's `zls/` crate)

## Install

Build `zedora-lsp` (`cargo build -p zedora-lsp`) and ensure it is on `PATH`,
then install this extension directory into `~/.config/zed/extensions/zedora`.
