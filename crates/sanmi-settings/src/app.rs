//! The settings window (eframe / egui).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::kbd_ui::KeyboardEditor;
use eframe::egui::{self, Color32, RichText};
use sanmi_engine::{DisplayMode, HintMode, JaPreset, ShiftPreview, ZhPreset};
use sanmi_settings::selfupdate::{self, Check, Latest};
use sanmi_settings::{
    action_label, default_bindings, spec_from_capture, table_kind, Model, Mods, TableKind, ACTIONS,
    LANGS, TABLE_GOGYO, TABLE_ROMAJI,
};

/// Readable on the light background.
const WARN: Color32 = Color32::from_rgb(170, 30, 20);
const OK: Color32 = Color32::from_rgb(20, 110, 40);
const ACCENT: Color32 = Color32::from_rgb(0, 95, 135);
const VERSION: &str = env!("SANMI_VERSION");

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Keys,
    Layout,
    Remap,
    Display,
    Punctuation,
    Dictionary,
    Extra,
    About,
}

/// The 辞書を更新 download, run on a worker thread.
#[derive(Clone, Default)]
enum UpdateJob {
    #[default]
    Idle,
    Running,
    /// Message, error?
    Done(String, bool),
}

/// 最新版の確認とアップデート, run on worker threads.
#[derive(Clone, Default)]
enum SelfUpdate {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Newer(Latest),
    /// A step of the update (shown as is).
    Updating(&'static str),
    Installed,
    /// Short reason.
    Failed(String),
}

/// A key being recorded for `action` (replacing binding `index`, or a new one).
struct Recording {
    action: String,
    index: Option<usize>,
    manual: String,
    manual_focused: bool,
    error: Option<String>,
}

struct App {
    path: PathBuf,
    /// The settings as in the file (when loaded or last saved).
    original: Model,
    model: Model,
    load_error: Option<String>,
    section: Section,
    lang: usize,
    recording: Option<Recording>,
    kbd: KeyboardEditor,
    /// 0 = Japanese, 1 = Chinese (the punctuation page).
    punct_lang: usize,
    punct_key: String,
    punct_value: String,
    status: Option<(String, bool)>,
    confirm_close: bool,
    allow_close: bool,
    /// Learned entries in the history file (None: unknown).
    history_count: Option<usize>,
    confirm_clear: bool,
    /// The user dictionary as last read (None: not read yet).
    dict: Option<sanmi_engine::userdict::Entries>,
    dict_filter: String,
    add_lang: sanmi_engine::Language,
    add_reading: String,
    add_word: String,
    /// The supplementary dictionary files (None: not read yet).
    extra: Option<sanmi_settings::ExtraStatus>,
    /// The same for `sanmi-dict.dict`.
    words: Option<sanmi_settings::ExtraStatus>,
    /// sanmi-dict's Chinese and English parts (`sanmi-dict-zh.dict`, `-en`).
    words_more: Option<[sanmi_settings::ExtraStatus; 2]>,
    update: Arc<Mutex<UpdateJob>>,
    self_update: Arc<Mutex<SelfUpdate>>,
}

fn usage() -> ! {
    eprintln!("usage: sanmi-settings [-c PATH]\n  -c, --config PATH   settings file (default: %APPDATA%\\sanmi\\config.toml)");
    std::process::exit(2);
}

pub fn main() {
    let mut path = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-c" | "--config" => path = Some(PathBuf::from(args.next().unwrap_or_else(|| usage()))),
            _ => usage(),
        }
    }
    let path = path
        .or_else(sanmi_settings::default_config_path)
        .unwrap_or_else(|| PathBuf::from("config.toml"));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("sanmi 設定  v{VERSION}"))
            .with_inner_size([820.0, 680.0])
            .with_min_inner_size([560.0, 400.0])
            .with_icon(Arc::new(icon())),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "sanmi 設定",
        options,
        Box::new(move |cc| {
            setup(&cc.egui_ctx);
            Ok(Box::new(App::new(path)))
        }),
    );
}

/// The official icon (32px, raw RGBA next to the SVG sources).
fn icon() -> egui::IconData {
    const RGBA: &[u8] = include_bytes!("../../../assets/icon/sanmi-32.rgba");
    egui::IconData {
        rgba: RGBA.to_vec(),
        width: 32,
        height: 32,
    }
}

/// Light theme, larger text, and Windows CJK fonts (Japanese first, then
/// Simplified Chinese).
fn setup(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Light);
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"))
        .join("Fonts");
    let mut added = Vec::new();
    for (name, files) in [
        (
            "ja",
            &["YuGothM.ttc", "YuGothR.ttc", "meiryo.ttc", "msgothic.ttc"][..],
        ),
        ("zh", &["msyh.ttc", "msyh.ttf", "simsun.ttc"][..]),
    ] {
        for f in files {
            if let Ok(bytes) = std::fs::read(dir.join(f)) {
                fonts.font_data.insert(
                    name.to_string(),
                    Arc::new(egui::FontData::from_owned(bytes)),
                );
                added.push(name.to_string());
                break;
            }
        }
    }
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let list = fonts.families.entry(fam).or_default();
        for n in &added {
            list.push(n.clone());
        }
    }
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        for (ts, font) in style.text_styles.iter_mut() {
            font.size = match ts {
                egui::TextStyle::Heading => 22.0,
                egui::TextStyle::Small => 13.0,
                _ => 15.0,
            };
        }
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 3.0);
    });
}

fn ja_preset_label(id: &str) -> String {
    match id {
        "ten-maru" => "、。（初期値）".into(),
        "comma-maru" => "，。".into(),
        "comma-dot" => "，．".into(),
        "halfwidth" => "半角 , .".into(),
        other => other.to_string(),
    }
}

fn ja_preset_help(id: &str) -> &'static str {
    match id {
        "ten-maru" => "かなテーブルと同じ 、。 です.",
        "comma-maru" => "論文・公用文で使う ，。 です.",
        "comma-dot" => "，． です.",
        "halfwidth" => ", . を半角のままにします.",
        _ => "",
    }
}

fn zh_preset_label(id: &str) -> String {
    match id {
        "fullwidth" => "，。（初期値）".into(),
        "halfwidth" => "半角 , .".into(),
        other => other.to_string(),
    }
}

fn zh_preset_help(id: &str) -> &'static str {
    match id {
        "fullwidth" => "，。 になります. \\ は 、 になります.",
        "halfwidth" => ", . \\ を半角のままにします.",
        _ => "",
    }
}

fn show_preset_pairs(ui: &mut egui::Ui, pairs: &[(&str, &str)]) {
    let shown: Vec<String> = pairs
        .iter()
        .map(|(k, v)| {
            if *k == *v {
                k.to_string()
            } else {
                format!("{k}→{v}")
            }
        })
        .collect();
    ui.label(RichText::new(shown.join("  ")).small());
}

impl App {
    fn new(path: PathBuf) -> Self {
        let (model, load_error) = match sanmi_settings::read(&path) {
            Ok((_, m)) => (m, None),
            Err(e) => (Model::defaults(), Some(e.to_string())),
        };
        App {
            kbd: KeyboardEditor::new(path.clone()),
            path,
            original: model.clone(),
            model,
            load_error,
            section: Section::Keys,
            lang: 0,
            recording: None,
            punct_lang: 0,
            punct_key: String::new(),
            punct_value: String::new(),
            status: None,
            confirm_close: false,
            allow_close: false,
            history_count: None,
            confirm_clear: false,
            dict: None,
            dict_filter: String::new(),
            add_lang: sanmi_engine::Language::Japanese,
            add_reading: String::new(),
            add_word: String::new(),
            extra: None,
            words: None,
            words_more: None,
            update: Arc::new(Mutex::new(UpdateJob::Idle)),
            self_update: Arc::new(Mutex::new(SelfUpdate::Idle)),
        }
    }

    fn dirty(&self) -> bool {
        self.model != self.original
    }

