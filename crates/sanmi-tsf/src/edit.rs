use windows::core::{implement, Result};
use windows::Win32::UI::TextServices::{ITfEditSession, ITfEditSession_Impl};

use crate::globals::DllRef;
use crate::sta::StaCell;

type Job = Box<dyn FnOnce(u32) -> Result<()>>;

/// An `ITfEditSession` that runs a closure with the granted edit cookie.
#[implement(ITfEditSession)]
pub struct EditSession {
    job: StaCell<Option<Job>>,
    _dll: DllRef,
}

impl EditSession {
    pub fn create(job: impl FnOnce(u32) -> Result<()> + 'static) -> ITfEditSession {
        EditSession {
            job: StaCell::new(Some(Box::new(job))),
            _dll: DllRef::new(),
        }
        .into()
    }
}

impl ITfEditSession_Impl for EditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let job = self.job.borrow_mut().take();
        match job {
            Some(job) => job(ec),
            None => Ok(()),
        }
    }
}
