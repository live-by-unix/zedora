//! zedora — the Zedora compiler CLI.
//!
//! Commands: new, build, run, check, test, clean, fmt, version, help.

use std::path::{Path, PathBuf};
use std::process::Command;

use zsem::{compile, CompileOptions};

const VERSION: &str = "1.1.0";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = dispatch(&args);
    std::process::exit(code);
}

fn dispatch(args: &[String]) -> i32 {
    if args.is_empty() {
        usage();
        return 0;
    }
    match args[0].as_str() {
        "new" => cmd_new(&args[1..]),
        "build" => cmd_build(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "check" => cmd_check(&args[1..]),
        "lint" => cmd_lint(&args[1..]),
        "doc" => cmd_doc(&args[1..]),
        "test" => cmd_test(&args[1..]),
        "clean" => cmd_clean(&args[1..]),
        "fmt" => cmd_fmt(&args[1..]),
        "emit-ir" => cmd_emit_ir(&args[1..]),
        "version" | "--version" | "-V" => {
            println!("zedora {}", VERSION);
            0
        }
        "help" | "--help" | "-h" => {
            usage();
            0
        }
        other => {
            eprintln!("error: unknown command '{}'", other);
            usage();
            2
        }
    }
}

fn usage() {
    println!("zedora {} — the Zedora compiler\n", VERSION);
    println!("USAGE:");
    println!("    zedora <COMMAND> [OPTIONS] [ARGS]\n");
    println!("COMMANDS:");
    println!("    new <name>          Create a new Zedora project");
    println!("    build [file.zda]    Compile to a native executable (AOT via LLVM)");
    println!("    run [file.zda]      Build and run a native executable");
    println!("    check [file.zda]    Type-check without code generation");
    println!("    lint [file.zda]      Lint: report warnings (unused vars, unneeded mut)");
    println!("    doc [path] [opts]    Generate Markdown API docs (zdoc)");
    println!("    test [dir]          Run tests in tests/ (default: tests/)");
    println!("    clean               Remove build artifacts");
    println!("    fmt [file.zda]      Format Zedora source code");
    println!("    emit-ir [file.zda]  Emit LLVM IR instead of a binary");
    println!("    version             Print version");
    println!("    help                Show this help");
    println!("\nOPTIONS (build/run):");
    println!("    -o, --output <f>    Output file name");
    println!("    -O, --opt <0-3>     Optimization level (default: 0; -O3 for release)");
    println!("    --release           Equivalent to -O3");
    println!("    -g, --debug         Emit debug info");
    println!("    --emit-object       Emit object file only");
    println!("    --target <triple>   LLVM target triple");
}

// ---------------- project / file discovery ----------------

fn find_source(args: &[String]) -> Option<PathBuf> {
    for a in args {
        if a.ends_with(".zda") && Path::new(a).exists() {
            return Some(PathBuf::from(a));
        }
    }
    if Path::new("Zedora.toml").exists() {
        for c in ["src/main.zda", "main.zda", "src/lib.zda"] {
            let p = Path::new(c);
            if p.exists() {
                return Some(p.to_path_buf());
            }
        }
    }
    if Path::new("main.zda").exists() {
        return Some(PathBuf::from("main.zda"));
    }
    None
}

fn module_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "main".into())
}

fn stdlib_root() -> PathBuf {
    if let Ok(d) = std::env::var("ZEDORA_STDLIB") {
        return PathBuf::from(d);
    }
    if let Ok(exe) = std::env::current_exe() {
        for base in [
            exe.parent().map(|p| p.join("../share/zedora")),
            exe.parent().map(|p| p.join("../../")),
            exe.parent().map(|p| p.join("../../../")),
        ]
        .into_iter()
        .flatten()
        {
            let b = base.canonicalize().unwrap_or(base);
            if b.join("std").exists() {
                return b;
            }
        }
    }
    PathBuf::from(".")
}

fn runtime_file() -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(d) = std::env::var("ZEDORA_RUNTIME") {
        cands.push(PathBuf::from(d).join("zrt.c"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            cands.push(p.join("../runtime/zrt.c"));
            cands.push(p.join("../../runtime/zrt.c"));
            cands.push(p.join("../../../runtime/zrt.c"));
        }
    }
    cands.push(PathBuf::from("runtime/zrt.c"));
    cands.push(PathBuf::from("../runtime/zrt.c"));
    cands.iter().find(|p| p.exists()).cloned()
}

fn compile_opts(path: &Path) -> CompileOptions {
    let mut opts = CompileOptions::default();
    opts.roots.push((module_name(path), path.to_path_buf()));
    opts.stdlib = stdlib_root();
    opts
}

fn do_compile(path: &Path) -> Result<zsem::TProgram, i32> {
    let opts = compile_opts(path);
    match compile(&opts) {
        Ok(p) => {
            if !p.diags.items.is_empty() {
                let s = p.diags.render(&p.map);
                eprint!("{}", s);
            }
            Ok(p)
        }
        Err(e) => {
            let s = e.diags.render(&e.map);
            eprint!("{}", s);
            Err(1)
        }
    }
}

// ---------------- commands ----------------

