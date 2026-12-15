//! The text service: receives keys from TSF, drives the engine and edits the
//! document through a TSF composition.

use std::cell::Cell;
use std::collections::HashSet;
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sanmi_engine::{Engine, SegmentView};
use windows::core::{implement, ComObject, IUnknownImpl, Interface, Ref, Result, BOOL, GUID};
use windows::Win32::Foundation::{E_INVALIDARG, E_UNEXPECTED, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::TextServices::*;

use crate::anchor::{Anchor, Area};
use crate::candwin::CandidateWindow;
use crate::display_attr::{DisplayAttributeInfo, EnumDisplayAttributeInfo};
use crate::edit::EditSession;
use crate::flow::{self, Document, Edit, Style};
use crate::globals::{wide, DllRef, GUID_ATTR_CONVERTED, GUID_ATTR_INPUT, GUID_ATTR_SEGMENT};
use crate::hintwin::HintWindow;
use crate::langbar::LangBarButton;
use crate::mode::Mode;
use crate::sta::StaCell;
use crate::togglewin::{self, ToggleWindow};
use crate::{keyconv, settings};

#[derive(Default)]
struct State {
    thread_mgr: Option<ITfThreadMgr>,
    client_id: u32,
    composition: Option<ITfComposition>,
    /// The context in which [`State::composition`] was started. Used to end
    /// it after focus has already moved away.
    composition_ctx: Option<ITfContext>,
    /// Atoms of [`GUID_ATTR_INPUT`] / [`GUID_ATTR_CONVERTED`] for
    /// `GUID_PROP_ATTRIBUTE`.
    attr_atom: Option<u32>,
    converted_atom: Option<u32>,
    segment_atom: Option<u32>,
    engine: Option<Engine>,
    /// Created on first use; destroyed on deactivation.
    candidates: Option<CandidateWindow>,
    /// Floating hints: Chinese first candidate above, Japanese below.
    hint_above: Option<HintWindow>,
    hint_below: Option<HintWindow>,
    /// The balloon of the on/off toggle (created on first use).
    toggle_win: Option<ToggleWindow>,
    /// Last good positions of the composition (hints) and of the focused
    /// phrase (candidates); see [`crate::anchor`].
    hint_anchor: Anchor,
    cand_anchor: Anchor,
    /// The range the candidate window was last placed under (None: the
    /// caret), to place it again on a layout change.
    cand_range: Option<ITfRange>,
    /// The layout notification of the composition's context.
    layout_sink: Option<(ITfSource, u32)>,
    /// Virtual keys whose key-down was eaten; their key-up is eaten too.
    eaten: HashSet<usize>,
    /// The taskbar mode icon (left click: toggle IME; right click: menu).
    langbar: Option<ComObject<LangBarButton>>,
    /// The keyboard is closed (the IME is off: every key goes to the
    /// application). Mirrors `GUID_COMPARTMENT_KEYBOARD_OPENCLOSE`; the
    /// default (false) is open.
    closed: bool,
    /// The open/close compartment and our change notification on it.
    openclose: Option<ITfCompartment>,
    openclose_sink: Option<(ITfSource, u32)>,
    /// The settings file the engine was built from, and when it was last
    /// checked for changes.
    config_stamp: Option<settings::Stamp>,
    config_checked: Option<Instant>,
}

/// How often the settings file is checked for changes (at most).
const CONFIG_CHECK_INTERVAL: Duration = Duration::from_millis(500);

#[implement(
    ITfTextInputProcessorEx,
    ITfTextInputProcessor,
    ITfKeyEventSink,
    ITfCompositionSink,
    ITfTextLayoutSink,
    ITfCompartmentEventSink,
    ITfDisplayAttributeProvider
)]
pub struct TextService {
    state: StaCell<State>,
    _dll: DllRef,
}

impl TextService {
    pub fn new_object() -> ComObject<TextService> {
        ComObject::new(TextService {
            state: StaCell::new(State::default()),
            _dll: DllRef::new(),
        })
    }
}

impl TextService_Impl {
    fn activate(&self, ptim: Ref<ITfThreadMgr>, tid: u32) -> Result<()> {
        let thread_mgr = ptim.ok()?.clone();
        {
            let mut st = self.state.borrow_mut();
            st.thread_mgr = Some(thread_mgr.clone());
            st.client_id = tid;
            st.config_stamp = Some(settings::stamp());
            st.config_checked = Some(Instant::now());
            let mut engine = Engine::new(settings::load());
            engine.set_dictionary(settings::dictionary());
            engine.set_chinese_dictionary(settings::chinese_dictionary());
            engine.set_learner(settings::learner());
            engine.set_user_dict(settings::user_dict());
            engine.set_english_dictionary(settings::english_dictionary());
            engine.set_japanese_extra_dictionary(settings::ja_extra_dictionary());
            engine.set_sanmi_dictionary(settings::sanmi_dictionary());
            engine.set_sanmi_chinese_dictionary(settings::sanmi_chinese_dictionary());
            engine.set_sanmi_english_dictionary(settings::sanmi_english_dictionary());
            st.engine = Some(engine);
            st.eaten.clear();
        }
        let sink: ITfKeyEventSink = self.to_interface();
        unsafe {
            let keystrokes: ITfKeystrokeMgr = thread_mgr.cast()?;
            keystrokes.AdviseKeyEventSink(tid, &sink, true)?;
            let categories: ITfCategoryMgr =
                CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
            let atom = categories.RegisterGUID(&GUID_ATTR_INPUT)?;
            let converted = categories.RegisterGUID(&GUID_ATTR_CONVERTED)?;
            let segment = categories.RegisterGUID(&GUID_ATTR_SEGMENT)?;
            let mut st = self.state.borrow_mut();
            st.attr_atom = Some(atom);
            st.converted_atom = Some(converted);
            st.segment_atom = Some(segment);
        }
        // Start open, and follow the keyboard open/close compartment (the
        // standard IME on/off) so other programs' toggles are honoured.
        self.watch_openclose(&thread_mgr, tid);
        // The taskbar icon is optional; failing to add it is not fatal.
        // Only once per text service (TSF could activate it again without a
        // deactivation in between), so the indicator never shows it twice.
        let follow = self
            .state
            .borrow()
            .engine
            .as_ref()
            .is_none_or(|e| e.mode_indicator());
        if self.state.borrow().langbar.is_none() {
            if let Ok(items) = thread_mgr.cast::<ITfLangBarItemMgr>() {
                let button = LangBarButton::create(follow);
                button.set_open(!self.state.borrow().closed);
                button.set_toggle_key(
                    self.state
                        .borrow()
                        .engine
                        .as_ref()
                        .and_then(|e| e.toggle_ime_label().map(str::to_string)),
                );
                let this: ComObject<TextService> = self.to_object();
                button.set_on_toggle(Some(Arc::new(move || this.toggle_ime())));
                let item: ITfLangBarItemButton = button.to_interface();
                if unsafe { items.AddItem(&item) }.is_ok() {
                    self.state.borrow_mut().langbar = Some(button);
                }
            }
        }
        Ok(())
    }

