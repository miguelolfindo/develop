//! Auto: one-click looks (Neutral, Portrait, Punchy), worked out for each photo by drawing it small
//! and reading its histogram after every step, the way one would by hand: the bulk of the picture
//! to the middle, the whites out to the right end, the blacks to the left end, then white balance,
//! colour, detail and noise, and a last trim of both ends.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Look {
    Neutral,
    Portrait,
    Punchy,
}

pub const LOOKS: [(Look, &str, &str); 3] = [
    (Look::Neutral, "Neutral", "Evens out the photo's brightness, contrast and colour, without a style of its own"),
    (Look::Portrait, "Portrait", "Neutral, but softer and a little brighter, with gentler colour and detail"),
    (Look::Punchy, "Punchy", "Neutral, with more contrast, deeper blacks, stronger colour and crisper detail"),
];

/// Slider values, on the sliders' own scales.
pub type Values = [f32; COUNT];
pub const COUNT: usize = 14;
pub const EXPOSURE: usize = 0;
pub const CONTRAST: usize = 1;
pub const HIGHLIGHTS: usize = 2;
pub const SHADOWS: usize = 3;
pub const WHITES: usize = 4;
pub const BLACKS: usize = 5;
pub const VIBRANCE: usize = 6;
pub const SATURATION: usize = 7;
/// The sliders up to here are set outright; the rest are changes to what the photo already has.
pub const REPLACED: usize = 8;
pub const TEXTURE: usize = 8;
pub const CLARITY: usize = 9;
pub const DEHAZE: usize = 10;
/// Temperature as a difference from the camera's own, in mired (equal steps look equal).
pub const WARMTH: usize = 11;
pub const TINT: usize = 12;
pub const LUMINANCE_NOISE: usize = 13;
pub const LIMITS: Values = [5.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 500.0, 150.0, 100.0];

/// What the picture looks like on screen with some slider values: brightness levels (0..255).
#[derive(Clone, Debug)]
pub struct Histogram {
    levels: Vec<f32>,
    /// The darkest of the three colours in each pixel: high everywhere means haze.
    darkest: Vec<f32>,
    /// Share of the picture (0..1) where a colour has reached the top.
    pub clipped: f32,
    /// How colourful it is (0..1).
    pub colour: f32,
}

impl Histogram {
    pub fn new(rgb: &[u8]) -> Option<Histogram> {
        let n = rgb.len() / 3;
        if n == 0 {
            return None;
        }
        let (mut levels, mut darkest) = (Vec::with_capacity(n), Vec::with_capacity(n));
        let (mut clipped, mut colour) = (0usize, 0.0f32);
        for p in rgb.chunks_exact(3) {
            let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
            let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
            levels.push(0.2126 * r + 0.7152 * g + 0.0722 * b);
            darkest.push(lo);
            clipped += (hi >= 254.0) as usize;
            // Nearly black pixels have no colour worth counting.
            colour += (hi - lo) / hi.max(24.0);
        }
        levels.sort_by(f32::total_cmp);
        darkest.sort_by(f32::total_cmp);
        Some(Histogram { levels, darkest, clipped: clipped as f32 / n as f32, colour: colour / n as f32 })
    }

    /// The level that a share `q` (0..1) of the picture is darker than.
    pub fn at(&self, q: f32) -> f32 {
        self.levels[((self.levels.len() - 1) as f32 * q) as usize]
    }

    /// Share of the picture at `level` or brighter.
    fn above(&self, level: f32) -> f32 {
        (self.levels.len() - self.levels.partition_point(|&l| l < level)) as f32 / self.levels.len() as f32
    }

    /// Share of the picture darker than `level`.
    fn below(&self, level: f32) -> f32 {
        self.levels.partition_point(|&l| l < level) as f32 / self.levels.len() as f32
    }

    /// Where the bulk of the picture sits: the middle two thirds of the pixels.
    fn bulk(&self) -> (f32, f32) {
        (self.at(1.0 / 6.0), self.at(5.0 / 6.0))
    }

    fn centre(&self) -> f32 {
        let (low, high) = self.bulk();
        0.5 * self.at(0.5) + 0.25 * (low + high)
    }
}

/// Middle of the histogram, and the edges of its middle two thirds.
const MIDDLE: f32 = 118.0;
const BULK_LOW: f32 = 42.0;
const BULK_HIGH: f32 = 212.0;
/// Where the whites and the blacks should end.
const WHITE_END: f32 = 248.0;
const BLACK_END: f32 = 8.0;

