// Larger main-thread stack: deep UI trees in debug builds exceed the
// Windows default of 1 MB. Only address space is reserved, not memory.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
}