    /// Reloads the settings if the file changed. Only between inputs (not
    /// while composing), and the file is checked at most every
    /// [`CONFIG_CHECK_INTERVAL`].
    fn maybe_reload_config(&self) {
        if self.is_composing() {
            return;
        }
        // The learning history: save new choices (debounced) and pick up
        // other processes' (cheap; rate limited inside).
        settings::learner_tick();
        let now = Instant::now();
        {
            let st = self.state.borrow();
            if st.engine.is_none()
                || st
                    .config_checked
                    .is_some_and(|t| now.duration_since(t) < CONFIG_CHECK_INTERVAL)
            {
                return;
            }
        }
        let stamp = settings::stamp();
        let mut st = self.state.borrow_mut();
        st.config_checked = Some(now);
        // The supplementary dictionary: a newer copy from 辞書を更新.
        let extra = settings::ja_extra_dictionary();
        if let Some(e) = st.engine.as_mut() {
            let same = match (e.japanese_extra_dictionary(), extra.as_ref()) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                e.set_japanese_extra_dictionary(extra);
            }
        }
        let words = settings::sanmi_dictionary();
        if let Some(e) = st.engine.as_mut() {
            let same = match (e.sanmi_dictionary(), words.as_ref()) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                e.set_sanmi_dictionary(words);
            }
        }
        let zh_words = settings::sanmi_chinese_dictionary();
        if let Some(e) = st.engine.as_mut() {
            let same = match (e.sanmi_chinese_dictionary(), zh_words.as_ref()) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                e.set_sanmi_chinese_dictionary(zh_words);
            }
        }
        let en_words = settings::sanmi_english_dictionary();
        if let Some(e) = st.engine.as_mut() {
            let same = match (e.sanmi_english_dictionary(), en_words.as_ref()) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                e.set_sanmi_english_dictionary(en_words);
            }
        }
        if st.config_stamp.as_ref() == Some(&stamp) {
            return;
        }
        st.config_stamp = Some(stamp);
        let config = settings::load();
        let follow = config.mode_indicator;
        let toggle_key = config.toggle_ime_label.clone();
        if let Some(e) = st.engine.as_mut() {
            e.set_config(config);
        }
        let langbar = st.langbar.clone();
        drop(st);
        if let Some(button) = langbar {
            button.set_follow_mode(follow);
            button.set_toggle_key(toggle_key);
        }
        settings::debug_log("sanmi: settings reloaded");
    }

    fn deactivate(&self) -> Result<()> {
        self.finish_composition();
        self.forget_openclose();
        self.forget_layout();
        settings::learner_flush();
        let (thread_mgr, tid, window) = {
            let mut st = self.state.borrow_mut();
            st.eaten.clear();
            st.composition = None;
            st.composition_ctx = None;
            st.engine = None;
            st.closed = false;
            let hints = (st.hint_above.take(), st.hint_below.take());
            (
                st.thread_mgr.take(),
                st.client_id,
                (st.candidates.take(), hints, st.toggle_win.take()),
            )
        };
        drop(window);
        let langbar = self.state.borrow_mut().langbar.take();
        if let Some(ref button) = langbar {
            button.set_on_toggle(None);
        }
        if let (Some(tm), Some(button)) = (thread_mgr.as_ref(), langbar) {
            if let Ok(items) = tm.cast::<ITfLangBarItemMgr>() {
                let item: ITfLangBarItemButton = button.to_interface();
                unsafe {
                    let _ = items.RemoveItem(&item);
                }
            }
        }
        if let Some(tm) = thread_mgr {
            unsafe {
                if let Ok(keystrokes) = tm.cast::<ITfKeystrokeMgr>() {
                    let _ = keystrokes.UnadviseKeyEventSink(tid);
                }
            }
        }
        Ok(())
    }

    fn test_key(&self, wparam: WPARAM, lparam: LPARAM) -> bool {
        self.maybe_reload_config();
        if self.should_preview_shift(wparam) {
            return true;
        }
        let Some(ev) = keyconv::translate(wparam, lparam) else {
            return false;
        };
        let eaten = {
            let st = self.state.borrow();
            let Some(engine) = st.engine.as_ref() else {
                return false;
            };
            match flow::route_key(engine, !st.closed, &ev) {
                flow::KeyRoute::Toggle => true,
                flow::KeyRoute::Application => false,
                flow::KeyRoute::Engine => engine.test_key(&ev),
            }
        };
        if !eaten {
            // The application gets the key (arrows, Enter, Backspace, its
            // own typing): the text before the caret is no longer what
            // sanmi last committed.
            if let Some(e) = self.state.borrow_mut().engine.as_mut() {
                e.forget_context();
            }
        }
        eaten
    }

    fn key_down(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<bool> {
        self.maybe_reload_config();
        if keyconv::is_shift_key(wparam) {
            return self.on_shift_preview(pic, wparam, true);
        }
        let Some(ev) = keyconv::translate(wparam, lparam) else {
            return Ok(false);
        };
        let route = {
            let st = self.state.borrow();
            let Some(engine) = st.engine.as_ref() else {
                return Ok(false);
            };
            flow::route_key(engine, !st.closed, &ev)
        };
        match route {
            flow::KeyRoute::Toggle => {
                // Eaten, with its key-up, so the application never sees
                // the Space of Ctrl+Space.
                self.state
                    .borrow_mut()
                    .eaten
                    .insert(keyconv::eaten_key(wparam));
                self.toggle_ime();
                return Ok(true);
            }
            flow::KeyRoute::Application => return Ok(false),
            flow::KeyRoute::Engine => {}
        }
        let mode;
        let edit = {
            let mut st = self.state.borrow_mut();
            let Some(engine) = st.engine.as_mut() else {
                return Ok(false);
            };
            // Smart conversion (Space) leans towards the language converted
            // in last, in any app.
            engine.set_last_mode(crate::langbar::last_mode().language());
            let edit = flow::key_edit(engine, &ev, keyconv::modifiers().shift);
            mode = Mode::of_engine(engine);
            edit
        };
        if let Some(mode) = mode {
            crate::langbar::remember_mode(mode);
        }
        let Some(edit) = edit else {
            return Ok(false);
        };
        if let Some(mode) = mode {
            let langbar = self.state.borrow().langbar.clone();
            if let Some(button) = langbar {
                button.note_mode(mode);
            }
        }
        self.state
            .borrow_mut()
            .eaten
            .insert(keyconv::eaten_key(wparam));
        let context = pic.ok()?.clone();
        self.request_edit(context, edit)?;
        Ok(true)
    }

    fn request_edit(&self, context: ITfContext, edit: Edit) -> Result<()> {
        self.request_edit_flags(context, edit, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE)
    }

    fn request_edit_flags(
        &self,
        context: ITfContext,
        edit: Edit,
        flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
    ) -> Result<()> {
        let tid = self.state.borrow().client_id;
        let this: ComObject<TextService> = self.to_object();
        let ctx = context.clone();
        let session = EditSession::create(move |ec| this.apply_edit(ec, &ctx, edit));
        unsafe {
            let hr = context.RequestEditSession(tid, &session, flags)?;
            hr.ok()
        }
    }

    /// Starts listening to `GUID_COMPARTMENT_KEYBOARD_OPENCLOSE` and opens
    /// the keyboard (a new text service always starts on). Failing to
    /// listen is not fatal: the toggle key still works, only external
    /// toggles are missed.
    fn watch_openclose(&self, thread_mgr: &ITfThreadMgr, tid: u32) {
        self.forget_openclose();
        self.state.borrow_mut().closed = false;
        let result = (|| -> Result<(ITfCompartment, ITfSource, u32)> {
            unsafe {
                let mgr: ITfCompartmentMgr = thread_mgr.cast()?;
                let compartment = mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE)?;
                compartment.SetValue(tid, &openclose_variant(true))?;
                let source: ITfSource = compartment.cast()?;
                let sink: ITfCompartmentEventSink = self.to_interface();
                let cookie = source.AdviseSink(&ITfCompartmentEventSink::IID, &sink)?;
                Ok((compartment, source, cookie))
            }
        })();
        match result {
            Ok((compartment, source, cookie)) => {
                let mut st = self.state.borrow_mut();
                st.openclose = Some(compartment);
                st.openclose_sink = Some((source, cookie));
            }
            Err(e) => settings::trace(&format!("openclose: advise failed {:#x}", e.code().0)),
        }
    }

    fn forget_openclose(&self) {
        let sink = {
            let mut st = self.state.borrow_mut();
            st.openclose = None;
            st.openclose_sink.take()
        };
        if let Some((source, cookie)) = sink {
            unsafe {
                let _ = source.UnadviseSink(cookie);
            }
        }
    }

    /// The compartment's value: on unless it says 0 (or is not a number).
    fn read_openclose(&self) -> Option<bool> {
        let compartment = self.state.borrow().openclose.clone()?;
        let value = unsafe { compartment.GetValue() }.ok()?;
        unsafe {
            let v = &value.Anonymous.Anonymous;
            Some(v.vt == VT_I4 && v.Anonymous.lVal != 0)
        }
    }

    /// The toggle key: turns the IME off (committing what is shown) or on.
    /// Goes through the compartment, so the language bar and other
    /// programs see the same state.
    fn toggle_ime(&self) {
        let open = self.state.borrow().closed;
        if !open {
            // Closing: commit the composition first, in a synchronous
            // session, so nothing is left half-typed.
            self.finish_composition();
        }
        let (compartment, tid) = {
            let st = self.state.borrow();
            (st.openclose.clone(), st.client_id)
        };
        if let Some(c) = compartment {
            let _ = unsafe { c.SetValue(tid, &openclose_variant(open)) };
        }
        // OnChange has normally applied it already (idempotent); this also
        // covers a compartment that could not be set.
        self.apply_open_state(open);
        self.show_toggle_indicator(open);
    }

    /// The balloon by the caret (三 / A) for half a second. Display only:
    /// any failure just means no balloon.
    fn show_toggle_indicator(&self, open: bool) {
        let stay = {
            let st = self.state.borrow();
            let (enabled, ms) = st
                .engine
                .as_ref()
                .map_or((true, crate::indicator::DEFAULT_MS), |e| {
                    (e.toggle_indicator(), e.toggle_indicator_ms())
                });
            match crate::indicator::show(enabled, ms) {
                crate::indicator::Show::Never => return,
                crate::indicator::Show::Show(stay) => stay,
            }
        };
        let tsf = self.selection_rect();
        let gui = crate::candwin::caret_rect().map(area);
        let target = crate::indicator::pick_target(tsf, gui, togglewin::foreground_client());
        settings::trace(&format!("toggle balloon: {tsf:?} {gui:?} -> {target:?}"));
        let Some(target) = target else {
            return;
        };
        let mut st = self.state.borrow_mut();
        if st.toggle_win.is_none() {
            st.toggle_win = ToggleWindow::new();
        }
        if let Some(w) = st.toggle_win.as_ref() {
            w.show(crate::indicator::text(open), target, stay);
        }
    }

    /// A key or a focus change: hides a balloon that was to stay until the
    /// next key (and a timed one, which does no harm).
    fn hide_toggle_indicator(&self) {
        if let Some(w) = self.state.borrow().toggle_win.as_ref() {
            w.hide();
        }
    }

    /// Where the application says the text caret (the selection) is, from
    /// `ITfContextView::GetTextExt`, in a synchronous read-only session.
    /// `None` when there is no focused context or the application cannot
    /// say (it refuses a synchronous session, or has no layout yet).
    fn selection_rect(&self) -> Option<Area> {
        let ctx = self.focus_context()?;
        let tid = self.state.borrow().client_id;
        let found: Rc<Cell<Option<Area>>> = Rc::new(Cell::new(None));
        let out = found.clone();
        let session_ctx = ctx.clone();
        let session = EditSession::create(move |ec| {
            let mut sel = [TF_SELECTION {
                range: ManuallyDrop::new(None),
                style: TF_SELECTIONSTYLE::default(),
            }];
            let mut fetched = 0u32;
            unsafe { session_ctx.GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut fetched)? };
            let range = ManuallyDrop::into_inner(std::mem::replace(
                &mut sel[0].range,
                ManuallyDrop::new(None),
            ));
            if fetched > 0 {
                if let Some(range) = range {
                    out.set(text_ext(ec, &session_ctx, &range));
                }
            }
            Ok(())
        });
        let asked = unsafe { ctx.RequestEditSession(tid, &session, TF_ES_SYNC | TF_ES_READ) };
        if let Err(e) = asked {
            settings::trace(&format!("toggle balloon: session failed {:#x}", e.code().0));
        }
        found.get()
    }

    /// The keyboard is now open or closed. Closing commits the composition
    /// and hides the windows; the taskbar icon follows.
    fn apply_open_state(&self, open: bool) {
        let was_open = !self.state.borrow().closed;
        let change = flow::open_close_change(was_open, open);
        if change == flow::OpenClose::Unchanged {
            return;
        }
        self.state.borrow_mut().closed = !open;
        if change == flow::OpenClose::Closed {
            // Also for a toggle by another program: whatever is shown stays.
            self.finish_composition();
        }
        let langbar = self.state.borrow().langbar.clone();
        if let Some(button) = langbar {
            button.set_open(open);
        }
        settings::trace(&format!(
            "keyboard {}",
            if open { "open" } else { "closed" }
        ));
    }

    fn is_composing(&self) -> bool {
        let st = self.state.borrow();
        st.composition.is_some() || st.engine.as_ref().is_some_and(|e| e.is_composing())
    }

    fn should_preview_shift(&self, wparam: WPARAM) -> bool {
        keyconv::is_shift_key(wparam)
            && !self.state.borrow().closed
            && self.is_composing()
            && self
                .state
                .borrow()
                .engine
                .as_ref()
                .is_some_and(|e| e.shift_preview())
    }

    /// Shift down/up only updates the displayed text; engine state is unchanged.
    /// Shift is eaten only while a composition is active (and the option is on).
    fn on_shift_preview(&self, pic: Ref<ITfContext>, wparam: WPARAM, down: bool) -> Result<bool> {
        if !self.should_preview_shift(wparam) {
            return Ok(false);
        }
        if down {
            self.state
                .borrow_mut()
                .eaten
                .insert(keyconv::eaten_key(wparam));
        }
        let edit = self.preview_edit();
        let context = pic.ok()?.clone();
        self.request_edit(context, edit)?;
        Ok(true)
    }

    /// Composition text to show right now, including the Shift preview
    /// (the kana reading while Shift is held, by default). A conversion is
    /// always shown as its phrases.
    fn preview_edit(&self) -> Edit {
        let st = self.state.borrow();
        flow::preview_edit(st.engine.as_ref(), keyconv::modifiers().shift)
    }

    /// Ends an open composition, leaving the non-preview text in the document.
    /// Prefers the context the composition was created in, because focus may
    /// already have moved. If an edit session cannot be started, the local
    /// state is still dropped.
    fn finish_composition(&self) {
        self.hide_candidates();
        self.hide_hints();
        // Focus, context or IME on/off changed: the text before the caret
        // is someone else's.
        if let Some(e) = self.state.borrow_mut().engine.as_mut() {
            e.forget_context();
        }
        if self.state.borrow().composition.is_none() {
            if let Some(e) = self.state.borrow_mut().engine.as_mut() {
                e.reset();
            }
            return;
        }
        let ctx = self
            .state
            .borrow()
            .composition_ctx
            .clone()
            .or_else(|| self.focus_context());
        if let Some(ctx) = ctx {
            if self
                .request_edit_flags(ctx, Edit::Terminate, TF_ES_SYNC | TF_ES_READWRITE)
                .is_ok()
            {
                return;
            }
        }
        self.abandon_composition(None);
    }

    fn focus_context(&self) -> Option<ITfContext> {
        let tm = self.state.borrow().thread_mgr.clone()?;
        unsafe { tm.GetFocus().and_then(|doc| doc.GetTop()) }.ok()
    }

    /// Drops the local composition and resets the engine. When `ec` is
    /// present (the [`apply_edit`] error path, including
    /// [`Edit::CommitAndStart`]), also ends the TSF composition so it is
    /// not left open in the document.
    fn abandon_composition(&self, ec: Option<u32>) {
        self.hide_candidates();
        self.hide_hints();
        self.forget_layout();
        let comp = {
            let mut st = self.state.borrow_mut();
            st.composition_ctx = None;
            if let Some(e) = st.engine.as_mut() {
                e.reset();
            }
            st.composition.take()
        };
        if let (Some(comp), Some(ec)) = (comp, ec) {
            let _ = unsafe { comp.EndComposition(ec) };
        }
    }
}

