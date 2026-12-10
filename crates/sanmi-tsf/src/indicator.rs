//! The balloon shown by the text caret for half a second when the IME is
//! turned on or off (like Google Japanese Input): 「三」 for on, 「A」 for
//! off.
//!
//! This module holds the platform-neutral part (the text, and where the
//! balloon goes) so it can be tested on any OS. The window itself is
//! `togglewin.rs`.

use crate::anchor::Area;

/// How long the balloon stays, in milliseconds.
pub const SHOW_MS: u32 = 500;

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
        assert_eq!(SHOW_MS, 500);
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
