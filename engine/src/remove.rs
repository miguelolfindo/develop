//! Remove: something painted over is taken out of the photo, and the place filled with what could
//! be behind it (what is stored is in core's `removals`).
//!
//! A fill is a small picture in the photo's own light (camera colour, linear, as `raw` leaves it).
//! It is put into the stored picture itself, before anything else reads that, so spots, masks,
//! every slider, every zoom and every export see the photo without what was removed. The pixels it
//! covers are kept (`Placed`), so it can be taken out again without opening the photo anew.
//!
//! There are two ways to make one (`Way`): a network trained for it, and small pieces of the photo
//! around the place.

use std::path::{Path, PathBuf};

use rayon::prelude::*;

pub use develop_core::removals::*;

use crate::color::{invert, CameraColor, Mat3};
use crate::raw::MipLevel;

/// The network's file, and the side of the square picture it works on.
pub const MODEL: &str = "remove_fill.onnx";
const SIDE: usize = 512;

/// Whether the network is there.
pub fn has_network() -> bool {
    cfg!(feature = "ai") && crate::files::find_model(MODEL).is_some()
}

/// A part of one level of the stored picture, in that level's pixels: x, y, width, height.
pub type Area = [u32; 4];

/// The stored picture with its smaller copies, wherever it is kept: in memory or on the graphics
/// card. Pixels are red, green, blue and one more, as half floats.
pub trait Levels {
    /// The size of each level, the full one first.
    fn sizes(&self) -> Vec<(u32, u32)>;
    fn read(&self, level: usize, area: Area) -> Result<Vec<u16>, String>;
    fn write(&mut self, level: usize, area: Area, rgba: &[u16]);
}

impl Levels for Vec<MipLevel> {
    fn sizes(&self) -> Vec<(u32, u32)> {
        self.iter().map(|m| (m.width, m.height)).collect()
    }

    fn read(&self, level: usize, [x, y, w, h]: Area) -> Result<Vec<u16>, String> {
        let m = &self[level];
        Ok((y..y + h).flat_map(|r| &m.rgba[(r * m.width + x) as usize * 4..][..w as usize * 4]).copied().collect())
    }

    fn write(&mut self, level: usize, [x, y, w, _]: Area, rgba: &[u16]) {
        let m = &mut self[level];
        for (r, row) in rgba.chunks_exact(w as usize * 4).enumerate() {
            m.rgba[((y as usize + r) * m.width as usize + x as usize) * 4..][..row.len()].copy_from_slice(row);
        }
    }
}

fn to_f32(rgba: &[u16]) -> Vec<[f32; 3]> {
    rgba.par_chunks_exact(4).map(|p| [p[0], p[1], p[2]].map(|v| half::f16::from_bits(v).to_f32())).collect()
}

fn to_f16(rgb: &[[f32; 3]]) -> Vec<u16> {
    rgb.par_iter().flat_map_iter(|p| [p[0], p[1], p[2], 1.0]).map(|v| half::f16::from_f32(v).to_bits()).collect()
}

/// Half the size, as `raw` makes the smaller copies: the same pixels, so a level written again from
/// the one above is what it would have been.
fn halved(rgba: &[u16], (w, h): (usize, usize), (nw, nh): (usize, usize)) -> Vec<u16> {
    let src = to_f32(rgba);
    let mut out = vec![[0f32; 3]; nw * nh];
    out.par_chunks_mut(nw).enumerate().for_each(|(y, row)| {
        let (y0, y1) = ((y * 2).min(h - 1), (y * 2 + 1).min(h - 1));
        for (x, p) in row.iter_mut().enumerate() {
            let (x0, x1) = ((x * 2).min(w - 1), (x * 2 + 1).min(w - 1));
            for c in 0..3 {
                p[c] = (src[y0 * w + x0][c] + src[y0 * w + x1][c] + src[y1 * w + x0][c] + src[y1 * w + x1][c]) * 0.25;
            }
        }
    });
    to_f16(&out)
}

/// The levels a changed area is followed into on its own; the ones after them are made whole.
const FOLLOWED: usize = 6;

/// The area of the full level that takes in `box_` (pixels; it can reach outside), such that each
/// smaller copy down to `FOLLOWED` can be made again from the area alone.
fn aligned(box_: [f32; 4], (w, h): (u32, u32)) -> Option<Area> {
    let step = 1u32 << FOLLOWED;
    let low = |v: f32| (v.max(0.0) as u32) / step * step;
    let high = |v: f32, most: u32| ((v.max(0.0).ceil() as u32).div_ceil(step) * step).min(most);
    let (x0, y0, x1, y1) = (low(box_[0]), low(box_[1]), high(box_[2], w), high(box_[3], h));
    (x1 > x0 && y1 > y0).then(|| [x0, y0, x1 - x0, y1 - y0])
}

/// Put `rgba` into the full level at `area` (from `aligned`), and what follows from it into every
/// smaller copy. Gives what was there before, `under` in the full level.
fn write_all(levels: &mut dyn Levels, area: Area, rgba: &[u16], under: Vec<u16>) -> Result<Placed, String> {
    let sizes = levels.sizes();
    let mut placed = Placed { parts: vec![(0, area, under)] };
    levels.write(0, area, rgba);
    let (mut part, mut at) = (rgba.to_vec(), area);
    for level in 1..sizes.len() {
        let (w, h) = sizes[level];
        if level > FOLLOWED {
            // Whole from here on (small by now).
            let (pw, ph) = sizes[level - 1];
            if level == FOLLOWED + 1 {
                part = levels.read(level - 1, [0, 0, pw, ph])?;
            }
            part = halved(&part, (pw as usize, ph as usize), (w as usize, h as usize));
            placed.write(levels, level, [0, 0, w, h], &part)?;
            continue;
        }
        let [x, y, pw, ph] = at;
        let next = [x / 2, y / 2, pw.div_ceil(2).min(w.saturating_sub(x / 2)), ph.div_ceil(2).min(h.saturating_sub(y / 2))];
        if next[2] == 0 || next[3] == 0 {
            // A last odd column or row is in no smaller copy.
            return Ok(placed);
        }
        part = halved(&part, (pw as usize, ph as usize), (next[2] as usize, next[3] as usize));
        placed.write(levels, level, next, &part)?;
        at = next;
    }
    Ok(placed)
}

/// A picture that fills a place.
#[derive(Clone, PartialEq, Debug)]
pub struct Fill {
    /// Where it goes, in texture coordinates (x0, y0, x1, y1).
    pub place: [f32; 4],
    /// How wide its edge blends into the photo, in picture heights.
    pub soft: f32,
    pub width: u32,
    pub height: u32,
    /// Camera colour as half floats, red, green, blue.
    pub rgb: Vec<u16>,
}

