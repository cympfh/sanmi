//! The settings file (TOML).
//!
//! Every key binding and every per-language layout lives here; nothing is
//! hard-coded in the engine. The bundled `config/default.toml` documents all
//! options. A future settings screen will read and write the same file.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::kana::KanaTable;
use crate::keys::KeySpec;
use crate::layout::{KeyMap, Language, LanguageLayout, Layouts};
use crate::punct::{JaPreset, PunctMap, PunctSettings, ZhPreset};

/// The bundled default settings.
pub const DEFAULT_TOML: &str = include_str!("../../../config/default.toml");

/// Error while loading settings.
#[derive(Debug)]
pub enum ConfigError {
    Io(PathBuf, std::io::Error),
    Toml(String),
    Table(PathBuf, String),
    Key(String),
    Remap(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(p, e) => write!(f, "{}: {e}", p.display()),
            ConfigError::Toml(e) => write!(f, "settings: {e}"),
            ConfigError::Table(p, e) => write!(f, "kana table {}: {e}", p.display()),
            ConfigError::Key(e) => write!(f, "key binding: {e}"),
            ConfigError::Remap(e) => write!(f, "remap: {e}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// The raw TOML document.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFile {
    /// What the composition shows while typing: `"raw"` (the keys as typed)
    /// or `"kana"` (the Japanese kana reading).
    #[serde(default)]
    pub display_default: DisplayMode,
    /// What to show while Shift is held: `"convert"` (default), `"raw"`,
    /// `"kana"` or `"off"`; the old `true` / `false` mean convert / off.
    /// Shift+Enter commits what is shown.
    #[serde(default)]
    pub shift_preview: Option<ShiftPreviewSetting>,
    /// Old name of `shift_preview` (still accepted).
    #[serde(default)]
    pub shift_preview_raw: Option<bool>,
    /// Parenthetical preview while typing. See [`DisplaySection`].
    #[serde(default)]
    pub display: DisplaySection,
    /// Explicit syllable boundary (`'` by default). Empty disables it.
    #[serde(default = "default_syllable_separator")]
    pub syllable_separator: String,
    /// Remembering the user's conversion choices. See [`LearningSection`].
    #[serde(default)]
    pub learning: LearningSection,
    /// The taskbar indicator. See [`TaskbarSection`].
    #[serde(default)]
    pub taskbar: TaskbarSection,
    /// Small things drawn by the IME itself. See [`UiSection`].
    #[serde(default)]
    pub ui: UiSection,
    /// Dictionaries. See [`DictSection`].
    #[serde(default)]
    pub dict: DictSection,
    /// Emoji. See [`EmojiSection`].
    #[serde(default)]
    pub emoji: EmojiSection,
    /// English typing. See [`EnglishSection`].
    #[serde(default)]
    pub english: EnglishSection,
    #[serde(default)]
    pub layout: LayoutSection,
    #[serde(default)]
    pub keys: KeysSection,
    /// Per-language punctuation. See [`PunctuationSection`].
    #[serde(default)]
    pub punctuation: PunctuationSection,
    /// Smart conversion (Space). See [`SmartConvertSection`].
    #[serde(default)]
    pub smart_convert: SmartConvertSection,
}

/// `[smart_convert]`: how Space picks the language to convert as.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmartConvertSection {
    /// Bonus for the language converted in last (the taskbar mode). Larger
    /// keeps Space in that language more stubbornly; 0 judges every word
    /// on its own.
    #[serde(default = "default_mode_bias")]
    pub mode_bias: f32,
    /// A space before an English word that follows Japanese or Chinese
    /// text sanmi just committed (the English conversion of Space / Ctrl+E).
    #[serde(default = "default_true")]
    pub space_cjk_to_en: bool,
    /// A space before the Japanese / Chinese typed right after an English
    /// word that Space ended.
    #[serde(default = "default_true")]
    pub space_en_to_cjk: bool,
}

impl Default for SmartConvertSection {
    fn default() -> Self {
        SmartConvertSection {
            mode_bias: default_mode_bias(),
            space_cjk_to_en: true,
            space_en_to_cjk: true,
        }
    }
}

fn default_mode_bias() -> f32 {
    crate::smart::DEFAULT_MODE_BIAS
}

/// What the composition shows while typing (not converting).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DisplayMode {
    /// The keys as typed (after the English layout).
    #[default]
    Raw,
    /// The Japanese kana reading.
    Kana,
}

impl DisplayMode {
    pub fn inverted(self) -> Self {
        match self {
            DisplayMode::Raw => DisplayMode::Kana,
            DisplayMode::Kana => DisplayMode::Raw,
        }
    }
}

/// What the composition shows while Shift is held (`shift_preview`), and
/// what Shift+Enter then commits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShiftPreview {
    /// The first candidate Space would give (in the current mode).
    #[default]
    Convert,
    /// The keys as typed.
    Raw,
    /// The Japanese kana reading.
    Kana,
    /// Nothing changes.
    Off,
}

impl ShiftPreview {
    pub fn as_toml(self) -> &'static str {
        match self {
            ShiftPreview::Convert => "convert",
            ShiftPreview::Raw => "raw",
            ShiftPreview::Kana => "kana",
            ShiftPreview::Off => "off",
        }
    }
}

/// `shift_preview` as written: a mode, or the old on/off flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ShiftPreviewSetting {
    /// Old: `true` is the new default (`convert`), `false` is `off`.
    Flag(bool),
    Mode(ShiftPreview),
}

impl ShiftPreviewSetting {
    pub fn mode(self) -> ShiftPreview {
        match self {
            ShiftPreviewSetting::Flag(true) => ShiftPreview::Convert,
            ShiftPreviewSetting::Flag(false) => ShiftPreview::Off,
            ShiftPreviewSetting::Mode(m) => m,
        }
    }
}

impl ConfigFile {
    /// The Shift preview in effect: `shift_preview`, else the old name
    /// `shift_preview_raw`, else `convert`.
    pub fn shift_preview_mode(&self) -> ShiftPreview {
        self.shift_preview
            .or(self.shift_preview_raw.map(ShiftPreviewSetting::Flag))
            .map(ShiftPreviewSetting::mode)
            .unwrap_or_default()
    }
}

/// Floating hints next to the composition (display only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub enum HintMode {
    /// Chinese first candidate above, Japanese first candidate below.
    #[default]
    #[serde(rename = "ja+zh")]
    JaZh,
    /// Japanese first candidate below only.
    #[serde(rename = "ja")]
    Ja,
    /// Chinese first candidate above only.
    #[serde(rename = "zh")]
    Zh,
    /// The Japanese kana reading.
    #[serde(rename = "kana")]
    Kana,
    /// No hints.
    #[serde(rename = "off")]
    Off,
}

impl HintMode {
    pub fn as_toml(self) -> &'static str {
        match self {
            HintMode::JaZh => "ja+zh",
            HintMode::Ja => "ja",
            HintMode::Zh => "zh",
            HintMode::Kana => "kana",
            HintMode::Off => "off",
        }
    }
}

/// `[display]`: how the composition is annotated while typing.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplaySection {
    /// Floating hints while unconverted text is shown.
    #[serde(default)]
    pub hint: HintMode,
}

/// `[learning]`: conversion choices are remembered and come first next time.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningSection {
    /// Remember (and use) what the user converts. The history is kept when
    /// this is turned off.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// `[dict]`: the dictionaries beyond the main one.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DictSection {
    /// Use `sanmi-dict.dict` (the word list of the `sanmi-dict` repository)
    /// when it is installed. Its words rank below every other candidate.
    #[serde(default = "default_true")]
    pub sanmi_dict: bool,
}

impl Default for DictSection {
    fn default() -> Self {
        DictSection { sanmi_dict: true }
    }
}

/// `[emoji]`: emoji conversion.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmojiSection {
    /// Offer emoji among the candidates of a Japanese conversion (the
    /// reading はーと offers ❤️ 💕 💖 ...), after the first few ordinary
    /// candidates.
    #[serde(default = "default_true")]
    pub kana: bool,
    /// `:name:` (GitHub style): typing `:` and the start of a name lists
    /// the emoji with such a name.
    #[serde(default = "default_true")]
    pub shortcode: bool,
}

impl Default for EmojiSection {
    fn default() -> Self {
        EmojiSection {
            kana: true,
            shortcode: true,
        }
    }
}

/// `[english]`: English typing.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnglishSection {
    /// From the third letter of an English word, list the words that start
    /// with it (most used first) in the candidate window.
    #[serde(default = "default_true")]
    pub completion: bool,
}

impl Default for EnglishSection {
    fn default() -> Self {
        EnglishSection { completion: true }
    }
}

