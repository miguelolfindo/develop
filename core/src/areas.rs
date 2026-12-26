//! The areas a mask can have besides brush strokes: a gradient and a round one. How they are
//! stored, what of them is under a finger or pointer, and how dragging changes them, for every app.
//!
//! Points are on the stored picture (0..1 across and down); distances are in picture heights.

/// What a mask's stroke is: painted with a brush, or an area with a shape of its own.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Shape {
    #[default]
    Brush,
    /// Whole on the side of `from`, fading to nothing at `to`.
    Gradient { from: [f32; 2], to: [f32; 2] },
    /// An ellipse: how far it reaches from its middle, across and down before it is turned by
    /// `angle` (radians). `outside`: everything but the ellipse.
    Round { middle: [f32; 2], reach: [f32; 2], angle: f32, outside: bool },
}

/// What a drag takes hold of.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Grip {
    /// The whole area.
    Whole,
    /// The end of a gradient where it is whole, and the one where it has faded.
    From,
    To,
    /// A round area's edge, across and down.
    Across(f32),
    Down(f32),
    Turn,
}

/// The smallest a round area can reach, and the shortest a gradient can be.
const LEAST: f32 = 0.005;
/// How far outside a round area its handle for turning is.
const TURN_GAP: f32 = 0.05;

fn sub(a: [f32; 2], b: [f32; 2], aspect: f32) -> [f32; 2] {
    [(a[0] - b[0]) * aspect, a[1] - b[1]]
}

fn length(v: [f32; 2]) -> f32 {
    v[0].hypot(v[1])
}

/// `v` turned by `angle`.
fn turned(v: [f32; 2], angle: f32) -> [f32; 2] {
    let (s, c) = angle.sin_cos();
    [c * v[0] - s * v[1], s * v[0] + c * v[1]]
}

fn plus(p: [f32; 2], v: [f32; 2], aspect: f32) -> [f32; 2] {
    [p[0] + v[0] / aspect, p[1] + v[1]]
}

impl Shape {
    /// The round area or gradient of a drag from `start` to `now`: a gradient is whole where the
    /// drag began, a round area has its middle there. `even`: a circle, or an angle in steps.
    pub fn drawn(round: bool, start: [f32; 2], now: [f32; 2], aspect: f32, even: bool) -> Shape {
        if !round {
            return Shape::Gradient { from: start, to: start }.dragged(Grip::To, start, now, aspect, even);
        }
        let d = sub(now, start, aspect);
        let r = length(d).max(LEAST);
        let reach = if even { [r, r] } else { [d[0].abs().max(LEAST), d[1].abs().max(LEAST)] };
        Shape::Round { middle: start, reach, angle: 0.0, outside: false }
    }

    /// Too small to have been meant: a click rather than a drag.
    pub fn is_tiny(&self, aspect: f32) -> bool {
        match *self {
            Shape::Brush => false,
            Shape::Gradient { from, to } => length(sub(to, from, aspect)) < 2.0 * LEAST,
            Shape::Round { reach, .. } => reach[0].max(reach[1]) < 2.0 * LEAST,
        }
    }

    /// The handles to draw, and what each is for.
    pub fn handles(&self, aspect: f32) -> Vec<(Grip, [f32; 2])> {
        match *self {
            Shape::Brush => Vec::new(),
            Shape::Gradient { from, to } => vec![(Grip::From, from), (Grip::To, to), (Grip::Whole, [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5])],
            Shape::Round { middle, reach, angle, .. } => {
                let at = |v: [f32; 2]| plus(middle, turned(v, angle), aspect);
                vec![
                    (Grip::Across(1.0), at([reach[0], 0.0])),
                    (Grip::Across(-1.0), at([-reach[0], 0.0])),
                    (Grip::Down(1.0), at([0.0, reach[1]])),
                    (Grip::Down(-1.0), at([0.0, -reach[1]])),
                    (Grip::Turn, at([0.0, -reach[1] - TURN_GAP])),
                    (Grip::Whole, middle),
                ]
            }
        }
    }

    /// What a drag from `t` takes hold of: the nearest handle within `reach`, or the whole area from
    /// inside a round one or from the line between a gradient's ends.
    pub fn grip(&self, t: [f32; 2], aspect: f32, reach: f32) -> Option<Grip> {
        let near = self.handles(aspect).into_iter().map(|(g, p)| (length(sub(t, p, aspect)), g)).filter(|h| h.0 <= reach);
        if let Some((_, g)) = near.min_by(|a, b| a.0.total_cmp(&b.0)) {
            return Some(g);
        }
        match *self {
            Shape::Brush => None,
            Shape::Gradient { from, to } => {
                let (d, p) = (sub(to, from, aspect), sub(t, from, aspect));
                let along = ((p[0] * d[0] + p[1] * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-9)).clamp(0.0, 1.0);
                (length([p[0] - d[0] * along, p[1] - d[1] * along]) <= 0.5 * reach).then_some(Grip::Whole)
            }
            Shape::Round { middle, reach: r, angle, .. } => {
                let v = turned(sub(t, middle, aspect), -angle);
                ((v[0] / r[0]).hypot(v[1] / r[1]) <= 1.0).then_some(Grip::Whole)
            }
        }
    }

