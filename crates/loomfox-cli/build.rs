//! Gives the `loomfox` command an 8 MB main-thread stack on Windows. MSVC links a 1 MB one by
//! default (macOS and Linux give 8 MB), and parsing the command line in a debug build overflows it.
fn main() {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "windows" && var("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
}
