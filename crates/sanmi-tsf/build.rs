//! Embeds `assets/icon/sanmi.ico` and a VERSIONINFO resource in the IME DLL.
//! On non-Windows targets this is a no-op so `cargo test` still works on Linux.

#[path = "../win32_versioninfo.rs"]
mod win32_versioninfo;

fn main() {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest_dir.join("../../assets/icon/sanmi.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = ico.canonicalize().expect("assets/icon/sanmi.ico");
    win32_versioninfo::compile(&win32_versioninfo::VersionResource {
        icon: &ico,
        original_filename: "sanmi.dll",
        file_description: "sanmi IME",
        file_type: 2,
    });
}
