//! Auto on an open photo: puts a look (see looks.rs) on it, takes it off again, and finds its white
//! balance (see autowb.rs). The same steps for the desktop app and the phones; each only says how it
//! draws (`Canvas`).

use crate::edit::{Adjust, CONTRAST_UNITS};
use crate::looks::{self, Active, Look, Values};
use crate::{autowb, color, skin, tone};

/// The sliders Auto moves, wherever the photo keeps them.
pub struct Dials<'a> {
    pub adjust: &'a mut Adjust,
    /// Texture, Clarity, Dehaze.
    pub presence: &'a mut [f32; 3],
    pub tint: &'a mut f32,
    /// Luminance noise reduction.
    pub luminance: &'a mut f32,
    /// The point curve.
    pub curve: &'a mut Vec<[f32; 2]>,
}

/// An open photo that can be drawn with its sliders as they are.
pub trait Canvas {
    fn dials(&mut self) -> Dials<'_>;
    /// The camera's own temperature.
    fn as_shot(&self) -> f32;
    /// The finished (cropped) picture's size at full resolution.
    fn size(&self) -> (u32, u32);
    /// Draw a part of the finished picture (x, y, width, height, each 0..1) at this size: 8-bit RGB.
    fn draw(&mut self, part: [f32; 4], width: u32, height: u32) -> Option<Vec<u8>>;
    /// Whether the picture is there at (nearly) every pixel the photo has. A smaller copy doesn't
    /// show the photo's noise.
    fn all_pixels(&self) -> bool {
        true
    }
}

/// AI Denoise for the photo.
#[derive(Clone, Copy, Debug, Default)]
pub struct Denoise {
    /// It can be switched on: a raw, on a device that has it.
    pub can: bool,
    pub on: bool,
}

/// The sliders as `looks::Values`.
pub fn sliders(c: &mut dyn Canvas) -> Values {
    let shot = c.as_shot();
    let d = c.dials();
    let a = d.adjust;
    let [texture, clarity, dehaze] = *d.presence;
    [
        a.exposure,
        (CONTRAST_UNITS * a.contrast.max(0.01).log2()).clamp(-100.0, 100.0),
        a.highlights,
        a.shadows,
        a.whites,
        a.blacks,
        a.vibrance,
        a.saturation,
        texture,
        clarity,
        dehaze,
        1e6 / a.kelvin.max(1.0) - 1e6 / shot.max(1.0),
        *d.tint,
        *d.luminance,
    ]
}

fn write(c: &mut dyn Canvas, v: Values) {
    let shot = c.as_shot();
    let d = c.dials();
    let a = d.adjust;
    a.exposure = v[looks::EXPOSURE];
    a.contrast = (v[looks::CONTRAST] / CONTRAST_UNITS).exp2();
    [a.highlights, a.shadows, a.whites, a.blacks, a.vibrance, a.saturation] = [v[2], v[3], v[4], v[5], v[6], v[7]];
    *d.presence = [v[looks::TEXTURE], v[looks::CLARITY], v[looks::DEHAZE]];
    // The camera's own temperature comes back exactly.
    let warmth = v[looks::WARMTH];
    let kelvin = if warmth.abs() < 0.05 { shot } else { (1e6 / (1e6 / shot.max(1.0) + warmth).max(1.0)).clamp(color::KELVIN_MIN, color::KELVIN_MAX) };
    if (kelvin - a.kelvin).abs() > 0.5 || warmth.abs() < 0.05 {
        a.kelvin = kelvin;
    }
    *d.tint = if v[looks::TINT].abs() < 1e-3 { 0.0 } else { v[looks::TINT] };
    *d.luminance = v[looks::LUMINANCE_NOISE].max(0.0);
}

/// `v` on top of `base`: the first sliders are set outright, the rest added.
fn on_top(base: &Values, v: &Values) -> Values {
    std::array::from_fn(|i| if i < looks::REPLACED { v[i] } else { base[i] + v[i] })
}

/// The finished picture small, `long` pixels on its long side.
fn small(c: &mut dyn Canvas, long: u32) -> Option<(Vec<u8>, usize, usize)> {
    let (width, height) = c.size();
    let (w, h) = autowb::probe_size(width, height, long);
    Some((c.draw([0.0, 0.0, 1.0, 1.0], w, h)?, w as usize, h as usize))
}

