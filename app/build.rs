//! Where this checkout is, compiled in as `LOOMFOX_SOURCE_DIR` (release notes from git). The
//! build id comes from loomfox-host's build script (`loomfox_host::BUILD`).

fn main() {
    println!("cargo:rerun-if-env-changed=LOOMFOX_RELEASE");
    // `i18n!` compiles locales/*.yml in but doesn't tell cargo, so an edited word rebuilds the app.
    println!("cargo:rerun-if-changed=locales");
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let repo = std::path::Path::new(&manifest).parent().map(|dir| dir.to_path_buf()).unwrap_or_default();
    // A release for others (scripts/release-macos.sh) doesn't carry the builder's checkout path.
    if std::env::var_os("LOOMFOX_RELEASE").is_none() {
        println!("cargo:rustc-env=LOOMFOX_SOURCE_DIR={}", repo.display());
    }
}
