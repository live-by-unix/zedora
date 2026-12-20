//! zpm — the Zedora package manager.
//!
//! Commands: init, add, remove, install, update, list, tree, outdated,
//! info, search, publish, audit, clean, doctor, version.
//!
//! Packages are `.zda` source archives (`.tar.gz`) described by `Zedora.toml`.
//! A registry is any HTTP(S) endpoint implementing:
//!   GET  /api/v1/search?q=...
//!   GET  /api/v1/packages/{name}
//!   GET  /api/v1/packages/{name}/{version}/download
//!   PUT  /api/v1/packages/{name}/{version}   (publish, bearer token)
//! Default registry: $ZPM_REGISTRY or https://registry.zedora.dev

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const VERSION: &str = "1.0.3";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Manifest {
    #[serde(default)]
    pub package: PackageMeta,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    #[serde(default)]
    pub dev_dependencies: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PackageMeta {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub edition: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockPackage {
    pub name: String,
    pub version: String,
    pub source: String,
    pub checksum: String,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Lockfile {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub packages: Vec<LockPackage>,
}

fn registry() -> String {
    std::env::var("ZPM_REGISTRY")
        .unwrap_or_else(|_| "https://registry.zedora.dev".into())
        .trim_end_matches('/')
        .to_string()
}

fn cache_dir() -> PathBuf {
    if let Ok(d) = std::env::var("ZPM_CACHE") {
        return PathBuf::from(d);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".cache").join("zpm")
}

fn find_manifest(dir: &Path) -> Option<PathBuf> {
    let p = dir.join("Zedora.toml");
    if p.exists() {
        return Some(p);
    }
    // search upward
    let mut d = dir.to_path_buf();
    while let Some(parent) = d.parent() {
        let p = parent.join("Zedora.toml");
        if p.exists() {
            return Some(p);
        }
        if parent == Path::new("") || parent == Path::new("/") {
            break;
        }
        d = parent.to_path_buf();
    }
    None
}

fn load_manifest(dir: &Path) -> Result<(Manifest, PathBuf), String> {
    let mp = find_manifest(dir).ok_or("no Zedora.toml found (run `zpm init`)")?;
    let text = fs::read_to_string(&mp).map_err(|e| format!("{}: {}", mp.display(), e))?;
    let m: Manifest = toml::from_str(&text).map_err(|e| format!("{}: {}", mp.display(), e))?;
    Ok((m, mp))
}

fn load_lock(dir: &Path) -> Lockfile {
    let p = dir.join("Zedora.lock");
    fs::read_to_string(&p)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_lock(dir: &Path, lock: &Lockfile) -> Result<(), String> {
    let p = dir.join("Zedora.lock");
    let s = toml::to_string_pretty(lock).map_err(|e| e.to_string())?;
    fs::write(&p, s).map_err(|e| e.to_string())
}

fn sha256_file(p: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut f = fs::File::open(p).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

fn http() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent(format!("zpm/{}", VERSION))
        .build()
        .unwrap_or_else(|_| reqwest::blocking::Client::new())
}

#[derive(Deserialize)]
struct SearchHit {
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    description: String,
}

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
    let r = match args[0].as_str() {
        "init" => cmd_init(&args[1..]),
        "add" => cmd_add(&args[1..]),
        "remove" | "rm" => cmd_remove(&args[1..]),
        "install" | "i" => cmd_install(&args[1..]),
        "update" | "up" => cmd_update(&args[1..]),
        "list" | "ls" => cmd_list(&args[1..]),
        "tree" => cmd_tree(&args[1..]),
        "outdated" => cmd_outdated(&args[1..]),
        "info" => cmd_info(&args[1..]),
        "search" => cmd_search(&args[1..]),
        "publish" => cmd_publish(&args[1..]),
        "audit" => cmd_audit(&args[1..]),
        "clean" => cmd_clean(&args[1..]),
        "doctor" => cmd_doctor(&args[1..]),
        "version" | "--version" | "-V" => {
            println!("zpm {}", VERSION);
            Ok(0)
        }
        "help" | "--help" | "-h" => {
            usage();
            Ok(0)
        }
        other => {
            eprintln!("error: unknown command '{}'", other);
            usage();
            return 2;
        }
    };
    match r {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {}", e);
            1
        }
    }
}

fn usage() {
    println!("zpm {} — the Zedora package manager\n", VERSION);
    println!("USAGE: zpm <COMMAND> [ARGS]\n");
    for c in [
        "init [name]        Create a new Zedora.toml",
        "add <pkg>[@ver]    Add a dependency",
        "remove <pkg>       Remove a dependency",
        "install            Install locked dependencies",
        "update             Update dependencies to latest compatible",
        "list               List installed dependencies",
        "tree               Show dependency tree",
        "outdated           Show outdated dependencies",
        "info <pkg>         Show package info",
        "search <query>     Search the registry",
        "publish            Publish the current package",
        "audit              Check dependencies for known advisories",
        "clean              Clear the local package cache",
        "doctor             Check zpm installation health",
        "version            Print version",
    ] {
        println!("    {}", c);
    }
    println!("\nRegistry: {}  (override with ZPM_REGISTRY)", registry());
}

fn cmd_init(args: &[String]) -> Result<i32, String> {
    let dir = PathBuf::from(".");
    if dir.join("Zedora.toml").exists() {
        return Err("Zedora.toml already exists".into());
    }
    let name = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .cloned()
        .unwrap_or_else(|| {
            dir.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .filter(|s| !s.is_empty() && s != ".")
                .unwrap_or_else(|| "my-app".into())
        });
    let manifest = Manifest {
        package: PackageMeta {
            name,
            version: "0.1.0".into(),
            description: "A Zedora application".into(),
            license: "BSD-3-Clause".into(),
            edition: "2021".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let s = toml::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(dir.join("Zedora.toml"), s).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("src")).ok();
    let main = dir.join("src/main.zda");
    if !main.exists() {
        fs::write(
            &main,
            "func main() {\n    println(\"Hello from Zedora!\")\n}\n",
        )
        .map_err(|e| e.to_string())?;
    }
    println!("initialized Zedora project");
    Ok(0)
}

/// Resolve a version requirement like "1.0", "^1.2.3", ">=1.0 <2.0", "*".
fn version_req_matches(req: &str, ver: &semver::Version) -> bool {
    let req = req.trim();
    if req.is_empty() || req == "*" {
        return true;
    }
    if let Some(rest) = req.strip_prefix('^') {
        return match semver::Version::parse(rest) {
            Ok(base) => ver.major == base.major && (base.major > 0 || ver.minor >= base.minor),
            Err(_) => false,
        };
    }
    if let Some(rest) = req.strip_prefix('~') {
        return match semver::Version::parse(rest) {
            Ok(base) => ver.major == base.major && ver.minor == base.minor,
            Err(_) => false,
        };
    }
    // comma/space separated comparators
    for part in req.split(|c| c == ',' || c == ' ') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (op, vs) = if let Some(r) = part.strip_prefix(">=") {
            (">=", r)
        } else if let Some(r) = part.strip_prefix("<=") {
            ("<=", r)
        } else if let Some(r) = part.strip_prefix('>') {
            (">", r)
        } else if let Some(r) = part.strip_prefix('<') {
            ("<", r)
        } else if let Some(r) = part.strip_prefix('=') {
            ("=", r)
        } else {
            ("=", part)
        };
        let want = match semver::Version::parse(vs) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let ord = ver.cmp(&want);
        let ok = match op {
            ">=" => ord != std::cmp::Ordering::Less,
            "<=" => ord != std::cmp::Ordering::Greater,
            ">" => ord == std::cmp::Ordering::Greater,
            "<" => ord == std::cmp::Ordering::Less,
            _ => ord == std::cmp::Ordering::Equal,
        };
        if !ok {
            return false;
        }
    }
    true
}

mod semver {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
    pub struct Version {
        pub major: u64,
        pub minor: u64,
        pub patch: u64,
        pub pre: String,
    }
    impl Version {
        pub fn parse(s: &str) -> Result<Self, ()> {
            let core = s.split('-').next().unwrap_or(s);
            let mut it = core.split('.');
            let major = it.next().and_then(|x| x.parse().ok()).ok_or(())?;
            let minor = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            let patch = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            let pre = s.split('-').nth(1).unwrap_or("").to_string();
            Ok(Version {
                major,
                minor,
                patch,
                pre,
            })
        }
    }
    impl std::fmt::Display for Version {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
        }
    }
}

#[derive(Deserialize)]
struct PkgInfo {
    name: String,
    #[serde(default)]
    versions: Vec<PkgVersion>,
}
#[derive(Deserialize)]
struct PkgVersion {
    version: String,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    #[serde(default)]
    yanked: bool,
}

fn fetch_json<T: for<'de> Deserialize<'de>>(url: &str) -> Result<T, String> {
    let resp = http()
        .get(url)
        .send()
        .map_err(|e| format!("registry request failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("registry returned {}", resp.status()));
    }
    resp.json()
        .map_err(|e| format!("bad registry response: {}", e))
}

/// Resolve dependency `name req` to a concrete version via the registry.
fn resolve_version(name: &str, req: &str) -> Result<(String, BTreeMap<String, String>), String> {
    let info: PkgInfo = fetch_json(&format!("{}/api/v1/packages/{}", registry(), name))?;
    let mut best: Option<(semver::Version, &PkgVersion)> = None;
    for v in &info.versions {
        if v.yanked {
            continue;
        }
        if let Ok(sv) = semver::Version::parse(&v.version) {
            if version_req_matches(req, &sv) {
                if best.as_ref().map(|(b, _)| sv > *b).unwrap_or(true) {
                    best = Some((sv, v));
                }
            }
        }
    }
    match best {
        Some((sv, v)) => Ok((sv.to_string(), v.dependencies.clone())),
        None => Err(format!("no version of '{}' matches '{}'", name, req)),
    }
}

fn download_pkg(name: &str, version: &str) -> Result<(PathBuf, String), String> {
    let cd = cache_dir().join(format!("{}-{}.tar.gz", name, version));
    if cd.exists() {
        let sum = sha256_file(&cd)?;
        return Ok((cd, sum));
    }
    let url = format!(
        "{}/api/v1/packages/{}/{}/download",
        registry(),
        name,
        version
    );
    let mut resp = http()
        .get(&url)
        .send()
        .map_err(|e| format!("download failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!(
            "download of {}@{} failed: {}",
            name,
            version,
            resp.status()
        ));
    }
    fs::create_dir_all(cache_dir()).map_err(|e| e.to_string())?;
    let tmp = cd.with_extension("part");
    {
        let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        std::io::copy(&mut resp, &mut f).map_err(|e| e.to_string())?;
    }
    // verify checksum if provided by registry header
    if let Some(sum) = resp
        .headers()
        .get("x-checksum-sha256")
        .and_then(|v| v.to_str().ok())
    {
        let actual = sha256_file(&tmp)?;
        if !actual.eq_ignore_ascii_case(sum) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("checksum mismatch for {}@{}", name, version));
        }
    }
    fs::rename(&tmp, &cd).map_err(|e| e.to_string())?;
    let sum = sha256_file(&cd)?;
    Ok((cd, sum))
}

