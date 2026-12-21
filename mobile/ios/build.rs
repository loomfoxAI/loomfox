//! On the Simulator, ad hoc signing can't carry entitlements, so (as Xcode does) they go into
//! the binary's `__entitlements` section: the Keychain needs them.
fn main() {
    println!("cargo:rerun-if-changed=app/Simulator.entitlements");
    if std::env::var("TARGET").is_ok_and(|target| target.ends_with("-ios-sim")) {
        let path = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("app/Simulator.entitlements");
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__entitlements,{}", path.display());
    }
}
