//! Display attributes: how the composition is drawn (solid underline).

use windows::core::{implement, Result, BOOL, BSTR, GUID};
use windows::Win32::Foundation::{E_INVALIDARG, S_FALSE};
use windows::Win32::UI::TextServices::{
    IEnumTfDisplayAttributeInfo, IEnumTfDisplayAttributeInfo_Impl, ITfDisplayAttributeInfo,
    ITfDisplayAttributeInfo_Impl, TF_ATTR_INPUT, TF_CT_NONE, TF_DA_COLOR, TF_DISPLAYATTRIBUTE,
    TF_LS_SOLID,
};

use crate::globals::{DllRef, GUID_ATTR_INPUT};
use crate::sta::StaCell;

pub fn input_attribute() -> TF_DISPLAYATTRIBUTE {
    let none = TF_DA_COLOR {
        r#type: TF_CT_NONE,
        ..Default::default()
    };
    TF_DISPLAYATTRIBUTE {
        crText: none,
        crBk: none,
        lsStyle: TF_LS_SOLID,
        fBoldLine: BOOL::from(false),
        crLine: none,
        bAttr: TF_ATTR_INPUT,
    }
}

#[implement(ITfDisplayAttributeInfo)]
pub struct DisplayAttributeInfo {
    _dll: DllRef,
}

impl DisplayAttributeInfo {
    pub fn new() -> Self {
        DisplayAttributeInfo {
            _dll: DllRef::new(),
        }
    }
}

impl ITfDisplayAttributeInfo_Impl for DisplayAttributeInfo_Impl {
    fn GetGUID(&self) -> Result<GUID> {
        Ok(GUID_ATTR_INPUT)
    }

    fn GetDescription(&self) -> Result<BSTR> {
        Ok(BSTR::from("sanmi input"))
    }

    fn GetAttributeInfo(&self, pda: *mut TF_DISPLAYATTRIBUTE) -> Result<()> {
        if pda.is_null() {
            return Err(E_INVALIDARG.into());
        }
        unsafe { *pda = input_attribute() };
        Ok(())
    }

    fn SetAttributeInfo(&self, _pda: *const TF_DISPLAYATTRIBUTE) -> Result<()> {
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        Ok(())
    }
}

/// Enumerates the single display attribute.
#[implement(IEnumTfDisplayAttributeInfo)]
pub struct EnumDisplayAttributeInfo {
    index: StaCell<u32>,
    _dll: DllRef,
}

impl EnumDisplayAttributeInfo {
    pub fn new(index: u32) -> Self {
        EnumDisplayAttributeInfo {
            index: StaCell::new(index),
            _dll: DllRef::new(),
        }
    }
}

const COUNT: u32 = 1;

impl IEnumTfDisplayAttributeInfo_Impl for EnumDisplayAttributeInfo_Impl {
    fn Clone(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(EnumDisplayAttributeInfo::new(*self.index.borrow()).into())
    }

    fn Next(
        &self,
        count: u32,
        out: *mut Option<ITfDisplayAttributeInfo>,
        fetched: *mut u32,
    ) -> Result<()> {
        let mut n = 0;
        let mut index = self.index.borrow_mut();
        while n < count && *index < COUNT {
            if out.is_null() {
                return Err(E_INVALIDARG.into());
            }
            unsafe {
                out.add(n as usize)
                    .write(Some(DisplayAttributeInfo::new().into()))
            };
            n += 1;
            *index += 1;
        }
        if !fetched.is_null() {
            unsafe { *fetched = n };
        }
        if n == count {
            Ok(())
        } else {
            Err(S_FALSE.into())
        }
    }

    fn Reset(&self) -> Result<()> {
        *self.index.borrow_mut() = 0;
        Ok(())
    }

    fn Skip(&self, count: u32) -> Result<()> {
        let mut index = self.index.borrow_mut();
        let next = index.saturating_add(count);
        *index = next.min(COUNT);
        if next <= COUNT {
            Ok(())
        } else {
            Err(S_FALSE.into())
        }
    }
}
