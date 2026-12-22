fn main() {
    println!(
        "cargo:rustc-env=SPOOL_BUILD_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
    #[cfg(feature = "window")]
    tauri_build::build()
}
