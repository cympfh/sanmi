//! sanmi: a Windows TSF text input processor (IME).
//!
//! This crate is a thin Windows shell around `sanmi-engine`. On other
//! platforms only the platform-neutral key/edit logic ([`flow`]) is built,
//! so that `cargo test` exercises it on Linux against a mock document
//! (`flow_tests.rs`).

pub mod anchor;
#[cfg(windows)]
mod candgfx;
pub mod candtext;
#[cfg(windows)]
mod candwin;
#[cfg(windows)]
mod display_attr;
#[cfg(windows)]
mod dll;
#[cfg(windows)]
mod edit;
#[cfg(windows)]
mod factory;
pub mod flow;
#[cfg(test)]
mod flow_tests;
#[cfg(windows)]
mod globals;
#[cfg(windows)]
mod hintwin;
pub mod indicator;
#[cfg(windows)]
mod keyconv;
#[cfg(windows)]
mod langbar;
pub mod mode;
pub mod oem_us;
#[cfg(windows)]
mod register;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod sta;
#[cfg(windows)]
mod togglewin;
// The menu is built into the language-bar button (Windows). On Linux only the tests use it.
#[cfg_attr(not(windows), allow(dead_code))]
mod tray_menu;

#[cfg(test)]
mod version_tests {
    #[test]
    fn version_includes_commit_metadata() {
        let v = env!("SANMI_VERSION");
        assert!(
            v.starts_with(concat!(env!("CARGO_PKG_VERSION"), "+")),
            "SANMI_VERSION should be <cargo>+<commit>, got {v}"
        );
    }
}
