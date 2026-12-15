//! The model behind the sanmi settings screen.
//!
//! Platform independent (tested on Linux): reading the settings file into a
//! [`Model`], writing only what changed back with `toml_edit` (comments and
//! layout of the file are kept), key-spec formatting and capture, and binding
//! conflicts. The window itself is in `main.rs` (Windows only).

pub mod keyboard;
pub mod selfupdate;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use sanmi_engine::config::{ConfigFile, KeysSection, DEFAULT_TOML};
use sanmi_engine::{Config, DisplayMode, HintMode, JaPreset, KeySpec, ShiftPreview, ZhPreset};
use toml_edit::{Array, DocumentMut, Item, Table, Value};

/// One configurable action, with its Japanese label for the screen.
pub struct ActionInfo {
    /// Key in `[keys]`.
    pub name: &'static str,
    pub label: &'static str,
    pub help: &'static str,
}

/// Every action in `[keys]`, in screen order.
pub const ACTIONS: &[ActionInfo] = &[
    ActionInfo {
        name: "toggle_ime",
        label: "IME のオン・オフ",
        help: "オフにすると, 入力中の文字を確定して, 以降のキーは全部そのままアプリへ. もう一度押すとオン. 半角/全角キーなど Windows 側の切り替えにも従う",
    },
    ActionInfo {
        name: "smart_convert",
        label: "スマート変換",
        help: "打ったキーを日本語 / 中国語 / 英語のどれかに. 英語なら Ctrl+E と同じ変換 (空白は次の語の前に入る). 変換中は次の候補",
    },
    ActionInfo {
        name: "convert_japanese",
        label: "日本語に変換",
        help: "直前のスペースより後を日本語に. 変換中は選んでいる文節だけ",
    },
    ActionInfo {
        name: "convert_chinese",
        label: "中国語に変換",
        help: "声調なしピンイン, 简拼も可. 変換中は選んでいる文節だけ",
    },
    ActionInfo {
        name: "convert_english",
        label: "英語に変換",
        help: "打ったアルファベットのまま (確定はしない). 変換中は選んでいる文節だけ",
    },
    ActionInfo {
        name: "convert_japanese_all",
        label: "全体を日本語に変換",
        help: "変換中も入力全体",
    },
    ActionInfo {
        name: "convert_chinese_all",
        label: "全体を中国語に変換",
        help: "変換中も入力全体",
    },
    ActionInfo {
        name: "convert_english_all",
        label: "全体を英語に変換",
        help: "変換中も入力全体",
    },
    ActionInfo {
        name: "convert_katakana",
        label: "全角カタカナに変換",
        help: "変換中は選んでいる文節だけ",
    },
    ActionInfo {
        name: "convert_halfwidth_katakana",
        label: "半角カタカナに変換",
        help: "変換中は選んでいる文節だけ",
    },
    ActionInfo {
        name: "convert_hiragana",
        label: "ひらがなに変換",
        help: "合成全体のかな読み. 確定はしない",
    },
    ActionInfo {
        name: "commit",
        label: "確定",
        help: "表示しているとおりに確定",
    },
    ActionInfo {
        name: "commit_english",
        label: "英語で確定",
        help: "英語に変換して確定 (打ったキーのまま)",
    },
    ActionInfo {
        name: "backspace",
        label: "一打鍵消す",
        help: "変換中は打ったキーに戻す",
    },
    ActionInfo {
        name: "cancel",
        label: "取り消し",
        help: "入力を捨てる. 変換中は打ったキーに戻す",
    },
    ActionInfo {
        name: "next_candidate",
        label: "次の候補",
        help: "変換中だけ",
    },
    ActionInfo {
        name: "prev_candidate",
        label: "前の候補",
        help: "変換中だけ",
    },
    ActionInfo {
        name: "focus_next",
        label: "次の文節へ",
        help: "変換中だけ",
    },
    ActionInfo {
        name: "focus_prev",
        label: "前の文節へ",
        help: "変換中だけ",
    },
    ActionInfo {
        name: "extend_segment",
        label: "文節を伸ばす",
        help: "変換中だけ",
    },
    ActionInfo {
        name: "shrink_segment",
        label: "文節を縮める",
        help: "変換中だけ",
    },
    ActionInfo {
        name: "select_candidate",
        label: "候補を番号で選ぶ",
        help: "並び順が 1 番目, 2 番目, ... に対応. キーの数が 1 ページの候補数",
    },
    ActionInfo {
        name: "register",
        label: "単語を登録",
        help: "打っている読みを辞書に登録 (単語を打って Enter で単語に入れ、もう一度 Enter で登録). 何も打っていなければアプリへ",
    },
    ActionInfo {
        name: "forget_candidate",
        label: "候補を学習から忘れる",
        help: "変換中だけ",
    },
    ActionInfo {
        name: "next_page",
        label: "次のページ",
        help: "変換中だけ",
    },
    ActionInfo {
        name: "prev_page",
        label: "前のページ",
        help: "変換中だけ",
    },
];

/// The label of an action name.
pub fn action_label(name: &str) -> &'static str {
    ACTIONS
        .iter()
        .find(|a| a.name == name)
        .map(|a| a.label)
        .unwrap_or("?")
}

/// Languages with a `[layout.<lang>]` section.
pub const LANGS: [(&str, &str); 3] = [
    ("japanese", "日本語"),
    ("chinese", "中国語"),
    ("english", "英語"),
];

/// Error while reading or saving settings.
#[derive(Debug)]
pub enum Error {
    Io(PathBuf, std::io::Error),
    Parse(String),
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(p, e) => write!(f, "{}: {e}", p.display()),
            Error::Parse(e) => write!(f, "config.toml を読めません: {e}"),
            Error::Invalid(e) => write!(f, "保存できない設定です: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// Everything the screen edits, as currently in effect (the file overlaid
/// on the built-in defaults).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// Action name -> key specs, for every name in [`ACTIONS`].
    pub keys: BTreeMap<String, Vec<String>>,
    /// `[layout.japanese] table`.
    pub japanese_table: String,
    /// Language (`japanese`/`chinese`/`english`) -> remaps (from, to).
    pub remap: BTreeMap<String, BTreeMap<String, String>>,
    pub display_default: DisplayMode,
    /// `shift_preview`: what Shift shows while held.
    pub shift_preview: ShiftPreview,
    pub hint: HintMode,
    /// `syllable_separator` (one character, or empty to disable).
    pub syllable_separator: String,
    /// `[learning] enabled`.
    pub learning: bool,
    /// `[emoji] kana`.
    pub emoji_kana: bool,
    /// `[emoji] shortcode`.
    pub emoji_shortcode: bool,
    /// `[english] completion`.
    pub en_completion: bool,
    /// `[smart_convert] space_cjk_to_en`.
    pub space_cjk_to_en: bool,
    /// `[smart_convert] space_en_to_cjk`.
    pub space_en_to_cjk: bool,
    /// `[dict] sanmi_dict`.
    pub sanmi_dict: bool,
    /// `[ui] toggle_indicator`.
    pub toggle_indicator: bool,
    /// `[ui] toggle_indicator_ms`.
    pub toggle_indicator_ms: i64,
    /// `[punctuation.ja] preset`.
    pub ja_punct_preset: String,
    /// `[punctuation.ja.custom]`.
    pub ja_punct_custom: BTreeMap<String, String>,
    /// `[punctuation.zh] preset`.
    pub zh_punct_preset: String,
    /// `[punctuation.zh.custom]`.
    pub zh_punct_custom: BTreeMap<String, String>,
}

/// Default kana table spec (as written in `default.toml`).
pub const TABLE_GOGYO: &str = "gogyo.txt";
pub const TABLE_ROMAJI: &str = "romaji.txt";

/// Which kana table a `table` value means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    Gogyo,
    Romaji,
    Custom,
}