/// `[taskbar]`: the input indicator in the taskbar.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskbarSection {
    /// Show the language of the last conversion (あ / 中 / A) as the mode
    /// icon of the indicator. Off: the mode icon is the plain sanmi mark.
    #[serde(default = "default_true")]
    pub mode_indicator: bool,
}

impl Default for TaskbarSection {
    fn default() -> Self {
        TaskbarSection {
            mode_indicator: true,
        }
    }
}

/// `[ui]`: what the IME itself draws.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiSection {
    /// Show a small balloon (三 / A) by the caret for 0.5 s when the IME
    /// is turned on or off.
    #[serde(default = "default_true")]
    pub toggle_indicator: bool,
    /// How long the balloon stays, in milliseconds. 0 or less: until the
    /// next key.
    #[serde(default = "default_toggle_indicator_ms")]
    pub toggle_indicator_ms: i64,
}

fn default_toggle_indicator_ms() -> i64 {
    500
}

impl Default for UiSection {
    fn default() -> Self {
        UiSection {
            toggle_indicator: true,
            toggle_indicator_ms: default_toggle_indicator_ms(),
        }
    }
}

fn default_true() -> bool {
    true
}

impl Default for LearningSection {
    fn default() -> Self {
        LearningSection { enabled: true }
    }
}

impl Default for ConfigFile {
    fn default() -> Self {
        ConfigFile {
            display_default: DisplayMode::Raw,
            shift_preview: None,
            shift_preview_raw: None,
            display: DisplaySection::default(),
            syllable_separator: default_syllable_separator(),
            taskbar: TaskbarSection::default(),
            ui: UiSection::default(),
            dict: DictSection::default(),
            emoji: EmojiSection::default(),
            english: EnglishSection::default(),
            learning: LearningSection::default(),
            layout: LayoutSection::default(),
            keys: KeysSection::default(),
            punctuation: PunctuationSection::default(),
            smart_convert: SmartConvertSection::default(),
        }
    }
}

/// `[layout.*]`: one sub-table per language.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutSection {
    #[serde(default)]
    pub japanese: LanguageSection,
    #[serde(default)]
    pub chinese: LanguageSection,
    #[serde(default)]
    pub english: LanguageSection,
}

/// `[layout.<language>]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageSection {
    /// Base key layout. Only `"qwerty"` exists for now.
    pub base: Option<String>,
    /// Japanese only: kana table. A path (relative to the settings file) or
    /// `builtin:gogyo` / `builtin:romaji`.
    pub table: Option<String>,
    /// Single-character key remaps applied on top of `base`,
    /// e.g. `q = "'"`.
    #[serde(default)]
    pub remap: BTreeMap<String, String>,
}

/// `[punctuation]`: how typed punctuation is written, per language.
/// English is always ASCII and has no section.
///
/// Ctrl+J uses `[punctuation.ja]`, Ctrl+K uses `[punctuation.zh]`,
/// Ctrl+E stays ASCII. The Japanese map also applies to the kana
/// reading. Custom keys override the chosen preset.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PunctuationSection {
    #[serde(default)]
    pub ja: LangPunctSection,
    #[serde(default)]
    pub zh: LangPunctSection,
}

/// `[punctuation.ja]` or `[punctuation.zh]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LangPunctSection {
    /// Preset name. Defaults: Japanese `"ten-maru"`, Chinese `"fullwidth"`.
    pub preset: Option<String>,
    /// Per-key overrides on top of the preset (`"," = "，"`).
    #[serde(default)]
    pub custom: BTreeMap<String, String>,
}

/// `[keys]`: action name -> list of key specs.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeysSection {
    /// Removed (Space no longer converts). Accepted and ignored so old
    /// settings files still load.
    #[serde(default)]
    pub convert_auto: Option<Vec<String>>,
    #[serde(default = "d_convert_japanese")]
    pub convert_japanese: Vec<String>,
    #[serde(default = "d_convert_chinese")]
    pub convert_chinese: Vec<String>,
    /// Smart conversion: Japanese, Chinese or English (a space), whichever
    /// the keys read best as. While converting: next candidate.
    #[serde(default = "d_smart_convert")]
    pub smart_convert: Vec<String>,
    #[serde(default = "d_commit")]
    pub commit: Vec<String>,
    #[serde(default = "d_commit_english")]
    pub commit_english: Vec<String>,
    #[serde(default = "d_convert_english")]
    pub convert_english: Vec<String>,
    /// Convert the whole input as Japanese, also while converting (where
    /// `convert_japanese` only changes the focused phrase).
    #[serde(default = "d_convert_japanese_all")]
    pub convert_japanese_all: Vec<String>,
    /// Like `convert_japanese_all`, as Chinese.
    #[serde(default = "d_convert_chinese_all")]
    pub convert_chinese_all: Vec<String>,
    /// Like `convert_japanese_all`, as English.
    #[serde(default = "d_convert_english_all")]
    pub convert_english_all: Vec<String>,
    #[serde(default = "d_backspace")]
    pub backspace: Vec<String>,
    #[serde(default = "d_cancel")]
    pub cancel: Vec<String>,
    #[serde(default = "d_next_candidate")]
    pub next_candidate: Vec<String>,
    #[serde(default = "d_prev_candidate")]
    pub prev_candidate: Vec<String>,
    #[serde(default = "d_focus_next")]
    pub focus_next: Vec<String>,
    #[serde(default = "d_focus_prev")]
    pub focus_prev: Vec<String>,
    #[serde(default = "d_extend_segment")]
    pub extend_segment: Vec<String>,
    #[serde(default = "d_shrink_segment")]
    pub shrink_segment: Vec<String>,
    #[serde(default = "d_select_candidate")]
    pub select_candidate: Vec<String>,
    #[serde(default = "d_next_page")]
    pub next_page: Vec<String>,
    #[serde(default = "d_prev_page")]
    pub prev_page: Vec<String>,
    #[serde(default = "d_convert_katakana")]
    pub convert_katakana: Vec<String>,
    #[serde(default = "d_register")]
    pub register: Vec<String>,
    /// Forget what was learned for the selected candidate (Ctrl+Delete).
    #[serde(default = "d_forget_candidate")]
    pub forget_candidate: Vec<String>,
    #[serde(default = "d_convert_halfwidth_katakana")]
    pub convert_halfwidth_katakana: Vec<String>,
    /// Convert the whole composition to the Japanese kana reading (Ctrl+U).
    /// Does not commit.
    #[serde(default = "d_convert_hiragana")]
    pub convert_hiragana: Vec<String>,
    /// Turn the IME on or off (the keyboard open/close state). While it is
    /// off every key goes to the application. `[]` means no key.
    #[serde(default = "d_toggle_ime")]
    pub toggle_ime: Vec<String>,
    /// Old name of `convert_katakana` (still accepted; used when
    /// `convert_katakana` is not set).
    #[serde(default)]
    pub commit_katakana: Option<Vec<String>>,
    /// Old name of `convert_hiragana` (still accepted; used when
    /// `convert_hiragana` is not set).
    #[serde(default)]
    pub commit_hiragana: Option<Vec<String>>,
}

fn v(s: &[&str]) -> Vec<String> {
    s.iter().map(|x| x.to_string()).collect()
}
fn d_convert_japanese() -> Vec<String> {
    v(&["Ctrl+J"])
}
fn d_convert_chinese() -> Vec<String> {
    v(&["Ctrl+K"])
}
fn d_smart_convert() -> Vec<String> {
    v(&["Space"])
}
fn d_toggle_ime() -> Vec<String> {
    v(&["Ctrl+Space"])
}
fn d_commit() -> Vec<String> {
    v(&["Enter", "Shift+Enter"])
}
fn d_convert_english() -> Vec<String> {
    v(&["Ctrl+E"])
}
fn d_convert_japanese_all() -> Vec<String> {
    v(&["Ctrl+Shift+J"])
}
fn d_convert_chinese_all() -> Vec<String> {
    v(&["Ctrl+Shift+K"])
}
fn d_convert_english_all() -> Vec<String> {
    v(&["Ctrl+Shift+E"])
}
fn d_commit_english() -> Vec<String> {
    Vec::new()
}
fn d_backspace() -> Vec<String> {
    v(&["Backspace"])
}
fn d_cancel() -> Vec<String> {
    v(&["Escape"])
}
fn d_next_candidate() -> Vec<String> {
    v(&["Down", "Tab", "Ctrl+N"])
}
fn d_prev_candidate() -> Vec<String> {
    v(&["Up", "Shift+Tab", "Ctrl+P"])
}
fn d_focus_next() -> Vec<String> {
    v(&["Right"])
}
fn d_focus_prev() -> Vec<String> {
    v(&["Left"])
}
fn d_extend_segment() -> Vec<String> {
    v(&["Shift+Right"])
}
fn d_shrink_segment() -> Vec<String> {
    v(&["Shift+Left"])
}
fn d_select_candidate() -> Vec<String> {
    v(&["1", "2", "3", "4", "5", "6", "7", "8", "9"])
}
fn d_next_page() -> Vec<String> {
    v(&["PageDown"])
}
fn d_prev_page() -> Vec<String> {
    v(&["PageUp"])
}
fn d_register() -> Vec<String> {
    v(&["Ctrl+R"])
}
fn d_forget_candidate() -> Vec<String> {
    v(&["Ctrl+Delete"])
}
fn d_convert_katakana() -> Vec<String> {
    v(&["Ctrl+I"])
}
fn d_convert_halfwidth_katakana() -> Vec<String> {
    v(&["Ctrl+O"])
}
fn d_convert_hiragana() -> Vec<String> {
    v(&["Ctrl+U"])
}

