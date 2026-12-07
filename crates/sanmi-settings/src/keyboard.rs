//! The visual keyboard behind 「キーの置き換え」.
//!
//! Platform independent (tested on Linux): the key rows of a US keyboard and
//! of a US-layout HHKB, and the edits the screen makes to a language's remap
//! table (`[layout.<language>.remap]`, character -> character): swapping two
//! keys, assigning a character to a key, resetting.
//!
//! A key is named by the character it types without Shift (`q`, `;`, `1`);
//! with Shift it types [`shifted`] (`Q`, `:`, `!`). The remap table maps the
//! typed character to the character the language reads, so the two layers of
//! a key are two independent entries. The engine passes the Shift layer
//! through the same table, which is why a Shift entry works.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sanmi_engine::KanaTable;

/// A language's remap table: typed character -> character it reads as.
pub type Remap = BTreeMap<String, String>;

/// Which layer of the keys is shown or edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layer {
    #[default]
    Normal,
    Shift,
}

impl Layer {
    /// The character key `base` types on this layer.
    pub fn char_of(self, base: char) -> char {
        match self {
            Layer::Normal => base,
            Layer::Shift => shifted(base),
        }
    }
}

/// US-layout character of a key with Shift.
pub fn shifted(c: char) -> char {
    match c {
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        '`' => '~',
        c => c.to_ascii_uppercase(),
    }
}

/// Which keyboard shape to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KbLayout {
    /// Full-size US (ANSI) main block.
    #[default]
    Us,
    /// HHKB, US layout.
    Hhkb,
}

impl KbLayout {
    pub const ALL: [KbLayout; 2] = [KbLayout::Us, KbLayout::Hhkb];

    pub fn label(self) -> &'static str {
        match self {
            KbLayout::Us => "US 配列",
            KbLayout::Hhkb => "HHKB (US)",
        }
    }

    pub fn config_name(self) -> &'static str {
        match self {
            KbLayout::Us => "us",
            KbLayout::Hhkb => "hhkb",
        }
    }

    pub fn from_config_name(s: &str) -> Option<KbLayout> {
        KbLayout::ALL.into_iter().find(|l| l.config_name() == s)
    }
}

/// What a keycap is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapKind {
    /// A key that types a character (named by its unshifted character).
    Char(char),
    /// Any other key (Shift, Tab, Space ...): drawn, but not remappable.
    Fixed(&'static str),
}

/// One keycap placed on the keyboard, in key units (1 = a letter key).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cap {
    pub kind: CapKind,
    pub x: f32,
    pub w: f32,
}

/// Number of rows of both shapes.
pub const ROWS: usize = 5;

/// Width of both shapes in key units.
pub const WIDTH: f32 = 15.0;