pub fn table_kind(spec: &str) -> TableKind {
    match spec {
        "gogyo.txt" | "builtin:gogyo" => TableKind::Gogyo,
        "romaji.txt" | "builtin:romaji" => TableKind::Romaji,
        _ => TableKind::Custom,
    }
}

impl Model {
    /// Reads the settings in effect from the text of a settings file.
    pub fn from_toml(text: &str) -> Result<Model, Error> {
        let file: ConfigFile = toml::from_str(text).map_err(|e| Error::Parse(e.to_string()))?;
        let keys_sec = file.keys.migrated();
        let mut keys = BTreeMap::new();
        for a in ACTIONS {
            let v = keys_sec.get(a.name).cloned().unwrap_or_default();
            keys.insert(
                a.name.to_string(),
                v.iter().map(|s| normalize_or_keep(s)).collect(),
            );
        }
        let mut remap = BTreeMap::new();
        for (lang, sec) in [
            ("japanese", &file.layout.japanese),
            ("chinese", &file.layout.chinese),
            ("english", &file.layout.english),
        ] {
            remap.insert(lang.to_string(), sec.remap.clone());
        }
        Ok(Model {
            keys,
            japanese_table: file
                .layout
                .japanese
                .table
                .clone()
                .unwrap_or_else(|| TABLE_ROMAJI.to_string()),
            remap,
            display_default: file.display_default,
            shift_preview: file.shift_preview_mode(),
            hint: file.display.hint,
            syllable_separator: file.syllable_separator,
            learning: file.learning.enabled,
            emoji_kana: file.emoji.kana,
            emoji_shortcode: file.emoji.shortcode,
            en_completion: file.english.completion,
            space_cjk_to_en: file.smart_convert.space_cjk_to_en,
            space_en_to_cjk: file.smart_convert.space_en_to_cjk,
            sanmi_dict: file.dict.sanmi_dict,
            toggle_indicator: file.ui.toggle_indicator,
            toggle_indicator_ms: file.ui.toggle_indicator_ms,
            ja_punct_preset: file
                .punctuation
                .ja
                .preset
                .clone()
                .unwrap_or_else(|| JaPreset::DEFAULT.as_toml().to_string()),
            ja_punct_custom: file.punctuation.ja.custom.clone(),
            zh_punct_preset: file
                .punctuation
                .zh
                .preset
                .clone()
                .unwrap_or_else(|| ZhPreset::DEFAULT.as_toml().to_string()),
            zh_punct_custom: file.punctuation.zh.custom.clone(),
        })
    }

    /// The built-in defaults.
    pub fn defaults() -> Model {
        Model::from_toml(DEFAULT_TOML).expect("bundled default.toml is valid")
    }

    /// Bindings of `name` (empty if unknown).
    pub fn bindings(&self, name: &str) -> &[String] {
        self.keys.get(name).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Candidates per page (= number of `select_candidate` keys).
    pub fn page_size(&self) -> usize {
        self.bindings("select_candidate").len()
    }

    /// Sets the page size: `select_candidate` becomes `1`..`n`.
    pub fn set_page_size(&mut self, n: usize) {
        let n = n.clamp(1, 9);
        let v = (1..=n).map(|i| i.to_string()).collect();
        self.keys.insert("select_candidate".into(), v);
    }

    /// Keys bound to more than one action: (spec, action names).
    pub fn conflicts(&self) -> Vec<(String, Vec<String>)> {
        let mut by_spec: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for a in ACTIONS {
            for s in self.bindings(a.name) {
                let names = by_spec.entry(normalize_or_keep(s)).or_default();
                if !names.iter().any(|n| n == a.name) {
                    names.push(a.name.to_string());
                }
            }
        }
        by_spec.into_iter().filter(|(_, v)| v.len() > 1).collect()
    }

    /// Checks the model as the IME would load it (`base_dir`: folder of
    /// the settings file, for a custom kana table).
    pub fn validate(&self, base_dir: &Path) -> Result<(), Error> {
        let text = apply("", &Model::defaults(), self)?;
        Config::from_toml_str(&text, base_dir).map_err(|e| Error::Invalid(e.to_string()))?;
        Ok(())
    }
}

/// `s` in the canonical form (`"ctrl+j"` -> `"Ctrl+J"`), or unchanged if it
/// does not parse.
pub fn normalize_or_keep(s: &str) -> String {
    normalize_spec(s).unwrap_or_else(|| s.to_string())
}

/// Canonical form of a key spec: modifiers in a fixed order, and with
/// Ctrl/Alt/Win an upper-case letter.
pub fn normalize_spec(s: &str) -> Option<String> {
    let mut spec: KeySpec = s.parse().ok()?;
    if spec.mods.has_command() {
        if let sanmi_engine::Key::Char(c) = spec.key {
            spec.key = sanmi_engine::Key::Char(c.to_ascii_uppercase());
        }
    }
    Some(spec.to_string())
}

/// Modifier state of a captured key press.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Builds a key spec from a captured key press. `name` is the key name as
/// egui reports it (`"A"`, `"5"`, `"Enter"`, `"Down"`, `"Minus"`, `"F2"`
/// ...). Returns `None` for keys sanmi cannot bind. US layout is assumed.
pub fn spec_from_capture(name: &str, mods: Mods) -> Option<String> {
    let punct = match name {
        "Minus" => Some('-'),
        "Equals" => Some('='),
        "Plus" => Some('+'),
        "OpenBracket" => Some('['),
        "CloseBracket" => Some(']'),
        "Backslash" => Some('\\'),
        "Semicolon" => Some(';'),
        "Quote" => Some('\''),
        "Comma" => Some(','),
        "Period" => Some('.'),
        "Slash" => Some('/'),
        "Backtick" => Some('`'),
        "Colon" => Some(':'),
        "Pipe" => Some('|'),
        "Questionmark" => Some('?'),
        "Exclamationmark" => Some('!'),
        "OpenCurlyBracket" => Some('{'),
        "CloseCurlyBracket" => Some('}'),
        _ => None,
    };
    let mut chars = name.chars();
    let single = match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
        _ => None,
    };
    let command = mods.ctrl || mods.alt;
    let mut prefix = String::new();
    if mods.ctrl {
        prefix.push_str("Ctrl+");
    }
    if mods.alt {
        prefix.push_str("Alt+");
    }
    if let Some(c) = single.or(punct) {
        let c = if command {
            if mods.shift {
                prefix.push_str("Shift+");
            }
            c.to_ascii_uppercase()
        } else if mods.shift {
            keyboard::shifted(c)
        } else {
            c
        };
        let key = if c == '+' {
            "Plus".to_string()
        } else {
            c.to_string()
        };
        return normalize_spec(&format!("{prefix}{key}"));
    }
    let key = match name {
        "Copy" => return Some("Ctrl+C".into()),
        "Cut" => return Some("Ctrl+X".into()),
        "Paste" => return Some("Ctrl+V".into()),
        "Up" | "Down" | "Left" | "Right" | "Enter" | "Tab" | "Space" | "Backspace" | "Delete"
        | "Escape" | "Home" | "End" | "PageUp" | "PageDown" => name.to_string(),
        "ArrowUp" => "Up".into(),
        "ArrowDown" => "Down".into(),
        "ArrowLeft" => "Left".into(),
        "ArrowRight" => "Right".into(),
        n if n.starts_with('F') => n.to_string(),
        _ => return None,
    };
    if mods.shift {
        prefix.push_str("Shift+");
    }
    normalize_spec(&format!("{prefix}{key}"))
}