/// Bindings that were written into settings files as earlier defaults.
/// Such a value is treated as "not set" so the current default applies
/// (the settings file used to be a full copy of the defaults).
const STALE_DEFAULTS: &[(&str, &[&[&str]])] = &[
    ("convert_japanese", &[&["RAlt"]]),
    ("convert_chinese", &[&["LAlt"], &["LAlt", "Ctrl+Space"]]),
    // Shift+Enter used to commit the raw keys; it now commits what the Shift
    // preview shows (a settings file that copied the old defaults; see
    // `KeysSection::migrated` for commit_english).
    ("commit", &[&["Enter"]]),
    (
        "next_candidate",
        &[&["Down", "Right"], &["Down"], &["Down", "Tab"]],
    ),
    (
        "prev_candidate",
        &[
            &["Up", "Left", "Shift+Space"],
            &["Up", "Shift+Space"],
            &["Up", "Shift+Tab"],
        ],
    ),
];

fn is_stale(name: &str, value: &[String]) -> bool {
    STALE_DEFAULTS
        .iter()
        .filter(|(n, _)| *n == name)
        .flat_map(|(_, olds)| olds.iter())
        .any(|old| old.len() == value.len() && old.iter().zip(value).all(|(a, b)| a == b))
}

impl KeysSection {
    /// Names of every configurable action, in the order of `default.toml`.
    pub const ACTION_NAMES: [&'static str; 26] = [
        "toggle_ime",
        "smart_convert",
        "convert_japanese",
        "convert_chinese",
        "convert_english",
        "convert_japanese_all",
        "convert_chinese_all",
        "convert_english_all",
        "convert_katakana",
        "convert_halfwidth_katakana",
        "convert_hiragana",
        "commit",
        "commit_english",
        "backspace",
        "cancel",
        "next_candidate",
        "prev_candidate",
        "focus_next",
        "focus_prev",
        "extend_segment",
        "shrink_segment",
        "select_candidate",
        "next_page",
        "prev_page",
        "register",
        "forget_candidate",
    ];

    /// The bindings of the action `name` (one of [`Self::ACTION_NAMES`]).
    pub fn get(&self, name: &str) -> Option<&Vec<String>> {
        Some(match name {
            "toggle_ime" => &self.toggle_ime,
            "smart_convert" => &self.smart_convert,
            "convert_japanese" => &self.convert_japanese,
            "convert_chinese" => &self.convert_chinese,
            "convert_english" => &self.convert_english,
            "convert_japanese_all" => &self.convert_japanese_all,
            "convert_chinese_all" => &self.convert_chinese_all,
            "convert_english_all" => &self.convert_english_all,
            "convert_katakana" => &self.convert_katakana,
            "convert_halfwidth_katakana" => &self.convert_halfwidth_katakana,
            "convert_hiragana" => &self.convert_hiragana,
            "commit" => &self.commit,
            "commit_english" => &self.commit_english,
            "backspace" => &self.backspace,
            "cancel" => &self.cancel,
            "next_candidate" => &self.next_candidate,
            "prev_candidate" => &self.prev_candidate,
            "focus_next" => &self.focus_next,
            "focus_prev" => &self.focus_prev,
            "extend_segment" => &self.extend_segment,
            "shrink_segment" => &self.shrink_segment,
            "select_candidate" => &self.select_candidate,
            "next_page" => &self.next_page,
            "prev_page" => &self.prev_page,
            "register" => &self.register,
            "forget_candidate" => &self.forget_candidate,
            _ => return None,
        })
    }
}

impl KeysSection {
    /// Replaces bindings that still hold an earlier default with the
    /// current default.
    pub fn migrated(&self) -> KeysSection {
        let mut k = self.clone();
        let d = KeysSection::default();
        let fix = |name: &str, v: &mut Vec<String>, new: &Vec<String>| {
            if is_stale(name, v) {
                *v = new.clone();
            }
        };
        fix(
            "convert_japanese",
            &mut k.convert_japanese,
            &d.convert_japanese,
        );
        fix(
            "convert_chinese",
            &mut k.convert_chinese,
            &d.convert_chinese,
        );
        fix("commit", &mut k.commit, &d.commit);
        // The old default copy has both `commit = ["Enter"]` and
        // `commit_english = ["Shift+Enter"]`. `commit_english` alone is the
        // user's own choice and stays.
        if is_stale("commit", &self.commit)
            && self.commit_english.len() == 1
            && self.commit_english[0] == "Shift+Enter"
        {
            k.commit_english = d.commit_english.clone();
        }
        fix("next_candidate", &mut k.next_candidate, &d.next_candidate);
        fix("prev_candidate", &mut k.prev_candidate, &d.prev_candidate);
        // Shift+Enter belongs to the user's own binding when there is one
        // (commit_english = ["Shift+Enter", ...], or any other action).
        let taken = Self::ACTION_NAMES
            .iter()
            .filter(|n| **n != "commit")
            .filter_map(|n| k.get(n))
            .any(|v| v.iter().any(|s| s == "Shift+Enter"));
        if taken {
            k.commit.retain(|s| s != "Shift+Enter");
        }
        if let Some(old) = &self.commit_katakana {
            if k.convert_katakana == d.convert_katakana {
                k.convert_katakana = old.clone();
            }
        }
        if let Some(old) = &self.commit_hiragana {
            if k.convert_hiragana == d.convert_hiragana {
                k.convert_hiragana = old.clone();
            }
        }
        k
    }
}

impl Default for KeysSection {
    fn default() -> Self {
        KeysSection {
            convert_auto: None,
            convert_japanese: d_convert_japanese(),
            convert_chinese: d_convert_chinese(),
            smart_convert: d_smart_convert(),
            toggle_ime: d_toggle_ime(),
            commit: d_commit(),
            commit_english: d_commit_english(),
            convert_english: d_convert_english(),
            convert_japanese_all: d_convert_japanese_all(),
            convert_chinese_all: d_convert_chinese_all(),
            convert_english_all: d_convert_english_all(),
            backspace: d_backspace(),
            cancel: d_cancel(),
            next_candidate: d_next_candidate(),
            prev_candidate: d_prev_candidate(),
            focus_next: d_focus_next(),
            focus_prev: d_focus_prev(),
            extend_segment: d_extend_segment(),
            shrink_segment: d_shrink_segment(),
            select_candidate: d_select_candidate(),
            next_page: d_next_page(),
            prev_page: d_prev_page(),
            convert_katakana: d_convert_katakana(),
            register: d_register(),
            forget_candidate: d_forget_candidate(),
            convert_halfwidth_katakana: d_convert_halfwidth_katakana(),
            convert_hiragana: d_convert_hiragana(),
            commit_katakana: None,
            commit_hiragana: None,
        }
    }
}