const HEADER: &str = "Develop fill 1";

impl Fill {
    /// As a file: a line of text about it, then the picture without loss.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let mut out = format!("{HEADER}\t{},{},{},{}\t{}\n", self.place[0], self.place[1], self.place[2], self.place[3], self.soft).into_bytes();
        let picture = image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(self.width, self.height, self.rgb.clone()).ok_or("the fill's size is wrong")?;
        let mut png = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        out.extend(png.into_inner());
        Ok(out)
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let end = bytes.iter().take(300).position(|&b| b == b'\n')?;
        let mut parts = std::str::from_utf8(&bytes[..end]).ok()?.split('\t');
        if parts.next()? != HEADER {
            return None;
        }
        let place: Vec<f32> = parts.next()?.split(',').map(|v| v.parse::<f32>().ok().filter(|v| v.is_finite())).collect::<Option<_>>()?;
        let soft = parts.next()?.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0)?;
        // (It may come from another device: one that would take up all the memory is refused.)
        let mut reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes[end + 1..]), image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        (limits.max_image_width, limits.max_image_height) = (Some(MOST_PIXELS), Some(MOST_PIXELS));
        reader.limits(limits);
        let picture = reader.decode().ok()?;
        let image::DynamicImage::ImageRgb16(p) = picture else { return None };
        let (width, height) = p.dimensions();
        let place: [f32; 4] = place.try_into().ok()?;
        (place[2] > place[0] && place[3] > place[1]).then(|| Self { place, soft, width, height, rgb: p.into_raw() })
    }

    /// Its name: the same picture always has the same one.
    pub fn name(bytes: &[u8]) -> String {
        // FNV-1a, twice with different starts: 128 bits.
        let hash = |start: u64| bytes.iter().fold(start, |h, &b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
        format!("{:016x}{:016x}", hash(0xcbf2_9ce4_8422_2325), hash(0x9e37_79b9_7f4a_7c15))
    }

    pub fn open(folder: &Path, name: &str) -> Option<Self> {
        is_name(name).then(|| std::fs::read(file(folder, name)).ok()).flatten().and_then(|b| Self::from_bytes(&b))
    }

    /// Its colour at `x`, `y` in its own pixels, smoothly between them (Catmull-Rom).
    fn at(&self, x: f32, y: f32) -> [f32; 3] {
        let (w, h) = (self.width as isize, self.height as isize);
        let (x, y) = (x - 0.5, y - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let weights = |t: f32| [((-0.5 * t + 1.0) * t - 0.5) * t, (1.5 * t - 2.5) * t * t + 1.0, ((-1.5 * t + 2.0) * t + 0.5) * t, (0.5 * t - 0.5) * t * t];
        let (wx, wy) = (weights(x - x0), weights(y - y0));
        let mut out = [0f32; 3];
        for (j, wy) in wy.iter().enumerate() {
            let row = (y0 as isize + j as isize - 1).clamp(0, h - 1) * w;
            for (i, wx) in wx.iter().enumerate() {
                let k = (row + (x0 as isize + i as isize - 1).clamp(0, w - 1)) as usize * 3;
                for c in 0..3 {
                    out[c] += wy * wx * half::f16::from_bits(self.rgb[k + c]).to_f32();
                }
            }
        }
        out.map(|v| v.max(0.0))
    }
}

/// The hidden folder at the top of a library that its fills are kept in. A photo and its edit file
/// are enough by themselves: a fill that isn't found is made again from what the edit says.
pub const FOLDER: &str = ".develop-fills";

/// The biggest file a fill can be, and the most pixels it is wide or high.
pub const MOST_BYTES: usize = 64 << 20;
const MOST_PIXELS: u32 = 8192;

pub fn file(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.fill"))
}

/// The file of the fill `name` in the library `photo` is in: in the hidden folder of the folder it
/// is in, or of one above that. `top`: look no higher than this.
pub fn in_library(photo: &Path, name: &str, top: Option<&Path>) -> Option<PathBuf> {
    if !is_name(name) {
        return None;
    }
    for folder in photo.ancestors().skip(1).take_while(|f| !f.as_os_str().is_empty()) {
        let there = file(&folder.join(FOLDER), name);
        if there.is_file() {
            return Some(there);
        }
        if top == Some(folder) {
            break;
        }
    }
    None
}

/// Keep a fill in `folder` as `name`. One that is there already stays, unless it can't be read. (One
/// made again keeps the name the edit has for it, so that opening a photo doesn't change its edit.)
pub fn keep(folder: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    if !is_name(name) {
        return Err("not a fill's name".into());
    }
    let to = file(folder, name);
    match std::fs::read(&to) {
        Ok(there) if there == bytes || Fill::from_bytes(&there).is_some() => return Ok(()),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("The filled picture could not be read in {}: {e}", folder.display())),
        _ => {}
    }
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let failed = |e: std::io::Error| format!("The filled picture could not be saved in {}: {e}", folder.display());
    std::fs::create_dir_all(folder).map_err(failed)?;
    // (Another computer may be writing the same one: a name of its own until it is whole.)
    let own = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let part = folder.join(format!("{name}.{own:x}-{}-{}.part", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::write(&part, bytes).and_then(|_| std::fs::rename(&part, &to)).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        failed(e)
    })
}

/// What was in the picture where a fill was put: of every level, since the smaller copies were made
/// from finer numbers than are stored and can't be made again to the last bit.
pub struct Placed {
    parts: Vec<(usize, Area, Vec<u16>)>,
}

impl Placed {
    fn write(&mut self, levels: &mut dyn Levels, level: usize, area: Area, rgba: &[u16]) -> Result<(), String> {
        self.parts.push((level, area, levels.read(level, area)?));
        levels.write(level, area, rgba);
        Ok(())
    }
}

fn aspect((w, h): (u32, u32)) -> f32 {
    w as f32 / h.max(1) as f32
}

