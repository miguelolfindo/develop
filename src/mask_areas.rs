//! Gradient and Round mask areas on the desktop: drawing them on the photo, and the handles that
//! change them. What an area is and how dragging changes it is shared (`develop_core::areas`).

use eframe::egui;

use crate::masks::{self, Grip, Mask, Shape, Stroke, Where};
use crate::screen_map::ScreenMap;
use crate::theme;

/// What the mask tool does with the pointer.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Tool {
    /// Paints.
    #[default]
    Brush,
    /// The next drag draws a gradient, or a round area.
    Gradient,
    Round,
    /// Moves the areas there are; drags elsewhere pan the photo.
    Areas,
}

/// An area being drawn or changed.
struct Drag {
    /// Its mask, and which of its strokes it is.
    at: (usize, usize),
    start: [f32; 2],
    /// Changing: what was taken hold of, and the area as it was. None: a new one.
    held: Option<(Grip, Shape)>,
    round: bool,
    /// The mask was made for it.
    made: bool,
}

#[derive(Default)]
pub struct Areas {
    pub tool: Tool,
    /// Where the next area goes.
    pub into: Where,
    /// The area selected: which of the selected mask's strokes.
    pub selected: Option<usize>,
    drag: Option<Drag>,
    /// The mouse button is down: an area may be changing, on the photo or with a slider.
    pressed: bool,
}

/// How near a handle the pointer takes hold of it, in screen points.
const NEAR: f32 = 11.0;

impl Areas {
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// An area is or may be changing from frame to frame, so it should be drawn the quick way.
    pub fn changing(&self) -> bool {
        self.dragging() || (self.pressed && self.tool == Tool::Areas)
    }

    /// Nothing is being dragged or selected any more (another photo, undo, a mask deleted).
    pub fn reset(&mut self) {
        self.selected = None;
        self.drag = None;
    }

