//! sanmi: a Windows TSF text input processor (IME).
//!
//! This crate is a thin Windows-only shell around `sanmi-engine`. On other
//! platforms it compiles to an empty library so that `cargo test` works on
//! Linux.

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
#[cfg(windows)]
mod globals;
#[cfg(windows)]
mod hintwin;
#[cfg(windows)]
mod keyconv;
#[cfg(windows)]
mod langbar;
#[cfg(windows)]
mod register;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod sta;