impl TextService_Impl {
    /// Runs inside an edit session. On any error (including mid-way through
    /// [`Edit::CommitAndStart`]), drop the composition pointer and reset the
    /// engine so a half-applied edit cannot leave a dangling composition.
    fn apply_edit(&self, ec: u32, ctx: &ITfContext, edit: Edit) -> Result<()> {
        let result = self.apply_edit_inner(ec, ctx, edit);
        if result.is_err() {
            self.abandon_composition(Some(ec));
        }
        result
    }

    fn apply_edit_inner(&self, ec: u32, ctx: &ITfContext, edit: Edit) -> Result<()> {
        flow::apply_edit(&mut TsfDocument { svc: self, ec, ctx }, edit)
    }

    fn current_composition(&self) -> Result<ITfComposition> {
        self.state
            .borrow()
            .composition
            .clone()
            .ok_or_else(|| windows::core::Error::from(E_UNEXPECTED))
    }

    fn ensure_composition(&self, ec: u32, ctx: &ITfContext) -> Result<ITfComposition> {
        if let Some(c) = self.state.borrow().composition.clone() {
            return Ok(c);
        }
        let comp = unsafe {
            let insert: ITfInsertAtSelection = ctx.cast()?;
            let range = insert.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[])?;
            // Nothing typed into a password field is learned.
            let private = is_password(ec, ctx, &range);
            if let Some(e) = self.state.borrow_mut().engine.as_mut() {
                e.set_private(private);
            }
            let contexts: ITfContextComposition = ctx.cast()?;
            let sink: ITfCompositionSink = self.to_interface();
            contexts.StartComposition(ec, &range, &sink)?
        };
        {
            let mut st = self.state.borrow_mut();
            st.composition = Some(comp.clone());
            st.composition_ctx = Some(ctx.clone());
        }
        self.watch_layout(ctx);
        Ok(comp)
    }

    /// Starts listening for layout changes of `ctx`: an application that
    /// lays text out after the edit session (Firefox) says where the
    /// composition is only then.
    fn watch_layout(&self, ctx: &ITfContext) {
        self.forget_layout();
        let advised = (|| -> Result<(ITfSource, u32)> {
            unsafe {
                let source: ITfSource = ctx.cast()?;
                let sink: ITfTextLayoutSink = self.to_interface();
                let cookie = source.AdviseSink(&ITfTextLayoutSink::IID, &sink)?;
                Ok((source, cookie))
            }
        })();
        match advised {
            Ok(pair) => self.state.borrow_mut().layout_sink = Some(pair),
            Err(e) => settings::trace(&format!("layout sink: advise failed {:#x}", e.code().0)),
        }
    }

    /// Stops listening for layout changes and forgets the window positions.
    fn forget_layout(&self) {
        let sink = {
            let mut st = self.state.borrow_mut();
            st.hint_anchor.reset();
            st.cand_anchor.reset();
            st.cand_range = None;
            st.layout_sink.take()
        };
        if let Some((source, cookie)) = sink {
            unsafe {
                let _ = source.UnadviseSink(cookie);
            }
        }
    }

    /// The application laid the text out again (or for the first time):
    /// place the windows once more. Display only, so a read-only session.
    fn on_layout_change(&self, ctx: &ITfContext) {
        // The sink is advised on the composition's own context only.
        let active = self
            .state
            .try_borrow()
            .is_some_and(|st| st.composition.is_some());
        if !active {
            return;
        }
        let tid = self.state.borrow().client_id;
        let this: ComObject<TextService> = self.to_object();
        let context = ctx.clone();
        let session = EditSession::create(move |ec| {
            this.refresh_overlays(ec, &context);
            Ok(())
        });
        let hr = unsafe { ctx.RequestEditSession(tid, &session, TF_ES_ASYNCDONTCARE | TF_ES_READ) };
        settings::trace(&format!("layout change: refresh requested {hr:?}"));
    }

    fn refresh_overlays(&self, ec: u32, ctx: &ITfContext) {
        let (comp, cand, range) = {
            let st = self.state.borrow();
            let cand = st
                .engine
                .as_ref()
                .is_some_and(|e| e.candidate_page().is_some());
            (st.composition.clone(), cand, st.cand_range.clone())
        };
        let Some(comp) = comp else {
            return;
        };
        self.show_hints(ec, ctx, &comp);
        if cand {
            self.show_candidates(ec, ctx, range.as_ref());
        }
    }

    fn set_composition_text(
        &self,
        ec: u32,
        ctx: &ITfContext,
        comp: &ITfComposition,
        text: &str,
        style: Style,
    ) -> Result<()> {
        let atom = {
            let st = self.state.borrow();
            match style {
                Style::Input => st.attr_atom,
                Style::Segment => st.segment_atom,
                Style::Committed => None,
            }
        };
        unsafe {
            let range = comp.GetRange()?;
            range.SetText(ec, 0, &wide(text))?;
            let prop = ctx.GetProperty(&GUID_PROP_ATTRIBUTE)?;
            match atom {
                Some(atom) => {
                    let mut var = VARIANT::default();
                    (*var.Anonymous.Anonymous).vt = VT_I4;
                    (*var.Anonymous.Anonymous).Anonymous.lVal = atom as i32;
                    prop.SetValue(ec, &range, &var)?;
                }
                None => prop.Clear(ec, &range)?,
            }
            // Put the caret at the end of the composition.
            let caret = range.Clone()?;
            caret.Collapse(ec, TF_ANCHOR_END)?;
            let sel = TF_SELECTION {
                range: ManuallyDrop::new(Some(caret)),
                style: TF_SELECTIONSTYLE {
                    ase: TF_AE_NONE,
                    fInterimChar: BOOL::from(false),
                },
            };
            let r = ctx.SetSelection(ec, std::slice::from_ref(&sel));
            drop(ManuallyDrop::into_inner(sel.range));
            r
        }
    }

    /// Gives the focused phrase the bold attribute. Returns its range.
    fn mark_focused(
        &self,
        ec: u32,
        ctx: &ITfContext,
        comp: &ITfComposition,
        segments: &[SegmentView],
    ) -> Result<Option<ITfRange>> {
        let Some(atom) = self.state.borrow().converted_atom else {
            return Ok(None);
        };
        let mut offset = 0i32;
        for seg in segments {
            let len = seg.text.encode_utf16().count() as i32;
            if seg.focused {
                unsafe {
                    let range = comp.GetRange()?.Clone()?;
                    range.Collapse(ec, TF_ANCHOR_START)?;
                    let mut moved = 0i32;
                    range.ShiftEnd(ec, offset + len, &mut moved, std::ptr::null())?;
                    range.ShiftStart(ec, offset, &mut moved, std::ptr::null())?;
                    let prop = ctx.GetProperty(&GUID_PROP_ATTRIBUTE)?;
                    let mut var = VARIANT::default();
                    (*var.Anonymous.Anonymous).vt = VT_I4;
                    (*var.Anonymous.Anonymous).Anonymous.lVal = atom as i32;
                    prop.SetValue(ec, &range, &var)?;
                    return Ok(Some(range));
                }
            }
            offset += len;
        }
        Ok(None)
    }

    /// Shows the candidate window under `range` (or the caret). Failures
    /// only hide the window; they never break the composition.
    fn show_candidates(&self, ec: u32, ctx: &ITfContext, range: Option<&ITfRange>) {
        let page = self
            .state
            .borrow()
            .engine
            .as_ref()
            .and_then(|e| e.candidate_page());
        let Some(page) = page else {
            self.hide_candidates();
            return;
        };
        // Remember the range first: when the application cannot answer yet
        // (Firefox: TS_E_NOLAYOUT right after the conversion), the window
        // waits for the layout notification, and `refresh_overlays` asks
        // again with this range. (Saving it only after a successful
        // placement left the refresh with no range, so the window never
        // appeared in Firefox.)
        let comp = self.state.borrow().composition.clone();
        {
            let mut st = self.state.borrow_mut();
            st.cand_range = range.cloned();
        }
        let mut ext = range.and_then(|r| text_ext(ec, ctx, r));
        if ext.is_none() {
            // No focused range, or the application cannot place it: the
            // whole composition is a good enough anchor.
            ext = comp
                .and_then(|c| unsafe { c.GetRange().ok() })
                .and_then(|r| text_ext(ec, ctx, &r));
        }
        let nearby = self.state.borrow().hint_anchor.last();
        let found = self
            .state
            .borrow_mut()
            .cand_anchor
            .resolve(ext, nearby, || crate::candwin::caret_rect().map(area));
        settings::trace(&format!(
            "candidates: range={} {found:?}",
            if range.is_some() { "focused" } else { "none" }
        ));
        let Some((rect, _)) = found else {
            self.hide_candidates();
            return;
        };
        let rect = rect.into();
        let mut st = self.state.borrow_mut();
        if st.candidates.is_none() {
            st.candidates = CandidateWindow::new();
        }
        if let Some(w) = st.candidates.as_ref() {
            w.show(page, rect);
        }
    }

    /// Shows the floating hints for the current composition: the Chinese
    /// first candidate above it, the Japanese one (or the kana) below.
    /// Display only; failures just hide them.
    fn show_hints(&self, ec: u32, ctx: &ITfContext, comp: &ITfComposition) {
        let shift = keyconv::modifiers().shift;
        let hints = self
            .state
            .borrow()
            .engine
            .as_ref()
            .map(|e| e.hints(shift))
            .unwrap_or_default();
        if hints.is_empty() {
            self.hide_hints();
            return;
        }
        let ext = unsafe { comp.GetRange().ok() }.and_then(|r| text_ext(ec, ctx, &r));
        let found = self
            .state
            .borrow_mut()
            .hint_anchor
            .resolve(ext, None, || crate::candwin::caret_rect().map(area));
        settings::trace(&format!("hints: {found:?}"));
        let Some((rect, _)) = found else {
            self.hide_hints();
            return;
        };
        let rect: RECT = rect.into();
        let mut st = self.state.borrow_mut();
        for (text, above) in [(hints.above, true), (hints.below, false)] {
            let slot = if above {
                &mut st.hint_above
            } else {
                &mut st.hint_below
            };
            match text {
                Some(t) => {
                    if slot.is_none() {
                        *slot = HintWindow::new();
                    }
                    if let Some(w) = slot.as_ref() {
                        w.show(&t, rect, above);
                    }
                }
                None => {
                    if let Some(w) = slot.as_ref() {
                        w.hide();
                    }
                }
            }
        }
    }

    fn hide_hints(&self) {
        let st = self.state.borrow();
        for w in [st.hint_above.as_ref(), st.hint_below.as_ref()]
            .into_iter()
            .flatten()
        {
            w.hide();
        }
    }

    fn hide_candidates(&self) {
        if let Some(w) = self.state.borrow().candidates.as_ref() {
            w.hide();
        }
    }

    fn end_composition(&self, ec: u32, comp: &ITfComposition) -> Result<()> {
        let mut st = self.state.borrow_mut();
        st.composition = None;
        st.composition_ctx = None;
        drop(st);
        self.forget_layout();
        unsafe { comp.EndComposition(ec) }
    }
}

