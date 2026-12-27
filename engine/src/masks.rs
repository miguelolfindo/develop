//! Masks: sliders that change only the parts of the photo brushed in.
//!
//! A mask is stored as settings, never as pixels: its slider values and the brush strokes
//! that make it (each a line through points with a round brush of some size, feather and
//! flow, painting in or erasing, following edges or not). Positions are on the stored picture
//! in texture coordinates (0..1 across and down, before crop, rotation and lens correction),
//! the brush radius a fraction of the picture's height, as for spots.
//!
//! Besides strokes a mask can have areas with a shape (a gradient, a round one), laid on in the same
//! order as the strokes, adding or erasing.
//!
//! For showing, each mask is drawn into a picture of how much it covers each point (0..1),
//! at the size of the small copy of the photo the spot tool uses, and handed to the shader.
//! The shader adds every mask's slider values, times its coverage, to the photo's own
//! sliders at that point, so a mask behaves as if the sliders were moved there.
//!
//! Auto Mask keeps a stroke to what looks like the place each dab of the brush starts on:
//! points whose brightness and colour differ much from the brush's centre are left out, so
//! the brush stops at edges.

pub use develop_core::masks::*;

use std::hash::{Hash, Hasher};

/// What the shader needs for `masks`: per mask, three vec4 of local changes (exposure in
/// stops, contrast as log2 of the power, highlights, shadows; whites, blacks, texture,
/// clarity; dehaze, saturation), and the white balance change as log2 gains on the
/// white-balanced camera colours. `gains` gives the camera white balance gains for a
/// temperature and tint; `kelvin` and `tint` are the photo's own. `painting`: the mask a stroke is
/// being painted on, which shows from its first touch.
pub fn fill_uniforms(masks: &[Mask], painting: Option<usize>, kelvin: f32, tint: f32, contrast_units: f32, gains: impl Fn(f32, f32) -> [f32; 3], u: &mut crate::pipeline::Uniforms) {
    let mut n = 0;
    let base = gains(kelvin, tint);
    for (i, m) in masks.iter().enumerate().take(MAX_MASKS) {
        let v = if m.on { m.values } else { [0.0; LOCAL] };
        u.mask_vals[i * 3] = [v[EXPOSURE], v[CONTRAST] / contrast_units, v[4] / 100.0, v[5] / 100.0];
        u.mask_vals[i * 3 + 1] = [v[6] / 100.0, v[7] / 100.0, v[8] / 100.0, v[9] / 100.0];
        u.mask_vals[i * 3 + 2] = [v[10] / 100.0, v[11] / 100.0, 0.0, 0.0];
        // Temp +100 is like moving the photo's own temperature 60 mired warmer; Tint +100 like
        // 60 steps of its tint towards magenta. Brightness is kept (green gain unchanged).
        let wb = if v[TEMP].abs() > 1e-3 || v[TINT].abs() > 1e-3 {
            let mired = (1.0e6 / kelvin.max(1000.0) - 0.6 * v[TEMP]).max(20.0);
            let shifted = gains(1.0e6 / mired, tint + 0.6 * v[TINT]);
            let ratio = [shifted[0] / base[0], shifted[1] / base[1], shifted[2] / base[2]];
            [(ratio[0] / ratio[1]).log2(), 0.0, (ratio[2] / ratio[1]).log2(), 0.0]
        } else {
            [0.0; 4]
        };
        u.mask_wb[i] = wb;
        // Masks after the last one that changes anything need not be read at all.
        let begun = painting == Some(i) && m.on && m.values.iter().any(|v| v.abs() >= 1e-4);
        if begun || !m.is_idle() {
            n = i + 1;
        }
    }
    u.mask_info[0] = n as f32;
}

/// A picture of where a mask applies: `width` x `height` coverage values, 0..255.
#[derive(Clone, Default)]
pub struct Layer {
    /// Which strokes it was drawn from (see `strokes_key`); 0 = nothing drawn.
    pub key: u64,
    pub data: Vec<u8>,
}