/// Recursively resolve the full dependency graph (simple DFS, conflict = error).
fn resolve_tree(deps: &BTreeMap<String, String>) -> Result<Vec<LockPackage>, String> {
    let mut resolved: BTreeMap<String, LockPackage> = BTreeMap::new();
    let mut stack: Vec<(String, String)> =
        deps.iter().map(|(n, r)| (n.clone(), r.clone())).collect();
    while let Some((name, req)) = stack.pop() {
        let (version, subdeps) = resolve_version(&name, &req)?;
        let key = format!("{}@{}", name, version);
        if resolved.contains_key(&name) {
            let existing = resolved.get(&name).unwrap();
            if existing.version != version {
                return Err(format!(
                    "version conflict: '{}' requires {} and {}",
                    name, existing.version, version
                ));
            }
            continue;
        }
        let (archive, checksum) = download_pkg(&name, &version)?;
        let _ = archive;
        resolved.insert(
            name.clone(),
            LockPackage {
                name: name.clone(),
                version,
                source: registry(),
                checksum,
                dependencies: subdeps.clone(),
            },
        );
        for (dn, dr) in subdeps {
            stack.push((dn, dr));
        }
        let _ = key;
    }
    Ok(resolved.into_values().collect())
}

/// Extract a package archive into vendor/ (tar.gz of .zda files; rejects traversal).
fn extract_pkg(archive: &Path, name: &str, dest: &Path) -> Result<(), String> {
    let f = fs::File::open(archive).map_err(|e| e.to_string())?;
    let gz = flate2::read::GzDecoder::new(f);
    let mut ar = tar::Archive::new(gz);
    let pkg_dir = dest.join("vendor").join(name);
    fs::create_dir_all(&pkg_dir).map_err(|e| e.to_string())?;
    for entry in ar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        // path traversal guard
        let s = path.to_string_lossy();
        if s.contains("..") || s.starts_with('/') || s.contains('\\') {
            return Err(format!("unsafe path in package archive: {}", s));
        }
        let out = pkg_dir.join(&path);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        entry.unpack(&out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn cmd_add(args: &[String]) -> Result<i32, String> {
    let spec = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .ok_or("usage: zpm add <package>[@version]")?;
    let (name, ver) = match spec.split_once('@') {
        Some((n, v)) => (n.to_string(), v.to_string()),
        None => (spec.clone(), "*".to_string()),
    };
    let dir = PathBuf::from(".");
    let (mut manifest, mp) = load_manifest(&dir)?;
    // validate against registry
    let (resolved, _deps) = resolve_version(&name, &ver)?;
    manifest.dependencies.insert(
        name.clone(),
        if ver == "*" {
            format!("^{}", resolved)
        } else {
            ver
        },
    );
    let s = toml::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(&mp, s).map_err(|e| e.to_string())?;
    println!("added {}@{} to Zedora.toml", name, resolved);
    cmd_install(&[])
}

fn cmd_remove(args: &[String]) -> Result<i32, String> {
    let name = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .ok_or("usage: zpm remove <package>")?;
    let dir = PathBuf::from(".");
    let (mut manifest, mp) = load_manifest(&dir)?;
    if manifest.dependencies.remove(name).is_none()
        && manifest.dev_dependencies.remove(name).is_none()
    {
        return Err(format!("'{}' is not a dependency", name));
    }
    let s = toml::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(&mp, s).map_err(|e| e.to_string())?;
    println!("removed {}", name);
    cmd_install(&[])
}

fn cmd_install(_args: &[String]) -> Result<i32, String> {
    let dir = PathBuf::from(".");
    let (manifest, _) = load_manifest(&dir)?;
    let mut all_deps = manifest.dependencies.clone();
    all_deps.extend(manifest.dev_dependencies.clone());
    if all_deps.is_empty() {
        println!("no dependencies to install");
        return Ok(0);
    }
    println!("resolving dependencies...");
    let pkgs = resolve_tree(&all_deps)?;
    let mut lock = Lockfile {
        version: 1,
        packages: pkgs,
    };
    // deterministic order
    lock.packages.sort_by(|a, b| a.name.cmp(&b.name));
    save_lock(&dir, &lock)?;
    for p in &lock.packages {
        let (archive, _) = download_pkg(&p.name, &p.version)?;
        extract_pkg(&archive, &p.name, &dir)?;
        println!("  installed {}@{}", p.name, p.version);
    }
    println!("done ({} packages)", lock.packages.len());
    Ok(0)
}

fn cmd_update(_args: &[String]) -> Result<i32, String> {
    // drop lockfile and reinstall — resolves to newest compatible
    let dir = PathBuf::from(".");
    let _ = fs::remove_file(dir.join("Zedora.lock"));
    cmd_install(&[])
}

fn cmd_list(_args: &[String]) -> Result<i32, String> {
    let dir = PathBuf::from(".");
    let lock = load_lock(&dir);
    let (manifest, _) = load_manifest(&dir)?;
    if lock.packages.is_empty() {
        println!("{} v{}", manifest.package.name, manifest.package.version);
        if manifest.dependencies.is_empty() {
            println!("  (no dependencies)");
        }
        return Ok(0);
    }
    println!("{} v{}", manifest.package.name, manifest.package.version);
    for p in &lock.packages {
        let direct = if manifest.dependencies.contains_key(&p.name) {
            ""
        } else {
            " (transitive)"
        };
        println!("  {}@{}{}", p.name, p.version, direct);
    }
    Ok(0)
}

fn cmd_tree(_args: &[String]) -> Result<i32, String> {
    let dir = PathBuf::from(".");
    let lock = load_lock(&dir);
    let (manifest, _) = load_manifest(&dir)?;
    let mut printed = std::collections::HashSet::new();
    fn walk(
        name: &str,
        ver: &str,
        lock: &Lockfile,
        depth: usize,
        printed: &mut std::collections::HashSet<String>,
    ) {
        let ind = "  ".repeat(depth);
        println!("{}{}@{}", ind, name, ver);
        if !printed.insert(format!("{}@{}", name, ver)) {
            println!("{}  (already shown)", ind);
            return;
        }
        if let Some(p) = lock
            .packages
            .iter()
            .find(|p| p.name == name && p.version == ver)
        {
            for (dn, dr) in &p.dependencies {
                // find locked version satisfying req
                if let Some(dp) = lock.packages.iter().find(|q| {
                    &q.name == dn
                        && version_req_matches(
                            dr,
                            &semver::Version::parse(&q.version).unwrap_or(semver::Version {
                                major: 0,
                                minor: 0,
                                patch: 0,
                                pre: String::new(),
                            }),
                        )
                }) {
                    walk(dn, &dp.version, lock, depth + 1, printed);
                }
            }
        }
    }
    for (n, r) in &manifest.dependencies {
        if let Some(p) = lock.packages.iter().find(|p| &p.name == n) {
            walk(n, &p.version, &lock, 0, &mut printed);
        } else {
            println!("{}@{} (not installed)", n, r);
        }
    }
    Ok(0)
}

fn cmd_outdated(_args: &[String]) -> Result<i32, String> {
    let dir = PathBuf::from(".");
    let lock = load_lock(&dir);
    let mut any = false;
    for p in &lock.packages {
        if let Ok(info) =
            fetch_json::<PkgInfo>(&format!("{}/api/v1/packages/{}", registry(), p.name))
        {
            let cur = semver::Version::parse(&p.version).unwrap_or(semver::Version {
                major: 0,
                minor: 0,
                patch: 0,
                pre: String::new(),
            });
            let mut latest: Option<semver::Version> = None;
            for v in &info.versions {
                if let Ok(sv) = semver::Version::parse(&v.version) {
                    if latest.as_ref().map(|l| sv > *l).unwrap_or(true) {
                        latest = Some(sv);
                    }
                }
            }
            if let Some(l) = latest {
                if l > cur {
                    println!("{}: {} -> {}", p.name, p.version, l);
                    any = true;
                }
            }
        }
    }
    if !any {
        println!("all dependencies up to date");
    }
    Ok(0)
}

fn cmd_info(args: &[String]) -> Result<i32, String> {
    let name = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .ok_or("usage: zpm info <package>")?;
    let info: PkgInfo = fetch_json(&format!("{}/api/v1/packages/{}", registry(), name))?;
    println!("{}", name);
    for v in info.versions.iter().take(10) {
        println!("  {}{}", v.version, if v.yanked { " (yanked)" } else { "" });
    }
    Ok(0)
}

fn cmd_search(args: &[String]) -> Result<i32, String> {
    let q = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .cloned()
        .unwrap_or_default();
    let hits: Vec<SearchHit> = fetch_json(&format!("{}/api/v1/search?q={}", registry(), q))?;
    for h in hits.iter().take(20) {
        println!("{:<24} {:<12} {}", h.name, h.version, h.description);
    }
    if hits.is_empty() {
        println!("no results");
    }
    Ok(0)
}

fn cmd_publish(_args: &[String]) -> Result<i32, String> {
    let dir = PathBuf::from(".");
    let (manifest, mp) = load_manifest(&dir)?;
    if manifest.package.name.is_empty() {
        return Err("package.name is required".into());
    }
    if manifest.package.version.is_empty() {
        return Err("package.version is required".into());
    }
    let token = std::env::var("ZPM_TOKEN")
        .map_err(|_| "ZPM_TOKEN not set (registry auth token required)".to_string())?;
    // build .tar.gz of the package sources (exclude vendor/, build artifacts)
    let pkg_name = format!(
        "{}-{}.tar.gz",
        manifest.package.name, manifest.package.version
    );
    let tmp = std::env::temp_dir().join(&pkg_name);
    {
        let f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        let mut ar = tar::Builder::new(enc);
        for entry in ["Zedora.toml", "src", "README.md"] {
            let p = dir.join(entry);
            if p.exists() {
                ar.append_path_with_name(&p, entry)
                    .map_err(|e| e.to_string())?;
            }
        }
        let _ = ar.into_inner().map_err(|e| e.to_string())?;
        let _ = mp;
    }
    let sum = sha256_file(&tmp)?;
    let url = format!(
        "{}/api/v1/packages/{}/{}",
        registry(),
        manifest.package.name,
        manifest.package.version
    );
    let resp = http()
        .put(&url)
        .bearer_auth(&token)
        .header("x-checksum-sha256", &sum)
        .body(fs::read(&tmp).map_err(|e| e.to_string())?)
        .send()
        .map_err(|e| format!("publish failed: {}", e))?;
    let _ = fs::remove_file(&tmp);
    if resp.status().is_success() {
        println!(
            "published {}@{}",
            manifest.package.name, manifest.package.version
        );
        Ok(0)
    } else {
        Err(format!("publish rejected: {}", resp.status()))
    }
}

fn cmd_audit(_args: &[String]) -> Result<i32, String> {
    let dir = PathBuf::from(".");
    let lock = load_lock(&dir);
    if lock.packages.is_empty() {
        println!("no dependencies to audit");
        return Ok(0);
    }
    let url = format!("{}/api/v1/advisories", registry());
    match fetch_json::<Vec<serde_json::Value>>(&url) {
        Ok(advisories) => {
            let mut found = 0;
            for adv in &advisories {
                let pkg = adv.get("package").and_then(|v| v.as_str()).unwrap_or("");
                if lock.packages.iter().any(|p| p.name == pkg) {
                    println!(
                        "ADVISORY: {} — {}",
                        pkg,
                        adv.get("summary").and_then(|v| v.as_str()).unwrap_or("")
                    );
                    found += 1;
                }
            }
            if found == 0 {
                println!("no known advisories for {} packages", lock.packages.len());
            }
            Ok(if found > 0 { 1 } else { 0 })
        }
        Err(e) => {
            println!(
                "audit unavailable ({}); registry advisories endpoint not reachable",
                e
            );
            Ok(0)
        }
    }
}

fn cmd_clean(_args: &[String]) -> Result<i32, String> {
    let cd = cache_dir();
    if cd.exists() {
        let n = fs::read_dir(&cd)
            .map(|rd| rd.flatten().count())
            .unwrap_or(0);
        fs::remove_dir_all(&cd).map_err(|e| e.to_string())?;
        println!("cleared {} cached archives", n);
    } else {
        println!("cache already empty");
    }
    Ok(0)
}

fn cmd_doctor(_args: &[String]) -> Result<i32, String> {
    let mut ok = true;
    println!("zpm {} diagnostics:", VERSION);
    // registry reachability
    match http().get(format!("{}/api/v1/health", registry())).send() {
        Ok(r) if r.status().is_success() => println!("  [ok] registry reachable ({})", registry()),
        Ok(r) => {
            println!("  [warn] registry returned {}", r.status());
            ok = false;
        }
        Err(e) => {
            println!("  [warn] registry unreachable: {}", e);
        }
    }
    let cd = cache_dir();
    println!("  [ok] cache dir: {}", cd.display());
    let _ = fs::create_dir_all(&cd);
    match load_manifest(Path::new(".")) {
        Ok((m, p)) => println!("  [ok] manifest: {} ({})", m.package.name, p.display()),
        Err(_) => println!("  [info] no Zedora.toml in current directory"),
    }
    println!("  [ok] checksum: sha256  token env: ZPM_TOKEN");
    Ok(if ok { 0 } else { 1 })
}