fn str_array(v: &[String]) -> Value {
    let mut a = Array::new();
    for s in v {
        a.push(s.as_str());
    }
    Value::Array(a)
}

/// Sets `table[key] = value`, keeping the comments around an existing value.
fn set_value(table: &mut Table, key: &str, mut value: Value) {
    if let Some(item) = table.get_mut(key) {
        if let Some(old) = item.as_value() {
            *value.decor_mut() = old.decor().clone();
        } else {
            value.decor_mut().set_prefix(" ");
        }
        // Assign in place so the key (and the comments above it) stay.
        *item = Item::Value(value);
    } else {
        value.decor_mut().set_prefix(" ");
        table.insert(key, Item::Value(value));
    }
}

/// The table at `path`, created (as `[a.b]`) if missing.
fn table_at<'a>(doc: &'a mut DocumentMut, path: &[&str]) -> Result<&'a mut Table, Error> {
    let mut t = doc.as_table_mut();
    for (i, k) in path.iter().enumerate() {
        if !t.contains_key(k) {
            let mut nt = Table::new();
            // Parents of the table we write stay implicit (no `[layout]`).
            nt.set_implicit(i + 1 < path.len());
            t.insert(k, Item::Table(nt));
        }
        t = t[k]
            .as_table_mut()
            .ok_or_else(|| Error::Invalid(format!("{} is not a table", path[..=i].join("."))))?;
    }
    Ok(t)
}

fn apply_custom_map(
    doc: &mut DocumentMut,
    path: &[&str],
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
) -> Result<(), Error> {
    if old == new {
        return Ok(());
    }
    let t = table_at(doc, path)?;
    let stale: Vec<String> = t
        .iter()
        .map(|(k, _)| k.to_string())
        .filter(|k| !new.contains_key(k))
        .collect();
    for k in stale {
        t.remove(&k);
    }
    for (from, to) in new {
        if t.get(from).and_then(Item::as_str) != Some(to.as_str()) {
            set_value(t, from, Value::from(to.as_str()));
        }
    }
    Ok(())
}

/// Writes into `doc_text` (the current settings file; may be empty) every
/// setting that differs between `old` and `new`, and nothing else.
pub fn apply(doc_text: &str, old: &Model, new: &Model) -> Result<String, Error> {
    let mut doc: DocumentMut = doc_text
        .parse()
        .map_err(|e: toml_edit::TomlError| Error::Parse(e.to_string()))?;
    if old.display_default != new.display_default {
        let v = match new.display_default {
            DisplayMode::Raw => "raw",
            DisplayMode::Kana => "kana",
        };
        set_value(doc.as_table_mut(), "display_default", Value::from(v));
    }
    if old.shift_preview != new.shift_preview {
        let t = doc.as_table_mut();
        set_value(t, "shift_preview", Value::from(new.shift_preview.as_toml()));
        t.remove("shift_preview_raw");
    }
    if old.hint != new.hint {
        let t = table_at(&mut doc, &["display"])?;
        set_value(t, "hint", Value::from(new.hint.as_toml()));
    }
    if old.syllable_separator != new.syllable_separator {
        set_value(
            doc.as_table_mut(),
            "syllable_separator",
            Value::from(new.syllable_separator.as_str()),
        );
    }
    if old.learning != new.learning {
        let t = table_at(&mut doc, &["learning"])?;
        set_value(t, "enabled", Value::from(new.learning));
    }
    if old.emoji_kana != new.emoji_kana {
        let t = table_at(&mut doc, &["emoji"])?;
        set_value(t, "kana", Value::from(new.emoji_kana));
    }
    if old.emoji_shortcode != new.emoji_shortcode {
        let t = table_at(&mut doc, &["emoji"])?;
        set_value(t, "shortcode", Value::from(new.emoji_shortcode));
    }
    if old.en_completion != new.en_completion {
        let t = table_at(&mut doc, &["english"])?;
        set_value(t, "completion", Value::from(new.en_completion));
    }
    if old.space_cjk_to_en != new.space_cjk_to_en {
        let t = table_at(&mut doc, &["smart_convert"])?;
        set_value(t, "space_cjk_to_en", Value::from(new.space_cjk_to_en));
    }
    if old.space_en_to_cjk != new.space_en_to_cjk {
        let t = table_at(&mut doc, &["smart_convert"])?;
        set_value(t, "space_en_to_cjk", Value::from(new.space_en_to_cjk));
    }
    if old.sanmi_dict != new.sanmi_dict {
        let t = table_at(&mut doc, &["dict"])?;
        set_value(t, "sanmi_dict", Value::from(new.sanmi_dict));
    }
    if old.toggle_indicator != new.toggle_indicator {
        let t = table_at(&mut doc, &["ui"])?;
        set_value(t, "toggle_indicator", Value::from(new.toggle_indicator));
    }
    if old.toggle_indicator_ms != new.toggle_indicator_ms {
        let t = table_at(&mut doc, &["ui"])?;
        set_value(
            t,
            "toggle_indicator_ms",
            Value::from(new.toggle_indicator_ms),
        );
    }
    if old.ja_punct_preset != new.ja_punct_preset {
        let t = table_at(&mut doc, &["punctuation", "ja"])?;
        set_value(t, "preset", Value::from(new.ja_punct_preset.as_str()));
    }
    apply_custom_map(
        &mut doc,
        &["punctuation", "ja", "custom"],
        &old.ja_punct_custom,
        &new.ja_punct_custom,
    )?;
    if old.zh_punct_preset != new.zh_punct_preset {
        let t = table_at(&mut doc, &["punctuation", "zh"])?;
        set_value(t, "preset", Value::from(new.zh_punct_preset.as_str()));
    }
    apply_custom_map(
        &mut doc,
        &["punctuation", "zh", "custom"],
        &old.zh_punct_custom,
        &new.zh_punct_custom,
    )?;
    if old.japanese_table != new.japanese_table {
        let t = table_at(&mut doc, &["layout", "japanese"])?;
        set_value(t, "table", Value::from(new.japanese_table.as_str()));
    }
    for (lang, _) in LANGS {
        let empty = BTreeMap::new();
        let o = old.remap.get(lang).unwrap_or(&empty);
        let n = new.remap.get(lang).unwrap_or(&empty);
        if o == n {
            continue;
        }
        let t = table_at(&mut doc, &["layout", lang, "remap"])?;
        let stale: Vec<String> = t
            .iter()
            .map(|(k, _)| k.to_string())
            .filter(|k| !n.contains_key(k))
            .collect();
        for k in stale {
            t.remove(&k);
        }
        for (from, to) in n {
            if t.get(from).and_then(Item::as_str) != Some(to.as_str()) {
                set_value(t, from, Value::from(to.as_str()));
            }
        }
    }
    let changed: Vec<&ActionInfo> = ACTIONS
        .iter()
        .filter(|a| old.bindings(a.name) != new.bindings(a.name))
        .collect();
    if !changed.is_empty() {
        let t = table_at(&mut doc, &["keys"])?;
        for a in changed {
            set_value(t, a.name, str_array(new.bindings(a.name)));
            if a.name == "convert_katakana" {
                // The old name would otherwise take over again.
                t.remove("commit_katakana");
            }
            if a.name == "convert_hiragana" {
                t.remove("commit_hiragana");
            }
        }
    }
    Ok(doc.to_string())
}

