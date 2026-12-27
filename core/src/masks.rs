//! Masks as an edit stores them: slider values and the brush strokes that make each one, never
//! pixels. Drawing them is in the engine's `masks`.

pub use crate::areas::{Grip, Shape};

/// The smallest and biggest a mask's brush can be: its radius as a fraction of the picture's height.
pub const MIN_RADIUS: f32 = 0.003;
pub const MAX_RADIUS: f32 = 0.3;

/// How much one stroke paints in when dodging and burning.
const GENTLE_FLOW: f32 = 0.2;

/// The most masks a photo can have (the shader's texture has this many layers).
pub const MAX_MASKS: usize = 8;

/// The sliders a mask has, in the order stored: name, range, step, unit.
pub const SLIDERS: [(&str, f32, f32, &str); 12] = [
    ("Temp", -100.0, 100.0, ""),
    ("Tint", -100.0, 100.0, ""),
    ("Exposure", -4.0, 4.0, " EV"),
    ("Contrast", -100.0, 100.0, ""),
    ("Highlights", -100.0, 100.0, ""),
    ("Shadows", -100.0, 100.0, ""),
    ("Whites", -100.0, 100.0, ""),
    ("Blacks", -100.0, 100.0, ""),
    ("Texture", -100.0, 100.0, ""),
    ("Clarity", -100.0, 100.0, ""),
    ("Dehaze", -100.0, 100.0, ""),
    ("Saturation", -100.0, 100.0, ""),
];
pub const LOCAL: usize = SLIDERS.len();
pub const TEMP: usize = 0;
pub const TINT: usize = 1;
pub const EXPOSURE: usize = 2;
pub const CONTRAST: usize = 3;

/// One brush stroke, or an area with a shape of its own.
#[derive(Clone, PartialEq, Debug)]
pub struct Stroke {
    pub points: Vec<[f32; 2]>,
    /// Brush radius as a fraction of the picture's height.
    pub radius: f32,
    /// Soft edge, as a fraction of the radius (0 hard, 1 soft all the way in).
    pub feather: f32,
    /// How much one stroke paints in (or takes out), 0..1.
    pub flow: f32,
    pub erase: bool,
    /// Follow edges (Auto Mask).
    pub auto: bool,
    /// Not a brush: `points`, `radius`, `flow` and `auto` then mean nothing.
    pub shape: Shape,
}

impl Stroke {
    /// The brush, until someone changes it.
    pub fn brush() -> Self {
        Self { points: Vec::new(), radius: 0.05, feather: 0.6, flow: 1.0, erase: false, auto: false, shape: Shape::Brush }
    }

    pub fn area(shape: Shape, feather: f32, erase: bool) -> Self {
        Self { feather, erase, shape, ..Self::brush() }
    }

    /// What it is called in the list.
    pub fn title(&self) -> &'static str {
        match (self.shape, self.erase) {
            (Shape::Brush, _) => "Brush",
            (Shape::Gradient { .. }, false) => "Gradient",
            (Shape::Gradient { .. }, true) => "Gradient (erases)",
            (Shape::Round { .. }, false) => "Round",
            (Shape::Round { .. }, true) => "Round (erases)",
        }
    }

    /// For dodging and burning: soft, and a fifth at a time, so that going over a place again
    /// makes it stronger.
    pub fn gentle(self) -> Self {
        Self { feather: 1.0, flow: GENTLE_FLOW, erase: false, auto: false, ..self }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Mask {
    pub name: String,
    /// Shown and applied (the eye in the list).
    pub on: bool,
    pub values: [f32; LOCAL],
    pub strokes: Vec<Stroke>,
}

impl Mask {
    pub fn new(name: String) -> Self {
        Self { name, on: true, values: [0.0; LOCAL], strokes: Vec::new() }
    }

    /// The ready-made masks for making parts lighter (`up`) or darker.
    pub fn dodge(up: bool, masks: &[Mask]) -> Self {
        let mut m = Self::new(free_name(if up { "Dodge" } else { "Burn" }, masks));
        m.values[EXPOSURE] = if up { 1.0 } else { -1.0 };
        m
    }

    /// Painted softly and a little at a time, as for dodging and burning, or ready to be: for the
    /// brush to go on that way when the mask is selected again.
    pub fn is_gentle(&self) -> bool {
        match self.strokes.iter().rev().find(|s| s.shape == Shape::Brush && !s.erase) {
            Some(s) => s.flow <= GENTLE_FLOW + 0.001,
            None => self.strokes.is_empty() && self.values.iter().enumerate().all(|(k, v)| (k == EXPOSURE) == (*v != 0.0)),
        }
    }

    /// True when it changes nothing (no strokes painted in, or every slider at 0).
    pub fn is_idle(&self) -> bool {
        !self.on || self.values.iter().all(|v| v.abs() < 1e-4) || !self.strokes.iter().any(|s| !s.erase)
    }
}

/// A name for a new mask: "Mask 1", "Mask 2"... the first not taken.
pub fn next_name(masks: &[Mask]) -> String {
    (1..).map(|n| format!("Mask {n}")).find(|n| !masks.iter().any(|m| &m.name == n)).unwrap_or_default()
}

/// The most the masks may take up in an edit file, in characters. An edit is kept more than once in its
/// file (its versions), and a server takes files of up to a million.
const MOST_PAINTED: usize = 200_000;

/// Why nothing more can be painted, in words for the person; none while there is room. `field`: the
/// masks as stored.
pub fn full_line(field: &str) -> Option<String> {
    (field.len() > MOST_PAINTED).then(|| "The painted masks leave no room for more. Delete one, or paint with a bigger brush.".into())
}

/// Why there can't be another mask.
pub fn no_more_line(masks: &[Mask]) -> Option<String> {
    (masks.len() >= MAX_MASKS).then(|| format!("This photo has {MAX_MASKS} masks, the most it can have. Delete one to add another."))
}

/// The most points one stroke has: minutes of painting without letting go.
const MOST_POINTS: usize = 10_000;

/// Go on with a stroke: `t` is kept once it is far enough from the last point kept.
pub fn paint_on(stroke: &mut Stroke, t: [f32; 2], aspect: f32) {
    if stroke.points.len() < MOST_POINTS {
        crate::spots::paint_on(&mut stroke.points, t, stroke.radius, aspect);
    }
}

/// Where a new area goes.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Where {
    /// A mask of its own.
    #[default]
    NewMask,
    /// The selected mask: added to it, or taken out of it.
    Add,
    Erase,
}

