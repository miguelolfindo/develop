//! Tone Curve and Color Mixer settings as an edit stores them. What the shader needs from them is
//! worked out in the engine's `tone`.

/// The Color Mixer's colours: name, hue centre in degrees, and a swatch for the panel.
pub const COLOURS: [(&str, f32, [u8; 3]); 8] = [
    ("Red", 0.0, [0xE0, 0x4A, 0x3C]),
    ("Orange", 30.0, [0xEB, 0x8A, 0x2E]),
    ("Yellow", 60.0, [0xE8, 0xCF, 0x3A]),
    ("Green", 120.0, [0x5C, 0xB8, 0x4A]),
    ("Aqua", 180.0, [0x3F, 0xC4, 0xC4]),
    ("Blue", 240.0, [0x3F, 0x72, 0xE0]),
    ("Purple", 280.0, [0x8E, 0x55, 0xD8]),
    ("Magenta", 320.0, [0xD6, 0x4F, 0xB3]),
];

/// The point curve with nothing changed.
pub fn identity_curve() -> Vec<[f32; 2]> {
    vec![[0.0, 0.0], [1.0, 1.0]]
}

/// True when the curve and regions leave every tone as it is.
pub fn curve_is_identity(points: &[[f32; 2]], parametric: &[f32; 4]) -> bool {
    parametric.iter().all(|v| v.abs() < 1e-3) && points.iter().all(|p| (p[0] - p[1]).abs() < 1e-4)
}

/// The point curve as a sidecar field: `x,y;x,y;...`.
pub fn curve_to_field(points: &[[f32; 2]]) -> String {
    points.iter().map(|p| format!("{:.4},{:.4}", p[0], p[1])).collect::<Vec<_>>().join(";")
}

pub fn curve_from_field(text: &str) -> Vec<[f32; 2]> {
    let mut points: Vec<[f32; 2]> = text
        .split(';')
        .filter_map(|item| {
            let (x, y) = item.split_once(',')?;
            let (x, y) = (x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?);
            (x.is_finite() && y.is_finite()).then(|| [x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)])
        })
        .take(32)
        .collect();
    points.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal));
    if points.len() < 2 {
        identity_curve()
    } else {
        points
    }
}

/// Numbers as one comma-separated field, and back (missing ones become 0).
pub fn numbers_to_field(values: &[f32]) -> String {
    values.iter().map(|v| format!("{v}")).collect::<Vec<_>>().join(",")
}

pub fn numbers_from_field<const N: usize>(text: &str, lo: f32, hi: f32) -> [f32; N] {
    let mut out = [0.0; N];
    for (slot, item) in out.iter_mut().zip(text.split(',')) {
        *slot = item.trim().parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(lo, hi);
    }
    out
}