    /// The area as it was when the drag began at `start`, now that the drag is at `now`. `even`:
    /// a round area grows alike on all sides; a gradient's angle goes in steps of 15 degrees.
    pub fn dragged(&self, grip: Grip, start: [f32; 2], now: [f32; 2], aspect: f32, even: bool) -> Shape {
        let by = [now[0] - start[0], now[1] - start[1]];
        let moved = |p: [f32; 2]| [p[0] + by[0], p[1] + by[1]];
        match *self {
            Shape::Brush => Shape::Brush,
            Shape::Gradient { from, to } => {
                let end = |still: [f32; 2], end: [f32; 2]| {
                    let v = sub(end, still, aspect);
                    if !even || length(v) < LEAST {
                        return end;
                    }
                    let step = std::f32::consts::PI / 12.0;
                    plus(still, turned([length(v), 0.0], (v[1].atan2(v[0]) / step).round() * step), aspect)
                };
                match grip {
                    Grip::From => Shape::Gradient { from: end(to, moved(from)), to },
                    Grip::To => Shape::Gradient { from, to: end(from, moved(to)) },
                    Grip::Whole => Shape::Gradient { from: moved(from), to: moved(to) },
                    _ => *self,
                }
            }
            Shape::Round { middle, reach, angle, outside } => {
                let was = turned(sub(start, middle, aspect), -angle);
                let is = turned(sub(now, middle, aspect), -angle);
                let grown = |i: usize, side: f32| {
                    let r = (reach[i] + side * (is[i] - was[i])).max(LEAST);
                    if even {
                        let by = r / reach[i];
                        return [(reach[0] * by).max(LEAST), (reach[1] * by).max(LEAST)];
                    }
                    let mut out = reach;
                    out[i] = r;
                    out
                };
                match grip {
                    Grip::Whole => Shape::Round { middle: moved(middle), reach, angle, outside },
                    Grip::Across(side) => Shape::Round { middle, reach: grown(0, side), angle, outside },
                    Grip::Down(side) => Shape::Round { middle, reach: grown(1, side), angle, outside },
                    Grip::Turn => {
                        let turn = is[1].atan2(is[0]) - was[1].atan2(was[0]);
                        Shape::Round { middle, reach, angle: (angle + turn).rem_euclid(std::f32::consts::TAU), outside }
                    }
                    _ => *self,
                }
            }
        }
    }

    /// The lines to draw over the photo: each its points, and how clearly it shows (1: the
    /// outline; less: where it is half, or has faded). For a round area `feather` is its soft edge.
    pub fn lines(&self, feather: f32, aspect: f32) -> Vec<(f32, Vec<[f32; 2]>)> {
        match *self {
            Shape::Brush => Vec::new(),
            Shape::Gradient { from, to } => {
                let d = sub(to, from, aspect);
                if length(d) < 1e-6 {
                    return Vec::new();
                }
                let across = [-d[1] / length(d), d[0] / length(d)];
                let at = |k: f32| plus(from, [d[0] * k, d[1] * k], aspect);
                [(1.0, 0.0), (0.35, 0.5), (0.6, 1.0)].into_iter().map(|(shown, k)| (shown, on_picture(at(k), across, aspect))).filter(|l| l.1.len() > 1).collect()
            }
            Shape::Round { middle, reach, angle, .. } => {
                let ring = |by: f32| -> Vec<[f32; 2]> {
                    (0..=72)
                        .map(|i| {
                            let (s, c) = (i as f32 * std::f32::consts::TAU / 72.0).sin_cos();
                            plus(middle, turned([c * reach[0] * by, s * reach[1] * by], angle), aspect)
                        })
                        .collect()
                };
                let mut out = vec![(1.0, ring(1.0))];
                if feather > 0.0 && feather < 1.0 {
                    out.push((0.35, ring(1.0 - feather)));
                }
                out
            }
        }
    }

    /// As points, for storing among a stroke's points: which kind it is comes first.
    pub(crate) fn to_points(self) -> Option<Vec<[f32; 2]>> {
        match self {
            Shape::Brush => None,
            Shape::Gradient { from, to } => Some(vec![[1.0, 0.0], from, to]),
            Shape::Round { middle, reach, angle, outside } => Some(vec![[2.0, 0.0], middle, reach, [angle, outside as u8 as f32]]),
        }
    }

