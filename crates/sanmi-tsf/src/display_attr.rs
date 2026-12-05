//! Display attributes: how the composition is drawn (solid underline).

use windows::core::{implement, Result, BOOL, BSTR, GUID};
use windows::Win32::Foundation::{E_INVALIDARG, S_FALSE};
use windows::Win32::UI::TextServices::{
    IEnumTfDisplayAttributeInfo, IEnumTfDisplayAttributeInfo_Impl, ITfDisplayAttributeInfo,
    ITfDisplayAttributeInfo_Impl, TF_ATTR_CONVERTED, TF_ATTR_INPUT, TF_ATTR_OTHER,
    TF_ATTR_TARGET_CONVERTED, TF_CT_NONE, TF_DA_COLOR, TF_DISPLAYATTRIBUTE, TF_LS_DOT, TF_LS_SOLID,
};

use crate::globals::{
    DllRef, GUID_ATTR_CONVERTED, GUID_ATTR_HINT, GUID_ATTR_INPUT, GUID_ATTR_SEGMENT,
};
use crate::sta::StaCell;

/// Attribute for `guid`: thin underline while typing, bold underline for the
/// focused phrase of a conversion, thin underline for the other phrases.
pub fn attribute(guid: &GUID) -> Option<TF_DISPLAYATTRIBUTE> {
    if *guid == GUID_ATTR_INPUT {
        Some(input_attribute())
    } else if *guid == GUID_ATTR_CONVERTED {
        Some(TF_DISPLAYATTRIBUTE {
            fBoldLine: BOOL::from(true),
            bAttr: TF_ATTR_TARGET_CONVERTED,
            ..input_attribute()
        })
    } else if *guid == GUID_ATTR_SEGMENT {
        Some(TF_DISPLAYATTRIBUTE {
            bAttr: TF_ATTR_CONVERTED,
            ..input_attribute()
        })
    } else if *guid == GUID_ATTR_HINT {
        Some(hint_attribute())
    } else {
        None
    }
}

pub const ATTRIBUTES: [GUID; 4] = [
    GUID_ATTR_INPUT,
    GUID_ATTR_CONVERTED,
    GUID_ATTR_SEGMENT,
    GUID_ATTR_HINT,
];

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

/// Dotted underline, no color override (so it stays readable on a dark
/// background). The preview is not part of the committed text.
pub fn hint_attribute() -> TF_DISPLAYATTRIBUTE {
    TF_DISPLAYATTRIBUTE {
        lsStyle: TF_LS_DOT,
        bAttr: TF_ATTR_OTHER,
        ..input_attribute()
    }
}

#[implement(ITfDisplayAttributeInfo)]
pub struct DisplayAttributeInfo {
    guid: GUID,
    _dll: DllRef,
}

impl DisplayAttributeInfo {
    pub fn new(guid: GUID) -> Self {
        DisplayAttributeInfo {
            guid,
            _dll: DllRef::new(),
        }
    }
}

impl ITfDisplayAttributeInfo_Impl for DisplayAttributeInfo_Impl {
    fn GetGUID(&self) -> Result<GUID> {
        Ok(self.guid)
    }

    fn GetDescription(&self) -> Result<BSTR> {
        Ok(BSTR::from(if self.guid == GUID_ATTR_CONVERTED {
            "sanmi focused phrase"
        } else if self.guid == GUID_ATTR_SEGMENT {
            "sanmi phrase"
        } else if self.guid == GUID_ATTR_HINT {
            "sanmi hint"
        } else {
            "sanmi input"
        }))
    }

    fn GetAttributeInfo(&self, pda: *mut TF_DISPLAYATTRIBUTE) -> Result<()> {
        if pda.is_null() {
            return Err(E_INVALIDARG.into());
        }
        unsafe { *pda = attribute(&self.guid).unwrap_or_else(input_attribute) };
        Ok(())
    }

    fn SetAttributeInfo(&self, _pda: *const TF_DISPLAYATTRIBUTE) -> Result<()> {
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        Ok(())
    }
}

/// Enumerates the display attributes.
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

const COUNT: u32 = ATTRIBUTES.len() as u32;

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
                out.add(n as usize).write(Some(
                    DisplayAttributeInfo::new(ATTRIBUTES[*index as usize]).into(),
                ))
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
