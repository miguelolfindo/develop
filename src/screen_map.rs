//! Where a point on screen lies on the picture as the shader draws it, and back.

use develop_engine::{lens, pipeline, transform};

/// Where a point on screen lies on the stored picture and back, for the picture as the shader
/// draws it into `rect` with `u`'s view, straighten, rotation and lens correction.
pub struct ScreenMap {
    rect: eframe::egui::Rect,
    view: [f32; 4],
    straighten: [f32; 4],
    /// Perspective correction: shown -> picture, and picture -> shown (None when off).
    persp: Option<(transform::M3, transform::M3)>,
    rot: [f32; 4],
    rot_off: [f32; 2],
    lens: lens::Gpu,
    /// Stored picture width / height.
    aspect: f32,
}

impl ScreenMap {
    pub fn new(u: &pipeline::Uniforms, rect: eframe::egui::Rect, aspect: f32) -> Self {
        let lens = lens::Gpu {
            dist: u.lens_dist,
            geo: u.lens_geo,
            strength: u.lens_str,
            tca_r: u.tca_r,
            tca_b: u.tca_b,
            vig: u.vig,
            vig2: u.vig2,
            fringe: u.fringe,
            knots: u.knots,
        };
        let persp = (u.persp_info[0] > 0.5).then(|| {
            let back: transform::M3 = std::array::from_fn(|i| [u.persp[i][0], u.persp[i][1], u.persp[i][2]]);
            (back, transform::invert(&back).unwrap_or(back))
        });
        Self { rect, view: u.view, straighten: u.straighten, persp, rot: u.rot, rot_off: [u.rot_off[0], u.rot_off[1]], lens, aspect }
    }

    /// Where the lens put an output point (texture coordinates before lens correction).
    fn lens_source(&self, p: [f32; 2]) -> [f32; 2] {
        let g = self.lens.warp([p[0] - 0.5, p[1] - 0.5], self.aspect, self.lens.geo[3])[0];
        [g[0] + 0.5, g[1] + 0.5]
    }

    /// Screen point to stored-picture texture coordinates. Mirrors the start of `fs_main`.
    pub fn to_texture(&self, p: eframe::egui::Pos2) -> [f32; 2] {
        let d = self.to_picture(p);
        let r = self.rot;
        let out = [r[0] * d[0] + r[1] * d[1] + self.rot_off[0], r[2] * d[0] + r[3] * d[1] + self.rot_off[1]];
        self.lens_source(out)
    }

    /// Screen point to the displayed picture (0..1 across and down, before perspective
    /// correction, after lens correction).
    pub fn to_picture(&self, p: eframe::egui::Pos2) -> [f32; 2] {
        let v = [(p.x - self.rect.min.x) / self.rect.width(), (p.y - self.rect.min.y) / self.rect.height()];
        let frame = [(v[0] - 0.5) * self.view[0] + self.view[2], (v[1] - 0.5) * self.view[1] + self.view[3]];
        let q = [frame[0] - 0.5, frame[1] - 0.5];
        let [c, s, a, _] = self.straighten;
        let d = [c * q[0] - s * q[1] / a + 0.5, s * q[0] * a + c * q[1] + 0.5];
        match &self.persp {
            Some((back, _)) => match transform::apply(back, [(d[0] - 0.5) * a, d[1] - 0.5]) {
                Some(p) => [p[0] / a + 0.5, p[1] + 0.5],
                None => [-9.0, -9.0],
            },
            None => d,
        }
    }

    /// Texture coordinates back to the screen (the lens part solved by iteration).
    pub fn to_screen(&self, t: [f32; 2]) -> eframe::egui::Pos2 {
        self.picture_to_screen(self.texture_to_picture(t))
    }

    /// Stored-picture texture coordinates to the displayed picture (as `to_picture`).
    pub fn texture_to_picture(&self, t: [f32; 2]) -> [f32; 2] {
        let mut out = t;
        for _ in 0..12 {
            let got = self.lens_source(out);
            out = [out[0] + (t[0] - got[0]), out[1] + (t[1] - got[1])];
        }
        let r = self.rot;
        let p = [out[0] - self.rot_off[0], out[1] - self.rot_off[1]];
        [r[0] * p[0] + r[2] * p[1], r[1] * p[0] + r[3] * p[1]]
    }

    /// A point of the displayed picture to the screen.
    pub fn picture_to_screen(&self, d: [f32; 2]) -> eframe::egui::Pos2 {
        let [c, s, a, _] = self.straighten;
        let d = match &self.persp {
            Some((_, fwd)) => match transform::apply(fwd, [(d[0] - 0.5) * a, d[1] - 0.5]) {
                Some(p) => [p[0] / a + 0.5, p[1] + 0.5],
                None => [-9.0, -9.0],
            },
            None => d,
        };
        let d = [d[0] - 0.5, d[1] - 0.5];
        let q = [c * d[0] + s * d[1] / a, -s * a * d[0] + c * d[1]];
        let frame = [q[0] + 0.5, q[1] + 0.5];
        let v = [(frame[0] - self.view[2]) / self.view[0] + 0.5, (frame[1] - self.view[3]) / self.view[1] + 0.5];
        eframe::egui::pos2(self.rect.min.x + v[0] * self.rect.width(), self.rect.min.y + v[1] * self.rect.height())
    }

    /// The outline of a circle on the picture, as screen points.
    pub fn outline(&self, cx: f32, cy: f32, radius: f32) -> Vec<eframe::egui::Pos2> {
        (0..48)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 48.0;
                self.to_screen([cx + a.cos() * radius / self.aspect, cy + a.sin() * radius])
            })
            .collect()
    }

    /// The picture's width / height.
    pub fn aspect(&self) -> f32 {
        self.aspect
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
