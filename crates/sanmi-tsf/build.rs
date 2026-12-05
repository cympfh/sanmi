//! Embeds `assets/icon/sanmi.ico` as a Win32 resource in the IME DLL.
//! On non-Windows targets this is a no-op so `cargo test` still works on Linux.

fn main() {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest_dir.join("../../assets/icon/sanmi.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = ico.canonicalize().expect("assets/icon/sanmi.ico");
    let ico = ico.display().to_string().replace('\\', "/");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = out.join("sanmi.rc");
    std::fs::write(&rc, format!("101 ICON \"{ico}\"\n")).expect("write sanmi.rc");
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("embed sanmi.ico into the DLL");
}