/// What a bound key does while a composition is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Convert as whichever of Japanese / Chinese the keys read best as,
    /// or, for English, start the Ctrl+E conversion. While converting:
    /// next candidate (wraps around). With nothing typed: a space.
    SmartConvert,
    /// Convert as Japanese only. While converting: only the focused phrase
    /// (back to the conversion's own language if it was switched; next
    /// candidate if it already reads as Japanese).
    ConvertJapanese,
    /// Convert as Chinese only. While converting: only the focused phrase,
    /// like [`Action::ConvertJapanese`] (again: back, or next candidate).
    ConvertChinese,
    /// Commit the current text (the selected candidate while converting).
    Commit,
    /// Commit the raw keys as English.
    CommitEnglish,
    /// Convert the word as English: the raw letters, then spelling
    /// corrections. Does not commit. While converting: only the focused
    /// phrase, like [`Action::ConvertJapanese`].
    ConvertEnglish,
    /// Convert the whole input as Japanese, also while converting.
    ConvertJapaneseAll,
    /// Convert the whole input as Chinese, also while converting.
    ConvertChineseAll,
    /// Convert the whole input as English, also while converting.
    ConvertEnglishAll,
    /// Remove the last raw keystroke. While converting: back to the kana.
    Backspace,
    /// Discard the composition. While converting: back to the kana.
    Cancel,
    /// While converting: next candidate of the focused phrase.
    NextCandidate,
    /// While converting: previous candidate.
    PrevCandidate,
    /// While converting: focus the next phrase.
    FocusNext,
    /// While converting: focus the previous phrase.
    FocusPrev,
    /// While converting: make the focused phrase one unit longer.
    ExtendSegment,
    /// While converting: make the focused phrase one unit shorter.
    ShrinkSegment,
    /// While converting: pick candidate `n` (0-based) of the shown page.
    SelectCandidate(u8),
    /// While converting: next page of candidates.
    NextPage,
    /// While converting: previous page of candidates.
    PrevPage,
    /// Convert to full-width katakana (the word's reading, or the focused
    /// phrase while converting). Does not commit.
    ConvertKatakana,
    /// Like [`Action::ConvertKatakana`], half-width.
    ConvertHalfwidthKatakana,
    /// Convert the whole composition to the Japanese kana reading
    /// (pending `n` becomes `ん`). Does not commit.
    ConvertHiragana,
    /// Register the composition's reading in the user dictionary: the
    /// word is typed next (SKK style) and Enter registers and commits it.
    Register,
    /// While converting: forget what was learned for the selected candidate
    /// of the focused phrase (and for the whole conversion, if it was
    /// learned as one). Dictionary words stay.
    ForgetCandidate,
}

impl Action {
    /// The keys that move through the `:name` emoji list (the rest of the
    /// conversion keys do nothing there).
    pub fn moves_selection(self) -> bool {
        matches!(
            self,
            Action::NextCandidate | Action::PrevCandidate | Action::NextPage | Action::PrevPage
        )
    }

    /// Actions that only mean something while converting. Otherwise the key
    /// falls through (other bindings, then normal input).
    pub fn needs_conversion(self) -> bool {
        matches!(
            self,
            Action::NextCandidate
                | Action::PrevCandidate
                | Action::FocusNext
                | Action::FocusPrev
                | Action::ExtendSegment
                | Action::ShrinkSegment
                | Action::SelectCandidate(_)
                | Action::NextPage
                | Action::PrevPage
                | Action::ForgetCandidate
        )
    }
}

/// Resolved key bindings.
#[derive(Debug, Clone, Default)]
pub struct Bindings {
    entries: Vec<(KeySpec, Action)>,
    /// Labels of the `select_candidate` keys, in order (also the page size).
    select_labels: Vec<String>,
}

impl Bindings {
    pub fn from_section(keys: &KeysSection) -> Result<Self, ConfigError> {
        let mut entries = Vec::new();
        let groups: [(&Vec<String>, Action); 24] = [
            (&keys.smart_convert, Action::SmartConvert),
            (&keys.convert_japanese, Action::ConvertJapanese),
            (&keys.convert_chinese, Action::ConvertChinese),
            (&keys.commit, Action::Commit),
            (&keys.commit_english, Action::CommitEnglish),
            (&keys.convert_english, Action::ConvertEnglish),
            (&keys.convert_japanese_all, Action::ConvertJapaneseAll),
            (&keys.convert_chinese_all, Action::ConvertChineseAll),
            (&keys.convert_english_all, Action::ConvertEnglishAll),
            (&keys.backspace, Action::Backspace),
            (&keys.cancel, Action::Cancel),
            (&keys.next_candidate, Action::NextCandidate),
            (&keys.prev_candidate, Action::PrevCandidate),
            (&keys.focus_next, Action::FocusNext),
            (&keys.focus_prev, Action::FocusPrev),
            (&keys.extend_segment, Action::ExtendSegment),
            (&keys.shrink_segment, Action::ShrinkSegment),
            (&keys.next_page, Action::NextPage),
            (&keys.prev_page, Action::PrevPage),
            (&keys.convert_katakana, Action::ConvertKatakana),
            (&keys.register, Action::Register),
            (&keys.forget_candidate, Action::ForgetCandidate),
            (
                &keys.convert_halfwidth_katakana,
                Action::ConvertHalfwidthKatakana,
            ),
            (&keys.convert_hiragana, Action::ConvertHiragana),
        ];
        let parse = |s: &String| -> Result<KeySpec, ConfigError> {
            s.parse().map_err(|e| ConfigError::Key(format!("{e}")))
        };
        for (specs, action) in groups {
            for s in specs {
                entries.push((parse(s)?, action));
            }
        }
        if keys.select_candidate.len() > u8::MAX as usize {
            return Err(ConfigError::Key("too many select_candidate keys".into()));
        }
        let mut select_labels = Vec::new();
        for (i, s) in keys.select_candidate.iter().enumerate() {
            entries.push((parse(s)?, Action::SelectCandidate(i as u8)));
            select_labels.push(s.clone());
        }
        Ok(Bindings {
            entries,
            select_labels,
        })
    }

    /// The action bound to `ev`, if any. The first matching entry wins.
    pub fn lookup(&self, ev: &crate::keys::KeyEvent) -> Option<Action> {
        self.lookup_all(ev).next()
    }

    /// Every action bound to `ev`, in order.
    pub fn lookup_all<'a>(
        &'a self,
        ev: &'a crate::keys::KeyEvent,
    ) -> impl Iterator<Item = Action> + 'a {
        // A chord written with Shift (Ctrl+Shift+E) wins over the same
        // chord without it (Ctrl+E), which also matches with Shift held.
        let shifted = self
            .entries
            .iter()
            .filter(move |(spec, _)| spec.mods.shift && spec.matches(ev));
        let rest = self
            .entries
            .iter()
            .filter(move |(spec, _)| !spec.mods.shift && spec.matches(ev));
        shifted.chain(rest).map(|(_, a)| *a)
    }

    /// Labels shown next to candidates (the `select_candidate` keys).
    pub fn select_labels(&self) -> &[String] {
        &self.select_labels
    }

    pub fn entries(&self) -> &[(KeySpec, Action)] {
        &self.entries
    }
}

/// Loaded, ready-to-use settings.
#[derive(Debug, Clone)]
pub struct Config {
    pub layouts: Layouts,
    pub bindings: Bindings,
    /// What the composition shows while typing.
    pub display_default: DisplayMode,
    /// While Shift is held, show the other view.
    pub shift_preview: ShiftPreview,
    /// Parenthetical preview while typing raw letters.
    pub hint: HintMode,
    /// Explicit syllable boundary. `None` disables it.
    pub syllable_separator: Option<char>,
    /// Learn from conversions and use what was learned.
    pub learning: bool,
    /// Japanese and Chinese punctuation maps.
    pub punct: PunctSettings,
    /// The taskbar mode icon follows the last conversion language.
    pub mode_indicator: bool,
    /// The balloon shown by the caret when the IME is turned on or off.
    pub toggle_indicator: bool,
    /// How long that balloon stays, in milliseconds; 0 or less: until the
    /// next key (`[ui] toggle_indicator_ms`).
    pub toggle_indicator_ms: i64,
    /// Use `sanmi-dict.dict` (`[dict] sanmi_dict`).
    pub sanmi_dict: bool,
    /// `[emoji] kana`: emoji among the candidates of a Japanese conversion.
    pub emoji_kana: bool,
    /// `[emoji] shortcode`: `:name:` emoji.
    pub emoji_shortcode: bool,
    /// `[english] completion`: English word completion.
    pub en_completion: bool,
    /// `[smart_convert] mode_bias`.
    pub smart_mode_bias: f32,
    /// `[smart_convert] space_cjk_to_en`.
    pub space_cjk_to_en: bool,
    /// `[smart_convert] space_en_to_cjk`.
    pub space_en_to_cjk: bool,
    /// `[keys] toggle_ime`: the keys that turn the IME on and off. Not part
    /// of [`Bindings`]: the text service handles them before the engine.
    pub toggle_ime: Vec<KeySpec>,
    /// The first `toggle_ime` key as written in the settings (for the
    /// taskbar tooltip). `None` when no key is bound.
    pub toggle_ime_label: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config::from_toml_str(DEFAULT_TOML, Path::new(".")).expect("bundled default.toml is valid")
    }
}

fn default_syllable_separator() -> String {
    crate::kana::KanaTable::DEFAULT_SEPARATOR.to_string()
}

/// Parses `syllable_separator`: one character, or empty to disable.
pub fn parse_syllable_separator(s: &str) -> Result<Option<char>, ConfigError> {
    let mut it = s.chars();
    match (it.next(), it.next()) {
        (None, _) => Ok(None),
        (Some(c), None) => Ok(Some(c)),
        _ => Err(ConfigError::Toml(format!(
            "syllable_separator must be one character or empty, got {s:?}"
        ))),
    }
}