    fn save(&mut self) -> bool {
        match sanmi_settings::save(&self.path, &self.original, &self.model) {
            Ok(saved) => {
                self.original = self.model.clone();
                let mut msg = "保存しました. 次に入力を始めたときから使われます.".to_string();
                if let Some(b) = saved.backup {
                    let name = b.file_name().map(|n| n.to_string_lossy().into_owned());
                    msg.push_str(&format!(" (前の内容は {})", name.unwrap_or_default()));
                }
                self.status = Some((msg, false));
                true
            }
            Err(e) => {
                self.status = Some((e.to_string(), true));
                false
            }
        }
    }

    fn reload(&mut self) {
        let fresh = App::new(self.path.clone());
        self.original = fresh.original;
        self.model = fresh.model;
        self.load_error = fresh.load_error;
        self.status = Some(("ファイルから読み直しました".into(), false));
    }

    /// Takes key presses while recording (so they don't drive the UI).
    fn capture(&mut self, ctx: &egui::Context) {
        let Some(rec) = self.recording.as_mut() else {
            return;
        };
        if rec.manual_focused {
            return;
        }
        let got = ctx.input_mut(|i| {
            let mut got: Option<(&'static str, egui::Modifiers)> = None;
            i.events.retain(|e| match e {
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    if *pressed && got.is_none() {
                        got = Some((key.name(), *modifiers));
                    }
                    false
                }
                egui::Event::Copy => {
                    got.get_or_insert(("Copy", egui::Modifiers::NONE));
                    false
                }
                egui::Event::Cut => {
                    got.get_or_insert(("Cut", egui::Modifiers::NONE));
                    false
                }
                egui::Event::Paste(_) => {
                    got.get_or_insert(("Paste", egui::Modifiers::NONE));
                    false
                }
                egui::Event::Text(_) => false,
                _ => true,
            });
            got
        });
        let Some((name, m)) = got else {
            return;
        };
        let mods = Mods {
            ctrl: m.ctrl,
            alt: m.alt,
            shift: m.shift,
        };
        match spec_from_capture(name, mods) {
            Some(spec) => self.finish_recording(spec),
            None => {
                if let Some(rec) = self.recording.as_mut() {
                    rec.error = Some(format!("{name} は割り当てられません"));
                }
            }
        }
    }

    fn finish_recording(&mut self, spec: String) {
        let Some(rec) = self.recording.take() else {
            return;
        };
        let list = self.model.keys.entry(rec.action.clone()).or_default();
        match rec.index {
            Some(i) if i < list.len() => list[i] = spec,
            _ => {
                if !list.contains(&spec) {
                    list.push(spec);
                }
            }
        }
    }

    fn recording_modal(&mut self, ctx: &egui::Context) {
        let Some(rec) = self.recording.as_mut() else {
            return;
        };
        let mut done: Option<String> = None;
        let mut cancel = false;
        egui::Modal::new(egui::Id::unique("record")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(action_label(&rec.action));
            ui.add_space(4.0);
            ui.label(
                RichText::new("割り当てるキーを押してください")
                    .size(18.0)
                    .color(ACCENT),
            );
            ui.label("Esc や Enter もそのまま記録されます. やめるときは「キャンセル」.");
            if let Some(e) = &rec.error {
                ui.colored_label(WARN, e);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("押せないキー:");
                for k in ["LAlt", "RAlt"] {
                    if ui.button(k).clicked() {
                        done = Some(k.to_string());
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("手入力:");
                let r = ui.add(
                    egui::TextEdit::singleline(&mut rec.manual)
                        .hint_text("例: Ctrl+Shift+J")
                        .desired_width(180.0),
                );
                rec.manual_focused = r.has_focus();
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("決定").clicked() || enter {
                    match sanmi_settings::normalize_spec(rec.manual.trim()) {
                        Some(s) => done = Some(s),
                        None => {
                            rec.error = Some(format!("{:?} はキーとして読めません", rec.manual))
                        }
                    }
                }
            });
            ui.add_space(6.0);
            if ui.button("キャンセル").clicked() {
                cancel = true;
            }
        });
        if cancel {
            self.recording = None;
        } else if let Some(s) = done {
            self.finish_recording(s);
        }
    }