/// Put `fill` into the picture where `strokes` marked it. None when that is outside the picture.
pub fn place(levels: &mut dyn Levels, strokes: &[Stroke], fill: &Fill) -> Result<Option<Placed>, String> {
    let size = *levels.sizes().first().ok_or("no picture")?;
    let (w, h) = (size.0 as f32, size.1 as f32);
    // At least a pixel and a half, on a small copy of the photo too.
    let soft = fill.soft.max(1.5 / h);
    let Some(b) = bounds(strokes, aspect(size)) else { return Ok(None) };
    let edge = [soft / aspect(size), soft];
    let Some(area) = aligned([(b[0] - edge[0]) * w, (b[1] - edge[1]) * h, (b[2] + edge[0]) * w, (b[3] + edge[1]) * h], size) else { return Ok(None) };
    let under = levels.read(0, area)?;
    let mut now = to_f32(&under);
    let [x0, y0, aw, _] = area;
    let p = fill.place;
    let (fx, fy) = (fill.width as f32 / (p[2] - p[0]), fill.height as f32 / (p[3] - p[1]));
    now.par_chunks_mut(aw as usize).enumerate().for_each(|(j, row)| {
        let v = (y0 as f32 + j as f32 + 0.5) / h;
        if v < b[1] - soft || v > b[3] + soft {
            return;
        }
        for (i, pixel) in row.iter_mut().enumerate() {
            let u = (x0 as f32 + i as f32 + 0.5) / w;
            if u < b[0] - edge[0] || u > b[2] + edge[0] {
                continue;
            }
            let share = cover(strokes, [u, v], aspect(size), 0.0, soft);
            if share > 0.0 {
                let f = fill.at((u - p[0]) * fx, (v - p[1]) * fy);
                for c in 0..3 {
                    pixel[c] += (f[c] - pixel[c]) * share;
                }
            }
        }
    });
    write_all(levels, area, &to_f16(&now), under).map(Some)
}

/// Put back what was there before `place` (the last one placed first).
pub fn take_out(levels: &mut dyn Levels, placed: &Placed) {
    for (level, area, under) in &placed.parts {
        levels.write(*level, *area, under);
    }
}

/// Between the photo's own light and a finished-looking picture, which is what both ways of filling
/// work on: the white balance and brightness of the photo there, and a display's curve.
#[derive(Clone, Copy)]
struct Shown {
    gains: [f32; 3],
    to_srgb: Mat3,
    from_srgb: Mat3,
    scale: f32,
}

const CURVE: f32 = 2.2;

impl Shown {
    fn new(xyz_to_cam: Mat3, as_shot_wb: [f32; 3]) -> Self {
        const SAME: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let to_srgb = CameraColor::new(xyz_to_cam, as_shot_wb).cam_to_srgb;
        let (to_srgb, from_srgb) = invert(&to_srgb).map_or((SAME, SAME), |back| (to_srgb, back));
        let good = as_shot_wb.iter().all(|v| v.is_finite() && *v > 0.0);
        let gains = if good { as_shot_wb.map(|v| v / as_shot_wb[1]) } else { [1.0; 3] };
        Self { gains, to_srgb, from_srgb, scale: 1.0 }
    }

    /// Set the brightness so that nearly all of `around` fits.
    fn exposed(mut self, around: impl Iterator<Item = [f32; 3]>) -> Self {
        let top = self.top();
        let mut bright: Vec<f32> = around.map(|c| self.light(c, top).into_iter().fold(0.0, f32::max)).filter(|v| v.is_finite()).collect();
        if bright.is_empty() {
            return self;
        }
        let k = (bright.len() - 1) * 995 / 1000;
        let high = *bright.select_nth_unstable_by(k, f32::total_cmp).1;
        self.scale = 1.0 / high.max(0.002);
        self
    }

    /// Where the first colour reaches the top of what the camera records, once white-balanced:
    /// above it the colour of a blown-out place is wrong.
    fn top(&self) -> f32 {
        self.gains.into_iter().fold(f32::MAX, f32::min)
    }

    fn light(&self, cam: [f32; 3], top: f32) -> [f32; 3] {
        let c: [f32; 3] = std::array::from_fn(|i| (cam[i] * self.gains[i]).min(top));
        std::array::from_fn(|r| (0..3).map(|k| self.to_srgb[r][k] * c[k]).sum::<f32>())
    }

    /// 0..1 per colour.
    fn show(&self, cam: [f32; 3]) -> [f32; 3] {
        self.light(cam, self.top()).map(|v| (v * self.scale).clamp(0.0, 1.0).powf(1.0 / CURVE))
    }

    fn unshow(&self, shown: [f32; 3]) -> [f32; 3] {
        let l = shown.map(|v| v.clamp(0.0, 1.0).powf(CURVE) / self.scale);
        let cam: [f32; 3] = std::array::from_fn(|r| ((0..3).map(|k| self.from_srgb[r][k] * l[k]).sum::<f32>() / self.gains[r]).max(0.0));
        // White where the camera's top was white: blown out like the places around it.
        let top = (self.top() * self.scale).min(1.0).powf(1.0 / CURVE);
        let low = shown.into_iter().fold(1.0, f32::min);
        let blown = if self.scale * self.top() <= 1.02 { ((low / top - 0.97) / 0.025).clamp(0.0, 1.0) } else { 0.0 };
        cam.map(|v| v + (1.0 - v).max(0.0) * blown)
    }
}

/// What one way of filling needs of the photo, read before the work so that it can be done away
/// from the window.
pub struct Job {
    pub way: Way,
    strokes: Vec<Stroke>,
    /// How many quarter turns to the right the photo is shown turned: the network knows upright ones.
    turns: u8,
    /// The picture's full size here.
    size: (u32, u32),
    /// The part read: how many of the full level's pixels one of its pixels spans, and where it starts.
    step: f32,
    area: Area,
    rgb: Vec<[f32; 3]>,
    /// The square the network looks at, in the full level's pixels: x, y, side.
    square: [f32; 3],
    shown: Shown,
}

/// The least the network sees of the photo around a place, as a share of its longer side.
const LEAST_SEEN: f32 = 0.11;
/// The most pixels across the marked place the search for pieces works with.
const PIECES_MOST: f32 = 240.0;