fn single_char(s: &str) -> Option<char> {
    let mut it = s.chars();
    match (it.next(), it.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

fn build_layout(
    lang: Language,
    sec: &LanguageSection,
    base_dir: &Path,
) -> Result<LanguageLayout, ConfigError> {
    match sec.base.as_deref() {
        None | Some("qwerty") => {}
        Some(other) => {
            return Err(ConfigError::Remap(format!(
                "[layout.{}] unknown base {other:?} (only \"qwerty\" exists)",
                lang.config_key()
            )))
        }
    }
    let mut keymap = KeyMap::qwerty();
    for (from, to) in &sec.remap {
        let (Some(f), Some(t)) = (single_char(from), single_char(to)) else {
            return Err(ConfigError::Remap(format!(
                "[layout.{}.remap] {from:?} = {to:?}: both sides must be one character",
                lang.config_key()
            )));
        };
        keymap.insert(f, t);
    }
    let table = match (lang, sec.table.as_deref()) {
        (Language::Japanese, spec) => Some(load_table(spec.unwrap_or("builtin:romaji"), base_dir)?),
        (_, None) => None,
        (_, Some(_)) => {
            return Err(ConfigError::Remap(format!(
                "[layout.{}] table is only supported for japanese",
                lang.config_key()
            )))
        }
    };
    Ok(LanguageLayout { keymap, table })
}

/// Loads a kana table from `builtin:<name>` or a path relative to `base_dir`.
pub fn load_table(spec: &str, base_dir: &Path) -> Result<KanaTable, ConfigError> {
    match spec {
        "builtin:gogyo" => return Ok(KanaTable::gogyo()),
        "builtin:romaji" => return Ok(KanaTable::romaji()),
        _ => {}
    }
    let path = base_dir.join(spec);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // A missing copy of a bundled table falls back to the bundled one,
            // so the IME still works if the file was not installed or cannot
            // be read (e.g. inside a sandboxed app).
            match path.file_name().and_then(|n| n.to_str()) {
                Some("gogyo.txt") => return Ok(KanaTable::gogyo()),
                Some("romaji.txt") => return Ok(KanaTable::romaji()),
                _ => return Err(ConfigError::Io(path.clone(), e)),
            }
        }
        Err(e) => return Err(ConfigError::Io(path.clone(), e)),
    };
    KanaTable::parse(&text).map_err(|e| ConfigError::Table(path, e.to_string()))
}

fn build_punct(sec: &PunctuationSection) -> Result<PunctSettings, crate::punct::PunctError> {
    let mut warnings = Vec::new();
    let ja_preset = match sec.ja.preset.as_deref() {
        None => JaPreset::DEFAULT,
        Some(s) => JaPreset::parse(s)?,
    };
    if sec.zh.preset.as_deref() == Some("quotes") {
        warnings.push(
            "[punctuation.zh] preset \"quotes\" is no longer used (brackets are conversion \
             candidates now); using \"fullwidth\""
                .to_string(),
        );
    }
    let zh_preset = match sec.zh.preset.as_deref() {
        None => ZhPreset::DEFAULT,
        Some(s) => ZhPreset::parse(s)?,
    };
    let ja_custom = usable_custom("ja", &sec.ja.custom, &mut warnings)?;
    let zh_custom = usable_custom("zh", &sec.zh.custom, &mut warnings)?;
    Ok(PunctSettings {
        ja: PunctMap::build("ja", ja_preset.pairs(), &ja_custom)?,
        ja_preset,
        ja_custom,
        zh: PunctMap::build("zh", zh_preset.pairs(), &zh_custom)?,
        zh_preset,
        zh_custom,
        warnings,
    })
}

/// The custom entries that are punctuation (`,` `.`, Chinese `\`). Entries
/// for brackets, quotes and other symbols (from before 0.8.0, when `[`
/// could be set to 「) are ignored with a warning. Malformed entries are
/// still an error.
fn usable_custom(
    lang: &'static str,
    custom: &std::collections::BTreeMap<String, String>,
    warnings: &mut Vec<String>,
) -> Result<std::collections::BTreeMap<String, String>, crate::punct::PunctError> {
    let mut out = std::collections::BTreeMap::new();
    for (k, v) in custom {
        if k.chars().count() != 1 {
            return Err(crate::punct::PunctError::CustomKey {
                lang,
                key: k.clone(),
            });
        }
        if v.is_empty() {
            return Err(crate::punct::PunctError::CustomValue {
                lang,
                key: k.clone(),
            });
        }
        if crate::punct::is_punctuation_key(lang, k) {
            out.insert(k.clone(), v.clone());
        } else {
            warnings.push(format!(
                "[punctuation.{lang}.custom] {k:?} is ignored: only punctuation (, .) can be \
                 set; brackets, quotes and symbols are conversion candidates"
            ));
        }
    }
    Ok(out)
}

impl Config {
    /// Parses settings; relative table paths are resolved against `base_dir`.
    pub fn from_toml_str(s: &str, base_dir: &Path) -> Result<Self, ConfigError> {
        let file: ConfigFile = toml::from_str(s).map_err(|e| ConfigError::Toml(e.to_string()))?;
        Self::from_file(&file, base_dir)
    }