    fn keys_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("キー割り当て");
        ui.label(
            "入力中 (下線が出ているとき) のみ有効です. 「IME のオン・オフ」はいつでも有効です.",
        );
        let conflicts = self.model.conflicts();
        if !conflicts.is_empty() {
            ui.add_space(4.0);
            for (spec, names) in &conflicts {
                let labels: Vec<&str> = names.iter().map(|n| action_label(n)).collect();
                ui.colored_label(
                    WARN,
                    format!(
                        "⚠ {spec} が重なっています: {} (先に書いたほうが優先)",
                        labels.join(" / ")
                    ),
                );
            }
        }
        ui.add_space(6.0);
        let conflicted: Vec<String> = conflicts.into_iter().map(|(s, _)| s).collect();
        for a in ACTIONS {
            let defaults = default_bindings(a.name);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(a.label).strong().size(16.0));
                    ui.label(RichText::new(a.name).monospace().color(ACCENT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let is_default = self.model.bindings(a.name) == defaults.as_slice();
                        if ui
                            .add_enabled(!is_default, egui::Button::new("初期値に戻す"))
                            .on_hover_text(format!("初期値: {}", defaults.join(", ")))
                            .clicked()
                        {
                            self.model.keys.insert(a.name.to_string(), defaults.clone());
                        }
                    });
                });
                ui.label(a.help);
                ui.horizontal_wrapped(|ui| {
                    let specs = self.model.bindings(a.name).to_vec();
                    let mut remove = None;
                    for (i, s) in specs.iter().enumerate() {
                        let mut text = RichText::new(s).monospace().size(15.0);
                        if conflicted.contains(s) {
                            text = text.color(WARN);
                        }
                        if ui
                            .button(text)
                            .on_hover_text("押すと別のキーに置き換え")
                            .clicked()
                        {
                            self.recording = Some(Recording {
                                action: a.name.to_string(),
                                index: Some(i),
                                manual: String::new(),
                                manual_focused: false,
                                error: None,
                            });
                        }
                        if ui.small_button("×").on_hover_text("外す").clicked() {
                            remove = Some(i);
                        }
                        ui.add_space(6.0);
                    }
                    if specs.is_empty() {
                        ui.label(RichText::new("(なし: 使わない)").italics());
                    }
                    if ui.button("＋ キーを追加").clicked() {
                        self.recording = Some(Recording {
                            action: a.name.to_string(),
                            index: None,
                            manual: String::new(),
                            manual_focused: false,
                            error: None,
                        });
                    }
                    if let Some(i) = remove {
                        if let Some(v) = self.model.keys.get_mut(a.name) {
                            v.remove(i);
                        }
                    }
                });
            });
            ui.add_space(2.0);
        }
    }

    fn layout_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("ローマ字かな変換表");
        ui.label("日本語のローマ字をかなに変える表です.");
        ui.add_space(8.0);
        ui.label(RichText::new("音節の区切り").strong());
        ui.label(
            "この文字で音節を切る. 例: 日本語の b'in は ぼ＋いん（bin だと びん）. 中国語の xi'an は 西安（xian だと 先）. この文字自体はかなや変換結果には出ない. 打っている途中のアルファベット表示には残る. 空欄でオフ.",
        );
        ui.horizontal(|ui| {
            ui.label("区切り:");
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.model.syllable_separator)
                    .desired_width(40.0)
                    .hint_text("'"),
            );
            if r.changed() {
                // At most one character (empty disables). A newly typed
                // character replaces the previous one.
                let s: String = self
                    .model
                    .syllable_separator
                    .chars()
                    .rev()
                    .take(1)
                    .collect();
                self.model.syllable_separator = s;
            }
        });
        ui.label(
            "かなテーブルの規則（ローマ字の n'、gogyo の x' でっ）は、区切りより先に適用されます.",
        );
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(RichText::new("かなテーブル").strong());
        let kind = table_kind(&self.model.japanese_table);
        let mut choice = kind;
        ui.radio_value(&mut choice, TableKind::Gogyo, "gogyo");
        ui.radio_value(
            &mut choice,
            TableKind::Romaji,
            "標準ローマ字 (Google 日本語入力・MS-IME 互換、初期値)",
        );
        ui.horizontal(|ui| {
            ui.radio_value(&mut choice, TableKind::Custom, "自分のファイル");
            if choice == TableKind::Custom {
                let mut s = if kind == TableKind::Custom {
                    self.model.japanese_table.clone()
                } else {
                    String::new()
                };
                let r = ui.add(
                    egui::TextEdit::singleline(&mut s)
                        .hint_text("config.toml からの相対パスか絶対パス")
                        .desired_width(300.0),
                );
                if r.changed() || kind != TableKind::Custom {
                    self.model.japanese_table = s;
                }
                if ui.button("参照...").clicked() {
                    let mut dlg = rfd::FileDialog::new()
                        .set_title("かなテーブル (Google 日本語入力のローマ字テーブル形式)")
                        .add_filter("テキスト", &["txt", "tsv"]);
                    if let Some(dir) = self.path.parent() {
                        dlg = dlg.set_directory(dir);
                    }
                    if let Some(p) = dlg.pick_file() {
                        let dir = self.path.parent().map(|d| d.to_path_buf());
                        let rel = dir
                            .and_then(|d| p.strip_prefix(&d).ok().map(|r| r.to_path_buf()))
                            .unwrap_or(p);
                        self.model.japanese_table = rel.to_string_lossy().into_owned();
                    }
                }
            }
        });
        if choice != kind {
            match choice {
                TableKind::Gogyo => self.model.japanese_table = TABLE_GOGYO.into(),
                TableKind::Romaji => self.model.japanese_table = TABLE_ROMAJI.into(),
                TableKind::Custom => {}
            }
        }
        ui.add_space(8.0);
    }

    fn remap_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("キー配列");
        ui.label("言語ごとに, 各キーを何として読むかを決めます.");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (i, (_, label)) in LANGS.iter().enumerate() {
                ui.selectable_value(&mut self.lang, i, RichText::new(*label).size(16.0));
            }
        });
        ui.separator();
        let (lang, _) = LANGS[self.lang];
        let table_spec = (lang == "japanese").then(|| self.model.japanese_table.clone());
        let map = self.model.remap.entry(lang.to_string()).or_default();
        self.kbd.show(ui, map, table_spec.as_deref());
    }

    fn display_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("表示");
        ui.add_space(4.0);
        ui.label(RichText::new("入力中の表示").strong());
        ui.radio_value(
            &mut self.model.display_default,
            DisplayMode::Raw,
            "打ったまま (アルファベット)",
        );
        ui.radio_value(&mut self.model.display_default, DisplayMode::Kana, "かな");
        ui.label("Shift を押している間");
        ui.radio_value(
            &mut self.model.shift_preview,
            ShiftPreview::Raw,
            "英字を見せる",
        );
        ui.radio_value(
            &mut self.model.shift_preview,
            ShiftPreview::Kana,
            "かなを見せる",
        );
        ui.radio_value(
            &mut self.model.shift_preview,
            ShiftPreview::Convert,
            "スマート変換を見せる",
        );
        ui.radio_value(
            &mut self.model.shift_preview,
            ShiftPreview::Off,
            "何もしない",
        );
        ui.add_space(8.0);
        ui.label(RichText::new("未確定のあいだ、小さな窓で第1候補を見せる").strong());
        ui.label("表示だけで, 確定はしません.");
        ui.radio_value(
            &mut self.model.hint,
            HintMode::JaZh,
            "上に中国語, 下に日本語",
        );
        ui.radio_value(&mut self.model.hint, HintMode::Ja, "日本語だけ (下)");
        ui.radio_value(&mut self.model.hint, HintMode::Zh, "中国語だけ (上)");
        ui.radio_value(&mut self.model.hint, HintMode::Kana, "かな読み (下)");
        ui.radio_value(&mut self.model.hint, HintMode::Off, "見せない");
        ui.add_space(10.0);
        ui.label(RichText::new("候補ウィンドウ").strong());
        let mut n = self.model.page_size();
        ui.horizontal(|ui| {
            ui.label("1 ページの候補数:");
            if ui.add(egui::Slider::new(&mut n, 1..=9)).changed() {
                self.model.set_page_size(n);
            }
        });
        ui.label(format!(
            "候補は {} で選びます (キー割り当ての「候補を番号で選ぶ」と同じ設定です).",
            self.model.bindings("select_candidate").join(" ")
        ));
        ui.add_space(10.0);
        ui.checkbox(&mut self.model.toggle_indicator, "切り替え時に表示");
        ui.add_enabled_ui(self.model.toggle_indicator, |ui| {
            ui.horizontal(|ui| {
                ui.label("表示時間 (ms)");
                ui.add(egui::DragValue::new(&mut self.model.toggle_indicator_ms));
            });
        });
        ui.add_space(10.0);
        self.emoji_ui(ui);
        ui.add_space(10.0);
        self.learning_ui(ui);
    }

    fn punctuation_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("句読点");
        ui.add_space(4.0);
        ui.label("ここで決めるのは句読点 (, と .) だけです. 日本語と中国語で別々に決まります.");
        ui.label(
            "括弧・引用符・記号は対象外です. 打ったときは半角のまま入り, 変換すると候補に出ます.",
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.punct_lang, 0, "日本語");
            ui.selectable_value(&mut self.punct_lang, 1, "中国語");
        });
        ui.add_space(8.0);
        if self.punct_lang == 0 {
            self.ja_punct_ui(ui);
        } else {
            self.zh_punct_ui(ui);
        }
    }

    fn ja_punct_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("定番").strong());
        let mut preset = self.model.ja_punct_preset.clone();
        egui::ComboBox::from_id_salt("ja-punct-preset")
            .selected_text(ja_preset_label(&preset))
            .show_ui(ui, |ui| {
                for p in [
                    JaPreset::TenMaru,
                    JaPreset::CommaMaru,
                    JaPreset::CommaDot,
                    JaPreset::Halfwidth,
                ] {
                    ui.selectable_value(
                        &mut preset,
                        p.as_toml().to_string(),
                        ja_preset_label(p.as_toml()),
                    );
                }
            });
        if preset != self.model.ja_punct_preset {
            self.model.ja_punct_preset = preset;
        }
        ui.label(ja_preset_help(&self.model.ja_punct_preset));
        let pairs = JaPreset::parse(&self.model.ja_punct_preset)
            .map(|p| p.pairs())
            .unwrap_or(JaPreset::DEFAULT.pairs());
        show_preset_pairs(ui, pairs);
        ui.add_space(8.0);
        ui.label(RichText::new("カスタム（定番の上に上書き）").strong());
        self.custom_punct_table(ui, true);
    }

    fn zh_punct_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("定番").strong());
        let mut preset = self.model.zh_punct_preset.clone();
        egui::ComboBox::from_id_salt("zh-punct-preset")
            .selected_text(zh_preset_label(
                ZhPreset::parse(&preset).map_or(preset.as_str(), |p| p.as_toml()),
            ))
            .show_ui(ui, |ui| {
                for p in [ZhPreset::Fullwidth, ZhPreset::Halfwidth] {
                    ui.selectable_value(
                        &mut preset,
                        p.as_toml().to_string(),
                        zh_preset_label(p.as_toml()),
                    );
                }
            });
        if preset != self.model.zh_punct_preset {
            self.model.zh_punct_preset = preset;
        }
        ui.label(zh_preset_help(
            ZhPreset::parse(&self.model.zh_punct_preset)
                .map_or(self.model.zh_punct_preset.as_str(), |p| p.as_toml()),
        ));
        let pairs = ZhPreset::parse(&self.model.zh_punct_preset)
            .map(|p| p.pairs())
            .unwrap_or(ZhPreset::DEFAULT.pairs());
        show_preset_pairs(ui, pairs);
        ui.add_space(8.0);
        ui.label(RichText::new("カスタム（定番の上に上書き）").strong());
        self.custom_punct_table(ui, false);
    }

    fn custom_punct_table(&mut self, ui: &mut egui::Ui, japanese: bool) {
        let lang = if japanese { "ja" } else { "zh" };
        // Only punctuation keys are used. Old entries for brackets and
        // symbols stay in the file until removed here, and are ignored.
        let all: Vec<(String, String)> = if japanese {
            self.model
                .ja_punct_custom
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        } else {
            self.model
                .zh_punct_custom
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        let (rows, ignored): (Vec<_>, Vec<_>) = all
            .into_iter()
            .partition(|(k, _)| sanmi_engine::punct::is_punctuation_key(lang, k));
        let mut drop: Option<String> = None;
        let mut edits: Vec<(String, String)> = Vec::new();
        egui::Grid::new(if japanese {
            "ja-punct-custom"
        } else {
            "zh-punct-custom"
        })
        .num_columns(3)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label("キー");
            ui.label("出力");
            ui.label("");
            ui.end_row();
            for (k, v) in &rows {
                ui.label(k);
                let mut buf = v.clone();
                if ui
                    .add(egui::TextEdit::singleline(&mut buf).desired_width(80.0))
                    .changed()
                    && !buf.is_empty()
                    && buf != *v
                {
                    edits.push((k.clone(), buf));
                }
                if ui.button("削除").clicked() {
                    drop = Some(k.clone());
                }
                ui.end_row();
            }
        });
        let custom = if japanese {
            &mut self.model.ja_punct_custom
        } else {
            &mut self.model.zh_punct_custom
        };
        for (k, v) in edits {
            custom.insert(k, v);
        }
        if let Some(k) = drop {
            custom.remove(&k);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.punct_key)
                    .desired_width(36.0)
                    .hint_text(","),
            );
            ui.label("→");
            ui.add(
                egui::TextEdit::singleline(&mut self.punct_value)
                    .desired_width(48.0)
                    .hint_text("，"),
            );
        });
        let key_ok = sanmi_engine::punct::is_punctuation_key(lang, &self.punct_key);
        let val_ok = !self.punct_value.is_empty();
        if ui
            .add_enabled(key_ok && val_ok, egui::Button::new("追加"))
            .clicked()
        {
            let custom = if japanese {
                &mut self.model.ja_punct_custom
            } else {
                &mut self.model.zh_punct_custom
            };
            custom.insert(self.punct_key.clone(), self.punct_value.clone());
            self.punct_key.clear();
            self.punct_value.clear();
        }
        ui.label(if japanese {
            "キーは , か . です. 空の出力は使えません."
        } else {
            "キーは , . \\ のどれかです. 空の出力は使えません."
        });
        if !ignored.is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "括弧や記号の古い設定が {} 件あります ({}). 使われないので, 消して構いません.",
                    ignored.len(),
                    ignored
                        .iter()
                        .map(|(k, _)| k.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                ))
                .small(),
            );
            if ui.button("古い設定を消す").clicked() {
                let custom = if japanese {
                    &mut self.model.ja_punct_custom
                } else {
                    &mut self.model.zh_punct_custom
                };
                for (k, _) in &ignored {
                    custom.remove(k);
                }
            }
        }
    }

    /// The history file next to the settings file.
    fn history_path(&self) -> PathBuf {
        sanmi_engine::learn::history_path(self.path.parent().unwrap_or(std::path::Path::new(".")))
    }

    fn refresh_history_count(&mut self) {
        let path = self.history_path();
        self.history_count = path
            .is_file()
            .then(|| sanmi_engine::Learner::open(&path).len())
            .or(Some(0));
    }

    fn emoji_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("絵文字").strong());
        ui.checkbox(&mut self.model.emoji_kana, "読みから変換");
        ui.checkbox(&mut self.model.emoji_shortcode, "ショートコード (:heart:)");
        ui.add_space(10.0);
        ui.label(RichText::new("英語").strong());
        ui.checkbox(&mut self.model.en_completion, "単語の補完");
        ui.checkbox(&mut self.model.space_cjk_to_en, "和/中→英で空白");
        ui.checkbox(&mut self.model.space_en_to_cjk, "英→和/中で空白");
    }

    fn learning_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("学習").strong());
        ui.checkbox(
            &mut self.model.learning,
            "変換で選んだ候補を覚えて、次から先頭に出す",
        );
        ui.label(
            "読みごと・言語ごとに覚えます. 選んだ文節は辞書の単語としても使われます. \
             パスワード欄では覚えません. オフにしても履歴は消えません.",
        );
        if self.history_count.is_none() {
            self.refresh_history_count();
        }
        ui.horizontal(|ui| {
            ui.label(format!(
                "学習済み: {} 件 (最大 {} 件)",
                self.history_count.unwrap_or(0),
                sanmi_engine::learn::MAX_ENTRIES
            ));
            if ui.button("件数を更新").clicked() {
                self.refresh_history_count();
            }
        });
        if self.confirm_clear {
            ui.horizontal(|ui| {
                ui.colored_label(WARN, "学習履歴をすべて消します. 元に戻せません.");
                if ui
                    .button(RichText::new("消す").color(WARN).strong())
                    .clicked()
                {
                    self.confirm_clear = false;
                    let ok = sanmi_engine::learn::clear_file(&self.history_path());
                    self.refresh_history_count();
                    self.status = Some(if ok {
                        ("学習履歴を消去しました".to_string(), false)
                    } else {
                        (
                            "学習履歴を消去できませんでした (他のアプリが使用中かも)".to_string(),
                            true,
                        )
                    });
                }
                if ui.button("やめる").clicked() {
                    self.confirm_clear = false;
                }
            });
        } else if ui.button("学習履歴を消去...").clicked() {
            self.confirm_clear = true;
        }
    }

    /// The user dictionary file next to the settings file.
    fn dict_path(&self) -> PathBuf {
        sanmi_engine::userdict::user_dict_path(
            self.path.parent().unwrap_or(std::path::Path::new(".")),
        )
    }

    fn dictionary_ui(&mut self, ui: &mut egui::Ui) {
        use sanmi_engine::userdict::{self, language_label};
        use sanmi_engine::Language;
        ui.heading("ユーザー辞書");
        ui.label(
            "登録した単語は, その読みで変換するといつも最初の候補になり, 学習をオフにしても使われます. 英語の単語は綴りの補正を受けません.",
        );
        ui.label(
            RichText::new(
                "この画面での追加と削除はすぐにファイルに書き込まれます (「保存」は不要).",
            )
            .color(ACCENT),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("書き出しの形式は");
            ui.hyperlink_to(
                "sanmi-dict の words.tsv",
                "https://github.com/cympfh/sanmi-dict/blob/main/docs/format.md",
            );
            ui.label("と同じです.");
        });
        let path = self.dict_path();
        if self.dict.is_none() {
            self.dict = Some(userdict::read_entries(&path));
        }
        ui.add_space(8.0);
        ui.label(RichText::new("単語を追加").strong());
        let mut add = false;
        ui.horizontal(|ui| {
            for lang in [Language::Japanese, Language::Chinese, Language::English] {
                ui.radio_value(&mut self.add_lang, lang, language_label(lang));
            }
        });
        let hint = match self.add_lang {
            Language::Japanese => "よみ (ひらがな)",
            Language::Chinese => "ピンイン (声調なし, 例 nihao)",
            Language::English => "綴り",
        };
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.add_reading)
                    .hint_text(hint)
                    .desired_width(180.0),
            );
            ui.label("→");
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.add_word)
                    .hint_text("単語")
                    .desired_width(220.0),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            add = ui.button("追加").clicked() || enter;
        });
        if add {
            let lang = self.add_lang;
            let reading = self.add_reading.trim().to_string();
            let word = self.add_word.trim().to_string();
            if !userdict::storable(lang, &userdict::normalize_reading(lang, &reading), &word) {
                self.status = Some((
                    "追加できません: 読みと単語を入れてください (中国語の読みはアルファベットだけ)"
                        .into(),
                    true,
                ));
            } else if userdict::add_to_file(&path, lang, &reading, &word) {
                self.status = Some((format!("「{word}」を登録しました"), false));
                self.add_reading.clear();
                self.add_word.clear();
                self.dict = None;
            } else {
                self.status = Some((
                    "登録できませんでした (他のアプリが使用中かも). もう一度試してください".into(),
                    true,
                ));
            }
        }
        ui.add_space(10.0);
        let count = self.dict.as_ref().map_or(0, |d| d.len());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("登録済み: {count} 語")).strong());
            ui.add(
                egui::TextEdit::singleline(&mut self.dict_filter)
                    .hint_text("検索 (読み・単語)")
                    .desired_width(200.0),
            );
            if ui.button("読み直す").clicked() {
                self.dict = None;
            }
            if ui.button("書き出し...").clicked() {
                self.export_user_dict();
            }
            if ui.button("読み込み...").clicked() {
                self.import_user_dict();
            }
            if ui
                .button("クリップボードにコピー")
                .on_hover_text(
                    "日本語・中国語・英語の語を, sanmi-dict の words.tsv の行としてコピーします",
                )
                .clicked()
            {
                self.copy_user_dict(ui.ctx());
            }
        });
        let Some(entries) = self.dict.clone() else {
            return;
        };
        if entries.is_empty() {
            ui.label("まだ登録した単語はありません.");
            return;
        }
        let mut remove = None;
        egui::Grid::new("user_dict")
            .striped(true)
            .num_columns(5)
            .spacing(egui::vec2(16.0, 4.0))
            .show(ui, |ui| {
                ui.label(RichText::new("言語").strong());
                ui.label(RichText::new("読み").strong());
                ui.label(RichText::new("単語").strong());
                ui.label(RichText::new("登録日").strong());
                ui.label("");
                ui.end_row();
                // Newest first.
                for e in entries
                    .iter()
                    .rev()
                    .filter(|e| sanmi_settings::entry_matches(e, &self.dict_filter))
                {
                    ui.label(language_label(e.lang));
                    ui.label(&e.reading);
                    ui.label(&e.word);
                    ui.label(sanmi_settings::format_date(e.added));
                    if ui.button("削除").clicked() {
                        remove = Some(e.clone());
                    }
                    ui.end_row();
                }
            });
        if let Some(e) = remove {
            if userdict::remove_from_file(&path, e.lang, &e.reading, &e.word) {
                self.status = Some((format!("「{}」を削除しました", e.word), false));
            } else {
                self.status = Some((
                    "削除できませんでした (他のアプリが使用中かも). もう一度試してください".into(),
                    true,
                ));
            }
            self.dict = None;
        }
    }

    fn loaded_dict(&mut self) -> &sanmi_engine::userdict::Entries {
        let path = self.dict_path();
        if self.dict.is_none() {
            self.dict = Some(sanmi_engine::userdict::read_entries(&path));
        }
        self.dict.as_ref().unwrap()
    }

    fn export_user_dict(&mut self) {
        use sanmi_engine::userdict_io::{export_from_entries, write_lf};
        let x = export_from_entries(self.loaded_dict());
        if x.count() == 0 {
            self.status = Some(("書き出す単語がありません.".into(), true));
            return;
        }
        let mut dlg = rfd::FileDialog::new()
            .set_title("ユーザー辞書の書き出し (sanmi-dict の words.tsv 形式)")
            .add_filter("TSV", &["tsv"])
            .add_filter("テキスト", &["txt", "tsv"])
            .set_file_name("sanmi-user-words.tsv");
        if let Some(dir) = self.path.parent() {
            dlg = dlg.set_directory(dir);
        }
        let Some(path) = dlg.save_file() else {
            return;
        };
        if let Err(e) = write_lf(&path, &x.text) {
            self.status = Some((format!("書き出せませんでした: {e}"), true));
            return;
        }
        let mut msg = format!("{} を {} に書き出しました", x.counts_ja(), path.display());
        if x.skipped > 0 {
            msg.push_str(&format!(
                " (sanmi-dict の形式にできない語を {} 件飛ばしました)",
                x.skipped
            ));
        }
        msg.push('.');
        self.status = Some((msg, false));
    }

    fn import_user_dict(&mut self) {
        use sanmi_engine::userdict_io::import_into_file;
        let mut dlg = rfd::FileDialog::new()
            .set_title("ユーザー辞書の読み込み")
            .add_filter("TSV / テキスト", &["tsv", "txt"])
            .add_filter("すべてのファイル", &["*"]);
        if let Some(dir) = self.path.parent() {
            dlg = dlg.set_directory(dir);
        }
        let Some(path) = dlg.pick_file() else {
            return;
        };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.status = Some((format!("読めませんでした: {e}"), true));
                return;
            }
        };
        match import_into_file(&self.dict_path(), &bytes) {
            Ok(Some(report)) => {
                self.dict = None;
                let err = report.added == 0 && report.errors > 0;
                self.status = Some((report.summary_ja(), err));
            }
            Ok(None) => {
                self.status = Some((
                    "読み込めませんでした (他のアプリが使用中かも). もう一度試してください".into(),
                    true,
                ));
            }
            Err(e) => self.status = Some((e, true)),
        }
    }

    fn copy_user_dict(&mut self, ctx: &egui::Context) {
        use sanmi_engine::userdict_io::export_from_entries;
        let x = export_from_entries(self.loaded_dict());
        if x.count() == 0 {
            self.status = Some(("コピーする単語がありません.".into(), true));
            return;
        }
        ctx.copy_text(x.lines.clone());
        let mut msg = format!("{} をクリップボードにコピーしました", x.counts_ja());
        if x.skipped > 0 {
            msg.push_str(&format!(
                " (sanmi-dict の形式にできない語を {} 件飛ばしました)",
                x.skipped
            ));
        }
        msg.push('.');
        self.status = Some((msg, false));
    }

    /// `%APPDATA%\sanmi` (next to the settings file).
    fn user_dir(&self) -> PathBuf {
        self.path
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .to_path_buf()
    }

    /// The install folder (`%ProgramFiles%\sanmi`, where this exe is).
    fn install_dir() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn main_dictionary() -> Option<sanmi_engine::Dictionary> {
        sanmi_engine::Dictionary::open(&Self::install_dir().join("sanmi.dict")).ok()
    }

    fn extra_ui(&mut self, ui: &mut egui::Ui) {
        use sanmi_engine::jaextra::{Source, FILE_NAME};
        use sanmi_settings::{format_date, format_version};
        ui.heading("追加辞書");
        ui.add_space(4.0);
        ui.label(RichText::new("SudachiDict").strong());
        ui.label(
            "Mozc にない言葉 (新しい言葉, 作品名, 商品名, 固有名詞など) を足します. 優先度は Mozc の単語より少し低くしてあります.",
        );
        ui.add_space(6.0);
        let installed = Self::install_dir().join(FILE_NAME);
        let user = self.user_dir().join(FILE_NAME);
        if self.extra.is_none() {
            let main = Self::main_dictionary();
            self.extra = Some(sanmi_settings::extra_status(
                &installed,
                &user,
                main.as_ref(),
            ));
        }
        let st = self.extra.clone().unwrap_or_default();
        let describe = |f: &sanmi_settings::ExtraFile| {
            format!(
                "版 {} (rev {}), {} 語, ファイルの日付 {}",
                format_version(&f.version),
                f.rev,
                f.entries,
                format_date(f.modified)
            )
        };
        match st.active_file() {
            Some(f) => {
                let place = match st.active {
                    Some(Source::User) => "ダウンロードしたもの",
                    _ => "インストールしたもの",
                };
                ui.label(RichText::new(format!("使用中: {place}")).strong());
                ui.label(describe(f));
                ui.label(RichText::new(f.path.display().to_string()).small());
            }
            None => {
                ui.colored_label(WARN, "まだ入っていません.");
            }
        }
        ui.add_space(4.0);
        egui::Grid::new("extra_files")
            .num_columns(2)
            .spacing(egui::vec2(16.0, 4.0))
            .show(ui, |ui| {
                ui.label("インストール版");
                ui.label(st.installed.as_ref().map_or("なし".to_string(), describe));
                ui.end_row();
                ui.label("ダウンロード版");
                ui.label(st.user.as_ref().map_or("なし".to_string(), describe));
                ui.end_row();
            });
        ui.add_space(14.0);
        self.words_ui(ui);
        ui.add_space(10.0);
        let job = self.update.lock().map(|j| j.clone()).unwrap_or_default();
        ui.horizontal(|ui| {
            let running = matches!(job, UpdateJob::Running);
            if ui
                .add_enabled(
                    !running,
                    egui::Button::new(RichText::new("辞書を更新").strong()),
                )
                .on_hover_text(format!(
                    "{}\n{}\n{}\n{}",
                    sanmi_settings::JA_EXTRA_URL,
                    sanmi_settings::SANMI_DICT_URL,
                    sanmi_settings::SANMI_DICT_ZH_URL,
                    sanmi_settings::SANMI_DICT_EN_URL
                ))
                .clicked()
            {
                let current = st.active_file().map(|f| (f.version.clone(), f.rev));
                let words_current = self
                    .words
                    .as_ref()
                    .and_then(|w| w.active_file())
                    .map(|f| (f.version.clone(), f.rev));
                self.start_update(ui.ctx().clone(), current, words_current);
            }
            if running {
                ui.spinner();
                ui.label("ダウンロード中...");
            }
            if ui.button("読み直す").clicked() {
                self.extra = None;
                self.words = None;
                self.words_more = None;
            }
        });
        if let UpdateJob::Done(msg, err) = &job {
            ui.colored_label(if *err { WARN } else { OK }, msg);
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "新しい辞書は %APPDATA%\\sanmi に置かれ, インストール版より新しいときに使われます. SudachiDict (Apache-2.0, Works Applications) は月に一度新しい版を確認しています.",
            )
            .small(),
        );
    }

    /// `sanmi-dict.dict`: the user's own word list, with its on/off switch.
    fn words_ui(&mut self, ui: &mut egui::Ui) {
        use sanmi_engine::jaextra::{Source, WORDS_FILE_NAME};
        use sanmi_settings::{format_date, format_version};
        ui.label(RichText::new("sanmi-dict").strong());
        ui.horizontal_wrapped(|ui| {
            ui.label("自分用の日本語・中国語・英語の単語表です.");
            ui.hyperlink("https://github.com/cympfh/sanmi-dict");
        });
        ui.label("語のコストで, ほかの辞書の語と混ざって並びます.");
        ui.checkbox(&mut self.model.sanmi_dict, "sanmi-dict を使う");
        if self.words.is_none() {
            let main = Self::main_dictionary();
            self.words = Some(sanmi_settings::extra_status(
                &Self::install_dir().join(WORDS_FILE_NAME),
                &self.user_dir().join(WORDS_FILE_NAME),
                main.as_ref(),
            ));
        }
        if self.words_more.is_none() {
            let status = |name: &str| {
                sanmi_settings::extra_status(
                    &Self::install_dir().join(name),
                    &self.user_dir().join(name),
                    None,
                )
            };
            self.words_more = Some([
                status(sanmi_engine::jaextra::WORDS_ZH_FILE_NAME),
                status(sanmi_engine::jaextra::WORDS_EN_FILE_NAME),
            ]);
        }
        let more = self.words_more.clone().unwrap_or_default();
        let parts = [
            ("日本語", self.words.clone().unwrap_or_default()),
            ("中国語", more[0].clone()),
            ("英語", more[1].clone()),
        ];
        for (label, st) in &parts {
            match st.active_file() {
                Some(f) => {
                    let place = match st.active {
                        Some(Source::User) => "ダウンロードしたもの",
                        _ => "インストールしたもの",
                    };
                    ui.label(format!(
                        "{label}: {place}, 版 {} (rev {}), {} 語, ファイルの日付 {}",
                        format_version(&f.version),
                        f.rev,
                        f.entries,
                        format_date(f.modified)
                    ));
                }
                None => {
                    ui.colored_label(WARN, format!("{label}: まだ入っていません."));
                }
            }
        }
    }

    fn start_update(
        &mut self,
        ctx: egui::Context,
        current: Option<(String, u32)>,
        words_current: Option<(String, u32)>,
    ) {
        if let Ok(mut j) = self.update.lock() {
            *j = UpdateJob::Running;
        }
        let job = self.update.clone();
        let dir = self.user_dir();
        std::thread::spawn(move || {
            let result = run_update(&dir, current, words_current);
            if let Ok(mut j) = job.lock() {
                *j = match result {
                    Ok(msg) => UpdateJob::Done(msg, false),
                    Err(msg) => UpdateJob::Done(msg, true),
                };
            }
            ctx.request_repaint();
        });
        self.extra = None;
        self.words = None;
        self.words_more = None;
    }

    fn close_modal(&mut self, ctx: &egui::Context) {
        if !self.confirm_close {
            return;
        }
        egui::Modal::new(egui::Id::unique("close")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("保存していない変更があります");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .button(RichText::new("保存して閉じる").strong())
                    .clicked()
                {
                    self.confirm_close = false;
                    if self.save() {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                if ui.button("保存しないで閉じる").clicked() {
                    self.confirm_close = false;
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if ui.button("キャンセル").clicked() {
                    self.confirm_close = false;
                }
            });
        });
    }

    fn about_ui(&self, ui: &mut egui::Ui) {
        ui.heading("このアプリについて");
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("sanmi {VERSION}"))
                .size(18.0)
                .strong(),
        );
        self.self_update_ui(ui);
        ui.add_space(8.0);
        ui.label("日本語・中国語・英語をモードを切り替えずに混ぜて書くための IME です.");
        ui.add_space(8.0);
        ui.label("ライセンス: MIT");
        ui.label("https://github.com/cympfh/sanmi");
    }
}