impl Job {
    /// Read what filling `strokes` takes. The picture must be as it is without this removal.
    pub fn read(levels: &dyn Levels, way: Way, strokes: &[Stroke], turns: u8, xyz_to_cam: Mat3, as_shot_wb: [f32; 3]) -> Result<Self, String> {
        let sizes = levels.sizes();
        let size = *sizes.first().ok_or("no picture")?;
        let (w, h) = (size.0 as f32, size.1 as f32);
        let nothing = "Nothing is marked on the photo.";
        let b = bounds(strokes, aspect(size)).ok_or(nothing)?;
        let b = [b[0].max(0.0) * w, b[1].max(0.0) * h, b[2].min(1.0) * w, b[3].min(1.0) * h];
        if b[2] - b[0] < 1.0 || b[3] - b[1] < 1.0 {
            return Err(nothing.to_owned());
        }
        let long = (b[2] - b[0]).max(b[3] - b[1]);
        let (cx, cy) = ((b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5);
        // The network sees a square, twice as wide as the place at least, inside the picture where
        // that is big enough.
        let side = (long * 2.0).max(w.max(h) * LEAST_SEEN).max(SIDE as f32).min(w.max(h));
        let start = |c: f32, most: f32| if side >= most { (most - side) * 0.5 } else { (c - side * 0.5).clamp(0.0, most - side) };
        let square = [start(cx, w).floor(), start(cy, h).floor(), side];
        let (part, level) = match way {
            Way::Network => {
                let level = (0..sizes.len()).rev().find(|&l| side / (1u32 << l) as f32 >= SIDE as f32).unwrap_or(0);
                ([square[0], square[1], square[0] + side, square[1] + side], level)
            }
            Way::Pieces => {
                let margin = (long * 0.9).max(160.0).min(w.max(h) * 0.25);
                // Its detail comes from the full level, unless the place is so big that a smaller copy does.
                let level = (0..sizes.len()).find(|&l| (long + 2.0 * margin) / (1u32 << l) as f32 <= 4096.0).unwrap_or(0);
                ([b[0] - margin, b[1] - margin, b[2] + margin, b[3] + margin], level)
            }
        };
        let (lw, lh) = sizes[level];
        let step = (1u32 << level) as f32;
        let (x0, y0) = ((part[0].max(0.0) / step) as u32, (part[1].max(0.0) / step) as u32);
        let (x1, y1) = (((part[2] / step).ceil().max(1.0) as u32).min(lw), ((part[3] / step).ceil().max(1.0) as u32).min(lh));
        if x1 <= x0 || y1 <= y0 {
            return Err(nothing.to_owned());
        }
        let area = [x0, y0, x1 - x0, y1 - y0];
        let rgb = to_f32(&levels.read(level, area)?);
        let shown = Shown::new(xyz_to_cam, as_shot_wb);
        let thin = (rgb.len() / 200_000).max(1);
        let around = rgb.iter().enumerate().step_by(thin).filter(|(i, _)| {
            let at = [(x0 as f32 + (i % area[2] as usize) as f32) * step / w, (y0 as f32 + (i / area[2] as usize) as f32) * step / h];
            cover(strokes, at, aspect(size), 0.0, 0.0) < 0.5
        });
        let shown = shown.exposed(around.map(|(_, c)| *c));
        Ok(Self { way, strokes: strokes.to_vec(), turns: turns % 4, size, step, area, rgb, square, shown })
    }

    /// Make the fill. Takes a while: not for the window's thread.
    pub fn run(&self) -> Result<Fill, String> {
        match self.way {
            Way::Network => self.network(),
            Way::Pieces => self.pieces(),
        }
    }

    /// How much of the picture's place (in the full level's pixels) is marked: `grow` and `soft` in the
    /// same pixels.
    fn marked(&self, x: f32, y: f32, grow: f32, soft: f32) -> f32 {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        cover(&self.strokes, [x / w, y / h], w / h, grow / h, soft / h)
    }

    /// The part read, at `nw` x `nh` pixels covering `rect` (x, y, width, height in its own pixels):
    /// each the average of what it covers. Outside the part, its edge goes on.
    fn sampled(&self, rect: [f32; 4], nw: usize, nh: usize) -> Vec<[f32; 3]> {
        let (w, h) = (self.area[2] as isize, self.area[3] as isize);
        let (sx, sy) = (rect[2] / nw as f32, rect[3] / nh as f32);
        // Which pixels an output pixel covers, and how much of each.
        let spans = |start: f32, step: f32, n: usize| -> Vec<Vec<(isize, f32)>> {
            (0..n)
                .map(|i| {
                    let (a, b) = (start + i as f32 * step, start + (i + 1) as f32 * step);
                    let (a, b) = if step < 1.0 { ((a + b - 1.0) * 0.5, (a + b + 1.0) * 0.5) } else { (a, b) };
                    (a.floor() as isize..b.ceil() as isize).map(|k| (k, (b.min(k as f32 + 1.0) - a.max(k as f32)).max(0.0) / (b - a))).collect()
                })
                .collect()
        };
        let (cols, rows) = (spans(rect[0], sx, nw), spans(rect[1], sy, nh));
        rows.par_iter()
            .flat_map_iter(|row| {
                cols.iter().map(move |col| {
                    let mut out = [0f32; 3];
                    for &(y, wy) in row {
                        for &(x, wx) in col {
                            let p = self.rgb[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
                            for c in 0..3 {
                                out[c] += p[c] * wx * wy;
                            }
                        }
                    }
                    out
                })
            })
            .collect()
    }

    fn network(&self) -> Result<Fill, String> {
        let [qx, qy, side] = self.square;
        let scale = side / SIDE as f32;
        let part = self.sampled([qx / self.step - self.area[0] as f32, qy / self.step - self.area[1] as f32, side / self.step, side / self.step], SIDE, SIDE);
        let picture: Vec<[f32; 3]> = part.par_iter().map(|&c| self.shown.show(c)).collect();
        // A little more than what is marked, so nothing of the thing's edge shows through.
        let soft = 3.0 * scale;
        let hole: Vec<f32> = (0..SIDE * SIDE)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (qx + ((i % SIDE) as f32 + 0.5) * scale, qy + ((i / SIDE) as f32 + 0.5) * scale);
                if self.marked(x, y, 2.5 * scale, 0.0) > 0.5 { 1.0 } else { 0.0 }
            })
            .collect();
        // Upright, as the photo is shown: where each pixel of the turned square comes from.
        let turned: Vec<usize> = (0..SIDE * SIDE)
            .map(|i| {
                let (x, y, last) = (i % SIDE, i / SIDE, SIDE - 1);
                let (x, y) = match self.turns {
                    1 => (y, last - x),
                    2 => (last - x, last - y),
                    3 => (last - y, x),
                    _ => (x, y),
                };
                y * SIDE + x
            })
            .collect();
        let upright = network::run(&turned.iter().map(|&i| picture[i]).collect::<Vec<_>>(), &turned.iter().map(|&i| hole[i]).collect::<Vec<_>>())?;
        let mut filled = vec![[0f32; 3]; SIDE * SIDE];
        for (&i, c) in turned.iter().zip(upright) {
            filled[i] = c;
        }
        // Only the place itself is kept.
        let on = |i: usize| hole[i] > 0.0;
        let xs: Vec<usize> = (0..SIDE).filter(|x| (0..SIDE).any(|y| on(y * SIDE + x))).collect();
        let ys: Vec<usize> = (0..SIDE).filter(|y| (0..SIDE).any(|x| on(y * SIDE + x))).collect();
        let (Some(&x0), Some(&x1), Some(&y0), Some(&y1)) = (xs.first(), xs.last(), ys.first(), ys.last()) else { return Err("Nothing is marked on the photo.".into()) };
        let (x0, y0, x1, y1) = (x0.saturating_sub(2), y0.saturating_sub(2), (x1 + 3).min(SIDE), (y1 + 3).min(SIDE));
        let rgb = (y0..y1).flat_map(|y| (x0..x1).map(move |x| y * SIDE + x)).flat_map(|i| if on(i) { self.shown.unshow(filled[i]) } else { part[i] }).map(|v| half::f16::from_f32(v).to_bits()).collect();
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let place = [(qx + x0 as f32 * scale) / w, (qy + y0 as f32 * scale) / h, (qx + x1 as f32 * scale) / w, (qy + y1 as f32 * scale) / h];
        Ok(Fill { place, soft: soft / h, width: (x1 - x0) as u32, height: (y1 - y0) as u32, rgb })
    }

