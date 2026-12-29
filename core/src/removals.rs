//! What someone removed from a photo with Remove: the strokes painted over it, and the pictures
//! that fill the place. The pictures themselves are files of their own, named by their content
//! (made and placed by the engine's `remove`): the same network can give slightly different ones
//! on another device, so a fill is made once and kept.

/// The most things removed from one photo, and the most strokes and points one of them keeps.
pub const MAX_REMOVALS: usize = 64;
pub const MAX_STROKES: usize = 64;
pub const MAX_POINTS: usize = 2000;
/// The brush: its radius as a fraction of the picture's height.
pub const MIN_RADIUS: f32 = 0.002;
pub const MAX_RADIUS: f32 = 0.2;
pub const START_RADIUS: f32 = 0.02;

/// One stroke of the brush, in texture coordinates (as spots.rs).
#[derive(Clone, PartialEq, Debug)]
pub struct Stroke {
    pub points: Vec<[f32; 2]>,
    /// As a fraction of the picture's height.
    pub radius: f32,
    /// Takes away from what the strokes before it marked.
    pub erase: bool,
}

impl Stroke {
    pub fn new(point: [f32; 2], radius: f32, erase: bool) -> Self {
        Self { points: vec![point.map(as_kept)], radius: as_kept(radius), erase }
    }

    pub fn add(&mut self, point: [f32; 2]) {
        if self.points.len() < MAX_POINTS {
            self.points.push(point.map(|v| as_kept(v.clamp(-0.5, 1.5))));
        }
    }
}

/// A number as `to_field` writes it, so that an edit reads back exactly as it was made.
fn as_kept(v: f32) -> f32 {
    ((v as f64 * 1e6).round() / 1e6) as f32
}

/// The two ways of filling a place.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Way {
    /// By the network trained for it.
    #[default]
    Network,
    /// From many small pieces of the photo around it.
    Pieces,
}

impl Way {
    pub fn other(self) -> Self {
        match self {
            Way::Network => Way::Pieces,
            Way::Pieces => Way::Network,
        }
    }
}

/// One thing removed.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Removal {
    pub strokes: Vec<Stroke>,
    /// The way that shows.
    pub way: Way,
    /// The name of each way's picture, by `Way`; empty when it wasn't made.
    pub fills: [String; 2],
}

impl Removal {
    /// The name of the picture that shows.
    pub fn fill(&self) -> &str {
        &self.fills[self.way as usize]
    }
}

/// How far inside what the strokes mark `t` is, 0 (outside) to 1: each stroke `grow` picture heights
/// wider than painted (an erasing one as much narrower), with an edge `soft` picture heights wide.
pub fn cover(strokes: &[Stroke], t: [f32; 2], aspect: f32, grow: f32, soft: f32) -> f32 {
    let mut out = 0.0f32;
    for s in strokes {
        let radius = if s.erase { s.radius - grow } else { s.radius + grow };
        let inside = ((radius - crate::spots::path_distance(&s.points, t, aspect)) / soft.max(1e-6) + 0.5).clamp(0.0, 1.0);
        out = if s.erase { out.min(1.0 - inside) } else { out.max(inside) };
    }
    out
}

/// The box around the strokes that mark, in texture coordinates (x0, y0, x1, y1; it can reach past
/// the picture). None when nothing is marked.
pub fn bounds(strokes: &[Stroke], aspect: f32) -> Option<[f32; 4]> {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for s in strokes.iter().filter(|s| !s.erase) {
        let (rx, ry) = (s.radius / aspect, s.radius);
        for p in &s.points {
            b = [b[0].min(p[0] - rx), b[1].min(p[1] - ry), b[2].max(p[0] + rx), b[3].max(p[1] + ry)];
        }
    }
    (b[0] < b[2]).then_some(b)
}

/// A fill's name is used as a file name: letters, digits and dashes only.
pub fn is_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 80 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// As one field: `way,network's fill,pieces' fill|erase,radius,x,y,x,y...|...;...`
pub fn to_field(removals: &[Removal]) -> String {
    let one = |r: &Removal| {
        let mut item = format!("{},{},{}", r.way as u8, r.fills[0], r.fills[1]);
        for s in &r.strokes {
            item += &format!("|{},{:.6}", s.erase as u8, s.radius);
            for p in &s.points {
                item += &format!(",{:.6},{:.6}", p[0], p[1]);
            }
        }
        item
    };
    removals.iter().map(one).collect::<Vec<_>>().join(";")
}