    /// The selected area of mask `mask`.
    pub fn area<'a>(&self, masks: &'a mut [Mask], mask: Option<usize>) -> Option<&'a mut Stroke> {
        masks.get_mut(mask?)?.strokes.get_mut(self.selected?).filter(|s| s.shape != Shape::Brush)
    }

    /// What of the selected mask's areas is at `t`: the selected one first, then the newest.
    fn under(&self, masks: &[Mask], mask: Option<usize>, t: [f32; 2], map: &ScreenMap) -> Option<(usize, Grip)> {
        let strokes = &masks.get(mask?)?.strokes;
        let reach = NEAR / map.points_per_height(t).max(1.0);
        let on = |j: usize| strokes.get(j).and_then(|s| s.shape.grip(t, map.aspect(), reach)).map(|g| (j, g));
        self.selected.and_then(on).or_else(|| (0..strokes.len()).rev().find_map(on))
    }

    /// Drags draw an area or change one; clicks select one. Shift keeps a round area's
    /// proportions and a gradient's angle in steps. Nothing starts while `pan` is held.
    pub fn handle(&mut self, masks: &mut Vec<Mask>, mask: &mut Option<usize>, feather: f32, ui: &egui::Ui, response: &egui::Response, map: &ScreenMap, pan: bool) {
        let aspect = map.aspect();
        let even = ui.input(|i| i.modifiers.shift);
        let drawing = matches!(self.tool, Tool::Gradient | Tool::Round);
        if response.drag_started_by(egui::PointerButton::Primary) && !pan {
            if let Some(t) = ui.input(|i| i.pointer.press_origin()).map(|o| map.to_texture(o)) {
                if drawing {
                    let round = self.tool == Tool::Round;
                    if let Some((i, made, erase)) = masks::receiving(masks, *mask, self.into) {
                        *mask = Some(i);
                        masks[i].strokes.push(Stroke::area(Shape::drawn(round, t, t, aspect, false), feather, erase));
                        let j = masks[i].strokes.len() - 1;
                        self.selected = Some(j);
                        self.drag = Some(Drag { at: (i, j), start: t, held: None, round, made });
                    }
                } else if let (Some(i), Some((j, grip))) = (*mask, self.under(masks, *mask, t, map)) {
                    self.selected = Some(j);
                    self.drag = Some(Drag { at: (i, j), start: t, held: Some((grip, masks[i].strokes[j].shape)), round: false, made: false });
                }
            }
        }
        if response.clicked() && !drawing && !pan {
            if let Some(p) = response.interact_pointer_pos() {
                self.selected = self.under(masks, *mask, map.to_texture(p), map).map(|u| u.0);
            }
        }
        self.pressed = ui.input(|i| i.pointer.primary_down());
        let released = !self.pressed;
        let Some(drag) = &self.drag else { return };
        let (i, j) = drag.at;
        let Some(area) = masks.get_mut(i).and_then(|m| m.strokes.get_mut(j)).filter(|s| s.shape != Shape::Brush) else {
            self.reset();
            return;
        };
        if let Some(p) = response.interact_pointer_pos() {
            let now = map.to_texture(p);
            area.shape = match drag.held {
                Some((grip, was)) => was.dragged(grip, drag.start, now, aspect, even),
                None => Shape::drawn(drag.round, drag.start, now, aspect, even),
            };
        }
        if released {
            let (new, made, tiny) = (drag.held.is_none(), drag.made, area.shape.is_tiny(aspect));
            self.drag = None;
            if new && tiny {
                // Hardly moved: not meant as an area. Wait for the next drag.
                masks[i].strokes.remove(j);
                self.selected = None;
                if made {
                    masks.remove(i);
                    *mask = masks.len().checked_sub(1);
                }
            } else if new {
                self.tool = Tool::Areas;
                self.into = Where::default();
            }
        }
    }

    /// The selected mask's areas over the picture, with the selected one's handles.
    pub fn draw(&self, masks: &[Mask], mask: Option<usize>, ui: &egui::Ui, response: &egui::Response, map: &ScreenMap, painter: &egui::Painter, pan: bool) {
        let shadow = egui::Stroke::new(3.0_f32, egui::Color32::from_black_alpha(110));
        let Some(m) = mask.and_then(|i| masks.get(i)) else {
            self.cursor(None, ui, response, pan);
            return;
        };
        for (j, s) in m.strokes.iter().enumerate().filter(|(_, s)| s.shape != Shape::Brush) {
            let selected = self.selected == Some(j);
            let lines = s.shape.lines(s.feather, map.aspect());
            for (shown, line) in lines {
                let points: Vec<egui::Pos2> = line.into_iter().map(|t| map.to_screen(t)).collect();
                if shown >= 1.0 {
                    painter.add(egui::Shape::line(points.clone(), shadow));
                }
                let colour = if selected { theme::ACCENT.gamma_multiply(0.35 + 0.65 * shown) } else { egui::Color32::from_white_alpha((150.0 * shown) as u8) };
                painter.add(egui::Shape::line(points, egui::Stroke::new(if selected && shown >= 1.0 { 2.0_f32 } else { 1.25 }, colour)));
            }
            let handles = s.shape.handles(map.aspect());
            if let (true, Shape::Gradient { from, to }) = (selected, s.shape) {
                painter.line_segment([map.to_screen(from), map.to_screen(to)], egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(170)));
            }
            for (grip, at) in handles {
                let p = map.to_screen(at);
                // An area that isn't selected shows only its middle.
                if !selected && grip != Grip::Whole {
                    continue;
                }
                let r = if grip == Grip::Whole { 6.0 } else { 4.5 };
                painter.circle_filled(p, r + 1.5, egui::Color32::from_black_alpha(130));
                if grip == Grip::Turn {
                    painter.circle_stroke(p, r, egui::Stroke::new(2.0_f32, egui::Color32::WHITE));
                } else {
                    painter.circle_filled(p, r, if selected && grip == Grip::Whole { theme::ACCENT } else { egui::Color32::WHITE });
                }
            }
        }
        let on = response.hover_pos().and_then(|p| self.under(masks, mask, map.to_texture(p), map));
        self.cursor(on.map(|o| o.1), ui, response, pan);
    }

    fn cursor(&self, on: Option<Grip>, ui: &egui::Ui, response: &egui::Response, pan: bool) {
        if !response.hovered() && !response.dragged() {
            return;
        }
        ui.ctx().set_cursor_icon(match on {
            _ if self.dragging() => egui::CursorIcon::Grabbing,
            _ if pan => egui::CursorIcon::Grab,
            _ if self.tool != Tool::Areas => egui::CursorIcon::Crosshair,
            Some(Grip::Whole) => egui::CursorIcon::Move,
            Some(_) => egui::CursorIcon::PointingHand,
            None => egui::CursorIcon::Default,
        });
    }
}

/// What an area is called in the panel.
pub fn title(s: &Stroke) -> &'static str {
    match (s.shape, s.erase) {
        (Shape::Brush, _) => "Brush",
        (Shape::Gradient { .. }, false) => "Gradient",
        (Shape::Gradient { .. }, true) => "Gradient (erases)",
        (Shape::Round { .. }, false) => "Round",
        (Shape::Round { .. }, true) => "Round (erases)",
    }
}
