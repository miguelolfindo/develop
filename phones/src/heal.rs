//! Heal for the phone apps: what is under a finger, and what a tap, a stroke or a drag does to the
//! photo's spots.
//!
//! The spots are the `spots` setting, as text. Every call takes the text and gives the whole new
//! text back, and nothing else changes: put it in the settings, and draw and undo it like any other
//! change. While an outline is dragged, give `draw_moving` the settings with what `move_spot` gave:
//! only the spots the move touches are healed again.
//!
//! Points are on the frame (see `lib.rs`).

use develop_core::spots::{self, Spot};
use develop_engine::map::PictureMap;

use crate::{DrawnPhoto, Point};

/// How a spot is, or how new ones will be.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct SpotLook {
    /// Its radius, as a part of the stored picture's height: `spot_sizes` has the smallest and biggest.
    pub size: f32,
    /// Soft edge: 0 hard, 1 soft all the way in.
    pub feather: f32,
    /// 0 to 1.
    pub opacity: f32,
    /// Clone: copy as it is. Otherwise Heal: blend into the surroundings.
    pub clone: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct SpotSizes {
    pub smallest: f32,
    pub biggest: f32,
}

/// What came of a tap or a stroke.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum AddedSpot {
    /// The spots with the new one, and its place in the list, for selecting it.
    Added { spots: String, index: u32 },
    /// It started outside the photo: nothing to say.
    Outside,
    /// The photo can't have more. `line` says so to the person.
    Full { line: String },
}

/// What a finger on the photo means.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct Touch {
    /// What a drag from there moves. None: it paints.
    pub drag: Option<TouchedSpot>,
    /// What a tap there is on. None: it adds a spot.
    pub tap: Option<TouchedSpot>,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct TouchedSpot {
    pub index: u32,
    /// The place it copies from, rather than the place it mends.
    pub source: bool,
}

/// A spot's two edges. Each is a list of short lines, two points for each: from, to.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SpotOutline {
    pub target: Vec<Point>,
    pub source: Vec<Point>,
}

impl SpotLook {
    fn put_on(self, s: &mut Spot) {
        let within = |v: f32, lo: f32, hi: f32, else_: f32| if v.is_finite() { v.clamp(lo, hi) } else { else_ };
        s.radius = within(self.size, spots::MIN_RADIUS, spots::MAX_RADIUS, s.radius);
        s.feather = within(self.feather, 0.0, 1.0, s.feather);
        s.opacity = within(self.opacity, 0.0, 1.0, s.opacity);
        s.clone = self.clone;
    }

    fn of(s: &Spot) -> Self {
        SpotLook { size: s.radius, feather: s.feather, opacity: s.opacity, clone: s.clone }
    }
}

/// How new spots are, until someone changes it.
#[uniffi::export]
pub fn new_spot_look() -> SpotLook {
    SpotLook::of(&Spot::brush())
}

#[uniffi::export]
pub fn spot_sizes() -> SpotSizes {
    SpotSizes { smallest: spots::MIN_RADIUS, biggest: spots::MAX_RADIUS }
}

/// The photo's spots, in their order.
#[uniffi::export]
pub fn spot_looks(spots: String) -> Vec<SpotLook> {
    spots::from_field(&spots).iter().map(SpotLook::of).collect()
}

/// The spots with the one at `index` changed.
#[uniffi::export]
pub fn change_spot(spots: String, index: u32, look: SpotLook) -> String {
    let mut list = spots::from_field(&spots);
    let Some(s) = list.get_mut(index as usize) else { return spots };
    look.put_on(s);
    spots::to_field(&list)
}

/// The spots without the one at `index`. (Without any: an empty text.)
#[uniffi::export]
pub fn remove_spot(spots: String, index: u32) -> String {
    let mut list = spots::from_field(&spots);
    if index as usize >= list.len() {
        return spots;
    }
    list.remove(index as usize);
    spots::to_field(&list)
}

pub(crate) fn to_texture(map: &PictureMap, p: Point) -> Option<[f32; 2]> {
    let t = map.picture_to_texture(map.frame_to_picture([p.x, p.y]));
    // Past the horizon of a strong perspective there is no picture.
    (t.iter().all(|v| v.is_finite() && v.abs() < 5.0)).then_some(t)
}

pub(crate) fn to_frame(map: &PictureMap, t: [f32; 2]) -> Point {
    let [x, y] = map.picture_to_frame(map.texture_to_picture(t));
    Point { x, y }
}

pub(crate) fn inside(t: [f32; 2]) -> bool {
    t.iter().all(|v| (0.0..=1.0).contains(v))
}

/// How far `reach` (a part of the frame's height) is on the stored picture, at `point`, which is `t`
/// there: straightening and perspective change it.
pub(crate) fn reach_there(map: &PictureMap, point: Point, t: [f32; 2], reach: f32) -> f32 {
    let near = [Point { y: point.y + reach, ..point }, Point { y: point.y - reach, ..point }];
    let far = near.iter().filter_map(|&p| to_texture(map, p)).map(|n| ((n[0] - t[0]) * map.aspect()).hypot(n[1] - t[1])).fold(f32::MAX, f32::min);
    if far < f32::MAX { far } else { 0.0 }
}