fn histogram(c: &mut dyn Canvas, base: &Values, v: &Values) -> Option<looks::Histogram> {
    write(c, on_top(base, v));
    looks::Histogram::new(&small(c, 512)?.0)
}

/// The faces' skin level on screen (0..255); None when no face's skin can be read.
fn skin_level(c: &mut dyn Canvas, faces: &mut skin::Reader, base: &Values, v: &Values) -> Option<f32> {
    write(c, on_top(base, v));
    let (rgb, w, h) = small(c, 800)?;
    faces.read(&rgb, w, h, 0.0).ok().map(|r| looks::level_from_linear(r.brightness))
}

/// Noise with the sliders as they are, from patches across the picture at full size. 0 when it
/// can't be seen.
fn noise(c: &mut dyn Canvas) -> f32 {
    const PATCH: u32 = 130;
    let (width, height) = c.size();
    if !c.all_pixels() || width < 4 * PATCH || height < 4 * PATCH {
        return 0.0;
    }
    let (pw, ph) = (PATCH as f32 / width as f32, PATCH as f32 / height as f32);
    let mut blocks = Vec::new();
    for row in 0..4 {
        for column in 0..5 {
            let (x, y) = ((column as f32 + 0.5) / 5.0 - pw / 2.0, (row as f32 + 0.5) / 4.0 - ph / 2.0);
            if let Some(rgb) = c.draw([x, y, pw, ph], PATCH, PATCH) {
                looks::patch_noise(&rgb, PATCH as usize, &mut blocks);
            }
        }
    }
    looks::noise(blocks)
}

/// Whether the point curve leaves every tone as it is (nothing set by hand).
fn is_straight(curve: &[[f32; 2]]) -> bool {
    curve.iter().all(|p| (p[0] - p[1]).abs() < 1e-4)
}

/// Whether the photo's point curve is the one this look set, not changed by hand since. (A saved
/// edit keeps a curve's points to 4 decimals, so they are not quite the look's own.)
fn has_curve(active: &Active, curve: &[[f32; 2]]) -> bool {
    active.curve_points().is_some_and(|ours| ours.len() == curve.len() && ours.iter().flatten().zip(curve.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-4))
}

/// Take off the tone curve a look set, unless it was changed by hand since.
fn take_curve(active: &Active, c: &mut dyn Canvas) {
    let curve = c.dials().curve;
    if has_curve(active, curve) {
        *curve = tone::identity_curve();
    }
}

/// Take a look off: the Tone sliders, Vibrance and Saturation go to zero, the others back to what
/// they were. (AI Denoise, if the look switched it on, is the caller's.)
pub fn take_off(mut active: Active, c: &mut dyn Canvas) {
    take_curve(&active, c);
    let now = sliders(c);
    let mut off = active.with_strength(0.0, now);
    off[..looks::REPLACED].fill(0.0);
    write(c, off);
}

/// Move a look's strength (0..100). Its tone curve follows, unless it was changed by hand.
pub fn set_strength(active: &mut Active, strength: f32, c: &mut dyn Canvas) {
    let ours = has_curve(active, c.dials().curve);
    let now = sliders(c);
    let set = active.with_strength(strength, now);
    write(c, set);
    if ours {
        *c.dials().curve = active.curve_points().unwrap_or_else(tone::identity_curve);
    }
}

/// White balance from the camera's own (whatever the sliders say, so the answer is always the
/// same): sets temperature and tint; exposure stays. `skin_only`: go by the faces.
pub fn white_balance(c: &mut dyn Canvas, skin_only: bool) -> autowb::Outcome {
    let shot = c.as_shot();
    let mut faces = skin::Reader::default();
    let probe = |kelvin: f32, tint: f32, shift: f32| {
        let d = c.dials();
        let exposure = d.adjust.exposure;
        d.adjust.kelvin = kelvin;
        *d.tint = tint;
        d.adjust.exposure = (exposure + shift).clamp(-5.0, 5.0);
        let picture = small(c, 800);
        c.dials().adjust.exposure = exposure;
        picture.map_or_else(autowb::Probe::default, |(rgb, w, h)| autowb::probe(&rgb, w, h, shift, &mut faces))
    };
    let outcome = if skin_only { autowb::solve_skin(shot, 0.0, probe) } else { autowb::solve(shot, 0.0, probe) };
    let d = c.dials();
    d.adjust.kelvin = outcome.kelvin;
    *d.tint = outcome.tint;
    outcome
}

