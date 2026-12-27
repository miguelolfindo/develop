//! Masks for the phone apps: Dodge, Burn and masks of your own, painted with a finger or drawn as a
//! gradient or a round area.
//!
//! The masks are the `masks` setting, as text. As with the spots (see `heal.rs`) a call takes the
//! text and gives the whole new text back: put it in the settings, and draw and undo it like any
//! other change. A mask is meant by its place in the list.
//!
//! Painting: `paint_begin` when the finger comes down (the photo must already have the settings it is
//! painted on), `paint` with the points since the last call for each picture on the way, and
//! `paint_end` when it lifts, which gives the masks with the stroke. Then `set_edits` and `draw` as
//! after a slider. `paint_cancel` when it wasn't meant: `second_finger_cancels` says when.
//!
//! An area: `area_touch` tells what a finger takes hold of, `move_area` or `draw_area` give the masks
//! for each place the finger is at, always from the masks as they were when it came down; show them
//! with `draw_moving`.
//!
//! Points are on the frame (see `lib.rs`).

use develop_core::masks::{self, Grip, Mask, Shape, Stroke, Where};
use develop_engine::map::PictureMap;

use crate::heal::{inside, reach_there, to_frame, to_texture};
use crate::{failed, with_room, Area, DrawError, Drawn, DrawnPhoto, Point};

/// One slider a mask has.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct MaskSlider {
    pub name: String,
    pub lowest: f32,
    pub highest: f32,
    /// Written behind the value, " EV" say; mostly empty.
    pub unit: String,
    /// Shown at once; the others go under "More".
    pub first: bool,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct MaskInfo {
    pub name: String,
    /// Applied (the tick in the list).
    pub on: bool,
    /// Its sliders, in the order of `mask_sliders`.
    pub values: Vec<f32>,
    /// Nothing painted or drawn yet.
    pub empty: bool,
    /// Paint on it with `gentle_brush`: it is for dodging and burning.
    pub gentle: bool,
    /// Made of areas alone: selecting it should show those, not the brush.
    pub only_areas: bool,
    pub areas: Vec<MaskArea>,
}

/// A gradient or a round area of a mask.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct MaskArea {
    /// Which it is, for the calls that take an area. (Brush strokes count too, so these have gaps.)
    pub index: u32,
    pub title: String,
    pub round: bool,
    /// It takes away from the mask instead of adding to it.
    pub erase: bool,
    /// Soft edge, 0 to 1 (a round one only).
    pub feather: f32,
    /// It is everything around the round area.
    pub outside: bool,
}

/// What a finger paints with.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct MaskBrush {
    /// Its radius, as a part of the stored picture's height: `mask_brush_sizes` has the smallest and
    /// biggest.
    pub size: f32,
    /// Soft edge: 0 hard, 1 soft all the way in.
    pub feather: f32,
    /// How much one stroke paints in, 0 to 1.
    pub strength: f32,
    pub erase: bool,
    /// Keep to things of the colour it started on.
    pub follow_edges: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct MaskBrushSizes {
    pub smallest: f32,
    pub biggest: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum NewMask {
    /// Makes parts lighter; painted gently.
    Dodge,
    /// Makes parts darker.
    Burn,
    /// All sliders at 0.
    Plain,
}

/// What came of adding a mask or beginning a stroke.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum MaskAdded {
    /// The masks, and the one to select.
    Added { masks: String, index: u32 },
    /// It started outside the photo: nothing to say.
    Outside,
    /// No room. `line` says so to the person.
    Full { line: String },
}

/// Where a new area goes.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum AreaInto {
    /// A mask of its own.
    NewMask,
    /// The selected mask, or out of it. (An empty one is always added to.)
    Add,
    Erase,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum DrawnArea {
    /// The masks with it. `tiny`: the finger hardly moved, so when it lifts now, go back to the masks
    /// as they were.
    Drawn { masks: String, mask: u32, area: u32, tiny: bool },
    Outside,
    Full { line: String },
}

/// A dot of an area, or the area itself.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum AreaGrip {
    Whole,
    /// A gradient's end where it is strongest, and where it has faded.
    From,
    To,
    /// A round area's edges, as they are before it is turned.
    Right,
    Left,
    Bottom,
    Top,
    Turn,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct TouchedArea {
    pub area: u32,
    pub grip: AreaGrip,
}

