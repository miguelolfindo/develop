//! Quick rating: the user ticks checks (focus, exposure, eyes open, best of the burst, nobody
//! cut off) and each photo that passes all the ticked checks that have not counted for it yet
//! gets one more star on top of its stars (at most 5). Each check counts once per photo, ever;
//! the photo's `checks` line remembers which (see `dvlp::Checks`). Stars keep the
//! photographer's meaning: Quick rating only adds, and only when asked.
//!
//! Measuring a photo means rendering it at full size, so it runs in a separate Develop process
//! (`develop --quick-measure <list> <out>`): a slow or failing photo cannot hold up or take down
//! the window. Each line of `<out>` is one photo's measurements as JSON. Measurements are kept
//! in `quick-rating.jsonl` in the settings folder and used again while the photo file and its
//! edit settings are unchanged (`cull::key`).
//!
//! Every limit comes from a general rule, scaled by the photo's own size and ISO, so no camera
//! or sensor is assumed. The user picks how strict (Relaxed, Normal, Strict).

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The checks, as named in the `checks` line, with the words shown for them.
pub const CHECKS: [(&str, &str, &str); 5] = [
    ("focus", "Focus", "Sharp on the eyes when there is a face, else on the sharpest part"),
    ("exposure", "Exposure", "Not too bright or too dark to bring back. Silhouettes pass"),
    ("eyes", "Eyes open", "Nobody caught mid-blink or with eyes shut"),
    ("burst", "Best of the burst", "Only the best of near-identical shots"),
    ("edge", "Nobody cut off", "No face cut by the edge of the frame"),
];

/// Checks this copy of Develop can run ("eyes" needs the face points model in `models/`).
pub fn available(check: &str) -> bool {
    check != "eyes" || crate::denoise::find_model(MESH_MODEL).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strictness {
    Relaxed,
    Normal,
    Strict,
}

impl Strictness {
    pub fn from_name(name: &str) -> Strictness {
        match name {
            "relaxed" => Strictness::Relaxed,
            "strict" => Strictness::Strict,
            _ => Strictness::Normal,
        }
    }
}

/// A face as measured: its box (fractions of the picture) and the edge width at its eyes in
/// full-size pixels (None when the eyes had too little detail to judge).
#[derive(Clone, Debug, PartialEq)]
pub struct FaceMeasure {
    pub area: [f32; 4],
    pub eyes_px: Option<f32>,
    /// How open the eye facing the camera is: eyelid gap over eye width (see `eye_openness`).
    /// None when it could not be judged.
    pub open: Option<f32>,
}

/// One photo's measurements.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measured {
    /// Capture time as the camera wrote it (YYYY:MM:DD HH:MM:SS).
    pub taken: String,
    pub iso: u32,
    /// Long edge of the full-size picture in pixels.
    pub long_edge: u32,
    /// Edge width of the sharpest part, in full-size pixels.
    pub sharpest: Option<f32>,
    pub faces: Vec<FaceMeasure>,
    /// From the sensor data, before any edit (see `raw::Levels`).
    pub clipped: f32,
    pub high: f32,
    /// Stops the camera underexposed on purpose (added back when judging a dark shot).
    pub compensation: f32,
    /// The picture's likeness numbers (photo search's model), for telling near-identical
    /// shots; empty when the model is not installed.
    pub likeness: Vec<f32>,
}

impl Measured {
    fn to_json(&self, key: &str, photo: &Path) -> Value {
        json!({
            "photo": photo.display().to_string(),
            "key": key,
            "taken": self.taken,
            "iso": self.iso,
            "long_edge": self.long_edge,
            "sharpest": self.sharpest,
            "version": MEASURE_VERSION,
            "faces": self.faces.iter().map(|f| json!({"area": f.area, "eyes_px": f.eyes_px, "open": f.open})).collect::<Vec<_>>(),
            "clipped": self.clipped,
            "high": self.high,
            "compensation": self.compensation,
            "likeness": self.likeness.iter().map(|v| (v * 10000.0).round() / 10000.0).collect::<Vec<_>>(),
        })
    }

    fn from_json(v: &Value) -> Measured {
        let f = |k: &str| v[k].as_f64().map(|x| x as f32);
        Measured {
            taken: v["taken"].as_str().unwrap_or("").to_owned(),
            iso: v["iso"].as_u64().unwrap_or(0) as u32,
            long_edge: v["long_edge"].as_u64().unwrap_or(0) as u32,
            sharpest: f("sharpest"),
            faces: v["faces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|face| {
                    let a = face["area"].as_array()?;
                    let n = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                    Some(FaceMeasure { area: [n(0), n(1), n(2), n(3)], eyes_px: face["eyes_px"].as_f64().map(|x| x as f32), open: face["open"].as_f64().map(|x| x as f32) })
                })
                .collect(),
            clipped: f("clipped").unwrap_or(0.0),
            high: f("high").unwrap_or(0.0),
            compensation: f("compensation").unwrap_or(0.0),
            likeness: v["likeness"].as_array().into_iter().flatten().filter_map(|x| x.as_f64().map(|x| x as f32)).collect(),
        }
    }

    /// The faces that make up the subject: at least a quarter as wide as the biggest one, so
    /// small faces in the background don't decide.
    fn main_faces(&self) -> impl Iterator<Item = &FaceMeasure> {
        let biggest = self.faces.iter().map(|f| f.area[2]).fold(0.0, f32::max);
        self.faces.iter().filter(move |f| f.area[2] >= biggest * 0.25)
    }

    /// The edge width focus is judged on: the sharpest eyes among the main faces, else the
    /// sharpest part of the picture.
    pub fn focus_px(&self) -> Option<(f32, bool)> {
        let eyes = self.main_faces().filter_map(|f| f.eyes_px).fold(f32::INFINITY, f32::min);
        if eyes.is_finite() {
            Some((eyes, true))
        } else {
            self.sharpest.map(|px| (px, false))
        }
    }

    /// Focus against its limit (see `focus_limit`): 1.0 or less passes.
    fn focus_ratio(&self, s: Strictness) -> Option<f32> {
        self.focus_px().map(|(px, eyes)| px / focus_limit(self, s, eyes))
    }

    fn seconds(&self) -> Option<i64> {
        crate::cull::seconds(&self.taken)
    }
}

