//! Embeds `assets/icon/sanmi.ico`, the mode icons and a VERSIONINFO resource in the IME DLL.
//! Always emits `SANMI_VERSION` (Cargo version plus the git commit). On
//! non-Windows targets the resource compile is skipped so `cargo test` still
//! works on Linux.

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
    // The input mode icons of the taskbar indicator (ids in `src/mode.rs`).
    let modes: Vec<(u16, std::path::PathBuf)> = [
        (102, "ja"),
        (103, "zh"),
        (104, "en"),
        (105, "off-ja"),
        (106, "off-zh"),
        (107, "off-en"),
    ]
    .into_iter()
    .map(|(id, name)| {
        let p = manifest_dir.join(format!("../../assets/icon/mode-{name}.ico"));
        println!("cargo:rerun-if-changed={}", p.display());
        (id, p.canonicalize().expect("assets/icon/mode-*.ico"))
    })
    .collect();
    let extra: Vec<(u16, &std::path::Path)> =
        modes.iter().map(|(i, p)| (*i, p.as_path())).collect();
    win32_versioninfo::compile(&win32_versioninfo::VersionResource {
        icon: &ico,
        extra_icons: &extra,
        original_filename: "sanmi.dll",
        file_description: "sanmi IME",
        file_type: 2,
    });
}
