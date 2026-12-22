//! Perspective correction (Transform) settings as an edit stores them. The correction itself is in
//! the engine's `transform`.

/// Vertical, Horizontal, Aspect, Scale (%), X Offset, Y Offset.
pub type Settings = [f32; 6];
pub const DEFAULT: Settings = [0.0, 0.0, 0.0, 100.0, 0.0, 0.0];

/// Name, range, default, unit, what it does.
pub const SLIDERS: [(&str, f32, f32, f32, &str, &str); 6] = [
    ("Vertical", -100.0, 100.0, 0.0, "", "Tilts the photo forward or back: move left when buildings lean in at the top"),
    ("Horizontal", -100.0, 100.0, 0.0, "", "Turns the photo left or right, for a wall seen at an angle"),
    ("Aspect", -100.0, 100.0, 0.0, "", "Stretches the photo wider (right) or taller (left), after a strong correction"),
    ("Scale", 50.0, 150.0, 100.0, "%", "Makes the corrected photo bigger or smaller in the frame"),
    ("X Offset", -100.0, 100.0, 0.0, "", "Moves the photo left or right"),
    ("Y Offset", -100.0, 100.0, 0.0, "", "Moves the photo up or down"),
];

pub fn is_identity(s: &Settings) -> bool {
    s.iter().zip(DEFAULT).all(|(a, b)| (a - b).abs() < 1e-4)
}

pub fn clamp(s: Settings) -> Settings {
    std::array::from_fn(|i| if s[i].is_finite() { s[i].clamp(SLIDERS[i].1, SLIDERS[i].2) } else { DEFAULT[i] })
}
