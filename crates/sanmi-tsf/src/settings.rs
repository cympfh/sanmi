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
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

use sanmi_engine::{
    Config, Dictionary, EnDictionary, ExtraDictionary, Learner, SharedLearner, SharedUserDict,
    UserDict, ZhDictionary,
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
            Ok(c) => {
                // Old entries that are read but not used (brackets and
                // symbols in [punctuation.*.custom]).
                for w in &c.punct.warnings {
                    let msg = format!("sanmi: {}: warning: {w}", path.display());
                    debug_log(&msg);
                    trace(&msg);
                }
                return c;
            }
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

/// Appends a line to `%APPDATA%\sanmi\trace.log`, but only while the file
/// `%APPDATA%\sanmi\trace.on` exists (for finding out why a window does not
/// show in some app; off by default, capped at 1 MB). Whether the switch is
/// on is looked up at most once a second.
pub fn trace(msg: &str) {
    use std::io::Write;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static SWITCH: Mutex<Option<(Instant, Option<PathBuf>)>> = Mutex::new(None);
    let Ok(mut sw) = SWITCH.lock() else {
        return;
    };
    let now = Instant::now();
    if sw
        .as_ref()
        .is_none_or(|(t, _)| now.duration_since(*t) > Duration::from_secs(1))
    {
        let dir = appdata().map(|d| d.join("sanmi"));
        let on = dir.filter(|d| d.join("trace.on").is_file());
        *sw = Some((now, on));
    }
    let Some((_, Some(dir))) = sw.as_ref() else {
        return;
    };
    let path = dir.join("trace.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000) {
        return;
    }
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{ms} {exe}[{}] {msg}", std::process::id());
    }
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

/// How often [`ja_extra_dictionary`] looks at the files again.
const JA_EXTRA_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

type FileStamp = Vec<Option<(Option<SystemTime>, u64)>>;

struct JaExtraCache {
    checked: Option<Instant>,
    stamp: Option<FileStamp>,
    dict: Option<Arc<ExtraDictionary>>,
}

/// The supplementary Japanese dictionary (`sanmi-ja-extra.dict`,
/// SudachiDict words Mozc lacks): the copy next to the DLL, or the one in
/// `%APPDATA%\sanmi` that the settings screen downloads (辞書を更新) when it
/// is newer. Shared by the process; the files are looked at again every
/// [`JA_EXTRA_CHECK_INTERVAL`] (two `stat`s), so a downloaded update is
/// used without restarting apps. `SANMI_JA_EXTRA=none` turns it off.
pub fn ja_extra_dictionary() -> Option<Arc<ExtraDictionary>> {
    static CACHE: Mutex<JaExtraCache> = Mutex::new(JaExtraCache {
        checked: None,
        stamp: None,
        dict: None,
    });
    cached_extra(
        &CACHE,
        sanmi_engine::jaextra::FILE_NAME,
        "SANMI_JA_EXTRA",
        "SudachiDict",
        true,
    )
}

/// `sanmi-dict.dict`: the user's own word list (the `sanmi-dict`
/// repository), loaded like [`ja_extra_dictionary`] (next to the DLL or
/// in `%APPDATA%\sanmi`, the newer one; checked again every two seconds).
/// `SANMI_DICT=none` turns it off; `[dict] sanmi_dict = false` turns it
/// off in the engine.
pub fn sanmi_dictionary() -> Option<Arc<ExtraDictionary>> {
    static CACHE: Mutex<JaExtraCache> = Mutex::new(JaExtraCache {
        checked: None,
        stamp: None,
        dict: None,
    });
    cached_extra(
        &CACHE,
        sanmi_engine::jaextra::WORDS_FILE_NAME,
        "SANMI_DICT",
        "sanmi-dict",
        true,
    )
}

/// `sanmi-dict-zh.dict`: the Chinese words of sanmi-dict. Same places and
/// rules as [`sanmi_dictionary`] (`SANMI_DICT=none` turns it off too); it
/// uses no POS ids, so it fits any `sanmi.dict`.
pub fn sanmi_chinese_dictionary() -> Option<Arc<ExtraDictionary>> {
    static CACHE: Mutex<JaExtraCache> = Mutex::new(JaExtraCache {
        checked: None,
        stamp: None,
        dict: None,
    });
    cached_extra(
        &CACHE,
        sanmi_engine::jaextra::WORDS_ZH_FILE_NAME,
        "SANMI_DICT",
        "sanmi-dict zh",
        false,
    )
}

/// `sanmi-dict-en.dict`: the English words of sanmi-dict (see
/// [`sanmi_chinese_dictionary`]).
pub fn sanmi_english_dictionary() -> Option<Arc<ExtraDictionary>> {
    static CACHE: Mutex<JaExtraCache> = Mutex::new(JaExtraCache {
        checked: None,
        stamp: None,
        dict: None,
    });
    cached_extra(
        &CACHE,
        sanmi_engine::jaextra::WORDS_EN_FILE_NAME,
        "SANMI_DICT",
        "sanmi-dict en",
        false,
    )
}

fn cached_extra(
    cache: &Mutex<JaExtraCache>,
    file_name: &str,
    env: &str,
    label: &str,
    fit_main: bool,
) -> Option<Arc<ExtraDictionary>> {
    if std::env::var(env).is_ok_and(|v| v.eq_ignore_ascii_case("none")) {
        return None;
    }
    let Ok(mut c) = cache.lock() else {
        return None;
    };
    let now = Instant::now();
    if c.checked
        .is_some_and(|t| now.duration_since(t) < JA_EXTRA_CHECK_INTERVAL)
    {
        return c.dict.clone();
    }
    c.checked = Some(now);
    let installed = PathBuf::from(crate::globals::module_path())
        .parent()
        .map(|d| d.join(file_name));
    let user = appdata().map(|a| a.join("sanmi").join(file_name));
    let stamp: FileStamp = [&installed, &user]
        .iter()
        .map(|p| {
            p.as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| (m.modified().ok(), m.len()))
        })
        .collect();
    if c.stamp.as_ref() == Some(&stamp) {
        return c.dict.clone();
    }
    c.stamp = Some(stamp);
    // The Japanese files carry the main dictionary's POS ids; the Chinese
    // and English word lists do not.
    let main = if fit_main { dictionary() } else { None };
    let found = sanmi_engine::jaextra::load_best(
        installed.as_deref().filter(|p| p.is_file()),
        user.as_deref().filter(|p| p.is_file()),
        main.as_deref(),
    );
    c.dict = match found {
        Some(f) => {
            debug_log(&format!(
                "sanmi: {file_name} {} ({label} {} rev {})",
                f.path.display(),
                f.dict.meta().version(),
                f.dict.meta().rev()
            ));
            Some(Arc::new(f.dict))
        }
        None => {
            debug_log(&format!("sanmi: no usable {file_name}"));
            None
        }
    };
    c.dict.clone()
}