impl App {
    fn set_self_update(state: &Arc<Mutex<SelfUpdate>>, ctx: &egui::Context, v: SelfUpdate) {
        if let Ok(mut g) = state.lock() {
            *g = v;
        }
        ctx.request_repaint();
    }

    fn self_update_ui(&self, ui: &mut egui::Ui) {
        let state = self
            .self_update
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        ui.add_space(4.0);
        ui.label(format!("現在 {}", current_version()));
        let busy = matches!(state, SelfUpdate::Checking | SelfUpdate::Updating(_));
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("確認")).clicked() {
                self.start_check(ui.ctx().clone());
            }
            match &state {
                SelfUpdate::Idle => {}
                SelfUpdate::Checking => {
                    ui.spinner();
                    ui.label("確認中");
                }
                SelfUpdate::UpToDate => {
                    ui.colored_label(OK, "最新です");
                }
                SelfUpdate::Newer(l) => {
                    ui.label(format!("最新 {}", l.version));
                    if ui.button(RichText::new("アップデート").strong()).clicked() {
                        self.start_self_update(ui.ctx().clone(), l.clone());
                    }
                }
                SelfUpdate::Updating(step) => {
                    ui.spinner();
                    ui.label(*step);
                }
                SelfUpdate::Installed => {
                    ui.colored_label(OK, "インストールしました");
                }
                SelfUpdate::Failed(msg) => {
                    ui.colored_label(WARN, msg);
                }
            }
        });
    }

    fn start_check(&self, ctx: egui::Context) {
        let state = self.self_update.clone();
        Self::set_self_update(&state, &ctx, SelfUpdate::Checking);
        std::thread::spawn(move || {
            let next = match check_latest() {
                Ok(Check::Newer(l)) => SelfUpdate::Newer(l),
                Ok(Check::UpToDate(_)) => SelfUpdate::UpToDate,
                Err(e) => SelfUpdate::Failed(e),
            };
            Self::set_self_update(&state, &ctx, next);
        });
    }

    fn start_self_update(&self, ctx: egui::Context, latest: Latest) {
        let state = self.self_update.clone();
        Self::set_self_update(&state, &ctx, SelfUpdate::Updating("ダウンロード中"));
        std::thread::spawn(move || {
            let step =
                |s: &'static str| Self::set_self_update(&state, &ctx, SelfUpdate::Updating(s));
            let next = match run_self_update(&latest, &step) {
                Ok(()) => SelfUpdate::Installed,
                Err(e) => SelfUpdate::Failed(e),
            };
            Self::set_self_update(&state, &ctx, next);
        });
    }
}