    pub fn from_file(file: &ConfigFile, base_dir: &Path) -> Result<Self, ConfigError> {
        let layouts = Layouts {
            japanese: build_layout(Language::Japanese, &file.layout.japanese, base_dir)?,
            chinese: build_layout(Language::Chinese, &file.layout.chinese, base_dir)?,
            english: build_layout(Language::English, &file.layout.english, base_dir)?,
        };
        let bindings = Bindings::from_section(&file.keys.migrated())?;
        let toggle_ime = file
            .keys
            .toggle_ime
            .iter()
            .map(|s| {
                s.parse::<KeySpec>()
                    .map_err(|e| ConfigError::Key(format!("{e}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let punct = build_punct(&file.punctuation).map_err(|e| ConfigError::Toml(e.to_string()))?;
        let mut layouts = layouts;
        if let Some(table) = layouts.japanese.table.as_mut() {
            punct.ja.overlay_table(table);
        }
        Ok(Config {
            layouts,
            bindings,
            display_default: file.display_default,
            shift_preview: file.shift_preview_mode(),
            hint: file.display.hint,
            syllable_separator: parse_syllable_separator(&file.syllable_separator)?,
            learning: file.learning.enabled,
            punct,
            mode_indicator: file.taskbar.mode_indicator,
            toggle_indicator: file.ui.toggle_indicator,
            toggle_indicator_ms: file.ui.toggle_indicator_ms,
            sanmi_dict: file.dict.sanmi_dict,
            emoji_kana: file.emoji.kana,
            emoji_shortcode: file.emoji.shortcode,
            en_completion: file.english.completion,
            smart_mode_bias: if file.smart_convert.mode_bias.is_finite() {
                file.smart_convert.mode_bias
            } else {
                crate::smart::DEFAULT_MODE_BIAS
            },
            space_cjk_to_en: file.smart_convert.space_cjk_to_en,
            space_en_to_cjk: file.smart_convert.space_en_to_cjk,
            toggle_ime,
            toggle_ime_label: file.keys.toggle_ime.first().cloned(),
        })
    }

    /// Loads settings from a file.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text =
            std::fs::read_to_string(path).map_err(|e| ConfigError::Io(path.to_path_buf(), e))?;
        let dir = path.parent().unwrap_or(Path::new("."));
        Self::from_toml_str(&text, dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{Key, KeyEvent, Modifiers};

    #[test]
    fn toggle_ime_defaults_to_ctrl_space_and_is_configurable() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let c = Config::default();
        assert!(c
            .toggle_ime
            .iter()
            .any(|k| k.matches(&KeyEvent::new(Key::Space, ctrl))));
        // Plain Space and Shift+Space are not the toggle.
        assert!(!c
            .toggle_ime
            .iter()
            .any(|k| k.matches(&KeyEvent::plain(Key::Space))));
        assert!(!c
            .toggle_ime
            .iter()
            .any(|k| k.matches(&KeyEvent::new(Key::Space, Modifiers::shift()))));
        // It is not a conversion binding: the engine never sees it as one.
        assert_eq!(c.bindings.lookup(&KeyEvent::new(Key::Space, ctrl)), None);
        assert_eq!(c.toggle_ime_label.as_deref(), Some("Ctrl+Space"));

        let c = Config::from_toml_str(
            "[keys]\ntoggle_ime = [\"F13\", \"Ctrl+`\"]\n",
            Path::new("."),
        )
        .unwrap();
        assert_eq!(c.toggle_ime.len(), 2);
        assert!(c.toggle_ime[0].matches(&KeyEvent::plain(Key::F(13))));
        // Empty list: no toggle key at all.
        let c = Config::from_toml_str("[keys]\ntoggle_ime = []\n", Path::new(".")).unwrap();
        assert!(c.toggle_ime.is_empty());
        assert_eq!(c.toggle_ime_label, None);
        // A bad spec is an error.
        assert!(
            Config::from_toml_str("[keys]\ntoggle_ime = [\"Ctrl+Nope\"]\n", Path::new("."))
                .is_err()
        );
    }

    #[test]
    fn english_completion_defaults_on() {
        assert!(Config::default().en_completion);
        let c = Config::from_toml_str("[english]\ncompletion = false\n", Path::new(".")).unwrap();
        assert!(!c.en_completion);
        assert!(Config::from_toml_str("[english]\nnope = 1\n", Path::new(".")).is_err());
    }

    #[test]
    fn emoji_section_defaults_on_and_can_be_turned_off() {
        let c = Config::default();
        assert!(c.emoji_kana && c.emoji_shortcode);
        let c = Config::from_toml_str("[emoji]\nkana = false\n", Path::new(".")).unwrap();
        assert!(!c.emoji_kana && c.emoji_shortcode);
        let c = Config::from_toml_str("[emoji]\nshortcode = false\n", Path::new(".")).unwrap();
        assert!(c.emoji_kana && !c.emoji_shortcode);
        // Unknown names in the section are caught like everywhere else.
        assert!(Config::from_toml_str("[emoji]\nskin_tone = true\n", Path::new(".")).is_err());
    }

    #[test]
    fn only_the_list_keys_move_through_the_emoji_list() {
        for a in [
            Action::NextCandidate,
            Action::PrevCandidate,
            Action::NextPage,
            Action::PrevPage,
        ] {
            assert!(a.moves_selection() && a.needs_conversion(), "{a:?}");
        }
        assert!(!Action::SelectCandidate(0).moves_selection());
        assert!(!Action::ExtendSegment.moves_selection());
        assert!(!Action::Commit.moves_selection());
    }

    #[test]
    fn default_config_loads() {
        let c = Config::default();
        assert_eq!(c.shift_preview, ShiftPreview::Convert);
        assert_eq!(c.display_default, DisplayMode::Raw);
        assert_eq!(c.hint, HintMode::JaZh);
        assert_eq!(c.syllable_separator, Some('\''));
        // Space is smart conversion; Shift+Space stays unbound (a space).
        assert_eq!(
            c.bindings.lookup(&KeyEvent::plain(Key::Space)),
            Some(Action::SmartConvert)
        );
        assert_eq!(
            c.bindings
                .lookup(&KeyEvent::new(Key::Space, Modifiers::shift())),
            None
        );
        // No Alt defaults.
        assert_eq!(c.bindings.lookup(&KeyEvent::plain(Key::RAlt)), None);
        assert_eq!(c.bindings.lookup(&KeyEvent::plain(Key::LAlt)), None);
        let mut ctrl = Modifiers::NONE;
        ctrl.ctrl = true;
        assert_eq!(
            c.bindings.lookup(&KeyEvent::new(Key::Char('j'), ctrl)),
            Some(Action::ConvertJapanese)
        );
        assert_eq!(
            c.bindings.lookup(&KeyEvent::new(Key::Char('k'), ctrl)),
            Some(Action::ConvertChinese)
        );
        assert!(c.layouts.japanese.table.is_some());
        assert!(c.layouts.chinese.keymap.is_identity());
        assert_eq!(
            c.bindings
                .lookup(&KeyEvent::new(Key::Enter, Modifiers::shift())),
            Some(Action::Commit)
        );
        assert_eq!(
            c.bindings.lookup(&KeyEvent::plain(Key::Enter)),
            Some(Action::Commit)
        );
    }

    #[test]
    fn empty_config_uses_defaults() {
        let c = Config::from_toml_str("", Path::new(".")).unwrap();
        assert_eq!(
            c.bindings.lookup(&KeyEvent::plain(Key::Tab)),
            Some(Action::NextCandidate)
        );
        // Japanese defaults to standard romaji.
        let t = c.layouts.japanese.table.unwrap();
        assert_eq!(t.convert("ha").to_string(), "は");
        assert_eq!(t.convert("ka").to_string(), "か");
    }

    #[test]
    fn smart_convert_mode_bias_is_configurable() {
        assert_eq!(
            Config::default().smart_mode_bias,
            crate::smart::DEFAULT_MODE_BIAS
        );
        let c =
            Config::from_toml_str("[smart_convert]\nmode_bias = 0.5\n", Path::new(".")).unwrap();
        assert_eq!(c.smart_mode_bias, 0.5);
        assert!(Config::from_toml_str("[smart_convert]\nnope = 1\n", Path::new(".")).is_err());
    }

    #[test]
    fn the_cjk_english_spaces_are_on_by_default_and_configurable() {
        let c = Config::default();
        assert!(c.space_cjk_to_en && c.space_en_to_cjk);
        // Old files without the keys: on.
        let c =
            Config::from_toml_str("[smart_convert]\nmode_bias = 1.0\n", Path::new(".")).unwrap();
        assert!(c.space_cjk_to_en && c.space_en_to_cjk);
        let c = Config::from_toml_str("[smart_convert]\nspace_cjk_to_en = false\n", Path::new("."))
            .unwrap();
        assert!(!c.space_cjk_to_en && c.space_en_to_cjk);
        let c = Config::from_toml_str("[smart_convert]\nspace_en_to_cjk = false\n", Path::new("."))
            .unwrap();
        assert!(c.space_cjk_to_en && !c.space_en_to_cjk);
    }

    #[test]
    fn bindings_are_configurable() {
        let c = Config::from_toml_str(
            "[keys]\ncommit = [\"Ctrl+m\"]\nconvert_auto = [\"Space\"]\n",
            Path::new("."),
        )
        .unwrap();
        // The removed convert_auto is ignored; Space is smart conversion.
        assert_eq!(
            c.bindings.lookup(&KeyEvent::plain(Key::Space)),
            Some(Action::SmartConvert)
        );
        assert_eq!(c.bindings.lookup(&KeyEvent::plain(Key::Enter)), None);
        let mut ctrl = Modifiers::NONE;
        ctrl.ctrl = true;
        assert_eq!(
            c.bindings.lookup(&KeyEvent::new(Key::Char('m'), ctrl)),
            Some(Action::Commit)
        );
        // smart_convert = [] makes Space a plain space again.
        let c = Config::from_toml_str("[keys]\nsmart_convert = []\n", Path::new(".")).unwrap();
        assert_eq!(c.bindings.lookup(&KeyEvent::plain(Key::Space)), None);
    }

    #[test]
    fn standard_romaji_selectable() {
        let c = Config::from_toml_str(
            "[layout.japanese]\ntable = \"builtin:romaji\"\n",
            Path::new("."),
        )
        .unwrap();
        let t = c.layouts.japanese.table.unwrap();
        assert_eq!(t.convert("ka").to_string(), "か");
    }

    #[test]
    fn table_from_file() {
        let dir = std::env::temp_dir().join(format!("sanmi-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mine.txt"), "q\tく\n").unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "[layout.japanese]\ntable = \"mine.txt\"\n",
        )
        .unwrap();
        let c = Config::load(&dir.join("config.toml")).unwrap();
        let t = c.layouts.japanese.table.unwrap();
        assert_eq!(t.convert("q").to_string(), "く");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn per_language_remap() {
        let c = Config::from_toml_str(
            "[layout.chinese.remap]\nq = \"'\"\n[layout.english.remap]\na = \"b\"\n",
            Path::new("."),
        )
        .unwrap();
        assert_eq!(c.layouts.chinese.keymap.get('q'), '\'');
        assert_eq!(c.layouts.english.keymap.get('a'), 'b');
        assert!(c.layouts.japanese.keymap.is_identity());
    }

    #[test]
    fn old_default_settings_files_get_new_defaults() {
        // The M1 settings file, as installed (a copy of the defaults then).
        let old = "[keys]\nconvert_auto = [\"Space\"]\nconvert_japanese = [\"RAlt\"]\n\
                   convert_chinese = [\"LAlt\"]\ncommit = [\"Enter\"]\n\
                   commit_english = [\"Shift+Enter\"]\nbackspace = [\"Backspace\"]\n\
                   cancel = [\"Escape\"]\n";
        let c = Config::from_toml_str(old, Path::new(".")).unwrap();
        let mut ctrl = Modifiers::NONE;
        ctrl.ctrl = true;
        assert_eq!(c.bindings.lookup(&KeyEvent::plain(Key::RAlt)), None);
        assert_eq!(c.bindings.lookup(&KeyEvent::plain(Key::LAlt)), None);
        assert_eq!(
            c.bindings.lookup(&KeyEvent::plain(Key::Space)),
            Some(Action::SmartConvert)
        );
        assert_eq!(
            c.bindings.lookup(&KeyEvent::new(Key::Char('j'), ctrl)),
            Some(Action::ConvertJapanese)
        );
        // A binding the user really changed stays.
        let c =
            Config::from_toml_str("[keys]\nconvert_japanese = [\"F2\"]\n", Path::new(".")).unwrap();
        assert_eq!(
            c.bindings.lookup(&KeyEvent::plain(Key::F(2))),
            Some(Action::ConvertJapanese)
        );
        assert_eq!(
            c.bindings.lookup(&KeyEvent::new(Key::Char('j'), ctrl)),
            None
        );
    }

    #[test]
    fn whole_input_keys_need_shift() {
        let c = Config::default();
        let mut ctrl = Modifiers::NONE;
        ctrl.ctrl = true;
        let mut ctrl_shift = ctrl;
        ctrl_shift.shift = true;
        for (ch, one, all) in [
            ('j', Action::ConvertJapanese, Action::ConvertJapaneseAll),
            ('k', Action::ConvertChinese, Action::ConvertChineseAll),
            ('e', Action::ConvertEnglish, Action::ConvertEnglishAll),
        ] {
            for c2 in [ch, ch.to_ascii_uppercase()] {
                assert_eq!(
                    c.bindings.lookup(&KeyEvent::new(Key::Char(c2), ctrl)),
                    Some(one)
                );
                assert_eq!(
                    c.bindings.lookup(&KeyEvent::new(Key::Char(c2), ctrl_shift)),
                    Some(all)
                );
            }
        }
    }

    #[test]
    fn action_names_cover_defaults() {
        let d = KeysSection::default();
        for name in KeysSection::ACTION_NAMES {
            assert!(d.get(name).is_some(), "{name}");
        }
        assert!(d.get("bogus").is_none());
        assert_eq!(
            d.get("forget_candidate").unwrap(),
            &vec!["Ctrl+Delete".to_string()]
        );
        assert_eq!(
            d.get("convert_japanese").unwrap(),
            &vec!["Ctrl+J".to_string()]
        );
        // Every [keys] entry of default.toml is a known action.
        let doc: toml::Table = toml::from_str(DEFAULT_TOML).unwrap();
        for k in doc["keys"].as_table().unwrap().keys() {
            assert!(KeysSection::ACTION_NAMES.contains(&k.as_str()), "{k}");
        }
    }

    #[test]
    fn shift_preview_values_and_old_flags() {
        let mode = |t: &str| {
            Config::from_toml_str(t, Path::new("."))
                .unwrap()
                .shift_preview
        };
        assert_eq!(mode(""), ShiftPreview::Convert);
        for (v, m) in [
            ("convert", ShiftPreview::Convert),
            ("raw", ShiftPreview::Raw),
            ("kana", ShiftPreview::Kana),
            ("off", ShiftPreview::Off),
        ] {
            assert_eq!(mode(&format!("shift_preview = \"{v}\"\n")), m);
            assert_eq!(m.as_toml(), v);
        }
        // The old on/off flag, and its old name.
        assert_eq!(mode("shift_preview = true\n"), ShiftPreview::Convert);
        assert_eq!(mode("shift_preview = false\n"), ShiftPreview::Off);
        assert_eq!(mode("shift_preview_raw = true\n"), ShiftPreview::Convert);
        assert_eq!(mode("shift_preview_raw = false\n"), ShiftPreview::Off);
        // The new name wins over the old one.
        assert_eq!(
            mode("shift_preview = \"kana\"\nshift_preview_raw = false\n"),
            ShiftPreview::Kana
        );
        assert!(Config::from_toml_str("shift_preview = \"x\"\n", Path::new(".")).is_err());
    }

    #[test]
    fn shift_enter_commits_what_is_shown_by_default() {
        let c = Config::default();
        let ev = KeyEvent::new(Key::Enter, Modifiers::shift());
        assert_eq!(c.bindings.lookup(&ev), Some(Action::Commit));
        assert_eq!(
            c.bindings.lookup(&KeyEvent::plain(Key::Enter)),
            Some(Action::Commit)
        );
        assert!(c
            .bindings
            .entries()
            .iter()
            .all(|(_, a)| *a != Action::CommitEnglish));
    }

    #[test]
    fn commit_english_stays_bindable() {
        // On its own key.
        let c = Config::from_toml_str(
            "[keys]\ncommit_english = [\"Ctrl+Enter\"]\n",
            Path::new("."),
        )
        .unwrap();
        let mut m = Modifiers::NONE;
        m.ctrl = true;
        assert_eq!(
            c.bindings.lookup(&KeyEvent::new(Key::Enter, m)),
            Some(Action::CommitEnglish)
        );
        assert_eq!(
            c.bindings
                .lookup(&KeyEvent::new(Key::Enter, Modifiers::shift())),
            Some(Action::Commit)
        );
        // On Shift+Enter itself (with or without Shift+Enter left in commit):
        // the user's binding wins.
        for keys in [
            "commit_english = [\"Shift+Enter\", \"Ctrl+Enter\"]\n",
            "commit_english = [\"Shift+Enter\", \"Ctrl+Enter\"]\ncommit = [\"Enter\", \"Shift+Enter\"]\n",
        ] {
            let c = Config::from_toml_str(&format!("[keys]\n{keys}"), Path::new(".")).unwrap();
            assert_eq!(
                c.bindings.lookup(&KeyEvent::new(Key::Enter, Modifiers::shift())),
                Some(Action::CommitEnglish),
                "{keys}"
            );
            assert_eq!(
                c.bindings.lookup(&KeyEvent::plain(Key::Enter)),
                Some(Action::Commit)
            );
        }
        // Another action on Shift+Enter keeps it too.
        let c = Config::from_toml_str("[keys]\nregister = [\"Shift+Enter\"]\n", Path::new("."))
            .unwrap();
        assert_eq!(
            c.bindings
                .lookup(&KeyEvent::new(Key::Enter, Modifiers::shift())),
            Some(Action::Register)
        );
    }

    #[test]
    fn a_settings_file_with_the_old_defaults_gets_the_new_ones() {
        // Copy of the earlier defaults: Enter commits, Shift+Enter commits
        // the raw keys.
        let c = Config::from_toml_str(
            "[keys]\ncommit = [\"Enter\"]\ncommit_english = [\"Shift+Enter\"]\n",
            Path::new("."),
        )
        .unwrap();
        assert_eq!(
            c.bindings
                .lookup(&KeyEvent::new(Key::Enter, Modifiers::shift())),
            Some(Action::Commit)
        );
    }

    #[test]
    fn display_options() {
        let c = Config::from_toml_str("shift_preview_raw = false\n", Path::new(".")).unwrap();
        assert_eq!(c.shift_preview, ShiftPreview::Off);
        let c = Config::from_toml_str(
            "display_default = \"kana\"\nshift_preview = false\n",
            Path::new("."),
        )
        .unwrap();
        assert_eq!(c.shift_preview, ShiftPreview::Off);
        assert_eq!(c.display_default, DisplayMode::Kana);
        assert!(Config::from_toml_str("display_default = \"x\"\n", Path::new(".")).is_err());
    }

    #[test]
    fn errors() {
        assert!(Config::from_toml_str("[keys]\ncommit = [\"Nope\"]", Path::new(".")).is_err());
        assert!(
            Config::from_toml_str("[layout.english]\nbase = \"dvorak\"", Path::new(".")).is_err()
        );
        assert!(Config::from_toml_str("[layout.english]\ntable = \"x\"", Path::new(".")).is_err());
        assert!(
            Config::from_toml_str("[layout.english.remap]\nab = \"c\"", Path::new(".")).is_err()
        );
        assert!(Config::from_toml_str("[bogus]\n", Path::new(".")).is_err());
        assert!(Config::from_toml_str(
            "[layout.japanese]\ntable = \"missing.txt\"",
            Path::new(".")
        )
        .is_err());
    }

    #[test]
    fn syllable_separator_parses() {
        let c = Config::from_toml_str("", Path::new(".")).unwrap();
        assert_eq!(c.syllable_separator, Some('\''));
        let c = Config::from_toml_str("syllable_separator = \"\"\n", Path::new(".")).unwrap();
        assert_eq!(c.syllable_separator, None);
        let c = Config::from_toml_str("syllable_separator = \"*\"\n", Path::new(".")).unwrap();
        assert_eq!(c.syllable_separator, Some('*'));
        assert!(Config::from_toml_str("syllable_separator = \"ab\"\n", Path::new(".")).is_err());
    }

    #[test]
    fn sanmi_dict_defaults_on_and_can_be_turned_off() {
        assert!(Config::default().sanmi_dict);
        let c = Config::from_toml_str("[dict]\nsanmi_dict = false\n", Path::new(".")).unwrap();
        assert!(!c.sanmi_dict);
    }

    #[test]
    fn ui_toggle_indicator_defaults_on_and_can_be_turned_off() {
        assert!(Config::default().toggle_indicator);
        // A file from before the key (or the section) existed: on.
        for text in ["", "[ui]\n", "[taskbar]\nmode_indicator = false\n"] {
            let c = Config::from_toml_str(text, Path::new(".")).unwrap();
            assert!(c.toggle_indicator, "{text:?}");
        }
        let c = Config::from_toml_str("[ui]\ntoggle_indicator = false\n", Path::new(".")).unwrap();
        assert!(!c.toggle_indicator);
        let c = Config::from_toml_str("[ui]\ntoggle_indicator = true\n", Path::new(".")).unwrap();
        assert!(c.toggle_indicator);
        // Only a boolean is accepted.
        assert!(Config::from_toml_str("[ui]\ntoggle_indicator = 3\n", Path::new(".")).is_err());
        // The bundled file says on.
        assert!(
            Config::from_toml_str(DEFAULT_TOML, Path::new("."))
                .unwrap()
                .toggle_indicator
        );
    }

    #[test]
    fn an_explicit_gogyo_table_is_gogyo_even_though_the_default_is_romaji() {
        let dir = std::env::temp_dir();
        let gogyo =
            Config::from_toml_str("[layout.japanese]\ntable = \"gogyo.txt\"\n", &dir).unwrap();
        let t = gogyo.layouts.japanese.table.unwrap();
        // gogyo: `ha` is か; standard romaji: `ha` is は.
        assert_eq!(t.convert("ha").to_string(), "か");
        let none = Config::from_toml_str("", &dir).unwrap();
        assert_eq!(
            none.layouts
                .japanese
                .table
                .unwrap()
                .convert("ha")
                .to_string(),
            "は"
        );
    }

    #[test]
    fn ui_toggle_indicator_ms_defaults_to_500_and_is_read_as_written() {
        assert_eq!(Config::default().toggle_indicator_ms, 500);
        for text in [
            "",
            "[ui]\n",
            "[ui]\ntoggle_indicator = false\n",
            "[ui]\ntoggle_indicator = true\n",
            DEFAULT_TOML,
        ] {
            let c = Config::from_toml_str(text, Path::new(".")).unwrap();
            assert_eq!(c.toggle_indicator_ms, 500, "{text:?}");
        }
        for (v, want) in [("1200", 1200), ("1", 1), ("0", 0), ("-1", -1), ("-50", -50)] {
            let c = Config::from_toml_str(
                &format!("[ui]\ntoggle_indicator_ms = {v}\n"),
                Path::new("."),
            )
            .unwrap();
            assert_eq!(c.toggle_indicator_ms, want);
        }
        // The two settings are independent.
        let c = Config::from_toml_str(
            "[ui]\ntoggle_indicator = false\ntoggle_indicator_ms = 300\n",
            Path::new("."),
        )
        .unwrap();
        assert!(!c.toggle_indicator);
        assert_eq!(c.toggle_indicator_ms, 300);
        // Only an integer is accepted.
        for bad in ["true", "1.5", "\"500\""] {
            assert!(
                Config::from_toml_str(
                    &format!("[ui]\ntoggle_indicator_ms = {bad}\n"),
                    Path::new(".")
                )
                .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn taskbar_mode_indicator_defaults_on_and_can_be_turned_off() {
        assert!(Config::default().mode_indicator);
        let c = Config::from_toml_str("", Path::new(".")).unwrap();
        assert!(c.mode_indicator);
        let c =
            Config::from_toml_str("[taskbar]\nmode_indicator = false\n", Path::new(".")).unwrap();
        assert!(!c.mode_indicator);
    }

    #[test]
    fn hint_modes_parse() {
        assert_eq!(Config::default().hint, HintMode::JaZh);
        assert_eq!(
            Config::from_toml_str("", Path::new(".")).unwrap().hint,
            HintMode::JaZh
        );
        for (toml, mode) in [
            ("[display]\nhint = \"ja+zh\"\n", HintMode::JaZh),
            ("[display]\nhint = \"kana\"\n", HintMode::Kana),
            ("[display]\nhint = \"ja\"\n", HintMode::Ja),
            ("[display]\nhint = \"zh\"\n", HintMode::Zh),
            ("[display]\nhint = \"off\"\n", HintMode::Off),
        ] {
            assert_eq!(
                Config::from_toml_str(toml, Path::new(".")).unwrap().hint,
                mode
            );
        }
        assert!(Config::from_toml_str("[display]\nhint = \"raw\"\n", Path::new(".")).is_err());
        assert!(Config::from_toml_str("[display]\nunknown = true\n", Path::new(".")).is_err());
    }

    #[test]
    fn old_bracket_and_symbol_custom_entries_are_ignored() {
        // The settings of a user who set `[` to 「 before 0.8.0.
        let c = Config::from_toml_str(
            "[punctuation.ja]\npreset = \"halfwidth\"\n\
             [punctuation.ja.custom]\n\"[\" = \"「\"\n\"]\" = \"」\"\n",
            Path::new("."),
        )
        .unwrap();
        assert_eq!(c.punct.ja_preset, JaPreset::Halfwidth);
        assert!(c.punct.ja_custom.is_empty());
        assert_eq!(c.punct.warnings.len(), 2, "{:?}", c.punct.warnings);
        assert!(c.punct.warnings[0].contains("ignored"));
        assert_eq!(c.punct.ja.map_char('['), "[");
        assert_eq!(c.punct.ja.map_char(']'), "]");
        // The preset still gives , . for 、。.
        let table = c.layouts.japanese.table.unwrap();
        assert_eq!(table.convert("ka,.").to_string(), "か,.");
        assert_eq!(table.convert("[ka]").to_string(), "[か]");

        // Other keys too; punctuation keys stay.
        let c = Config::from_toml_str(
            "[punctuation.ja.custom]\n\"(\" = \"（\"\n\"/\" = \"・\"\n\",\" = \"，\"\n\
             [punctuation.zh.custom]\n\"[\" = \"“\"\n\"\\\\\" = \"＼\"\n",
            Path::new("."),
        )
        .unwrap();
        assert_eq!(c.punct.warnings.len(), 3, "{:?}", c.punct.warnings);
        assert_eq!(c.punct.ja.map_char(','), "，");
        assert_eq!(c.punct.ja.map_char('('), "(");
        assert_eq!(c.punct.zh.map_char('\\'), "＼");
        assert_eq!(c.punct.zh.map_char('['), "[");
        // A malformed key is still an error.
        assert!(Config::from_toml_str(
            "[punctuation.ja.custom]\n\"[]\" = \"「」\"\n",
            Path::new(".")
        )
        .is_err());
    }

    #[test]
    fn punctuation_defaults_and_overrides() {
        let c = Config::from_toml_str("", Path::new(".")).unwrap();
        assert_eq!(c.punct.ja_preset, JaPreset::TenMaru);
        assert_eq!(c.punct.zh_preset, ZhPreset::Fullwidth);
        assert!(c.punct.is_default());
        let table = c.layouts.japanese.table.unwrap();
        assert_eq!(table.convert("ka,.").to_string(), "か、。");
        assert_eq!(table.convert("[ka]").to_string(), "[か]");

        let c = Config::from_toml_str(
            "[punctuation.ja]\npreset = \"halfwidth\"\n[punctuation.zh]\npreset = \"quotes\"\n",
            Path::new("."),
        )
        .unwrap();
        assert_eq!(c.punct.ja_preset, JaPreset::Halfwidth);
        // The removed "quotes" preset reads as "fullwidth", with a warning.
        assert_eq!(c.punct.zh_preset, ZhPreset::Fullwidth);
        assert_eq!(c.punct.warnings.len(), 1, "{:?}", c.punct.warnings);
        let table = c.layouts.japanese.table.unwrap();
        assert_eq!(table.convert("ka,.").to_string(), "か,.");
        assert_eq!(c.punct.zh.map_char('['), "[");

        let c = Config::from_toml_str(
            "[punctuation.ja]\npreset = \"ten-maru\"\n[punctuation.ja.custom]\n\",\" = \"，\"\n",
            Path::new("."),
        )
        .unwrap();
        assert_eq!(c.punct.ja.map_char(','), "，");
        assert_eq!(c.punct.ja.map_char('.'), "。");
        assert_eq!(
            c.layouts
                .japanese
                .table
                .unwrap()
                .convert("ka,.")
                .to_string(),
            "か，。"
        );

        assert!(
            Config::from_toml_str("[punctuation.ja]\npreset = \"nope\"\n", Path::new(".")).is_err()
        );
        assert!(Config::from_toml_str(
            "[punctuation.ja.custom]\n\"ab\" = \"、\"\n",
            Path::new(".")
        )
        .is_err());
        assert!(Config::from_toml_str("[punctuation.foo]\n", Path::new(".")).is_err());
    }
}