/// What identifies a mask's strokes, for knowing when its picture must be drawn again.
pub fn strokes_key(strokes: &[Stroke], width: usize, height: usize) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (width, height, strokes.len()).hash(&mut h);
    for s in strokes {
        (s.radius.to_bits(), s.feather.to_bits(), s.flow.to_bits(), s.erase, s.auto, s.points.len()).hash(&mut h);
        for p in &s.points {
            (p[0].to_bits(), p[1].to_bits()).hash(&mut h);
        }
        match s.shape {
            Shape::Brush => {}
            Shape::Gradient { from, to } => [from, to].map(|p| p.map(f32::to_bits)).hash(&mut h),
            Shape::Round { middle, reach, angle, outside } => ([middle, reach, [angle, 0.0]].map(|p| p.map(f32::to_bits)), outside).hash(&mut h),
        }
    }
    h.finish() | 1
}

/// Brightness and colour of every point of the small copy of the photo, as Auto Mask compares
/// them: log2 brightness, and two colour ratios.
pub struct Features {
    pub width: usize,
    pub height: usize,
    data: Vec<[f32; 3]>,
}

impl Features {
    pub fn new(preview: &crate::spots::Preview) -> Self {
        let data = preview
            .rgb
            .chunks_exact(3)
            .map(|p| {
                let sum = (p[0] + p[1] + p[2]).max(1e-5);
                let lum = 0.3 * p[0] + 0.55 * p[1] + 0.15 * p[2];
                [(lum + 1e-4).log2(), (p[0] - p[1]) / sum, (p[2] - p[1]) / sum]
            })
            .collect();
        Self { width: preview.width, height: preview.height, data }
    }

    fn at(&self, x: usize, y: usize) -> [f32; 3] {
        self.data[y * self.width + x]
    }

    /// The average over a 3 x 3 square: the brush centre's reference.
    fn reference(&self, x: usize, y: usize) -> [f32; 3] {
        let mut out = [0.0; 3];
        let mut n = 0.0f32;
        for yy in y.saturating_sub(1)..(y + 2).min(self.height) {
            for xx in x.saturating_sub(1)..(x + 2).min(self.width) {
                let f = self.at(xx, yy);
                for c in 0..3 {
                    out[c] += f[c];
                }
                n += 1.0;
            }
        }
        out.map(|v| v / n.max(1.0))
    }
}

/// How alike two points look to Auto Mask, 1 (the same) to 0 (across an edge).
fn alike(a: [f32; 3], b: [f32; 3]) -> f32 {
    // About a stop of brightness, or a clear change of colour, is an edge (a sky darkens
    // gradually across a brush, so brightness is allowed more than colour).
    let d = ((a[0] - b[0]) / 0.8).powi(2) + ((a[1] - b[1]) / 0.06).powi(2) + ((a[2] - b[2]) / 0.06).powi(2);
    let d = d.sqrt();
    1.0 - smoothstep(0.8, 2.0, d)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The brush's strength at `d` (distance from the dab's centre over its radius).
fn falloff(d: f32, feather: f32) -> f32 {
    let inner = 1.0 - feather;
    if d <= inner {
        1.0
    } else if d >= 1.0 {
        0.0
    } else {
        let t = 1.0 - (d - inner) / feather.max(1e-4);
        t * t * (3.0 - 2.0 * t)
    }
}

/// Paints a stroke dab by dab into a coverage buffer (the strongest dab wins at each point),
/// so a stroke can be drawn a piece at a time while it is being painted and come out the
/// same as drawn whole.
pub struct Stamper {
    /// Dabs placed this far apart along the stroke, as a fraction of the radius.
    spacing: f32,
    /// Distance travelled since the last dab, in picture heights.
    carried: f32,
    /// Points already painted through.
    pub done: usize,
    pub coverage: Vec<f32>,
    /// The part changed since `take_dirty` (x0, y0, x1, y1 in pixels), if any.
    dirty: Option<[usize; 4]>,
}

impl Stamper {
    pub fn new(width: usize, height: usize) -> Self {
        Self { spacing: 0.15, carried: 0.0, done: 0, coverage: vec![0.0; width * height], dirty: None }
    }