/// The running version without the commit (`0.14.0`).
fn current_version() -> String {
    selfupdate::Version::parse(VERSION).map_or_else(|| VERSION.to_string(), |v| v.to_string())
}

fn update_dir() -> PathBuf {
    std::env::temp_dir().join("sanmi-update")
}

/// Asks GitHub for the newest release.
fn check_latest() -> Result<Check, String> {
    let dir = update_dir();
    std::fs::create_dir_all(&dir).map_err(|_| selfupdate::FetchError::Save.check_message())?;
    let file = dir.join("latest.json");
    let _ = std::fs::remove_file(&file);
    download(selfupdate::LATEST_URL, &file).map_err(selfupdate::FetchError::check_message)?;
    let json =
        std::fs::read_to_string(&file).map_err(|_| selfupdate::FetchError::Save.check_message())?;
    let _ = std::fs::remove_file(&file);
    selfupdate::check_from_json(VERSION, &json)
}

/// Downloads the release, checks it, unpacks it and starts its
/// `launch-install.cmd` (one UAC prompt, like a manual install). Returns
/// when the installer has written `install.exit`.
fn run_self_update(latest: &Latest, step: &dyn Fn(&'static str)) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let work = update_dir().join(latest.version.to_string());
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|_| "準備できません".to_string())?;
    let zip = work.join(latest.zip_name());
    let sum = work.join(format!("{}.sha256", latest.zip_name()));
    download(&latest.sha256_url, &sum).map_err(selfupdate::FetchError::download_message)?;
    download(&latest.zip_url, &zip).map_err(selfupdate::FetchError::download_message)?;
    step("検証中");
    let text = std::fs::read_to_string(&sum).map_err(|_| "ハッシュを読めません".to_string())?;
    selfupdate::verify_zip(&zip, &text)?;
    step("展開中");
    let unpacked = selfupdate::extract_release(&zip, &work.join("stage"), &latest.version)?;
    let _ = std::fs::remove_file(&zip);
    let manual = std::env::var_os("USERPROFILE").map(|h| {
        PathBuf::from(h)
            .join("Downloads")
            .join("Tools")
            .join("sanmi")
    });
    let source = format!(
        "release v{} {} sha256 {}",
        latest.version,
        latest.zip_url,
        selfupdate::parse_sha256(&text).unwrap_or_default()
    );
    let folder = selfupdate::prepare_install_folder(&unpacked, manual.as_deref(), &source)
        .map_err(|_| "準備できません".to_string())?;
    step("インストール中");
    std::process::Command::new("cmd.exe")
        .args(["/C", "launch-install.cmd"])
        .current_dir(&folder)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| "起動できません".to_string())?;
    // The installer runs in its own window; its result is install.exit.
    for _ in 0..900 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        match selfupdate::install_exit(&folder) {
            Some(true) => return Ok(()),
            Some(false) => return Err("インストールに失敗しました".into()),
            None => {}
        }
    }
    Err("インストールが終わりません".into())
}

