//! The keyboard model of 「キーの置き換え」 (egui). The editing rules are in
//! `sanmi_settings::keyboard` (tested there); this file draws and handles
//! the mouse.
//!
//! Colors are fixed (a dark case with light keycaps) so the keyboard reads
//! the same on a light or a dark theme.

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, LayerId, Order, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Vec2,
};
use sanmi_engine::KanaTable;
use sanmi_settings::keyboard::{
    self as kb, CapKind, KanaRole, KbLayout, Layer, Remap, ROWS, WIDTH,
};

const CASE: Color32 = Color32::from_rgb(0x23, 0x27, 0x2e);
const KEY: Color32 = Color32::from_rgb(0xee, 0xf1, 0xf5);
const KEY_HOVER: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
const KEY_CHANGED: Color32 = Color32::from_rgb(0xf6, 0xb9, 0x3b);
const KEY_FIXED: Color32 = Color32::from_rgb(0x3b, 0x42, 0x4d);
const TEXT: Color32 = Color32::from_rgb(0x14, 0x18, 0x1d);
const TEXT_DIM: Color32 = Color32::from_rgb(0x4b, 0x53, 0x5e);
const TEXT_FIXED: Color32 = Color32::from_rgb(0xd4, 0xda, 0xe2);
const KANA: Color32 = Color32::from_rgb(0x0b, 0x54, 0x75);
const SELECTED: Color32 = Color32::from_rgb(0x2f, 0x8c, 0xff);
const DROP: Color32 = Color32::from_rgb(0x1f, 0xb8, 0x5a);
const DUP: Color32 = Color32::from_rgb(0xc2, 0x2f, 0x1f);

const EDIT_ID: &str = "sanmi-kbd-edit";

pub struct KeyboardEditor {
    config_path: PathBuf,
    layout: KbLayout,
    layer: Layer,
    /// A swap moves both layers (Shift too).
    both: bool,
    selected: Option<char>,
    edit: String,
    drag: Option<char>,
    /// The Japanese kana table in use (spec, table).
    table: Option<(String, Option<KanaTable>)>,
    /// Where the keys were drawn last frame (for the tests).
    #[cfg(test)]
    rects: Vec<(char, Rect)>,
}

impl KeyboardEditor {
    pub fn new(config_path: PathBuf) -> Self {
        KeyboardEditor {
            layout: kb::read_layout_pref(&config_path),
            config_path,
            layer: Layer::Normal,
            both: true,
            selected: None,
            edit: String::new(),
            drag: None,
            table: None,
            #[cfg(test)]
            rects: Vec::new(),
        }
    }

    fn kana_table(&mut self, spec: &str) -> Option<&KanaTable> {
        if self.table.as_ref().map(|(s, _)| s.as_str()) != Some(spec) {
            let dir: &Path = self.config_path.parent().unwrap_or(Path::new("."));
            let t = sanmi_engine::config::load_table(spec, dir).ok();
            self.table = Some((spec.to_string(), t));
        }
        self.table.as_ref().and_then(|(_, t)| t.as_ref())
    }

    /// Draws the editor for one language. `table_spec` is `Some` for
    /// Japanese (the kana table, to show what each key does).
    pub fn show(&mut self, ui: &mut egui::Ui, map: &mut Remap, table_spec: Option<&str>) {
        let table = table_spec.and_then(|s| self.kana_table(s)).cloned();
        self.controls(ui, map);
        ui.add_space(4.0);
        self.keyboard(ui, map, table.as_ref());
        ui.add_space(4.0);
        self.legend(ui, table.is_some());
        ui.add_space(4.0);
        self.selection_panel(ui, map, table.as_ref());
    }

    fn controls(&mut self, ui: &mut egui::Ui, map: &mut Remap) {
        ui.horizontal(|ui| {
            for l in [Layer::Normal, Layer::Shift] {
                let text = match l {
                    Layer::Normal => "通常",
                    Layer::Shift => "Shift を押しながら",
                };
                ui.selectable_value(&mut self.layer, l, RichText::new(text).size(16.0));
            }
            ui.separator();
            let before = self.layout;
            for l in KbLayout::ALL {
                ui.selectable_value(&mut self.layout, l, l.label());
            }
            if self.layout != before {
                kb::write_layout_pref(&self.config_path, self.layout);
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.both, "入れ替えは Shift 側もいっしょに");
            ui.separator();
            let n = kb::changed_count(map, Layer::Normal);
            let s = kb::changed_count(map, Layer::Shift);
            ui.label(format!("変えたキー: 通常 {n} 個, Shift {s} 個"));
            if ui
                .add_enabled(!map.is_empty(), egui::Button::new("全部元に戻す"))
                .clicked()
            {
                map.clear();
            }
        });
    }

