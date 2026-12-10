//! The balloon shown by the text caret for half a second when the IME is
//! turned on or off (like Google Japanese Input): 「三」 for on, 「A」 for
//! off.
//!
//! This module holds the platform-neutral part (the text, and where the
//! balloon goes) so it can be tested on any OS. The window itself is
//! `togglewin.rs`.

use crate::anchor::Area;

/// The default display time, in milliseconds (`[ui] toggle_indicator_ms`).
pub const DEFAULT_MS: i64 = 500;

/// How long a shown balloon stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stay {
    /// Hide after this many milliseconds.
    Timed(u32),
    /// Hide on the next key the IME sees.
    UntilKey,
}

/// What the settings ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// `toggle_indicator = false`: no balloon.
    Never,
    Show(Stay),
}

/// Combines `[ui] toggle_indicator` and `[ui] toggle_indicator_ms`. The
/// balloon is off only when the boolean is false. A positive `ms` is the
/// display time; 0 or any negative value means "until the next key". A time
/// too large for the window timer is cut to its maximum.
pub fn show(enabled: bool, ms: i64) -> Show {
    if !enabled {
        return Show::Never;
    }
    if ms <= 0 {
        return Show::Show(Stay::UntilKey);
    }
    Show::Show(Stay::Timed(u32::try_from(ms).unwrap_or(u32::MAX)))
}

/// The balloon's text for the new state.
pub fn text(open: bool) -> &'static str {
    if open {
        "三"
    } else {
        "A"
    }
}

/// What the balloon is placed against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The text caret (a rectangle, maybe zero-width), in screen
    /// coordinates.
    Caret(Area),
    /// No caret is known: the client area of the foreground window.
    Window(Area),
}

/// Picks the target: the caret TSF reports (`ITfContextView::GetTextExt`
/// at the selection), else the GUI thread's caret, else the foreground
/// window. Never the mouse. `None` when nothing is usable.
pub fn pick_target(
    tsf_caret: Option<Area>,
    gui_caret: Option<Area>,
    window: Option<Area>,
) -> Option<Target> {
    tsf_caret
        .filter(Area::is_usable)
        .or_else(|| gui_caret.filter(Area::is_usable))
        .map(Target::Caret)
        .or_else(|| window.filter(Area::is_usable).map(Target::Window))
}