/// Downloads `url` to `dest` with WinHTTP (system proxy and certificates).
///
/// `User-Agent` is `sanmi/<version>`. Redirects are followed, which is how
/// a GitHub release asset moves to `objects.githubusercontent.com`. A query
/// string is not appended: a signed redirect target must be requested as
/// sent. Cache busting is `WINHTTP_FLAG_REFRESH` and `Cache-Control: no-cache`.
/// Dictionary updates (`update_one`) use this same function.
fn download(url: &str, dest: &std::path::Path) -> Result<(), selfupdate::FetchError> {
    use std::ffi::c_void;
    use std::io::Write;

    use selfupdate::FetchError;
    use windows::core::{w, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Networking::WinHttp::{
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_FLAG_REFRESH,
        WINHTTP_FLAG_SECURE, WINHTTP_INTERNET_SCHEME_HTTP, WINHTTP_INTERNET_SCHEME_HTTPS,
        WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    };

    /// Closes WinHTTP handles in reverse order of creation.
    struct Handles(Vec<*mut c_void>);
    impl Drop for Handles {
        fn drop(&mut self) {
            for h in self.0.drain(..).rev() {
                unsafe {
                    let _ = WinHttpCloseHandle(h);
                }
            }
        }
    }
    impl Handles {
        fn push(&mut self, h: *mut c_void) -> Result<*mut c_void, FetchError> {
            if h.is_null() {
                Err(FetchError::Network)
            } else {
                self.0.push(h);
                Ok(h)
            }
        }
    }

    /// Copies `len` UTF-16 units that `WinHttpCrackUrl` pointed at inside
    /// the URL buffer. The pointer is not terminated.
    fn copy_units(ptr: PWSTR, len: u32) -> Vec<u16> {
        let n = len as usize;
        if n == 0 || ptr.is_null() {
            return Vec::new();
        }
        // SAFETY: `WinHttpCrackUrl` set `ptr` to `n` units of the URL we passed.
        unsafe { std::slice::from_raw_parts(ptr.0, n).to_vec() }
    }

    let agent = HSTRING::from(format!("sanmi/{VERSION}"));
    let mut handles = Handles(Vec::new());
    // Automatic proxy (WPAD and the per-user setting) needs Windows 8.1 or
    // newer. When that flag is rejected, the static default proxy still applies.
    let session = unsafe {
        let h = WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h.is_null() {
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        } else {
            h
        }
    };
    let session = handles.push(session)?;

    let wide: Vec<u16> = url.encode_utf16().collect();
    let mut parts = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        ..URL_COMPONENTS::default()
    };
    unsafe { WinHttpCrackUrl(&wide, 0, &mut parts) }.map_err(|_| FetchError::Network)?;
    let https = parts.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS;
    if !https && parts.nScheme != WINHTTP_INTERNET_SCHEME_HTTP {
        return Err(FetchError::Network);
    }
    let mut host = copy_units(parts.lpszHostName, parts.dwHostNameLength);
    if host.is_empty() {
        return Err(FetchError::Network);
    }
    host.push(0);
    let mut object = copy_units(parts.lpszUrlPath, parts.dwUrlPathLength);
    if object.is_empty() {
        object.push(u16::from(b'/'));
    }
    object.extend(copy_units(parts.lpszExtraInfo, parts.dwExtraInfoLength));
    object.push(0);

    let connect =
        handles.push(unsafe { WinHttpConnect(session, PCWSTR(host.as_ptr()), parts.nPort, 0) })?;
    let mut flags = WINHTTP_FLAG_REFRESH;
    if https {
        flags |= WINHTTP_FLAG_SECURE;
    }
    let request = handles.push(unsafe {
        WinHttpOpenRequest(
            connect,
            w!("GET"),
            PCWSTR(object.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    })?;
    // Release assets redirect to objects.githubusercontent.com. ALWAYS follows
    // that chain; the default already allows https → https.
    let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS.to_ne_bytes();
    let _ = unsafe {
        WinHttpSetOption(
            Some(request.cast_const()),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy),
        )
    };
    let cache_control: Vec<u16> = "Cache-Control: no-cache\r\n".encode_utf16().collect();
    unsafe { WinHttpAddRequestHeaders(request, &cache_control, WINHTTP_ADDREQ_FLAG_ADD) }
        .map_err(|_| FetchError::Network)?;
    unsafe { WinHttpSendRequest(request, None, None, 0, 0, 0) }.map_err(|_| FetchError::Network)?;
    unsafe { WinHttpReceiveResponse(request, std::ptr::null_mut()) }
        .map_err(|_| FetchError::Network)?;

    let mut status = 0u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let mut index = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut bytes,
            &mut index,
        )
    }
    .map_err(|_| FetchError::Network)?;
    let status = u16::try_from(status).map_err(|_| FetchError::Network)?;
    let remaining = header_value(request, "X-RateLimit-Remaining");
    selfupdate::classify_http(status, remaining.as_deref())?;

    let mut file = std::fs::File::create(dest).map_err(|_| FetchError::Save)?;
    let written = (|| -> Result<(), FetchError> {
        let mut buf = [0u8; 16 * 1024];
        loop {
            let mut n = 0u32;
            unsafe { WinHttpReadData(request, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n) }
                .map_err(|_| FetchError::Network)?;
            if n == 0 {
                break;
            }
            let n = n as usize;
            if n > buf.len() {
                return Err(FetchError::Network);
            }
            file.write_all(&buf[..n]).map_err(|_| FetchError::Save)?;
        }
        file.flush().map_err(|_| FetchError::Save)
    })();
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    written
}