    fn keyboard(&mut self, ui: &mut egui::Ui, map: &mut Remap, table: Option<&KanaTable>) {
        let rows = kb::rows(self.layout);
        let pad = 10.0;
        let u = ((ui.available_width() - 2.0 * pad) / WIDTH).clamp(30.0, 52.0);
        let size = Vec2::new(WIDTH * u + 2.0 * pad, ROWS as f32 * u + 2.0 * pad);
        let (outer, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(outer, 10.0, CASE);
        let layer = self.layer;

        // Interact first (so a swap shows in this frame's drawing).
        struct Slot {
            base: char,
            rect: Rect,
            resp: egui::Response,
        }
        let mut slots: Vec<Slot> = Vec::new();
        let mut fixed: Vec<(Rect, &'static str)> = Vec::new();
        for (ri, row) in rows.iter().enumerate() {
            for cap in row {
                let min = outer.min + Vec2::new(pad + cap.x * u, pad + ri as f32 * u);
                let rect = Rect::from_min_size(min, Vec2::new(cap.w * u - 3.0, u - 3.0));
                match cap.kind {
                    CapKind::Char(base) => {
                        let id = egui::Id::unique(("kbd-key", base));
                        let resp = ui.interact(rect, id, Sense::click_and_drag());
                        slots.push(Slot { base, rect, resp });
                    }
                    CapKind::Fixed(name) => fixed.push((rect, name)),
                }
            }
        }
        #[cfg(test)]
        {
            self.rects = slots.iter().map(|s| (s.base, s.rect)).collect();
        }
        let pointer = ui.input(|i| i.pointer.latest_pos());
        for s in &slots {
            if s.resp.drag_started() {
                self.drag = Some(s.base);
            }
            if s.resp.clicked() {
                self.selected = Some(s.base);
            }
        }
        let target = |p: Option<Pos2>| -> Option<char> {
            let p = p?;
            slots.iter().find(|s| s.rect.contains(p)).map(|s| s.base)
        };
        let mut dropped = None;
        if let Some(src) = self.drag {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if ui.input(|i| i.pointer.any_released()) {
                dropped = target(pointer).filter(|&t| t != src).map(|t| (src, t));
                self.drag = None;
            } else if !ui.input(|i| i.pointer.any_down()) {
                self.drag = None;
            }
        }
        if let Some((a, b)) = dropped {
            kb::swap_keys(map, a, b, layer, self.both);
            self.selected = Some(b);
        }
        let drop_target = self
            .drag
            .and_then(|src| target(pointer).filter(|&t| t != src));

        let painter = ui.painter_at(outer);
        for (rect, name) in &fixed {
            painter.rect_filled(*rect, 5.0, KEY_FIXED);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                *name,
                FontId::proportional(11.0),
                TEXT_FIXED,
            );
        }
        for s in &slots {
            let c = layer.char_of(s.base);
            let p = kb::produced(map, c);
            let changed = p != c;
            let hovered = s.resp.hovered() && self.drag.is_none();
            let dragging_this = self.drag == Some(s.base);
            let fill = if changed {
                KEY_CHANGED
            } else if hovered {
                KEY_HOVER
            } else {
                KEY
            };
            painter.rect_filled(s.rect, 5.0, fill);
            if dragging_this {
                painter.rect_filled(s.rect, 5.0, Color32::from_black_alpha(90));
            }
            let dup = kb::keys_producing(map, layer, p) > 1;
            if dup {
                // A small red mark: another key types the same character.
                painter.circle_filled(s.rect.right_top() + Vec2::new(-7.0, 7.0), 4.0, DUP);
            }
            let role = table.and_then(|t| kb::kana_role(t, p));
            let big_y = match (role.is_some(), changed) {
                (true, _) => -0.06,
                (false, true) => 0.08,
                _ => 0.0,
            };
            painter.text(
                s.rect.center() + Vec2::new(0.0, big_y * u),
                Align2::CENTER_CENTER,
                p,
                FontId::monospace(u * 0.42),
                TEXT,
            );
            if changed {
                painter.text(
                    s.rect.left_top() + Vec2::new(5.0, 3.0),
                    Align2::LEFT_TOP,
                    format!("{c}→"),
                    FontId::proportional(11.5),
                    TEXT_DIM,
                );
            }
            if let Some(r) = role {
                painter.text(
                    s.rect.right_bottom() + Vec2::new(-4.0, -2.0),
                    Align2::RIGHT_BOTTOM,
                    r.label(),
                    FontId::proportional(12.0),
                    KANA,
                );
            }
            if drop_target == Some(s.base) {
                painter.rect_stroke(s.rect, 5.0, Stroke::new(3.0, DROP), StrokeKind::Inside);
            } else if self.selected == Some(s.base) {
                painter.rect_stroke(s.rect, 5.0, Stroke::new(3.0, SELECTED), StrokeKind::Inside);
            }
        }
        // The key being dragged follows the pointer.
        if let (Some(src), Some(pos)) = (self.drag, pointer) {
            let p = kb::produced(map, layer.char_of(src));
            let ghost = Rect::from_center_size(pos, Vec2::splat(u - 3.0));
            let lp = ui.ctx().layer_painter(LayerId::new(
                Order::Tooltip,
                egui::Id::unique("sanmi-kbd-ghost"),
            ));
            lp.rect_filled(ghost, 5.0, KEY_CHANGED);
            lp.rect_stroke(ghost, 5.0, Stroke::new(2.0, TEXT), StrokeKind::Inside);
            lp.text(
                ghost.center(),
                Align2::CENTER_CENTER,
                p,
                FontId::monospace(u * 0.42),
                TEXT,
            );
        }
        // Tooltips (after painting; not while dragging).
        if self.drag.is_none() {
            for s in slots {
                let c = layer.char_of(s.base);
                let p = kb::produced(map, c);
                let text = if p == c {
                    format!("{c} キー: そのまま {c}\nクリックで書き換え, ドラッグで入れ替え")
                } else {
                    format!("{c} キー → {p}\nクリックで書き換え, ドラッグで入れ替え")
                };
                s.resp.on_hover_text(text);
            }
        }
    }

    fn legend(&self, ui: &mut egui::Ui, japanese: bool) {
        ui.horizontal_wrapped(|ui| {
            let swatch = |ui: &mut egui::Ui, color: Color32, text: &str| {
                let (r, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
                ui.painter().rect_filled(r, 3.0, color);
                ui.painter().rect_stroke(
                    r,
                    3.0,
                    Stroke::new(1.0, Color32::GRAY),
                    StrokeKind::Inside,
                );
                ui.label(text);
            };
            swatch(ui, KEY_CHANGED, "変えたキー (左上の小さい字が本来の字)");
            swatch(ui, DUP, "同じ字を出すキーが他にもある");
            if japanese {
                ui.colored_label(KANA, "右下: かなテーブルでの働き (か行 = その行の子音)");
            }
        });
    }

    fn selection_panel(&mut self, ui: &mut egui::Ui, map: &mut Remap, table: Option<&KanaTable>) {
        let Some(base) = self.selected else {
            ui.label("キーをクリックすると、出る文字を直接書き換えられます. キーを別のキーへドラッグすると入れ替わります.");
            return;
        };
        let layer = self.layer;
        let c = layer.char_of(base);
        let p = kb::produced(map, c);
        let edit_id = egui::Id::unique(EDIT_ID);
        if !ui.memory(|m| m.has_focus(edit_id)) {
            self.edit = p.to_string();
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("選んだキー:").strong());
            ui.label(RichText::new(c.to_string()).monospace().size(18.0));
            ui.label("→ 出る文字:");
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.edit)
                    .id(edit_id)
                    .desired_width(40.0)
                    .font(egui::TextStyle::Monospace),
            );
            if r.changed() {
                if let Some(ch) = self.edit.chars().last() {
                    kb::assign(map, c, ch);
                }
                self.edit = kb::produced(map, c).to_string();
            }
            if ui
                .add_enabled(p != c, egui::Button::new("このキーを元に戻す"))
                .clicked()
            {
                kb::reset(map, c);
                ui.memory_mut(|m| m.surrender_focus(edit_id));
            }
        });
        let mut notes = Vec::new();
        if let Some(role) = table.and_then(|t| kb::kana_role(t, p)) {
            notes.push(match role {
                KanaRole::Direct(s) => format!("かな: {s}"),
                KanaRole::Row(s) => format!("かな: {s}行の子音"),
            });
        }
        let n = kb::keys_producing(map, layer, p);
        if n > 1 {
            notes.push(format!("{p} を出すキーが {n} 個あります"));
        }
        if !notes.is_empty() {
            ui.label(notes.join(" / "));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the editor in a headless egui context, one frame per input.
    struct Harness {
        ctx: egui::Context,
        editor: KeyboardEditor,
        map: Remap,
        time: f64,
    }

    impl Harness {
        fn new(map: Remap) -> Self {
            let dir = std::env::temp_dir().join(format!("sanmi-kbd-ui-{}", std::process::id()));
            let mut h = Harness {
                ctx: egui::Context::default(),
                editor: KeyboardEditor::new(dir.join("config.toml")),
                map,
                time: 0.0,
            };
            h.frame(vec![]);
            h
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let (editor, map) = (&mut self.editor, &mut self.map);
            let mut out = self.ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| editor.show(ui, map, None));
            });
            // Nothing paints these frames; the texture updates are dropped.
            out.textures_delta.clear();
        }

        fn center(&self, key: char) -> Pos2 {
            self.editor
                .rects
                .iter()
                .find(|(c, _)| *c == key)
                .map(|(_, r)| r.center())
                .unwrap()
        }

        fn button(&mut self, pos: Pos2, pressed: bool) {
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }

        fn mv(&mut self, pos: Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
        }

        fn drag(&mut self, from: char, to: char) {
            let (a, b) = (self.center(from), self.center(to));
            self.mv(a);
            self.button(a, true);
            self.mv(a + Vec2::new(4.0, 0.0));
            self.mv((a + b.to_vec2()) * 0.5);
            self.mv(b);
            self.frame(vec![]);
            self.button(b, false);
            self.frame(vec![]);
        }

        fn click(&mut self, key: char) {
            let p = self.center(key);
            self.mv(p);
            self.button(p, true);
            self.button(p, false);
            self.frame(vec![]);
        }
    }

    #[test]
    fn dragging_a_key_onto_another_swaps_them() {
        let mut h = Harness::new(Remap::new());
        h.drag('a', 's');
        // Both layers by default.
        assert_eq!(kb::produced(&h.map, 'a'), 's');
        assert_eq!(kb::produced(&h.map, 's'), 'a');
        assert_eq!(kb::produced(&h.map, 'A'), 'S');
        assert_eq!(kb::produced(&h.map, 'S'), 'A');
        assert_eq!(h.map.len(), 4);
        // Dragging them back restores the default.
        h.drag('s', 'a');
        assert!(h.map.is_empty(), "{:?}", h.map);
    }

    #[test]
    fn dragging_swaps_only_the_shown_layer_when_asked() {
        let mut h = Harness::new(Remap::new());
        h.editor.both = false;
        h.editor.layer = Layer::Shift;
        h.frame(vec![]);
        h.drag('q', 'w');
        assert_eq!(kb::produced(&h.map, 'Q'), 'W');
        assert_eq!(kb::produced(&h.map, 'q'), 'q');
        assert_eq!(h.map.len(), 2);
    }

    #[test]
    fn dropping_on_nothing_or_on_itself_changes_nothing() {
        let mut h = Harness::new(Remap::new());
        let a = h.center('a');
        h.mv(a);
        h.button(a, true);
        h.mv(a + Vec2::new(10.0, 0.0));
        h.mv(Pos2::new(5.0, 650.0));
        h.button(Pos2::new(5.0, 650.0), false);
        h.frame(vec![]);
        assert!(h.map.is_empty());
        assert!(h.editor.drag.is_none());
        h.drag('a', 'a');
        assert!(h.map.is_empty());
    }

    #[test]
    fn clicking_selects_without_changing() {
        let mut h = Harness::new(Remap::new());
        h.click('k');
        assert_eq!(h.editor.selected, Some('k'));
        assert!(h.map.is_empty());
        assert!(h.editor.drag.is_none());
    }
}
