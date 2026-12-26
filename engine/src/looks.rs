//! Auto: one-click looks (Neutral, Portrait, Punchy, De-log), worked out for each photo by drawing it small
//! and reading its histogram after every step, the way one would by hand: the bulk of the picture
//! to the middle, the whites out to the right end, the blacks to the left end, then white balance,
//! colour, detail and noise, and a last trim of both ends.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Look {
    Neutral,
    Portrait,
    Punchy,
    /// For pictures recorded flat to keep more detail ("log", from video cameras): brings back
    /// real blacks and whites, contrast and colour, instead of lifting the picture to the middle.
    DeLog,
}

pub const LOOKS: [(Look, &str, &str); 4] = [
    (Look::Neutral, "Neutral", "Evens out the photo's brightness, contrast and colour, without a style of its own"),
    (Look::Portrait, "Portrait", "Neutral, but softer and a little brighter, with gentler colour and detail"),
    (Look::Punchy, "Punchy", "Neutral, with more contrast, deeper blacks, stronger colour and crisper detail"),
    (Look::DeLog, "De-log", "For flat log pictures (video frames, log photo profiles): real blacks and whites, contrast and colour back"),
];

/// Raise it when a change makes the looks come out differently on the same photo.
pub const VERSION: u32 = 1;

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

/// How far apart the edges of the bulk are in a picture of ordinary contrast; a log picture's
/// are much closer.
const DELOG_SPREAD: f32 = 135.0;
/// The darkest part of the bulk, in a de-logged picture: shadows deep, but with their detail.
const DELOG_SHADOW: f32 = 14.0;
/// Where De-log puts the picture's centre: below the middle, so the brightest parts (often the
/// subject) stand out from a darker surround, as log footage is usually graded.
const DELOG_CENTRE: f32 = 62.0;

/// De-log's tones: a log picture keeps its tones squeezed into the middle on purpose, so the
/// look spreads them out again: contrast until the bulk spans an ordinary range, the centre
/// below the middle, the bright parts up (short of white), the blacks right down to the left
/// end, and the shadows deeper until the bulk's dark edge is low; then the centre once more.
fn delog_tones(opened: &Histogram, draw: &mut dyn FnMut(&Values) -> Option<Histogram>) -> Values {
    let mut v = [0.0; COUNT];
    if opened.at(0.995) - opened.at(0.005) < 4.0 {
        return v;
    }
    let room = opened.clipped + 0.01;
    slide(&mut v, CONTRAST, 0.0, 70.0, draw, |h| h.bulk().1 - h.bulk().0 >= DELOG_SPREAD || h.clipped > room);
    delog_ends(&mut v, opened, draw);
    slide(&mut v, SHADOWS, -80.0, 0.0, draw, |h| h.bulk().0 >= DELOG_SHADOW);
    // Brightness stays as recorded, unless the picture ends up far too dark or too bright.
    if let Some(h) = draw(&v) {
        let c = h.centre();
        if c < DELOG_CENTRE - 22.0 {
            slide(&mut v, EXPOSURE, 0.0, 1.5, draw, |h| h.centre() >= DELOG_CENTRE - 22.0 || h.clipped > room);
        } else if c > MIDDLE + 20.0 {
            slide(&mut v, EXPOSURE, -1.5, 0.0, draw, |h| h.centre() >= MIDDLE + 20.0);
        }
    }
    delog_ends(&mut v, opened, draw);
    v
}

/// Where De-log's brightest parts end: about 80%, bright but not white, as graded log footage
/// keeps them, so a bright subject keeps its tone (whites already white stay so).
const DELOG_WHITE: f32 = 205.0;

/// De-log's ends: the bright parts up to `DELOG_WHITE`, and the blacks right down, since a log
/// picture has neither.
fn delog_ends(v: &mut Values, opened: &Histogram, draw: &mut dyn FnMut(&Values) -> Option<Histogram>) {
    let room = opened.clipped + 0.01;
    slide(v, WHITES, -30.0, 80.0, draw, |h| h.at(0.995) >= DELOG_WHITE || h.clipped > room);
    slide(v, BLACKS, -90.0, 20.0, draw, |h| h.at(0.01) >= BLACK_END);
}

/// A tone curve a look sets beside its sliders: points on the curve's own 0..1 scale (gamma 2.2,
/// close to the screen's levels / 255), as the Tone Curve panel and the `.dvlp` curve keep them.
pub const CURVE_POINTS: usize = 5;
pub type Curve = [[f32; 2]; CURVE_POINTS];

