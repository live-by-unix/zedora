# Security Policy

## Reporting a vulnerability

Please report security issues privately to the maintainers via GitHub
Security Advisories on `live-by-unix/zedora`, or by opening a private
discussion. Do not file public issues for unpatched vulnerabilities.

## Scope

- The `zedora` compiler and its Rust crates
- The `zrt` C runtime
- `zpm` package manager (registry client, archive extraction, checksums)
- `zdoc`, `zedora-lsp`

## Package security notes

- `zpm` verifies SHA-256 checksums from registry `x-checksum-sha256` headers
  and rejects archives containing path-traversal entries.
- Packages are source archives; `zpm` never executes install scripts.
- Pin dependencies with `Zedora.lock` for reproducible builds.

## Runtime notes

- Zedora v1 uses a garbage-collected-style runtime without Rust-style
  ownership enforcement; unsafe memory behavior is possible in `unsafe`
  blocks (planned). Do not rely on memory safety guarantees that are not
  yet implemented — see DEVELOPMENT_STATUS.md.
