//! Embeds `src/finaltools.manifest` in the launcher executable. It asks for the segment heap, which gives
//! freed memory back to the system; the default heap kept up to 15 MB of freed memory committed after use,
//! over the PERF-07 hidden limit. Only the MSVC linker is supported, as everywhere else in this repository.

fn main() {
    println!("cargo:rerun-if-changed=src/finaltools.manifest");
    println!("cargo:rerun-if-changed=build.rs");
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets the package directory");
    let manifest = std::path::Path::new(&dir).join("src").join("finaltools.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=finaltools=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=finaltools=/MANIFESTINPUT:{}", manifest.display());
    }
}
