//! The platform-neutral core of the text service: which edit a key press
//! produces, and how an edit is applied to the document.
//!
//! `service.rs` drives this with TSF (an `ITfContext` and an
//! `ITfComposition`); the tests in `flow_tests.rs` drive the same code with a
//! mock document on any OS, so key handling can be checked in CI without
//! Windows.

use sanmi_engine::{Engine, KeyEvent, Response, SegmentView};

/// What an edit session should do with the composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Show text being typed (not converted).
    Update(String),
    /// Show a conversion: phrases, one focused, and the candidate window.
    Segments(Vec<SegmentView>),
    Commit(String),
    /// Commit the first text, then start a new composition with the second.
    CommitAndStart(String, String),
    Cancel,
    /// End the composition, leaving the current text in the document.
    Terminate,
}

/// How composition text is decorated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Input,
    Segment,
    Committed,
}

/// The document operations an [`Edit`] needs. Implemented over TSF in
/// `service.rs` and by a mock document in the tests.
pub trait Document {
    type Error;

    /// True while this text service owns a composition in the document.
    fn has_composition(&self) -> bool;
    /// Starts an empty composition at the selection.
    fn start_composition(&mut self) -> Result<(), Self::Error>;
    /// Replaces the composition text, decorates it with `style` and puts the
    /// caret at its end. Only `text` may ever reach the document.
    fn set_composition_text(&mut self, text: &str, style: Style) -> Result<(), Self::Error>;
    /// Marks the focused phrase of a conversion and shows its candidates.
    fn mark_segments(&mut self, segments: &[SegmentView]) -> Result<(), Self::Error>;
    /// Removes the composition text.
    fn clear_composition(&mut self) -> Result<(), Self::Error>;
    /// Ends the composition; its text stays in the document (committed).
    fn end_composition(&mut self) -> Result<(), Self::Error>;
    /// What [`Edit::Terminate`] leaves in the document (the engine's
    /// [`final_text`](Engine::final_text): the display text, or what was
    /// shown before a registration), or `None` without an engine.
    fn final_text(&self) -> Option<String>;
    /// The composition was committed as shown: learn the conversion (if
    /// any), then drop the engine's composition state.
    fn learn_and_reset_engine(&mut self);
    /// The floating hints (first candidates) next to the composition.
    fn show_hints(&mut self);
    fn hide_hints(&mut self);
    fn hide_candidates(&mut self);
}

/// Where a key press goes, given the keyboard open/close state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRoute {
    /// A `[keys] toggle_ime` key: flip the open/close state. The key is
    /// eaten (the application never sees it), in either state.
    Toggle,
    /// The IME is off: the application gets the key untouched.
    Application,
    /// The IME is on: the engine decides.
    Engine,
}

/// Routes `ev`. The toggle key wins in both states; while closed nothing
/// else is looked at (no composition, hints, Space smart conversion or
/// Ctrl+J/K), so the application gets every other key.
pub fn route_key(engine: &Engine, open: bool, ev: &KeyEvent) -> KeyRoute {
    if engine.is_toggle_ime(ev) {
        KeyRoute::Toggle
    } else if open {
        KeyRoute::Engine
    } else {
        KeyRoute::Application
    }
}

/// What a change of the keyboard open/close state asks of the text service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenClose {
    /// The state did not change (our own write coming back, say).
    Unchanged,
    /// Turned off: commit what is shown and let keys through.
    Closed,
    /// Turned on again.
    Opened,
}

/// The state change from `was_open` to `now_open`.
pub fn open_close_change(was_open: bool, now_open: bool) -> OpenClose {
    match (was_open, now_open) {
        (true, false) => OpenClose::Closed,
        (false, true) => OpenClose::Opened,
        _ => OpenClose::Unchanged,
    }
}

/// The edit for a key press, or `None` if the key is not for the IME (the
/// application gets it). `shift` is whether Shift is held now (the Shift
/// preview). Updates the engine.
pub fn key_edit(engine: &mut Engine, ev: &KeyEvent, shift: bool) -> Option<Edit> {
    let response = engine.handle_key(ev);
    edit_for_response(engine, response, shift)
}

/// The edit for an engine response (`engine` already updated by it).
pub fn edit_for_response(engine: &Engine, response: Response, shift: bool) -> Option<Edit> {
    Some(match response {
        Response::NotHandled => return None,
        // A conversion/candidate Update keeps its text even if Shift is
        // held. Other updates use the Shift preview when it is on.
        Response::Update { display, converted } => match engine.segment_view() {
            Some(s) if converted => Edit::Segments(s),
            _ if converted => Edit::Update(display),
            _ => preview_edit(Some(engine), shift),
        },
        Response::Commit { text } => Edit::Commit(text),
        Response::CommitAndUpdate { text, display } => Edit::CommitAndStart(text, display),
        Response::Cancel => Edit::Cancel,
    })
}

/// Composition text to show right now, including the Shift preview (the
/// kana reading while Shift is held, by default). A conversion is always
/// shown as its phrases.
pub fn preview_edit(engine: Option<&Engine>, shift: bool) -> Edit {
    match engine {
        Some(e) => match e.segment_view() {
            Some(s) => Edit::Segments(s),
            None => Edit::Update(e.preview_text(shift)),
        },
        None => Edit::Update(String::new()),
    }
}

fn ensure_composition<D: Document>(doc: &mut D) -> Result<(), D::Error> {
    if doc.has_composition() {
        Ok(())
    } else {
        doc.start_composition()
    }
}

/// Applies `edit` inside an edit session. On error the caller drops the
/// composition (a half-applied edit must not leave one dangling).
pub fn apply_edit<D: Document>(doc: &mut D, edit: Edit) -> Result<(), D::Error> {
    if !matches!(edit, Edit::Segments(_)) {
        doc.hide_candidates();
    }
    match edit {
        Edit::Update(text) => {
            ensure_composition(doc)?;
            doc.set_composition_text(&text, Style::Input)?;
            doc.show_hints();
            Ok(())
        }
        Edit::Segments(segments) => {
            ensure_composition(doc)?;
            let text: String = segments.iter().map(|s| s.text.as_str()).collect();
            doc.set_composition_text(&text, Style::Segment)?;
            doc.mark_segments(&segments)?;
            // Only the "Ctrl+R で登録" hint, when nothing was found.
            doc.show_hints();
            Ok(())
        }
        Edit::Commit(text) => {
            doc.hide_hints();
            ensure_composition(doc)?;
            doc.set_composition_text(&text, Style::Committed)?;
            doc.end_composition()
        }
        Edit::CommitAndStart(text, display) => {
            ensure_composition(doc)?;
            doc.set_composition_text(&text, Style::Committed)?;
            doc.end_composition()?;
            doc.start_composition()?;
            doc.set_composition_text(&display, Style::Input)?;
            doc.show_hints();
            Ok(())
        }
        Edit::Cancel => {
            doc.hide_hints();
            if !doc.has_composition() {
                return Ok(());
            }
            let cleared = doc.clear_composition();
            // Always end, even if clearing the range failed.
            let ended = doc.end_composition();
            cleared.and(ended)
        }
        Edit::Terminate => {
            doc.hide_hints();
            if !doc.has_composition() {
                return Ok(());
            }
            // Shift may be held, in which case the composition is showing
            // the other view. Put back the display text so the preview is
            // not left in the document.
            if let Some(text) = doc.final_text() {
                let _ = doc.set_composition_text(&text, Style::Committed);
            }
            doc.end_composition()?;
            doc.learn_and_reset_engine();
            Ok(())
        }
    }
}