    /// Paint the points of `stroke` not painted yet.
    pub fn advance(&mut self, stroke: &Stroke, features: Option<&Features>, width: usize, height: usize) {
        let aspect = width as f32 / height.max(1) as f32;
        let step = (self.spacing * stroke.radius).max(0.5 / height as f32);
        while self.done < stroke.points.len() {
            let p = stroke.points[self.done];
            if self.done == 0 {
                self.dab(p, stroke, features, width, height);
            } else {
                let a = stroke.points[self.done - 1];
                let length = ((p[0] - a[0]) * aspect).hypot(p[1] - a[1]);
                let mut at = step - self.carried;
                while at <= length {
                    let t = at / length.max(1e-9);
                    self.dab([a[0] + (p[0] - a[0]) * t, a[1] + (p[1] - a[1]) * t], stroke, features, width, height);
                    at += step;
                }
                self.carried = length - (at - step);
            }
            self.done += 1;
        }
    }

    fn dab(&mut self, c: [f32; 2], stroke: &Stroke, features: Option<&Features>, width: usize, height: usize) {
        let r = stroke.radius * height as f32;
        let (cx, cy) = (c[0] * width as f32, c[1] * height as f32);
        let x0 = (cx - r).floor().max(0.0) as usize;
        let y0 = (cy - r).floor().max(0.0) as usize;
        let x1 = ((cx + r).ceil() as isize).clamp(0, width as isize) as usize;
        let y1 = ((cy + r).ceil() as isize).clamp(0, height as isize) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let features = features.filter(|f| stroke.auto && f.width == width && f.height == height);
        let reference = features.map(|f| f.reference((cx as usize).min(width - 1), (cy as usize).min(height - 1)));
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - cy;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let d = (dx * dx + dy * dy).sqrt() / r.max(0.5);
                let mut v = falloff(d, stroke.feather);
                if v <= 0.0 {
                    continue;
                }
                if let (Some(f), Some(rf)) = (features, reference) {
                    v *= alike(f.at(x, y), rf);
                }
                let slot = &mut self.coverage[y * width + x];
                if v > *slot {
                    *slot = v;
                }
            }
        }
        self.dirty = Some(match self.dirty {
            Some(d) => [d[0].min(x0), d[1].min(y0), d[2].max(x1), d[3].max(y1)],
            None => [x0, y0, x1, y1],
        });
    }

    pub fn take_dirty(&mut self) -> Option<[usize; 4]> {
        self.dirty.take()
    }
}

/// Lay a stroke's coverage onto a mask's picture `base` over `area`, writing into `out`:
/// painting in adds (repeated strokes build up), erasing takes away.
pub fn composite(base: &[u8], coverage: &[f32], stroke: &Stroke, width: usize, area: [usize; 4], out: &mut [u8]) {
    for y in area[1]..area[3] {
        for x in area[0]..area[2] {
            let i = y * width + x;
            out[i] = blend(base[i], coverage[i], stroke);
        }
    }
}

fn blend(base: u8, coverage: f32, stroke: &Stroke) -> u8 {
    let m = base as f32 / 255.0;
    let c = coverage * stroke.flow;
    let v = if stroke.erase { m * (1.0 - c) } else { m + c * (1.0 - m) };
    (v * 255.0 + 0.5) as u8
}

