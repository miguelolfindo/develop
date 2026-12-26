//! Heal and Clone spots as an edit stores them. A spot is stored as settings, never as pixels.
//! Choosing a source and healing are in the engine's `spots`.

/// The most spots a photo can have, and the most stroke points all of them together can have
/// (the shader's uniform arrays hold this many).
pub const MAX_SPOTS: usize = 64;
pub const MAX_POINTS: usize = 1024;
/// The most points one stroke keeps (longer strokes are thinned out).
pub const STROKE_POINTS: usize = 192;
/// The smallest and biggest a spot can be: its radius as a fraction of the picture's height.
pub const MIN_RADIUS: f32 = 0.002;
pub const MAX_RADIUS: f32 = 0.2;

#[derive(Clone, PartialEq, Debug)]
pub struct Spot {
    /// The target's first point and the matching point of the source, in texture coordinates.
    pub x: f32,
    pub y: f32,
    pub sx: f32,
    pub sy: f32,
    /// The rest of a painted stroke (empty for a circle).
    pub path: Vec<[f32; 2]>,
    /// Brush radius as a fraction of the picture's height.
    pub radius: f32,
    /// Soft edge, as a fraction of the radius (0 hard, 1 soft all the way in).
    pub feather: f32,
    /// 0..1.
    pub opacity: f32,
    /// Copy the source as it is instead of healing it into the surroundings.
    pub clone: bool,
}

impl Spot {
    /// The brush new spots are made with, until someone changes it.
    pub fn brush() -> Self {
        Self { x: 0.0, y: 0.0, sx: 0.0, sy: 0.0, path: Vec::new(), radius: 0.012, feather: 0.5, opacity: 1.0, clone: false }
    }

    /// The target's points: the first, then the rest of the stroke.
    pub fn points(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        std::iter::once([self.x, self.y]).chain(self.path.iter().copied())
    }

    /// Where the source is relative to the target.
    pub fn offset(&self) -> [f32; 2] {
        [self.sx - self.x, self.sy - self.y]
    }

    /// Move the target (the source stays where it is).
    pub fn move_target(&mut self, x: f32, y: f32) {
        let (dx, dy) = (x - self.x, y - self.y);
        self.x = x;
        self.y = y;
        for p in &mut self.path {
            p[0] += dx;
            p[1] += dy;
        }
    }

    /// Distance from `t` to the target's centre line, in picture heights (`aspect` is the
    /// picture's width / height).
    pub fn distance(&self, t: [f32; 2], aspect: f32) -> f32 {
        path_distance(&self.points().collect::<Vec<_>>(), t, aspect)
    }

    /// The same for the source.
    pub fn source_distance(&self, t: [f32; 2], aspect: f32) -> f32 {
        let [dx, dy] = self.offset();
        self.distance([t[0] - dx, t[1] - dy], aspect)
    }
}

/// How many more points a photo with these spots has room for (a circle is one point).
pub fn room(spots: &[Spot]) -> usize {
    MAX_POINTS.saturating_sub(spots.iter().map(|s| 1 + s.path.len()).sum::<usize>())
}

/// Why no more can be added, for the person to read; None when there is room. `stroke`: for a
/// painted one, which needs more room than a circle.
pub fn full_line(spots: &[Spot], stroke: bool) -> Option<String> {
    let room = room(spots);
    if spots.len() >= MAX_SPOTS {
        Some(format!("This photo has {MAX_SPOTS} spots, the most it can have. Delete one to add another."))
    } else if room == 0 {
        Some("The painted spots leave no room for another. Delete one first.".into())
    } else if stroke && room < 2 {
        Some("The painted spots leave no room for another painted one. A single tap or click still works.".into())
    } else {
        None
    }
}

/// Which spot is under `t` (texture coordinates): the spot, and whether it is the source. The
/// selected spot is looked at first, then the newest. `reach` is for a finger, which can't be put
/// exactly on a small spot (0 for a pointer): with nothing right under it, the nearest outline
/// within `reach` picture heights counts. Only the selected spot's source shows, so only that one
/// counts then.
pub fn hit(spots: &[Spot], selected: Option<usize>, t: [f32; 2], aspect: f32, reach: f32) -> Option<(usize, bool)> {
    let order = selected.into_iter().chain((0..spots.len()).rev());
    for i in order.clone() {
        let Some(s) = spots.get(i) else { continue };
        if s.distance(t, aspect) <= s.radius {
            return Some((i, false));
        }
        if s.source_distance(t, aspect) <= s.radius {
            return Some((i, true));
        }
    }
    let mut best = (reach, None);
    for i in order {
        let Some(s) = spots.get(i) else { continue };
        let target = (s.distance(t, aspect) - s.radius, false);
        let source = (selected == Some(i)).then(|| (s.source_distance(t, aspect) - s.radius, true));
        for (d, is_source) in std::iter::once(target).chain(source) {
            if d < best.0 {
                best = (d, Some((i, is_source)));
            }
        }
    }
    best.1
}

/// Go on with a stroke being painted with a brush of `radius`: `t` is kept once it is far enough
/// from the last point kept.
pub fn paint_on(path: &mut Vec<[f32; 2]>, t: [f32; 2], radius: f32, aspect: f32) {
    let t = [t[0].clamp(0.0, 1.0), t[1].clamp(0.0, 1.0)];
    let last = *path.last().unwrap_or(&t);
    if ((t[0] - last[0]) * aspect).hypot(t[1] - last[1]) >= 0.1 * radius {
        path.push(t);
    }
}