/// The widest edge (full-size pixels) still counted as sharp. A perfect edge measures about
/// 2.7 px; crisp detail from a good lens 2.5-3.5 px on a picture about 6000 px across. A
/// bigger picture spreads the same detail over more pixels (by the square root of the ratio,
/// as lens blur and pixel size share the width), and every two stops of ISO above 100 soften
/// fine detail a little more (noise reduction), by 5%.
/// Eyes are measured at one scale (see `EYES_SIDE`), so their limit needs no size factor, but
/// eyes have softer edges than a crisp detail anywhere in the frame (lashes are thin lines, skin
/// is smooth): measured on real faces, sharp eyes read about 3.6-5.2 and a missed face 15 or
/// more.
pub fn focus_limit(m: &Measured, s: Strictness, eyes: bool) -> f32 {
    let base = match (s, eyes) {
        (Strictness::Strict, false) => 3.2,
        (Strictness::Normal, false) => 3.6,
        (Strictness::Relaxed, false) => 4.3,
        (Strictness::Strict, true) => 4.5,
        (Strictness::Normal, true) => 5.5,
        (Strictness::Relaxed, true) => 7.0,
    };
    let size = if eyes { 1.0 } else { (m.long_edge.max(1) as f32 / 6000.0).max(1.0).sqrt() };
    let iso = 1.0 + 0.05 * ((m.iso.max(100) as f32 / 100.0).log2() / 2.0);
    base * size * iso
}

/// Exposure: too bright when every colour clipped over more than this share of the picture.
fn clipped_limit(s: Strictness) -> f32 {
    match s {
        Strictness::Strict => 0.08,
        Strictness::Normal => 0.15,
        Strictness::Relaxed => 0.30,
    }
}

/// Exposure: too dark when its brightest parts would need pushing by more stops than the noise
/// at its ISO allows. A clean low-ISO raw takes a big push; each stop of ISO above 100 leaves
/// a quarter stop less. Judged on the brightest parts, so a silhouette against a bright sky passes.
fn push_limit(m: &Measured, s: Strictness) -> f32 {
    let base = match s {
        Strictness::Strict => 3.0,
        Strictness::Normal => 4.0,
        Strictness::Relaxed => 5.0,
    };
    let iso_stops = (m.iso.max(100) as f32 / 100.0).log2();
    (base - 0.25 * iso_stops).max(1.0)
}

fn exposure_ok(m: &Measured, s: Strictness) -> bool {
    if m.clipped > clipped_limit(s) {
        return false;
    }
    // The brightest parts should reach about half of the top (one stop under clipping).
    let push = (0.5 / m.high.max(1e-6)).log2() - m.compensation;
    push <= push_limit(m, s)
}

/// Nobody cut off: no main face's box touches the edge of the frame.
fn edge_ok(m: &Measured) -> bool {
    const MARGIN: f32 = 0.005;
    !m.main_faces().any(|f| {
        let [x, y, w, h] = f.area;
        x <= MARGIN || y <= MARGIN || x + w >= 1.0 - MARGIN || y + h >= 1.0 - MARGIN
    })
}

/// Eyes open: every main face's eye facing the camera is at least this open (eyelid gap over
/// eye width). Measured on 135 faces in real photos: open eyes mostly 0.2 and up, closed and
/// blinking 0.07-0.18; big laughs squeeze open eyes to about 0.12-0.16, which Strict counts as
/// closed. Faces that could not be judged (too small, turned away) don't decide.
fn open_limit(s: Strictness) -> f32 {
    match s {
        Strictness::Relaxed => 0.13,
        Strictness::Normal => 0.16,
        Strictness::Strict => 0.19,
    }
}

fn eyes_ok(m: &Measured, s: Strictness) -> bool {
    !m.main_faces().any(|f| f.open.is_some_and(|o| o < open_limit(s)))
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (na * nb).max(1e-9)
}

/// Shots taken within this many seconds of the one before, and this alike, are one burst.
const BURST_GAP: i64 = 3;
const BURST_LIKENESS: f32 = 0.9;

/// For each photo, whether it is the best of its burst (a photo on its own always is). The best
/// is the one whose focus is furthest inside its limit, among those whose exposure is fine.
fn burst_best(photos: &[&Measured], s: Strictness) -> Vec<bool> {
    let mut order: Vec<usize> = (0..photos.len()).collect();
    order.sort_by_key(|&i| (photos[i].seconds().unwrap_or(i64::MAX), i));
    let mut best = vec![false; photos.len()];
    let mut group: Vec<usize> = Vec::new();
    let finish = |group: &mut Vec<usize>, best: &mut Vec<bool>| {
        let score = |i: usize| {
            let m = photos[i];
            let focus = m.focus_ratio(s).unwrap_or(f32::INFINITY);
            (if exposure_ok(m, s) { 0.0 } else { 100.0 }) + focus
        };
        if let Some(&b) = group.iter().min_by(|&&a, &&b| score(a).total_cmp(&score(b))) {
            best[b] = true;
        }
        group.clear();
    };
    let mut last: Option<usize> = None;
    for i in order {
        let joins = last.is_some_and(|l| {
            let (a, b) = (photos[l], photos[i]);
            let close = matches!((a.seconds(), b.seconds()), (Some(x), Some(y)) if y - x <= BURST_GAP);
            // Without likeness numbers, closeness in time alone decides.
            let alike = a.likeness.is_empty() || b.likeness.is_empty() || cosine(&a.likeness, &b.likeness) >= BURST_LIKENESS;
            close && alike
        });
        if !joins {
            finish(&mut group, &mut best);
        }
        group.push(i);
        last = Some(i);
    }
    finish(&mut group, &mut best);
    best
}

/// What a Quick rating would do: per photo, the checks that are new for it and whether it
/// passes them; and how many photos pass each ticked check.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// For each photo (in the order given): the ticked checks it passed that had not counted
    /// for it before (one star each); None when it passed none of those, or was not measured.
    pub results: Vec<Option<Vec<String>>>,
    /// For each photo, the ticked checks it passes (counted before or not).
    pub passed: Vec<Vec<String>>,
    pub per_check: HashMap<String, usize>,
    /// Photos for which every ticked check had counted already.
    pub counted_already: usize,
    /// Stars that would be added in all: one per newly passed check, 5 stars at most per photo
    /// (checks passed beyond 5 stars still count).
    pub stars: usize,
    /// Photos that would get at least one star.
    pub photos: usize,
    /// Photos by how many stars they would get: `gains[0]` get +1, `gains[1]` +2, and so on.
    pub gains: [usize; 5],
    /// Photos where 5 stars kept a passed check from adding its star.
    pub at_five: usize,
    pub not_measured: usize,
}

/// "12 photos get stars: 8 get +1, 4 get +2 (16 stars in all)." for the window.
pub fn gains_text(o: &Outcome) -> String {
    match o.photos {
        0 => "No photo gets a star.".to_owned(),
        n => {
            let parts: Vec<String> = o.gains.iter().enumerate().filter(|(_, g)| **g > 0).map(|(i, g)| format!("{g} get +{}", i + 1)).collect();
            let photos = if n == 1 { "1 photo gets stars".to_owned() } else { format!("{n} photos get stars") };
            format!("{photos}: {} ({} star{} in all).", parts.join(", "), o.stars, if o.stars == 1 { "" } else { "s" })
        }
    }
}