/// How much of an area with a shape is at each point: 1 whole, 0 none. (Nothing for a brush.)
fn coverage(shape: Shape, feather: f32, aspect: f32) -> impl Fn(f32, f32) -> f32 + Sync {
    // Of `x` and `y` in picture heights, the parts that go along the shape's own axes.
    let (origin, a, b, outside, round) = match shape {
        Shape::Brush => ([0.0; 2], [0.0; 2], [0.0; 2], false, false),
        Shape::Gradient { from, to } => {
            let d = [(to[0] - from[0]) * aspect, to[1] - from[1]];
            let long = (d[0] * d[0] + d[1] * d[1]).max(1e-9);
            ([from[0] * aspect, from[1]], [d[0] / long, d[1] / long], [0.0; 2], false, false)
        }
        Shape::Round { middle, reach, angle, outside } => {
            let (s, c) = angle.sin_cos();
            ([middle[0] * aspect, middle[1]], [c / reach[0], s / reach[0]], [-s / reach[1], c / reach[1]], outside, true)
        }
    };
    let brush = shape == Shape::Brush;
    move |x, y| {
        let (dx, dy) = (x - origin[0], y - origin[1]);
        let along = dx * a[0] + dy * a[1];
        if brush {
            0.0
        } else if !round {
            1.0 - smoothstep(0.0, 1.0, along)
        } else {
            let inside = falloff(along.hypot(dx * b[0] + dy * b[1]), feather);
            if outside { 1.0 - inside } else { inside }
        }
    }
}

/// Lay an area with a shape onto a mask's picture.
fn lay_on(data: &mut [u8], s: &Stroke, width: usize, height: usize) {
    use rayon::prelude::*;
    let s = &Stroke { flow: 1.0, ..s.clone() };
    let of = coverage(s.shape, s.feather, width as f32 / height.max(1) as f32);
    data.par_chunks_mut(width.max(1)).enumerate().for_each(|(y, row)| {
        let y = (y as f32 + 0.5) / height as f32;
        for (x, v) in row.iter_mut().enumerate() {
            *v = blend(*v, of((x as f32 + 0.5) / height as f32, y), s);
        }
    });
}

/// Draw a whole mask from its strokes.
pub fn draw(strokes: &[Stroke], features: Option<&Features>, width: usize, height: usize) -> Vec<u8> {
    draw_on(vec![0u8; width * height], strokes, features, width, height)
}

/// Draw `strokes` onto a mask's picture so far.
fn draw_on(mut data: Vec<u8>, strokes: &[Stroke], features: Option<&Features>, width: usize, height: usize) -> Vec<u8> {
    each_coverage(strokes, features, width, height, |s, stamped| match stamped {
        None => lay_on(&mut data, s, width, height),
        Some((coverage, area)) => {
            for y in area[1]..area[3] {
                for i in y * width + area[0]..y * width + area[2] {
                    data[i] = blend(data[i], coverage[i], s);
                }
            }
        }
    });
    data
}

/// How many strokes are stamped at the same time, at most: each needs a buffer of its own.
const AT_ONCE: usize = 8;

/// Go through `strokes` in order with what each covers and where (None: an area with a shape). A
/// stroke's coverage doesn't depend on the ones before it, so several are stamped at a time.
fn each_coverage(strokes: &[Stroke], features: Option<&Features>, width: usize, height: usize, mut then: impl FnMut(&Stroke, Option<(&[f32], [usize; 4])>)) {
    use rayon::prelude::*;
    for some in strokes.chunks(rayon::current_num_threads().clamp(1, AT_ONCE)) {
        let stamped: Vec<Option<Stamper>> = some
            .par_iter()
            .map(|s| {
                (s.shape == Shape::Brush).then(|| {
                    let mut stamper = Stamper::new(width, height);
                    stamper.advance(s, features, width, height);
                    stamper
                })
            })
            .collect();
        for (s, stamper) in some.iter().zip(stamped) {
            match stamper {
                None => then(s, None),
                Some(mut stamper) => {
                    if let Some(area) = stamper.take_dirty() {
                        then(s, Some((&stamper.coverage, area)));
                    }
                }
            }
        }
    }
}