    fn pieces(&self) -> Result<Fill, String> {
        let (aw, ah) = (self.area[2] as usize, self.area[3] as usize);
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let b = bounds(&self.strokes, w / h).ok_or("Nothing is marked on the photo.")?;
        let long = ((b[2] - b[0]) * w).max((b[3] - b[1]) * h) / self.step;
        // The search works on a smaller copy when the place is big; what it finds is then taken
        // from the full detail.
        let k = (long / PIECES_MOST).max(1.0);
        let (sw, sh) = (((aw as f32 / k) as usize).max(16), ((ah as f32 / k) as usize).max(16));
        let small = self.sampled([0.0, 0.0, sw as f32 * k, sh as f32 * k], sw, sh);
        let grow = 1.5 * k * self.step;
        let hole: Vec<bool> = (0..sw * sh)
            .map(|i| {
                let at = |p: usize, start: u32| (((p as f32 + 0.5) * k) + start as f32) * self.step;
                self.marked(at(i % sw, self.area[0]), at(i / sw, self.area[1]), grow, 0.0) > 0.5
            })
            .collect();
        let picture: Vec<[f32; 3]> = small.iter().map(|&c| self.shown.show(c).map(|v| v * 255.0)).collect();
        let (from, filled) = pieces::fill(&picture, &hole, sw, sh).ok_or("There is not enough of the photo around the place to copy from. Try the other way.")?;
        // The place, in the pixels read.
        let xs: Vec<usize> = (0..sw * sh).filter(|&i| hole[i]).map(|i| i % sw).collect();
        let ys: Vec<usize> = (0..sw * sh).filter(|&i| hole[i]).map(|i| i / sw).collect();
        let edge = |v: Option<&usize>, more: usize, most: usize| ((v.map_or(0, |v| v + more) as f32 * k) as usize).min(most);
        let (x0, x1) = (edge(xs.iter().min(), 0, aw), edge(xs.iter().max(), 2, aw));
        let (y0, y1) = (edge(ys.iter().min(), 0, ah), edge(ys.iter().max(), 2, ah));
        let linear = |v: [f32; 3]| self.shown.unshow(v.map(|v| v / 255.0));
        // How much lighter or darker each piece was made to suit its place.
        let gain: Vec<[f32; 3]> = (0..sw * sh)
            .into_par_iter()
            .map(|i| {
                if !hole[i] {
                    return [1.0; 3];
                }
                let (a, b) = (linear(filled[i]), linear(picture[from[i] as usize]));
                std::array::from_fn(|c| ((a[c] + 0.0005) / (b[c] + 0.0005)).clamp(0.75, 1.33))
            })
            .collect();
        let rgb = (y0..y1)
            .into_par_iter()
            .flat_map_iter(|y| (x0..x1).map(move |x| (x, y)))
            .flat_map_iter(|(x, y)| {
                let i = ((y as f32 / k) as usize).min(sh - 1) * sw + ((x as f32 / k) as usize).min(sw - 1);
                let (mut p, mut g) = (self.rgb[y * aw + x], [1.0; 3]);
                if hole[i] {
                    let shift = |now: usize, then: usize| ((then as f32 - now as f32) * k).round() as isize;
                    let f = from[i] as usize;
                    let sx = (x as isize + shift(i % sw, f % sw)).clamp(0, aw as isize - 1) as usize;
                    let sy = (y as isize + shift(i / sw, f / sw)).clamp(0, ah as isize - 1) as usize;
                    (p, g) = (self.rgb[sy * aw + sx], gain[i]);
                }
                [p[0] * g[0], p[1] * g[1], p[2] * g[2]]
            })
            .map(|v| half::f16::from_f32(v).to_bits())
            .collect();
        let u = |x: usize| (self.area[0] as usize + x) as f32 * self.step / w;
        let v = |y: usize| (self.area[1] as usize + y) as f32 * self.step / h;
        Ok(Fill { place: [u(x0), v(y0), u(x1), v(y1)], soft: 2.0 * k * self.step / h, width: (x1 - x0) as u32, height: (y1 - y0) as u32, rgb })
    }
}

#[cfg(not(feature = "ai"))]
mod network {
    pub fn run(_: &[[f32; 3]], _: &[f32]) -> Result<Vec<[f32; 3]>, String> {
        Err("The network that fills places is not part of this build.".to_owned())
    }
}

#[cfg(feature = "ai")]
mod network {
    use std::sync::{Mutex, OnceLock};

    use ort::session::Session;
    use ort::value::Tensor;

    use super::{MODEL, SIDE};

    static SESSION: OnceLock<Result<Mutex<Session>, String>> = OnceLock::new();

    fn session() -> Result<&'static Mutex<Session>, String> {
        SESSION
            .get_or_init(|| {
                let path = crate::files::find_model(MODEL).ok_or_else(|| format!("The network that fills places ({MODEL}) was not found."))?;
                // On the processor: one picture takes a fraction of a second there, less than getting
                // a graphics card ready for it.
                let session = Session::builder(crate::denoise::environment()?).and_then(|mut b| b.commit_from_file(&path)).map_err(|e| format!("ONNX Runtime: {e}"))?;
                Ok(Mutex::new(session))
            })
            .as_ref()
            .map_err(|e| e.clone())
    }

    /// `picture`: 0..1 per colour, `SIDE` square; `hole`: 1 where to fill.
    pub fn run(picture: &[[f32; 3]], hole: &[f32]) -> Result<Vec<[f32; 3]>, String> {
        let mut session = session()?.lock().map_err(|_| "Filling is unavailable.".to_owned())?;
        let text = |e: ort::Error| format!("Filling failed: {e}");
        let planes: Vec<f32> = (0..3).flat_map(|c| picture.iter().map(move |p| p[c] * 2.0 - 1.0)).collect();
        let picture = Tensor::from_array(([1usize, 3, SIDE, SIDE], planes.into_boxed_slice())).map_err(text)?;
        let hole = Tensor::from_array(([1usize, 1, SIDE, SIDE], hole.to_vec().into_boxed_slice())).map_err(text)?;
        let outputs = session.run(ort::inputs!["picture" => picture, "hole" => hole]).map_err(text)?;
        let out = outputs[0].try_extract_tensor::<f32>().map_err(text)?.1;
        let n = SIDE * SIDE;
        if out.len() != 3 * n || out.iter().any(|v| !v.is_finite()) {
            return Err("Filling failed: the network gave nothing usable.".to_owned());
        }
        Ok((0..n).map(|i| [0, 1, 2].map(|c| (out[c * n + i] * 0.5 + 0.5).clamp(0.0, 1.0))).collect())
    }
}