/// Work out the outcome for `photos` (measurement, checks counted before, stars now).
pub fn outcome(photos: &[(Option<&Measured>, Vec<String>, u8)], ticked: &[&str], s: Strictness) -> Outcome {
    let mut out = Outcome { results: vec![None; photos.len()], passed: vec![Vec::new(); photos.len()], ..Default::default() };
    let measured: Vec<(usize, &Measured)> = photos.iter().enumerate().filter_map(|(i, p)| p.0.map(|m| (i, m))).collect();
    let best_of_burst: HashMap<usize, bool> = if ticked.contains(&"burst") {
        let list: Vec<&Measured> = measured.iter().map(|(_, m)| *m).collect();
        measured.iter().map(|(i, _)| *i).zip(burst_best(&list, s)).collect()
    } else {
        HashMap::new()
    };
    for (i, (m, counted, stars)) in photos.iter().enumerate() {
        let Some(m) = m else {
            out.not_measured += 1;
            continue;
        };
        let pass = |check: &str| match check {
            "focus" => m.focus_ratio(s).is_some_and(|r| r <= 1.0),
            "exposure" => exposure_ok(m, s),
            "burst" => best_of_burst.get(&i).copied().unwrap_or(true),
            "edge" => edge_ok(m),
"eyes" => eyes_ok(m, s),
            _ => false,
        };
        for &c in ticked {
            if pass(c) {
                *out.per_check.entry(c.to_owned()).or_default() += 1;
                out.passed[i].push(c.to_owned());
            }
        }
        let new: Vec<String> = ticked.iter().filter(|c| !counted.iter().any(|k| k == *c)).map(|c| c.to_string()).collect();
        if new.is_empty() {
            out.counted_already += 1;
            continue;
        }
        let passed_new: Vec<String> = new.into_iter().filter(|c| pass(c)).collect();
        if passed_new.is_empty() {
            continue;
        }
        let add = passed_new.len().min(5usize.saturating_sub(*stars as usize));
        if add > 0 {
            out.stars += add;
            out.photos += 1;
            out.gains[add - 1] += 1;
        }
        if add < passed_new.len() {
            out.at_five += 1;
        }
        out.results[i] = Some(passed_new);
    }
    out
}

// ---- Measuring (in its own process) --------------------------------------------------------

/// `develop --quick-measure <list> <out>`: measure each photo named in `list` (one path a
/// line) and append one JSON line per photo to `out`.
pub fn measure_cli(list: &Path, out: &Path) {
    use std::io::Write;
    let photos: Vec<PathBuf> = std::fs::read_to_string(list).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect();
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(out) else { return };
    for photo in photos {
        let key = crate::cull::key(&photo);
        let line = match measure_photo(&photo) {
            Ok(m) => m.to_json(&key, &photo),
            Err(e) => json!({"photo": photo.display().to_string(), "key": key, "error": e}),
        };
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }
}

/// Measurements from older versions (without eye openness) are measured again.
const MEASURE_VERSION: u64 = 2;

/// Google's face points model (MediaPipe Face Mesh V2, Apache 2.0): 478 points on a face from a
/// 256 x 256 picture of it, turned so the eyes are level.
const MESH_MODEL: &str = "face_landmarks_mediapipe.onnx";
/// The face points model's input size.
const MESH_SIDE: usize = 256;
/// Faces narrower than this (full-size pixels) are too small to judge the eyelids.
const MESH_MIN_FACE: f32 = 60.0;

static MESH: std::sync::OnceLock<Result<Mutex<ort::session::Session>, String>> = std::sync::OnceLock::new();

fn mesh() -> Result<&'static Mutex<ort::session::Session>, String> {
    MESH.get_or_init(|| {
        let path = crate::denoise::find_model(MESH_MODEL).ok_or_else(|| format!("The face points model ({MESH_MODEL}) was not found."))?;
        let (session, _) = crate::denoise::open_fastest(&path, &[1, MESH_SIDE, MESH_SIDE, 3], None)?;
        Ok(Mutex::new(session))
    })
    .as_ref()
    .map_err(|e| e.clone())
}

/// The eye points of the face points model: each eye's two corners and three upper/lower pairs.
const EYE_POINTS: [((usize, usize), [(usize, usize); 3]); 2] =
    [((33, 133), [(160, 144), (159, 145), (158, 153)]), ((362, 263), [(385, 380), (386, 374), (387, 373)])];

/// How open the eyes of a face are: the face is cut from the full-size picture (`rgb`), turned
/// so its eyes are level, and given to the face points model; for each eye, the gap between
/// the eyelids over the eye's width. The eye that looks wider is the one facing the camera,
/// and it decides: on a turned face the far eye is foreshortened and reads badly.
fn eye_openness(rgb: &[u16], width: u32, height: u32, f: &crate::skin::Face, scale: f32) -> Option<f32> {
    if f.w * scale < MESH_MIN_FACE {
        return None;
    }
    let input = face_square(rgb, width, height, f, scale);
    let session = mesh().ok()?;
    let tensor = ort::value::Tensor::from_array(([1usize, MESH_SIDE, MESH_SIDE, 3], input.into_boxed_slice())).ok()?;
    let mut session = session.lock().ok()?;
    let outputs = session.run(ort::inputs![tensor]).ok()?;
    let points = outputs[0].try_extract_tensor::<f32>().ok()?.1.to_vec();
    openness_from_points(&points)
}

/// The face's square for the face points model: centred on the face, 1.5 times its size,
/// turned so the eyes are level, as RGB from 0 to 1.
fn face_square(rgb: &[u16], width: u32, height: u32, f: &crate::skin::Face, scale: f32) -> Vec<f32> {
    let [r, l] = [f.landmarks[0], f.landmarks[1]];
    let angle = (l[1] - r[1]).atan2(l[0] - r[0]);
    let (cx, cy) = ((f.x + f.w / 2.0) * scale, (f.y + f.h / 2.0) * scale);
    let size = f.w.max(f.h) * scale * 1.5;
    let (cs, sn) = (angle.cos(), angle.sin());
    let mut out = vec![0f32; MESH_SIDE * MESH_SIDE * 3];
    for v in 0..MESH_SIDE {
        for u in 0..MESH_SIDE {
            let (a, b) = ((u as f32 + 0.5) / MESH_SIDE as f32 - 0.5, (v as f32 + 0.5) / MESH_SIDE as f32 - 0.5);
            let (dx, dy) = (a * size, b * size);
            let (x, y) = (cx + dx * cs - dy * sn, cy + dx * sn + dy * cs);
            if x >= 0.0 && y >= 0.0 && (x as u32) < width && (y as u32) < height {
                let i = (((y as u32) * width + x as u32) * 3) as usize;
                let o = (v * MESH_SIDE + u) * 3;
                for c in 0..3 {
                    out[o + c] = rgb[i + c] as f32 / 65535.0;
                }
            }
        }
    }
    out
}