/// What `strokes` together do to a mask's picture at each point, whatever is there: times the
/// first number, plus the second (0..1). Each stroke does just that, so any row of them does too.
fn together(strokes: &[Stroke], features: Option<&Features>, width: usize, height: usize) -> Vec<[f32; 2]> {
    use rayon::prelude::*;
    let mut out = vec![[1.0f32, 0.0]; width * height];
    let add = |v: &mut [f32; 2], c: f32, erase: bool| *v = [v[0] * (1.0 - c), v[1] * (1.0 - c) + if erase { 0.0 } else { c }];
    each_coverage(strokes, features, width, height, |s, stamped| match stamped {
        None => {
            let of = coverage(s.shape, s.feather, width as f32 / height.max(1) as f32);
            out.par_chunks_mut(width.max(1)).enumerate().for_each(|(y, row)| {
                let y = (y as f32 + 0.5) / height as f32;
                for (x, v) in row.iter_mut().enumerate() {
                    add(v, of((x as f32 + 0.5) / height as f32, y), s.erase);
                }
            });
        }
        Some((coverage, area)) => {
            for y in area[1]..area[3] {
                for i in y * width + area[0]..y * width + area[2] {
                    add(&mut out[i], coverage[i] * s.flow, s.erase);
                }
            }
        }
    });
    out
}

/// Which one of `now` differs from `before`, when only one does and it is an area with a shape.
fn area_changed(before: &[Stroke], now: &[Stroke]) -> Option<usize> {
    let at = before.iter().zip(now).position(|(a, b)| a != b)?;
    (before.len() == now.len() && now[at].shape != Shape::Brush && before[at + 1..] == now[at + 1..]).then_some(at)
}

/// The masks' pictures as drawn for the open photo, and what still has to go to the GPU.
#[derive(Default)]
pub struct Drawn {
    /// Size of the pictures (that of the small copy of the photo).
    pub size: (usize, usize),
    features: Option<Features>,
    pub layers: Vec<Layer>,
    painting: Option<Painting>,
    /// The strokes a mask was last drawn from whole, for telling which of them changed.
    last: Option<(usize, Vec<Stroke>)>,
    /// A mask's picture of only its first strokes (how many, and their key): those before the area
    /// being dragged, which stay the same meanwhile.
    first: Option<(usize, u64, Vec<u8>)>,
    /// What the strokes after that area do together (see `together`), and their key.
    after: Option<(u64, Vec<[f32; 2]>)>,
    /// The mask whose picture was made with `after`: quicker, but a hair off in the rounding. It is
    /// drawn properly when the drag is over.
    quick: Option<usize>,
    /// Rows to upload: layer, first row, end row.
    pub pending: Vec<(usize, usize, usize)>,
    /// Size of the GPU texture as last made ((0, 0) = make it again, empty).
    pub gpu_size: (usize, usize),
}

/// A stroke being painted: on which mask, the mask's picture before it, and the stroke so far.
struct Painting {
    mask: usize,
    base_key: u64,
    base: Vec<u8>,
    stamper: Stamper,
}

impl Drawn {
    /// Bring every layer up to date with `masks`, and paint the newest part of the stroke
    /// being painted (`painting`: on which mask, and the stroke). `dragging`: an area with a shape is
    /// being dragged.
    pub fn sync(&mut self, masks: &[Mask], painting: Option<(usize, &Stroke)>, dragging: bool, preview: &crate::spots::Preview) {
        let (w, h) = (preview.width, preview.height);
        if self.size != (w, h) {
            *self = Drawn { size: (w, h), gpu_size: self.gpu_size, ..Default::default() };
        }
        self.layers.resize(MAX_MASKS, Layer::default());
        let auto = masks.iter().flat_map(|m| &m.strokes).any(|s| s.auto) || painting.is_some_and(|(_, s)| s.auto);
        if auto && self.features.is_none() {
            self.features = Some(Features::new(preview));
        }
        // A stroke that was given up: its mask is as it was before it.
        let goes_on = |p: &Painting| painting.is_some_and(|(i, _)| i == p.mask && masks.get(i).is_some_and(|m| strokes_key(&m.strokes, w, h) == p.base_key));
        if self.painting.as_ref().is_some_and(|p| !goes_on(p)) {
            if let Some(p) = self.painting.take() {
                self.layers[p.mask] = Layer { key: p.base_key, data: p.base };
                self.pending.push((p.mask, 0, h));
            }
        }
        for i in 0..MAX_MASKS {
            let want = masks.get(i).map_or(0, |m| strokes_key(&m.strokes, w, h));
            match painting {
                Some((pi, stroke)) if pi == i => {
                    let fresh = !matches!(&self.painting, Some(p) if p.mask == i && p.base_key == want);
                    if fresh {
                        self.bring(i, want, masks, false);
                        let base = if self.layers[i].data.is_empty() { vec![0; w * h] } else { self.layers[i].data.clone() };
                        self.painting = Some(Painting { mask: i, base_key: want, base, stamper: Stamper::new(w, h) });
                    }
                    self.paint(i, stroke);
                }
                _ => self.bring(i, want, masks, dragging),
            }
        }
    }