/// Slide value `i` within `lo..hi` to the point where `over` turns true; `over` is false at the
/// low end and stays true from some point on.
fn slide(v: &mut Values, i: usize, lo: f32, hi: f32, draw: &mut dyn FnMut(&Values) -> Option<Histogram>, over: impl Fn(&Histogram) -> bool) {
    let (mut a, mut b) = (lo, hi);
    for _ in 0..6 {
        v[i] = (a + b) / 2.0;
        match draw(v) {
            Some(h) if over(&h) => b = v[i],
            Some(_) => a = v[i],
            None => break,
        }
    }
    // Right at an end: the limit was never met, so use the end itself.
    let step = (hi - lo) / 64.0 * 1.01;
    v[i] = if b >= hi - 1e-4 { hi } else if a <= lo + 1e-4 && b - lo <= step { lo } else { (a + b) / 2.0 };
}

/// Whites out to the right end and blacks to the left end of the histogram.
fn ends(v: &mut Values, opened: &Histogram, draw: &mut dyn FnMut(&Values) -> Option<Histogram>) {
    if opened.at(0.995) - opened.at(0.005) < 4.0 {
        return;
    }
    // Small lamps may already be white: they do not hold the rest of the picture down.
    let room = opened.clipped + 0.01;
    slide(v, WHITES, -12.0, 45.0, draw, |h| h.at(0.995) >= WHITE_END || h.clipped > room);
    // A large dark area keeps its detail: no more of it goes to black than before.
    let black = opened.below(8.0) + 0.015;
    slide(v, BLACKS, -45.0, 20.0, draw, |h| h.at(0.005) >= BLACK_END && h.below(8.0) <= black);
}

/// Step 1 to 3: the bulk of the picture to the middle, then the whites, then the blacks. `draw`
/// renders the photo with the values and reads its histogram.
pub fn tones(opened: &Histogram, draw: &mut dyn FnMut(&Values) -> Option<Histogram>) -> Values {
    let mut v = [0.0; COUNT];
    // Nothing to see (a lens cap, a blank page): leave it.
    if opened.at(0.995) - opened.at(0.005) < 4.0 {
        return v;
    }
    // A photo that is a little off goes all the way; one far off (a night, a sunset, snow) only
    // part of it, so it keeps its mood.
    // Bright ones are meant to be bright: they only come down a little.
    let off = MIDDLE - opened.centre();
    let (freely, share) = if off > 0.0 { (22.0, 0.3) } else { (10.0, 0.1) };
    let goal = opened.centre() + off.signum() * (off.abs().min(freely) + (off.abs() - freely).max(0.0) * share);
    // Brightening stops before it blows out more of the picture than it already has.
    let blown = opened.above(250.0) + 0.004;
    for pass in 0..2 {
        let (lo, hi) = if pass == 0 { (-1.5, 2.0) } else { (v[EXPOSURE] - 0.4, v[EXPOSURE] + 0.4) };
        slide(&mut v, EXPOSURE, lo, hi, draw, |h| h.centre() >= goal || (h.above(250.0) > blown && h.centre() > opened.centre()));
        // What still falls outside the middle two thirds comes in with Highlights and Shadows.
        if let Some(h) = draw(&v) {
            if pass == 0 && (h.bulk().1 > BULK_HIGH || h.at(0.95) > 240.0) {
                slide(&mut v, HIGHLIGHTS, -60.0, 0.0, draw, |h| h.bulk().1 > BULK_HIGH || h.at(0.95) > 236.0);
            }
            let low = h.bulk().0;
            if pass == 0 && low < BULK_LOW {
                let aim = BULK_LOW.min(low + 14.0);
                slide(&mut v, SHADOWS, 0.0, 40.0, draw, |h| h.bulk().0 >= aim);
            }
        }
        ends(&mut v, opened, draw);
    }
    if let Some(h) = draw(&v) {
        let (low, high) = h.bulk();
        // Flat light: a little contrast.
        if high - low < 80.0 {
            slide(&mut v, CONTRAST, 0.0, 15.0, draw, |h| h.bulk().1 - h.bulk().0 >= 80.0);
        }
    }
    v
}

/// What else is known about the photo.
#[derive(Clone, Copy, Debug, Default)]
pub struct Subject {
    /// People's faces were found.
    pub faces: bool,
    /// Noise in its smooth areas at full size, in levels (0..255), with the tones already set.
    pub noise: f32,
    /// AI Denoise takes care of the noise (a raw photo, with the model there).
    pub ai_denoise: bool,
}

/// Noise from here on is worth cleaning.
pub const NOISY: f32 = 4.0;

