//! Where the floating windows go: the screen rectangle of the composition.
//!
//! TSF answers `GetTextExt` only when the application has laid the text out.
//! Firefox lays out after the edit session has ended, so during the session
//! that changed the text it answers `TS_E_NOLAYOUT`; Chromium and Notepad
//! answer at once. Firefox also has no system caret to fall back on. So the
//! rectangle is resolved from several sources, and when none is usable the
//! windows wait for the layout notification (`ITfTextLayoutSink`), which
//! asks again.
//!
//! This module is platform-neutral so the choice can be tested on Linux.

/// A screen rectangle (same layout as Win32 `RECT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    /// A real rectangle: not empty, and not the all-zero answer some
    /// applications give for "unknown".
    pub fn is_usable(&self) -> bool {
        self.bottom > self.top || self.right > self.left
    }
}

/// Where a rectangle came from (for the trace).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `ITfContextView::GetTextExt` of the range.
    TextExt,
    /// The last rectangle `TextExt` gave for this composition.
    LastGood,
    /// The rectangle of the sibling window (the hint's composition
    /// rectangle for the candidate window): close enough until the
    /// application lays the text out and says the real place.
    Nearby,
    /// The system caret of the focused thread.
    Caret,
}

/// Remembers the last good rectangle of one composition.
#[derive(Debug, Default)]
pub struct Anchor {
    last: Option<Area>,
}

impl Anchor {
    /// The last good text extent of this composition, if any.
    pub fn last(&self) -> Option<Area> {
        self.last
    }

    /// Picks the rectangle: the text extent if usable, else the last good
    /// one of this composition, else `nearby` (a sibling window's
    /// rectangle), else the system caret. `None` means "no position yet":
    /// hide, and try again on the next layout change. `nearby` and the
    /// caret are never remembered.
    pub fn resolve(
        &mut self,
        text_ext: Option<Area>,
        nearby: Option<Area>,
        caret: impl FnOnce() -> Option<Area>,
    ) -> Option<(Area, Source)> {
        if let Some(a) = text_ext.filter(Area::is_usable) {
            self.last = Some(a);
            return Some((a, Source::TextExt));
        }
        if let Some(a) = self.last {
            return Some((a, Source::LastGood));
        }
        if let Some(a) = nearby.filter(Area::is_usable) {
            return Some((a, Source::Nearby));
        }
        caret().filter(Area::is_usable).map(|a| (a, Source::Caret))
    }

    /// A new composition starts (or the old one ended): forget the position.
    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(l: i32, t: i32, r: i32, b: i32) -> Area {
        Area {
            left: l,
            top: t,
            right: r,
            bottom: b,
        }
    }

    #[test]
    fn text_extent_wins() {
        let mut anchor = Anchor::default();
        let got = anchor.resolve(Some(a(10, 20, 50, 40)), None, || Some(a(1, 1, 2, 2)));
        assert_eq!(got, Some((a(10, 20, 50, 40), Source::TextExt)));
    }

    #[test]
    fn no_layout_and_no_caret_gives_nothing() {
        // Firefox on the first key: TS_E_NOLAYOUT and no system caret.
        let mut anchor = Anchor::default();
        assert_eq!(anchor.resolve(None, None, || None), None);
    }

    #[test]
    fn caret_is_the_fallback() {
        let mut anchor = Anchor::default();
        let got = anchor.resolve(None, None, || Some(a(5, 6, 6, 20)));
        assert_eq!(got, Some((a(5, 6, 6, 20), Source::Caret)));
    }

    #[test]
    fn last_good_beats_the_caret() {
        let mut anchor = Anchor::default();
        anchor.resolve(Some(a(10, 20, 50, 40)), None, || None);
        let got = anchor.resolve(None, None, || Some(a(99, 99, 100, 120)));
        assert_eq!(got, Some((a(10, 20, 50, 40), Source::LastGood)));
    }

    #[test]
    fn empty_and_zero_rectangles_are_not_used() {
        let mut anchor = Anchor::default();
        assert_eq!(anchor.resolve(Some(a(0, 0, 0, 0)), None, || None), None);
        assert_eq!(
            anchor.resolve(Some(a(7, 7, 7, 7)), None, || Some(a(3, 3, 3, 3))),
            None
        );
        // A caret has no width but a height: usable.
        assert!(anchor
            .resolve(Some(a(7, 7, 7, 7)), None, || Some(a(3, 3, 3, 9)))
            .is_some());
    }

    #[test]
    fn nearby_beats_the_caret_but_not_a_real_extent() {
        let mut anchor = Anchor::default();
        let got = anchor.resolve(None, Some(a(10, 20, 50, 40)), || Some(a(1, 1, 2, 9)));
        assert_eq!(got, Some((a(10, 20, 50, 40), Source::Nearby)));
        let got = anchor.resolve(Some(a(60, 20, 90, 40)), Some(a(10, 20, 50, 40)), || None);
        assert_eq!(got, Some((a(60, 20, 90, 40), Source::TextExt)));
    }

    #[test]
    fn firefox_candidates_with_no_layout_use_the_hint_rectangle() {
        // The hint got a real rectangle; the candidate window's first
        // answer is TS_E_NOLAYOUT and there is no caret.
        let mut hint = Anchor::default();
        hint.resolve(Some(a(10, 20, 50, 40)), None, || None);
        let mut cand = Anchor::default();
        let got = cand.resolve(None, hint.last(), || None);
        assert_eq!(got, Some((a(10, 20, 50, 40), Source::Nearby)));
        // Nearby is not remembered as the candidate's own good position.
        assert_eq!(cand.last(), None);
        // The real extent arrives with the layout notification.
        let got = cand.resolve(Some(a(30, 20, 70, 40)), hint.last(), || None);
        assert_eq!(got, Some((a(30, 20, 70, 40), Source::TextExt)));
    }

    #[test]
    fn a_new_composition_forgets_the_old_position() {
        let mut anchor = Anchor::default();
        anchor.resolve(Some(a(10, 20, 50, 40)), None, || None);
        anchor.reset();
        assert_eq!(anchor.resolve(None, None, || None), None);
    }

    #[test]
    fn caret_is_not_remembered() {
        let mut anchor = Anchor::default();
        anchor.resolve(None, None, || Some(a(5, 6, 6, 20)));
        // The caret moved away and is gone; nothing is stuck at the old place.
        assert_eq!(anchor.resolve(None, None, || None), None);
    }
}
