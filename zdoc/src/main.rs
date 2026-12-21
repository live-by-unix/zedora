//! zdoc — Zedora documentation generator (thin CLI wrapper over the lib).
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(zdoc::run(&args));
}
