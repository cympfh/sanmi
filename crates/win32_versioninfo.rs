//! Shared helper for `sanmi-tsf` and `sanmi-settings` `build.rs`.
//!
//! Emits `SANMI_VERSION` (Cargo version plus the git commit, e.g. `0.1.0+3c9a2ca`)
//! and, on Windows, embeds the icon and a VERSIONINFO resource.

use std::path::{Path, PathBuf};
use std::process::Command;

pub struct VersionResource<'a> {
    pub icon: &'a Path,
    /// More icon resources `(resource id, .ico)`. They get ids above the main
    /// icon's, so the main icon stays icon index 0 of the file (what the
    /// registered profile points at).
    pub extra_icons: &'a [(u16, &'a Path)],
    pub original_filename: &'a str,
    pub file_description: &'a str,
    /// `1` = application, `2` = DLL (`VFT_APP` / `VFT_DLL`).
    pub file_type: u32,
}

/// Workspace root (`CARGO_MANIFEST_DIR/../..` for both Windows crates).
fn workspace_root() -> PathBuf {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    manifest.join("../..").canonicalize().unwrap_or(manifest)
}

fn emit_rerun(workspace: &Path) {
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    let git = workspace.join(".git");
    if git.is_file() {
        println!("cargo:rerun-if-changed={}", git.display());
        if let Ok(text) = std::fs::read_to_string(&git) {
            if let Some(dir) = text.strip_prefix("gitdir:") {
                let dir = dir.trim();
                let dir = if Path::new(dir).is_absolute() {
                    PathBuf::from(dir)
                } else {
                    workspace.join(dir)
                };
                println!("cargo:rerun-if-changed={}", dir.join("HEAD").display());
                println!("cargo:rerun-if-changed={}", dir.join("index").display());
            }
        }
        return;
    }
    if !git.is_dir() {
        return;
    }
    println!("cargo:rerun-if-changed={}", git.join("HEAD").display());
    println!("cargo:rerun-if-changed={}", git.join("index").display());
    if let Ok(head) = std::fs::read_to_string(git.join("HEAD")) {
        if let Some(r) = head.strip_prefix("ref: ") {
            println!("cargo:rerun-if-changed={}", git.join(r.trim()).display());
        }
    }
}

fn git_stdout(workspace: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(workspace)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn short_commit(workspace: &Path) -> String {
    if let Ok(sha) = std::env::var("GITHUB_SHA") {
        let sha = sha.trim();
        if sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return sha[..7].to_ascii_lowercase();
        }
        if !sha.is_empty() && sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return sha.to_ascii_lowercase();
        }
    }
    git_stdout(workspace, &["rev-parse", "--short=7", "HEAD"]).unwrap_or_else(|| "unknown".into())
}

fn is_dirty(workspace: &Path) -> bool {
    git_stdout(workspace, &["status", "--porcelain"]).is_some()
}

/// `0.1.0+3c9a2ca`, or `0.1.0+3c9a2ca.dirty` if the tree has uncommitted changes.
fn display_version(workspace: &Path) -> String {
    let pkg = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let commit = short_commit(workspace);
    if is_dirty(workspace) {
        format!("{pkg}+{commit}.dirty")
    } else {
        format!("{pkg}+{commit}")
    }
}

/// Sets `SANMI_VERSION` for `env!("SANMI_VERSION")` in the crate. Call on every
/// target, including Linux tests.
pub fn emit_version() -> String {
    let workspace = workspace_root();
    emit_rerun(&workspace);
    let ver = display_version(&workspace);
    println!("cargo:rustc-env=SANMI_VERSION={ver}");
    ver
}

pub fn compile(res: &VersionResource<'_>) {
    let pkg = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let (a, b, c, d) = parse_version(&pkg);
    let ver = display_version(&workspace_root());
    let ico = res.icon.display().to_string().replace('\\', "/");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = out.join("version.rc");
    let extra: String = res
        .extra_icons
        .iter()
        .map(|(id, p)| {
            format!(
                "{id} ICON \"{}\"\n",
                p.display().to_string().replace('\\', "/")
            )
        })
        .collect();
    let body = format!(
        "101 ICON \"{ico}\"\n\
         {extra}\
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
