//! Where a point on screen lies on the picture as the shader draws it, and back.

use develop_engine::{map::PictureMap, pipeline};

/// Where a point on screen lies on the stored picture and back, for the picture as the shader
/// draws it into `rect` with `u`'s view, straighten, rotation and lens correction.
pub struct ScreenMap {
    rect: eframe::egui::Rect,
    view: [f32; 4],
    map: PictureMap,
}

impl ScreenMap {
    pub fn new(u: &pipeline::Uniforms, rect: eframe::egui::Rect, aspect: f32) -> Self {
        Self { rect, view: u.view, map: PictureMap::new(u, aspect) }
    }

    /// Screen point to stored-picture texture coordinates. Mirrors the start of `fs_main`.
    pub fn to_texture(&self, p: eframe::egui::Pos2) -> [f32; 2] {
        self.map.picture_to_texture(self.to_picture(p))
    }

    /// Screen point to the displayed picture (0..1 across and down, before perspective
    /// correction, after lens correction).
    pub fn to_picture(&self, p: eframe::egui::Pos2) -> [f32; 2] {
        let v = [(p.x - self.rect.min.x) / self.rect.width(), (p.y - self.rect.min.y) / self.rect.height()];
        self.map.frame_to_picture([(v[0] - 0.5) * self.view[0] + self.view[2], (v[1] - 0.5) * self.view[1] + self.view[3]])
    }

    /// Texture coordinates back to the screen.
    pub fn to_screen(&self, t: [f32; 2]) -> eframe::egui::Pos2 {
        self.picture_to_screen(self.texture_to_picture(t))
    }

    /// Stored-picture texture coordinates to the displayed picture (as `to_picture`).
    pub fn texture_to_picture(&self, t: [f32; 2]) -> [f32; 2] {
        self.map.texture_to_picture(t)
    }

    /// A point of the displayed picture to the screen.
    pub fn picture_to_screen(&self, d: [f32; 2]) -> eframe::egui::Pos2 {
        let frame = self.map.picture_to_frame(d);
        let v = [(frame[0] - self.view[2]) / self.view[0] + 0.5, (frame[1] - self.view[3]) / self.view[1] + 0.5];
        eframe::egui::pos2(self.rect.min.x + v[0] * self.rect.width(), self.rect.min.y + v[1] * self.rect.height())
    }

    /// The outline of a circle on the picture, as screen points.
    pub fn outline(&self, cx: f32, cy: f32, radius: f32) -> Vec<eframe::egui::Pos2> {
        (0..48)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 48.0;
                self.to_screen([cx + a.cos() * radius / self.map.aspect(), cy + a.sin() * radius])
            })
            .collect()
    }

    /// The picture's width / height.
    pub fn aspect(&self) -> f32 {
        self.map.aspect()
    }

    /// Screen points per picture height, around texture point `t`.
    pub fn points_per_height(&self, t: [f32; 2]) -> f32 {
        let step = 0.01;
        (self.to_screen([t[0], t[1] + step]) - self.to_screen(t)).length() / step
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::Zeroable;

    #[test]
    fn screen_map_round_trip() {
        let rect = eframe::egui::Rect::from_min_size(eframe::egui::pos2(20.0, 30.0), eframe::egui::vec2(800.0, 600.0));
        let rotations = [([1.0, 0.0, 0.0, 1.0], [0.0, 0.0]), ([0.0, 1.0, -1.0, 0.0], [0.0, 1.0]), ([-1.0, 0.0, 0.0, -1.0], [1.0, 1.0]), ([0.0, -1.0, 1.0, 0.0], [1.0, 0.0])];
        for (rot, off) in rotations {
            let mut u = pipeline::Uniforms::zeroed();
            u.view = [0.6, 0.7, 0.45, 0.52];
            let angle = 0.2f32;
            u.straighten = [angle.cos(), angle.sin(), 1.4, 0.0];
            u.rot = rot;
            u.rot_off = [off[0], off[1], 0.0, 0.0];
            // Poly3 distortion, a little manual distortion and enlargement.
            u.lens_dist = [2.0, 0.05, 0.0, 0.0];
            u.lens_geo = [0.9, 1.0, 0.02, 1.05];
            u.lens_str = [1.0, 1.0, 0.0, 0.0];
            u.tca_r = [1.0, 0.0, 0.0, 0.0];
            u.tca_b = [1.0, 0.0, 0.0, 0.0];
            let map = ScreenMap::new(&u, rect, 1.5);
            for p in [eframe::egui::pos2(100.0, 100.0), eframe::egui::pos2(420.0, 330.0), eframe::egui::pos2(780.0, 600.0)] {
                let back = map.to_screen(map.to_texture(p));
                assert!((back - p).length() < 0.05, "{p:?} -> {back:?}");
            }
        }
    }
}