enum Item {
    /// A character key of the given width.
    K(char, f32),
    /// Several 1-unit character keys.
    Run(&'static str),
    F(&'static str, f32),
    Gap(f32),
}

fn place(items: &[Item]) -> Vec<Cap> {
    let mut x = 0.0;
    let mut out = Vec::new();
    for it in items {
        match it {
            Item::K(c, w) => {
                out.push(Cap {
                    kind: CapKind::Char(*c),
                    x,
                    w: *w,
                });
                x += w;
            }
            Item::Run(s) => {
                for c in s.chars() {
                    out.push(Cap {
                        kind: CapKind::Char(c),
                        x,
                        w: 1.0,
                    });
                    x += 1.0;
                }
            }
            Item::F(name, w) => {
                out.push(Cap {
                    kind: CapKind::Fixed(name),
                    x,
                    w: *w,
                });
                x += w;
            }
            Item::Gap(w) => x += w,
        }
    }
    out
}

/// The rows of keycaps, top to bottom.
pub fn rows(layout: KbLayout) -> Vec<Vec<Cap>> {
    use Item::*;
    let rows: [Vec<Item>; ROWS] = match layout {
        KbLayout::Us => [
            vec![Run("`1234567890-="), F("Backspace", 2.0)],
            vec![F("Tab", 1.5), Run("qwertyuiop[]"), K('\\', 1.5)],
            vec![F("Caps", 1.75), Run("asdfghjkl;'"), F("Enter", 2.25)],
            vec![F("Shift", 2.25), Run("zxcvbnm,./"), F("Shift", 2.75)],
            vec![
                F("Ctrl", 1.25),
                F("Win", 1.25),
                F("Alt", 1.25),
                F("Space", 6.25),
                F("Alt", 1.25),
                F("Win", 1.25),
                F("Menu", 1.25),
                F("Ctrl", 1.25),
            ],
        ],
        KbLayout::Hhkb => [
            vec![F("Esc", 1.0), Run("1234567890-=\\`")],
            vec![F("Tab", 1.5), Run("qwertyuiop[]"), F("Back", 1.5)],
            vec![F("Ctrl", 1.75), Run("asdfghjkl;'"), F("Return", 2.25)],
            vec![
                F("Shift", 2.25),
                Run("zxcvbnm,./"),
                F("Shift", 1.75),
                F("Fn", 1.0),
            ],
            vec![
                Gap(2.0),
                F("◇", 1.0),
                F("Alt", 1.5),
                F("Space", 6.0),
                F("Alt", 1.5),
                F("◇", 1.0),
                Gap(2.0),
            ],
        ],
    };
    rows.iter().map(|r| place(r)).collect()
}

// --- editing the remap table -------------------------------------------------

fn one_char(s: &str) -> Option<char> {
    let mut it = s.chars();
    match (it.next(), it.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// The character typed character `c` is read as.
pub fn produced(map: &Remap, c: char) -> char {
    map.get(&c.to_string())
        .and_then(|s| one_char(s))
        .unwrap_or(c)
}

/// Whether `c` is read as something else.
pub fn is_changed(map: &Remap, c: char) -> bool {
    produced(map, c) != c
}

/// Whether `to` may be assigned to a key: one visible character.
pub fn assignable(to: char) -> bool {
    !to.is_control() && !to.is_whitespace()
}

/// Makes typed character `c` read as `to` (an entry equal to the key itself
/// is removed). Returns false, changing nothing, if `to` is not assignable.
pub fn assign(map: &mut Remap, c: char, to: char) -> bool {
    if !assignable(to) {
        return false;
    }
    if to == c {
        map.remove(&c.to_string());
    } else {
        map.insert(c.to_string(), to.to_string());
    }
    true
}

/// Back to the default for typed character `c`.
pub fn reset(map: &mut Remap, c: char) {
    map.remove(&c.to_string());
}

/// Swaps what typed characters `a` and `b` are read as.
pub fn swap(map: &mut Remap, a: char, b: char) {
    if a == b {
        return;
    }
    let (pa, pb) = (produced(map, a), produced(map, b));
    assign(map, a, pb);
    assign(map, b, pa);
}

/// Swaps keys `a` and `b` (named by their unshifted character) on `layer`,
/// or on both layers.
pub fn swap_keys(map: &mut Remap, a: char, b: char, layer: Layer, both: bool) {
    swap(map, layer.char_of(a), layer.char_of(b));
    if both {
        let other = match layer {
            Layer::Normal => Layer::Shift,
            Layer::Shift => Layer::Normal,
        };
        swap(map, other.char_of(a), other.char_of(b));
    }
}

/// How many keys of the keyboard are changed on `layer`.
pub fn changed_count(map: &Remap, layer: Layer) -> usize {
    all_keys()
        .filter(|&b| is_changed(map, layer.char_of(b)))
        .count()
}

/// Number of keys that type `to` on `layer` after the remap.
pub fn keys_producing(map: &Remap, layer: Layer, to: char) -> usize {
    all_keys()
        .filter(|&b| produced(map, layer.char_of(b)) == to)
        .count()
}

/// Every remappable key (unshifted characters, in a fixed order).
pub fn all_keys() -> impl Iterator<Item = char> {
    "`1234567890-=qwertyuiop[]\\asdfghjkl;'zxcvbnm,./".chars()
}

// --- what a key does in the kana table ---------------------------------------

/// What a typed character does in the Japanese kana table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KanaRole {
    /// The key alone gives this (gogyo `a` -> あ, `[` -> 「).
    Direct(String),
    /// The key starts a row, given by its first kana (gogyo `h` -> か).
    Row(String),
}

impl KanaRole {
    /// Short text for a keycap (`あ`, `か行`).
    pub fn label(&self) -> String {
        match self {
            KanaRole::Direct(s) => s.clone(),
            KanaRole::Row(s) => format!("{s}行"),
        }
    }
}

fn is_kana(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| matches!(c, '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}' | 'ー'))
}

/// The role of typed character `c` in `table`.
pub fn kana_role(table: &KanaTable, c: char) -> Option<KanaRole> {
    let key = c.to_string();
    if let Some(r) = table.rule(&key) {
        if r.next.is_empty() && !r.output.is_empty() {
            return Some(KanaRole::Direct(r.output.clone()));
        }
    }
    if !table.is_prefix(&key) {
        return None;
    }
    if let Some(r) = table.rule(&format!("{c}a")) {
        if is_kana(&r.output) && r.next.is_empty() {
            return Some(KanaRole::Row(r.output.clone()));
        }
    }
    table
        .reading_options(&key)
        .into_iter()
        .next()
        .map(KanaRole::Row)
}

// --- remembering the keyboard shape --------------------------------------------

/// `settings-ui.toml` next to the settings file: screen preferences that are
/// not IME settings (so `config.toml` stays as it is).
pub fn ui_state_path(config: &Path) -> PathBuf {
    config
        .parent()
        .unwrap_or(Path::new("."))
        .join("settings-ui.toml")
}

/// The remembered keyboard shape (US if unknown).
pub fn read_layout_pref(config: &Path) -> KbLayout {
    std::fs::read_to_string(ui_state_path(config))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| {
            t.get("keyboard")?
                .as_str()
                .and_then(KbLayout::from_config_name)
        })
        .unwrap_or_default()
}

/// Remembers the keyboard shape. Failing to write is harmless.
pub fn write_layout_pref(config: &Path, layout: KbLayout) {
    let path = ui_state_path(config);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(
        path,
        format!(
            "# Screen preferences of sanmi-settings (not IME settings).\nkeyboard = \"{}\"\n",
            layout.config_name()
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> Remap {
        pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn both_shapes_cover_every_printable_key_once() {
        for layout in KbLayout::ALL {
            let rows = rows(layout);
            assert_eq!(rows.len(), ROWS);
            let mut seen = Vec::new();
            for row in &rows {
                let mut x = 0.0;
                for cap in row {
                    assert!(cap.x >= x - 1e-4, "{layout:?}: caps overlap at {cap:?}");
                    x = cap.x + cap.w;
                    if let CapKind::Char(c) = cap.kind {
                        seen.push(c);
                        seen.push(shifted(c));
                    }
                }
                assert!(x <= WIDTH + 1e-4, "{layout:?}: row is {x} wide");
            }
            seen.sort();
            let mut all: Vec<char> = (0u8..=127)
                .map(char::from)
                .filter(char::is_ascii_graphic)
                .collect();
            all.sort();
            assert_eq!(seen, all, "{layout:?}");
        }
    }

    #[test]
    fn all_keys_match_the_shapes() {
        for layout in KbLayout::ALL {
            let mut from_rows: Vec<char> = rows(layout)
                .iter()
                .flatten()
                .filter_map(|c| match c.kind {
                    CapKind::Char(c) => Some(c),
                    _ => None,
                })
                .collect();
            let mut keys: Vec<char> = all_keys().collect();
            from_rows.sort();
            keys.sort();
            assert_eq!(from_rows, keys);
        }
    }

    #[test]
    fn swap_exchanges_and_swapping_back_restores() {
        let mut m = Remap::new();
        swap(&mut m, 'q', 'w');
        assert_eq!(m, map(&[("q", "w"), ("w", "q")]));
        assert_eq!(produced(&m, 'q'), 'w');
        assert!(is_changed(&m, 'w'));
        swap(&mut m, 'q', 'w');
        assert!(m.is_empty());
    }

    #[test]
    fn swap_moves_assignments_not_keys() {
        // q already reads as k. Swapping q with w gives w -> k, q -> w.
        let mut m = map(&[("q", "k")]);
        swap(&mut m, 'q', 'w');
        assert_eq!(produced(&m, 'q'), 'w');
        assert_eq!(produced(&m, 'w'), 'k');
        // Swapping with an unchanged key whose result equals ours: no-ops.
        let mut m = map(&[("q", "w")]);
        swap(&mut m, 'q', 'w');
        assert_eq!(produced(&m, 'q'), 'w');
        assert_eq!(produced(&m, 'w'), 'w');
        swap(&mut m, 'a', 'a');
        assert_eq!(m, map(&[("q", "w")]));
    }

    #[test]
    fn swap_keys_on_layers() {
        let mut m = Remap::new();
        swap_keys(&mut m, 'a', 'b', Layer::Normal, false);
        assert_eq!(m, map(&[("a", "b"), ("b", "a")]));
        let mut m = Remap::new();
        swap_keys(&mut m, 'a', 'b', Layer::Shift, false);
        assert_eq!(m, map(&[("A", "B"), ("B", "A")]));
        let mut m = Remap::new();
        swap_keys(&mut m, ';', 'p', Layer::Normal, true);
        assert_eq!(m, map(&[(";", "p"), ("p", ";"), (":", "P"), ("P", ":")]));
        assert_eq!(changed_count(&m, Layer::Normal), 2);
        assert_eq!(changed_count(&m, Layer::Shift), 2);
    }

    #[test]
    fn assign_and_reset() {
        let mut m = Remap::new();
        assert!(assign(&mut m, 'q', '\''));
        assert_eq!(m, map(&[("q", "'")]));
        assert_eq!(keys_producing(&m, Layer::Normal, '\''), 2);
        assert_eq!(keys_producing(&m, Layer::Normal, 'q'), 0);
        // Assigning the key's own character removes the entry.
        assert!(assign(&mut m, 'q', 'q'));
        assert!(m.is_empty());
        // Not assignable: nothing changes.
        assert!(!assign(&mut m, 'q', ' '));
        assert!(!assign(&mut m, 'q', '\n'));
        assert!(m.is_empty());
        // Any visible character, kana included.
        assert!(assign(&mut m, 'q', 'あ'));
        assert_eq!(produced(&m, 'q'), 'あ');
        reset(&mut m, 'q');
        assert!(m.is_empty());
        reset(&mut m, 'q');
    }

    #[test]
    fn broken_entries_read_as_unchanged_and_survive() {
        let mut m = map(&[("q", "ab"), ("ab", "c")]);
        assert_eq!(produced(&m, 'q'), 'q');
        swap(&mut m, 'a', 'b');
        assert_eq!(m.get("ab").map(String::as_str), Some("c"));
    }

    #[test]
    fn kana_roles_from_the_tables() {
        let g = KanaTable::gogyo();
        assert_eq!(kana_role(&g, 'a'), Some(KanaRole::Direct("あ".into())));
        assert_eq!(kana_role(&g, 'h'), Some(KanaRole::Row("か".into())));
        assert_eq!(kana_role(&g, 'h').unwrap().label(), "か行");
        assert_eq!(kana_role(&g, '-'), Some(KanaRole::Direct("ー".into())));
        // Brackets are typed as they are (conversion candidates).
        assert_eq!(kana_role(&g, '['), None);
        assert_eq!(kana_role(&g, '5'), None);
        let r = KanaTable::romaji();
        assert_eq!(kana_role(&r, 'a'), Some(KanaRole::Direct("あ".into())));
        assert_eq!(kana_role(&r, 'k'), Some(KanaRole::Row("か".into())));
    }

    #[test]
    fn remapped_roles_follow_the_produced_character() {
        // On the gogyo table, q read as h gives the か row.
        let g = KanaTable::gogyo();
        let m = map(&[("q", "h")]);
        assert_eq!(
            kana_role(&g, produced(&m, 'q')),
            Some(KanaRole::Row("か".into()))
        );
    }

    #[test]
    fn layout_preference_round_trip() {
        let dir = std::env::temp_dir().join(format!("sanmi-kbd-pref-{}", std::process::id()));
        let cfg = dir.join("config.toml");
        assert_eq!(read_layout_pref(&cfg), KbLayout::Us);
        write_layout_pref(&cfg, KbLayout::Hhkb);
        assert_eq!(read_layout_pref(&cfg), KbLayout::Hhkb);
        write_layout_pref(&cfg, KbLayout::Us);
        assert_eq!(read_layout_pref(&cfg), KbLayout::Us);
        std::fs::write(ui_state_path(&cfg), "keyboard = 3").unwrap();
        assert_eq!(read_layout_pref(&cfg), KbLayout::Us);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Edits made on the keyboard reach config.toml in the existing format,
    /// leave the rest of the file alone, and load in the IME.
    #[test]
    fn edits_save_to_the_remap_table() {
        let text = "# mine\n[layout.japanese.remap]\nq = \"'\"\n";
        let old = crate::Model::from_toml(text).unwrap();
        let mut new = old.clone();
        let m = new.remap.get_mut("japanese").unwrap();
        swap_keys(m, 'a', 's', Layer::Normal, true);
        reset(m, 'q');
        let m = new.remap.get_mut("chinese").unwrap();
        assign(m, ';', 'p');
        let out = crate::apply(text, &old, &new).unwrap();
        assert!(out.starts_with("# mine\n"));
        assert!(!out.contains("q = "), "{out}");
        assert_eq!(crate::Model::from_toml(&out).unwrap(), new);
        let cfg = sanmi_engine::Config::from_toml_str(&out, std::path::Path::new(".")).unwrap();
        assert_eq!(cfg.layouts.japanese.keymap.get('a'), 's');
        assert_eq!(cfg.layouts.japanese.keymap.get('S'), 'A');
        assert_eq!(cfg.layouts.japanese.keymap.get('q'), 'q');
        assert_eq!(cfg.layouts.chinese.keymap.get(';'), 'p');
        // Quote-like keys are written as valid TOML keys.
        let mut quoted = new.clone();
        swap_keys(
            quoted.remap.get_mut("english").unwrap(),
            '\'',
            '"',
            Layer::Normal,
            false,
        );
        let out = crate::apply(&out, &new, &quoted).unwrap();
        let cfg = sanmi_engine::Config::from_toml_str(&out, std::path::Path::new(".")).unwrap();
        assert_eq!(cfg.layouts.english.keymap.get('\''), '"');
        assert_eq!(cfg.layouts.english.keymap.get('"'), '\'');
    }
}