/// [`flow::Document`] over TSF: the composition of [`State`] in `ctx`,
/// inside the edit session `ec`.
struct TsfDocument<'a> {
    svc: &'a TextService_Impl,
    ec: u32,
    ctx: &'a ITfContext,
}

impl Document for TsfDocument<'_> {
    type Error = windows::core::Error;

    fn has_composition(&self) -> bool {
        self.svc.state.borrow().composition.is_some()
    }

    fn start_composition(&mut self) -> Result<()> {
        self.svc.ensure_composition(self.ec, self.ctx).map(|_| ())
    }

    fn set_composition_text(&mut self, text: &str, style: Style) -> Result<()> {
        let comp = self.svc.current_composition()?;
        self.svc
            .set_composition_text(self.ec, self.ctx, &comp, text, style)
    }

    fn mark_segments(&mut self, segments: &[SegmentView]) -> Result<()> {
        let comp = self.svc.current_composition()?;
        let focused = self.svc.mark_focused(self.ec, self.ctx, &comp, segments)?;
        self.svc
            .show_candidates(self.ec, self.ctx, focused.as_ref());
        Ok(())
    }

    fn clear_composition(&mut self) -> Result<()> {
        let comp = self.svc.current_composition()?;
        unsafe { comp.GetRange()?.SetText(self.ec, 0, &[]) }
    }

    fn end_composition(&mut self) -> Result<()> {
        let comp = self.svc.current_composition()?;
        self.svc.end_composition(self.ec, &comp)
    }

    fn final_text(&self) -> Option<String> {
        self.svc
            .state
            .borrow()
            .engine
            .as_ref()
            .map(|e| e.final_text())
    }

    fn learn_and_reset_engine(&mut self) {
        if let Some(e) = self.svc.state.borrow_mut().engine.as_mut() {
            // What was written is what the user got: learn it.
            e.learn_conversion();
            e.reset();
        }
    }

    fn show_hints(&mut self) {
        if let Ok(comp) = self.svc.current_composition() {
            self.svc.show_hints(self.ec, self.ctx, &comp);
        }
    }

    fn hide_hints(&mut self) {
        self.svc.hide_hints();
    }

    fn hide_candidates(&mut self) {
        self.svc.hide_candidates();
    }
}

