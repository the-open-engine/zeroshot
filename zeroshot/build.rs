fn main() {
    // Tokio polls CLI commands on the process's main thread. Windows defaults to a
    // 1 MiB reserve, which can overflow while staging and publishing request files.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let stack = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            "/STACK:8388608"
        } else {
            "-Wl,--stack,8388608"
        };
        println!("cargo:rustc-link-arg-bin=zeroshot={stack}");
    }
    if std::env::var_os("CARGO_FEATURE_UI").is_some() {
        println!("cargo:rerun-if-changed=../ui/dist");
        let assets = std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo supplies its manifest directory"),
        )
        .join("../ui/dist/index.html");
        assert!(
            assets.is_file(),
            "UI assets are missing. Run `npm --prefix ui ci && npm --prefix ui run build` before building with --features ui."
        );
    }
}