/// Reads the settings file; a missing file means "all defaults".
pub fn read(path: &Path) -> Result<(String, Model), Error> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(Error::Io(path.to_path_buf(), e)),
    };
    let model = Model::from_toml(&text)?;
    Ok((text, model))
}

/// Result of [`save`].
#[derive(Debug)]
pub struct Saved {
    /// Copy of the previous file, if there was one.
    pub backup: Option<PathBuf>,
    /// The new file text.
    pub text: String,
}

/// Backup path of a settings file (`config.toml.bak`).
pub fn backup_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".bak");
    PathBuf::from(s)
}

/// Writes the changes between `old` and `new` into the settings file at
/// `path` (re-read now, so edits made meanwhile in an editor are kept),
/// after checking that the IME can load the result. The previous file is
/// kept as `config.toml.bak`.
pub fn save(path: &Path, old: &Model, new: &Model) -> Result<Saved, Error> {
    let current = match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(Error::Io(path.to_path_buf(), e)),
    };
    let text = apply(current.as_deref().unwrap_or(""), old, new)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    Config::from_toml_str(&text, dir).map_err(|e| Error::Invalid(e.to_string()))?;
    std::fs::create_dir_all(dir).map_err(|e| Error::Io(dir.to_path_buf(), e))?;
    let mut backup = None;
    if current.is_some() {
        let b = backup_path(path);
        std::fs::copy(path, &b).map_err(|e| Error::Io(b.clone(), e))?;
        backup = Some(b);
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, &text).map_err(|e| Error::Io(tmp.clone(), e))?;
    std::fs::rename(&tmp, path).map_err(|e| Error::Io(path.to_path_buf(), e))?;
    Ok(Saved { backup, text })
}

/// `%APPDATA%\sanmi\config.toml`.
/// `YYYY-MM-DD` (UTC) of Unix seconds, for the user dictionary list.
pub fn format_date(secs: u64) -> String {
    if secs == 0 {
        return "-".into();
    }
    // Days to civil date (Howard Hinnant's algorithm).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Whether a user dictionary entry matches the list's search text
/// (reading or word, ignoring case).
pub fn entry_matches(e: &sanmi_engine::userdict::Entry, filter: &str) -> bool {
    let f = filter.trim().to_lowercase();
    f.is_empty() || e.reading.to_lowercase().contains(&f) || e.word.to_lowercase().contains(&f)
}

pub fn default_config_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("sanmi").join("config.toml"))
}

/// Defaults of `[keys]` (for "reset to default").
pub fn default_bindings(name: &str) -> Vec<String> {
    KeysSection::default()
        .get(name)
        .map(|v| v.iter().map(|s| normalize_or_keep(s)).collect())
        .unwrap_or_default()
}

// --- supplementary dictionary (辞書を更新) ----------------------------------

/// Where the newest `sanmi-ja-extra.dict` is published (a release asset
/// replaced by `.github/workflows/ja-extra-dict.yml`).
pub const JA_EXTRA_URL: &str =
    "https://github.com/cympfh/sanmi/releases/download/ja-extra-dict/sanmi-ja-extra.dict";

/// Where the newest `sanmi-dict.dict` (the user's own word list, repository
/// `cympfh/sanmi-dict`) is published: the latest release's asset.
pub const SANMI_DICT_URL: &str =
    "https://github.com/cympfh/sanmi-dict/releases/latest/download/sanmi-dict.dict";

/// The Chinese and English parts of sanmi-dict (published with the same
/// release; a release from before they existed has neither).
pub const SANMI_DICT_ZH_URL: &str =
    "https://github.com/cympfh/sanmi-dict/releases/latest/download/sanmi-dict-zh.dict";
pub const SANMI_DICT_EN_URL: &str =
    "https://github.com/cympfh/sanmi-dict/releases/latest/download/sanmi-dict-en.dict";

/// One `sanmi-ja-extra.dict` on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraFile {
    pub path: PathBuf,
    pub version: String,
    pub rev: u32,
    pub entries: String,
    /// Modification time (seconds since the epoch, 0 if unknown).
    pub modified: u64,
}

/// The installed and downloaded copies, and which one the IME uses.
#[derive(Debug, Clone, Default)]
pub struct ExtraStatus {
    pub installed: Option<ExtraFile>,
    pub user: Option<ExtraFile>,
    pub active: Option<sanmi_engine::jaextra::Source>,
}

impl ExtraStatus {
    pub fn active_file(&self) -> Option<&ExtraFile> {
        match self.active? {
            sanmi_engine::jaextra::Source::Installed => self.installed.as_ref(),
            sanmi_engine::jaextra::Source::User => self.user.as_ref(),
        }
    }
}

fn extra_file(path: &Path) -> Option<ExtraFile> {
    let meta = sanmi_engine::jaextra::read_meta(path).ok()?;
    let modified = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some(ExtraFile {
        path: path.to_path_buf(),
        version: meta.version().to_string(),
        rev: meta.rev(),
        entries: meta.get("entries").unwrap_or("?").to_string(),
        modified,
    })
}

/// Reads both copies and picks the one the IME uses (the same rule:
/// [`sanmi_engine::jaextra::load_best`]).
pub fn extra_status(
    installed: &Path,
    user: &Path,
    main: Option<&sanmi_engine::Dictionary>,
) -> ExtraStatus {
    let i = installed.is_file().then_some(installed);
    let u = user.is_file().then_some(user);
    ExtraStatus {
        installed: i.and_then(extra_file),
        user: u.and_then(extra_file),
        active: sanmi_engine::jaextra::load_best(i, u, main).map(|f| f.source),
    }
}

/// `20261015` -> `2026-10-15`; other forms as they are.
pub fn format_version(v: &str) -> String {
    let (date, rest) = v.split_at(v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len()));
    if date.len() == 8 {
        format!("{}-{}-{}{rest}", &date[..4], &date[4..6], &date[6..])
    } else {
        v.to_string()
    }
}