impl ITfTextInputProcessor_Impl for TextService_Impl {
    fn Activate(&self, ptim: Ref<ITfThreadMgr>, tid: u32) -> Result<()> {
        self.activate(ptim, tid)
    }

    fn Deactivate(&self) -> Result<()> {
        self.deactivate()
    }
}

impl ITfTextInputProcessorEx_Impl for TextService_Impl {
    fn ActivateEx(&self, ptim: Ref<ITfThreadMgr>, tid: u32, _flags: u32) -> Result<()> {
        self.activate(ptim, tid)
    }
}

impl ITfKeyEventSink_Impl for TextService_Impl {
    fn OnSetFocus(&self, _foreground: BOOL) -> Result<()> {
        self.hide_toggle_indicator();
        self.state.borrow_mut().eaten.clear();
        self.finish_composition();
        // Leaving a window is a good moment to save new history.
        settings::learner_flush();
        Ok(())
    }

    fn OnTestKeyDown(&self, _pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        // Every key-down passes here, eaten or not. The toggle key itself
        // shows the balloon again in `OnKeyDown`, after this.
        self.hide_toggle_indicator();
        Ok(self.test_key(wparam, lparam).into())
    }

    fn OnTestKeyUp(&self, _pic: Ref<ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        Ok(self
            .state
            .borrow()
            .eaten
            .contains(&keyconv::eaten_key(wparam))
            .into())
    }