/// Where a new area really goes, whatever was chosen: an empty selected mask takes it (erasing
/// there would do nothing, so it adds), and so does the selected one when there is no room for
/// another mask.
pub fn goes(list: &[Mask], selected: Option<usize>, into: Where) -> Where {
    match selected.and_then(|i| list.get(i)) {
        None => Where::NewMask,
        Some(m) if m.strokes.is_empty() || (into == Where::NewMask && list.len() >= MAX_MASKS) => Where::Add,
        Some(_) => into,
    }
}

/// The mask a new area goes into (see `goes`), made when it needs one of its own: which it is,
/// whether it was made, and whether the area erases. None when none is selected and there is no
/// room for another.
pub fn receiving(list: &mut Vec<Mask>, selected: Option<usize>, into: Where) -> Option<(usize, bool, bool)> {
    match (goes(list, selected, into), selected) {
        (Where::Add, Some(i)) => Some((i, false, false)),
        (Where::Erase, Some(i)) => Some((i, false, true)),
        _ if list.len() >= MAX_MASKS => None,
        _ => {
            list.push(Mask::new(next_name(list)));
            Some((list.len() - 1, true, false))
        }
    }
}

/// `name` when no mask has it, else "`name` 2", "`name` 3"...
pub fn free_name(name: &str, masks: &[Mask]) -> String {
    std::iter::once(name.to_owned()).chain((2..).map(|n| format!("{name} {n}"))).find(|n| !masks.iter().any(|m| &m.name == n)).unwrap_or_default()
}

/// Names may not hold the characters the stored form uses.
fn clean(name: &str) -> String {
    let s: String = name.chars().filter(|c| !matches!(c, ';' | '|' | '/' | ',' | '\t' | '\n' | '\r')).collect();
    let s = s.trim();
    if s.is_empty() { "Mask".to_owned() } else { s.chars().take(40).collect() }
}

