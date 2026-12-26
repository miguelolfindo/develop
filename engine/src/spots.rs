//! Spot removal: Heal and Clone, as circles or painted strokes.
//!
//! A spot is stored as settings, never as pixels: the target (a circle, or a stroke painted
//! with a round brush), where it copies from, its brush size, feather and opacity, and whether
//! it heals (blends the copied texture into the surroundings) or clones (copies it as it is).
//! Positions are on the stored picture in texture coordinates (0..1 across and down, before
//! crop, rotation and lens correction); the radius is a fraction of the picture's height. The
//! source is the whole target shifted by one offset. The shader applies the spots wherever it
//! reads the picture, so every later adjustment, every zoom and every export sees the healed
//! photo.
//!
//! Healing needs to know how the surroundings of the target differ from those of the source.
//! That is worked out here, on a small copy of the photo (see `HealGrid`), and so is the source
//! chosen automatically when a spot is placed.

pub use develop_core::spots::*;

/// Directions around a spot in which surroundings are compared when choosing a source.
pub const RING: usize = 8;

/// The edge of everything within `radius` of the polyline through `points`, as line pieces
/// in texture coordinates: the outline of a painted stroke as one shape, however often it
/// crosses itself. Traced with marching squares on a grid a sixth of the radius apart.
pub fn outline_segments(points: &[[f32; 2]], radius: f32, aspect: f32) -> Vec<[[f32; 2]; 2]> {
    if points.is_empty() || radius <= 0.0 {
        return Vec::new();
    }
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in points {
        for i in 0..2 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    let margin = [1.3 * radius / aspect, 1.3 * radius];
    let (x0, y0) = (lo[0] - margin[0], lo[1] - margin[1]);
    let (w, h) = (hi[0] - lo[0] + 2.0 * margin[0], hi[1] - lo[1] + 2.0 * margin[1]);
    // Grid step in picture heights, coarser for very long strokes.
    let step = (radius / 6.0).max((w * aspect).max(h) / 320.0);
    let (sx, sy) = (step / aspect, step);
    let (nx, ny) = ((w / sx).ceil() as usize + 1, (h / sy).ceil() as usize + 1);
    let at = |i: usize, j: usize| [x0 + i as f32 * sx, y0 + j as f32 * sy];
    let field: Vec<f32> = (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j))).map(|(i, j)| path_distance(points, at(i, j), aspect) - radius).collect();
    let value = |i: usize, j: usize| field[j * nx + i];
    let mut out = Vec::new();
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            // Corners in order around the cell, and where the edge crosses each side.
            let corners = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
            let v = corners.map(|(a, b)| value(a, b));
            let mut cross = Vec::with_capacity(4);
            for k in 0..4 {
                let (a, b) = (v[k], v[(k + 1) % 4]);
                if (a < 0.0) != (b < 0.0) {
                    let t = a / (a - b);
                    let (pa, pb) = (at(corners[k].0, corners[k].1), at(corners[(k + 1) % 4].0, corners[(k + 1) % 4].1));
                    cross.push([pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t]);
                }
            }
            match cross.len() {
                2 => out.push([cross[0], cross[1]]),
                4 => {
                    // A saddle: pair the crossings by whether the centre is inside.
                    let centre_inside = v.iter().sum::<f32>() < 0.0;
                    if centre_inside == (v[0] < 0.0) {
                        out.push([cross[0], cross[3]]);
                        out.push([cross[1], cross[2]]);
                    } else {
                        out.push([cross[0], cross[1]]);
                        out.push([cross[2], cross[3]]);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Thin a painted stroke: points closer than `step` (picture heights) to the last one kept
/// are dropped, then every other point until it fits `STROKE_POINTS`. The last point stays.
pub fn simplify(points: &[[f32; 2]], step: f32, aspect: f32) -> Vec<[f32; 2]> {
    let mut out: Vec<[f32; 2]> = Vec::with_capacity(points.len());
    for (i, &p) in points.iter().enumerate() {
        let far = out.last().map_or(true, |q| ((p[0] - q[0]) * aspect).hypot(p[1] - q[1]) >= step);
        if far || i + 1 == points.len() {
            out.push(p);
        }
    }
    while out.len() > STROKE_POINTS {
        let last = *out.last().unwrap_or(&[0.0, 0.0]);
        out = out.iter().step_by(2).copied().collect();
        if out.last() != Some(&last) {
            out.push(last);
        }
    }
    out
}

/// Add a spot along `path` (one point: a circle) with the brush's settings and a source chosen by
/// itself, thinning the stroke to what there is room for (none: `full_line` says why). `grids`: the healing of the spots there
/// already. Its place in the list; None when the photo has as many as it can have.
pub fn add(spots: &mut Vec<Spot>, path: &[[f32; 2]], brush: &Spot, preview: &Preview, grids: &[Option<HealGrid>], aspect: f32) -> Option<usize> {
    if path.is_empty() || spots.len() >= MAX_SPOTS {
        return None;
    }
    let room = room(spots);
    let mut step = 0.3 * brush.radius;
    let mut points = simplify(path, step, aspect);
    // (A stroke never gets shorter than its two ends.)
    while points.len() > room && points.len() > 2 {
        step *= 1.6;
        points = simplify(path, step, aspect);
    }
    if points.len() > room {
        return None;
    }
    let [dx, dy] = preview.find_offset(&points, brush.radius, &preview.layers(spots, grids));
    let [x, y] = points[0];
    spots.push(Spot { x, y, sx: x + dx, sy: y + dy, path: points[1..].to_vec(), ..brush.clone() });
    Some(spots.len() - 1)
}

/// A small linear copy of the photo (camera colour, as in the GPU texture), for measuring
/// surroundings and choosing sources.
#[derive(Clone, Default)]
pub struct Preview {
    pub width: usize,
    pub height: usize,
    /// Interleaved RGB.
    pub rgb: Vec<f32>,
}

impl Preview {
    /// Bilinear sample at texture coordinates (clamped to the picture).
    pub fn sample(&self, u: f32, v: f32) -> [f32; 3] {
        if self.width == 0 || self.height == 0 {
            return [0.0; 3];
        }
        let x = (u * self.width as f32 - 0.5).clamp(0.0, (self.width - 1) as f32);
        let y = (v * self.height as f32 - 0.5).clamp(0.0, (self.height - 1) as f32);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |xx: usize, yy: usize| {
            let i = (yy * self.width + xx) * 3;
            [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
        };
        let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        let mut out = [0.0; 3];
        for ch in 0..3 {
            out[ch] = (a[ch] * (1.0 - fx) + b[ch] * fx) * (1.0 - fy) + (c[ch] * (1.0 - fx) + d[ch] * fx) * fy;
        }
        out
    }

    fn aspect(&self) -> f32 {
        self.width as f32 / self.height.max(1) as f32
    }

    /// The average over a small square (`half` pixels each way) around texture point
    /// (`u`, `v`): what the white balance eyedropper reads.
    pub fn average(&self, u: f32, v: f32, half: isize) -> [f32; 3] {
        if self.width == 0 || self.height == 0 {
            return [0.0; 3];
        }
        let (cx, cy) = ((u * self.width as f32) as isize, (v * self.height as f32) as isize);
        let mut sum = [0.0f32; 3];
        let mut n: f32 = 0.0;
        for y in cy - half..=cy + half {
            for x in cx - half..=cx + half {
                if x < 0 || y < 0 || x >= self.width as isize || y >= self.height as isize {
                    continue;
                }
                let i = (y as usize * self.width + x as usize) * 3;
                for c in 0..3 {
                    sum[c] += self.rgb[i + c];
                }
                n += 1.0;
            }
        }
        sum.map(|s| s / n.max(1.0))
    }

    /// Average colour of the band just outside a circle, in each of the `RING` directions.
    fn ring(&self, cx: f32, cy: f32, radius: f32, layers: &[Layer]) -> [[f32; 3]; RING] {
        let aspect = self.aspect();
        let mut out = [[0.0f32; 3]; RING];
        for (k, slot) in out.iter_mut().enumerate() {
            let mut sum = [0.0f32; 3];
            let mut n = 0.0;
            // A small patch of the band: three distances out, three angles across.
            for dr in [1.1f32, 1.25, 1.4] {
                for da in [-0.2f32, 0.0, 0.2] {
                    let a = (k as f32 + da) * std::f32::consts::TAU / RING as f32;
                    let p = self.retouched([cx + a.cos() * radius * dr / aspect, cy + a.sin() * radius * dr], layers);
                    for ch in 0..3 {
                        sum[ch] += p[ch];
                    }
                    n += 1.0;
                }
            }
            *slot = sum.map(|v| v / n);
        }
        out
    }

    /// A good place to copy from for a spot whose target runs through `points` (one point for
    /// a circle), returned as the offset from target to source: nearby, inside the picture,
    /// clear of the target itself, with nothing inside it that its own surroundings don't
    /// explain (healing carries the surroundings' brightness across, but whatever else is
    /// inside the source, such as a cloud, an edge or a speck, comes along), and with
    /// surroundings like the target's. A stroke is judged at up to eight points along it.
    /// All on the photo with `layers`, the spots there already (see `layers`).
    pub fn find_offset(&self, points: &[[f32; 2]], radius: f32, layers: &[Layer]) -> [f32; 2] {
        let aspect = self.aspect();
        let log = |v: f32| (v + 0.002).ln();
        let luma = |ring: &[[f32; 3]; RING]| ring.map(|c| log(c[0] + c[1] + c[2]));
        let picks: Vec<[f32; 2]> = if points.len() <= 8 {
            points.to_vec()
        } else {
            (0..8).map(|i| points[i * (points.len() - 1) / 7]).collect()
        };
        let targets: Vec<_> = picks.iter().map(|p| self.ring(p[0], p[1], radius, layers)).collect();
        // Points inside a circle: centre, then rings at 0.3, 0.55 and 0.8 of the radius.
        let inside: Vec<(f32, f32)> = std::iter::once((0.0, 0.0))
            .chain([0.3f32, 0.55, 0.8].into_iter().flat_map(|rho| (0..12).map(move |k| (rho, k as f32 * std::f32::consts::TAU / 12.0))))
            .collect();
        // How far the inside of a circle strays from what its surroundings predict there
        // (blended as the shader blends healing gains), on a log scale.
        let stray = |cx: f32, cy: f32, ring: &[[f32; 3]; RING]| {
            let around = luma(ring);
            let mut sum = 0.0;
            for &(rho, theta) in &inside {
                let (mut predicted, mut weights) = (0.0, 0.0);
                for (k, l) in around.iter().enumerate() {
                    let w = (4.0 * rho * (theta - k as f32 * std::f32::consts::TAU / RING as f32).cos()).exp();
                    predicted += w * l;
                    weights += w;
                }
                let p = self.retouched([cx + theta.cos() * rho * radius / aspect, cy + theta.sin() * rho * radius], layers);
                let d = log(p[0] + p[1] + p[2]) - predicted / weights;
                sum += d * d;
            }
            sum / inside.len() as f32
        };
        let margin = |p: [f32; 2]| {
            let mx = 1.5 * radius / aspect;
            p[0] >= mx && p[1] >= 1.5 * radius && p[0] <= 1.0 - mx && p[1] <= 1.0 - 1.5 * radius
        };
        // Distances in brush radii: close by for circles and thin strokes, and beyond the
        // stroke's own size for wide ones (a scribbled patch).
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in points {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let extent = ((hi[0] - lo[0]) * aspect).max(hi[1] - lo[1]) / radius;
        let mut distances = vec![2.1f32, 2.6, 3.2, 4.0, 5.0, 6.5];
        if extent > 1.0 {
            distances.extend([2.2f32, 3.0, 4.5].map(|d| extent + d));
        }
        // If nothing nearby is clear of the target, the farthest candidate tried.
        let far = distances.iter().copied().fold(0.0f32, f32::max);
        let mut best = (f32::MAX, [far * radius / aspect, 0.0]);
        for distance in distances {
            for step in 0..16 {
                let a = (step as f32 + 0.5 * (distance * 2.0).fract()) * std::f32::consts::TAU / 16.0;
                let offset = [a.cos() * radius * distance / aspect, a.sin() * radius * distance];
                let shifted = |p: [f32; 2]| [p[0] + offset[0], p[1] + offset[1]];
                // The whole source inside the picture and clear of the target.
                if !points.iter().all(|&p| margin(shifted(p))) || points.iter().any(|&p| path_distance(points, shifted(p), aspect) < 2.05 * radius) {
                    continue;
                }
                let mut score = 0.0005 * distance;
                for (p, target) in picks.iter().zip(&targets) {
                    let [cx, cy] = shifted(*p);
                    let ring = self.ring(cx, cy, radius, layers);
                    let mut alike = 0.0;
                    for k in 0..RING {
                        for ch in 0..3 {
                            let d = log(ring[k][ch]) - log(target[k][ch]);
                            alike += d * d;
                        }
                    }
                    score += (8.0 * stray(cx, cy, &ring) + 0.4 * alike / (3 * RING) as f32) / picks.len() as f32;
                }
                if score < best.0 {
                    best = (score, offset);
                }
            }
        }
        best.1
    }
}

impl Preview {
    /// The first level of the picture's mip chain no larger than `limit` pixels on its long
    /// side (or the smallest there is), as linear RGB floats.
    pub fn from_mips(mips: &[crate::raw::MipLevel], limit: u32) -> Self {
        let Some(level) = mips.iter().find(|m| m.width.max(m.height) <= limit).or(mips.last()) else { return Self::default() };
        let rgb = level.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).map(|bits| half::f16::from_bits(bits).to_f32().max(0.0)).collect();
        Self { width: level.width as usize, height: level.height as usize, rgb }
    }
}

/// The atlas the healing gains are uploaded to: square slots of `HEAL_CELL` texels, one per
/// spot, `HEAL_SLOTS_X` across.
pub const HEAL_CELL: usize = 128;
pub const HEAL_SLOTS_X: usize = 8;
pub const HEAL_ATLAS: usize = HEAL_CELL * HEAL_SLOTS_X;

/// A Heal spot's brightness correction, worked out across the whole healed shape: on a grid
/// over the spot, the log of (target / source) per colour, measured just outside the shape
/// and filled in smoothly inside it (a membrane: each point the average of its neighbours,
/// as in seamless cloning). The shader multiplies the copied source by exp() of it, so
/// the patch meets its surroundings at every point of its edge, however wide it is.
#[derive(Clone)]
pub struct HealGrid {
    /// What it was worked out for (the spot and the spots before it that show in it).
    pub key: u64,
    pub nx: usize,
    pub ny: usize,
    /// Texture coordinates of the first node, and the node spacing.
    pub origin: [f32; 2],
    pub step: [f32; 2],
    /// Log gain per node, row by row.
    pub log: Vec<[f32; 3]>,
}

/// As `SPOTS_WAITING` and `SPOTS_SPLITS` in the shader.
const WAITING: usize = 3;
const SPLITS: usize = 48;

/// A box in texture coordinates (x0, y0, x1, y1).
type Area = [f32; 4];

fn bounds(spot: &Spot) -> Area {
    spot.points().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
}

fn grown(b: Area, by: f32, aspect: f32) -> Area {
    [b[0] - by / aspect, b[1] - by, b[2] + by / aspect, b[3] + by]
}

/// The spacing of a Heal spot's grid nodes, in picture heights: a quarter of the radius, coarser
/// if the shape is too big for one atlas slot.
fn heal_step(spot: &Spot, b: Area, aspect: f32) -> f32 {
    let extent = ((b[2] - b[0]) * aspect).max(b[3] - b[1]) + 2.0 * spot.radius;
    (spot.radius / 4.0).max(extent / (HEAL_CELL - 5) as f32)
}

/// The spots before spot `i` that can show in it or in the surroundings it is healed into, itself
/// or through each other, in order.
fn seen_by(spots: &[Spot], i: usize, aspect: f32) -> Vec<usize> {
    let mut areas: Vec<Area> = Vec::new();
    // A spot reads its source, and its own place; a Heal also what surrounds both.
    let reads = |s: &Spot, areas: &mut Vec<Area>| {
        let b = bounds(s);
        let around = if s.clone { s.radius } else { s.radius + 4.0 * heal_step(s, b, aspect) };
        let b = grown(b, around, aspect);
        let [dx, dy] = s.offset();
        areas.push(b);
        areas.push([b[0] + dx, b[1] + dy, b[2] + dx, b[3] + dy]);
    };
    reads(&spots[i], &mut areas);
    let mut seen = Vec::new();
    for j in (0..i).rev() {
        let b = grown(bounds(&spots[j]), spots[j].radius, aspect);
        if areas.iter().any(|a| a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]) {
            seen.push(j);
            reads(&spots[j], &mut areas);
        }
    }
    seen.reverse();
    seen
}

/// What a spot's healing depends on: its own shape, source and size, and those of the spots
/// before it that show in it.
pub fn heal_key(spots: &[Spot], i: usize, preview: &Preview) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (preview.width, preview.height, preview.rgb.len()).hash(&mut h);
    for j in seen_by(spots, i, preview.aspect()).into_iter().chain([i]) {
        let s = &spots[j];
        for p in s.points() {
            (p[0].to_bits(), p[1].to_bits()).hash(&mut h);
        }
        (s.sx.to_bits(), s.sy.to_bits(), s.radius.to_bits(), s.feather.to_bits(), s.opacity.to_bits(), s.clone).hash(&mut h);
    }
    h.finish()
}

/// A spot ready to be applied to the small copy of the photo.
pub struct Layer<'a> {
    spot: &'a Spot,
    points: Vec<[f32; 2]>,
    area: Area,
    grid: Option<&'a HealGrid>,
}

impl<'a> Layer<'a> {
    fn new(spot: &'a Spot, grid: Option<&'a HealGrid>, aspect: f32) -> Self {
        Self { spot, points: spot.points().collect(), area: grown(bounds(spot), spot.radius, aspect), grid: grid.filter(|_| !spot.clone) }
    }
}

impl HealGrid {
    /// What the copied source is multiplied by at `t` (as the shader reads it from the atlas).
    fn gain(&self, t: [f32; 2]) -> [f32; 3] {
        let x = ((t[0] - self.origin[0]) / self.step[0]).clamp(0.0, (self.nx - 1) as f32);
        let y = ((t[1] - self.origin[1]) / self.step[1]).clamp(0.0, (self.ny - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.nx - 1), (y0 + 1).min(self.ny - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| self.log[y * self.nx + x];
        let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        std::array::from_fn(|ch| ((a[ch] * (1.0 - fx) + b[ch] * fx) * (1.0 - fy) + (c[ch] * (1.0 - fx) + d[ch] * fx) * fy).exp())
    }
}

impl Preview {
    /// `spots` ready for `retouched`; `grids` are their healing gains, by spot.
    pub fn layers<'a>(&self, spots: &'a [Spot], grids: &'a [Option<HealGrid>]) -> Vec<Layer<'a>> {
        spots.iter().enumerate().map(|(i, s)| Layer::new(s, grids.get(i).and_then(Option::as_ref), self.aspect())).collect()
    }

    /// The photo at `t` with `layers` applied in order, each on top of those before it. The
    /// shader's `raw_at` explains how: change both together.
    pub fn retouched(&self, t: [f32; 2], layers: &[Layer]) -> [f32; 3] {
        let aspect = self.aspect();
        let mut c = [0.0f32; 3];
        let (mut t, mut before, mut share) = (t, layers.len(), [1.0f32; 3]);
        let mut waiting = [([0.0f32; 2], 0usize, [0.0f32; 3]); WAITING];
        let (mut count, mut splits) = (0, 0);
        loop {
            if before == 0 {
                let stored = self.sample(t[0], t[1]);
                for ch in 0..3 {
                    c[ch] += share[ch] * stored[ch];
                }
                if count == 0 {
                    return c;
                }
                count -= 1;
                (t, before, share) = waiting[count];
                continue;
            }
            before -= 1;
            let Layer { spot: s, points, area: b, grid } = &layers[before];
            if t[0] < b[0] || t[1] < b[1] || t[0] > b[2] || t[1] > b[3] {
                continue;
            }
            let dist = path_distance(points, t, aspect) / s.radius;
            if dist >= 1.0 {
                continue;
            }
            let soft = s.feather.max(0.02);
            let x = ((dist - (1.0 - soft)) / soft).clamp(0.0, 1.0);
            let mut mask = (1.0 - x * x * (3.0 - 2.0 * x)) * s.opacity;
            if count == WAITING || splits == SPLITS {
                mask = if mask >= 0.5 { 1.0 } else { 0.0 };
            }
            if mask == 0.0 {
                continue;
            }
            let gain = grid.map_or([1.0; 3], |g| g.gain(t));
            let [dx, dy] = s.offset();
            let source = [t[0] + dx, t[1] + dy];
            let part = std::array::from_fn(|ch| share[ch] * mask * gain[ch]);
            if mask < 0.9995 {
                waiting[count] = (source, before, part);
                count += 1;
                splits += 1;
                share = share.map(|v| v * (1.0 - mask));
            } else {
                (t, share) = (source, part);
            }
        }
    }

    /// Work out spot `i`'s healing gains (see `HealGrid`). `grids`: those of the spots before it,
    /// which it is healed on top of.
    pub fn heal_grid(&self, spots: &[Spot], i: usize, grids: &[Option<HealGrid>]) -> HealGrid {
        let aspect = self.aspect();
        let spot = &spots[i];
        let r = spot.radius;
        let points: Vec<[f32; 2]> = spot.points().collect();
        let layers: Vec<Layer> = seen_by(spots, i, aspect).into_iter().map(|j| Layer::new(&spots[j], grids.get(j).and_then(Option::as_ref), aspect)).collect();
        let area = bounds(spot);
        let (lo, hi) = ([area[0], area[1]], [area[2], area[3]]);
        // Two nodes of margin outside the shape.
        let step = heal_step(spot, area, aspect);
        let margin = r + 2.0 * step;
        let origin = [lo[0] - margin / aspect, lo[1] - margin];
        let nx = ((((hi[0] - lo[0]) * aspect + 2.0 * margin) / step).ceil() as usize + 1).min(HEAL_CELL);
        let ny = ((((hi[1] - lo[1]) + 2.0 * margin) / step).ceil() as usize + 1).min(HEAL_CELL);
        let at = |x: usize, y: usize| [origin[0] + x as f32 * step / aspect, origin[1] + y as f32 * step];
        let [dx, dy] = spot.offset();
        let log = |v: f32| (v.max(0.0) + 0.002).ln();
        // A small average around a point, so single pixels of noise don't set the edge.
        let near = |t: [f32; 2]| {
            let mut sum = [0.0f32; 3];
            let d = 0.5 * step;
            for (ox, oy) in [(0.0, 0.0), (d, 0.0), (-d, 0.0), (0.0, d), (0.0, -d)] {
                let p = self.retouched([t[0] + ox / aspect, t[1] + oy], &layers);
                for ch in 0..3 {
                    sum[ch] += p[ch] / 5.0;
                }
            }
            sum
        };
        let n = nx * ny;
        let mut field = vec![[0.0f32; 3]; n];
        let mut inside = vec![false; n];
        let (mut edge_sum, mut edge_count) = ([0.0f32; 3], 0usize);
        for y in 0..ny {
            for x in 0..nx {
                let t = at(x, y);
                let k = y * nx + x;
                if path_distance(&points, t, aspect) < r {
                    inside[k] = true;
                    continue;
                }
                // Outside: the measured ratio, which fixes the solution at the edge.
                let (target, source) = (near(t), near([t[0] + dx, t[1] + dy]));
                for ch in 0..3 {
                    field[k][ch] = (log(target[ch]) - log(source[ch])).clamp(-1.4, 1.4);
                    edge_sum[ch] += field[k][ch];
                }
                edge_count += 1;
            }
        }
        // Start inside from the edge's average, then relax: each node becomes the average of
        // its four neighbours (over-relaxed to converge quickly).
        let start = edge_sum.map(|v| v / edge_count.max(1) as f32);
        for k in 0..n {
            if inside[k] {
                field[k] = start;
            }
        }
        let size = nx.max(ny) as f32;
        let omega = 2.0 / (1.0 + (std::f32::consts::PI / size).sin());
        let rounds = (3.0 * size) as usize + 20;
        for _ in 0..rounds {
            for y in 1..ny - 1 {
                for x in 1..nx - 1 {
                    let k = y * nx + x;
                    if !inside[k] {
                        continue;
                    }
                    for ch in 0..3 {
                        let mean = 0.25 * (field[k - 1][ch] + field[k + 1][ch] + field[k - nx][ch] + field[k + nx][ch]);
                        field[k][ch] += omega * (mean - field[k][ch]);
                    }
                }
            }
        }
        HealGrid { key: heal_key(spots, i, self), nx, ny, origin, step: [step / aspect, step], log: field }
    }
}

/// Put `spots` into the shader's settings (as many as fit, oldest first). `aspect` is the
/// picture's width / height; `grids` are the Heal spots' gains, in atlas slot `i` for spot
/// `i` (a Heal spot without one is copied as it is).
pub fn fill_uniforms(spots: &[Spot], grids: &[Option<&HealGrid>], aspect: f32, u: &mut crate::pipeline::Uniforms) {
    let mut n = 0;
    let mut used = 0;
    for s in spots.iter().take(MAX_SPOTS) {
        let count = 1 + s.path.len();
        if used + count > MAX_POINTS {
            break;
        }
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for (k, p) in s.points().enumerate() {
            let slot = &mut u.spot_pts[(used + k) / 2];
            let half = if (used + k) % 2 == 0 { 0 } else { 2 };
            slot[half] = p[0];
            slot[half + 1] = p[1];
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let reach = [s.radius / aspect, s.radius];
        u.spot_a[n] = [s.x, s.y, s.sx, s.sy];
        u.spot_b[n] = [s.radius, s.feather, s.opacity, s.clone as u8 as f32];
        let grid = grids.get(n).copied().flatten().filter(|_| !s.clone);
        u.spot_c[n] = [used as f32, count as f32, grid.is_some() as u8 as f32, 0.0];
        if let Some(g) = grid {
            let cell = [(n % HEAL_SLOTS_X) * HEAL_CELL, (n / HEAL_SLOTS_X) * HEAL_CELL];
            u.spot_g[n] = [g.origin[0], g.origin[1], 1.0 / g.step[0], 1.0 / g.step[1]];
            u.spot_t[n] = [(cell[0] as f32 + 0.5) / HEAL_ATLAS as f32, (cell[1] as f32 + 0.5) / HEAL_ATLAS as f32, (g.nx - 1) as f32, (g.ny - 1) as f32];
        }
        u.spot_box[n] = [lo[0] - reach[0], lo[1] - reach[1], hi[0] + reach[0], hi[1] + reach[1]];
        used += count;
        n += 1;
    }
    u.spot_info = [n as f32, 0.0, 0.0, 0.0];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stroke_there_is_no_room_for_is_left_out() {
        let (w, h) = (60usize, 40usize);
        let preview = Preview { width: w, height: h, rgb: vec![0.3; w * h * 3] };
        let brush = Spot { radius: MIN_RADIUS, ..Spot::brush() };
        let line: Vec<[f32; 2]> = (0..100).map(|k| [0.2 + k as f32 * 0.005, 0.5]).collect();
        // Points left for the new one: none, one, two, five.
        for (room, most) in [(0, None), (1, None), (2, Some(2)), (5, Some(5))] {
            let full = Spot { path: vec![[0.1, 0.1]; MAX_POINTS - room - 1], ..Spot::brush() };
            let mut spots = vec![Spot { x: 0.1, y: 0.1, sx: 0.1, sy: 0.3, ..full }];
            let added = add(&mut spots, &line, &brush, &preview, &[None], 1.5);
            assert_eq!(added, most.map(|_| 1), "{room}");
            assert_eq!(full_line(&spots[..1], true).is_some(), most.is_none());
            assert_eq!(full_line(&spots[..1], false).is_some(), room == 0);
            if let Some(most) = most {
                assert!((2..=most).contains(&(1 + spots[1].path.len())));
            }
        }
    }

    fn spot(x: f32, sx: f32, clone: bool) -> Spot {
        Spot { x, y: 0.5, sx, sy: 0.5, path: vec![], radius: 0.1, feather: 0.2, opacity: 1.0, clone }
    }

    /// Plain grey with a dark speck at (0.5, 0.5).
    fn specked() -> Preview {
        let (width, height) = (300, 100);
        let rgb = (0..width * height)
            .flat_map(|i| {
                let (x, y) = ((i % width) as f32 + 0.5, (i / width) as f32 + 0.5);
                [if (x - 150.0).hypot(y - 50.0) < 4.0 { 0.02 } else { 0.4 }; 3]
            })
            .collect();
        Preview { width, height, rgb }
    }

    fn grids(p: &Preview, spots: &[Spot]) -> Vec<Option<HealGrid>> {
        let mut grids = Vec::new();
        for i in 0..spots.len() {
            grids.push((!spots[i].clone).then(|| p.heal_grid(spots, i, &grids)));
        }
        grids
    }

    #[test]
    fn spots_take_from_the_photo_as_the_ones_before_left_it() {
        let p = specked();
        for kinds in 0..8 {
            // The speck is retouched, the next spot takes from there, and the last from that one.
            let spots = [spot(0.5, 0.65, kinds & 1 > 0), spot(0.3, 0.5, kinds & 2 > 0), spot(0.1, 0.3, kinds & 4 > 0)];
            let grids = grids(&p, &spots);
            for x in [0.1, 0.3, 0.5] {
                let c = p.retouched([x, 0.5], &p.layers(&spots, &grids));
                assert!((c[0] - 0.4).abs() < 0.01, "kinds {kinds}, at {x}: {}", c[0]);
            }
            // In another order the speck is still there to be copied.
            let spots = [spots[1].clone(), spots[0].clone()];
            let grids = self::grids(&p, &spots);
            assert!(p.retouched([0.3, 0.5], &p.layers(&spots, &grids))[0] < 0.1);
        }
    }

    #[test]
    fn healing_is_worked_out_again_only_when_a_spot_it_sees_changes() {
        let p = specked();
        let spots = [spot(0.5, 0.65, false), spot(0.3, 0.5, false), spot(0.1, 0.3, false), spot(0.9, 0.8, false)];
        let key = |spots: &[Spot], i| heal_key(spots, i, &p);
        let mut moved = spots.clone();
        moved[0].sx = 0.7;
        assert_ne!(key(&spots, 1), key(&moved, 1));
        assert_ne!(key(&spots, 2), key(&moved, 2), "seen through the spot between");
        assert_eq!(key(&spots, 3), key(&moved, 3));
    }

    #[test]
    fn see_through_spots_down_a_chain_hide_the_speck() {
        let p = specked();
        let mut spots: Vec<Spot> = [(0.5, 0.65), (0.35, 0.5), (0.2, 0.35), (0.1, 0.2)].iter().map(|&(x, sx)| Spot { opacity: 0.8, ..spot(x, sx, false) }).collect();
        let c = p.retouched([0.1, 0.5], &p.layers(&spots, &grids(&p, &spots)));
        // The first lets a fifth of the speck through, and each after it takes four fifths of that.
        assert!(c[0] > 0.33 && c[0] < 0.401, "{}", c[0]);
        spots.iter_mut().for_each(|s| s.opacity = 1.0);
        assert!((p.retouched([0.1, 0.5], &p.layers(&spots, &grids(&p, &spots)))[0] - 0.4).abs() < 0.01);
    }

    #[test]
    fn many_see_through_spots_end() {
        let p = specked();
        let spots: Vec<Spot> = (0..MAX_SPOTS).map(|i| Spot { opacity: 0.5, ..spot(0.5, 0.5 + 0.0005 * i as f32, true) }).collect();
        let c = p.retouched([0.5, 0.4], &p.layers(&spots, &[]));
        assert!(c.iter().all(|v| (0.0..=0.41).contains(v)));
    }

    #[test]
    fn the_shader_has_the_same_limits() {
        let shader = include_str!("shader.wgsl");
        assert!(shader.contains(&format!("const SPOTS_WAITING: i32 = {WAITING};")));
        assert!(shader.contains(&format!("const SPOTS_SPLITS: i32 = {SPLITS};")));
    }
}