/// Distance from `t` to the polyline through `points`, in picture heights.
pub fn path_distance(points: &[[f32; 2]], t: [f32; 2], aspect: f32) -> f32 {
    let scaled = |p: [f32; 2]| [(p[0] - t[0]) * aspect, p[1] - t[1]];
    let Some(&first) = points.first() else { return f32::MAX };
    let mut a = scaled(first);
    let mut best = a[0].hypot(a[1]);
    for &p in &points[1..] {
        let b = scaled(p);
        let ba = [b[0] - a[0], b[1] - a[1]];
        let h = (-(a[0] * ba[0] + a[1] * ba[1]) / (ba[0] * ba[0] + ba[1] * ba[1]).max(1e-12)).clamp(0.0, 1.0);
        best = best.min((a[0] + ba[0] * h).hypot(a[1] + ba[1] * h));
        a = b;
    }
    best
}

/// The spots as one sidecar field: `x,y,sx,sy,radius,feather,opacity,mode[,px,py...];...`,
/// where a stroke's other points follow as pairs (earlier versions read the first eight
/// numbers, so they see a stroke as a circle at its start).
pub fn to_field(spots: &[Spot]) -> String {
    spots
        .iter()
        .map(|s| {
            let mut item = format!("{:.6},{:.6},{:.6},{:.6},{:.6},{:.3},{:.3},{}", s.x, s.y, s.sx, s.sy, s.radius, s.feather, s.opacity, s.clone as u8);
            for p in &s.path {
                item.push_str(&format!(",{:.6},{:.6}", p[0], p[1]));
            }
            item
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Read what `to_field` wrote, skipping anything malformed.
pub fn from_field(text: &str) -> Vec<Spot> {
    text.split(';')
        .filter_map(|item| {
            let v: Vec<f32> = item.split(',').map(|n| n.trim().parse::<f32>().ok().filter(|v| v.is_finite())).collect::<Option<Vec<_>>>()?;
            if v.len() < 8 {
                return None;
            }
            let at = |v: f32| v.clamp(-0.5, 1.5);
            Some(Spot {
                x: at(v[0]),
                y: at(v[1]),
                sx: at(v[2]),
                sy: at(v[3]),
                path: v[8..].chunks_exact(2).map(|p| [at(p[0]), at(p[1])]).take(STROKE_POINTS).collect(),
                radius: v[4].clamp(0.0005, 0.5),
                feather: v[5].clamp(0.0, 1.0),
                opacity: v[6].clamp(0.0, 1.0),
                clone: v[7] > 0.5,
            })
        })
        .take(MAX_SPOTS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_finds_a_small_spot_and_a_pointer_only_what_is_under_it() {
        let at = |x: f32, sx: f32| Spot { x, y: 0.5, sx, sy: 0.5, radius: 0.01, ..Spot::brush() };
        let spots = [at(0.2, 0.4), at(0.24, 0.6)];
        let hit = |x: f32, selected, reach| hit(&spots, selected, [x, 0.5], 1.0, reach);
        assert_eq!(hit(0.205, None, 0.0), Some((0, false)));
        assert_eq!(hit(0.402, None, 0.0), Some((0, true)));
        assert_eq!(hit(0.218, None, 0.0), None);
        assert_eq!(hit(0.218, None, 0.03), Some((0, false)), "the nearest");
        assert_eq!(hit(0.223, None, 0.03), Some((1, false)));
        assert_eq!(hit(0.42, None, 0.03), None, "a source that doesn't show");
        assert_eq!(hit(0.42, Some(0), 0.03), Some((0, true)));
        assert_eq!(hit(0.9, Some(7), 0.03), None);
    }

    #[test]
    fn a_stroke_keeps_points_a_little_apart_and_inside() {
        let mut path = vec![[0.5, 0.5]];
        paint_on(&mut path, [0.5004, 0.5], 0.01, 1.0);
        assert_eq!(path.len(), 1);
        paint_on(&mut path, [0.52, 1.4], 0.01, 1.0);
        assert_eq!(path[1], [0.52, 1.0]);
    }

    #[test]
    fn field_round_trip() {
        let spots = vec![
            Spot { x: 0.25, y: 0.5, sx: 0.3, sy: 0.55, path: Vec::new(), radius: 0.012, feather: 0.5, opacity: 1.0, clone: false },
            Spot { x: 0.75, y: 0.1, sx: 0.7, sy: 0.12, path: vec![[0.8, 0.15], [0.85, 0.2]], radius: 0.05, feather: 0.0, opacity: 0.4, clone: true },
        ];
        let back = from_field(&to_field(&spots));
        assert_eq!(back.len(), 2);
        for (a, b) in spots.iter().zip(&back) {
            assert!((a.x - b.x).abs() < 1e-5 && (a.sy - b.sy).abs() < 1e-5 && (a.radius - b.radius).abs() < 1e-5);
            assert_eq!(a.clone, b.clone);
            assert_eq!(a.path.len(), b.path.len());
        }
        assert!(from_field("").is_empty());
        assert!(from_field("1,2,x").is_empty());
    }
}