    /// Make layer `i` show `masks[i]` as stored (`want` = its key).
    fn bring(&mut self, i: usize, want: u64, masks: &[Mask], dragging: bool) {
        let (w, h) = self.size;
        if self.layers[i].key == want && (dragging || self.quick != Some(i)) {
            return;
        }
        let quick = std::mem::take(&mut self.quick).filter(|&q| q != i);
        self.quick = quick;
        if want == 0 {
            self.layers[i] = Layer::default();
        } else if let Some(j) = (0..self.layers.len()).find(|&j| j != i && self.layers[j].key == want && quick != Some(j)) {
            // The same mask, moved in the list.
            self.layers[i] = self.layers[j].clone();
        } else {
            let strokes = &masks[i].strokes;
            let features = self.features.as_ref();
            let moved = match &self.last {
                Some((l, old)) if dragging && *l == i => area_changed(old, strokes),
                _ => None,
            };
            let data = if let Some(at) = moved {
                // Only that area is laid on again, between what comes before and after it.
                let key = strokes_key(&strokes[..at], w, h);
                if !matches!(&self.first, Some((n, k, _)) if (*n, *k) == (at, key)) {
                    self.first = Some((at, key, draw(&strokes[..at], features, w, h)));
                }
                let mut data = self.first.as_ref().map(|f| f.2.clone()).unwrap_or_default();
                lay_on(&mut data, &strokes[at], w, h);
                let after = &strokes[at + 1..];
                if !after.is_empty() {
                    use rayon::prelude::*;
                    let key = strokes_key(after, w, h);
                    if !matches!(&self.after, Some((k, _)) if *k == key) {
                        self.after = Some((key, together(after, features, w, h)));
                    }
                    if let Some((_, after)) = &self.after {
                        data.par_iter_mut().zip(after).with_min_len(1 << 14).for_each(|(v, a)| *v = (*v as f32 * a[0] + a[1] * 255.0 + 0.5) as u8);
                    }
                    self.quick = Some(i);
                }
                data
            } else {
                if !dragging {
                    (self.first, self.after) = (None, None);
                }
                draw(strokes, features, w, h)
            };
            self.last = Some((i, strokes.clone()));
            self.layers[i] = Layer { key: want, data };
        }
        self.pending.push((i, 0, h));
    }

    fn paint(&mut self, i: usize, stroke: &Stroke) {
        let (w, h) = self.size;
        let Some(p) = self.painting.as_mut() else { return };
        p.stamper.advance(stroke, self.features.as_ref(), w, h);
        if let Some(area) = p.stamper.take_dirty() {
            if self.layers[i].data.len() != w * h {
                self.layers[i].data = vec![0; w * h];
            }
            composite(&p.base, &p.stamper.coverage, stroke, w, area, &mut self.layers[i].data);
            self.pending.push((i, area[1], area[3]));
        }
    }