/// The edge of everything within `radius` of `points`.
fn outline(map: &PictureMap, points: &[[f32; 2]], offset: [f32; 2], radius: f32) -> Vec<Point> {
    let at = |p: [f32; 2]| to_frame(map, [p[0] + offset[0], p[1] + offset[1]]);
    if let [c] = points {
        let ring: Vec<Point> = (0..48)
            .map(|i| {
                let (s, c_) = (i as f32 * std::f32::consts::TAU / 48.0).sin_cos();
                at([c[0] + c_ * radius / map.aspect(), c[1] + s * radius])
            })
            .collect();
        return (0..ring.len()).flat_map(|i| [ring[i], ring[(i + 1) % ring.len()]]).collect();
    }
    develop_engine::spots::outline_segments(points, radius, map.aspect()).iter().flat_map(|e| [at(e[0]), at(e[1])]).collect()
}

/// A stroke under a finger, on the stored picture and thinned as it is painted. None when it
/// starts outside the photo.
fn stroke(map: &PictureMap, path: &[Point], radius: f32) -> Option<Vec<[f32; 2]>> {
    let mut out = vec![to_texture(map, *path.first()?).filter(|&t| inside(t))?];
    path[1..].iter().filter_map(|&p| to_texture(map, p)).for_each(|t| spots::paint_on(&mut out, t, radius, map.aspect()));
    Some(out)
}

#[uniffi::export]
impl DrawnPhoto {
    /// Mend a place: `path` is where the finger went (a tap: one point). Where to copy from is
    /// chosen here, on the photo with the spots there already.
    pub fn add_spot(&self, spots: String, path: Vec<Point>, look: SpotLook) -> AddedSpot {
        let photo = self.photo();
        let mut brush = Spot::brush();
        look.put_on(&mut brush);
        let Some(path) = stroke(&photo.map(), &path, brush.radius) else { return AddedSpot::Outside };
        let mut list = spots::from_field(&spots);
        match photo.add_spot(&mut list, &path, &brush) {
            Some(i) => AddedSpot::Added { spots: spots::to_field(&list), index: i as u32 },
            None => AddedSpot::Full { line: spots::full_line(&list, true).unwrap_or_default() },
        }
    }

    /// What a finger at `point` means. `selected`: the selected spot, whose source shows too.
    /// `reach`: how far beside the selected spot a drag still takes hold of it, as a part of the
    /// frame's height (a finger's width, 22 points of screen say, at the zoom there is now). A tap
    /// finds spots within half of it, and beside other spots a drag paints.
    pub fn touch(&self, spots: String, selected: Option<u32>, point: Point, reach: f32) -> Touch {
        let map = self.photo().map();
        let Some(t) = to_texture(&map, point) else { return Touch { drag: None, tap: None } };
        let reach = reach_there(&map, point, t, reach);
        let (drag, tap) = spots::touched(&spots::from_field(&spots), selected.map(|i| i as usize), t, map.aspect(), reach);
        let spot = |(index, source)| TouchedSpot { index: index as u32, source };
        Touch { drag: drag.map(spot), tap: tap.map(spot) }
    }

    /// The spots with one moved by a drag: `spots` as they were when the finger came down, at
    /// `from`, and it is now at `to`. The other end stays where it is.
    pub fn move_spot(&self, spots: String, which: TouchedSpot, from: Point, to: Point) -> String {
        let map = self.photo().map();
        let mut list = spots::from_field(&spots);
        let (Some(a), Some(b), Some(s)) = (to_texture(&map, from), to_texture(&map, to), list.get_mut(which.index as usize)) else { return spots };
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        if which.source {
            (s.sx, s.sy) = (s.sx + dx, s.sy + dy);
        } else {
            s.move_target(s.x + dx, s.y + dy);
        }
        spots::to_field(&list)
    }

    /// Every spot's edges, for drawing over the photo at any zoom. They change only with the
    /// spots, and with the angle, turns, perspective and lens correction.
    pub fn spot_outlines(&self, spots: String) -> Vec<SpotOutline> {
        let map = self.photo().map();
        let edges = |s: &Spot| {
            let points: Vec<[f32; 2]> = s.points().collect();
            SpotOutline { target: outline(&map, &points, [0.0; 2], s.radius), source: outline(&map, &points, s.offset(), s.radius) }
        };
        spots::from_field(&spots).iter().map(edges).collect()
    }

    /// The edge of a stroke while it is painted (or, with one point, of the brush there), as in
    /// `SpotOutline`. Empty when it starts outside the photo.
    pub fn stroke_outline(&self, path: Vec<Point>, size: f32) -> Vec<Point> {
        let map = self.photo().map();
        stroke(&map, &path, size).map_or(Vec::new(), |p| outline(&map, &p, [0.0; 2], size))
    }
}