/// Colour and detail for the photo, and the look's own character. `h`: with the tones set.
pub fn finish(look: Look, v: &mut Values, opened: &Histogram, h: &Histogram, s: &Subject) {
    let clean = (1.0 - (s.noise - 1.5).max(0.0) / NOISY).clamp(0.0, 1.0);
    let gentle = if s.faces { 0.5 } else { 1.0 };
    v[VIBRANCE] = ((0.42 - h.colour) * 60.0).clamp(0.0, 18.0) * gentle;
    v[TEXTURE] = 6.0 * clean * gentle;
    v[CLARITY] = 5.0 * gentle;
    // Haze: nothing in the picture is really dark, although it is not simply a bright picture.
    let veil = opened.darkest[(opened.darkest.len() - 1) / 50];
    if !s.faces && opened.centre() < 190.0 {
        v[DEHAZE] = ((veil - 35.0) * 0.6).clamp(0.0, 40.0);
    }
    if !s.ai_denoise {
        v[LUMINANCE_NOISE] = ((s.noise - NOISY) * 6.0 + 10.0).clamp(0.0, 40.0) * (s.noise >= NOISY) as u8 as f32;
    }
    match look {
        Look::Neutral => {}
        Look::Portrait => {
            v[EXPOSURE] += 0.1;
            v[CONTRAST] -= 8.0;
            v[HIGHLIGHTS] -= 6.0;
            v[SHADOWS] += 8.0;
            v[VIBRANCE] = v[VIBRANCE] * 0.5 + 3.0;
            v[SATURATION] -= 2.0;
            v[TEXTURE] = -6.0;
            v[CLARITY] = -4.0;
        }
        Look::Punchy => {
            v[CONTRAST] += 22.0;
            v[VIBRANCE] += 20.0 * gentle.max(0.7);
            v[SATURATION] += 3.0;
            v[TEXTURE] += 6.0 * clean;
            v[CLARITY] += 12.0 * gentle;
            v[DEHAZE] += 4.0;
        }
    }
}

/// The last step: both ends again, now that everything else is in place, and whole numbers.
pub fn trim(look: Look, v: &mut Values, opened: &Histogram, draw: &mut dyn FnMut(&Values) -> Option<Histogram>) {
    ends(v, opened, draw);
    match look {
        Look::Neutral => {}
        Look::Portrait => v[BLACKS] = v[BLACKS] * 0.6 + 2.0,
        Look::Punchy => v[BLACKS] -= 5.0,
    }
    for (i, value) in v.iter_mut().enumerate() {
        // Whole numbers (Exposure in steps of 0.05), and nothing too small to see.
        let (step, least) = match i {
            EXPOSURE => (0.05, 0.1),
            WARMTH | TINT => continue,
            _ => (1.0, 2.0),
        };
        let rounded = (*value / step).round() * step;
        *value = if rounded.abs() < least - 1e-4 { 0.0 } else { rounded.clamp(-LIMITS[i], LIMITS[i]) };
    }
}

/// Noise in the smooth parts of a patch drawn at full size (8-bit RGB), one figure per small
/// block that is neither dark nor bright: how much pixels differ from their neighbours.
pub fn patch_noise(rgb: &[u8], width: usize, out: &mut Vec<f32>) {
    const BLOCK: usize = 16;
    let height = rgb.len() / 3 / width.max(1);
    let level = |x: usize, y: usize| {
        let p = &rgb[(y * width + x) * 3..];
        0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
    };
    for by in 0..height.saturating_sub(2) / BLOCK {
        for bx in 0..width.saturating_sub(2) / BLOCK {
            let (mut sum, mut mean) = (0.0, 0.0);
            for y in by * BLOCK + 1..=(by + 1) * BLOCK {
                for x in bx * BLOCK + 1..=(bx + 1) * BLOCK {
                    let own = level(x, y);
                    let around = (level(x - 1, y) + level(x + 1, y) + level(x, y - 1) + level(x, y + 1)) / 4.0;
                    sum += (own - around) * (own - around);
                    mean += own;
                }
            }
            let n = (BLOCK * BLOCK) as f32;
            if (18.0..225.0).contains(&(mean / n)) {
                out.push((sum / n / 1.25).sqrt());
            }
        }
    }
}

/// The noise of a photo from its blocks: the smoothest fifth, so texture does not count.
pub fn noise(mut blocks: Vec<f32>) -> f32 {
    if blocks.len() < 20 {
        return 0.0;
    }
    blocks.sort_by(f32::total_cmp);
    blocks[blocks.len() / 5]
}

/// A look put on the open photo, and how strongly (0..100).
#[derive(Clone, Copy, Debug)]
pub struct Active {
    pub look: Look,
    pub values: Values,
    pub strength: f32,
    /// Auto switched AI Denoise on.
    pub denoised: bool,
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