    /// `stroke` is finished and goes onto mask `i` after its strokes `before`: paint what is
    /// left of it, and take the layer as drawn from all of them (so it is not drawn again).
    pub fn finish(&mut self, i: usize, before: &[Stroke], stroke: &Stroke, preview: &crate::spots::Preview) {
        let (w, h) = self.size;
        if (w, h) != (preview.width, preview.height) || i >= self.layers.len() {
            return;
        }
        let base_key = strokes_key(before, w, h);
        if !matches!(&self.painting, Some(p) if p.mask == i && p.base_key == base_key) {
            if self.layers[i].key != base_key {
                // Not drawn as it was: it is drawn whole on the next sync.
                return;
            }
            let base = if self.layers[i].data.is_empty() { vec![0; w * h] } else { self.layers[i].data.clone() };
            self.painting = Some(Painting { mask: i, base_key, base, stamper: Stamper::new(w, h) });
        }
        if stroke.auto && self.features.is_none() {
            self.features = Some(Features::new(preview));
        }
        self.paint(i, stroke);
        let mut all = before.to_vec();
        all.push(stroke.clone());
        self.layers[i].key = strokes_key(&all, w, h);
        self.painting = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painting_in_pieces_matches_painting_whole() {
        let stroke = Stroke { points: vec![[0.2, 0.3], [0.25, 0.32], [0.4, 0.5], [0.6, 0.5]], radius: 0.04, feather: 0.6, flow: 1.0, erase: false, auto: false, shape: Shape::Brush };
        let (w, h) = (300, 200);
        let mut whole = Stamper::new(w, h);
        whole.advance(&stroke, None, w, h);
        let mut pieces = Stamper::new(w, h);
        for n in 1..=stroke.points.len() {
            let part = Stroke { points: stroke.points[..n].to_vec(), ..stroke.clone() };
            pieces.advance(&part, None, w, h);
        }
        assert_eq!(whole.coverage, pieces.coverage);
    }

    #[test]
    fn erase_takes_away() {
        let (w, h) = (100, 100);
        let paint = Stroke { points: vec![[0.5, 0.5]], radius: 0.2, feather: 0.0, flow: 1.0, erase: false, auto: false, shape: Shape::Brush };
        let erase = Stroke { erase: true, radius: 0.1, ..paint.clone() };
        let data = draw(&[paint.clone()], None, w, h);
        assert_eq!(data[50 * w + 50], 255);
        let data = draw(&[paint, erase], None, w, h);
        assert_eq!(data[50 * w + 50], 0);
        assert_eq!(data[50 * w + 35], 255);
    }

    #[test]
    fn areas_cover_what_they_should() {
        let (w, h) = (300, 200);
        let at = |d: &[u8], x: f32, y: f32| d[(y * h as f32) as usize * w + (x * w as f32) as usize];
        let sky = Stroke::area(Shape::Gradient { from: [0.5, 0.2], to: [0.5, 0.6] }, 0.5, false);
        let d = draw(&[sky.clone()], None, w, h);
        assert_eq!((at(&d, 0.1, 0.1), at(&d, 0.9, 0.9)), (255, 0));
        assert!((at(&d, 0.5, 0.4) as i32 - 128).abs() < 4 && at(&d, 0.1, 0.4) == at(&d, 0.9, 0.4));
        // Slanted: square to its line on the picture, not on the stored 0..1.
        let d = draw(&[Stroke::area(Shape::Gradient { from: [0.0, 0.0], to: [2.0 / 3.0, 1.0] }, 0.5, false)], None, w, h);
        assert!((at(&d, 0.6, 0.1) as i32 - at(&d, 0.0667, 0.9) as i32).abs() < 4);
        // A round one, wider than high; outside it; and turned a quarter.
        let round = |angle, outside, erase| Stroke::area(Shape::Round { middle: [0.5, 0.5], reach: [0.5, 0.2], angle, outside }, 0.2, erase);
        let d = draw(&[round(0.0, false, false)], None, w, h);
        assert_eq!((at(&d, 0.5, 0.5), at(&d, 0.75, 0.5), at(&d, 0.5, 0.75)), (255, 255, 0));
        let d = draw(&[round(0.0, true, false)], None, w, h);
        assert_eq!((at(&d, 0.5, 0.5), at(&d, 0.5, 0.75)), (0, 255));
        let d = draw(&[round(std::f32::consts::FRAC_PI_2, false, false)], None, w, h);
        assert_eq!((at(&d, 0.75, 0.5), at(&d, 0.5, 0.75)), (0, 255));
        // Taken out of the sky.
        let d = draw(&[sky, Stroke::area(Shape::Round { middle: [0.2, 0.1], reach: [0.05, 0.05], angle: 0.0, outside: false }, 0.0, true)], None, w, h);
        assert_eq!((at(&d, 0.2, 0.1), at(&d, 0.8, 0.1)), (0, 255));
    }

    /// How long a drag takes with many strokes after the area (run by hand, with --ignored).
    #[test]
    #[ignore]
    fn time_a_drag() {
        let (w, h) = (2400, 1600);
        let preview = crate::spots::Preview { width: w, height: h, rgb: vec![0.3; w * h * 3] };
        let area = |x: f32| Stroke::area(Shape::Gradient { from: [x, 0.1], to: [0.5, 0.8] }, 0.5, false);
        for strokes in [0, 40, 200] {
            let mut mask = Mask::new("A".into());
            mask.strokes.push(area(0.3));
            mask.strokes.extend((0..strokes).map(|k| {
                let (x, y) = ((k * 37 % 70) as f32 / 100.0, (k * 53 % 70) as f32 / 100.0);
                Stroke { points: vec![[x, y], [x + 0.15, y + 0.1]], radius: 0.08, flow: 0.2, ..Stroke::brush() }
            }));
            let mut drawn = Drawn::default();
            let mut time = |mask: &Mask, dragging| {
                let t = std::time::Instant::now();
                drawn.sync(std::slice::from_ref(mask), None, dragging, &preview);
                t.elapsed().as_secs_f64() * 1000.0
            };
            let whole = time(&mask, false);
            let steps: Vec<f64> = (0..20).map(|k| { mask.strokes[0] = area(0.31 + k as f32 * 0.01); time(&mask, true) }).collect();
            println!("{strokes} strokes: whole {whole:.0} ms, first step {:.0}, steps {:.1} (worst {:.1}), let go {:.0}", steps[0], steps[1..].iter().sum::<f64>() / 19.0, steps[1..].iter().cloned().fold(0.0, f64::max), time(&mask, false));
        }
    }

    #[test]
    fn dragging_an_area_draws_the_same_as_from_scratch() {
        let (w, h) = (240, 160);
        let preview = crate::spots::Preview { width: w, height: h, rgb: (0..w * h * 3).map(|i| 0.1 + (i % 97) as f32 * 0.003).collect() };
        let line = |y: f32, auto| Stroke { points: vec![[0.1, y], [0.8, y]], auto, flow: 0.6, ..Stroke::brush() };
        let round = |x: f32| Stroke::area(Shape::Round { middle: [x, 0.5], reach: [0.2, 0.3], angle: 0.3, outside: false }, 0.5, true);
        let mut masks = vec![Mask::new("A".into()), Mask::new("B".into())];
        masks[0].strokes = vec![line(0.3, true), line(0.5, false), round(0.4), line(0.45, false)];
        masks[1].strokes = vec![round(0.2), line(0.6, false)];
        let mut drawn = Drawn::default();
        let mut check = |masks: &[Mask]| {
            let fresh = Features::new(&preview);
            for dragging in [true, false] {
                drawn.sync(masks, None, dragging, &preview);
                for (i, m) in masks.iter().enumerate() {
                    let whole = draw(&m.strokes, Some(&fresh), w, h);
                    let off = drawn.layers[i].data.iter().zip(&whole).map(|(a, b)| a.abs_diff(*b)).max();
                    // While dragging a hair off is fine; afterwards nothing is.
                    assert!(off <= Some(if dragging { 2 } else { 0 }), "mask {i}: {off:?}");
                }
            }
        };
        check(&masks);
        for x in [0.42, 0.5, 0.6] {
            masks[0].strokes[2] = round(x);
            check(&masks);
        }
        masks[1].strokes[0] = round(0.7);
        check(&masks);
        masks[0].strokes[0] = line(0.7, true);
        check(&masks);
        masks[0].strokes.remove(1);
        check(&masks);
        masks.swap(0, 1);
        masks[0].strokes.truncate(1);
        check(&masks);
        masks[0].strokes.clear();
        check(&masks);
    }
}
