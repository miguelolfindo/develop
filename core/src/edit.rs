//! The main sliders of an edit.

use crate::color::{KELVIN_DEFAULT, KELVIN_MAX, KELVIN_MIN};
use crate::dvlp::VALUES;

/// Baseline exposure (stops) applied before the profile's tone curve.
/// It is not stored in the raw file or in the .dcp, so it is a constant here: +0.35 is
/// exactly what the camera-matching profiles cancel with their -0.35 offset. `--baseline` overrides it for testing.
pub const BASELINE_EXPOSURE: f32 = 0.35;

/// Extra baseline exposure (stops) for some cameras' raw files beyond the common one; models
/// not listed get 0.
pub const MODEL_BASELINE: [(&str, &str, f32); 3] = [("panasonic", "dc-g9", 0.33), ("panasonic", "dc-gh6", -0.27), ("panasonic", "dc-s5", -0.3)];

pub fn maker_baseline(make: &str, model: &str) -> f32 {
    let (make, model) = (make.to_lowercase(), model.to_lowercase());
    MODEL_BASELINE.iter().find(|(mk, md, _)| make.starts_with(mk) && model == *md).map_or(0.0, |&(_, _, ev)| ev)
}

/// How much brighter than its data a raw opens (stops): what the file states (`stated`: a DNG
/// does), else the common baseline, the camera's own extra and `compensation` for how the camera
/// recorded it (see the engine's `raw::exposure_compensation_of`).
pub fn opening_exposure(stated: Option<f32>, make: &str, model: &str, compensation: f32) -> f32 {
    stated.unwrap_or(BASELINE_EXPOSURE + (maker_baseline(make, model) + compensation))
}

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
