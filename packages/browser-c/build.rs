//! Compile the part that is written in C, for browsers only.

fn main() {
    println!("cargo:rerun-if-changed=src/library.c");
    println!("cargo:rerun-if-changed=include");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32") {
        return;
    }
    cc::Build::new().file("src/library.c").include("include").flag("-fno-builtin").compile("browser_c");
}