/// Read what `to_field` wrote, leaving out anything malformed.
pub fn from_field(text: &str) -> Vec<Removal> {
    let stroke = |s: &str| -> Option<Stroke> {
        let v: Vec<f32> = s.split(',').map(|n| n.trim().parse::<f32>().ok().filter(|v| v.is_finite())).collect::<Option<Vec<_>>>()?;
        let points: Vec<[f32; 2]> = v.get(2..)?.chunks_exact(2).take(MAX_POINTS).map(|p| [p[0].clamp(-0.5, 1.5), p[1].clamp(-0.5, 1.5)]).collect();
        (!points.is_empty()).then(|| Stroke { points, radius: v[1].clamp(0.0005, 0.5), erase: v[0] > 0.5 })
    };
    let one = |item: &str| -> Option<Removal> {
        let mut parts = item.split('|');
        let head: Vec<&str> = parts.next()?.split(',').map(str::trim).collect();
        let [way, network, pieces] = head[..] else { return None };
        let way = match way {
            "0" => Way::Network,
            "1" => Way::Pieces,
            _ => return None,
        };
        let name = |n: &str| if is_name(n) { n.to_owned() } else { String::new() };
        let r = Removal { strokes: parts.take(MAX_STROKES).filter_map(stroke).collect(), way, fills: [name(network), name(pieces)] };
        (!r.strokes.is_empty() && !r.fill().is_empty()).then_some(r)
    };
    text.split(';').filter_map(one).take(MAX_REMOVALS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(erase: bool, radius: f32, points: &[[f32; 2]]) -> Stroke {
        Stroke { points: points.to_vec(), radius, erase }
    }

    #[test]
    fn a_field_reads_back_the_same() {
        let all = vec![
            Removal { strokes: vec![line(false, 0.05, &[[0.25, 0.5], [0.3, 0.5]]), line(true, 0.01, &[[0.3, 0.5]])], way: Way::Pieces, fills: ["ab12".into(), "cd-34".into()] },
            Removal { strokes: vec![line(false, 0.02, &[[0.75, 0.25]])], way: Way::Network, fills: ["ef".into(), String::new()] },
        ];
        assert_eq!(from_field(&to_field(&all)), all);
        assert!(from_field("").is_empty());
        // No strokes, no picture for the way that shows, or a name that would leave the folder.
        for bad in ["0,ab,", "1,ab,|0,0.1,0.5,0.5", "0,../ab,|0,0.1,0.5,0.5", "7,ab,|0,0.1,0.5,0.5", "0,ab,|0,0.1", "x"] {
            assert!(from_field(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn a_stroke_reads_back_exactly_as_it_was_painted() {
        let mut s = Stroke::new([0.456_140_34, 0.648_690_7], 0.020_000_123, false);
        (0..2 * MAX_POINTS).for_each(|i| s.add([i as f32 / 4321.0, 1.0 / (i + 1) as f32]));
        assert_eq!(s.points.len(), MAX_POINTS);
        let r = vec![Removal { strokes: vec![s], way: Way::Network, fills: ["ab".into(), String::new()] }];
        assert_eq!(from_field(&to_field(&r)), r);
    }

    #[test]
    fn erasing_takes_away_only_from_what_was_painted_before() {
        let (paint, erase) = (line(false, 0.1, &[[0.5, 0.5]]), line(true, 0.1, &[[0.6, 0.5]]));
        let at = |s: &[Stroke], x: f32| cover(s, [x, 0.5], 1.0, 0.0, 0.0);
        assert_eq!((at(&[paint.clone()], 0.55), at(&[paint.clone()], 0.65)), (1.0, 0.0));
        assert_eq!((at(&[paint.clone(), erase.clone()], 0.55), at(&[paint.clone(), erase.clone()], 0.45)), (0.0, 1.0));
        assert_eq!(at(&[erase.clone(), paint.clone()], 0.55), 1.0);
        assert_eq!(bounds(&[erase], 1.5), None);
        let b = bounds(&[paint], 2.0).unwrap();
        assert!((b[0] - 0.45).abs() < 1e-6 && (b[1] - 0.4).abs() < 1e-6);
    }
}
