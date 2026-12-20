# Zedora Language Support

VS Code extension for the [Zedora](https://github.com/live-by-unix/zedora) language.

## Features

- Syntax highlighting for `.zda` files (TextMate grammar)
- Language configuration: brackets, comments, auto-closing, indentation
- Snippets for common constructs
- LSP integration via `zedora-lsp` (diagnostics, completion, hover, symbols, formatting, semantic tokens)
- Debug adapter configuration (`zedora` debug type)

## Requirements

- `zedora` and `zedora-lsp` on PATH (or set `zedora.path` / `zedora.lsp.path`)

## Install

```bash
cd editors/vscode
npm install
npm run compile
# package: vsce package  -> zedora-language-support-1.0.0.vsix
```

Then `code --install-extension zedora-language-support-1.0.0.vsix`.