/// Filling a place from small pieces of the picture around it, copied one after another: first where
/// lines run into it, so that they go on. A small copy of the picture is filled first and guides
/// the next larger one, so that big shapes come out right and not only the grain.
mod pieces {
    use rayon::prelude::*;

    type Rgb = [f32; 3];

    /// Half a piece, from the smallest copy to the full size.
    const HALF: [i32; 4] = [3, 4, 4, 4];
    /// How much a piece's colours may be shifted to suit their place (0 to 255).
    const LEVEL: f32 = 6.0;

    /// Where each pixel of the hole was taken from, and the picture filled.
    pub fn fill(picture: &[Rgb], hole: &[bool], w: usize, h: usize) -> Option<(Vec<u32>, Vec<Rgb>)> {
        let mut guide: Option<(Vec<Rgb>, usize, usize, usize)> = None;
        let mut out = None;
        for (level, half) in HALF.iter().enumerate().map(|(i, h)| (HALF.len() - 1 - i, *h)) {
            let k = 1usize << level;
            let (nw, nh) = (w / k, h / k);
            if level > 0 && nw.min(nh) < 40 {
                continue;
            }
            let (small, marked) = if k == 1 { (picture.to_vec(), hole.to_vec()) } else { shrunk(picture, hole, w, (nw, nh), k) };
            let guided = guide.as_ref().map(|(g, gw, gh, gk)| grown(g, (*gw, *gh), (nw, nh), k as f32 / *gk as f32));
            match one(small, &marked, (nw, nh), half, guided.as_deref()) {
                Some((from, filled)) => {
                    guide = Some((filled.clone(), nw, nh, k));
                    out = Some((from, filled));
                }
                // No whole piece to copy from on this small copy: the next one has more.
                None if level > 0 => {}
                None => return None,
            }
        }
        out
    }

    fn shrunk(p: &[Rgb], hole: &[bool], w: usize, (nw, nh): (usize, usize), k: usize) -> (Vec<Rgb>, Vec<bool>) {
        let block = |x: usize, y: usize| (0..k * k).map(move |i| (y * k + i / k) * w + x * k + i % k);
        let at = |i: usize| (i % nw, i / nw);
        let mean = |i: usize| {
            let (x, y) = at(i);
            let mut sum = [0f32; 3];
            block(x, y).for_each(|j| (0..3).for_each(|c| sum[c] += p[j][c]));
            sum.map(|v| v / (k * k) as f32)
        };
        ((0..nw * nh).map(mean).collect(), (0..nw * nh).map(|i| { let (x, y) = at(i); block(x, y).any(|j| hole[j]) }).collect())
    }

    fn grown(p: &[Rgb], (w, h): (usize, usize), (nw, nh): (usize, usize), step: f32) -> Vec<Rgb> {
        // `step`: how many of its pixels one of the larger copy's spans (sizes are rounded down, so
        // not told from them).
        let at = |i: usize, m: usize| {
            let v = ((i as f32 + 0.5) * step - 0.5).clamp(0.0, (m - 1) as f32);
            (v as usize, (v as usize + 1).min(m - 1), v.fract())
        };
        (0..nw * nh)
            .map(|i| {
                let ((x0, x1, fx), (y0, y1, fy)) = (at(i % nw, w), at(i / nw, h));
                std::array::from_fn(|c| (p[y0 * w + x0][c] * (1.0 - fx) + p[y0 * w + x1][c] * fx) * (1.0 - fy) + (p[y1 * w + x0][c] * (1.0 - fx) + p[y1 * w + x1][c] * fx) * fy)
            })
            .collect()
    }