/// Eye openness from the model's points (x, y, z for each of 478): see `eye_openness`.
fn openness_from_points(points: &[f32]) -> Option<f32> {
    if points.len() < 478 * 3 {
        return None;
    }
    let p = |i: usize| (points[i * 3], points[i * 3 + 1]);
    let dist = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1);
    let eyes: Vec<(f32, f32)> = EYE_POINTS
        .iter()
        .map(|((c0, c1), pairs)| {
            let w = dist(p(*c0), p(*c1));
            let h = pairs.iter().map(|(u, d)| dist(p(*u), p(*d))).sum::<f32>() / 3.0;
            (h / w.max(1e-6), w)
        })
        .collect();
    let facing = if eyes[0].1 >= eyes[1].1 { eyes[0] } else { eyes[1] };
    (facing.1 > 2.0).then_some(facing.0)
}

/// Eyes are judged at one scale for every face: the square over the eyes is scaled to
/// `EYES_SIDE` pixels (averaging, never enlarging), so a sharp eye reads the same whatever the
/// camera's resolution or the face's size in the frame.
const EYES_SIDE: u32 = 256;

fn eyes_width(rgb: &[u16], width: u32, height: u32, x: u32, y: u32, side: u32) -> Option<f32> {
    let side = side.min(width - x).min(height - y);
    if side < 32 {
        return None;
    }
    let out = EYES_SIDE.min(side);
    let mut small = vec![0u16; (out * out * 3) as usize];
    for oy in 0..out {
        let (sy0, sy1) = (y + oy * side / out, (y + (oy + 1) * side / out).max(y + oy * side / out + 1));
        for ox in 0..out {
            let (sx0, sx1) = (x + ox * side / out, (x + (ox + 1) * side / out).max(x + ox * side / out + 1));
            let mut sum = [0u64; 3];
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let i = ((sy * width + sx) * 3) as usize;
                    for c in 0..3 {
                        sum[c] += rgb[i + c] as u64;
                    }
                }
            }
            let n = ((sy1 - sy0) * (sx1 - sx0)) as u64;
            let o = ((oy * out + ox) * 3) as usize;
            for c in 0..3 {
                small[o + c] = (sum[c] / n.max(1)) as u16;
            }
        }
    }
    // Even out the brightness: a dark or flat face would hide its edges below the measure's
    // threshold. The 1st to 99th percentile of brightness is stretched to the full range.
    let mut luma: Vec<u32> = small.chunks_exact(3).map(|p| (p[0] as u32 * 2126 + p[1] as u32 * 7152 + p[2] as u32 * 722) / 10000).collect();
    luma.sort_unstable();
    let (lo, hi) = (luma[luma.len() / 100] as f32, luma[luma.len() * 99 / 100] as f32);
    if hi - lo > 256.0 {
        let gain = 65535.0 / (hi - lo);
        for v in small.iter_mut() {
            *v = ((*v as f32 - lo) * gain).clamp(0.0, 65535.0) as u16;
        }
    }
    crate::focus::edge_width_in(&small, out, out, 0, 0, out)
}

pub fn measure_photo(photo: &Path) -> Result<Measured, String> {
    let gpu = crate::mcp::gpu()?;
    let mut opened = crate::mcp::open_photo(photo, 0.0)?;
    let (levels, compensation) = (opened.levels, opened.exposure_compensation);
    let (rgb, width, height) = opened.render_full(gpu).map_err(|e| format!("Rendering failed: {e}"))?;
    let meta = std::mem::take(&mut opened.photo);
    drop(opened);
    let sharpest = crate::focus::sharpest(&rgb, width, height);
    // An 8-bit copy about 1280 px across, for the face finder and the likeness numbers.
    let step = (width.max(height) / 1280).max(1);
    let (sw, sh) = (width / step, height / step);
    let mut small = image::RgbImage::new(sw, sh);
    for y in 0..sh {
        for x in 0..sw {
            let i = (((y * step) * width + x * step) * 3) as usize;
            small.put_pixel(x, y, image::Rgb([(rgb[i] >> 8) as u8, (rgb[i + 1] >> 8) as u8, (rgb[i + 2] >> 8) as u8]));
        }
    }
    let found = crate::skin::faces(small.as_raw(), sw as usize, sh as usize).unwrap_or_default();
    let scale = step as f32;
    let faces = found
        .iter()
        .map(|f| {
            // A square over both eyes, a little more than twice as wide as the eyes are apart.
            let [r, l] = [f.landmarks[0], f.landmarks[1]];
            let (cx, cy) = ((r[0] + l[0]) * 0.5 * scale, (r[1] + l[1]) * 0.5 * scale);
            let apart = ((r[0] - l[0]).hypot(r[1] - l[1]) * scale).max(1.0);
            let side = (apart * 2.2).max(48.0) as u32;
            let (x, y) = ((cx - side as f32 * 0.5).max(0.0) as u32, (cy - side as f32 * 0.5).max(0.0) as u32);
            let eyes_px = eyes_width(&rgb, width, height, x.min(width - 1), y.min(height - 1), side);
            let open = eye_openness(&rgb, width, height, f, scale);
            FaceMeasure { area: [f.x / sw as f32, f.y / sh as f32, f.w / sw as f32, f.h / sh as f32], eyes_px, open }
        })
        .collect();
    let likeness = if crate::clip::available() { crate::clip::image_embedding(&small).unwrap_or_default() } else { Vec::new() };
    Ok(Measured {
        taken: meta.date_time_original.clone().unwrap_or_default(),
        iso: meta.iso.unwrap_or(100),
        long_edge: width.max(height),
        sharpest,
        faces,
        clipped: levels.clipped,
        high: levels.high,
        compensation,
        likeness,
    })
}

// ---- The cache and the job the window runs -------------------------------------------------

fn cache_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("quick-rating.jsonl"))
}

/// Measurements kept between runs, by photo and key.
pub fn load_cache() -> HashMap<PathBuf, (String, Measured)> {
    let mut out = HashMap::new();
    let Some(file) = cache_file() else { return out };
    for line in std::fs::read_to_string(file).unwrap_or_default().lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if v.get("error").is_none() && v["version"].as_u64() == Some(MEASURE_VERSION) {
                if let (Some(photo), Some(key)) = (v["photo"].as_str(), v["key"].as_str()) {
                    out.insert(PathBuf::from(photo), (key.to_owned(), Measured::from_json(&v)));
                }
            }
        }
    }
    out
}

