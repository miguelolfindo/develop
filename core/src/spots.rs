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

/// Which spot is under a pointer at `t` (texture coordinates): the spot, and whether it is the
/// source. The selected spot is looked at first, then the newest.
pub fn hit(spots: &[Spot], selected: Option<usize>, t: [f32; 2], aspect: f32) -> Option<(usize, bool)> {
    for i in selected.into_iter().chain((0..spots.len()).rev()) {
        let Some(s) = spots.get(i) else { continue };
        if s.distance(t, aspect) <= s.radius {
            return Some((i, false));
        }
        if s.source_distance(t, aspect) <= s.radius {
            return Some((i, true));
        }
    }
    None
}

/// What a finger at `t` means, which can't be put exactly on a small spot: what a drag from there
/// moves (None: it paints), and what a tap there is on (None: it adds a spot). Each is a spot and
/// whether it is the source; only the selected spot's source shows, so only that one counts.
/// A spot right under the finger comes first. Beside one, a drag takes only the selected spot,
/// within `reach` picture heights, and a tap the nearest within half of it: so there is room to
/// heal and paint next to spots.
#[allow(clippy::type_complexity)]
pub fn touched(spots: &[Spot], selected: Option<usize>, t: [f32; 2], aspect: f32, reach: f32) -> (Option<(usize, bool)>, Option<(usize, bool)>) {
    let selected = selected.filter(|&i| i < spots.len());
    // How far outside each outline that shows the finger is: the selected spot's, then the newest's.
    let all: Vec<(f32, usize, bool)> = selected
        .into_iter()
        .flat_map(|i| [(spots[i].distance(t, aspect), i, false), (spots[i].source_distance(t, aspect), i, true)])
        .chain((0..spots.len()).rev().filter(|&i| Some(i) != selected).map(|i| (spots[i].distance(t, aspect), i, false)))
        .map(|(d, i, source)| (d - spots[i].radius, i, source))
        .collect();
    let on = all.iter().find(|a| a.0 <= 0.0).map(|a| (a.1, a.2));
    let nearest = |reach: f32, only: Option<usize>| {
        let near = all.iter().filter(|a| a.0 <= reach && (only.is_none() || only == Some(a.1)));
        near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|a| (a.1, a.2))
    };
    (on.or_else(|| nearest(reach, Some(selected?))), on.or_else(|| nearest(0.5 * reach, None)))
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
    fn a_finger_finds_small_spots_and_can_work_beside_them() {
        let at = |x: f32, sx: f32| Spot { x, y: 0.5, sx, sy: 0.5, radius: 0.01, ..Spot::brush() };
        // Two close together, copying from 0.4 and 0.6.
        let spots = [at(0.2, 0.4), at(0.26, 0.6)];
        assert_eq!(hit(&spots, None, [0.402, 0.5], 1.0), Some((0, true)));
        assert_eq!(hit(&spots, None, [0.22, 0.5], 1.0), None);
        let touched = |x: f32, selected| touched(&spots, selected, [x, 0.5], 1.0, 0.04);
        let (first, second, source) = (Some((0, false)), Some((1, false)), Some((0, true)));
        // Right on one.
        assert_eq!(touched(0.205, None), (first, first));
        assert_eq!(touched(0.255, Some(0)), (second, second));
        // Beside one that isn't selected: a tap finds it, a drag paints.
        assert_eq!(touched(0.175, None), (None, first));
        // Between the two, nearer the other one: a drag still moves the selected one.
        assert_eq!(touched(0.235, Some(0)), (first, second));
        assert_eq!(touched(0.235, None), (None, second));
        // Further than half the reach: a tap adds a spot, a drag moves the selected one.
        assert_eq!(touched(0.165, Some(0)), (first, None));
        assert_eq!(touched(0.14, Some(0)), (None, None));
        // The place copied from counts only when it shows.
        assert_eq!(touched(0.402, None), (None, None));
        assert_eq!(touched(0.402, Some(0)), (source, source));
        assert_eq!(touched(0.435, Some(0)), (source, None));
        assert_eq!(touched(0.9, Some(7)), (None, None));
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
