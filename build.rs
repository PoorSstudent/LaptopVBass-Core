fn main() {
    // Export both standard VST 2.4 entry point (VSTPluginMain) and legacy VST 2.x entry point (main)
    // strictly on the cdylib artifact so bin targets linking the rlib never collide with C `main`.
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        println!("cargo:rustc-cdylib-link-arg=/EXPORT:VSTPluginMain");
        println!("cargo:rustc-cdylib-link-arg=/EXPORT:main=VSTPluginMain");
    } else {
        println!("cargo:rerun-if-changed=exports.def");
        println!("cargo:rustc-cdylib-link-arg=exports.def");
    }
}