fn cmd_new(args: &[String]) -> i32 {
    let name = args.iter().find(|a| !a.starts_with('-')).cloned();
    let Some(name) = name else {
        eprintln!("error: usage: zedora new <name>");
        return 2;
    };
    let dir = PathBuf::from(&name);
    if dir.exists() {
        eprintln!("error: directory '{}' already exists", name);
        return 1;
    }
    let src = dir.join("src");
    if let Err(e) = std::fs::create_dir_all(&src) {
        eprintln!("error: {}", e);
        return 1;
    }
    let toml = format!("[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2021\"\nlicense = \"BSD-3-Clause\"\n\n[dependencies]\n", name);
    let main = format!("func main() {{\n    println(\"Hello, {}!\")\n}}\n", name);
    let _ = std::fs::write(dir.join("Zedora.toml"), toml);
    let _ = std::fs::write(src.join("main.zda"), main);
    let _ = std::fs::create_dir_all(dir.join("tests"));
    println!("Created Zedora project '{}' in {}", name, dir.display());
    println!("\nNext steps:");
    println!("    cd {}", name);
    println!("    zedora run");
    0
}

fn cmd_check(args: &[String]) -> i32 {
    let Some(path) = find_source(args) else {
        eprintln!("error: no .zda source file found (tried args, Zedora.toml, main.zda)");
        return 2;
    };
    match do_compile(&path) {
        Ok(_) => {
            println!("check: ok");
            0
        }
        Err(c) => c,
    }
}

fn cmd_lint(args: &[String]) -> i32 {
    let Some(path) = find_source(args) else {
        eprintln!("error: no .zda source file found");
        return 2;
    };
    let mut opts = compile_opts(&path);
    opts.lint = true;
    match compile(&opts) {
        Ok(p) => {
            let s = p.diags.render(&p.map);
            eprint!("{}", s);
            let w = p.diags.warnings();
            if p.diags.has_errors() {
                println!("lint: {} error(s), {} warning(s)", p.diags.errors(), w);
                1
            } else {
                println!("lint: ok ({} warning(s))", w);
                0
            }
        }
        Err(e) => {
            eprint!("{}", e.diags.render(&e.map));
            1
        }
    }
}

fn cmd_doc(args: &[String]) -> i32 {
    zdoc::run(args)
}

fn cmd_emit_ir(args: &[String]) -> i32 {
    let Some(path) = find_source(args) else {
        eprintln!("error: no .zda source file found");
        return 2;
    };
    let prog = match do_compile(&path) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let ir = zgen::compile_ir(&prog);
    print!("{}", ir);
    0
}

#[derive(Clone)]
struct BuildOpts {
    output: Option<String>,
    opt: u32,
    debug: bool,
    emit_object: bool,
    target: Option<String>,
}

fn parse_build_opts(args: &[String]) -> (BuildOpts, Vec<String>) {
    let mut o = BuildOpts {
        output: None,
        opt: 0,
        debug: false,
        emit_object: false,
        target: None,
    };
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                o.output = args.get(i).cloned();
            }
            "-O" | "--opt" => {
                i += 1;
                o.opt = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0).min(3);
            }
            "--release" => o.opt = 3,
            "-g" | "--debug" => o.debug = true,
            "--emit-object" => o.emit_object = true,
            "--target" => {
                i += 1;
                o.target = args.get(i).cloned();
            }
            s if s.starts_with("-O") && s.len() > 2 => {
                o.opt = s[2..].parse().unwrap_or(0).min(3);
            }
            s => rest.push(s.to_string()),
        }
        i += 1;
    }
    (o, rest)
}

fn cmd_build(args: &[String]) -> i32 {
    let (opts, rest) = parse_build_opts(args);
    let Some(path) = find_source(&rest) else {
        eprintln!("error: no .zda source file found");
        return 2;
    };
    build_native(&path, &opts)
}

fn cmd_run(args: &[String]) -> i32 {
    let (opts, rest) = parse_build_opts(args);
    let Some(path) = find_source(&rest) else {
        eprintln!("error: no .zda source file found");
        return 2;
    };
    let tmp = std::env::temp_dir().join(format!("zedora_run_{}", std::process::id()));
    let mut o2 = opts.clone();
    o2.output = Some(tmp.to_string_lossy().to_string());
    let code = build_native(&path, &o2);
    if code != 0 {
        return code;
    }
    let status = Command::new(&tmp).status();
    let _ = std::fs::remove_file(&tmp);
    match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error: failed to execute: {}", e);
            1
        }
    }
}