    fn OnKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        Ok(self.key_down(pic, wparam, lparam)?.into())
    }

    fn OnKeyUp(&self, pic: Ref<ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        let eaten = self
            .state
            .borrow_mut()
            .eaten
            .remove(&keyconv::eaten_key(wparam));
        if eaten && keyconv::is_shift_key(wparam) && self.is_composing() {
            let edit = self.preview_edit();
            if let Ok(context) = pic.ok().cloned() {
                let _ = self.request_edit(context, edit);
            }
        }
        Ok(eaten.into())
    }

    fn OnPreservedKey(&self, _pic: Ref<ITfContext>, _guid: *const GUID) -> Result<BOOL> {
        Ok(false.into())
    }
}

impl ITfCompositionSink_Impl for TextService_Impl {
    fn OnCompositionTerminated(&self, ec: u32, comp: Ref<ITfComposition>) -> Result<()> {
        // The application ended the composition (e.g. focus moved). Whatever
        // text is shown stays in the document; drop our state.
        self.hide_candidates();
        self.hide_hints();
        self.forget_layout();
        // Except a registration line (`[登録] ...`): put back what was
        // there before Ctrl+R.
        let fallback = {
            let st = self.state.borrow();
            st.engine
                .as_ref()
                .filter(|e| e.is_registering())
                .map(|e| e.final_text())
        };
        if let (Some(text), Some(comp)) = (fallback, comp.as_ref()) {
            unsafe {
                if let Ok(range) = comp.GetRange() {
                    let _ = range.SetText(ec, 0, &wide(&text));
                    let ctx = self.state.borrow().composition_ctx.clone();
                    if let Some(prop) = ctx.and_then(|c| c.GetProperty(&GUID_PROP_ATTRIBUTE).ok()) {
                        let _ = prop.Clear(ec, &range);
                    }
                }
            }
        }
        let mut st = self.state.borrow_mut();
        st.composition = None;
        st.composition_ctx = None;
        if let Some(e) = st.engine.as_mut() {
            // The shown conversion stays in the document: learn it.
            e.learn_conversion();
            e.reset();
        }
        Ok(())
    }
}