/// The top-left corner of a `w` x `h` balloon.
///
/// By a caret: just below it and to its right, so the typed text stays
/// visible; above the caret when there is no room below. In a window: near
/// the bottom-left of its client area. Always kept inside `work` (the
/// monitor's work area). `margin` is the gap in pixels.
pub fn place(target: Target, w: i32, h: i32, work: Area, margin: i32) -> (i32, i32) {
    let (x, y) = match target {
        Target::Caret(c) => {
            let x = c.right + margin;
            let below = c.bottom + margin;
            let y = if below + h > work.bottom {
                c.top - h - margin
            } else {
                below
            };
            (x, y)
        }
        Target::Window(win) => (win.left + margin * 2, win.bottom - h - margin * 2),
    };
    (
        x.min(work.right - w).max(work.left),
        y.min(work.bottom - h).max(work.top),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: i32, top: i32, right: i32, bottom: i32) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    const WORK: Area = Area {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };

    #[test]
    fn text_follows_the_new_state() {
        assert_eq!(text(true), "三");
        assert_eq!(text(false), "A");
        assert_eq!(DEFAULT_MS, 500);
    }

    #[test]
    fn the_boolean_alone_decides_whether_it_is_shown() {
        for ms in [-100, -1, 0, 1, 500, 100_000] {
            assert_eq!(show(false, ms), Show::Never, "{ms}");
        }
    }

    #[test]
    fn positive_ms_is_the_display_time() {
        assert_eq!(show(true, 500), Show::Show(Stay::Timed(500)));
        assert_eq!(show(true, 1), Show::Show(Stay::Timed(1)));
        assert_eq!(show(true, 2500), Show::Show(Stay::Timed(2500)));
        // Larger than the timer can take.
        assert_eq!(show(true, i64::MAX), Show::Show(Stay::Timed(u32::MAX)));
    }

    #[test]
    fn zero_and_negative_ms_stay_until_the_next_key() {
        for ms in [0, -1, -2, i64::MIN] {
            assert_eq!(show(true, ms), Show::Show(Stay::UntilKey), "{ms}");
        }
    }

    #[test]
    fn below_and_to_the_right_of_the_caret() {
        let caret = area(300, 400, 300, 420);
        let (x, y) = place(Target::Caret(caret), 30, 28, WORK, 4);
        assert_eq!((x, y), (304, 424));
        // Does not cover the caret's line.
        assert!(y >= caret.bottom);
        // A rectangle with width: right of its right edge.
        let (x, _) = place(Target::Caret(area(300, 400, 340, 420)), 30, 28, WORK, 4);
        assert_eq!(x, 344);
    }

    #[test]
    fn flips_above_when_there_is_no_room_below() {
        let caret = area(300, 1010, 300, 1030);
        let (x, y) = place(Target::Caret(caret), 30, 28, WORK, 4);
        assert_eq!(x, 304);
        assert_eq!(y, 1010 - 28 - 4);
        assert!(y + 28 <= caret.top);
        // Exactly fitting below stays below.
        let (_, y) = place(Target::Caret(area(0, 988, 0, 1008)), 30, 28, WORK, 4);
        assert_eq!(y, 1012);
        assert_eq!(y + 28, WORK.bottom);
        let (_, y) = place(Target::Caret(area(0, 989, 0, 1009)), 30, 28, WORK, 4);
        assert_eq!(y, 989 - 28 - 4);
    }

    #[test]
    fn stays_inside_the_work_area() {
        // Right edge.
        let (x, _) = place(Target::Caret(area(1915, 100, 1915, 120)), 30, 28, WORK, 4);
        assert_eq!(x, 1920 - 30);
        // Left edge (a monitor left of the origin).
        let work = area(-1920, 0, 0, 1040);
        let (x, _) = place(Target::Caret(area(-2100, 100, -2100, 120)), 30, 28, work, 4);
        assert_eq!(x, -1920);
        // Flipping above cannot leave through the top.
        let (_, y) = place(Target::Caret(area(0, 5, 0, 1035)), 30, 28, WORK, 4);
        assert_eq!(y, 0);
        // A work area smaller than the balloon does not panic.
        let tiny = area(10, 10, 20, 20);
        let (x, y) = place(Target::Caret(area(12, 12, 12, 14)), 30, 28, tiny, 4);
        assert_eq!((x, y), (10, 10));
    }

    #[test]
    fn without_a_caret_it_goes_to_the_windows_bottom_left() {
        let win = area(100, 100, 900, 700);
        let (x, y) = place(Target::Window(win), 30, 28, WORK, 4);
        assert_eq!((x, y), (108, 700 - 28 - 8));
        assert!(x >= win.left && y + 28 <= win.bottom);
        // A window taller than the monitor still ends up on it.
        let (_, y) = place(Target::Window(area(0, 0, 800, 2000)), 30, 28, WORK, 4);
        assert_eq!(y, 1040 - 28);
    }

    #[test]
    fn target_prefers_tsf_then_gui_caret_then_window() {
        let tsf = area(10, 10, 10, 30);
        let gui = area(50, 50, 50, 70);
        let win = area(0, 0, 800, 600);
        assert_eq!(
            pick_target(Some(tsf), Some(gui), Some(win)),
            Some(Target::Caret(tsf))
        );
        assert_eq!(
            pick_target(None, Some(gui), Some(win)),
            Some(Target::Caret(gui))
        );
        assert_eq!(
            pick_target(None, None, Some(win)),
            Some(Target::Window(win))
        );
        assert_eq!(pick_target(None, None, None), None);
    }

    #[test]
    fn an_all_zero_answer_counts_as_no_caret() {
        // Some applications answer GetTextExt with an empty rectangle.
        let zero = area(0, 0, 0, 0);
        let gui = area(50, 50, 50, 70);
        assert_eq!(
            pick_target(Some(zero), Some(gui), None),
            Some(Target::Caret(gui))
        );
        let win = area(0, 0, 800, 600);
        assert_eq!(
            pick_target(Some(zero), Some(zero), Some(win)),
            Some(Target::Window(win))
        );
        assert_eq!(pick_target(Some(zero), None, Some(zero)), None);
    }
}

