//! Locating and loading the settings file.
//!
//! Looked up in this order:
//! 1. `%APPDATA%\sanmi\config.toml` (per user; the installer creates it and
//!    grants read access to sandboxed apps)
//! 2. `config.toml` next to the DLL
//! 3. the bundled defaults
//!
//! The file is read again when it changes (see [`stamp`]), so edits from the
//! settings screen apply without restarting apps.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use sanmi_engine::{
    Config, Dictionary, EnDictionary, Learner, SharedLearner, SharedUserDict, UserDict,
    ZhDictionary,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

fn appdata() -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

pub fn candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(dir) = appdata() {
        v.push(dir.join("sanmi").join("config.toml"));
    }
    let dll = PathBuf::from(crate::globals::module_path());
    if let Some(dir) = dll.parent() {
        v.push(dir.join("config.toml"));
    }
    v
}

/// Identifies the settings file in use: path, modification time and size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp(Option<(PathBuf, Option<SystemTime>, u64)>);

/// The current [`Stamp`] (one `stat` per candidate until one exists).
pub fn stamp() -> Stamp {
    for path in candidates() {
        if let Ok(m) = std::fs::metadata(&path) {
            if m.is_file() {
                return Stamp(Some((path, m.modified().ok(), m.len())));
            }
        }
    }
    Stamp(None)
}

/// Loads the first readable settings file. A broken file is skipped (and
/// reported to the debugger) rather than disabling the IME.
pub fn load() -> Config {
    for path in candidates() {
        if !path.is_file() {
            continue;
        }
        match Config::load(&path) {
            Ok(c) => return c,
            Err(e) => debug_log(&format!("sanmi: {}: {e}", path.display())),
        }
    }
    Config::default()
}

pub fn debug_log(msg: &str) {
    let w = crate::globals::wide_z(msg);
    unsafe {
        windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(windows::core::PCWSTR(
            w.as_ptr(),
        ))
    };
}

/// The kana-kanji dictionary (`sanmi.dict`), memory-mapped once per process.
/// Loaded from next to the DLL (`%ProgramFiles%\sanmi` after a normal
/// install), not from `%APPDATA%`.
pub fn dictionary() -> Option<Arc<Dictionary>> {
    static DICT: OnceLock<Option<Arc<Dictionary>>> = OnceLock::new();
    DICT.get_or_init(|| {
        let mut paths = Vec::new();
        if let Some(dir) = PathBuf::from(crate::globals::module_path()).parent() {
            paths.push(dir.join("sanmi.dict"));
        }
        for p in paths {
            if !p.is_file() {
                continue;
            }
            match Dictionary::open(&p) {
                Ok(d) => return Some(Arc::new(d)),
                Err(e) => debug_log(&format!("sanmi: {e}")),
            }
        }
        debug_log("sanmi: no sanmi.dict; conversion offers kana only");
        None
    })
    .clone()
}

/// The Chinese dictionary (`sanmi-zh.dict`), memory-mapped once per process
/// from next to the DLL.
pub fn chinese_dictionary() -> Option<Arc<ZhDictionary>> {
    static DICT: OnceLock<Option<Arc<ZhDictionary>>> = OnceLock::new();
    DICT.get_or_init(|| {
        let dir = PathBuf::from(crate::globals::module_path());
        let p = dir.parent()?.join("sanmi-zh.dict");
        if !p.is_file() {
            debug_log("sanmi: no sanmi-zh.dict; Chinese conversion offers the letters only");
            return None;
        }
        match ZhDictionary::open(&p) {
            Ok(d) => Some(Arc::new(d)),
            Err(e) => {
                debug_log(&format!("sanmi: {e}"));
                None
            }
        }
    })
    .clone()
}

/// The learning history (`%APPDATA%\sanmi\history`), one per process and
/// shared by every text service in it. Saved by merging, so the many
/// processes the IME is loaded into do not overwrite each other.
pub fn learner() -> Option<SharedLearner> {
    static LEARNER: OnceLock<Option<SharedLearner>> = OnceLock::new();
    LEARNER
        .get_or_init(|| {
            // SANMI_HISTORY is per-process (the smoke test uses it so it
            // neither reads nor writes the user's history).
            match sanmi_engine::learn::history_location_from_env() {
                sanmi_engine::learn::HistoryLocation::Disabled => None,
                sanmi_engine::learn::HistoryLocation::Path(p) => Some(Learner::open(&p).shared()),
                sanmi_engine::learn::HistoryLocation::Default => {
                    let dir = appdata()?.join("sanmi");
                    Some(Learner::open(&sanmi_engine::learn::history_path(&dir)).shared())
                }
            }
        })
        .clone()
}

/// The user dictionary (`%APPDATA%\\sanmi\\user_dict.tsv`), one per process
/// and shared by every text service in it. `SANMI_USER_DICT=none` keeps
/// it in memory only (the smoke test: registering works, nothing is read
/// or written).
pub fn user_dict() -> Option<SharedUserDict> {
    static DICT: OnceLock<Option<SharedUserDict>> = OnceLock::new();
    DICT.get_or_init(|| {
        use sanmi_engine::learn::HistoryLocation;
        Some(
            match sanmi_engine::userdict::location_from_env() {
                HistoryLocation::Disabled => UserDict::in_memory(),
                HistoryLocation::Path(p) => UserDict::open(&p),
                HistoryLocation::Default => match appdata() {
                    Some(a) => {
                        UserDict::open(&sanmi_engine::userdict::user_dict_path(&a.join("sanmi")))
                    }
                    None => UserDict::in_memory(),
                },
            }
            .shared(),
        )
    })
    .clone()
}

/// Saves new history after the debounce and picks up other processes'
/// history and user dictionary changes.
pub fn learner_tick() {
    if let Some(l) = learner() {
        if let Ok(mut l) = l.lock() {
            l.tick();
        }
    }
    if let Some(d) = user_dict() {
        if let Ok(mut d) = d.lock() {
            d.tick();
        }
    }
}

/// Saves new history now (focus change, shutdown).
pub fn learner_flush() {
    if let Some(l) = learner() {
        if let Ok(mut l) = l.lock() {
            l.flush();
        }
    }
}

/// The English word list (`sanmi-en.dict`, spelling candidates for Ctrl+E),
/// memory-mapped once per process from next to the DLL.
pub fn english_dictionary() -> Option<Arc<EnDictionary>> {
    static DICT: OnceLock<Option<Arc<EnDictionary>>> = OnceLock::new();
    DICT.get_or_init(|| {
        let dir = PathBuf::from(crate::globals::module_path());
        let p = dir.parent()?.join("sanmi-en.dict");
        if !p.is_file() {
            debug_log("sanmi: no sanmi-en.dict; Ctrl+E offers the typed spelling only");
            return None;
        }
        match EnDictionary::open(&p) {
            Ok(d) => Some(Arc::new(d)),
            Err(e) => {
                debug_log(&format!("sanmi: {e}"));
                None
            }
        }
    })
    .clone()
}