impl ITfCompartmentEventSink_Impl for TextService_Impl {
    fn OnChange(&self, rguid: *const GUID) -> Result<()> {
        if rguid.is_null() || unsafe { *rguid } != GUID_COMPARTMENT_KEYBOARD_OPENCLOSE {
            return Ok(());
        }
        if let Some(open) = self.read_openclose() {
            self.apply_open_state(open);
        }
        Ok(())
    }
}

/// `VT_I4` 1 / 0, the value of the open/close compartment.
fn openclose_variant(open: bool) -> VARIANT {
    let mut var = VARIANT::default();
    unsafe {
        (*var.Anonymous.Anonymous).vt = VT_I4;
        (*var.Anonymous.Anonymous).Anonymous.lVal = open as i32;
    }
    var
}

impl ITfDisplayAttributeProvider_Impl for TextService_Impl {
    fn EnumDisplayAttributeInfo(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(EnumDisplayAttributeInfo::new(0).into())
    }

    fn GetDisplayAttributeInfo(&self, guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
        if guid.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let guid = unsafe { *guid };
        if crate::display_attr::attribute(&guid).is_some() {
            Ok(DisplayAttributeInfo::new(guid).into())
        } else {
            Err(E_INVALIDARG.into())
        }
    }
}

fn area(r: RECT) -> Area {
    Area {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

impl From<Area> for RECT {
    fn from(a: Area) -> RECT {
        RECT {
            left: a.left,
            top: a.top,
            right: a.right,
            bottom: a.bottom,
        }
    }
}

/// The screen rectangle of `range` as the application reports it. `None`
/// when it cannot say (Firefox: `TS_E_NOLAYOUT` until it has laid the new
/// text out).
fn text_ext(ec: u32, ctx: &ITfContext, range: &ITfRange) -> Option<Area> {
    unsafe {
        let view = match ctx.GetActiveView() {
            Ok(v) => v,
            Err(e) => {
                settings::trace(&format!("GetActiveView failed {:#x}", e.code().0));
                return None;
            }
        };
        let mut rc = RECT::default();
        let mut clipped = BOOL::default();
        if let Err(e) = view.GetTextExt(ec, range, &mut rc, &mut clipped) {
            settings::trace(&format!("GetTextExt failed {:#x}", e.code().0));
            return None;
        }
        settings::trace(&format!(
            "GetTextExt ok {},{},{},{} clipped={}",
            rc.left,
            rc.top,
            rc.right,
            rc.bottom,
            clipped.as_bool()
        ));
        Some(area(rc))
    }
}

/// Whether the field at `range` declares the password input scope.
fn is_password(ec: u32, ctx: &ITfContext, range: &ITfRange) -> bool {
    unsafe {
        let Ok(prop) = ctx.GetProperty(&GUID_PROP_INPUTSCOPE) else {
            return false;
        };
        let Ok(value) = prop.GetValue(ec, range) else {
            return false;
        };
        let Ok(unknown) = windows::core::IUnknown::try_from(&value) else {
            return false;
        };
        let Ok(scope) = unknown.cast::<ITfInputScope>() else {
            return false;
        };
        let mut scopes: *mut InputScope = std::ptr::null_mut();
        let mut count = 0u32;
        if scope.GetInputScopes(&mut scopes, &mut count).is_err() || scopes.is_null() {
            return false;
        }
        let found = std::slice::from_raw_parts(scopes, count as usize).contains(&IS_PASSWORD);
        windows::Win32::System::Com::CoTaskMemFree(Some(scopes as *const _));
        found
    }
}

impl ITfTextLayoutSink_Impl for TextService_Impl {
    fn OnLayoutChange(
        &self,
        pic: Ref<ITfContext>,
        lcode: TfLayoutCode,
        _pview: Ref<ITfContextView>,
    ) -> Result<()> {
        if lcode != TF_LC_DESTROY {
            if let Ok(ctx) = pic.ok() {
                self.on_layout_change(ctx);
            }
        }
        Ok(())
    }
}