    /// A stand-in for the renderer: grey tones spread from `lo` to `hi` stops around middle
    /// grey, with sliders that act roughly as Develop's do.
    fn scene(lo: f32, hi: f32) -> impl FnMut(&Values) -> Option<Histogram> {
        move |v: &Values| {
            let mut rgb = Vec::new();
            for i in 0..2000 {
                let stops = lo + (hi - lo) * i as f32 / 1999.0 + v[EXPOSURE];
                let mut y = 118.0 + stops * 34.0 * (1.0 + v[CONTRAST] / 200.0);
                let up = (y / 255.0).clamp(0.0, 1.0);
                y += (v[WHITES] * up.powi(3) + v[BLACKS] * (1.0 - up).powi(3)) * 0.8;
                y += v[HIGHLIGHTS] * up * up * 0.6 + v[SHADOWS] * (1.0 - up).powi(2) * 0.6;
                rgb.extend([y.clamp(0.0, 255.0) as u8; 3]);
            }
            Histogram::new(&rgb)
        }
    }

    fn auto(look: Look, lo: f32, hi: f32) -> (Values, Histogram, Histogram) {
        let mut draw = scene(lo, hi);
        let opened = draw(&[0.0; COUNT]).unwrap();
        let mut v = tones(&opened, &mut draw);
        let h = draw(&v).unwrap();
        finish(look, &mut v, &opened, &h, &Subject::default());
        trim(look, &mut v, &opened, &mut draw);
        let after = draw(&v).unwrap();
        (v, opened, after)
    }

    #[test]
    fn a_dull_photo_fills_the_histogram() {
        let (v, opened, after) = auto(Look::Neutral, -2.5, 0.8);
        assert!((after.centre() - MIDDLE).abs() < (opened.centre() - MIDDLE).abs(), "{v:?}");
        let width = |h: &Histogram| h.at(0.995) - h.at(0.005);
        assert!(after.at(0.995) > 170.0 && width(&after) > width(&opened) * 1.15, "{} {} {v:?}", after.at(0.995), after.at(0.005));
    }

    #[test]
    fn dark_photos_go_brighter_but_stay_dark() {
        let (v, opened, after) = auto(Look::Neutral, -3.4, -1.2);
        assert!(v[EXPOSURE] > 0.2 && after.centre() > opened.centre() && after.centre() < MIDDLE, "{v:?}");
    }

    #[test]
    fn bright_photos_are_not_pushed_further() {
        let (v, _, _) = auto(Look::Neutral, -1.0, 4.0);
        assert!(v[EXPOSURE] <= 0.0, "{v:?}");
    }

    #[test]
    fn a_white_picture_stays_white() {
        let (_, opened, after) = auto(Look::Neutral, 2.8, 4.2);
        assert!(opened.centre() > 215.0 && after.centre() > opened.centre() - 35.0, "{} {}", opened.centre(), after.centre());
    }

    #[test]
    fn looks_differ_the_right_way() {
        let (n, p, k) = (auto(Look::Neutral, -3.0, 2.0).0, auto(Look::Portrait, -3.0, 2.0).0, auto(Look::Punchy, -3.0, 2.0).0);
        assert!(p[CONTRAST] < n[CONTRAST] && k[CONTRAST] > n[CONTRAST]);
        assert!(p[VIBRANCE] < k[VIBRANCE] && p[CLARITY] < n[CLARITY] && k[CLARITY] > n[CLARITY]);
    }

    #[test]
    fn noise_is_told_from_detail() {
        let mut seed = 7u32;
        let mut patch = |amount: f32| -> f32 {
            let rgb: Vec<u8> = (0..130 * 130)
                .flat_map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    [(120.0 + ((seed >> 16) as f32 / 65535.0 - 0.5) * amount) as u8; 3]
                })
                .collect();
            let mut blocks = Vec::new();
            patch_noise(&rgb, 130, &mut blocks);
            noise(blocks)
        };
        assert!(patch(2.0) < 1.5);
        assert!(patch(40.0) > NOISY);
    }

    #[test]
    fn strength_keeps_changes_made_by_hand() {
        let v = auto(Look::Punchy, -3.0, 1.0).0;
        let mut active = Active { look: Look::Punchy, values: v, strength: 100.0, denoised: false };
        let mut now = v;
        now[0] += 0.3;
        let off = active.with_strength(0.0, now);
        assert!((off[0] - 0.3).abs() < 1e-4 && off[1].abs() < 1e-3, "{off:?}");
        let back = active.with_strength(100.0, off);
        assert!(back.iter().zip(now).all(|(a, b)| (a - b).abs() < 1e-3));
    }

    #[test]
    fn an_empty_picture_has_no_histogram() {
        assert!(Histogram::new(&[]).is_none());
    }
}