/// How much steeper than a straight line De-log's curve may make the bulk of the picture: past
/// this, gradients start to band and noise to show.
const DELOG_CURVE_GAIN: f32 = 1.6;
/// Curve points closer together than this (on the 0..1 scale) are not used, as in the panel.
const CURVE_GAP: f32 = 0.02;

/// How much of the dark side's extra steepness De-log's curve gives the bright side: little, so
/// upper midtones and skin are not lifted toward white while the shadows deepen.
const DELOG_BRIGHT_SHARE: f32 = 0.3;

/// A level on screen (0..255) for a linear brightness (0..1), through the sRGB curve.
pub fn level_from_linear(linear: f32) -> f32 {
    let l = linear.clamp(0.0, 1.0);
    255.0 * if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
}

/// The brightest skin De-log leaves on screen: 1.3 stops over middle grey (18%). Light skin in
/// good light sits about a stop over middle grey; brighter than this it starts to look white.
/// Darker skin sits lower and is not raised by this.
pub fn skin_top() -> f32 {
    level_from_linear(0.18 * 2f32.powf(1.3))
}

/// How far De-log's curve brings the picture's median down toward middle grey, at most: a log
/// picture records its middle tones high (to keep detail), and a grade puts them back at middle
/// grey, but a picture meant to be bright keeps most of its brightness.
const DELOG_MID_DROP: f32 = 0.12;

/// De-log's tone curve, for a log picture so flat that the sliders reach their limits before the
/// bulk spans an ordinary range (`DELOG_SPREAD`). Every point comes from the histogram with the
/// sliders set (`h`), and the faces' skin level (`skin`, on screen, 0..255) when faces were
/// found: an S that
/// - brings the median down to middle grey when it sits above it (by at most `DELOG_MID_DROP`
///   of its level; never up), as log footage is graded;
/// - pulls the bulk's dark edge down from there, steep enough to give the bulk `DELOG_SPREAD`
///   (at most `DELOG_CURVE_GAIN` times as steep): deep blacks, the way a grade does it;
/// - lifts the bright side only a little (`DELOG_BRIGHT_SHARE`). Skin above the middle comes
///   down by half as much as the median, so it keeps its shape against a darker surround and is
///   never lifted; skin in the darker half stays where it is (the curve turns about it), so
///   faces aren't darkened.
/// Black and white themselves stay. None when the sliders already gave an ordinary spread.
pub fn delog_curve(h: &Histogram, skin: Option<f32>) -> Option<Curve> {
    let (low, high) = h.bulk();
    let mid = h.at(0.5);
    let spread = high - low;
    if spread >= DELOG_SPREAD * 0.97 || spread < 4.0 || !(low < mid && mid < high) {
        return None;
    }
    let gain = (DELOG_SPREAD / spread).min(DELOG_CURVE_GAIN);
    if gain < 1.05 {
        return None;
    }
    let gap = CURVE_GAP * 255.0;
    let lift = 1.0 + (gain - 1.0) * DELOG_BRIGHT_SHARE;
    let points = match skin {
        // Skin in the darker half: the curve turns about it.
        Some(s) if s > low + gap && s < mid => {
            let y_low = (s - (s - low) * gain).max(BLACK_END + 4.0).min(low);
            let y_high = (s + (high - s) * lift).min(DELOG_WHITE - 12.0).max(high);
            [[0.0, 0.0], [low, y_low], [s, s], [high, y_high], [255.0, 255.0]]
        }
        _ => {
            let y_mid = mid.min(MIDDLE).max(mid * (1.0 - DELOG_MID_DROP));
            let y_low = (y_mid - (mid - low) * gain).max(BLACK_END + 4.0).min(low);
            let bright = match skin {
                Some(s) if s > mid + gap && s < 255.0 - gap => [s, (s - 0.5 * (mid - y_mid)).min(s)],
                _ => [high, (y_mid + (high - mid) * lift).min(DELOG_WHITE - 12.0).max(high)],
            };
            [[0.0, 0.0], [low, y_low], [mid, y_mid], bright, [255.0, 255.0]]
        }
    };
    let points = points.map(|[x, y]| [x / 255.0, y / 255.0]);
    let apart = points.windows(2).all(|w| w[1][0] - w[0][0] >= CURVE_GAP && w[1][1] > w[0][1]);
    apart.then_some(points)
}