pub fn save_cache(cache: &HashMap<PathBuf, (String, Measured)>) {
    let Some(file) = cache_file() else { return };
    let text: String = cache.iter().map(|(p, (k, m))| format!("{}\n", m.to_json(k, p))).collect();
    let tmp = file.with_extension("jsonl.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
}

/// Progress of measuring, shared with the window.
#[derive(Default)]
pub struct Progress {
    pub total: usize,
    pub done: usize,
    pub failed: Vec<String>,
    pub finished: bool,
    pub cancel: bool,
    pub measured: HashMap<PathBuf, Measured>,
}

/// Measure `photos` in the background (cached ones at once), with a separate Develop process
/// for the rest. Returns the shared progress.
pub fn start(photos: Vec<PathBuf>, ctx: eframe::egui::Context) -> Arc<Mutex<Progress>> {
    let progress = Arc::new(Mutex::new(Progress { total: photos.len(), ..Default::default() }));
    let shared = progress.clone();
    std::thread::spawn(move || {
        let mut cache = load_cache();
        let mut missing = Vec::new();
        {
            let mut p = shared.lock().unwrap();
            for photo in &photos {
                match cache.get(photo) {
                    Some((key, m)) if *key == crate::cull::key(photo) => {
                        p.measured.insert(photo.clone(), m.clone());
                        p.done += 1;
                    }
                    _ => missing.push(photo.clone()),
                }
            }
        }
        ctx.request_repaint();
        if !missing.is_empty() {
            run_measurer(&missing, &shared, &mut cache, &ctx);
            save_cache(&cache);
        }
        shared.lock().unwrap().finished = true;
        ctx.request_repaint();
    });
    progress
}

fn run_measurer(missing: &[PathBuf], shared: &Arc<Mutex<Progress>>, cache: &mut HashMap<PathBuf, (String, Measured)>, ctx: &eframe::egui::Context) {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let dir = std::env::temp_dir().join(format!("develop-quick-{}-{stamp}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let (list, out) = (dir.join("photos.txt"), dir.join("measured.jsonl"));
    let text: String = missing.iter().map(|p| format!("{}\n", p.display())).collect();
    if std::fs::write(&list, text).is_err() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let mut command = std::process::Command::new(exe);
    command.arg("--quick-measure").arg(&list).arg(&out);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window; below-normal priority so the window stays quick while it works.
        command.creation_flags(0x0800_0000 | 0x0000_4000);
    }
    let Ok(mut child) = command.spawn() else {
        shared.lock().unwrap().failed.push("Develop could not start measuring.".into());
        return;
    };
    let mut read = 0usize;
    loop {
        let exited = child.try_wait().ok().flatten().is_some();
        let lines: Vec<String> = std::fs::read_to_string(&out).unwrap_or_default().lines().map(str::to_owned).collect();
        // Only whole lines (the last may still be being written while the process runs).
        let usable = if exited { lines.len() } else { lines.len().saturating_sub(1) };
        for line in lines.iter().take(usable).skip(read) {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            let photo = PathBuf::from(v["photo"].as_str().unwrap_or(""));
            let mut p = shared.lock().unwrap();
            p.done += 1;
            match v.get("error").and_then(|e| e.as_str()) {
                Some(e) => p.failed.push(format!("{}: {e}", photo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())),
                None => {
                    let m = Measured::from_json(&v);
                    cache.insert(photo.clone(), (v["key"].as_str().unwrap_or("").to_owned(), m.clone()));
                    p.measured.insert(photo, m);
                }
            }
        }
        read = read.max(usable);
        ctx.request_repaint();
        if exited {
            break;
        }
        if shared.lock().unwrap().cancel {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(taken: &str, focus: f32) -> Measured {
        Measured { taken: taken.into(), iso: 100, long_edge: 6000, sharpest: Some(focus), high: 0.8, ..Default::default() }
    }

    #[test]
    fn each_check_counts_once_and_only_new_ones_decide() {
        let sharp = shot("2026:01:01 10:00:00", 3.0);
        let photos = vec![(Some(&sharp), vec![], 2u8), (Some(&sharp), vec!["focus".to_owned()], 3u8)];
        let o = outcome(&photos, &["focus"], Strictness::Normal);
        assert_eq!(o.results[0], Some(vec!["focus".to_owned()]));
        assert_eq!(o.results[1], None, "focus counted already: no second star");
        assert_eq!(o.counted_already, 1);
        // Focus counted, exposure new: only exposure decides.
        let o = outcome(&photos[1..], &["focus", "exposure"], Strictness::Normal);
        assert_eq!(o.results[0], Some(vec!["exposure".to_owned()]));
    }

    #[test]
    fn one_star_for_each_check_passed() {
        let sharp = shot("x", 3.0);
        let soft = shot("x", 9.0);
        // Sharp and well exposed: +2. Soft but well exposed: +1 (failing focus doesn't stop it).
        let o = outcome(&[(Some(&sharp), vec![], 0u8), (Some(&soft), vec![], 0u8)], &["focus", "exposure"], Strictness::Normal);
        assert_eq!(o.results[0].as_ref().map(Vec::len), Some(2));
        assert_eq!(o.results[1], Some(vec!["exposure".to_owned()]));
        assert_eq!((o.stars, o.photos, o.gains[0], o.gains[1]), (3, 2, 1, 1));
        // At 4 stars, two passes add only one: 5 at most.
        let o = outcome(&[(Some(&sharp), vec![], 4)], &["focus", "exposure"], Strictness::Normal);
        assert_eq!((o.stars, o.at_five), (1, 1));
    }

    #[test]
    fn soft_photos_fail_focus_and_strictness_matters() {
        let soft = shot("2026:01:01 10:00:00", 3.9);
        let photos = vec![(Some(&soft), vec![], 0u8)];
        assert_eq!(outcome(&photos, &["focus"], Strictness::Normal).stars, 0);
        assert_eq!(outcome(&photos, &["focus"], Strictness::Relaxed).stars, 1);
        // A bigger picture spreads the same detail over more pixels.
        let big = Measured { long_edge: 9600, ..soft.clone() };
        assert_eq!(outcome(&[(Some(&big), vec![], 0)], &["focus"], Strictness::Normal).stars, 1);
    }

    #[test]
    fn eyes_decide_focus_when_there_is_a_face() {
        let mut m = shot("2026:01:01 10:00:00", 2.9);
        m.faces = vec![FaceMeasure { area: [0.4, 0.3, 0.1, 0.12], eyes_px: Some(9.0), open: None }];
        assert_eq!(outcome(&[(Some(&m), vec![], 0)], &["focus"], Strictness::Normal).stars, 0, "sharp background, soft eyes");
    }

    #[test]
    fn only_the_best_of_a_burst_passes() {
        let (a, b, c) = (shot("2026:01:01 10:00:00", 3.4), shot("2026:01:01 10:00:01", 3.0), shot("2026:01:01 10:05:00", 3.4));
        let photos = vec![(Some(&a), vec![], 0u8), (Some(&b), vec![], 0u8), (Some(&c), vec![], 0u8)];
        let o = outcome(&photos, &["burst"], Strictness::Normal);
        assert_eq!(o.results.iter().map(Option::is_some).collect::<Vec<_>>(), [false, true, true]);
    }

    #[test]
    fn exposure_fails_only_what_cannot_be_brought_back() {
        let ok = shot("x", 3.0);
        let blown = Measured { clipped: 0.4, ..ok.clone() };
        let dark = Measured { high: 0.01, ..ok.clone() };
        let dark_low_iso_relaxed = Measured { high: 0.03, ..ok.clone() };
        assert!(exposure_ok(&ok, Strictness::Normal));
        assert!(!exposure_ok(&blown, Strictness::Normal));
        assert!(!exposure_ok(&dark, Strictness::Normal));
        assert!(exposure_ok(&dark_low_iso_relaxed, Strictness::Relaxed));
        let dark_high_iso = Measured { iso: 6400, ..dark_low_iso_relaxed };
        assert!(!exposure_ok(&dark_high_iso, Strictness::Relaxed), "noise at high ISO allows less pushing");
    }

    #[test]
    fn a_face_cut_by_the_frame_fails_edge() {
        let mut m = shot("x", 3.0);
        m.faces = vec![FaceMeasure { area: [0.0, 0.3, 0.1, 0.12], eyes_px: None, open: None }];
        assert!(!edge_ok(&m));
        m.faces[0].area[0] = 0.2;
        assert!(edge_ok(&m));
    }

    #[test]
    fn closed_eyes_fail_and_strictness_moves_the_line() {
        let mut m = shot("x", 3.0);
        m.faces = vec![FaceMeasure { area: [0.4, 0.3, 0.1, 0.12], eyes_px: None, open: Some(0.15) }];
        let photos = [(Some(&m), vec![], 0u8)];
        assert_eq!(outcome(&photos, &["eyes"], Strictness::Relaxed).stars, 1);
        assert_eq!(outcome(&photos, &["eyes"], Strictness::Normal).stars, 0);
        m.faces[0].open = Some(0.3);
        assert_eq!(outcome(&[(Some(&m), vec![], 0)], &["eyes"], Strictness::Strict).stars, 1);
        // Nobody in the photo, or eyes that could not be judged: nobody is blinking.
        m.faces[0].open = None;
        assert_eq!(outcome(&[(Some(&m), vec![], 0)], &["eyes"], Strictness::Strict).stars, 1);
    }

    #[test]
    fn the_eye_facing_the_camera_decides() {
        // Two eyes from the model's points: the left one wide and closed, the right one narrow
        // (far side of a turned face) and reading open.
        let mut points = vec![0f32; 478 * 3];
        let mut set = |i: usize, x: f32, y: f32| {
            points[i * 3] = x;
            points[i * 3 + 1] = y;
        };
        set(33, 100.0, 100.0);
        set(133, 140.0, 100.0);
        for (u, d) in [(160, 144), (159, 145), (158, 153)] {
            set(u, 120.0, 98.0);
            set(d, 120.0, 102.0);
        }
        set(362, 160.0, 100.0);
        set(263, 175.0, 100.0);
        for (u, d) in [(385, 380), (386, 374), (387, 373)] {
            set(u, 167.0, 96.0);
            set(d, 167.0, 104.0);
        }
        let open = openness_from_points(&points).unwrap();
        assert!((open - 0.1).abs() < 1e-4, "{open}");
    }

    #[test]
    fn five_stars_stay_five() {
        let sharp = shot("x", 3.0);
        let o = outcome(&[(Some(&sharp), vec![], 5)], &["focus"], Strictness::Normal);
        assert_eq!((o.stars, o.at_five), (0, 1));
        assert!(o.results[0].is_some(), "the check still counts");
    }
}

// ---- The window ----------------------------------------------------------------------------

use crate::{theme, ui};
use eframe::egui;

/// The Quick rating window for a set of photos.
pub struct Window {
    pub photos: Vec<PathBuf>,
    progress: Arc<Mutex<Progress>>,
    /// Folded into the top bar while it looks at the photos (see `top_bar`).
    pub folded: bool,
    /// Just opened: a quick tap can press and let go in one frame, and that press isn't one
    /// outside the window.
    new: bool,
}

/// Ticks and strictness, kept between runs while Develop is open.
pub struct Choices {
    pub ticked: [bool; 5],
    pub strictness: Strictness,
}

impl Default for Choices {
    fn default() -> Self {
        Choices { ticked: [true, true, false, false, false], strictness: Strictness::Normal }
    }
}

/// What the window asks the app to do.
pub enum Asked {
    Close,
    /// Add these: per photo, the new checks it passed.
    Add(Vec<(PathBuf, Vec<String>)>),
}

impl Window {
    pub fn open(photos: Vec<PathBuf>, ctx: &egui::Context) -> Window {
        let progress = start(photos.clone(), ctx.clone());
        Window { photos, progress, folded: false, new: true }
    }

    /// For the top bar while folded: what it says, and whether looking is finished.
    pub fn top_bar(&self) -> Option<(String, bool)> {
        if !self.folded {
            return None;
        }
        let p = self.progress.lock().unwrap();
        Some(if p.finished {
            ("Quick rating done: see the result".to_owned(), true)
        } else {
            (format!("Quick rating  {} of {}", p.done.min(p.total), p.total), false)
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, choices: &mut Choices, store: &crate::settings::Store) -> Option<Asked> {
        if self.folded {
            if !self.progress.lock().unwrap().finished {
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            }
            return None;
        }
        let new = std::mem::take(&mut self.new);
        let mut asked = None;
        let mut fold = false;
        let title = if self.photos.len() == 1 { "Quick rating".to_owned() } else { format!("Quick rating: {} photos", self.photos.len()) };
        let p = self.progress.lock().unwrap();
        let ticked: Vec<&str> = CHECKS.iter().zip(choices.ticked).filter(|((n, ..), t)| *t && available(n)).map(|((n, ..), _)| *n).collect();
        let rows: Vec<(Option<&Measured>, Vec<String>, u8)> =
            self.photos.iter().map(|ph| (p.measured.get(ph), store.checks(ph).counted, store.rating(ph))).collect();
        let result = outcome(&rows, &ticked, choices.strictness);
        let shown = egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.set_max_width(440.0);
            ui.label("Photos get one more star for each of the chosen checks they pass, on top of the stars they have (5 at most). Each check counts once per photo.");
            ui.add_space(8.0);
            for (i, (name, label, hint)) in CHECKS.iter().enumerate() {
                ui.horizontal(|ui| {
                    let ok = available(name);
                    let mut on = choices.ticked[i] && ok;
                    let r = ui.add_enabled(ok, egui::Checkbox::new(&mut on, *label)).on_hover_text(*hint).on_disabled_hover_text("Needs a download that is not part of Develop yet");
                    if r.changed() {
                        choices.ticked[i] = on;
                    }
                    if !ok {
                        ui.label(ui::dim("needs a download", 11.0));
                    } else if p.finished && on {
                        ui.label(ui::dim(format!("{} pass", result.per_check.get(*name).copied().unwrap_or(0)), 11.0));
                    }
                });
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("How strict");
                for s in [Strictness::Relaxed, Strictness::Normal, Strictness::Strict] {
                    let name = match s {
                        Strictness::Relaxed => "Relaxed",
                        Strictness::Normal => "Normal",
                        Strictness::Strict => "Strict",
                    };
                    ui.selectable_value(&mut choices.strictness, s, name);
                }
            });
            ui.add_space(8.0);
            if !p.finished {
                ui.add(egui::ProgressBar::new(p.done as f32 / p.total.max(1) as f32).text(format!("Looking at photo {} of {}", (p.done + 1).min(p.total), p.total)));
                ui.label(ui::dim("Click Keep working, or anywhere outside this window, and it moves to the top bar while it looks; click it there to come back here.", 11.0));
            } else {
                let mut lines = vec![gains_text(&result)];
                if result.at_five > 0 {
                    lines.push(format!("{} reach 5 stars, which is as high as stars go.", result.at_five));
                }
                if result.counted_already > 0 {
                    lines.push(format!("{} had these checks counted already.", result.counted_already));
                }
                if !p.failed.is_empty() {
                    lines.push(format!("{} could not be looked at.", p.failed.len()));
                }
                ui.label(lines.join(" "));
                if !p.failed.is_empty() {
                    ui.label(ui::dim(p.failed.iter().take(3).cloned().collect::<Vec<_>>().join("\n"), 10.5));
                }
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let some = result.results.iter().any(Option::is_some);
                if p.finished && some && ui::button(ui, "Add the stars", egui::vec2(120.0, 28.0), ui::Look::primary(), theme::font(12.5), None).clicked() {
                    let add = self.photos.iter().zip(&result.results).filter_map(|(ph, r)| r.clone().map(|r| (ph.clone(), r))).collect();
                    asked = Some(Asked::Add(add));
                }
                if !p.finished && ui::button(ui, "Keep working", egui::vec2(120.0, 28.0), ui::Look::primary(), theme::font(12.5), None).on_hover_text("Moves this to the top bar while it looks at the photos").clicked() {
                    fold = true;
                }
                if ui::button(ui, if p.finished { "Close" } else { "Cancel" }, egui::vec2(90.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked() {
                    asked = Some(Asked::Close);
                }
            });
        });
        // A click elsewhere in the app while it looks: out of the way, into the top bar.
        if let Some(rect) = shown.map(|s| s.response.rect) {
            let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|at| !rect.contains(at)));
            if outside && !new && !p.finished {
                fold = true;
            }
        }
        drop(p);
        if fold && asked.is_none() {
            self.folded = true;
        }
        if matches!(asked, Some(Asked::Close)) {
            self.progress.lock().unwrap().cancel = true;
        }
        asked
    }
}

#[cfg(test)]
mod sample {
    /// `QUICK_SAMPLE=<measured.jsonl> cargo test sample -- --nocapture`: what each strictness
    /// decides for measured photos.
    #[test]
    fn sample() {
        let Some(file) = std::env::var_os("QUICK_SAMPLE") else { return };
        let ms: Vec<(String, super::Measured)> = std::fs::read_to_string(file).unwrap().lines().map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            (v["photo"].as_str().unwrap().rsplit('/').next().unwrap().to_owned(), super::Measured::from_json(&v))
        }).collect();
        for s in [super::Strictness::Relaxed, super::Strictness::Normal, super::Strictness::Strict] {
            for check in ["focus", "exposure", "burst", "edge"] {
                let rows: Vec<_> = ms.iter().map(|(_, m)| (Some(m), vec![], 0u8)).collect();
                let o = super::outcome(&rows, &[check], s);
                let pass: Vec<&str> = ms.iter().zip(&o.results).filter(|(_, r)| r.is_some()).map(|((n, _), _)| &n[3..8]).collect();
                println!("{:?} {check}: {} pass {:?}", s, pass.len(), pass);
            }
        }
    }
}

