//! Auto for the phone apps: the computer's own looks (see `../engine/src/auto.rs`), worked out for
//! the open photo.
//!
//! Every call takes the photo's settings and gives the whole new settings back; draw, save and undo
//! them like any other change. With them comes a `LookOn`: keep its `note` with the photo's other
//! notes and hand it back when the person moves Strength, takes the look off or picks another one.
//! Once the photo is closed or another edit put on it, forget the note, as the computer does.

use develop_core::dvlp::Saved;
use develop_core::phone::{self, Settings};
use develop_engine::auto::{self, Canvas, Denoise, Dials};
use develop_engine::edit::Adjust;
use develop_engine::looks::{self, Active, Look};

use crate::{failed, read, with_room, DrawError, DrawnPhoto};

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AutoLook {
    Neutral,
    Portrait,
    Punchy,
    DeLog,
}

/// A look for the person to choose.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AutoChoice {
    pub look: AutoLook,
    pub name: String,
    /// What it does, in a line.
    pub hint: String,
}

/// The look a photo has on.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LookOn {
    pub look: AutoLook,
    /// 0 to 100.
    pub strength: f32,
    /// All of it as text, to keep.
    pub note: String,
}

/// The photo's settings with a look on.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Looked {
    pub settings: Settings,
    pub on: LookOn,
}

impl From<AutoLook> for Look {
    fn from(l: AutoLook) -> Look {
        match l {
            AutoLook::Neutral => Look::Neutral,
            AutoLook::Portrait => Look::Portrait,
            AutoLook::Punchy => Look::Punchy,
            AutoLook::DeLog => Look::DeLog,
        }
    }
}

impl From<Look> for AutoLook {
    fn from(l: Look) -> AutoLook {
        match l {
            Look::Neutral => AutoLook::Neutral,
            Look::Portrait => AutoLook::Portrait,
            Look::Punchy => AutoLook::Punchy,
            Look::DeLog => AutoLook::DeLog,
        }
    }
}

impl From<Active> for LookOn {
    fn from(a: Active) -> LookOn {
        LookOn { look: a.look.into(), strength: a.strength, note: a.to_text() }
    }
}

/// The looks there are, in the order to show them.
#[uniffi::export]
pub fn auto_looks() -> Vec<AutoChoice> {
    looks::LOOKS.iter().map(|&(look, name, hint)| AutoChoice { look: look.into(), name: name.to_owned(), hint: hint.to_owned() }).collect()
}

/// Changes when an update makes the looks come out differently: when Auto on several photos goes on
/// after an update, the rest would not match the photos already done.
#[uniffi::export]
pub fn auto_looks_version() -> u32 {
    looks::VERSION
}

/// The look in a note. None: it isn't one this version knows.
#[uniffi::export]
pub fn look_in(note: String) -> Option<LookOn> {
    Active::from_text(&note).map(LookOn::from)
}

/// Settings with Auto's sliders taken out to work on.
struct Edit {
    saved: Saved,
    newer: Vec<String>,
    adjust: Adjust,
    as_shot: f32,
}

impl Edit {
    fn new(settings: &Settings, as_shot: f32) -> Result<Self, DrawError> {
        let saved = read(settings)?;
        let mut values = saved.values;
        // (0: the camera's own.)
        if values[0] <= 0.0 {
            values[0] = as_shot;
        }
        Ok(Edit { adjust: Adjust::from_array(values), saved, newer: settings.newer.clone(), as_shot })
    }

    fn settings(mut self) -> Settings {
        let own = self.saved.values[0] <= 0.0 && self.adjust.kelvin == self.as_shot;
        self.saved.values = self.adjust.to_array();
        if own {
            self.saved.values[0] = 0.0;
        }
        phone::settings(&self.saved, self.newer)
    }
}

/// For what needs no drawing.
impl Canvas for Edit {
    fn dials(&mut self) -> Dials<'_> {
        let s = &mut self.saved;
        Dials { adjust: &mut self.adjust, presence: &mut s.presence, tint: &mut s.tint, luminance: &mut s.sharpen[4], curve: &mut s.curve }
    }

    fn as_shot(&self) -> f32 {
        self.as_shot
    }

    fn size(&self) -> (u32, u32) {
        (0, 0)
    }

    fn draw(&mut self, _part: [f32; 4], _width: u32, _height: u32) -> Option<Vec<u8>> {
        None
    }
}

fn from_note(note: &str) -> Result<Active, DrawError> {
    Active::from_text(note).ok_or_else(|| failed("That is not a look this version knows.".to_owned()))
}

#[uniffi::export]
impl DrawnPhoto {
    /// Work `look` out for this photo and put it on `settings`, at `strength` (100: all of it).
    /// `was`: the note of the look it has on, which this one replaces. It draws the photo small many
    /// times, so call it off the main thread.
    ///
    /// AI Denoise is the computer's: a noisy photo gets Luminance noise reduction instead, unless its
    /// settings have AI Denoise on already.
    #[uniffi::method(default(was = None))]
    pub fn put_look_on(&self, settings: Settings, look: AutoLook, strength: f32, was: Option<String>) -> Result<Looked, DrawError> {
        let was = was.as_deref().map(from_note).transpose()?;
        with_room(|| {
            let mut photo = self.photo();
            let mut edit = Edit::new(&settings, photo.color.as_shot_kelvin)?;
            photo.set_edit(&self.gpu, Some(&edit.saved), 0.0).map_err(failed)?;
            let denoise = Denoise { can: false, on: edit.saved.denoise };
            let mut canvas = photo.canvas(&self.gpu);
            let strength = if strength.is_finite() { strength.clamp(0.0, 100.0) } else { 100.0 };
            let on = auto::put_on(look.into(), strength, was, denoise, &mut canvas).ok_or_else(|| failed("The photo could not be drawn.".to_owned()))?;
            let (from, to) = (canvas.dials(), edit.dials());
            (*to.adjust, *to.presence, *to.tint, *to.luminance, *to.curve) = (*from.adjust, *from.presence, *from.tint, *from.luminance, from.curve.clone());
            Ok(Looked { settings: edit.settings(), on: on.into() })
        })
    }

    /// Move the strength of the look `note` says is on. Quick enough for a slider: nothing is drawn.
    /// Changes made by hand since the look was put on stay.
    pub fn set_look_strength(&self, settings: Settings, note: String, strength: f32) -> Result<Looked, DrawError> {
        let mut on = from_note(&note)?;
        let mut edit = Edit::new(&settings, self.photo().color.as_shot_kelvin)?;
        let strength = if strength.is_finite() { strength.clamp(0.0, 100.0) } else { on.strength };
        auto::set_strength(&mut on, strength, &mut edit);
        Ok(Looked { settings: edit.settings(), on: on.into() })
    }

    /// Take the look off: the Tone sliders, Vibrance and Saturation go to 0, the others back to
    /// what they were.
    pub fn take_look_off(&self, settings: Settings, note: String) -> Result<Settings, DrawError> {
        let on = from_note(&note)?;
        let mut edit = Edit::new(&settings, self.photo().color.as_shot_kelvin)?;
        auto::take_off(on, &mut edit);
        Ok(edit.settings())
    }
}
