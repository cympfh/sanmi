//! The taskbar mode icon's context menu (labels and command ids).
//!
//! Platform-neutral so the wording is tested on Linux.

use crate::mode::Mode;

pub const CMD_TOGGLE: u32 = 1;
pub const CMD_MODE_JA: u32 = 2;
pub const CMD_MODE_ZH: u32 = 3;
pub const CMD_MODE_EN: u32 = 4;
pub const CMD_SETTINGS: u32 = 5;
pub const CMD_OPEN_CONFIG: u32 = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    Command {
        id: u32,
        label: String,
        checked: bool,
        grayed: bool,
    },
    Separator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    Toggle,
    SetMode(Mode),
    Settings,
    OpenConfig,
}

/// The on/off item: the verb follows the current state, and the configured
/// toggle key is named when there is one.
pub fn toggle_label(open: bool, toggle_key: Option<&str>) -> String {
    let verb = if open {
        "IME をオフにする"
    } else {
        "IME をオンにする"
    };
    match toggle_key {
        Some(key) => format!("{verb} ({key})"),
        None => verb.to_string(),
    }
}

pub fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Japanese => "あ  日本語 (Ctrl+J)",
        Mode::Chinese => "中  中国語 (Ctrl+K)",
        Mode::English => "A  英語 (Ctrl+E)",
    }
}

/// Right-click menu of the mode icon, in display order.
pub fn entries(open: bool, mode: Mode, toggle_key: Option<&str>, version: &str) -> Vec<MenuEntry> {
    let mut items = vec![
        MenuEntry::Command {
            id: CMD_TOGGLE,
            label: toggle_label(open, toggle_key),
            checked: false,
            grayed: false,
        },
        MenuEntry::Separator,
    ];
    for (m, id) in [
        (Mode::Japanese, CMD_MODE_JA),
        (Mode::Chinese, CMD_MODE_ZH),
        (Mode::English, CMD_MODE_EN),
    ] {
        items.push(MenuEntry::Command {
            id,
            label: mode_label(m).to_string(),
            checked: m == mode,
            grayed: false,
        });
    }
    items.push(MenuEntry::Separator);
    items.push(MenuEntry::Command {
        id: CMD_SETTINGS,
        label: "設定...".to_string(),
        checked: false,
        grayed: false,
    });
    items.push(MenuEntry::Command {
        id: CMD_OPEN_CONFIG,
        label: "config.toml を開く".to_string(),
        checked: false,
        grayed: false,
    });
    items.push(MenuEntry::Separator);
    items.push(MenuEntry::Command {
        id: 0,
        label: format!("sanmi {version}"),
        checked: false,
        grayed: true,
    });
    items
}

pub fn command(id: u32) -> Option<MenuCommand> {
    match id {
        CMD_TOGGLE => Some(MenuCommand::Toggle),
        CMD_MODE_JA => Some(MenuCommand::SetMode(Mode::Japanese)),
        CMD_MODE_ZH => Some(MenuCommand::SetMode(Mode::Chinese)),
        CMD_MODE_EN => Some(MenuCommand::SetMode(Mode::English)),
        CMD_SETTINGS => Some(MenuCommand::Settings),
        CMD_OPEN_CONFIG => Some(MenuCommand::OpenConfig),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                MenuEntry::Separator => "---".to_string(),
                MenuEntry::Command { label, .. } => label.clone(),
            })
            .collect()
    }

    #[test]
    fn toggle_verb_follows_state_and_names_the_key() {
        assert_eq!(
            toggle_label(true, Some("Ctrl+Space")),
            "IME をオフにする (Ctrl+Space)"
        );
        assert_eq!(toggle_label(false, Some("F13")), "IME をオンにする (F13)");
        assert_eq!(toggle_label(true, None), "IME をオフにする");
        assert_eq!(toggle_label(false, None), "IME をオンにする");
    }

    #[test]
    fn menu_order_checks_the_current_mode_and_greys_the_version() {
        let items = entries(true, Mode::Chinese, Some("Ctrl+Space"), "0.10.0+abc");
        assert_eq!(
            labels(&items),
            [
                "IME をオフにする (Ctrl+Space)",
                "---",
                "あ  日本語 (Ctrl+J)",
                "中  中国語 (Ctrl+K)",
                "A  英語 (Ctrl+E)",
                "---",
                "設定...",
                "config.toml を開く",
                "---",
                "sanmi 0.10.0+abc",
            ]
        );
        let modes: Vec<_> = items
            .iter()
            .filter_map(|e| match e {
                MenuEntry::Command {
                    id,
                    checked,
                    grayed,
                    ..
                } if (CMD_MODE_JA..=CMD_MODE_EN).contains(id) => Some((*id, *checked, *grayed)),
                _ => None,
            })
            .collect();
        assert_eq!(
            modes,
            [
                (CMD_MODE_JA, false, false),
                (CMD_MODE_ZH, true, false),
                (CMD_MODE_EN, false, false),
            ]
        );
        match items.last() {
            Some(MenuEntry::Command {
                id: 0,
                grayed: true,
                checked: false,
                ..
            }) => {}
            other => panic!("version line should be greyed and unselectable, got {other:?}"),
        }
        assert_eq!(command(CMD_TOGGLE), Some(MenuCommand::Toggle));
        assert_eq!(
            command(CMD_MODE_ZH),
            Some(MenuCommand::SetMode(Mode::Chinese))
        );
        assert_eq!(command(CMD_SETTINGS), Some(MenuCommand::Settings));
        assert_eq!(command(CMD_OPEN_CONFIG), Some(MenuCommand::OpenConfig));
        assert_eq!(command(0), None);
        assert_eq!(command(99), None);
    }

    #[test]
    fn off_menu_offers_turning_the_ime_on() {
        let items = entries(false, Mode::Japanese, None, "0.10.0");
        assert_eq!(labels(&items)[0], "IME をオンにする");
        assert!(matches!(
            &items[2],
            MenuEntry::Command {
                id: CMD_MODE_JA,
                checked: true,
                ..
            }
        ));
    }
}