/// De-log with faces: if the skin ends up brighter than `skin_top` (log pictures are graded to
/// bring the brightest parts up, and a face is often the brightest part), bring Whites, then
/// Highlights, down until it isn't. `skin_at` draws the photo with the values and reads the
/// faces' skin level (0..255), None when no face can be read.
pub fn delog_skin(v: &mut Values, skin_at: &mut dyn FnMut(&Values) -> Option<f32>) {
    let top = skin_top();
    for (i, least) in [(WHITES, -30.0), (HIGHLIGHTS, -60.0)] {
        match skin_at(v) {
            Some(s) if s > top => {}
            _ => return,
        }
        // Halve the range between the slider's lowest and where it is, six times.
        let (mut a, mut b) = (least, v[i]);
        if b <= a {
            continue;
        }
        for _ in 0..6 {
            let try_at = (a + b) / 2.0;
            let mut t = *v;
            t[i] = try_at;
            match skin_at(&t) {
                Some(s) if s > top => b = try_at,
                Some(_) => a = try_at,
                None => break,
            }
        }
        v[i] = a.max(least);
    }
}

/// `curve` at `strength` (0..100): each point that far from the straight line, so Strength works
/// on the curve as it does on the sliders.
pub fn curve_at(curve: &Curve, strength: f32) -> Curve {
    let k = (strength / 100.0).clamp(0.0, 1.0);
    curve.map(|[x, y]| [x, x + (y - x) * k])
}

