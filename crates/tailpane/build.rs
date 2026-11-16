// Larger main-thread stack (deep UI trees in debug builds exceed the
// Windows default of 1 MB; only address space is reserved) and the icon.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=tailpane.rc");
        println!("cargo:rerun-if-changed=assets/tailpane.ico");
        embed_resource::compile("tailpane.rc", embed_resource::NONE).manifest_optional().expect("compile tailpane.rc");
    }
}
