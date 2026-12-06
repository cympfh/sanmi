//! Embeds `assets/icon/sanmi.ico` and a VERSIONINFO resource in the settings exe.
//! Always emits `SANMI_VERSION` (Cargo version plus the git commit).

#[path = "../win32_versioninfo.rs"]
mod win32_versioninfo;

fn main() {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest_dir.join("../../assets/icon/sanmi.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    win32_versioninfo::emit_version();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = ico.canonicalize().expect("assets/icon/sanmi.ico");
    win32_versioninfo::compile(&win32_versioninfo::VersionResource {
        icon: &ico,
        extra_icons: &[],
        original_filename: "sanmi-settings.exe",
        file_description: "sanmi settings",
        file_type: 1,
    });
}