/// Virtual-key codes that are mouse buttons (not "a key").
const MOUSE_VKS: [usize; 5] = [0x01, 0x02, 0x04, 0x05, 0x06];

/// The keys that are down, by virtual-key code. Index 0 is unused.
pub type KeyState = [bool; 256];

/// Watches for the next key while a balloon that stays "until the next key"
/// is shown, by polling the keyboard state. Used because TSF does not always
/// tell the IME about keys (for one, while the keyboard is closed).
///
/// The keys that were down when the balloon appeared (the toggle chord,
/// Ctrl+Space, say) do not count, and neither does letting them go. A key
/// counts once it is down after having been up.
#[derive(Debug)]
pub struct KeyWatch {
    /// Keys that were down at the last look and have not been released.
    held: KeyState,
}

impl KeyWatch {
    /// Starts watching; `now` is the keyboard state at that moment.
    pub fn start(now: &KeyState) -> Self {
        KeyWatch { held: *now }
    }

    /// Looks at the keyboard again. `true` when a key that was not held is
    /// down now.
    pub fn poll(&mut self, now: &KeyState) -> bool {
        let mut pressed = false;
        for vk in 1..256 {
            if MOUSE_VKS.contains(&vk) {
                continue;
            }
            if now[vk] {
                if !self.held[vk] {
                    pressed = true;
                }
                self.held[vk] = true;
            } else {
                // Released: a later press of the same key is a new key.
                self.held[vk] = false;
            }
        }
        pressed
    }
}

#[cfg(test)]
mod key_watch_tests {
    use super::*;

    const CTRL: usize = 0x11;
    const SPACE: usize = 0x20;
    const LCTRL: usize = 0xA2;
    const A: usize = 0x41;
    const LBUTTON: usize = 0x01;

    fn down(keys: &[usize]) -> KeyState {
        let mut s = [false; 256];
        for k in keys {
            s[*k] = true;
        }
        s
    }

    #[test]
    fn the_toggle_chord_and_its_release_do_not_count() {
        // Shown while Ctrl+Space is held.
        let mut w = KeyWatch::start(&down(&[CTRL, LCTRL, SPACE]));
        assert!(!w.poll(&down(&[CTRL, LCTRL, SPACE])));
        // Space released, Ctrl still held.
        assert!(!w.poll(&down(&[CTRL, LCTRL])));
        // Everything released.
        assert!(!w.poll(&down(&[])));
        // Nothing pressed.
        assert!(!w.poll(&down(&[])));
    }

    #[test]
    fn the_next_key_counts() {
        let mut w = KeyWatch::start(&down(&[CTRL, SPACE]));
        assert!(!w.poll(&down(&[CTRL])));
        assert!(w.poll(&down(&[CTRL, A])));
    }

    #[test]
    fn a_key_pressed_after_the_chord_is_released_counts() {
        let mut w = KeyWatch::start(&down(&[CTRL, SPACE]));
        assert!(!w.poll(&down(&[])));
        assert!(w.poll(&down(&[A])));
    }

    #[test]
    fn pressing_the_toggle_chord_again_counts_as_a_key() {
        let mut w = KeyWatch::start(&down(&[CTRL, SPACE]));
        assert!(!w.poll(&down(&[])));
        assert!(w.poll(&down(&[CTRL])));
    }

    #[test]
    fn a_key_held_from_before_counts_again_only_after_release() {
        let mut w = KeyWatch::start(&down(&[A]));
        assert!(!w.poll(&down(&[A])));
        assert!(!w.poll(&down(&[])));
        assert!(w.poll(&down(&[A])));
    }

    #[test]
    fn mouse_buttons_are_not_keys() {
        let mut w = KeyWatch::start(&down(&[]));
        assert!(!w.poll(&down(&[LBUTTON])));
    }
}