/// Step 1 to 3: the bulk of the picture to the middle, then the whites, then the blacks (for
/// De-log, see `delog_tones`). `draw` renders the photo with the values and reads its histogram.
pub fn tones(look: Look, opened: &Histogram, draw: &mut dyn FnMut(&Values) -> Option<Histogram>) -> Values {
    if look == Look::DeLog {
        return delog_tones(opened, draw);
    }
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
        Look::DeLog => {
            // A log picture is recorded with weak colour on purpose: the paler it is, the more
            // comes back. Its lifted blacks are not haze, and the blacks are set already.
            // Not held back for faces: the paleness is the recording's, skin included.
            v[SATURATION] = ((0.42 - h.colour) * 160.0).clamp(15.0, 50.0);
            v[VIBRANCE] = v[VIBRANCE] * 0.5 + 4.0;
            v[DEHAZE] = 0.0;
            v[CLARITY] = 4.0 * gentle;
        }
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
    if look == Look::DeLog {
        delog_ends(v, opened, draw);
    } else {
        ends(v, opened, draw);
    }
    match look {
        Look::Neutral | Look::DeLog => {}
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
    /// The tone curve the look set (at full strength), if any (De-log, see `delog_curve`).
    pub curve: Option<Curve>,
}

impl Active {
    const NAMES: [(Look, &'static str); 4] = [(Look::Neutral, "neutral"), (Look::Portrait, "portrait"), (Look::Punchy, "punchy"), (Look::DeLog, "delog")];

    /// As one line of text, to keep: name, strength, AI Denoise, values, and the curve if any.
    pub fn to_text(&self) -> String {
        let numbers = |n: &[f32]| n.iter().map(f32::to_string).collect::<Vec<_>>().join(",");
        let name = Self::NAMES.iter().find(|(l, _)| *l == self.look).map_or("", |(_, n)| n);
        let curve = self.curve.map(|c| numbers(c.as_flattened())).unwrap_or_default();
        format!("{name};{};{};{};{curve}", self.strength, self.denoised as u8, numbers(&self.values))
    }

    /// `to_text`, back. None when it isn't one.
    pub fn from_text(text: &str) -> Option<Active> {
        fn numbers<const N: usize>(text: &str) -> Option<[f32; N]> {
            let n: Vec<f32> = text.split(',').map(|v| v.parse().ok().filter(|v: &f32| v.is_finite())).collect::<Option<_>>()?;
            n.try_into().ok()
        }
        let [name, strength, denoised, values, curve] = text.split(';').collect::<Vec<_>>().try_into().ok()?;
        let curve = match curve {
            "" => None,
            c => Some(numbers::<{ 2 * CURVE_POINTS }>(c)?).map(|c| std::array::from_fn(|i| [c[2 * i], c[2 * i + 1]])),
        };
        Some(Active {
            look: Self::NAMES.iter().find(|(_, n)| *n == name)?.0,
            strength: numbers::<1>(strength)?[0].clamp(0.0, 100.0),
            denoised: denoised == "1",
            values: numbers(values)?,
            curve,
        })
    }

    /// The look's tone curve at its strength now, as the Tone Curve panel keeps curves.
    pub fn curve_points(&self) -> Option<Vec<[f32; 2]>> {
        self.curve.map(|c| curve_at(&c, self.strength).to_vec())
    }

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

    #[test]
    fn a_look_kept_as_text_comes_back() {
        let mut a = Active { look: Look::DeLog, values: std::array::from_fn(|i| i as f32 * 0.37 - 1.1), strength: 62.5, denoised: true, curve: Some([[0.0, 0.0], [0.2, 0.1], [0.5, 0.45], [0.8, 0.83], [1.0, 1.0]]) };
        for _ in 0..2 {
            let b = Active::from_text(&a.to_text()).unwrap();
            assert_eq!((b.look, b.values, b.strength, b.denoised, b.curve), (a.look, a.values, a.strength, a.denoised, a.curve));
            a = Active { look: Look::Neutral, curve: None, denoised: false, ..a };
        }
        for bad in ["", "neutral", "sepia;100;0;0,0,0,0,0,0,0,0,0,0,0,0,0,0;", "neutral;100;0;0,0;", "neutral;100;0;NaN,0,0,0,0,0,0,0,0,0,0,0,0,0;"] {
            assert!(Active::from_text(bad).is_none(), "{bad}");
        }
    }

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
        let mut v = tones(look, &opened, &mut draw);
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
        let mut active = Active { look: Look::Punchy, values: v, strength: 100.0, denoised: false, curve: None };
        let mut now = v;
        now[0] += 0.3;
        let off = active.with_strength(0.0, now);
        assert!((off[0] - 0.3).abs() < 1e-4 && off[1].abs() < 1e-3, "{off:?}");
        let back = active.with_strength(100.0, off);
        assert!(back.iter().zip(now).all(|(a, b)| (a - b).abs() < 1e-3));
    }

    #[test]
    fn de_log_spreads_a_flat_picture_without_lifting_it() {
        // A log picture: everything squeezed into a narrow middle band.
        let (v, opened, after) = auto(Look::DeLog, -1.2, 0.6);
        let width = |h: &Histogram| h.at(0.995) - h.at(0.01);
        assert!(width(&after) > width(&opened) * 1.6, "{} -> {} {v:?}", width(&opened), width(&after));
        assert!(after.at(0.01) <= BLACK_END + 6.0 && v[CONTRAST] > 0.0 && v[BLACKS] < 0.0, "{v:?}");
        let neutral = auto(Look::Neutral, -1.2, 0.6).2;
        assert!(after.at(0.1) < neutral.at(0.1), "De-log keeps the shadows deeper than Neutral");
    }

    /// `h` with the tone curve on it.
    fn curved(h: &Histogram, curve: &Curve) -> Histogram {
        let spline = crate::tone::Spline::new(curve);
        let rgb: Vec<u8> = h.levels.iter().flat_map(|&l| [(spline.eval(l / 255.0) * 255.0).clamp(0.0, 255.0).round() as u8; 3]).collect();
        Histogram::new(&rgb).unwrap()
    }

    #[test]
    fn de_log_adds_a_curve_where_its_sliders_run_out() {
        // Flatter than the sliders can undo: their spread falls short, so a curve takes it on.
        let (v, _, after) = auto(Look::DeLog, -0.5, 0.25);
        let spread = |h: &Histogram| h.bulk().1 - h.bulk().0;
        assert!(spread(&after) < DELOG_SPREAD * 0.97, "the sliders alone got there: {} {v:?}", spread(&after));
        let curve = delog_curve(&after, None).expect("a curve for a picture this flat");
        let deeper = curved(&after, &curve);
        assert!(spread(&deeper) > spread(&after) * 1.2, "{} -> {}", spread(&after), spread(&deeper));
        assert!((deeper.at(0.5) - after.at(0.5)).abs() <= 3.0, "the middle stays: {} -> {}", after.at(0.5), deeper.at(0.5));
        assert!(deeper.at(0.01) >= BLACK_END.min(after.at(0.01)) - 1.0 && deeper.clipped <= after.clipped + 0.001, "no crushed blacks, nothing newly clipped");
        // Strength 0 is no curve, 100 the whole curve.
        assert!(curve_at(&curve, 0.0).iter().all(|[x, y]| x == y));
        assert_eq!(curve_at(&curve, 100.0), curve);
        // A picture already of ordinary spread gets none.
        let wide = scene(-3.0, 3.0)(&[0.0; COUNT]).unwrap();
        assert!(spread(&wide) >= DELOG_SPREAD * 0.97 && delog_curve(&wide, None).is_none(), "{}", spread(&wide));
    }

    #[test]
    fn an_empty_picture_has_no_histogram() {
        assert!(Histogram::new(&[]).is_none());
    }

    /// A flat log picture with a bright subject: most of it in a narrow middle band, a fifth of it
    /// (the skin) in a band above.
    fn log_with_subject(skin: f32) -> Histogram {
        let mut rgb = Vec::new();
        for i in 0..2000 {
            let t = i as f32 / 1999.0;
            let y = if i % 5 == 0 { skin - 6.0 + 12.0 * t } else { 85.0 + 55.0 * t };
            rgb.extend([y as u8; 3]);
        }
        Histogram::new(&rgb).unwrap()
    }

    #[test]
    fn de_log_curve_deepens_the_shadows_more_than_it_lifts_the_brights() {
        let h = log_with_subject(170.0);
        let curve = delog_curve(&h, None).expect("flat enough for a curve");
        let spline = crate::tone::Spline::new(&curve);
        let moved = |level: f32| spline.eval(level / 255.0) * 255.0 - level;
        let (low, high) = h.bulk();
        assert!(-moved(low) > 1.5 * moved(high).max(0.0), "dark edge {} vs bright edge {}", moved(low), moved(high));
    }

    #[test]
    fn de_log_curve_never_lifts_a_bright_face_and_keeps_its_shape() {
        let skin = 170.0;
        let h = log_with_subject(skin);
        let curve = delog_curve(&h, Some(skin)).expect("flat enough for a curve");
        let spline = crate::tone::Spline::new(&curve);
        let at = |level: f32| spline.eval(level / 255.0) * 255.0;
        // The face comes down a little with the middle tones, never up.
        let mid = h.at(0.5);
        let drop = mid - mid.min(MIDDLE).max(mid * (1.0 - DELOG_MID_DROP));
        assert!(at(skin) <= skin + 0.5 && at(skin) >= skin - drop * 0.5 - 1.5, "skin {skin} -> {}", at(skin));
        // The upper midtones are lifted little, if at all.
        for level in [185.0, 200.0] {
            assert!(at(level) - level <= 4.0, "{level} -> {}", at(level));
        }
        // The shadows still go deeper.
        assert!(at(h.bulk().0) < h.bulk().0 - 3.0);
    }

    #[test]
    fn de_log_curve_brings_high_middle_tones_down_to_middle_grey_but_never_up() {
        let spline = |h: &Histogram| crate::tone::Spline::new(&delog_curve(h, None).expect("flat enough for a curve"));
        // Middle tones recorded high, as log footage has them: down toward middle grey.
        let high = log_band(110.0, 160.0);
        let mid = high.at(0.5);
        let y = spline(&high).eval(mid / 255.0) * 255.0;
        assert!(y < mid - 3.0 && y >= MIDDLE.min(mid) - 1.0 && y >= mid * (1.0 - DELOG_MID_DROP) - 1.0, "{mid} -> {y}");
        // Middle tones already below middle grey stay where they are.
        let low = log_band(70.0, 110.0);
        let mid = low.at(0.5);
        let y = spline(&low).eval(mid / 255.0) * 255.0;
        assert!((y - mid).abs() <= 1.5, "{mid} -> {y}");
    }

    /// A flat picture: every level from `lo` to `hi`, evenly.
    fn log_band(lo: f32, hi: f32) -> Histogram {
        let rgb: Vec<u8> = (0..2000).flat_map(|i| [(lo + (hi - lo) * i as f32 / 1999.0) as u8; 3]).collect();
        Histogram::new(&rgb).unwrap()
    }

    #[test]
    fn de_log_brings_skin_down_from_white() {
        // Skin that Whites and Highlights brighten, pushed past skin_top by De-log's whites.
        let mut v = [0.0; COUNT];
        v[WHITES] = 80.0;
        let mut skin_at = |v: &Values| Some(150.0 + v[WHITES] * 0.4 + v[HIGHLIGHTS] * 0.3);
        assert!(skin_at(&v).unwrap() > skin_top());
        delog_skin(&mut v, &mut skin_at);
        let s = skin_at(&v).unwrap();
        assert!(s <= skin_top() + 0.5 && s > skin_top() - 4.0, "{s} against {}", skin_top());
        assert!(v[WHITES] < 80.0 && v[HIGHLIGHTS] == 0.0, "Whites first: {v:?}");
        // Skin already below the top is left alone.
        let mut w = [0.0; COUNT];
        w[WHITES] = 20.0;
        delog_skin(&mut w, &mut |v: &Values| Some(120.0 + v[WHITES] * 0.4));
        assert_eq!(w[WHITES], 20.0);
    }
}
