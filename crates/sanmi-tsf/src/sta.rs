use std::cell::RefCell;

/// Interior mutability for objects that live on a single STA thread.
///
/// `windows-core` requires COM implementations to be `Send + Sync`, but TSF
/// creates a text service on the application's UI thread (a single-threaded
/// apartment) and calls it only from that thread. COM interface pointers held
/// here are apartment-bound and never handed to another thread.
pub struct StaCell<T>(RefCell<T>);

// SAFETY: see the type documentation; all access happens on the STA thread
// that created the object.
unsafe impl<T> Send for StaCell<T> {}
unsafe impl<T> Sync for StaCell<T> {}

impl<T> StaCell<T> {
    pub fn new(v: T) -> Self {
        StaCell(RefCell::new(v))
    }

    pub fn borrow(&self) -> std::cell::Ref<'_, T> {
        self.0.borrow()
    }

    pub fn try_borrow(&self) -> Option<std::cell::Ref<'_, T>> {
        self.0.try_borrow().ok()
    }

    pub fn borrow_mut(&self) -> std::cell::RefMut<'_, T> {
        self.0.borrow_mut()
    }
}
