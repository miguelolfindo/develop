//! The main sliders of an edit.

use crate::color::{KELVIN_DEFAULT, KELVIN_MAX, KELVIN_MIN};
use crate::dvlp::VALUES;

#[derive(Clone, Copy, PartialEq)]
pub struct Adjust {
    pub kelvin: f32,
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub whites: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub blacks: f32,
}

impl Default for Adjust {
    fn default() -> Self {
        Self {
            kelvin: KELVIN_DEFAULT,
            exposure: 0.0,
            contrast: 1.0,
            saturation: 0.0,
            vibrance: 0.0,
            whites: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            blacks: 0.0,
        }
    }
}

impl Adjust {
    pub fn to_array(self) -> [f32; VALUES] {
        [
            self.kelvin,
            self.exposure,
            self.contrast,
            self.saturation,
            self.vibrance,
            self.whites,
            self.highlights,
            self.shadows,
            self.blacks,
        ]
    }

    pub fn from_array(v: [f32; VALUES]) -> Self {
        Self {
            kelvin: v[0].clamp(KELVIN_MIN, KELVIN_MAX),
            exposure: v[1].clamp(-5.0, 5.0),
            contrast: v[2].clamp(0.5, 2.0),
            saturation: v[3].clamp(-100.0, 100.0),
            vibrance: v[4].clamp(-100.0, 100.0),
            whites: v[5].clamp(-100.0, 100.0),
            highlights: v[6].clamp(-100.0, 100.0),
            shadows: v[7].clamp(-100.0, 100.0),
            blacks: v[8].clamp(-100.0, 100.0),
        }
    }
}
