//! The part of Develop every app shares, the phone apps included: the `.dvlp` edit file, the
//! settings it holds, white balance, and the library list. Nothing to draw or decode with, so it
//! builds for any phone; the engine builds on it.

pub mod clock;
pub mod color;
pub mod credits;
pub mod crop;
pub mod dvlp;
pub mod edit;
pub mod keywords;
pub mod lens;
pub mod find_server;
pub mod gallery_edits;
pub mod groups;
pub mod library;
pub mod list_file;
pub mod areas;
pub mod look_run;
pub mod masks;
pub mod offline;
pub mod phone;
pub mod phone_search;
pub mod apart;
pub mod removals;
pub mod search;
pub mod spots;
pub mod strangers;
pub mod thumbs;
pub mod tone;
pub mod transform;
pub mod unsaved;
pub mod waiting;

#[cfg(feature = "phones")]
uniffi::setup_scaffolding!("develop_core");
