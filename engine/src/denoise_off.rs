//! AI noise reduction, left out of this build (the `ai` feature is off): asking for it says so.

pub struct Denoised {
    pub rgb: Vec<f32>,
    pub note: String,
}

const OFF: &str = "AI noise reduction is not part of this build.";

pub fn run(_planes: &[Vec<f32>; 4], _width: usize, _height: usize) -> Result<Denoised, String> {
    Err(OFF.to_owned())
}

pub fn run_linear(_rgb: &[f32], _width: usize, _height: usize) -> Result<Denoised, String> {
    Err(OFF.to_owned())
}

pub fn progress() -> Option<(u32, u32)> {
    None
}
