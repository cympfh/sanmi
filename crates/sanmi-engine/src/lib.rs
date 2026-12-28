//! Platform-independent core of the sanmi IME.
//!
//! The Windows TSF text service (`sanmi-tsf`) is a thin shell around
//! [`Engine`]. Everything here builds and is tested on any OS.

pub mod completion;
pub mod config;
pub mod convert;
pub mod dict;
pub mod emoji;
pub mod en;
pub mod engine;
pub mod eval;
pub mod jaextra;
pub mod kana;
pub mod keys;
pub mod layout;
pub mod learn;
pub mod numerals;
pub mod punct;
pub mod seg;
pub mod smart;
pub mod userdict;
pub mod userdict_io;
pub mod words_en;
pub mod zh;

#[cfg(test)]
mod completion_tests;
#[cfg(test)]
mod emoji_tests;
#[cfg(test)]
mod hint_agreement_tests;
#[cfg(test)]
mod learning_tests;
#[cfg(test)]
mod registration_tests;
#[cfg(test)]
mod sanmi_dict_tests;
#[cfg(test)]
mod segment_language_tests;
#[cfg(test)]
mod segmentation_tests;
#[cfg(test)]
mod shift_preview_tests;
#[cfg(test)]
mod smart_tests;
#[cfg(test)]
mod space_between_tests;

#[cfg(test)]
mod bracket_pair_tests;

pub use config::{
    Action, Bindings, Config, ConfigError, DisplayMode, HintMode, ShiftPreview, ShiftPreviewSetting,
};
pub use convert::Candidate;
pub use dict::Dictionary;
pub use en::EnDictionary;
pub use engine::{
    CandidatePage, Composition, Conversion, Engine, Hints, Response, Segment, SegmentView, Views,
};
pub use jaextra::ExtraDictionary;
pub use kana::{KanaPiece, KanaTable, KanaView};
pub use keys::{Key, KeyEvent, KeySpec, Modifiers};
pub use layout::{KeyMap, Language, LanguageLayout, Layouts};
pub use learn::{
    history_location, history_location_from_env, HistoryLocation, Learner, SharedLearner, Snapshot,
    WordIndex,
};
pub use punct::{JaPreset, PunctMap, PunctSettings, ZhPreset};
pub use userdict::{SharedUserDict, UserDict};
pub use zh::ZhDictionary;