    fn one(mut im: Vec<Rgb>, marked: &[bool], (w, h): (usize, usize), r: i32, guide: Option<&[Rgb]>) -> Option<(Vec<u32>, Vec<Rgb>)> {
        let (iw, ih) = (w as i32, h as i32);
        let at = |x: i32, y: i32| (y * iw + x) as usize;
        let within = |x: i32, y: i32| x >= 0 && y >= 0 && x < iw && y < ih;
        let mut from: Vec<u32> = (0..(w * h) as u32).collect();
        let mut hole = marked.to_vec();
        // Pieces wholly outside the hole: counted with a running sum over the picture.
        let mut sum = vec![0u32; (w + 1) * (h + 1)];
        for y in 0..h {
            for x in 0..w {
                sum[(y + 1) * (w + 1) + x + 1] = sum[y * (w + 1) + x + 1] + sum[(y + 1) * (w + 1) + x] - sum[y * (w + 1) + x] + marked[y * w + x] as u32;
            }
        }
        let clear = |x: i32, y: i32| {
            let s = |x: i32, y: i32| sum[y as usize * (w + 1) + x as usize];
            s(x + r + 1, y + r + 1) + s(x - r, y - r) == s(x - r, y + r + 1) + s(x + r + 1, y - r)
        };
        let sources: Vec<(i32, i32)> = (r..ih - r).flat_map(|y| (r..iw - r).map(move |x| (x, y))).filter(|&(x, y)| clear(x, y)).collect();
        if sources.is_empty() {
            return None;
        }
        let light = |c: Rgb| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
        let mut sure: Vec<f32> = hole.iter().map(|&q| if q { 0.0 } else { 1.0 }).collect();
        // How pressing a place at the hole's edge is: how much is known around it, and whether a
        // line runs into it there.
        let pressing = |im: &[Rgb], hole: &[bool], sure: &[f32], x: i32, y: i32| -> Option<(f32, f32)> {
            if !hole[at(x, y)] || ![(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|d| within(x + d.0, y + d.1) && !hole[at(x + d.0, y + d.1)]) {
                return None;
            }
            let known = |x: i32, y: i32| within(x, y) && !hole[at(x, y)];
            let (mut c, mut n, mut g) = (0.0, [0f32; 2], [0f32; 3]);
            for j in -r..=r {
                for i in -r..=r {
                    let (u, v) = (x + i, y + j);
                    if !known(u, v) {
                        continue;
                    }
                    c += sure[at(u, v)];
                    n = [n[0] - i as f32, n[1] - j as f32];
                    if known(u + 1, v) && known(u - 1, v) && known(u, v + 1) && known(u, v - 1) {
                        let dx = (light(im[at(u + 1, v)]) - light(im[at(u - 1, v)])) * 0.5;
                        let dy = (light(im[at(u, v + 1)]) - light(im[at(u, v - 1)])) * 0.5;
                        if dx * dx + dy * dy > g[2] {
                            g = [dx, dy, dx * dx + dy * dy];
                        }
                    }
                }
            }
            c /= ((2 * r + 1) * (2 * r + 1)) as f32;
            let length = n[0].hypot(n[1]).max(1e-6);
            Some((c * ((g[0] * n[1] - g[1] * n[0]).abs() / length / 255.0 + 0.002), c))
        };
        let mut todo: Vec<Option<(f32, f32)>> = vec![None; w * h];
        for (i, slot) in todo.iter_mut().enumerate().filter(|(i, _)| marked[*i]) {
            *slot = pressing(&im, &hole, &sure, i as i32 % iw, i as i32 / iw);
        }
        let places: Vec<usize> = (0..w * h).filter(|&i| marked[i]).collect();
        loop {
            // (The first of equals, so the result is always the same.)
            let mut best: Option<(usize, f32, f32)> = None;
            for &i in &places {
                if let Some((p, c)) = todo[i] {
                    if best.is_none_or(|b| p > b.1) {
                        best = Some((i, p, c));
                    }
                }
            }
            let Some((i, _, c)) = best else { break };
            let (px, py) = (i as i32 % iw, i as i32 / iw);
            // What the piece has to match: what is known there, and half as much what the smaller copy says.
            let mut wanted: Vec<(i32, i32, Rgb, f32)> = Vec::new();
            for j in -r..=r {
                for i in -r..=r {
                    let (u, v) = (px + i, py + j);
                    if within(u, v) {
                        match (hole[at(u, v)], guide) {
                            (false, _) => wanted.push((i, j, im[at(u, v)], 1.0)),
                            (true, Some(g)) => wanted.push((i, j, g[at(u, v)], 0.5)),
                            _ => {}
                        }
                    }
                }
            }
            // In a scattered order: a wrong piece is told sooner.
            let n = wanted.len();
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by_key(|i| (i * 7919) % n.max(1));
            let wanted: Vec<_> = order.into_iter().map(|i| wanted[i]).collect();
            let offsets: Vec<i32> = wanted.iter().map(|q| q.1 * iw + q.0).collect();
            let near = 0.02 * n as f32;
            let looked = |part: &[(i32, i32)]| {
                let mut best = (f32::MAX, (i32::MAX, i32::MAX));
                for &(x, y) in part {
                    let mut e = ((x - px) as f32).hypot((y - py) as f32) * near;
                    let base = y * iw + x;
                    for (part, offsets) in wanted.chunks(8).zip(offsets.chunks(8)) {
                        for (q, o) in part.iter().zip(offsets) {
                            let s = im[(base + o) as usize];
                            let d = [s[0] - q.2[0], s[1] - q.2[1], s[2] - q.2[2]];
                            e += q.3 * (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]);
                        }
                        if e >= best.0 {
                            break;
                        }
                    }
                    if e < best.0 {
                        best = (e, (x, y));
                    }
                }
                best
            };
            let better = |a: (f32, (i32, i32)), b: (f32, (i32, i32))| if (b.0, b.1 .1, b.1 .0) < (a.0, a.1 .1, a.1 .0) { b } else { a };
            let (_, (sx, sy)) = sources.par_chunks((sources.len() / 64).max(512)).map(looked).reduce(|| (f32::MAX, (i32::MAX, i32::MAX)), better);
            if sx == i32::MAX {
                return None;
            }
            let total: f32 = wanted.iter().map(|q| q.3).sum();
            let mut shift = [0f32; 3];
            for q in &wanted {
                let s = im[at(sx + q.0, sy + q.1)];
                (0..3).for_each(|c| shift[c] += (q.2[c] - s[c]) * q.3 / total);
            }
            for j in -r..=r {
                for i in -r..=r {
                    let (u, v) = (px + i, py + j);
                    if within(u, v) && hole[at(u, v)] {
                        let s = im[at(sx + i, sy + j)];
                        im[at(u, v)] = std::array::from_fn(|c| (s[c] + shift[c].clamp(-LEVEL, LEVEL)).clamp(0.0, 255.0));
                        from[at(u, v)] = at(sx + i, sy + j) as u32;
                        hole[at(u, v)] = false;
                        sure[at(u, v)] = c;
                    }
                }
            }
            // Only the places the piece can be seen from have changed.
            let reach = 2 * r + 2;
            for v in (py - reach).max(0)..=(py + reach).min(ih - 1) {
                for u in (px - reach).max(0)..=(px + reach).min(iw - 1) {
                    if marked[at(u, v)] {
                        todo[at(u, v)] = pressing(&im, &hole, &sure, u, v);
                    }
                }
            }
        }
        Some((from, im))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of `w` x `h` with every smaller copy, coloured by `f`.
    fn levels(w: u32, h: u32, f: impl Fn(u32, u32) -> [f32; 3]) -> Vec<MipLevel> {
        let base: Vec<[f32; 3]> = (0..w * h).map(|i| f(i % w, i / w)).collect();
        let mut out = vec![MipLevel { width: w, height: h, rgba: to_f16(&base) }];
        while let Some(l) = out.last().filter(|l| l.width.max(l.height) > 64) {
            let next = ((l.width / 2).max(1), (l.height / 2).max(1));
            let rgba = halved(&l.rgba, (l.width as usize, l.height as usize), (next.0 as usize, next.1 as usize));
            out.push(MipLevel { width: next.0, height: next.1, rgba });
        }
        out
    }

    fn noisy(x: u32, y: u32) -> [f32; 3] {
        let n = (x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)) % 101;
        [0.1 + n as f32 / 400.0, 0.2 + (x % 17) as f32 / 100.0, 0.3 + (y % 13) as f32 / 100.0]
    }

    fn painted(points: &[[f32; 2]], radius: f32) -> Vec<Stroke> {
        vec![Stroke { points: points.to_vec(), radius, erase: false }]
    }