/// The stored form, one field of a settings line: masks separated by `;`, each
/// `name|on|values|strokes`, values separated by `,`, strokes by `/`, each stroke
/// `radius,feather,flow,erase,auto,x,y,x,y...`.
///
/// An area with a shape is written as a stroke that paints nothing: the smallest brush, no flow,
/// erasing, with the shape's numbers as its points (`x` of the first says which shape, `y` 1 when
/// the area erases). A Develop from before there were areas leaves them out of the picture, but
/// keeps them as they are when it saves.
pub fn to_field(masks: &[Mask]) -> String {
    masks
        .iter()
        .map(|m| {
            let values: Vec<String> = m.values.iter().map(|v| format!("{}", (v * 1000.0).round() / 1000.0)).collect();
            let strokes: Vec<String> = m
                .strokes
                .iter()
                .map(|s| {
                    let area = s.shape.to_points().map(|mut p| {
                        p[0][1] = s.erase as u8 as f32;
                        p
                    });
                    let (radius, flow, erase, auto) = if area.is_some() { (AREA_RADIUS, 0.0, true, false) } else { (s.radius, s.flow, s.erase, s.auto) };
                    let mut parts = vec![format!("{radius:.5}"), format!("{:.3}", s.feather), format!("{flow:.3}"), (erase as u8).to_string(), (auto as u8).to_string()];
                    for p in area.as_ref().unwrap_or(&s.points) {
                        parts.push(format!("{:.5}", p[0]));
                        parts.push(format!("{:.5}", p[1]));
                    }
                    parts.join(",")
                })
                .collect();
            format!("{}|{}|{}|{}", clean(&m.name), m.on as u8, values.join(","), strokes.join("/"))
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// The radius that, with no flow, marks an area with a shape (the smallest a stored one can be).
const AREA_RADIUS: f32 = 0.0005;

pub fn from_field(text: &str) -> Vec<Mask> {
    let number = |s: &str| s.trim().parse::<f32>().ok().filter(|v| v.is_finite());
    text.split(';')
        .filter_map(|m| {
            let mut parts = m.split('|');
            let name = clean(parts.next()?);
            let on = parts.next()? != "0";
            let mut values = [0.0; LOCAL];
            for (i, v) in parts.next()?.split(',').enumerate().take(LOCAL) {
                values[i] = number(v).unwrap_or(0.0).clamp(SLIDERS[i].1, SLIDERS[i].2);
            }
            let strokes = parts
                .next()
                .unwrap_or("")
                .split('/')
                .filter_map(|s| {
                    let n: Vec<f32> = s.split(',').filter_map(number).collect();
                    if n.len() < 7 {
                        return None;
                    }
                    let points: Vec<[f32; 2]> = n[5..].chunks_exact(2).map(|p| [p[0], p[1]]).collect();
                    if n[0] <= AREA_RADIUS * 1.001 && n[2] <= 0.0 && n[3] > 0.5 {
                        if let Some(shape) = Shape::from_points(&points) {
                            return Some(Stroke::area(shape, n[1].clamp(0.0, 1.0), points[0][1] > 0.5));
                        }
                    }
                    Some(Stroke { radius: n[0].clamp(0.0005, 1.0), feather: n[1].clamp(0.0, 1.0), flow: n[2].clamp(0.0, 1.0), erase: n[3] > 0.5, auto: n[4] > 0.5, points, shape: Shape::Brush })
                })
                .collect();
            Some(Mask { name, on, values, strokes })
        })
        .take(MAX_MASKS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_round_trip() {
        let mut m = Mask::new("Sky".into());
        m.values[EXPOSURE] = -0.75;
        m.values[11] = 30.0;
        m.strokes.push(Stroke { points: vec![[0.1, 0.2], [0.3, 0.25]], radius: 0.05, feather: 0.5, flow: 0.8, erase: false, auto: true, shape: Shape::Brush });
        m.strokes.push(Stroke::area(Shape::Gradient { from: [0.5, -0.2], to: [0.55, 0.4] }, 0.6, false));
        m.strokes.push(Stroke::area(Shape::Round { middle: [0.4, 0.3], reach: [0.2, 0.15], angle: 1.25, outside: true }, 0.35, true));
        m.strokes.push(Stroke { points: vec![[0.2, 0.2]], radius: 0.02, feather: 1.0, flow: 1.0, erase: true, auto: false, shape: Shape::Brush });
        let mut off = Mask::new("Face".into());
        off.on = false;
        let masks = vec![m, off];
        let back = from_field(&to_field(&masks));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].name, "Sky");
        assert_eq!(back[0].values, masks[0].values);
        assert_eq!(back[0].strokes, masks[0].strokes);
        assert!(!back[1].on);
        assert!(from_field("").is_empty());
    }

    #[test]
    fn names_and_ready_made_ones() {
        let mut list = vec![Mask::dodge(true, &[])];
        assert_eq!((list[0].name.as_str(), list[0].values[EXPOSURE]), ("Dodge", 1.0));
        list.push(Mask::dodge(true, &list));
        list.push(Mask::dodge(false, &list));
        assert_eq!((list[1].name.as_str(), list[2].name.as_str(), list[2].values[EXPOSURE]), ("Dodge 2", "Burn", -1.0));
        assert!(list[0].is_gentle() && !Mask::new("A".into()).is_gentle());
        // An empty mask takes an area; one with something in it only when chosen.
        assert_eq!(receiving(&mut list, Some(0), Where::Erase), Some((0, false, false)));
        list[0].strokes.push(Stroke { points: vec![[0.5, 0.5]], ..Stroke::brush().gentle() });
        assert!(list[0].is_gentle());
        assert_eq!(receiving(&mut list, Some(0), Where::Erase), Some((0, false, true)));
        assert_eq!(receiving(&mut list, Some(0), Where::NewMask), Some((3, true, false)));
        list.resize(MAX_MASKS, list[0].clone());
        assert_eq!(receiving(&mut list, Some(0), Where::NewMask), Some((0, false, false)));
        assert_eq!(receiving(&mut list, None, Where::Add), None);
        list.truncate(3);
        list[0].strokes.clear();
        // Only an erasing area: nothing to show.
        list[0].strokes.push(Stroke::area(Shape::Gradient { from: [0.0; 2], to: [0.5; 2] }, 0.5, true));
        assert!(list[0].is_idle());
        list[0].strokes.push(Stroke::area(Shape::Gradient { from: [0.0; 2], to: [0.5; 2] }, 0.5, false));
        assert!(!list[0].is_idle());
    }
}
