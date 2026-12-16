//! Auto: one-click looks (Neutral, Portrait, Punchy), worked out for each photo from how bright
//! and colourful it is before any edit. They set the Tone sliders, Vibrance and Saturation;
//! white balance has its own Auto.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Look {
    Neutral,
    Portrait,
    Punchy,
}

pub const LOOKS: [(Look, &str, &str); 3] = [
    (Look::Neutral, "Neutral", "Evens out the photo's brightness and contrast, without a style of its own"),
    (Look::Portrait, "Portrait", "Neutral, but softer and a little brighter, with gentler colour. It does not look for faces"),
    (Look::Punchy, "Punchy", "Neutral, with more contrast, deeper blacks and stronger colour"),
];

/// Slider values, on the sliders' own scales: Exposure, Contrast, Highlights, Shadows, Whites,
/// Blacks, Vibrance, Saturation.
pub type Values = [f32; 8];
pub const LIMITS: Values = [5.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0];

/// What a photo is like before any edit: brightness in stops from middle grey at five points
/// (2, 10, 50, 90 and 98 percent of the pixels are darker), and how colourful it is (0..1).
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    pub p2: f32,
    pub p10: f32,
    pub p50: f32,
    pub p90: f32,
    pub p98: f32,
    pub colour: f32,
}

/// `pixels`: linear light, middle grey at 0.18.
pub fn facts(pixels: &[[f32; 3]]) -> Option<Facts> {
    if pixels.is_empty() {
        return None;
    }
    let mut colour = 0.0;
    let mut stops: Vec<f32> = pixels
        .iter()
        .map(|&[r, g, b]| {
            let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
            colour += (hi - lo) / (hi + 1e-4);
            ((0.2126 * r + 0.7152 * g + 0.0722 * b).max(1e-4) / 0.18).log2()
        })
        .collect();
    stops.sort_by(f32::total_cmp);
    let at = |f: f32| stops[((stops.len() - 1) as f32 * f) as usize];
    Some(Facts { p2: at(0.02), p10: at(0.1), p50: at(0.5), p90: at(0.9), p98: at(0.98), colour: colour / pixels.len() as f32 })
}

/// A finished picture's screen value (0..1) as approximate scene light: the sRGB encoding and a
/// typical contrast curve undone.
pub fn scene_light(screen: f32) -> f32 {
    let linear = if screen <= 0.04045 { screen / 12.92 } else { ((screen + 0.055) / 1.055).powf(2.4) };
    let y = linear / 1.511;
    (0.511 * y / (1.0 - y)).powf(1.0 / 1.2).max(1e-5)
}

fn neutral(f: &Facts) -> Values {
    // Half way to a middle brightness, so a night photo stays a night photo.
    let middle = f.p50 * 0.7 + (f.p10 + f.p90) / 2.0 * 0.3;
    let ev = ((-0.5 - middle) * 0.5).clamp(-1.2, 1.5).min((1.9 - f.p90).max(0.0));
    let (top, low, floor, spread) = (f.p98 + ev, f.p10 + ev, f.p2 + ev, f.p90 - f.p10);
    [
        ev,
        ((3.4 - spread) * 10.0).clamp(0.0, 19.0),
        -((top - 1.2) * 45.0).clamp(0.0, 60.0),
        ((-2.6 - low) * 16.0).clamp(0.0, 45.0),
        ((1.7 - top) * 30.0).clamp(0.0, 30.0),
        -((floor + 4.6) * 10.0).clamp(0.0, 25.0),
        ((0.42 - f.colour) * 60.0).clamp(0.0, 18.0),
        0.0,
    ]
}

/// The slider values of `look` for a photo.
pub fn values(look: Look, f: &Facts) -> Values {
    let mut v = neutral(f);
    match look {
        Look::Neutral => {}
        Look::Portrait => {
            v[0] += 0.15;
            v[1] -= 10.0;
            v[2] -= 10.0;
            v[3] += 12.0;
            v[5] *= 0.5;
            v[6] = v[6] * 0.5 + 4.0;
            v[7] -= 3.0;
        }
        Look::Punchy => {
            v[1] += 34.0;
            v[2] -= 8.0;
            v[5] -= 12.0;
            v[6] += 22.0;
            v[7] += 4.0;
        }
    }
    for (i, value) in v.iter_mut().enumerate() {
        // Whole numbers (Exposure in steps of 0.05), and nothing too small to see.
        let (step, least) = if i == 0 { (0.05, 0.1) } else { (1.0, 2.0) };
        let rounded = (*value / step).round() * step;
        *value = if rounded.abs() < least - 1e-4 { 0.0 } else { rounded.clamp(-LIMITS[i], LIMITS[i]) };
    }
    v
}

/// A look put on the open photo, and how strongly (0..100).
#[derive(Clone, Copy, Debug)]
pub struct Active {
    pub look: Look,
    pub values: Values,
    pub strength: f32,
}

impl Active {
    /// `current` slider values after Strength moves to `strength`: each moves by its share of
    /// the look, so changes made by hand since then stay.
    pub fn with_strength(&mut self, strength: f32, current: Values) -> Values {
        let change = (strength - self.strength) / 100.0;
        self.strength = strength;
        std::array::from_fn(|i| (current[i] + self.values[i] * change).clamp(-LIMITS[i], LIMITS[i]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(stops: f32) -> [f32; 3] {
        [0.18 * stops.exp2(); 3]
    }

    /// Tones spread evenly from `lo` to `hi` stops.
    fn spread(lo: f32, hi: f32) -> Facts {
        let p: Vec<[f32; 3]> = (0..1000).map(|i| grey(lo + (hi - lo) * i as f32 / 999.0)).collect();
        facts(&p).unwrap()
    }

    #[test]
    fn dark_photos_go_brighter_but_stay_dark() {
        let night = spread(-8.0, -1.0);
        let v = values(Look::Neutral, &night);
        assert!(v[0] > 0.5 && v[0] <= 1.5, "{v:?}");
        assert!(night.p50 + v[0] < -2.0, "{v:?}");
        assert!(v[3] > 0.0, "{v:?}");
    }

    #[test]
    fn bright_photos_are_not_pushed_further() {
        let v = values(Look::Neutral, &spread(-2.0, 3.0));
        assert!(v[0] <= 0.0 && v[2] < 0.0, "{v:?}");
    }

    #[test]
    fn looks_differ_the_right_way() {
        let f = spread(-5.0, 1.0);
        let (n, portrait, punchy) = (values(Look::Neutral, &f), values(Look::Portrait, &f), values(Look::Punchy, &f));
        assert!(portrait[1] < n[1] && punchy[1] > n[1]);
        assert!(portrait[6] < punchy[6]);
    }

    #[test]
    fn strength_keeps_changes_made_by_hand() {
        let v = values(Look::Punchy, &spread(-5.0, 1.0));
        let mut active = Active { look: Look::Punchy, values: v, strength: 100.0 };
        let mut now = v;
        now[0] += 0.3;
        let off = active.with_strength(0.0, now);
        assert!((off[0] - 0.3).abs() < 1e-4 && off[1].abs() < 1e-3, "{off:?}");
        let back = active.with_strength(100.0, off);
        assert!(back.iter().zip(now).all(|(a, b)| (a - b).abs() < 1e-3));
    }

    #[test]
    fn an_empty_picture_has_no_facts() {
        assert!(facts(&[]).is_none());
    }
}