fn build_native(path: &Path, opts: &BuildOpts) -> i32 {
    let prog = match do_compile(path) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let ir = zgen::compile_ir(&prog);
    let out_base = opts.output.clone().unwrap_or_else(|| {
        path.file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "a.out".into())
    });
    let work = std::env::temp_dir().join(format!(
        "zedora_{}_{}",
        std::process::id(),
        out_base.replace('/', "_")
    ));
    let ll = format!("{}.ll", work.display());
    if let Err(e) = std::fs::write(&ll, &ir) {
        eprintln!("error: cannot write {}: {}", ll, e);
        return 1;
    }
    let zrt = match runtime_file() {
        Some(p) => p,
        None => {
            eprintln!("error: cannot locate runtime/zrt.c — set ZEDORA_RUNTIME");
            return 1;
        }
    };
    let mut cmd = Command::new("clang");
    cmd.arg(&ll).arg(&zrt);
    if opts.emit_object {
        cmd.arg("-c").arg("-o").arg(&out_base);
    } else {
        cmd.arg("-o").arg(&out_base);
    }
    let optflag = format!("-O{}", opts.opt);
    cmd.arg(&optflag).arg("-lm").arg("-lpthread");
    if opts.debug {
        cmd.arg("-g");
    }
    if let Some(t) = &opts.target {
        cmd.arg(format!("--target={}", t));
    }
    let out = cmd.output();
    let _ = std::fs::remove_file(&ll);
    match out {
        Ok(o) if o.status.success() => {
            if !opts.emit_object {
                eprintln!("  built {} (O{})", out_base, opts.opt);
            }
            0
        }
        Ok(o) => {
            eprint!("{}", String::from_utf8_lossy(&o.stderr));
            eprintln!("error: compilation failed");
            1
        }
        Err(e) => {
            eprintln!("error: clang not found: {}", e);
            1
        }
    }
}

fn cmd_test(args: &[String]) -> i32 {
    let dir = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("tests"));
    let mut files = Vec::new();
    collect_zda(&dir, &mut files);
    files.sort();
    if files.is_empty() {
        println!("no tests found in {}", dir.display());
        return 0;
    }
    let mut pass = 0;
    let mut fail = 0;
    for f in &files {
        let name = f
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        match do_compile(f) {
            Ok(prog) => {
                let mut vm = zvm::Vm::new(&prog);
                let code = vm.run_main();
                if code == 0 && vm.had_error.is_none() {
                    println!("test {} ... ok", name);
                    pass += 1;
                } else {
                    println!("test {} ... FAILED (exit {})", name, code);
                    fail += 1;
                }
            }
            Err(_) => {
                println!("test {} ... FAILED (compile)", name);
                fail += 1;
            }
        }
    }
    println!("\n{} passed; {} failed", pass, fail);
    if fail > 0 {
        1
    } else {
        0
    }
}

fn collect_zda(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_zda(&p, out);
            } else if p.extension().map(|x| x == "zda").unwrap_or(false) {
                out.push(p);
            }
        }
    }
}

fn cmd_clean(_args: &[String]) -> i32 {
    let mut removed = 0;
    for entry in ["build", "dist", "target-zedora"] {
        let p = PathBuf::from(entry);
        if p.is_dir() {
            if std::fs::remove_dir_all(&p).is_ok() {
                println!("removed {}", entry);
                removed += 1;
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(".") {
        for e in rd.flatten() {
            let p = e.path();
            if let Some(ext) = p.extension() {
                if ext == "ll" || ext == "bc" || ext == "o" {
                    let _ = std::fs::remove_file(&p);
                    removed += 1;
                }
            }
        }
    }
    if removed == 0 {
        println!("nothing to clean");
    }
    0
}

fn cmd_fmt(args: &[String]) -> i32 {
    let files: Vec<PathBuf> = if args.is_empty() {
        let mut v = Vec::new();
        for d in ["src", "tests", "."] {
            collect_zda(Path::new(d), &mut v);
        }
        v.sort();
        v.dedup();
        v
    } else {
        args.iter()
            .filter(|a| a.ends_with(".zda"))
            .map(PathBuf::from)
            .collect()
    };
    if files.is_empty() {
        eprintln!("error: no .zda files found");
        return 2;
    }
    for f in &files {
        match std::fs::read_to_string(f) {
            Ok(src) => {
                let out = format_source(&src);
                if out != src {
                    let _ = std::fs::write(f, &out);
                    println!("formatted {}", f.display());
                }
            }
            Err(e) => {
                eprintln!("error: {}: {}", f.display(), e);
                return 1;
            }
        }
    }
    0
}

/// Canonical formatter: normalize whitespace, indentation, trailing newline.
fn format_source(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut indent = 0i32;
    for raw in src.replace("\r\n", "\n").lines() {
        let line = raw.trim_end();
        let t = line.trim_start();
        let closes = t.starts_with('}') || t.starts_with(')') || t.starts_with(']');
        if closes {
            indent = (indent - 1).max(0);
        }
        if !t.is_empty() {
            for _ in 0..indent {
                out.push_str("    ");
            }
            out.push_str(t);
            out.push('\n');
        } else {
            out.push('\n');
        }
        let opens = t.matches('{').count() as i32 - t.matches('}').count() as i32;
        indent = (indent + opens).max(0);
    }
    let mut res = String::with_capacity(out.len());
    let mut blanks = 0;
    for l in out.lines() {
        if l.trim().is_empty() {
            blanks += 1;
            if blanks > 1 {
                continue;
            }
        } else {
            blanks = 0;
        }
        res.push_str(l);
        res.push('\n');
    }
    while res.ends_with("\n\n") {
        res.pop();
    }
    if !res.ends_with('\n') {
        res.push('\n');
    }
    res
}
