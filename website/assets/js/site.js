/* Zedora documentation site — chrome, navigation, search, theme.
 *
 * Pages only need to provide:
 *   <main id="zd-content"><article>...content...</article></main>
 * plus <meta name="site-prefix" content="../"> (or "./" for root pages)
 * and script tags for search-index.js, highlight.js, site.js.
 * Everything else (header, sidebar, TOC, pager, footer, search) is injected.
 */
(function () {
  "use strict";

  var prefix = (document.querySelector('meta[name="site-prefix"]') || {}).content || "./";

  // Central navigation definition. `u` is relative to the website root.
  var NAV = [
    { section: "Getting Started", items: [
      { t: "Installation", u: "getting-started/installation.html" },
      { t: "Quickstart", u: "getting-started/quickstart.html" },
      { t: "Project Structure", u: "getting-started/project-structure.html" }
    ]},
    { section: "Language", items: [
      { t: "Language Overview", u: "language/overview.html" },
      { t: "Lexical Structure", u: "language/lexical-structure.html" },
      { t: "Types", u: "language/types.html" },
      { t: "Variables & Bindings", u: "language/variables.html" },
      { t: "Functions & Closures", u: "language/functions.html" },
      { t: "Control Flow", u: "language/control-flow.html" },
      { t: "Operators & Expressions", u: "language/operators.html" },
      { t: "Strings & Interpolation", u: "language/strings.html" },
      { t: "Arrays & Slicing", u: "language/arrays.html" },
      { t: "Structs & impl", u: "language/structs.html" },
      { t: "Enums", u: "language/enums.html" },
      { t: "Pattern Matching", u: "language/pattern-matching.html" },
      { t: "Error Handling", u: "language/error-handling.html" },
      { t: "Modules & Imports", u: "language/modules.html" },
      { t: "Generics, Traits & Classes", u: "language/generics-traits.html" },
      { t: "Memory Model", u: "language/memory-model.html" },
      { t: "Concurrency", u: "language/concurrency.html" }
    ]},
    { section: "Compiler", items: [
      { t: "Compiler Overview", u: "compiler/overview.html" },
      { t: "Compilation Pipeline", u: "compiler/pipeline.html" },
      { t: "LLVM Backend", u: "compiler/llvm-backend.html" },
      { t: "Troubleshooting Builds", u: "compiler/troubleshooting.html" }
    ]},
    { section: "Binaries", items: [
      { t: "Native Executables", u: "binaries/executables.html" },
      { t: "Platforms & Targets", u: "binaries/platforms.html" }
    ]},
    { section: "Command Line", items: [
      { t: "CLI Reference", u: "cli/index.html" },
      { t: "Compiler Flags", u: "flags/index.html" }
    ]},
    { section: "Standard Library", items: [
      { t: "Standard Library", u: "standard-library/index.html" },
      { t: "std.math", u: "standard-library/math.html" },
      { t: "std.string", u: "standard-library/string.html" },
      { t: "std.convert", u: "standard-library/convert.html" }
    ]},
    { section: "Reference", items: [
      { t: "Builtin Functions", u: "reference/builtins.html" },
      { t: "Builtin Methods", u: "reference/methods.html" },
      { t: "Keywords", u: "reference/keywords.html" }
    ]},
    { section: "Diagnostics", items: [
      { t: "Diagnostics Index", u: "diagnostics/index.html" }
    ]},
    { section: "Guides", items: [
      { t: "Building from Source", u: "guides/building-from-source.html" },
      { t: "Testing Zedora Programs", u: "guides/testing.html" },
      { t: "Using zpm", u: "guides/zpm.html" },
      { t: "Using zdoc", u: "guides/zdoc.html" },
      { t: "Editors & zls", u: "guides/editors.html" },
      { t: "Deploying Binaries", u: "guides/deployment.html" }
    ]},
    { section: "Project", items: [
      { t: "Development Status", u: "status.html" }
    ]}
  ];

  function flatNav() {
    var flat = [];
    NAV.forEach(function (s) { s.items.forEach(function (it) { flat.push({ s: s.section, it: it }); }); });
    return flat;
  }

  function currentPath() {
    var parts = location.pathname.split("/");
    var wi = parts.indexOf("website");
    if (wi >= 0) {
      var rel = parts.slice(wi + 1).join("/");
      return rel || "index.html";
    }
    // file:// or other hosting: use the last two segments heuristic
    var tail = [];
    for (var i = parts.length - 1; i >= 0; i--) {
      if (parts[i] === "") continue;
      tail.unshift(parts[i]);
      if (tail.length === 2) break;
    }
    return tail.join("/");
  }

  /* ---------- chrome injection ---------- */
  function el(tag, cls, html) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (html !== undefined) e.innerHTML = html;
    return e;
  }

  function buildChrome() {
    var main = document.getElementById("zd-content");
    if (!main) return;
    var article = main.querySelector("article") || main;

    // header
    var header = el("header", "site-header");
    header.innerHTML =
      '<button class="icon-btn menu-btn" id="menu-btn" aria-label="Open navigation">&#9776;</button>' +
      '<a class="brand" href="' + prefix + 'index.html"><img src="' + prefix + 'assets/images/logo.svg" alt="Zedora logo"> Zedora <span class="tag">Docs</span></a>' +
      '<div class="header-search" id="search-btn" role="button" tabindex="0" aria-label="Search documentation">' +
        '<span>Search docs\u2026</span><kbd>/</kbd></div>' +
      '<div class="header-actions">' +
        '<a class="gh-link" href="https://github.com/live-by-unix/zedora" aria-label="Zedora on GitHub">GitHub</a>' +
        '<button class="icon-btn" id="theme-btn" aria-label="Toggle color theme">\u263E</button>' +
      "</div>";

    var overlay = el("div", "drawer-overlay");
    overlay.id = "drawer-overlay";

    var layout = el("div", "layout");
    var sidebar = el("nav", "sidebar");
    sidebar.id = "sidebar";
    sidebar.setAttribute("aria-label", "Documentation");
    var navBox = el("div");
    navBox.id = "sidebar-nav";
    sidebar.appendChild(navBox);

    var mainWrap = el("div", "main");
    var wrap = el("div", "article-wrap");
    var bc = el("nav", "breadcrumbs");
    bc.id = "breadcrumbs";
    article.insertBefore(bc, article.firstChild);
    var pager = el("div", "pager");
    pager.id = "pager";
    article.appendChild(pager);
    var toc = el("aside", "toc");
    toc.id = "toc";
    wrap.appendChild(article);
    wrap.appendChild(toc);
    mainWrap.appendChild(wrap);
    layout.appendChild(sidebar);
    layout.appendChild(mainWrap);

    var footer = el("footer", "site-footer",
      'Zedora documentation &middot; BSD-3-Clause &middot; ' +
      '<a href="https://github.com/live-by-unix/zedora">Source on GitHub</a> &middot; ' +
      '<a href="' + prefix + 'status.html">Development status</a>');

    var search = el("div", "search-overlay");
    search.id = "search-overlay";
    search.innerHTML =
      '<div class="search-box" role="dialog" aria-label="Search">' +
        '<input id="search-input" type="text" placeholder="Search documentation\u2026" autocomplete="off" aria-label="Search query">' +
        '<div class="search-results" id="search-results"></div>' +
        '<div class="search-hint">&uarr;&darr; navigate &middot; Enter open &middot; Esc close</div>' +
      "</div>";

    document.body.insertBefore(header, document.body.firstChild);
    document.body.appendChild(overlay);
    document.body.appendChild(layout);
    document.body.appendChild(footer);
    document.body.appendChild(search);
    main.remove();
  }

  /* ---------- nav / breadcrumbs / pager ---------- */
  function buildNav() {
    var cur = currentPath();
    var html = "";
    NAV.forEach(function (sec) {
      html += '<div class="sec">' + sec.section + "</div>";
      sec.items.forEach(function (it) {
        var active = it.u === cur ? " active" : "";
        html += '<a class="sub' + active + '" href="' + prefix + it.u + '">' + it.t + "</a>";
      });
    });
    var sb = document.getElementById("sidebar-nav");
    if (sb) sb.innerHTML = html;

    var bc = document.getElementById("breadcrumbs");
    if (bc && cur !== "index.html") {
      var secName = "", pageTitle = "";
      NAV.forEach(function (s) {
        s.items.forEach(function (it) {
          if (it.u === cur) { secName = s.section; pageTitle = it.t; }
        });
      });
      if (pageTitle) {
        bc.innerHTML = '<a href="' + prefix + 'index.html">Docs</a> / ' +
          (secName ? "<span>" + secName + "</span> / " : "") + "<span>" + pageTitle + "</span>";
      } else {
        bc.innerHTML = '<a href="' + prefix + 'index.html">Docs</a>';
      }
    }

    var flat = flatNav();
    var idx = -1;
    flat.forEach(function (f, i) { if (f.it.u === cur) idx = i; });
    var pager = document.getElementById("pager");
    if (pager && idx >= 0) {
      var prev = idx > 0 ? flat[idx - 1] : null;
      var next = idx < flat.length - 1 ? flat[idx + 1] : null;
      var ph = "";
      if (prev) ph += '<a class="prev" href="' + prefix + prev.it.u + '"><span class="dir">&larr; ' + prev.s + '</span>' + prev.it.t + "</a>";
      else ph += '<span class="empty"></span>';
      if (next) ph += '<a class="next" href="' + prefix + next.it.u + '"><span class="dir">' + next.s + ' &rarr;</span>' + next.it.t + "</a>";
      else ph += '<span class="empty"></span>';
      pager.innerHTML = ph;
    } else if (pager) {
      pager.innerHTML = '<a class="prev" href="' + prefix + 'index.html"><span class="dir">&larr; Docs</span>Home</a><span class="empty"></span>';
    }
  }

  /* ---------- TOC ---------- */
  function buildToc() {
    var article = document.querySelector(".article-wrap article");
    var toc = document.getElementById("toc");
    if (!article || !toc) return;
    var heads = article.querySelectorAll("h2[id], h3[id]");
    if (!heads.length) { toc.style.display = "none"; return; }
    var html = '<div class="toc-title">On this page</div>';
    heads.forEach(function (h) {
      html += '<a class="' + (h.tagName === "H3" ? "h3" : "") + '" href="#' + h.id + '">' + h.textContent + "</a>";
    });
    toc.innerHTML = html;
    var links = toc.querySelectorAll("a");
    var map = {};
    links.forEach(function (a) { map[a.getAttribute("href").slice(1)] = a; });
    if ("IntersectionObserver" in window) {
      var obs = new IntersectionObserver(function (entries) {
        entries.forEach(function (e) {
          if (e.isIntersecting) {
            links.forEach(function (l) { l.classList.remove("active"); });
            var a = map[e.target.id];
            if (a) a.classList.add("active");
          }
        });
      }, { rootMargin: "-10% 0px -80% 0px" });
      heads.forEach(function (h) { obs.observe(h); });
    }
  }

  /* ---------- theme ---------- */
  function applyTheme(t) {
    document.documentElement.setAttribute("data-theme", t);
    var b = document.getElementById("theme-btn");
    if (b) b.innerHTML = t === "dark" ? "&#9788;" : "&#9789;";
    try { localStorage.setItem("zd-theme", t); } catch (e) {}
  }
  function initTheme() {
    var t = null;
    try { t = localStorage.getItem("zd-theme"); } catch (e) {}
    if (!t) t = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
    applyTheme(t);
    var b = document.getElementById("theme-btn");
    if (b) b.addEventListener("click", function () {
      applyTheme(document.documentElement.getAttribute("data-theme") === "dark" ? "light" : "dark");
    });
  }

  /* ---------- copy buttons ---------- */
  function addCopyButtons() {
    document.querySelectorAll("pre.code").forEach(function (pre) {
      if (pre.querySelector(".copy-btn")) return;
      var b = document.createElement("button");
      b.className = "copy-btn";
      b.type = "button";
      b.textContent = "Copy";
      b.addEventListener("click", function () {
        var code = pre.querySelector("code");
        var text = code ? code.innerText : pre.innerText;
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(text).then(done, fallback);
        } else fallback();
        function done() { flash("Copied!"); }
        function fallback() {
          var ta = document.createElement("textarea");
          ta.value = text; document.body.appendChild(ta); ta.select();
          try { document.execCommand("copy"); flash("Copied!"); } catch (e) {}
          document.body.removeChild(ta);
        }
        function flash(msg) { b.textContent = msg; setTimeout(function () { b.textContent = "Copy"; }, 1500); }
      });
      pre.appendChild(b);
    });
  }

  /* ---------- search ---------- */
  var searchState = { q: "", results: [], sel: -1 };

  function searchIndex() {
    var idx = window.ZD_SEARCH || [];
    var terms = searchState.q.toLowerCase().split(/\s+/).filter(Boolean);
    if (!terms.length) return [];
    var scored = [];
    idx.forEach(function (item) {
      var title = (item.t || "").toLowerCase();
      var desc = (item.d || "").toLowerCase();
      var body = (item.c || "").toLowerCase();
      var score = 0, matched = true;
      terms.forEach(function (term) {
        var s = 0;
        if (title.indexOf(term) >= 0) s += 10;
        if (desc.indexOf(term) >= 0) s += 4;
        if (body.indexOf(term) >= 0) { s += 2; if (body.indexOf(term) < 3000) s += 1; }
        if (s === 0) matched = false;
        score += s;
      });
      if (matched && score > 0) scored.push({ item: item, score: score });
    });
    scored.sort(function (a, b) { return b.score - a.score; });
    return scored.slice(0, 20);
  }

  function escapeHtml(s) {
    return String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  }

  function snippet(item) {
    var terms = searchState.q.toLowerCase().split(/\s+/).filter(Boolean);
    var body = (item.c || "").replace(/\s+/g, " ");
    var pos = -1, ti = 0;
    for (var i = 0; i < terms.length; i++) {
      pos = body.toLowerCase().indexOf(terms[i]);
      if (pos >= 0) { ti = i; break; }
    }
    if (pos < 0) return escapeHtml((item.d || "").slice(0, 160));
    var start = Math.max(0, pos - 60);
    var s = (start > 0 ? "\u2026" : "") + body.slice(start, pos + 180) + (pos + 180 < body.length ? "\u2026" : "");
    var t = terms[ti].replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    var re = new RegExp("(" + t + ")", "i");
    return escapeHtml(s).replace(re, "<mark>$1</mark>");
  }

  function renderSearch() {
    var box = document.getElementById("search-results");
    var input = document.getElementById("search-input");
    if (!box) return;
    var res = searchIndex();
    searchState.results = res;
    searchState.sel = res.length ? 0 : -1;
    if (!res.length) {
      box.innerHTML = '<div class="search-empty">No results for &ldquo;' +
        escapeHtml(input ? input.value : searchState.q) + "&rdquo;</div>";
      return;
    }
    box.innerHTML = res.map(function (r, i) {
      return '<a class="search-result' + (i === 0 ? " sel" : "") + '" data-i="' + i + '" href="' +
        prefix + r.item.u + '">' +
        '<div class="rt">' + escapeHtml(r.item.t) + "</div>" +
        '<div class="rs">' + escapeHtml(r.item.s || "") + "</div>" +
        '<div class="rd">' + snippet(r.item) + "</div></a>";
    }).join("");
    box.querySelectorAll(".search-result").forEach(function (a) {
      a.addEventListener("click", closeSearch);
    });
  }

  function openSearch() {
    var ov = document.getElementById("search-overlay");
    if (!ov) return;
    ov.classList.add("open");
    var input = document.getElementById("search-input");
    if (input) { input.value = ""; searchState.q = ""; input.focus(); renderSearch(); }
  }
  function closeSearch() {
    var ov = document.getElementById("search-overlay");
    if (ov) ov.classList.remove("open");
  }

  function initSearch() {
    var input = document.getElementById("search-input");
    var ov = document.getElementById("search-overlay");
    var btn = document.getElementById("search-btn");
    if (!ov || !input || !btn) return;
    ov.addEventListener("click", function (e) { if (e.target === ov) closeSearch(); });
    btn.addEventListener("click", openSearch);
    btn.addEventListener("keydown", function (e) { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); openSearch(); } });
    input.addEventListener("input", function () {
      searchState.q = input.value;
      renderSearch();
    });
    input.addEventListener("keydown", function (e) {
      var res = searchState.results;
      if (e.key === "ArrowDown") {
        e.preventDefault();
        if (res.length) { searchState.sel = (searchState.sel + 1) % res.length; highlightSel(); }
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        if (res.length) { searchState.sel = (searchState.sel - 1 + res.length) % res.length; highlightSel(); }
      } else if (e.key === "Enter") {
        e.preventDefault();
        var elx = document.querySelector('.search-result[data-i="' + searchState.sel + '"]');
        if (elx) { window.location.href = elx.getAttribute("href"); closeSearch(); }
      } else if (e.key === "Escape") {
        closeSearch();
      }
    });
    document.addEventListener("keydown", function (e) {
      var tag = document.activeElement && document.activeElement.tagName;
      if (e.key === "/" && !e.ctrlKey && !e.metaKey && tag !== "INPUT" && tag !== "TEXTAREA") {
        e.preventDefault();
        openSearch();
      } else if (e.key === "Escape") {
        closeSearch();
      }
    });
  }
  function highlightSel() {
    document.querySelectorAll(".search-result").forEach(function (el, i) {
      el.classList.toggle("sel", i === searchState.sel);
      if (i === searchState.sel) el.scrollIntoView({ block: "nearest" });
    });
  }

  /* ---------- mobile drawer ---------- */
  function initDrawer() {
    var btn = document.getElementById("menu-btn");
    var sb = document.getElementById("sidebar");
    var ov = document.getElementById("drawer-overlay");
    if (!btn || !sb) return;
    btn.addEventListener("click", function () {
      sb.classList.toggle("open");
      if (ov) ov.classList.toggle("open", sb.classList.contains("open"));
    });
    if (ov) ov.addEventListener("click", function () {
      sb.classList.remove("open");
      ov.classList.remove("open");
    });
    sb.querySelectorAll("a").forEach(function (a) {
      a.addEventListener("click", function () {
        sb.classList.remove("open");
        if (ov) ov.classList.remove("open");
      });
    });
  }

  function start() {
    buildChrome();
    initTheme();
    buildNav();
    buildToc();
    addCopyButtons();
    initSearch();
    initDrawer();
    if (window.ZD_HIGHLIGHT) window.ZD_HIGHLIGHT.highlightAll();
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", start);
  } else {
    start();
  }
})();