    pub(crate) fn from_points(p: &[[f32; 2]]) -> Option<Shape> {
        match p {
            [[1.0, _], from, to] => Some(Shape::Gradient { from: *from, to: *to }),
            [[2.0, _], middle, reach, [angle, outside]] => Some(Shape::Round { middle: *middle, reach: reach.map(|r| r.clamp(LEAST, 10.0)), angle: *angle, outside: *outside > 0.5 }),
            _ => None,
        }
    }
}

/// The part of the line through `p` along `v` (length 1, in heights) that is on the picture, in
/// pieces short enough to follow a bent (lens-corrected) picture. Empty when it passes beside it.
fn on_picture(p: [f32; 2], v: [f32; 2], aspect: f32) -> Vec<[f32; 2]> {
    let v = [v[0] / aspect, v[1]];
    let (mut lo, mut hi) = (f32::MIN, f32::MAX);
    for i in 0..2 {
        if v[i].abs() < 1e-6 {
            if !(0.0..=1.0).contains(&p[i]) {
                return Vec::new();
            }
            continue;
        }
        let (a, b) = (-p[i] / v[i], (1.0 - p[i]) / v[i]);
        (lo, hi) = (lo.max(a.min(b)), hi.min(a.max(b)));
    }
    if lo >= hi {
        return Vec::new();
    }
    (0..=24).map(|k| lo + (hi - lo) * k as f32 / 24.0).map(|t| [p[0] + v[0] * t, p[1] + v[1] * t]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
    }

    #[test]
    fn a_handle_goes_where_it_is_dragged() {
        let aspect = 1.5;
        let shapes = [Shape::Gradient { from: [0.2, 0.1], to: [0.3, 0.6] }, Shape::Round { middle: [0.5, 0.5], reach: [0.2, 0.1], angle: 0.4, outside: false }];
        for shape in shapes {
            for (grip, at) in shape.handles(aspect) {
                assert_eq!(shape.grip(at, aspect, 0.01), Some(grip));
                // Along the handle's own direction, so that it can follow exactly.
                let middle = shape.handles(aspect).last().unwrap().1;
                let to = if grip == Grip::Whole { [at[0] + 0.1, at[1]] } else { [middle[0] + (at[0] - middle[0]) * 1.3, middle[1] + (at[1] - middle[1]) * 1.3] };
                let new = shape.dragged(grip, at, to, aspect, false);
                if grip != Grip::Turn {
                    assert!(new.handles(aspect).iter().any(|h| h.0 == grip && near(h.1, to)), "{grip:?} {new:?}");
                }
                assert_eq!(shape.dragged(grip, at, at, aspect, false).handles(aspect).len(), shape.handles(aspect).len());
            }
        }
    }

    #[test]
    fn turning_follows_the_pointer() {
        let shape = Shape::Round { middle: [0.5, 0.5], reach: [0.2, 0.1], angle: 0.0, outside: false };
        // From above the middle to its right: a quarter turn.
        let Shape::Round { angle, .. } = shape.dragged(Grip::Turn, [0.5, 0.35], [0.6, 0.5], 1.5, false) else { panic!() };
        assert!((angle - std::f32::consts::FRAC_PI_2).abs() < 1e-4, "{angle}");
    }

    #[test]
    fn drawing_and_even_steps() {
        assert_eq!(Shape::drawn(true, [0.5, 0.5], [0.7, 0.6], 1.5, false), Shape::Round { middle: [0.5, 0.5], reach: [(0.7f32 - 0.5) * 1.5, 0.6f32 - 0.5], angle: 0.0, outside: false });
        let Shape::Round { reach, .. } = Shape::drawn(true, [0.5, 0.5], [0.7, 0.6], 1.5, true) else { panic!() };
        assert_eq!(reach[0], reach[1]);
        assert!(Shape::drawn(false, [0.5, 0.5], [0.501, 0.5], 1.5, false).is_tiny(1.5));
        // Nearly level becomes level.
        let level = Shape::Gradient { from: [0.2, 0.5], to: [0.4, 0.5] }.dragged(Grip::To, [0.4, 0.5], [0.6, 0.52], 1.5, true);
        let Shape::Gradient { to, .. } = level else { panic!() };
        assert!((to[1] - 0.5).abs() < 1e-5, "{level:?}");
    }

    #[test]
    fn lines_stay_on_the_picture() {
        let g = Shape::Gradient { from: [0.2, 0.1], to: [0.3, 0.6] };
        let lines = g.lines(0.5, 1.5);
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().flat_map(|l| &l.1).flatten().all(|v| (-1e-4..=1.0001).contains(v)));
        // An end off the picture shows no line there.
        assert_eq!(Shape::Gradient { from: [0.5, -0.5], to: [0.5, 0.5] }.lines(0.5, 1.5).len(), 2);
    }
}