/// An area's lines and dots, for drawing over the photo.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AreaOutline {
    pub area: u32,
    pub lines: Vec<AreaLine>,
    pub dots: Vec<AreaDot>,
}

/// A line through `points`, drawn as clear as `shown` (0 to 1).
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct AreaLine {
    pub shown: f32,
    pub points: Vec<Point>,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct AreaDot {
    pub grip: AreaGrip,
    pub at: Point,
}

impl From<Grip> for AreaGrip {
    fn from(g: Grip) -> Self {
        match g {
            Grip::Whole => AreaGrip::Whole,
            Grip::From => AreaGrip::From,
            Grip::To => AreaGrip::To,
            Grip::Across(side) if side > 0.0 => AreaGrip::Right,
            Grip::Across(_) => AreaGrip::Left,
            Grip::Down(side) if side > 0.0 => AreaGrip::Bottom,
            Grip::Down(_) => AreaGrip::Top,
            Grip::Turn => AreaGrip::Turn,
        }
    }
}

impl From<AreaGrip> for Grip {
    fn from(g: AreaGrip) -> Self {
        match g {
            AreaGrip::Whole => Grip::Whole,
            AreaGrip::From => Grip::From,
            AreaGrip::To => Grip::To,
            AreaGrip::Right => Grip::Across(1.0),
            AreaGrip::Left => Grip::Across(-1.0),
            AreaGrip::Bottom => Grip::Down(1.0),
            AreaGrip::Top => Grip::Down(-1.0),
            AreaGrip::Turn => Grip::Turn,
        }
    }
}

impl MaskBrush {
    fn of(s: &Stroke) -> Self {
        MaskBrush { size: s.radius, feather: s.feather, strength: s.flow, erase: s.erase, follow_edges: s.auto }
    }

    fn stroke(self) -> Stroke {
        let usual = Stroke::brush();
        let within = |v: f32, lo: f32, hi: f32, else_: f32| if v.is_finite() { v.clamp(lo, hi) } else { else_ };
        Stroke {
            radius: within(self.size, masks::MIN_RADIUS, masks::MAX_RADIUS, usual.radius),
            feather: within(self.feather, 0.0, 1.0, usual.feather),
            flow: within(self.strength, 0.0, 1.0, usual.flow),
            erase: self.erase,
            auto: self.follow_edges,
            ..usual
        }
    }
}

/// The sliders of every mask, in their order.
#[uniffi::export]
pub fn mask_sliders() -> Vec<MaskSlider> {
    let slider = |(i, &(name, lowest, highest, unit)): (usize, &(&str, f32, f32, &str))| MaskSlider { name: name.into(), lowest, highest, unit: unit.into(), first: i == masks::EXPOSURE };
    masks::SLIDERS.iter().enumerate().map(slider).collect()
}

/// The brush for a mask of your own, until someone changes it.
#[uniffi::export]
pub fn usual_brush() -> MaskBrush {
    MaskBrush::of(&Stroke::brush())
}

/// `brush` made ready for dodging and burning: soft, and a little at a time, so going over a place
/// again makes it stronger. Keep `brush` itself for when another mask is selected.
#[uniffi::export]
pub fn gentle_brush(brush: MaskBrush) -> MaskBrush {
    MaskBrush::of(&brush.stroke().gentle())
}

#[uniffi::export]
pub fn mask_brush_sizes() -> MaskBrushSizes {
    MaskBrushSizes { smallest: masks::MIN_RADIUS, biggest: masks::MAX_RADIUS }
}

/// A second finger came down this many milliseconds after the first: whether the first wasn't meant to
/// change anything (`paint_cancel`, back to how it was). Otherwise what it did stays (`paint_end`).
#[uniffi::export]
pub fn second_finger_cancels(milliseconds: u32) -> bool {
    milliseconds < 300
}

/// The photo's masks, in their order.
#[uniffi::export]
pub fn mask_list(masks: String) -> Vec<MaskInfo> {
    let area = |(i, s): (usize, &Stroke)| {
        let (round, outside) = match s.shape {
            Shape::Brush => return None,
            Shape::Gradient { .. } => (false, false),
            Shape::Round { outside, .. } => (true, outside),
        };
        Some(MaskArea { index: i as u32, title: s.title().into(), round, erase: s.erase, feather: s.feather, outside })
    };
    let info = |m: &Mask| {
        let areas: Vec<MaskArea> = m.strokes.iter().enumerate().filter_map(area).collect();
        let empty = m.strokes.is_empty();
        MaskInfo { name: m.name.clone(), on: m.on, values: m.values.to_vec(), empty, gentle: m.is_gentle(), only_areas: !empty && areas.len() == m.strokes.len(), areas }
    };
    masks::from_field(&masks).iter().map(info).collect()
}

/// The masks with a new one, at the end.
#[uniffi::export]
pub fn add_mask(masks: String, kind: NewMask) -> MaskAdded {
    let mut list = masks::from_field(&masks);
    if let Some(line) = masks::no_more_line(&list) {
        return MaskAdded::Full { line };
    }
    let new = match kind {
        NewMask::Dodge => Mask::dodge(true, &list),
        NewMask::Burn => Mask::dodge(false, &list),
        NewMask::Plain => Mask::new(masks::next_name(&list)),
    };
    list.push(new);
    MaskAdded::Added { masks: masks::to_field(&list), index: list.len() as u32 - 1 }
}

/// The masks after `change`, or as they were when it finds nothing to change.
fn changed(text: String, change: impl FnOnce(&mut Vec<Mask>) -> Option<()>) -> String {
    let mut list = masks::from_field(&text);
    match change(&mut list) {
        Some(()) => masks::to_field(&list),
        None => text,
    }
}

/// The masks without the one at `index`. (Without any: an empty text.)
#[uniffi::export]
pub fn remove_mask(masks: String, index: u32) -> String {
    changed(masks, |list| ((index as usize) < list.len()).then(|| drop(list.remove(index as usize))))
}

#[uniffi::export]
pub fn rename_mask(masks: String, index: u32, name: String) -> String {
    changed(masks, |list| list.get_mut(index as usize).map(|m| m.name = name))
}

/// Apply the mask, or leave it out without deleting it.
#[uniffi::export]
pub fn switch_mask(masks: String, index: u32, on: bool) -> String {
    changed(masks, |list| list.get_mut(index as usize).map(|m| m.on = on))
}

/// `slider`: its place in `mask_sliders`.
#[uniffi::export]
pub fn set_mask_slider(masks: String, index: u32, slider: u32, value: f32) -> String {
    changed(masks, |list| {
        let (_, lowest, highest, _) = *masks::SLIDERS.get(slider as usize).filter(|_| value.is_finite())?;
        list.get_mut(index as usize)?.values[slider as usize] = value.clamp(lowest, highest);
        Some(())
    })
}

/// Change an area's `erase`, `feather` and `outside` to those of `like`.
#[uniffi::export]
pub fn change_area(masks: String, mask: u32, like: MaskArea) -> String {
    changed(masks, |list| {
        let s = area_of(list, mask, like.index)?;
        s.erase = like.erase;
        if let Shape::Round { outside, .. } = &mut s.shape {
            *outside = like.outside;
            s.feather = if like.feather.is_finite() { like.feather.clamp(0.0, 1.0) } else { s.feather };
        }
        Some(())
    })
}

/// A gradient strongest at its other end.
#[uniffi::export]
pub fn swap_ends(masks: String, mask: u32, area: u32) -> String {
    changed(masks, |list| match &mut area_of(list, mask, area)?.shape {
        Shape::Gradient { from, to } => Some(std::mem::swap(from, to)),
        _ => None,
    })
}

#[uniffi::export]
pub fn remove_area(masks: String, mask: u32, area: u32) -> String {
    changed(masks, |list| {
        area_of(list, mask, area)?;
        list[mask as usize].strokes.remove(area as usize);
        Some(())
    })
}

fn area_of(list: &mut [Mask], mask: u32, area: u32) -> Option<&mut Stroke> {
    list.get_mut(mask as usize)?.strokes.get_mut(area as usize).filter(|s| s.shape != Shape::Brush)
}

/// As it will be read back: so that what is drawn now is what is drawn later.
fn as_stored(stroke: &Stroke) -> Option<Stroke> {
    let one = Mask { strokes: vec![stroke.clone()], ..Mask::new(String::new()) };
    masks::from_field(&masks::to_field(&[one])).pop()?.strokes.pop()
}

#[uniffi::export]
impl DrawnPhoto {
    /// Show this mask in red (None: none). As on the computer: off for a mask to dodge or burn with
    /// (`gentle`) until the person asks for it, on for one of their own, which may change nothing yet. It
    /// shows in what `draw`,
    /// `draw_moving` and `paint` give, never in the finished photo.
    pub fn show_mask(&self, index: Option<u32>) {
        self.photo().shown_mask = index.map(|i| i as usize);
    }

    /// A finger came down at `at`, to paint on `mask` (None: on a new one). `masks`: as in the settings
    /// the photo has now. Added: the masks to go on with should the stroke make a mask; without the
    /// stroke itself, which `paint_end` gives.
    pub fn paint_begin(&self, masks: String, mask: Option<u32>, brush: MaskBrush, at: Point) -> MaskAdded {
        let mut photo = self.photo();
        photo.painting = None;
        let Some(t) = to_texture(&photo.map(), at).filter(|&t| inside(t)) else { return MaskAdded::Outside };
        if let Some(line) = masks::full_line(&masks) {
            return MaskAdded::Full { line };
        }
        let mut list = masks::from_field(&masks);
        let i = match mask.map(|i| i as usize).filter(|&i| i < list.len()) {
            Some(i) => i,
            None => {
                if let Some(line) = masks::no_more_line(&list) {
                    return MaskAdded::Full { line };
                }
                list.push(Mask::new(masks::next_name(&list)));
                list.len() - 1
            }
        };
        photo.edit.masks = list.clone();
        photo.painting = Some((i, Stroke { points: vec![t], ..brush.stroke() }));
        MaskAdded::Added { masks: masks::to_field(&list), index: i as u32 }
    }

    /// Go on painting through `points` (those since the last call; none only draws) and draw the view,
    /// as `draw` does. Quick: only what is new is worked out.
    pub fn paint(&self, points: Vec<Point>, area: Area, width: u32, height: u32, cropped: bool) -> Result<Drawn, DrawError> {
        let rgba = with_room(|| {
            let mut photo = self.photo();
            let map = photo.map();
            if let Some((_, stroke)) = &mut photo.painting {
                points.iter().filter_map(|&p| to_texture(&map, p)).for_each(|t| masks::paint_on(stroke, t, map.aspect()));
            }
            photo.paint_view(&self.gpu, area.region(), width, height, cropped).map_err(failed)
        })?;
        Ok(Drawn { width, height, rgba })
    }

    /// The finger lifted: the masks with the stroke. None when nothing was being painted.
    pub fn paint_end(&self) -> Option<String> {
        let mut photo = self.photo();
        let stroke = as_stored(&photo.painting.as_ref()?.1)?;
        photo.paint_done(stroke);
        Some(masks::to_field(&photo.edit.masks))
    }

    /// The stroke wasn't meant. Draw again with the settings from before it (`set_edits`, `draw`).
    pub fn paint_cancel(&self) {
        self.photo().painting = None;
    }

    /// The edge of the brush at a place, as in `SpotOutline`. Empty outside the photo.
    pub fn brush_outline(&self, at: Point, size: f32) -> Vec<Point> {
        self.stroke_outline(vec![at], size)
    }

    /// Draw a new area by dragging from `from`, now at `to`: a gradient, strongest at `from` and gone at
    /// `to`, or a round area from its middle outwards. `masks` and `selected` as they were when the
    /// finger came down.
    pub fn draw_area(&self, masks: String, selected: Option<u32>, into: AreaInto, round: bool, from: Point, to: Point) -> DrawnArea {
        let map = self.photo().map();
        let Some(start) = to_texture(&map, from).filter(|&t| inside(t)) else { return DrawnArea::Outside };
        if let Some(line) = masks::full_line(&masks) {
            return DrawnArea::Full { line };
        }
        let mut list = masks::from_field(&masks);
        let selected = selected.map(|i| i as usize).filter(|&i| i < list.len());
        let into = match into {
            AreaInto::NewMask => Where::NewMask,
            AreaInto::Add => Where::Add,
            AreaInto::Erase => Where::Erase,
        };
        let Some((i, _, erase)) = masks::receiving(&mut list, selected, into) else {
            return DrawnArea::Full { line: masks::no_more_line(&list).unwrap_or_default() };
        };
        let shape = Shape::drawn(round, start, to_texture(&map, to).unwrap_or(start), map.aspect(), false);
        list[i].strokes.push(Stroke::area(shape, Stroke::brush().feather, erase));
        DrawnArea::Drawn { mask: i as u32, area: list[i].strokes.len() as u32 - 1, tiny: shape.is_tiny(map.aspect()), masks: masks::to_field(&list) }
    }

    /// What of `mask`'s areas is under a finger at `point`: the selected area first, then the newest.
    /// None: a drag from there moves the picture, and a tap selects no area. `reach` as for `touch`.
    pub fn area_touch(&self, masks: String, mask: u32, selected: Option<u32>, point: Point, reach: f32) -> Option<TouchedArea> {
        let map = self.photo().map();
        let t = to_texture(&map, point)?;
        let reach = reach_there(&map, point, t, reach);
        let list = masks::from_field(&masks);
        let strokes = &list.get(mask as usize)?.strokes;
        let on = |i: usize| strokes.get(i)?.shape.grip(t, map.aspect(), reach).map(|g| TouchedArea { area: i as u32, grip: g.into() });
        selected.and_then(|i| on(i as usize)).or_else(|| (0..strokes.len()).rev().find_map(on))
    }

    /// The masks with an area changed by a drag: `masks` as they were when the finger came down, at
    /// `from`, and it is now at `to`.
    pub fn move_area(&self, masks: String, mask: u32, which: TouchedArea, from: Point, to: Point) -> String {
        let map = self.photo().map();
        changed(masks, |list| {
            let (a, b) = (to_texture(&map, from)?, to_texture(&map, to)?);
            let s = area_of(list, mask, which.area)?;
            s.shape = s.shape.dragged(which.grip.into(), a, b, map.aspect(), false);
            Some(())
        })
    }

    /// The areas of a mask, for drawing over the photo at any zoom: all of them as lines; the dots only
    /// for the selected one, and the middle one (`Whole`) for the others. They change with the masks,
    /// and with the angle, turns, perspective and lens correction.
    pub fn area_outlines(&self, masks: String, mask: u32) -> Vec<AreaOutline> {
        let map = self.photo().map();
        let list = masks::from_field(&masks);
        let Some(m) = list.get(mask as usize) else { return Vec::new() };
        let outline = |(i, s): (usize, &Stroke)| {
            let line = |(shown, points): (f32, Vec<[f32; 2]>)| AreaLine { shown, points: clear(&map, points) };
            AreaOutline {
                area: i as u32,
                lines: s.shape.lines(s.feather, map.aspect()).into_iter().map(line).collect(),
                dots: s.shape.handles(map.aspect()).into_iter().map(|(g, t)| AreaDot { grip: g.into(), at: to_frame(&map, t) }).collect(),
            }
        };
        m.strokes.iter().enumerate().filter(|(_, s)| s.shape != Shape::Brush).map(outline).collect()
    }
}

/// The points that lie somewhere: past the horizon of a strong perspective there is no place.
fn clear(map: &PictureMap, points: Vec<[f32; 2]>) -> Vec<Point> {
    points.into_iter().map(|t| to_frame(map, t)).filter(|p| p.x.is_finite() && p.y.is_finite()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Drawing, Picture};
    use develop_core::phone::{self, Settings};

    fn added(a: MaskAdded) -> (String, u32) {
        let MaskAdded::Added { masks, index } = a else { panic!("{a:?}") };
        (masks, index)
    }

    #[test]
    fn the_list_and_its_sliders() {
        let (m, i) = added(add_mask(String::new(), NewMask::Dodge));
        let (m, j) = added(add_mask(m, NewMask::Plain));
        assert_eq!((i, j), (0, 1));
        let first = mask_sliders().iter().position(|s| s.first).unwrap() as u32;
        let list = mask_list(m.clone());
        assert!(list[0].gentle && list[0].empty && !list[1].gentle && list[0].values[first as usize] == 1.0);
        let m = set_mask_slider(m, 1, first, 99.0);
        assert_eq!(mask_list(m.clone())[1].values[first as usize], mask_sliders()[first as usize].highest);
        // What isn't there changes nothing.
        for same in [set_mask_slider(m.clone(), 1, 99, 1.0), set_mask_slider(m.clone(), 5, 0, 1.0), set_mask_slider(m.clone(), 1, 0, f32::NAN), remove_mask(m.clone(), 7), remove_area(m.clone(), 0, 0)] {
            assert_eq!(same, m);
        }
        let m = rename_mask(switch_mask(m, 0, false), 0, "Sky; left".into());
        assert_eq!((mask_list(m.clone())[0].name.as_str(), mask_list(m.clone())[0].on), ("Sky left", false));
        assert_eq!(remove_mask(remove_mask(m.clone(), 0), 0), "");
        let full = (0..masks::MAX_MASKS - 2).fold(m, |m, _| added(add_mask(m, NewMask::Burn)).0);
        assert!(matches!(add_mask(full, NewMask::Plain), MaskAdded::Full { line } if !line.is_empty()));
        assert_eq!(gentle_brush(MaskBrush { size: 0.1, ..usual_brush() }).size, 0.1);
        assert!(gentle_brush(usual_brush()).strength < usual_brush().strength);
        assert!(second_finger_cancels(100) && !second_finger_cancels(900));
    }

    /// Skipped on a computer without usable graphics.
    #[test]
    fn a_finger_paints_and_draws_areas() {
        std::thread::Builder::new().stack_size(512 << 10).spawn(paint_and_draw).unwrap().join().unwrap();
    }

    fn paint_and_draw() {
        let Ok(drawing) = Drawing::new() else { return };
        let (width, height) = (600u32, 400u32);
        let rgba = [90, 100, 120, 255].repeat((width * height) as usize);
        let picture = Picture { name: "a.jpg".into(), rgba, width, height, full_width: width, full_height: height, quarter_turns: 1, make: String::new(), model: String::new(), lens_make: String::new(), lens_model: String::new(), focal_length: 0.0, f_number: 0.0 };
        let photo = drawing.open_picture(picture, None).unwrap();
        let whole = Area { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 };
        let (w, h) = (200u32, 300u32);
        for more in [&[][..], &[("angle", "6"), ("transform", "20,-10,0,100,0,0")][..]] {
            let edit = |masks: &str| -> Settings {
                let mut s = phone::read_edits(phone::starting_edits(0.0, true)).unwrap().settings.unwrap();
                s.values.extend(more.iter().chain(&[("masks", masks)]).map(|(k, v)| (k.to_string(), v.to_string())));
                s
            };
            let show = |masks: &str| {
                photo.set_edits(edit(masks)).unwrap();
                photo.draw(whole, w, h, false).unwrap()
            };
            let level = |d: &Drawn, x: f32, y: f32| d.rgba[((y * h as f32) as u32 * w + (x * w as f32) as u32) as usize * 4 + 1] as i32;
            let plain = show("");
            // Dodge, painted across the middle, in pieces.
            let (empty, dodge) = added(add_mask(String::new(), NewMask::Dodge));
            show(&empty);
            let brush = MaskBrush { size: 0.06, strength: 0.6, ..gentle_brush(usual_brush()) };
            let at = |x: f32| Point { x, y: 0.5 };
            assert_eq!(photo.paint_begin(empty.clone(), Some(dodge), brush, Point { x: -0.4, y: 0.5 }), MaskAdded::Outside);
            assert_eq!(photo.paint_end(), None);
            added(photo.paint_begin(empty.clone(), Some(dodge), brush, at(0.3)));
            let first = photo.paint(vec![], whole, w, h, false).unwrap();
            assert!(level(&first, 0.3, 0.5) > level(&plain, 0.3, 0.5) + 5, "it shows from the first touch");
            assert_eq!(level(&first, 0.7, 0.5), level(&plain, 0.7, 0.5));
            photo.paint((31..50).map(|x| at(x as f32 / 100.0)).collect(), whole, w, h, false).unwrap();
            let last = photo.paint((50..=70).map(|x| at(x as f32 / 100.0)).collect(), whole, w, h, false).unwrap();
            let painted = photo.paint_end().unwrap();
            assert!(level(&last, 0.7, 0.5) > level(&plain, 0.7, 0.5) + 5 && level(&last, 0.5, 0.9) == level(&plain, 0.5, 0.9));
            // The same when opened again, but for the levels measured anew.
            let near = |a: &Drawn, b: &Drawn| a.rgba.iter().zip(&b.rgba).all(|(a, b)| a.abs_diff(*b) <= 2);
            let kept = show(&painted);
            assert!(near(&kept, &last));
            show("");
            assert!(near(&show(&painted), &kept));
            // One that wasn't meant leaves nothing.
            added(photo.paint_begin(painted.clone(), Some(dodge), brush, at(0.5)));
            photo.paint(vec![at(0.5), Point { x: 0.5, y: 0.8 }], whole, w, h, false).unwrap();
            photo.paint_cancel();
            assert_eq!(photo.paint_end(), None);
            assert!(show(&painted) == kept);
            // The red one is only on the screen.
            let done = photo.draw_finished(None).unwrap();
            let small = photo.draw_finished(Some(150)).unwrap();
            photo.show_mask(Some(dodge));
            assert!(photo.draw(whole, w, h, false).unwrap() != kept);
            assert!(photo.draw_finished(None).unwrap() == done);
            assert!(photo.draw_finished(Some(150)).unwrap() == small);
            photo.show_mask(None);
            assert!(photo.draw(whole, w, h, false).unwrap() == kept);
            // Without a mask selected, it makes one.
            let (made, new) = added(photo.paint_begin(painted.clone(), None, usual_brush(), at(0.5)));
            assert_eq!((new, mask_list(made).len()), (1, 2));
            photo.paint_cancel();

            // A round area, drawn, found, moved, and gone again.
            let area = |to: Point| photo.draw_area(empty.clone(), Some(dodge), AreaInto::NewMask, true, at(0.5), to);
            assert!(matches!(area(at(0.5)), DrawnArea::Drawn { tiny: true, .. }));
            let DrawnArea::Drawn { masks: with, mask: 0, area: 0, tiny: false } = area(Point { x: 0.7, y: 0.6 }) else { panic!() };
            let round = show(&with);
            assert!(level(&round, 0.5, 0.5) > level(&plain, 0.5, 0.5) + 5);
            assert!(mask_list(with.clone())[0].only_areas);
            let hold = photo.area_touch(with.clone(), 0, None, at(0.5), 0.03).unwrap();
            assert_eq!(hold, TouchedArea { area: 0, grip: AreaGrip::Whole });
            assert_eq!(photo.area_touch(with.clone(), 0, Some(0), Point { x: 0.5, y: 0.95 }, 0.03), None);
            let moved = photo.move_area(with.clone(), 0, hold, at(0.5), Point { x: 0.5, y: 0.75 });
            let dot = photo.area_outlines(moved.clone(), 0)[0].dots.iter().find(|d| d.grip == AreaGrip::Whole).unwrap().at;
            assert!((dot.x - 0.5).abs() < 0.01 && (dot.y - 0.75).abs() < 0.01, "{dot:?}");
            // While it moves it is drawn as when it rests.
            let on_the_way = photo.draw_moving(edit(&moved), whole, w, h, false).unwrap();
            assert!(near(&show(&moved), &on_the_way));
            let mut info = mask_list(moved.clone())[0].areas[0].clone();
            info.outside = true;
            let around = show(&change_area(moved.clone(), 0, info));
            assert!(level(&around, 0.5, 0.2) > level(&plain, 0.5, 0.2) + 5);
            assert!(mask_list(remove_area(moved, 0, 0))[0].empty);
            // A gradient, turned round.
            let DrawnArea::Drawn { masks: with, .. } = photo.draw_area(empty, Some(dodge), AreaInto::NewMask, false, Point { x: 0.5, y: 0.3 }, Point { x: 0.5, y: 0.7 }) else { panic!() };
            let (one, other) = (show(&with), show(&swap_ends(with.clone(), 0, 0)));
            assert!(level(&one, 0.5, 0.2) > level(&one, 0.5, 0.8) + 5 && level(&other, 0.5, 0.2) + 5 < level(&other, 0.5, 0.8));
        }
    }
}