// ---- Requests from phones, through Develop server ------------------------------------------

/// A Quick rating a phone asked for, picked up from the server (see phone_helper.rs).
pub struct Remote {
    pub joined: develop_engine::helper::Joined,
    pub id: String,
    /// "dry", "run" or "undo".
    pub kind: String,
    pub photos: Vec<PathBuf>,
    pub checks: Vec<String>,
    pub strictness: Strictness,
    /// For "undo": the run to take back.
    pub undo: String,
    progress: Option<Arc<Mutex<Progress>>>,
    reported: Option<std::time::Instant>,
}

impl Remote {
    pub fn new(joined: develop_engine::helper::Joined, v: &Value, photos: Vec<PathBuf>) -> Remote {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_owned();
        Remote {
            joined,
            id: s("job"),
            kind: s("kind"),
            photos,
            checks: v["checks"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).filter(|c| available(c)).map(str::to_owned).collect(),
            strictness: Strictness::from_name(v["strictness"].as_str().unwrap_or("")),
            undo: s("undo"),
            progress: None,
            reported: None,
        }
    }
}

/// The request being done (one at a time), and the window's context to wake it.
pub static REMOTE: Mutex<Option<Remote>> = Mutex::new(None);
static CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();

/// The photos of the request being done, if there is one.
pub fn remote_photos() -> Option<Vec<PathBuf>> {
    REMOTE.lock().unwrap().as_ref().map(|r| r.photos.clone())
}

