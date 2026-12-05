//! The text service: receives keys from TSF, drives the engine and edits the
//! document through a TSF composition.

use std::collections::HashSet;
use std::mem::ManuallyDrop;

use sanmi_engine::{Engine, Response};
use windows::core::{implement, ComObject, IUnknownImpl, Interface, Ref, Result, BOOL, GUID};
use windows::Win32::Foundation::{E_INVALIDARG, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::TextServices::*;

use crate::display_attr::{DisplayAttributeInfo, EnumDisplayAttributeInfo};
use crate::edit::EditSession;
use crate::globals::{wide, DllRef, GUID_ATTR_INPUT};
use crate::sta::StaCell;
use crate::{keyconv, settings};

#[derive(Default)]
struct State {
    thread_mgr: Option<ITfThreadMgr>,
    client_id: u32,
    composition: Option<ITfComposition>,
    /// Atom of [`GUID_ATTR_INPUT`] for `GUID_PROP_ATTRIBUTE`.
    attr_atom: Option<u32>,
    engine: Option<Engine>,
    /// Virtual keys whose key-down was eaten; their key-up is eaten too.
    eaten: HashSet<usize>,
}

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
    Update(String),
    Commit(String),
    Cancel,
    /// End the composition, leaving the current text in the document.
    Terminate,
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
            st.engine = Some(Engine::new(settings::load()));
            st.eaten.clear();
        }
        let sink: ITfKeyEventSink = self.to_interface();
        unsafe {
            let keystrokes: ITfKeystrokeMgr = thread_mgr.cast()?;
            keystrokes.AdviseKeyEventSink(tid, &sink, true)?;
            let categories: ITfCategoryMgr =
                CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
            let atom = categories.RegisterGUID(&GUID_ATTR_INPUT)?;
            self.state.borrow_mut().attr_atom = Some(atom);
        }
        Ok(())
    }

    fn deactivate(&self) -> Result<()> {
        self.finish_composition();
        let (thread_mgr, tid) = {
            let mut st = self.state.borrow_mut();
            st.eaten.clear();
            st.composition = None;
            st.engine = None;
            (st.thread_mgr.take(), st.client_id)
        };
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
            Response::Update { .. } => Edit::Update(self.current_preview()),
            Response::Commit { text } => Edit::Commit(text),
            Response::Cancel => Edit::Cancel,
        };
        self.state.borrow_mut().eaten.insert(wparam.0);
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
                .is_some_and(|e| e.shift_preview_raw())
    }

    fn current_preview(&self) -> String {
        let st = self.state.borrow();
        match st.engine.as_ref() {
            Some(e) => e.preview_text(keyconv::modifiers().shift),
            None => String::new(),
        }
    }

    /// Shift down/up only updates the displayed text; engine state is unchanged.
    /// Shift is eaten only while a composition is active (and the option is on).
    fn on_shift_preview(&self, pic: Ref<ITfContext>, wparam: WPARAM, down: bool) -> Result<bool> {
        if !self.should_preview_shift(wparam) {
            return Ok(false);
        }
        if down {
            self.state.borrow_mut().eaten.insert(wparam.0);
        }
        let text = self.current_preview();
        let context = pic.ok()?.clone();
        self.request_edit(context, Edit::Update(text))?;
        Ok(true)
    }

    /// Ends an open composition, leaving the text in the document. If an edit
    /// session cannot be started, the local state is still dropped.
    fn finish_composition(&self) {
        if self.state.borrow().composition.is_none() {
            if let Some(e) = self.state.borrow_mut().engine.as_mut() {
                e.reset();
            }
            return;
        }
        let ctx = self.focus_context();
        if let Some(ctx) = ctx {
            if self
                .request_edit_flags(ctx, Edit::Terminate, TF_ES_SYNC | TF_ES_READWRITE)
                .is_ok()
            {
                return;
            }
        }
        self.abandon_composition();
    }

    fn focus_context(&self) -> Option<ITfContext> {
        let tm = self.state.borrow().thread_mgr.clone()?;
        unsafe { tm.GetFocus().and_then(|doc| doc.GetTop()) }.ok()
    }

    fn abandon_composition(&self) {
        let mut st = self.state.borrow_mut();
        st.composition = None;
        if let Some(e) = st.engine.as_mut() {
            e.reset();
        }
    }
}

impl TextService_Impl {
    /// Runs inside an edit session.
    fn apply_edit(&self, ec: u32, ctx: &ITfContext, edit: Edit) -> Result<()> {
        let result = self.apply_edit_inner(ec, ctx, edit);
        if result.is_err() {
            self.abandon_composition();
        }
        result
    }

    fn apply_edit_inner(&self, ec: u32, ctx: &ITfContext, edit: Edit) -> Result<()> {
        match edit {
            Edit::Update(text) => {
                let comp = self.ensure_composition(ec, ctx)?;
                self.set_composition_text(ec, ctx, &comp, &text, true)
            }
            Edit::Commit(text) => {
                let comp = self.ensure_composition(ec, ctx)?;
                self.set_composition_text(ec, ctx, &comp, &text, false)?;
                self.end_composition(ec, &comp)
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
        self.state.borrow_mut().composition = Some(comp.clone());
        Ok(comp)
    }

    fn set_composition_text(
        &self,
        ec: u32,
        ctx: &ITfContext,
        comp: &ITfComposition,
        text: &str,
        underline: bool,
    ) -> Result<()> {
        let atom = self.state.borrow().attr_atom;
        unsafe {
            let range = comp.GetRange()?;
            range.SetText(ec, 0, &wide(text))?;
            let prop = ctx.GetProperty(&GUID_PROP_ATTRIBUTE)?;
            match (underline, atom) {
                (true, Some(atom)) => {
                    let mut var = VARIANT::default();
                    (*var.Anonymous.Anonymous).vt = VT_I4;
                    (*var.Anonymous.Anonymous).Anonymous.lVal = atom as i32;
                    prop.SetValue(ec, &range, &var)?;
                }
                _ => prop.Clear(ec, &range)?,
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

    fn end_composition(&self, ec: u32, comp: &ITfComposition) -> Result<()> {
        self.state.borrow_mut().composition = None;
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
        Ok(self.state.borrow().eaten.contains(&wparam.0).into())
    }

    fn OnKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        Ok(self.key_down(pic, wparam, lparam)?.into())
    }

    fn OnKeyUp(&self, pic: Ref<ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        let eaten = self.state.borrow_mut().eaten.remove(&wparam.0);
        if eaten && keyconv::is_shift_key(wparam) && self.is_composing() {
            let text = self.current_preview();
            if let Ok(context) = pic.ok().cloned() {
                let _ = self.request_edit(context, Edit::Update(text));
            }
        }
        Ok(eaten.into())
    }

    fn OnPreservedKey(&self, _pic: Ref<ITfContext>, _guid: *const GUID) -> Result<BOOL> {
        Ok(false.into())
    }
}

impl ITfCompositionSink_Impl for TextService_Impl {
    fn OnCompositionTerminated(&self, _ec: u32, _comp: Ref<ITfComposition>) -> Result<()> {
        // The application ended the composition (e.g. focus moved). Whatever
        // text is shown stays in the document; drop our state.
        let mut st = self.state.borrow_mut();
        st.composition = None;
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
        if unsafe { *guid } == GUID_ATTR_INPUT {
            Ok(DisplayAttributeInfo::new().into())
        } else {
            Err(E_INVALIDARG.into())
        }
    }
}
