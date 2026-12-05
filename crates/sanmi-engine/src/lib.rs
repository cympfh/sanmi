//! Platform-independent core of the sanmi IME.
//!
//! The Windows TSF text service (`sanmi-tsf`) is a thin shell around
//! [`Engine`]. Everything here builds and is tested on any OS.

pub mod config;
pub mod convert;
pub mod dict;
pub mod engine;
pub mod kana;
pub mod keys;
pub mod layout;
pub mod zh;

pub use config::{Action, Bindings, Config, ConfigError, DisplayMode, HintMode};
pub use convert::Candidate;
pub use dict::Dictionary;
pub use engine::{
    CandidatePage, Composition, CompositionDisplay, Conversion, Engine, Response, Segment,
    SegmentView, Views,
};
pub use kana::{KanaPiece, KanaTable, KanaView};
pub use keys::{Key, KeyEvent, KeySpec, Modifiers};
pub use layout::{KeyMap, Language, LanguageLayout, Layouts};
pub use zh::ZhDictionary;
