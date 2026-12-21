/* Zedora syntax highlighter — regex tokenizer for .zda sources. */
(function () {
  "use strict";

  var KEYWORDS = [
    "import","as","func","fn","let","var","const","if","else","while","for","in",
    "return","break","continue","struct","enum","impl","class","trait","interface",
    "match","type","where","true","false","null","pub","public","priv","private",
    "static","async","await","unsafe","extern","new","self","this","me","move",
    "ref","mut","defer","try","catch","throw","sizeof","alignof","typeof","is",
    "isnot","not","and","andalso","or","orelse","extends","final","override",
    "virtual","abstract","namespace","region","using","module","select","case",
    "default","loop","do","switch","goto","get","set","yield","from","with",
    "lock","fixed","checked","unchecked","operator","partial","record","init",
    "del","global","on","mod","xor","imp","like","base","until"
  ];
  var BUILTINS = [
    "print","println","eprint","eprintln","input","read_line","exit","panic",
    "assert","assert_eq","len","type_name","typeof"
  ];
  var TYPES = [
    "bool","char","string","int","i8","i16","i32","i64","i128","u8","u16","u32",
    "u64","u128","float","double","void","dyn","Option","Result","Some","None",
    "Ok","Err","Self"
  ];
  var kwSet = {}, tySet = {}, biSet = {};
  KEYWORDS.forEach(function (k) { kwSet[k] = 1; });
  TYPES.forEach(function (k) { tySet[k] = 1; });
  BUILTINS.forEach(function (k) { biSet[k] = 1; });

  function esc(s) { return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"); }

  // Master regex: order matters — comments/strings before operators.
  var RE = new RegExp([
    "(?<blockcomment>/\\*[\\s\\S]*?\\*/)",
    "(?<linecomment>//[^\\n]*)",
    "(?<string>\"(?:[^\"\\\\\\n]|\\\\.|\\{[^{}\\n]*(?:\\{[^{}]*\\}[^{}\\n]*)*\\})*\")",
    "(?<char>'(?:[^'\\\\\\n]|\\\\.)')",
    "(?<number>0[xX][0-9a-fA-F_]+[a-zA-Z0-9_]*|0[bB][01_]+[a-zA-Z0-9_]*|0[oO][0-7_]+[a-zA-Z0-9_]*|\\d[\\d_]*(?:\\.\\d[\\d_]*)?(?:[eE][+-]?\\d+)?[a-zA-Z_]*)",
    "(?<ident>[A-Za-z_$][A-Za-z0-9_$]*)",
    "(?<op><<=?|>>=?|\\.\\.=|\\.\\.|->|=>|==|!=|<=|>=|&&|\\|\\||\\+\\+|--|\\+=|-=|\\*=|/=|%=|&=|\\|=|\\^=|<<|>>|[-+*/%<>=!&|^~?:;,.(){}\\[\\]@#])"
  ].join("|"), "g");

  function classify(ident) {
    if (kwSet[ident]) return "tok-kw";
    if (biSet[ident]) return "tok-builtin";
    if (tySet[ident]) return "tok-ty";
    return null;
  }

  function tokenize(code) {
    var out = [];
    var last = 0;
    RE.lastIndex = 0;
    var m;
    while ((m = RE.exec(code)) !== null) {
      if (m.index > last) out.push(escapeHtml(code.slice(last, m.index)));
      var tok = m[0];
      var cls = null;
      if (m.groups.blockcomment !== undefined && m.groups.blockcomment !== null && tok.indexOf("/*") === 0) cls = "tok-com";
      else if (tok.indexOf("//") === 0) cls = "tok-com";
      else if (tok.charAt(0) === '"') cls = "tok-str";
      else if (tok.charAt(0) === "'") cls = "tok-str";
      else if (/^0[xXbBoO]|^\d/.test(tok)) cls = "tok-num";
      else if (/^[A-Za-z_$]/.test(tok)) cls = classify(tok) || (/^[A-Z]/.test(tok) ? "tok-ty" : "");
      out.push(cls ? '<span class="' + cls + '">' + escapeHtml(tok) + "</span>" : escapeHtml(tok));
      last = m.index + tok.length;
      if (m.index === RE.lastIndex) RE.lastIndex++; // safety
    }
    if (last < code.length) out.push(escapeHtml(code.slice(last)));
    return out.join("");
  }

  function escapeHtml(s) {
    return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  }

  function highlightAll() {
    document.querySelectorAll("pre.code[data-lang='zda'], pre.code[data-lang='zedora'], pre.code[data-lang='zedoraconsole']").forEach(function (pre) {
      var code = pre.querySelector("code");
      if (!code || code.dataset.highlighted) return;
      code.innerHTML = tokenize(code.textContent);
      code.dataset.highlighted = "1";
      // numbered lines
      if (pre.classList.contains("lineno")) {
        var lines = code.innerHTML.split("\n");
        code.innerHTML = lines.map(function (l) {
          return '<span class="ln">' + (l || " ") + "</span>";
        }).join("");
      }
    });
  }

  window.ZD_HIGHLIGHT = { highlightAll: highlightAll, tokenize: tokenize };
})();
