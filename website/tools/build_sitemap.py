#!/usr/bin/env python3
"""Regenerate website/sitemap.xml from the HTML pages."""
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# Canonical base URL for the deployed site. Update this if the docs are
# hosted somewhere other than GitHub Pages for this repository.
BASE = "https://live-by-unix.github.io/zedora/website/"


def main() -> int:
    urls = []
    for path in sorted(ROOT.rglob("*.html")):
        rel = path.relative_to(ROOT).as_posix()
        if rel == "404.html":
            continue
        urls.append((rel, "1.0" if rel == "index.html" else "0.8"))
    lines = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">',
    ]
    for rel, pri in urls:
        lines.append("  <url>")
        lines.append(f"    <loc>{BASE}{rel}</loc>")
        lines.append(f"    <priority>{pri}</priority>")
        lines.append("  </url>")
    lines.append("</urlset>")
    (ROOT / "sitemap.xml").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"wrote sitemap.xml with {len(urls)} urls")
    return 0


if __name__ == "__main__":
    sys.exit(main())
