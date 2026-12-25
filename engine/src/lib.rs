//! The Develop engine: opening raw files and pictures, colour profiles, the GPU pipeline that
//! renders an edit, Auto, and the `.dvlp` edit format. It needs no window, so the desktop app,
//! the phone app and the file-server tool all use the same one.

#[cfg(feature = "helper")]
pub mod auto_words;
pub mod crop;
pub mod dcp;
#[cfg(feature = "ai")]
pub mod denoise;
#[cfg(not(feature = "ai"))]
#[path = "denoise_off.rs"]
pub mod denoise;
pub mod edit;
pub mod files;
pub mod folders;
#[cfg(feature = "helper")]
pub mod helper;
pub mod heic;
pub mod lens;
#[cfg(feature = "look")]
pub mod look;
pub mod looks;
pub mod map;
pub mod masks;
pub mod meta;
pub mod pipeline;
pub mod profile;
pub mod raw;
pub mod render;
pub mod shrink;
pub mod spots;
pub mod threads;
pub mod tone;
pub mod transform;
#[cfg(feature = "raws")]
mod wide;
pub mod workcopy;

// The edit file and the colour maths the phone apps use too.
pub use develop_core::{clock, color, credits, dvlp, find_server, keywords, library, list_file, phone_search, search, thumbs};
pub use wgpu;
