//! Heal and Clone spots as an edit stores them. A spot is stored as settings, never as pixels.
//! Choosing a source and healing are in the engine's `spots`.

/// The most spots a photo can have, and the most stroke points all of them together can have
/// (the shader's uniform arrays hold this many).
pub const MAX_SPOTS: usize = 64;
pub const MAX_POINTS: usize = 1024;
/// The most points one stroke keeps (longer strokes are thinned out).
pub const STROKE_POINTS: usize = 192;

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
