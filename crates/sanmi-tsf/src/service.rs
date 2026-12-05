//! The text service: receives keys from TSF, drives the engine and edits the
//! document through a TSF composition.

use std::collections::HashSet;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use sanmi_engine::{CompositionDisplay, Engine, Response, SegmentView};
use windows::core::{implement, ComObject, IUnknownImpl, Interface, Ref, Result, BOOL, GUID};
use windows::Win32::Foundation::{E_INVALIDARG, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::TextServices::*;

use crate::candwin::CandidateWindow;
use crate::display_attr::{DisplayAttributeInfo, EnumDisplayAttributeInfo};
use crate::edit::EditSession;
use crate::globals::{
    wide, DllRef, GUID_ATTR_CONVERTED, GUID_ATTR_HINT, GUID_ATTR_INPUT, GUID_ATTR_SEGMENT,
};
use crate::langbar::LangBarButton;
use crate::sta::StaCell;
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
    hint_atom: Option<u32>,
    engine: Option<Engine>,
    /// Created on first use; destroyed on deactivation.
    candidates: Option<CandidateWindow>,
    /// Virtual keys whose key-down was eaten; their key-up is eaten too.
    eaten: HashSet<usize>,
    /// The taskbar icon (right click: settings).
    langbar: Option<ITfLangBarItemButton>,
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
    ITfDisplayAttributeProvider
)]
pub struct TextService {
    state: StaCell<State>,
    _dll: DllRef,
}

/// What an edit session should do with the composition.
enum Edit {
    /// Show text being typed (not converted). `hint` is a display-only suffix.
    Update(CompositionDisplay),
    /// Show a conversion: phrases, one focused, and the candidate window.
    Segments(Vec<SegmentView>),
    Commit(String),
    /// Commit the first text, then start a new composition with the second.
    CommitAndStart(String, CompositionDisplay),
    Cancel,
    /// End the composition, leaving the current text in the document.
    Terminate,
}

