#[path = "../aichat-rust/src-tauri/build_support/brand_codegen.rs"]
mod brand_codegen;

fn main() {
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
    );
    let out_dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let _ = brand_codegen::generate(&manifest_dir.join("../../brand.config.json"), &out_dir);
}