/// `X-RateLimit-Remaining` when the response carries it.
fn header_value(request: *mut std::ffi::c_void, name: &str) -> Option<String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Networking::WinHttp::{WinHttpQueryHeaders, WINHTTP_QUERY_CUSTOM};
    let name = HSTRING::from(name);
    let mut buf = [0u16; 64];
    let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
    let mut index = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CUSTOM,
            PCWSTR(name.as_ptr()),
            Some(buf.as_mut_ptr().cast()),
            &mut bytes,
            &mut index,
        )
    }
    .ok()?;
    let n = (bytes as usize) / 2;
    let chars = buf.get(..n.min(buf.len()))?;
    let chars = chars.split(|c| *c == 0).next().unwrap_or(chars);
    Some(String::from_utf16_lossy(chars))
}

/// Fetches one dictionary and its checksum, checks and installs it.
fn update_one(
    dir: &std::path::Path,
    file_name: &str,
    url: &str,
    current: Option<(String, u32)>,
) -> Result<sanmi_settings::UpdateOutcome, String> {
    let part = dir.join(format!("{file_name}.part"));
    let sum_part = dir.join(format!("{file_name}.sha256.part"));
    let result = (|| {
        download(&format!("{url}.sha256"), &sum_part)
            .map_err(selfupdate::FetchError::download_message)?;
        download(url, &part).map_err(selfupdate::FetchError::download_message)?;
        let sum = std::fs::read_to_string(&sum_part).map_err(|e| e.to_string())?;
        let bytes = std::fs::read(&part).map_err(|e| e.to_string())?;
        let main = App::main_dictionary();
        sanmi_settings::apply_update_as(dir, file_name, &bytes, Some(&sum), current, main.as_ref())
    })();
    let _ = std::fs::remove_file(&part);
    let _ = std::fs::remove_file(&sum_part);
    result
}