    fn same(a: &[MipLevel], b: &[MipLevel]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.width, a.height) == (b.width, b.height) && a.rgba == b.rgba)
    }

    #[test]
    fn a_fill_reaches_every_smaller_copy_and_comes_out_without_a_trace() {
        // Odd sizes, and places at the edges: where halving is not even.
        for (w, h) in [(1501u32, 1003u32), (1024, 768), (9001, 70)] {
            let before = levels(w, h, noisy);
            for at in [[0.5, 0.5], [0.002, 0.99], [0.999, 0.001]] {
                let mut now = levels(w, h, noisy);
                let strokes = painted(&[at, [at[0], 0.5]], 0.06);
                let fill = Fill { place: [0.0, 0.0, 1.0, 1.0], soft: 0.004, width: 2, height: 2, rgb: [0.9f32, 0.1, 0.5].map(|v| half::f16::from_f32(v).to_bits()).repeat(4) };
                let placed = place(&mut now, &strokes, &fill).unwrap().unwrap();
                // Every level is what halving the full one again gives.
                let full = now[0].rgba.clone();
                let again = levels(w, h, |x, y| std::array::from_fn(|c| half::f16::from_bits(full[((y * w + x) * 4) as usize + c]).to_f32()));
                assert!(same(&now, &again), "{w} x {h} at {at:?}");
                assert!(!same(&now, &before));
                take_out(&mut now, &placed);
                assert!(same(&now, &before), "{w} x {h} at {at:?}: taken out");
            }
        }
    }

    #[test]
    fn a_fill_is_kept_without_loss_under_the_name_of_its_content() {
        let fill = Fill { place: [0.1, 0.2, 0.3, 0.45], soft: 0.0031, width: 3, height: 2, rgb: (0..18).map(|v| v * 3001).collect() };
        let bytes = fill.to_bytes().unwrap();
        assert_eq!(Fill::from_bytes(&bytes), Some(fill.clone()));
        assert!(is_name(&Fill::name(&bytes)));
        assert_ne!(Fill::name(&bytes), Fill::name(&bytes[1..]));
        assert_eq!(Fill::from_bytes(&bytes[..bytes.len() - 9]), None);
        assert_eq!(Fill::from_bytes(b"something else"), None);
    }

    #[test]
    fn a_fill_is_found_from_its_photo_up_and_kept_once() {
        let top = std::env::temp_dir().join(format!("develop-fills-{}", std::process::id()));
        let photo = top.join("Photos").join("2025").join("07").join("a.ARW");
        std::fs::create_dir_all(photo.parent().unwrap()).unwrap();
        let fill = |v: u16| Fill { place: [0.1, 0.2, 0.3, 0.45], soft: 0.0, width: 2, height: 2, rgb: vec![v; 12] }.to_bytes().unwrap();
        let folder = top.join("Photos").join(FOLDER);
        assert_eq!(in_library(&photo, "ab", None), None);
        keep(&folder, "ab", &fill(1)).unwrap();
        assert_eq!(in_library(&photo, "ab", None), Some(file(&folder, "ab")));
        assert_eq!(in_library(&photo, "ab", Some(&top.join("Photos"))), Some(file(&folder, "ab")));
        assert_eq!(in_library(&photo, "ab", Some(&top.join("Photos").join("2025"))), None, "no higher than asked");
        assert!(in_library(&photo, "../ab", None).is_none() && keep(&folder, "../ab", &fill(1)).is_err());
        // One there stays; one that can't be read is replaced.
        keep(&folder, "ab", &fill(2)).unwrap();
        assert_eq!(std::fs::read(file(&folder, "ab")).unwrap(), fill(1));
        std::fs::write(file(&folder, "ab"), b"cut off").unwrap();
        keep(&folder, "ab", &fill(2)).unwrap();
        assert_eq!(std::fs::read(file(&folder, "ab")).unwrap(), fill(2));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "nothing half written stays");
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn light_comes_back_from_a_shown_picture() {
        let cam: Mat3 = [[0.7, -0.2, -0.06], [-0.4, 1.2, 0.2], [-0.07, 0.16, 0.6]];
        let greys = (1..200).map(|i| [0.3, 0.5, 0.4].map(|v| v * i as f32 / 200.0));
        let shown = Shown::new(cam, [2.1, 1.0, 1.6]).exposed(greys);
        for c in [[0.1f32, 0.2, 0.13], [0.02, 0.05, 0.03], [0.2, 0.35, 0.25]] {
            let back = shown.unshow(shown.show(c));
            assert!(c.iter().zip(back).all(|(a, b)| (a - b).abs() < 0.01 * a + 1e-4), "{c:?} {back:?}");
        }
        // Blown out around the place: white comes back blown out too, not tinted.
        let shown = Shown::new(cam, [2.1, 1.0, 1.6]).exposed(std::iter::repeat([1.0; 3]).take(50));
        assert!(shown.unshow(shown.show([1.0; 3])).iter().all(|v| *v > 0.98));
    }

    #[test]
    fn pieces_carry_a_pattern_on_through_the_place() {
        // Stripes with a dark blot on them.
        let stripes = |x: u32, _: u32| if x / 12 % 2 == 0 { [0.1, 0.2, 0.1] } else { [0.4, 0.6, 0.3] };
        let clean = levels(700, 500, stripes);
        let mut photo = levels(700, 500, |x, y| if x.abs_diff(350).pow(2) + y.abs_diff(250).pow(2) < 900 { [0.0; 3] } else { stripes(x, y) });
        let strokes = painted(&[[0.5, 0.5]], 0.075);
        let fill = Job::read(&photo, Way::Pieces, &strokes, 0, crate::color::SRGB_FROM_XYZ, [1.0; 3]).unwrap().run().unwrap();
        // The same photo and strokes always give the same fill.
        assert_eq!(fill, Job::read(&photo, Way::Pieces, &strokes, 0, crate::color::SRGB_FROM_XYZ, [1.0; 3]).unwrap().run().unwrap());
        place(&mut photo, &strokes, &fill).unwrap().unwrap();
        let area = [300, 200, 100, 100];
        let (a, b) = (to_f32(&photo.read(0, area).unwrap()), to_f32(&clean.read(0, area).unwrap()));
        let wrong = a.iter().zip(&b).filter(|(a, b)| (a[1] - b[1]).abs() > 0.08).count();
        assert!(wrong < 300, "{wrong} of 10000 pixels are off the pattern");
    }

    #[test]
    fn nothing_marked_and_nothing_to_copy_from_are_said() {
        let photo = levels(200, 150, noisy);
        let read = |s: &[Stroke]| Job::read(&photo, Way::Pieces, s, 0, crate::color::SRGB_FROM_XYZ, [1.0; 3]);
        assert!(read(&[]).is_err());
        assert!(read(&painted(&[[1.4, 0.5]], 0.05)).is_err());
        assert!(read(&painted(&[[0.0, 0.5], [1.0, 0.5]], 0.5)).unwrap().run().is_err());
    }
}