/// Put `look` on the photo in place of `was`, at `strength` (0..100). `Active::denoised` says that
/// the photo needs AI Denoise on for it. None: the photo can't be drawn, and is as it was without
/// a look.
pub fn put_on(look: Look, strength: f32, was: Option<Active>, denoise: Denoise, c: &mut dyn Canvas) -> Option<Active> {
    let before = sliders(c);
    // AI Denoise that Auto switched on for another look stays on.
    let mut denoised = false;
    if let Some(mut old) = was {
        denoised = old.denoised && denoise.on;
        take_curve(&old, c);
        let off = old.with_strength(0.0, before);
        write(c, off);
    }
    let mut base = sliders(c);
    base[..looks::REPLACED].fill(0.0);
    let zero = [0.0; looks::COUNT];
    let Some(opened) = histogram(c, &base, &zero) else {
        write(c, before);
        return None;
    };
    // 1 to 3. The bulk of the picture to the middle, whites right, blacks left.
    let mut v = looks::tones(look, &opened, &mut |v| histogram(c, &base, v));
    let set = histogram(c, &base, &v).unwrap_or_else(|| opened.clone());
    // 4. White balance, unless it was set by hand, and only with enough to go by. Measured on
    // the photo as it was opened, and only part of the way, so warm light stays warm.
    let mut subject = looks::Subject::default();
    let untouched = base[looks::WARMTH].abs() < 0.5 && base[looks::TINT].abs() < 0.5;
    write(c, on_top(&base, &zero));
    if untouched {
        let wb = white_balance(c, false);
        subject.faces = wb.before.skin.is_some_and(|s| s.off.abs() < 25.0);
        if wb.check.is_empty() && wb.method != autowb::Method::Unchanged {
            let found = sliders(c);
            v[looks::WARMTH] = (found[looks::WARMTH] * 0.6).clamp(-40.0, 40.0);
            v[looks::TINT] = (found[looks::TINT] * 0.6).clamp(-12.0, 12.0);
        }
    } else if let Some((rgb, w, h)) = small(c, 800) {
        subject.faces = skin::read(&rgb, w, h).is_ok_and(|s| s.off.abs() < 25.0);
    }
    // 5. Noise, as it shows with these tones; then colour and detail.
    write(c, on_top(&base, &v));
    subject.noise = noise(c);
    subject.ai_denoise = denoise.can || denoise.on;
    looks::finish(look, &mut v, &opened, &set, &subject);
    // 6. Both ends once more.
    looks::trim(look, &mut v, &opened, &mut |v| histogram(c, &base, v));
    if subject.noise >= looks::NOISY && subject.ai_denoise && !denoise.on {
        denoised = true;
    }
    // 7. De-log with faces: skin no brighter than looks::skin_top (Whites, then Highlights,
    // come down until it isn't).
    let mut skin = None;
    if look == Look::DeLog && subject.faces {
        let mut faces = skin::Reader::default();
        looks::delog_skin(&mut v, &mut |v| skin_level(c, &mut faces, &base, v));
        skin = skin_level(c, &mut faces, &base, &v);
    }
    // 8. De-log: where its sliders ran out before the picture had an ordinary spread, a tone
    // curve takes it further (from the histogram with the sliders set, and the skin's level;
    // see looks::delog_curve). Not over a curve set by hand.
    let bent = if look == Look::DeLog && is_straight(c.dials().curve) { histogram(c, &base, &v).and_then(|h| looks::delog_curve(&h, skin)) } else { None };
    let full = on_top(&base, &v);
    let mut active = Active { look, values: v, strength: 100.0, denoised, curve: bent };
    let set = if strength < 100.0 { active.with_strength(strength, full) } else { full };
    write(c, set);
    if let Some(points) = active.curve_points() {
        *c.dials().curve = points;
    }
    Some(active)
}