/// How composition text is decorated.
#[derive(Clone, Copy)]
enum Style {
    Input,
    Segment,
    Committed,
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
            let hint = categories.RegisterGUID(&GUID_ATTR_HINT)?;
            let mut st = self.state.borrow_mut();
            st.attr_atom = Some(atom);
            st.converted_atom = Some(converted);
            st.segment_atom = Some(segment);
            st.hint_atom = Some(hint);
        }
        // The taskbar icon is optional; failing to add it is not fatal.
        if let Ok(items) = thread_mgr.cast::<ITfLangBarItemMgr>() {
            let button = LangBarButton::create();
            if unsafe { items.AddItem(&button) }.is_ok() {
                self.state.borrow_mut().langbar = Some(button);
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
        if st.config_stamp.as_ref() == Some(&stamp) {
            return;
        }
        st.config_stamp = Some(stamp);
        let config = settings::load();
        if let Some(e) = st.engine.as_mut() {
            e.set_config(config);
        }
        settings::debug_log("sanmi: settings reloaded");
    }

    fn deactivate(&self) -> Result<()> {
        self.finish_composition();
        let (thread_mgr, tid, window) = {
            let mut st = self.state.borrow_mut();
            st.eaten.clear();
            st.composition = None;
            st.composition_ctx = None;
            st.engine = None;
            (st.thread_mgr.take(), st.client_id, st.candidates.take())
        };
        drop(window);
        let langbar = self.state.borrow_mut().langbar.take();
        if let (Some(tm), Some(button)) = (thread_mgr.as_ref(), langbar) {
            if let Ok(items) = tm.cast::<ITfLangBarItemMgr>() {
                unsafe {
                    let _ = items.RemoveItem(&button);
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
        let st = self.state.borrow();
        st.engine.as_ref().is_some_and(|e| e.test_key(&ev))
    }

    fn key_down(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<bool> {
        self.maybe_reload_config();
        if keyconv::is_shift_key(wparam) {
            return self.on_shift_preview(pic, wparam, true);
        }
        let Some(ev) = keyconv::translate(wparam, lparam) else {
            return Ok(false);
        };
        let response = {
            let mut st = self.state.borrow_mut();
            let Some(engine) = st.engine.as_mut() else {
                return Ok(false);
            };
            engine.handle_key(&ev)
        };
        let edit = match response {
            Response::NotHandled => return Ok(false),
            // A conversion/candidate Update keeps its text even if Shift is
            // held (Shift+Space = previous candidate). Other updates use the
            // Shift raw-key preview when it is on.
            Response::Update { display, converted } => {
                let segments = self
                    .state
                    .borrow()
                    .engine
                    .as_ref()
                    .and_then(|e| e.segment_view());
                match segments {
                    Some(s) if converted => Edit::Segments(s),
                    _ if converted => Edit::Update(CompositionDisplay {
                        text: display,
                        hint: None,
                    }),
                    _ => self.preview_edit(),
                }
            }
            Response::Commit { text } => Edit::Commit(text),
            Response::CommitAndUpdate { text, .. } => {
                let shift = keyconv::modifiers().shift;
                let next = self
                    .state
                    .borrow()
                    .engine
                    .as_ref()
                    .map(|e| e.composition_display(shift))
                    .unwrap_or_default();
                Edit::CommitAndStart(text, next)
            }
            Response::Cancel => Edit::Cancel,
        };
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

    fn is_composing(&self) -> bool {
        let st = self.state.borrow();
        st.composition.is_some() || st.engine.as_ref().is_some_and(|e| e.is_composing())
    }

    fn should_preview_shift(&self, wparam: WPARAM) -> bool {
        keyconv::is_shift_key(wparam)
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
        let shift = keyconv::modifiers().shift;
        match st.engine.as_ref() {
            Some(e) => match e.segment_view() {
                Some(s) => Edit::Segments(s),
                None => Edit::Update(e.composition_display(shift)),
            },
            None => Edit::Update(CompositionDisplay::default()),
        }
    }

    /// Ends an open composition, leaving the non-preview text in the document.
    /// Prefers the context the composition was created in, because focus may
    /// already have moved. If an edit session cannot be started, the local
    /// state is still dropped.
    fn finish_composition(&self) {
        self.hide_candidates();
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
        if !matches!(edit, Edit::Segments(_)) {
            self.hide_candidates();
        }
        match edit {
            Edit::Update(display) => {
                let comp = self.ensure_composition(ec, ctx)?;
                self.set_composition_text(ec, ctx, &comp, &display, Style::Input)
            }
            Edit::Segments(segments) => {
                let comp = self.ensure_composition(ec, ctx)?;
                let text: String = segments.iter().map(|s| s.text.as_str()).collect();
                self.set_composition_text(
                    ec,
                    ctx,
                    &comp,
                    &CompositionDisplay { text, hint: None },
                    Style::Segment,
                )?;
                let focused = self.mark_focused(ec, ctx, &comp, &segments)?;
                self.show_candidates(ec, ctx, focused.as_ref());
                Ok(())
            }
            Edit::Commit(text) => {
                let comp = self.ensure_composition(ec, ctx)?;
                self.set_composition_text(
                    ec,
                    ctx,
                    &comp,
                    &CompositionDisplay { text, hint: None },
                    Style::Committed,
                )?;
                self.end_composition(ec, &comp)
            }
            Edit::CommitAndStart(text, display) => {
                let comp = self.ensure_composition(ec, ctx)?;
                self.set_composition_text(
                    ec,
                    ctx,
                    &comp,
                    &CompositionDisplay { text, hint: None },
                    Style::Committed,
                )?;
                self.end_composition(ec, &comp)?;
                let comp = self.ensure_composition(ec, ctx)?;
                self.set_composition_text(ec, ctx, &comp, &display, Style::Input)
            }
            Edit::Cancel => {
                let Some(comp) = self.state.borrow().composition.clone() else {
                    return Ok(());
                };
                let cleared = (|| unsafe {
                    let range = comp.GetRange()?;
                    range.SetText(ec, 0, &[])
                })();
                // Always end, even if clearing the range failed.
                let ended = self.end_composition(ec, &comp);
                cleared.and(ended)
            }
            Edit::Terminate => {
                let Some(comp) = self.state.borrow().composition.clone() else {
                    return Ok(());
                };
                // Always write the text that would be committed (never the
                // parenthetical preview, and ignoring a Shift preview).
                let text = self
                    .state
                    .borrow()
                    .engine
                    .as_ref()
                    .map(|e| e.finish_text(false));
                if let Some(text) = text {
                    let _ = self.set_composition_text(
                        ec,
                        ctx,
                        &comp,
                        &CompositionDisplay { text, hint: None },
                        Style::Committed,
                    );
                }
                self.end_composition(ec, &comp)?;
                if let Some(e) = self.state.borrow_mut().engine.as_mut() {
                    e.reset();
                }
                Ok(())
            }
        }
    }

    fn ensure_composition(&self, ec: u32, ctx: &ITfContext) -> Result<ITfComposition> {
        if let Some(c) = self.state.borrow().composition.clone() {
            return Ok(c);
        }
        let comp = unsafe {
            let insert: ITfInsertAtSelection = ctx.cast()?;
            let range = insert.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[])?;
            let contexts: ITfContextComposition = ctx.cast()?;
            let sink: ITfCompositionSink = self.to_interface();
            contexts.StartComposition(ec, &range, &sink)?
        };
        let mut st = self.state.borrow_mut();
        st.composition = Some(comp.clone());
        st.composition_ctx = Some(ctx.clone());
        Ok(comp)
    }

    fn set_composition_text(
        &self,
        ec: u32,
        ctx: &ITfContext,
        comp: &ITfComposition,
        display: &CompositionDisplay,
        style: Style,
    ) -> Result<()> {
        let (atom, hint_atom) = {
            let st = self.state.borrow();
            match style {
                Style::Input => (st.attr_atom, st.hint_atom),
                Style::Segment => (st.segment_atom, None),
                Style::Committed => (None, None),
            }
        };
        let shown = display.shown();
        let text_len = display.text_utf16_len() as i32;
        unsafe {
            let range = comp.GetRange()?;
            range.SetText(ec, 0, &wide(&shown))?;
            let prop = ctx.GetProperty(&GUID_PROP_ATTRIBUTE)?;
            match atom {
                Some(atom) => {
                    let text_range = range.Clone()?;
                    if display.hint.is_some() {
                        // Restrict the input attribute to the real text.
                        let mut moved = 0i32;
                        text_range.Collapse(ec, TF_ANCHOR_START)?;
                        text_range.ShiftEnd(ec, text_len, &mut moved, std::ptr::null())?;
                    }
                    let mut var = VARIANT::default();
                    (*var.Anonymous.Anonymous).vt = VT_I4;
                    (*var.Anonymous.Anonymous).Anonymous.lVal = atom as i32;
                    prop.SetValue(ec, &text_range, &var)?;
                    if let (Some(hint), Some(hatom)) = (display.hint.as_ref(), hint_atom) {
                        let _ = hint;
                        let hint_range = range.Clone()?;
                        let mut moved = 0i32;
                        hint_range.Collapse(ec, TF_ANCHOR_START)?;
                        hint_range.ShiftStart(ec, text_len, &mut moved, std::ptr::null())?;
                        let mut var = VARIANT::default();
                        (*var.Anonymous.Anonymous).vt = VT_I4;
                        (*var.Anonymous.Anonymous).Anonymous.lVal = hatom as i32;
                        prop.SetValue(ec, &hint_range, &var)?;
                    }
                }
                None => prop.Clear(ec, &range)?,
            }
            // Caret stays at the end of the real text (before the preview).
            let caret = range.Clone()?;
            caret.Collapse(ec, TF_ANCHOR_START)?;
            let mut moved = 0i32;
            caret.ShiftStart(ec, text_len, &mut moved, std::ptr::null())?;
            caret.Collapse(ec, TF_ANCHOR_START)?;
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
        let rect = range
            .and_then(|r| unsafe {
                let view = ctx.GetActiveView().ok()?;
                let mut rc = RECT::default();
                let mut clipped = BOOL::default();
                view.GetTextExt(ec, r, &mut rc, &mut clipped).ok()?;
                (rc.bottom > rc.top || rc.right > rc.left).then_some(rc)
            })
            .or_else(crate::candwin::caret_rect);
        let Some(rect) = rect else {
            self.hide_candidates();
            return;
        };
        let mut st = self.state.borrow_mut();
        if st.candidates.is_none() {
            st.candidates = CandidateWindow::new();
        }
        if let Some(w) = st.candidates.as_ref() {
            w.show(page, rect);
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
        unsafe { comp.EndComposition(ec) }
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
        self.state.borrow_mut().eaten.clear();
        self.finish_composition();
        Ok(())
    }

    fn OnTestKeyDown(&self, _pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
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
        // The application ended the composition (e.g. focus moved). Strip
        // the parenthetical preview if we still own the engine state, then
        // drop it. This cookie may already be unusable; failures are ignored.
        self.hide_candidates();
        let text = {
            let st = self.state.borrow();
            st.engine
                .as_ref()
                .filter(|e| e.is_composing())
                .map(|e| e.finish_text(false))
        };
        if let Some(text) = text {
            if let Ok(comp) = comp.ok() {
                let _ = (|| unsafe {
                    let range = comp.GetRange()?;
                    range.SetText(ec, 0, &wide(&text))
                })();
            }
        }
        let mut st = self.state.borrow_mut();
        st.composition = None;
        st.composition_ctx = None;
        if let Some(e) = st.engine.as_mut() {
            e.reset();
        }
        Ok(())
    }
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