/// What [`apply_update`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// Installed into the user's folder: version, rev.
    Installed(String, u32),
    /// The download is not newer than the dictionary in use.
    UpToDate(String),
}

/// Checks a downloaded dictionary (SHA-256 against the published
/// `.sha256` text if given, the embedded checksum, the POS ids) and, if it
/// is newer than `current` (release, rev), installs it into `user_dir`.
pub fn apply_update(
    user_dir: &Path,
    bytes: &[u8],
    sha256_text: Option<&str>,
    current: Option<(String, u32)>,
    main: Option<&sanmi_engine::Dictionary>,
) -> Result<UpdateOutcome, String> {
    apply_update_as(
        user_dir,
        sanmi_engine::jaextra::FILE_NAME,
        bytes,
        sha256_text,
        current,
        main,
    )
}

/// [`apply_update`] for any of the dictionary files
/// ([`sanmi_engine::jaextra::FILE_NAME`], [`sanmi_engine::jaextra::WORDS_FILE_NAME`],
/// and the Chinese / English word lists, which pass `main = None`).
pub fn apply_update_as(
    user_dir: &Path,
    file_name: &str,
    bytes: &[u8],
    sha256_text: Option<&str>,
    current: Option<(String, u32)>,
    main: Option<&sanmi_engine::Dictionary>,
) -> Result<UpdateOutcome, String> {
    if let Some(t) = sha256_text {
        let want = t
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if want != sanmi_engine::jaextra::sha256_hex(bytes) {
            return Err("ダウンロードした辞書のチェックサムが合いません".into());
        }
    }
    let meta = sanmi_engine::jaextra::verify(bytes)
        .map_err(|e| format!("ダウンロードした辞書が壊れています ({e})"))?;
    if current.as_ref().is_some_and(|c| *c >= meta.freshness()) {
        return Ok(UpdateOutcome::UpToDate(meta.version().to_string()));
    }
    sanmi_engine::jaextra::install_user_copy_as(user_dir, file_name, bytes, main)
        .map_err(|e| format!("辞書を置けませんでした ({e})"))?;
    Ok(UpdateOutcome::Installed(
        meta.version().to_string(),
        meta.rev(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extra_bytes(version: &str, rev: u32) -> Vec<u8> {
        let mut m = sanmi_engine::jaextra::Meta::new();
        m.set("version", version);
        m.set("rev", &rev.to_string());
        m.set("entries", "1");
        let mut b = sanmi_engine::jaextra::ExtraBuilder::new(3, m);
        b.add("きめつのやいば", 1, 1, 9000, "鬼滅の刃");
        b.build().unwrap()
    }

    #[test]
    fn extra_update_flow() {
        let dir = std::env::temp_dir().join(format!("sanmi-settings-jex-{}", std::process::id()));
        let inst = dir.join("inst");
        let user = dir.join("user");
        std::fs::create_dir_all(&inst).unwrap();
        let ip = inst.join(sanmi_engine::jaextra::FILE_NAME);
        let up = user.join(sanmi_engine::jaextra::FILE_NAME);
        std::fs::write(&ip, extra_bytes("20261015", 1)).unwrap();
        let st = extra_status(&ip, &up, None);
        assert_eq!(st.active_file().unwrap().version, "20261015");
        assert!(st.user.is_none());
        let cur = Some(("20261015".to_string(), 1));
        // Same release: nothing to do.
        let same = extra_bytes("20261015", 1);
        assert_eq!(
            apply_update(&user, &same, None, cur.clone(), None).unwrap(),
            UpdateOutcome::UpToDate("20261015".into())
        );
        // Newer, with a matching checksum file.
        let new = extra_bytes("20270115", 1);
        let sum = format!(
            "{}  sanmi-ja-extra.dict\n",
            sanmi_engine::jaextra::sha256_hex(&new)
        );
        assert_eq!(
            apply_update(&user, &new, Some(&sum), cur.clone(), None).unwrap(),
            UpdateOutcome::Installed("20270115".into(), 1)
        );
        let st = extra_status(&ip, &up, None);
        assert_eq!(st.active, Some(sanmi_engine::jaextra::Source::User));
        assert_eq!(st.active_file().unwrap().version, "20270115");
        // A wrong checksum is refused.
        let newer = extra_bytes("20280101", 1);
        assert!(apply_update(&user, &newer, Some(&sum), cur, None).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn versions_read_as_dates() {
        assert_eq!(format_version("20261015"), "2026-10-15");
        assert_eq!(format_version("20260723.1"), "2026-07-23.1");
        assert_eq!(format_version("x"), "x");
    }

    #[test]
    fn actions_match_engine() {
        assert_eq!(ACTIONS.len(), KeysSection::ACTION_NAMES.len());
        for name in KeysSection::ACTION_NAMES {
            assert!(ACTIONS.iter().any(|a| a.name == name), "{name}");
        }
    }

    #[test]
    fn toggle_ime_is_editable_and_saved() {
        let old = Model::defaults();
        assert_eq!(old.bindings("toggle_ime"), ["Ctrl+Space"]);
        // Capturing Ctrl+Space in the key recorder.
        let ctrl = Mods {
            ctrl: true,
            alt: false,
            shift: false,
        };
        assert_eq!(
            spec_from_capture("Space", ctrl).as_deref(),
            Some("Ctrl+Space")
        );
        // Change it, save it, read it back.
        let mut new = old.clone();
        new.keys
            .insert("toggle_ime".into(), vec!["Ctrl+Space".into(), "F13".into()]);
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        assert!(
            out.contains("toggle_ime       = [\"Ctrl+Space\", \"F13\"]")
                || out.contains("toggle_ime = [\"Ctrl+Space\", \"F13\"]"),
            "{out}"
        );
        let back = Model::from_toml(&out).unwrap();
        assert_eq!(back.bindings("toggle_ime"), ["Ctrl+Space", "F13"]);
        // The engine accepts what the screen wrote.
        let c = Config::from_toml_str(&out, std::path::Path::new(".")).unwrap();
        assert_eq!(c.toggle_ime.len(), 2);
        // No key at all is allowed ("使わない").
        new.keys.insert("toggle_ime".into(), vec![]);
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        assert!(Model::from_toml(&out)
            .unwrap()
            .bindings("toggle_ime")
            .is_empty());
        assert!(Config::from_toml_str(&out, std::path::Path::new("."))
            .unwrap()
            .toggle_ime
            .is_empty());
    }

    #[test]
    fn defaults_from_bundled_file() {
        let m = Model::defaults();
        assert_eq!(m.bindings("convert_japanese"), ["Ctrl+J"]);
        assert!(m.bindings("commit_english").is_empty());
        assert_eq!(m.bindings("commit"), ["Enter", "Shift+Enter"]);
        assert_eq!(m.page_size(), 9);
        assert_eq!(m.japanese_table, "romaji.txt");
        assert_eq!(m.shift_preview, ShiftPreview::Convert);
        assert_eq!(m.hint, HintMode::JaZh);
        assert!(m.conflicts().is_empty(), "{:?}", m.conflicts());
        // An empty file is the same as the defaults.
        assert_eq!(Model::from_toml("").unwrap(), m);
    }

    #[test]
    fn unchanged_model_writes_nothing() {
        let m = Model::from_toml(DEFAULT_TOML).unwrap();
        assert_eq!(apply(DEFAULT_TOML, &m, &m).unwrap(), DEFAULT_TOML);
    }

    #[test]
    fn writes_only_changes_and_keeps_comments() {
        let old = Model::from_toml(DEFAULT_TOML).unwrap();
        let mut new = old.clone();
        new.keys.insert(
            "convert_japanese".into(),
            vec!["Ctrl+J".into(), "F7".into()],
        );
        new.display_default = DisplayMode::Kana;
        new.japanese_table = TABLE_GOGYO.into();
        new.remap
            .get_mut("english")
            .unwrap()
            .insert("'".into(), "q".into());
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        // Comments survive.
        assert!(out.contains("# convert the current word as Japanese\n"));
        assert!(out.contains("convert_japanese = [\"Ctrl+J\", \"F7\"]"));
        assert!(out.contains("display_default = \"kana\""));
        assert!(out.contains("table = \"gogyo.txt\""));
        // Round trip: reading the result gives the new model.
        assert_eq!(Model::from_toml(&out).unwrap(), new);
        // Other lines are untouched.
        let before: Vec<&str> = DEFAULT_TOML.lines().collect();
        let added: Vec<&str> = out.lines().filter(|l| !before.contains(l)).collect();
        assert_eq!(added.len(), 4, "{added:?}");
        assert_eq!(out.lines().count(), before.len() + 1);
        Config::from_toml_str(&out, Path::new(".")).unwrap();
    }

    #[test]
    fn writes_into_empty_and_partial_files() {
        let old = Model::from_toml("").unwrap();
        let mut new = old.clone();
        new.keys
            .insert("cancel".into(), vec!["Escape".into(), "Ctrl+G".into()]);
        new.remap
            .get_mut("japanese")
            .unwrap()
            .insert("q".into(), "-".into());
        new.shift_preview = ShiftPreview::Off;
        let out = apply(
            "# mine\ndisplay_default = \"raw\"\nshift_preview_raw = true\n",
            &old,
            &new,
        )
        .unwrap();
        assert!(out.starts_with("# mine\n"));
        assert!(!out.contains("shift_preview_raw"));
        assert!(!out.contains("[layout]\n"), "{out}");
        assert_eq!(Model::from_toml(&out).unwrap(), new);
        // Removing a remap removes the line.
        let mut newer = new.clone();
        newer.remap.get_mut("japanese").unwrap().clear();
        let out2 = apply(&out, &new, &newer).unwrap();
        assert!(!out2.contains("q = "), "{out2}");
        assert_eq!(Model::from_toml(&out2).unwrap(), newer);
    }

    #[test]
    fn punctuation_roundtrip() {
        let old = Model::defaults();
        assert_eq!(old.ja_punct_preset, "ten-maru");
        assert_eq!(old.zh_punct_preset, "fullwidth");
        assert!(old.ja_punct_custom.is_empty() && old.zh_punct_custom.is_empty());
        let mut new = old.clone();
        new.ja_punct_preset = "comma-maru".into();
        new.ja_punct_custom.insert(",".into(), "，".into());
        new.zh_punct_preset = "halfwidth".into();
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        assert!(out.contains("preset = \"comma-maru\""), "{out}");
        assert!(out.contains("preset = \"halfwidth\""), "{out}");
        assert_eq!(Model::from_toml(&out).unwrap(), new);
        Config::from_toml_str(&out, Path::new(".")).unwrap();
        // Clearing a custom key removes the line.
        let mut newer = new.clone();
        newer.ja_punct_custom.clear();
        let out2 = apply(&out, &new, &newer).unwrap();
        assert_eq!(Model::from_toml(&out2).unwrap(), newer);
    }

    #[test]
    fn stale_defaults_stay_unwritten() {
        // A file with an earlier default: the screen shows the current
        // default and saving another change leaves that line alone.
        let text = "[keys]\nconvert_japanese = [\"RAlt\"]\n";
        let old = Model::from_toml(text).unwrap();
        assert_eq!(old.bindings("convert_japanese"), ["Ctrl+J"]);
        let mut new = old.clone();
        new.keys
            .insert("commit".into(), vec!["Enter".into(), "Ctrl+M".into()]);
        let out = apply(text, &old, &new).unwrap();
        assert!(out.contains("convert_japanese = [\"RAlt\"]"));
        assert_eq!(Model::from_toml(&out).unwrap(), new);
    }

    #[test]
    fn katakana_old_name_is_removed() {
        let text = "[keys]\ncommit_katakana = [\"F7\"]\n";
        let old = Model::from_toml(text).unwrap();
        assert_eq!(old.bindings("convert_katakana"), ["F7"]);
        let mut new = old.clone();
        new.keys
            .insert("convert_katakana".into(), vec!["Ctrl+I".into()]);
        let out = apply(text, &old, &new).unwrap();
        assert!(!out.contains("commit_katakana"));
        assert_eq!(Model::from_toml(&out).unwrap(), new);
    }

    #[test]
    fn hiragana_old_name_is_removed() {
        let text = "[keys]\ncommit_hiragana = [\"F8\"]\n";
        let old = Model::from_toml(text).unwrap();
        assert_eq!(old.bindings("convert_hiragana"), ["F8"]);
        let mut new = old.clone();
        new.keys
            .insert("convert_hiragana".into(), vec!["Ctrl+U".into()]);
        let out = apply(text, &old, &new).unwrap();
        assert!(!out.contains("commit_hiragana"));
        assert_eq!(Model::from_toml(&out).unwrap(), new);
    }

    #[test]
    fn save_keeps_backup() {
        let dir = std::env::temp_dir().join(format!("sanmi-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // Missing file: written fresh, no backup.
        let (_, old) = read(&path).unwrap();
        let mut new = old.clone();
        new.set_page_size(5);
        let s = save(&path, &old, &new).unwrap();
        assert!(s.backup.is_none());
        assert_eq!(read(&path).unwrap().1.page_size(), 5);
        // Existing file: backup holds the previous text.
        let (before, old) = read(&path).unwrap();
        let mut new = old.clone();
        new.display_default = DisplayMode::Kana;
        let s = save(&path, &old, &new).unwrap();
        assert_eq!(std::fs::read_to_string(s.backup.unwrap()).unwrap(), before);
        assert_eq!(read(&path).unwrap().1, new);
        // Invalid settings are refused and the file is left alone.
        let mut bad = new.clone();
        bad.japanese_table = "no-such-table.txt".into();
        let now = std::fs::read_to_string(&path).unwrap();
        assert!(save(&path, &new, &bad).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), now);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn spec_normalize_and_format() {
        assert_eq!(normalize_spec("ctrl+j").as_deref(), Some("Ctrl+J"));
        assert_eq!(
            normalize_spec("shift+ctrl+tab").as_deref(),
            Some("Ctrl+Shift+Tab")
        );
        assert_eq!(normalize_spec("pgdn").as_deref(), Some("PageDown"));
        assert_eq!(normalize_spec("ralt").as_deref(), Some("RAlt"));
        assert_eq!(normalize_spec("Plus").as_deref(), Some("Plus"));
        assert_eq!(normalize_spec("a").as_deref(), Some("a"));
        assert_eq!(normalize_spec("Hyper+x"), None);
        for a in ACTIONS {
            for s in Model::defaults().bindings(a.name) {
                assert_eq!(normalize_spec(s).as_deref(), Some(s.as_str()));
                s.parse::<KeySpec>().unwrap();
            }
        }
    }

    #[test]
    fn capture() {
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..none };
        let shift = Mods {
            shift: true,
            ..none
        };
        assert_eq!(spec_from_capture("J", ctrl).as_deref(), Some("Ctrl+J"));
        assert_eq!(spec_from_capture("J", none).as_deref(), Some("j"));
        assert_eq!(spec_from_capture("J", shift).as_deref(), Some("J"));
        assert_eq!(spec_from_capture("1", shift).as_deref(), Some("!"));
        assert_eq!(spec_from_capture("Equals", shift).as_deref(), Some("Plus"));
        assert_eq!(spec_from_capture("Minus", none).as_deref(), Some("-"));
        assert_eq!(spec_from_capture("Backtick", none).as_deref(), Some("`"));
        assert_eq!(
            spec_from_capture("Enter", shift).as_deref(),
            Some("Shift+Enter")
        );
        assert_eq!(
            spec_from_capture("Tab", shift).as_deref(),
            Some("Shift+Tab")
        );
        assert_eq!(spec_from_capture("Down", none).as_deref(), Some("Down"));
        assert_eq!(spec_from_capture("F7", none).as_deref(), Some("F7"));
        assert_eq!(
            spec_from_capture(
                "K",
                Mods {
                    ctrl: true,
                    shift: true,
                    alt: false
                }
            )
            .as_deref(),
            Some("Ctrl+Shift+K")
        );
        assert_eq!(spec_from_capture("Copy", none).as_deref(), Some("Ctrl+C"));
        assert_eq!(spec_from_capture("Insert", none), None);
        assert_eq!(spec_from_capture("F30", none), None);
    }

    #[test]
    fn conflicts_found() {
        let mut m = Model::defaults();
        m.keys
            .insert("convert_chinese".into(), vec!["ctrl+j".into()]);
        let c = m.conflicts();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].0, "Ctrl+J");
        assert_eq!(c[0].1, ["convert_japanese", "convert_chinese"]);
    }

    #[test]
    fn table_kinds() {
        assert_eq!(table_kind("gogyo.txt"), TableKind::Gogyo);
        assert_eq!(table_kind("builtin:romaji"), TableKind::Romaji);
        assert_eq!(table_kind("my.txt"), TableKind::Custom);
    }

    #[test]
    fn writes_learning_toggle() {
        let old = Model::defaults();
        assert!(old.learning);
        let mut new = old.clone();
        new.learning = false;
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        let loaded = Model::from_toml(&out).unwrap();
        assert!(!loaded.learning);
        assert!(out.contains("enabled = false"), "{out}");
        // From an empty file too, and back on.
        let out = apply("", &old, &new).unwrap();
        assert!(!Model::from_toml(&out).unwrap().learning);
        let back = apply(&out, &loaded, &old).unwrap();
        assert!(Model::from_toml(&back).unwrap().learning);
    }

    #[test]
    fn writes_shift_preview_choice() {
        let old = Model::defaults();
        for m in [ShiftPreview::Raw, ShiftPreview::Kana, ShiftPreview::Off] {
            let mut new = old.clone();
            new.shift_preview = m;
            let out = apply("", &old, &new).unwrap();
            assert!(
                out.contains(&format!("shift_preview = \"{}\"", m.as_toml())),
                "{out}"
            );
            assert_eq!(Model::from_toml(&out).unwrap().shift_preview, m);
        }
        // An old flag is read as the new default, and not rewritten unless
        // the choice is changed.
        let m = Model::from_toml("shift_preview = true\n").unwrap();
        assert_eq!(m.shift_preview, ShiftPreview::Convert);
        assert_eq!(
            apply("shift_preview = true\n", &m, &m).unwrap(),
            "shift_preview = true\n"
        );
        let m = Model::from_toml("shift_preview_raw = false\n").unwrap();
        assert_eq!(m.shift_preview, ShiftPreview::Off);
        // The keys of an old copy of the defaults read as the new ones.
        let m =
            Model::from_toml("[keys]\ncommit = [\"Enter\"]\ncommit_english = [\"Shift+Enter\"]\n")
                .unwrap();
        assert_eq!(m.bindings("commit"), ["Enter", "Shift+Enter"]);
        assert!(m.bindings("commit_english").is_empty());
    }

    #[test]
    fn writes_english_completion_toggle() {
        let old = Model::defaults();
        assert!(old.en_completion);
        let mut new = old.clone();
        new.en_completion = false;
        let out = apply("", &old, &new).unwrap();
        assert!(
            out.contains("[english]") && out.contains("completion = false"),
            "{out}"
        );
        assert!(!Model::from_toml(&out).unwrap().en_completion);
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        assert!(!Model::from_toml(&out).unwrap().en_completion);
    }

    #[test]
    fn writes_the_space_toggles() {
        let old = Model::defaults();
        assert!(old.space_cjk_to_en && old.space_en_to_cjk);
        // Old files without the keys: both on.
        let m = Model::from_toml("[smart_convert]\nmode_bias = 1.0\n").unwrap();
        assert!(m.space_cjk_to_en && m.space_en_to_cjk);
        let mut new = old.clone();
        new.space_cjk_to_en = false;
        let out = apply("", &old, &new).unwrap();
        assert!(
            out.contains("[smart_convert]") && out.contains("space_cjk_to_en = false"),
            "{out}"
        );
        assert!(!out.contains("space_en_to_cjk"), "{out}");
        let m = Model::from_toml(&out).unwrap();
        assert!(!m.space_cjk_to_en && m.space_en_to_cjk);
        let mut new = old.clone();
        new.space_en_to_cjk = false;
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        let m = Model::from_toml(&out).unwrap();
        assert!(m.space_cjk_to_en && !m.space_en_to_cjk);
        // Nothing changed: nothing written.
        assert_eq!(apply("", &old, &old).unwrap(), "");
    }

    #[test]
    fn writes_emoji_toggles() {
        let old = Model::defaults();
        assert!(old.emoji_kana && old.emoji_shortcode);
        let mut new = old.clone();
        new.emoji_kana = false;
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        let loaded = Model::from_toml(&out).unwrap();
        assert!(!loaded.emoji_kana && loaded.emoji_shortcode);
        assert!(out.contains("kana = false"), "{out}");
        // From an empty file: only the changed key is written.
        let mut new = old.clone();
        new.emoji_shortcode = false;
        let out = apply("", &old, &new).unwrap();
        assert!(
            out.contains("shortcode = false") && !out.contains("kana"),
            "{out}"
        );
        let loaded = Model::from_toml(&out).unwrap();
        assert!(loaded.emoji_kana && !loaded.emoji_shortcode);
        let back = apply(&out, &loaded, &old).unwrap();
        assert!(Model::from_toml(&back).unwrap().emoji_shortcode);
        // Nothing changed, nothing written.
        assert_eq!(apply("# mine\n", &old, &old).unwrap(), "# mine\n");
    }

    #[test]
    fn writes_toggle_indicator() {
        let old = Model::defaults();
        assert!(old.toggle_indicator);
        // A file without the key reads as on.
        assert!(Model::from_toml("").unwrap().toggle_indicator);
        let mut new = old.clone();
        new.toggle_indicator = false;
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        assert!(!Model::from_toml(&out).unwrap().toggle_indicator);
        assert!(out.contains("toggle_indicator = false"), "{out}");
        assert!(
            !Config::from_toml_str(&out, Path::new("."))
                .unwrap()
                .toggle_indicator
        );
        let out = apply("", &old, &new).unwrap();
        assert!(!Model::from_toml(&out).unwrap().toggle_indicator);
        let back = apply(&out, &new, &old).unwrap();
        assert!(Model::from_toml(&back).unwrap().toggle_indicator);
    }

    #[test]
    fn saving_another_setting_keeps_the_gogyo_table_choice() {
        // A config.toml from before 0.15.0 (default was gogyo) that names
        // gogyo, saved by a newer settings screen for an unrelated change:
        // the table line stays as it was.
        let text = "# my settings\n[layout.japanese]\nbase = \"qwerty\"\ntable = \"gogyo.txt\"        # keep me\n\n[ui]\ntoggle_indicator = true\n";
        let old = Model::from_toml(text).unwrap();
        assert_eq!(old.japanese_table, "gogyo.txt");
        let mut new = old.clone();
        new.toggle_indicator_ms = 0;
        let out = apply(text, &old, &new).unwrap();
        assert!(
            out.contains("table = \"gogyo.txt\"        # keep me"),
            "{out}"
        );
        assert!(!out.contains("romaji.txt"), "{out}");
        assert_eq!(Model::from_toml(&out).unwrap().japanese_table, "gogyo.txt");
        // Saving with no change at all writes nothing.
        assert_eq!(apply(text, &old, &old).unwrap(), text);
    }

    #[test]
    fn writes_toggle_indicator_ms() {
        let old = Model::defaults();
        assert_eq!(old.toggle_indicator_ms, 500);
        assert_eq!(Model::from_toml("").unwrap().toggle_indicator_ms, 500);
        let mut new = old.clone();
        new.toggle_indicator_ms = -1;
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        assert_eq!(Model::from_toml(&out).unwrap().toggle_indicator_ms, -1);
        assert!(out.contains("toggle_indicator_ms = -1"), "{out}");
        // The boolean is untouched.
        assert!(Model::from_toml(&out).unwrap().toggle_indicator);
        new.toggle_indicator_ms = 1500;
        new.toggle_indicator = false;
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        let back = Model::from_toml(&out).unwrap();
        assert_eq!(back.toggle_indicator_ms, 1500);
        assert!(!back.toggle_indicator);
        assert_eq!(
            Config::from_toml_str(&out, Path::new("."))
                .unwrap()
                .toggle_indicator_ms,
            1500
        );
    }

    #[test]
    fn writes_sanmi_dict_toggle() {
        let old = Model::defaults();
        assert!(old.sanmi_dict);
        let mut new = old.clone();
        new.sanmi_dict = false;
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        assert!(!Model::from_toml(&out).unwrap().sanmi_dict);
        assert!(out.contains("sanmi_dict = false"), "{out}");
        let out = apply("", &old, &new).unwrap();
        assert!(!Model::from_toml(&out).unwrap().sanmi_dict);
    }

    #[test]
    fn sanmi_dict_update_uses_its_own_file() {
        let dir = std::env::temp_dir().join(format!("sanmi-words-upd-{}", std::process::id()));
        let name = sanmi_engine::jaextra::WORDS_FILE_NAME;
        let bytes = extra_bytes("20261206", 1);
        let r = apply_update_as(&dir, name, &bytes, None, None, None).unwrap();
        assert_eq!(r, UpdateOutcome::Installed("20261206".into(), 1));
        assert!(dir.join(name).is_file());
        assert!(!dir.join(sanmi_engine::jaextra::FILE_NAME).exists());
        let cur = Some(("20261206".to_string(), 1));
        let r = apply_update_as(&dir, name, &bytes, None, cur, None).unwrap();
        assert_eq!(r, UpdateOutcome::UpToDate("20261206".into()));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn chinese_and_english_word_lists_install_without_the_main_dictionary() {
        let dir = std::env::temp_dir().join(format!("sanmi-words-zh-{}", std::process::id()));
        for name in [
            sanmi_engine::jaextra::WORDS_ZH_FILE_NAME,
            sanmi_engine::jaextra::WORDS_EN_FILE_NAME,
        ] {
            let mut b =
                sanmi_engine::jaextra::ExtraBuilder::new(1, sanmi_engine::jaextra::Meta::new());
            b.add("nihao", 0, 0, 5000, "你好");
            let bytes = b.build().unwrap();
            let r = apply_update_as(&dir, name, &bytes, None, None, None).unwrap();
            assert!(matches!(r, UpdateOutcome::Installed(..)), "{name}");
            assert!(dir.join(name).is_file());
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn writes_hint_under_display() {
        let old = Model::defaults();
        let mut new = old.clone();
        new.hint = HintMode::Kana;
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        assert!(out.contains("hint = \"kana\""), "{out}");
        let loaded = Model::from_toml(&out).unwrap();
        assert_eq!(loaded.hint, HintMode::Kana);
        let mid = loaded.clone();
        new.hint = HintMode::Off;
        let out = apply(&out, &mid, &new).unwrap();
        assert!(out.contains("hint = \"off\""), "{out}");
    }

    #[test]
    fn writes_syllable_separator() {
        let old = Model::defaults();
        assert_eq!(old.syllable_separator, "'");
        let mut new = old.clone();
        new.syllable_separator = "*".into();
        let out = apply(DEFAULT_TOML, &old, &new).unwrap();
        assert!(out.contains("syllable_separator = \"*\""), "{out}");
        let loaded = Model::from_toml(&out).unwrap();
        assert_eq!(loaded.syllable_separator, "*");
        new.syllable_separator.clear();
        let out = apply(&out, &loaded, &new).unwrap();
        assert!(out.contains("syllable_separator = \"\""), "{out}");
        assert_eq!(Model::from_toml(&out).unwrap().syllable_separator, "");
    }

    #[test]
    fn dates_and_filter() {
        assert_eq!(format_date(0), "-");
        assert_eq!(format_date(86_400), "1970-01-02");
        assert_eq!(format_date(1_796_515_200), "2026-12-06");
        let e = sanmi_engine::userdict::Entry {
            lang: sanmi_engine::Language::English,
            reading: "Nagato".into(),
            word: "Nagato".into(),
            added: 0,
        };
        assert!(entry_matches(&e, ""));
        assert!(entry_matches(&e, "naga"));
        assert!(!entry_matches(&e, "x"));
    }
}