/// 辞書を更新: SudachiDict's supplementary dictionary and the three parts of
/// sanmi-dict (Japanese, Chinese, English). A failure of one does not stop
/// the others; the message names each. An error only if both the Japanese
/// ones failed. A release of sanmi-dict from before the Chinese and English
/// parts existed has no such files: that is reported, not an error.
fn run_update(
    dir: &std::path::Path,
    current: Option<(String, u32)>,
    words_current: Option<(String, u32)>,
) -> Result<String, String> {
    use sanmi_engine::jaextra::{
        FILE_NAME, WORDS_EN_FILE_NAME, WORDS_FILE_NAME, WORDS_ZH_FILE_NAME,
    };
    use sanmi_settings::{
        format_version, UpdateOutcome, JA_EXTRA_URL, SANMI_DICT_EN_URL, SANMI_DICT_URL,
        SANMI_DICT_ZH_URL,
    };
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let describe = |label: &str, r: &Result<UpdateOutcome, String>| match r {
        Ok(UpdateOutcome::Installed(v, rev)) => format!(
            "{label}: 版 {} (rev {rev}) に更新しました.",
            format_version(v)
        ),
        Ok(UpdateOutcome::UpToDate(v)) => format!(
            "{label}: 最新です (公開されている版 {} は使用中のものより新しくありません).",
            format_version(v)
        ),
        Err(e) => format!("{label}: {e}"),
    };
    let describe_part = |label: &str, r: &Result<UpdateOutcome, String>| match r {
        Err(e) => format!(
            "{label}: 取得できませんでした (この版の sanmi-dict にはまだないのかもしれません: {e})."
        ),
        r => describe(label, r),
    };
    let current_of = |name: &str| {
        sanmi_settings::extra_status(&App::install_dir().join(name), &dir.join(name), None)
            .active_file()
            .map(|f| (f.version.clone(), f.rev))
    };
    let a = update_one(dir, FILE_NAME, JA_EXTRA_URL, current);
    let b = update_one(dir, WORDS_FILE_NAME, SANMI_DICT_URL, words_current);
    let c = update_one(
        dir,
        WORDS_ZH_FILE_NAME,
        SANMI_DICT_ZH_URL,
        current_of(WORDS_ZH_FILE_NAME),
    );
    let d = update_one(
        dir,
        WORDS_EN_FILE_NAME,
        SANMI_DICT_EN_URL,
        current_of(WORDS_EN_FILE_NAME),
    );
    let msg = format!(
        "{}\n{}\n{}\n{}",
        describe("追加辞書", &a),
        describe("sanmi-dict (日本語)", &b),
        describe_part("sanmi-dict (中国語)", &c),
        describe_part("sanmi-dict (英語)", &d)
    );
    if a.is_err() && b.is_err() {
        return Err(msg);
    }
    let changed = [&a, &b, &c, &d]
        .iter()
        .any(|r| matches!(r, Ok(UpdateOutcome::Installed(..))));
    Ok(if changed {
        format!("{msg}\n数秒で変換に使われます.")
    } else {
        msg
    })
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) && self.dirty() && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        self.capture(&ctx);

        egui::Panel::bottom("bottom").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let dirty = self.dirty();
                if ui
                    .add_enabled(
                        dirty,
                        egui::Button::new(RichText::new("保存").strong().size(16.0)),
                    )
                    .clicked()
                {
                    self.save();
                }
                if ui
                    .add_enabled(dirty, egui::Button::new("変更を取り消す"))
                    .clicked()
                {
                    self.model = self.original.clone();
                    self.status = None;
                }
                if ui
                    .button("全部初期値に戻す")
                    .on_hover_text("保存するまではファイルは変わりません")
                    .clicked()
                {
                    self.model = Model::defaults();
                }
                if ui.button("ファイルから読み直す").clicked() {
                    self.reload();
                }
                if ui.button("config.toml を開く").clicked() {
                    let _ = std::process::Command::new("notepad.exe")
                        .arg(&self.path)
                        .spawn();
                }
                if dirty {
                    ui.colored_label(ACCENT, "● 未保存の変更あり");
                }
            });
            if let Some((msg, err)) = &self.status {
                ui.colored_label(if *err { WARN } else { OK }, msg);
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("sanmi {VERSION}")).small());
                ui.label(RichText::new("·").small());
                ui.label(RichText::new(self.path.display().to_string()).small());
            });
            ui.add_space(4.0);
        });

        egui::Panel::left("nav").resizable(false).show(ui, |ui| {
            ui.add_space(8.0);
            for (s, label) in [
                (Section::Keys, "キー割り当て"),
                (Section::Layout, "ローマ字かな変換表"),
                (Section::Remap, "キー配列"),
                (Section::Display, "表示"),
                (Section::Punctuation, "句読点"),
                (Section::Dictionary, "ユーザー辞書"),
                (Section::Extra, "追加辞書"),
                (Section::About, "このアプリについて"),
            ] {
                ui.selectable_value(&mut self.section, s, RichText::new(label).size(17.0));
                ui.add_space(4.0);
            }
        });

        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(e) = &self.load_error {
                ui.colored_label(WARN, format!("⚠ {e}"));
                ui.colored_label(WARN, "初期値を表示しています. 保存すると失敗するので, ファイルを直してから「ファイルから読み直す」を押してください.");
                ui.separator();
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match self.section {
                Section::Keys => self.keys_ui(ui),
                Section::Layout => self.layout_ui(ui),
                Section::Remap => self.remap_ui(ui),
                Section::Display => self.display_ui(ui),
                Section::Punctuation => self.punctuation_ui(ui),
                Section::Dictionary => self.dictionary_ui(ui),
                Section::Extra => self.extra_ui(ui),
                Section::About => self.about_ui(ui),
            });
        });

        self.recording_modal(&ctx);
        self.close_modal(&ctx);
    }
}
