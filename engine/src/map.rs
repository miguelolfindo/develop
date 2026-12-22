//! Where a point of the picture as stored lies in the picture as shown, and back: the same steps
//! the shader takes (lens, quarter turns, perspective, straightening).

use crate::{lens, pipeline, transform};

pub struct PictureMap {
    /// Cos and sin of the angle, and the displayed picture's width / height.
    straighten: [f32; 4],
    /// Perspective correction: shown -> picture, and picture -> shown (None when off).
    persp: Option<(transform::M3, transform::M3)>,
    rot: [f32; 4],
    rot_off: [f32; 2],
    lens: lens::Gpu,
    /// Stored picture width / height.
    aspect: f32,
}

impl PictureMap {
    pub fn new(u: &pipeline::Uniforms, aspect: f32) -> Self {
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
        Self { straighten: u.straighten, persp, rot: u.rot, rot_off: [u.rot_off[0], u.rot_off[1]], lens, aspect }
    }

    /// The stored picture's width / height.
    pub fn aspect(&self) -> f32 {
        self.aspect
    }

    /// Where the lens put an output point (texture coordinates before lens correction).
    fn lens_source(&self, p: [f32; 2]) -> [f32; 2] {
        let g = self.lens.warp([p[0] - 0.5, p[1] - 0.5], self.aspect, self.lens.geo[3])[0];
        [g[0] + 0.5, g[1] + 0.5]
    }

    /// A point of the straightened frame (0..1 = the whole picture) to the displayed picture (0..1
    /// across and down, before perspective correction, after lens correction).
    pub fn frame_to_picture(&self, frame: [f32; 2]) -> [f32; 2] {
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

    /// `frame_to_picture`, back.
    pub fn picture_to_frame(&self, d: [f32; 2]) -> [f32; 2] {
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
        [q[0] + 0.5, q[1] + 0.5]
    }

    /// A point of the displayed picture to stored-picture texture coordinates.
    pub fn picture_to_texture(&self, d: [f32; 2]) -> [f32; 2] {
        let r = self.rot;
        self.lens_source([r[0] * d[0] + r[1] * d[1] + self.rot_off[0], r[2] * d[0] + r[3] * d[1] + self.rot_off[1]])
    }

    /// `picture_to_texture`, back (the lens part solved by iteration).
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
}
