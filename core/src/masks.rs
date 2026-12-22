//! Masks as an edit stores them: slider values and the brush strokes that make each one, never
//! pixels. Drawing them is in the engine's `masks`.

/// The most masks a photo can have (the shader's texture has this many layers).
pub const MAX_MASKS: usize = 8;

/// The sliders a mask has, in the order stored: name, range, step, unit.
pub const SLIDERS: [(&str, f32, f32, &str); 12] = [
    ("Temp", -100.0, 100.0, ""),
    ("Tint", -100.0, 100.0, ""),
    ("Exposure", -4.0, 4.0, " EV"),
    ("Contrast", -100.0, 100.0, ""),
    ("Highlights", -100.0, 100.0, ""),
    ("Shadows", -100.0, 100.0, ""),
    ("Whites", -100.0, 100.0, ""),
    ("Blacks", -100.0, 100.0, ""),
    ("Texture", -100.0, 100.0, ""),
    ("Clarity", -100.0, 100.0, ""),
    ("Dehaze", -100.0, 100.0, ""),
    ("Saturation", -100.0, 100.0, ""),
];
pub const LOCAL: usize = SLIDERS.len();
pub const TEMP: usize = 0;
pub const TINT: usize = 1;
pub const EXPOSURE: usize = 2;
pub const CONTRAST: usize = 3;

/// One brush stroke.
#[derive(Clone, PartialEq, Debug)]
pub struct Stroke {
    pub points: Vec<[f32; 2]>,
    /// Brush radius as a fraction of the picture's height.
    pub radius: f32,
    /// Soft edge, as a fraction of the radius (0 hard, 1 soft all the way in).
    pub feather: f32,
    /// How much one stroke paints in (or takes out), 0..1.
    pub flow: f32,
    pub erase: bool,
    /// Follow edges (Auto Mask).
    pub auto: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Mask {
    pub name: String,
    /// Shown and applied (the eye in the list).
    pub on: bool,
    pub values: [f32; LOCAL],
    pub strokes: Vec<Stroke>,
}

impl Mask {
    pub fn new(name: String) -> Self {
        Self { name, on: true, values: [0.0; LOCAL], strokes: Vec::new() }
    }

    /// True when it changes nothing (no strokes painted in, or every slider at 0).
    pub fn is_idle(&self) -> bool {
        !self.on || self.values.iter().all(|v| v.abs() < 1e-4) || !self.strokes.iter().any(|s| !s.erase)
    }
}

/// A name for a new mask: "Mask 1", "Mask 2"... the first not taken.
pub fn next_name(masks: &[Mask]) -> String {
    (1..).map(|n| format!("Mask {n}")).find(|n| !masks.iter().any(|m| &m.name == n)).unwrap_or_default()
}

/// Names may not hold the characters the stored form uses.
fn clean(name: &str) -> String {
    let s: String = name.chars().filter(|c| !matches!(c, ';' | '|' | '/' | ',' | '\t' | '\n' | '\r')).collect();
    let s = s.trim();
    if s.is_empty() { "Mask".to_owned() } else { s.chars().take(40).collect() }
}

/// The stored form, one field of a settings line: masks separated by `;`, each
/// `name|on|values|strokes`, values separated by `,`, strokes by `/`, each stroke
/// `radius,feather,flow,erase,auto,x,y,x,y...`.
pub fn to_field(masks: &[Mask]) -> String {
    masks
        .iter()
        .map(|m| {
            let values: Vec<String> = m.values.iter().map(|v| format!("{}", (v * 1000.0).round() / 1000.0)).collect();
            let strokes: Vec<String> = m
                .strokes
                .iter()
                .map(|s| {
                    let mut parts = vec![format!("{:.5}", s.radius), format!("{:.3}", s.feather), format!("{:.3}", s.flow), (s.erase as u8).to_string(), (s.auto as u8).to_string()];
                    for p in &s.points {
                        parts.push(format!("{:.5}", p[0]));
                        parts.push(format!("{:.5}", p[1]));
                    }
                    parts.join(",")
                })
                .collect();
            format!("{}|{}|{}|{}", clean(&m.name), m.on as u8, values.join(","), strokes.join("/"))
        })
        .collect::<Vec<_>>()
        .join(";")
}

pub fn from_field(text: &str) -> Vec<Mask> {
    let number = |s: &str| s.trim().parse::<f32>().ok().filter(|v| v.is_finite());
    text.split(';')
        .filter_map(|m| {
            let mut parts = m.split('|');
            let name = clean(parts.next()?);
            let on = parts.next()? != "0";
            let mut values = [0.0; LOCAL];
            for (i, v) in parts.next()?.split(',').enumerate().take(LOCAL) {
                values[i] = number(v).unwrap_or(0.0).clamp(SLIDERS[i].1, SLIDERS[i].2);
            }
            let strokes = parts
                .next()
                .unwrap_or("")
                .split('/')
                .filter_map(|s| {
                    let n: Vec<f32> = s.split(',').filter_map(number).collect();
                    if n.len() < 7 {
                        return None;
                    }
                    let points = n[5..].chunks_exact(2).map(|p| [p[0], p[1]]).collect();
                    Some(Stroke { radius: n[0].clamp(0.0005, 1.0), feather: n[1].clamp(0.0, 1.0), flow: n[2].clamp(0.0, 1.0), erase: n[3] > 0.5, auto: n[4] > 0.5, points })
                })
                .collect();
            Some(Mask { name, on, values, strokes })
        })
        .take(MAX_MASKS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_round_trip() {
        let mut m = Mask::new("Sky".into());
        m.values[EXPOSURE] = -0.75;
        m.values[11] = 30.0;
        m.strokes.push(Stroke { points: vec![[0.1, 0.2], [0.3, 0.25]], radius: 0.05, feather: 0.5, flow: 0.8, erase: false, auto: true });
        m.strokes.push(Stroke { points: vec![[0.2, 0.2]], radius: 0.02, feather: 1.0, flow: 1.0, erase: true, auto: false });
        let mut off = Mask::new("Face".into());
        off.on = false;
        let masks = vec![m, off];
        let back = from_field(&to_field(&masks));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].name, "Sky");
        assert_eq!(back[0].values, masks[0].values);
        assert_eq!(back[0].strokes, masks[0].strokes);
        assert!(!back[1].on);
        assert!(from_field("").is_empty());
    }
}