/// Wake the window to carry on with a request.
pub fn wake() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

fn run_file(job: &str) -> Option<PathBuf> {
    let safe: String = job.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    crate::settings::settings_dir().map(|d| d.join("quick-runs").join(format!("{safe}.json")))
}

/// The end of a request is being told: no new one is asked for meanwhile, as that would say that
/// this one was lost.
static TELLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A request is being done, or its end told.
pub fn remote_busy() -> bool {
    TELLING.load(std::sync::atomic::Ordering::SeqCst) || REMOTE.lock().unwrap().is_some()
}

fn report(joined: &develop_engine::helper::Joined, job: &str, result: Value, done: bool) {
    let (joined, job) = (joined.clone(), job.to_owned());
    if done {
        TELLING.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    std::thread::spawn(move || {
        // The end is told again until the server has heard it, or the phone would wait for it.
        for _ in 0..20 {
            let now = crate::phone_helper::joined_now(&joined.server).unwrap_or_else(|| joined.clone());
            if develop_engine::helper::cull_report(&now, &job, result.clone(), done).is_ok() || !done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
        if done {
            TELLING.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    });
}

/// When the window last drew a frame, and whether a request is done without it: a minimized or
/// hidden window isn't drawn, and a phone shouldn't wait until it is back.
static FRAME: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static WITHOUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A window that has work but drew no frame for this long isn't being drawn.
const NOT_DRAWN: std::time::Duration = std::time::Duration::from_secs(5);

/// The window's part, every frame.
pub fn remote_frame(store: &mut crate::settings::Store, ctx: &egui::Context) {
    {
        let mut frame = FRAME.lock().unwrap();
        *frame = Some(std::time::Instant::now());
        if WITHOUT.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
    }
    remote_step(store, ctx);
}

/// Stay with a request the window was handed until it is done, and do it here if the window isn't
/// being drawn. True when that was so: the photos' files changed without the window.
pub fn see_through() -> bool {
    let since = std::time::Instant::now();
    while REMOTE.lock().unwrap().is_some() {
        std::thread::sleep(std::time::Duration::from_millis(250));
        {
            // (Held while deciding, so that a frame beginning now either counts or sees it.)
            let frame = FRAME.lock().unwrap();
            if since.elapsed() < NOT_DRAWN || frame.is_some_and(|f| f.elapsed() < NOT_DRAWN) {
                continue;
            }
            WITHOUT.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        crate::background::rate_without_window();
        WITHOUT.store(false, std::sync::atomic::Ordering::SeqCst);
        return true;
    }
    false
}

/// Carry on with a phone's request, on the settings store of whoever does it: the window
/// (remote_frame), or what does it without one.
pub fn remote_step(store: &mut crate::settings::Store, ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
    let mut slot = REMOTE.lock().unwrap();
    let Some(job) = slot.as_mut() else { return };
    if job.kind == "undo" {
        let run: Vec<(String, Vec<String>, Value)> = run_file(&job.undo).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // Stars added per photo (older records: true for one star).
        let run: Vec<(String, Vec<String>, u8)> = run.into_iter().map(|(p, c, a)| (p, c, a.as_u64().map_or(a.as_bool().unwrap_or(false) as u8, |n| n as u8))).collect();
        let found = !run.is_empty();
        for (photo, checks, added) in &run {
            store.undo_quick_star(Path::new(photo), checks, *added);
        }
        if let Some(f) = run_file(&job.undo) {
            let _ = std::fs::remove_file(f);
        }
        let result = if found { json!({ "ok": true, "photos": run.len() }) } else { json!({ "error": "this computer has no record of that Quick rating" }) };
        report(&job.joined, &job.id, result, true);
        *slot = None;
        return;
    }
    let progress = job.progress.get_or_insert_with(|| start(job.photos.clone(), ctx.clone())).clone();
    let p = progress.lock().unwrap();
    let ticked: Vec<&str> = job.checks.iter().map(String::as_str).collect();
    let rows: Vec<(Option<&Measured>, Vec<String>, u8)> = job.photos.iter().map(|ph| (p.measured.get(ph), store.checks(ph).counted, store.rating(ph))).collect();
    let o = outcome(&rows, &ticked, job.strictness);
    let counts = json!({ "count": o.photos, "stars": o.stars, "gains": o.gains, "per_check": o.per_check, "at_five": o.at_five, "counted_already": o.counted_already, "looked_at": p.done, "total": p.total, "failed": p.failed.len() });
    if !p.finished {
        // The counts so far, every few seconds: a dry run's for a phone that can't wait for all,
        // and a run's for the phone's progress bar (stars are added only once all are looked at).
        if job.reported.map_or(true, |t| t.elapsed().as_secs() >= 3) {
            report(&job.joined, &job.id, counts, false);
            job.reported = Some(std::time::Instant::now());
        }
        // Also while one photo takes long: a window that isn't drawn is taken for a hidden one.
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
        return;
    }
    if job.kind == "run" {
        let run: Vec<(String, Vec<String>, u8)> = job
            .photos
            .iter()
            .zip(&o.results)
            .filter_map(|(ph, r)| r.as_ref().map(|r| (ph, r)))
            .map(|(ph, r)| (ph.display().to_string(), r.clone(), store.add_quick_star(ph, r)))
            .collect();
        if let Some(f) = run_file(&job.id) {
            let _ = std::fs::create_dir_all(f.parent().unwrap_or(Path::new(".")));
            let _ = std::fs::write(f, serde_json::to_vec(&run).unwrap_or_default());
        }
    }
    report(&job.joined, &job.id, counts, true);
    drop(p);
    *slot = None;
}

#[cfg(test)]
mod eyes_check {
    /// `QUICK_EYES_LABELS=<labels.tsv>` (photo, face number, open or closed, from looking at
    /// each face): how well Eyes open does on real photos at Normal. Skipped without it.
    #[test]
    fn eyes_open_on_labelled_photos() {
        let Some(file) = std::env::var_os("QUICK_EYES_LABELS") else { return };
        let labels: Vec<(String, usize, bool)> = std::fs::read_to_string(file)
            .unwrap()
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                Some((f.first()?.to_string(), f.get(1)?.parse().ok()?, *f.get(2)? == "open"))
            })
            .collect();
        let mut photos: Vec<&str> = labels.iter().map(|l| l.0.as_str()).collect();
        photos.dedup();
        let mut found: std::collections::HashMap<(String, usize), Option<f32>> = Default::default();
        for photo in photos {
            let path = std::path::Path::new(photo);
            let m = super::measure_photo(path).unwrap();
            // Faces in the order the face finder gives them, as labelled.
            for (n, f) in m.faces.iter().enumerate() {
                found.insert((photo.to_owned(), n), f.open);
            }
        }
        let limit = super::open_limit(super::Strictness::Normal);
        let (mut closed, mut caught, mut open, mut flagged) = (0, 0, 0, 0);
        for (photo, n, is_open) in &labels {
            let Some(Some(o)) = found.get(&(photo.clone(), *n)) else { continue };
            if *is_open {
                open += 1;
                flagged += (*o < limit) as usize;
            } else {
                closed += 1;
                caught += (*o < limit) as usize;
            }
        }
        println!("closed caught {caught}/{closed}, open flagged {flagged}/{open}");
        assert!(caught * 10 >= closed * 7, "too few closed eyes caught");
        assert!(flagged * 10 <= open * 2, "too many open eyes flagged");
    }
}
