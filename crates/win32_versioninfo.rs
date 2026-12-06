//! Shared helper for `sanmi-tsf` and `sanmi-settings` `build.rs`.
//! Writes a `.rc` that embeds the icon and a VERSIONINFO from `CARGO_PKG_VERSION`.

use std::path::{Path, PathBuf};

pub struct VersionResource<'a> {
    pub icon: &'a Path,
    pub original_filename: &'a str,
    pub file_description: &'a str,
    /// `1` = application, `2` = DLL (`VFT_APP` / `VFT_DLL`).
    pub file_type: u32,
}

pub fn compile(res: &VersionResource<'_>) {
    let ver = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let (a, b, c, d) = parse_version(&ver);
    let ico = res.icon.display().to_string().replace('\\', "/");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = out.join("version.rc");
    let body = format!(
        "101 ICON \"{ico}\"\n\
         \n\
         1 VERSIONINFO\n\
         FILEVERSION {a},{b},{c},{d}\n\
         PRODUCTVERSION {a},{b},{c},{d}\n\
         FILEFLAGSMASK 0x3fL\n\
         FILEFLAGS 0x0L\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x{ft:x}L\n\
         FILESUBTYPE 0x0L\n\
         BEGIN\n\
             BLOCK \"StringFileInfo\"\n\
             BEGIN\n\
                 BLOCK \"040904B0\"\n\
                 BEGIN\n\
                     VALUE \"CompanyName\", \"cympfh\"\n\
                     VALUE \"FileDescription\", \"{desc}\"\n\
                     VALUE \"FileVersion\", \"{ver}\"\n\
                     VALUE \"InternalName\", \"sanmi\"\n\
                     VALUE \"LegalCopyright\", \"Copyright (c) cympfh\"\n\
                     VALUE \"OriginalFilename\", \"{orig}\"\n\
                     VALUE \"ProductName\", \"sanmi\"\n\
                     VALUE \"ProductVersion\", \"{ver}\"\n\
                 END\n\
             END\n\
             BLOCK \"VarFileInfo\"\n\
             BEGIN\n\
                 VALUE \"Translation\", 0x0409, 1200\n\
             END\n\
         END\n",
        ft = res.file_type,
        desc = res.file_description,
        orig = res.original_filename,
    );
    std::fs::write(&rc, body).expect("write version.rc");
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("embed icon and VERSIONINFO");
}

fn parse_version(v: &str) -> (u16, u16, u16, u16) {
    let core = v.split(['-', '+']).next().unwrap_or(v);
    let mut nums = core.split('.').map(|s| s.parse::<u16>().unwrap_or(0));
    (
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
    )
}
