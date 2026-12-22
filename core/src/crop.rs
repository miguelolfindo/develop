//! The crop as an edit stores it: a rectangle `[x0, y0, x1, y1]`, 0..1 across and down the picture
//! (see the engine's `crop` for how it lies on a turned or straightened one).

pub type Rect = [f32; 4];
pub const FULL: Rect = [0.0, 0.0, 1.0, 1.0];
