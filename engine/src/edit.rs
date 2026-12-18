//! An edit as the GPU draws it: the sliders, the colour profile chosen for a photo, and the
//! shader settings (`Uniforms`) worked out from them. The desktop app and the tools without a
//! window use the same code, so a photo renders the same in each.

use std::path::PathBuf;

use crate::color::{KELVIN_DEFAULT, KELVIN_MAX, KELVIN_MIN};
use crate::dcp;
use crate::dvlp::VALUES;

#[derive(Clone, Copy, PartialEq)]
pub struct Adjust {
    pub kelvin: f32,
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub whites: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub blacks: f32,
}

impl Default for Adjust {
    fn default() -> Self {
        Self {
            kelvin: KELVIN_DEFAULT,
            exposure: 0.0,
            contrast: 1.0,
            saturation: 0.0,
            vibrance: 0.0,
            whites: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            blacks: 0.0,
        }
    }
}

impl Adjust {
    pub fn to_array(self) -> [f32; VALUES] {
        [
            self.kelvin,
            self.exposure,
            self.contrast,
            self.saturation,
            self.vibrance,
            self.whites,
            self.highlights,
            self.shadows,
            self.blacks,
        ]
    }

    pub fn from_array(v: [f32; VALUES]) -> Self {
        Self {
            kelvin: v[0].clamp(KELVIN_MIN, KELVIN_MAX),
            exposure: v[1].clamp(-5.0, 5.0),
            contrast: v[2].clamp(0.5, 2.0),
            saturation: v[3].clamp(-100.0, 100.0),
            vibrance: v[4].clamp(-100.0, 100.0),
            whites: v[5].clamp(-100.0, 100.0),
            highlights: v[6].clamp(-100.0, 100.0),
            shadows: v[7].clamp(-100.0, 100.0),
            blacks: v[8].clamp(-100.0, 100.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Profile {
    /// Scene-linear straight to the display: flat and dark, nothing added.
    Linear,
    /// Built-in base tone curve and colour.
    Standard,
    /// Develop's own measured camera profile (see profiles/README.md).
    Develop,
    /// An Adobe camera profile found on this computer (index into `App::dcps`).
    Dcp(usize),
}

/// Baseline exposure (stops) applied before the profile's tone curve.
/// It is not stored in the raw file or in the .dcp, so it is a constant here: +0.35 is
/// exactly what the camera-matching profiles cancel with their -0.35 offset. `--baseline` overrides it for testing.
pub const BASELINE_EXPOSURE: f32 = 0.35;

/// Unsharp-mask strength per unit of the Amount slider.
pub const SHARPEN_SCALE: f32 = 0.0295;

/// Extra baseline exposure (stops) for some cameras' raw files beyond the common one; models
/// not listed get 0.
pub const MODEL_BASELINE: [(&str, &str, f32); 3] = [("panasonic", "dc-g9", 0.33), ("panasonic", "dc-gh6", -0.27), ("panasonic", "dc-s5", -0.3)];

pub fn maker_baseline(make: &str, model: &str) -> f32 {
    let (make, model) = (make.to_lowercase(), model.to_lowercase());
    MODEL_BASELINE.iter().find(|(mk, md, _)| make.starts_with(mk) && model == *md).map_or(0.0, |&(_, _, ev)| ev)
}

/// Display levels assumed before a photo has been measured (Uniforms::scene).
pub const SCENE_DEFAULT: [f32; 4] = [0.2, 0.9, 0.3, 0.0];

/// Contrast slider units per doubling of the contrast factor: +100 is a
/// factor of 2^0.5.
pub const CONTRAST_UNITS: f32 = 200.0;

/// Extra contrast of the "Adobe Color (approx.)" profile, on top of Adobe Standard.
pub const ADOBE_COLOR_CONTRAST: f32 = 1.18;

/// Adobe camera profiles installed for `camera` (maker and model, as Adobe names them), Adobe
/// Standard first, then the camera-matching ones.
pub fn find_camera_profiles(camera: &str) -> Vec<(String, dcp::Dcp, f32)> {
    let mut roots = Vec::new();
    if let Some(program_data) = std::env::var_os("ProgramData") {
        roots.push(PathBuf::from(program_data).join("Adobe/CameraRaw/CameraProfiles"));
    }
    roots.push(PathBuf::from("/Library/Application Support/Adobe/CameraRaw/CameraProfiles"));

    let mut files = Vec::new();
    for root in roots {
        files.push(root.join("Adobe Standard").join(format!("{camera} Adobe Standard.dcp")));
        if let Ok(dir) = std::fs::read_dir(root.join("Camera").join(camera)) {
            let mut matching: Vec<PathBuf> = dir
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dcp")))
                .collect();
            matching.sort();
            files.extend(matching);
        }
    }

    let mut found = Vec::new();
    for file in files {
        if let Ok(profile) = dcp::load(&file) {
            let label = if profile.name.is_empty() {
                file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
            } else {
                profile.name.clone()
            };
            // "Adobe Color" is Adobe Standard plus a look that is not a loadable file. Offer an
            // approximation of it first: the same profile with extra contrast.
            if label == "Adobe Standard" {
                found.push(("Adobe Color (approx.)".to_owned(), profile.clone(), ADOBE_COLOR_CONTRAST));
            }
            found.push((label, profile, 1.0));
        }
    }
    found
}

/// Everything about the open photo, its geometry and its profile that the shader settings depend
/// on, besides the sliders themselves.
pub struct Frame<'a> {
    pub color: &'a crate::color::CameraColor,
    pub exif: &'a crate::lens::Exif,
    pub embedded: Option<&'a crate::lens::Embedded>,
    /// The picture as uploaded (stored orientation), in pixels.
    pub width: f32,
    pub height: f32,
    pub input_mode: u8,
    pub lens_db: &'a crate::lens::Database,
    /// The Lensfun lens matched to the photo, if any.
    pub lens_auto: Option<usize>,
    /// The profile as worked out by `profile_render`; None draws with the built-in one.
    pub render: Option<&'a crate::profile::ProfileRender>,
    pub quarter_turns: u8,
    pub angle: f32,
    /// Crop on the picture as stored (see crop.rs).
    pub crop: crate::crop::Rect,
    pub transform: crate::transform::Settings,
    pub sharpen_scale: f32,
    /// The photo's measured display levels (see `scene_levels`).
    pub scene: [f32; 4],
    pub scene2: [f32; 4],
}

impl Frame<'_> {
    /// The picture's size as shown: turned by the quarter turns.
    pub fn display_size(&self) -> (u32, u32) {
        let (w, h) = (self.width as u32, self.height as u32);
        if self.quarter_turns % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// The crop rectangle as it lies on the displayed (quarter-turned) picture.
    pub fn crop_display(&self) -> crate::crop::Rect {
        crate::crop::to_display(self.quarter_turns, self.crop)
    }

    /// Size in pixels of what is shown and exported: the displayed picture after cropping.
    pub fn output_size(&self) -> (u32, u32) {
        let (w, h) = self.display_size();
        let c = self.crop_display();
        (((w as f32 * (c[2] - c[0])).round() as u32).max(1), ((h as f32 * (c[3] - c[1])).round() as u32).max(1))
    }

    /// The crop as `render_full` wants it: x, y, width, height.
    pub fn crop_region(&self) -> [f32; 4] {
        let c = self.crop_display();
        [c[0], c[1], c[2] - c[0], c[3] - c[1]]
    }

    /// The lens's focal length in heights of the displayed picture (for the perspective
    /// correction).
    pub fn focal_heights(&self) -> f32 {
        let crop = self.lens_db.find_camera(&self.exif.make, &self.exif.model).map_or(1.0, |c| c.crop);
        let (w, h) = self.display_size();
        crate::transform::focal_heights(self.exif.focal, crop, h > w)
    }

    /// The perspective correction (picture -> shown), when the sliders change anything.
    pub fn persp_forward(&self) -> Option<crate::transform::M3> {
        (!crate::transform::is_identity(&self.transform)).then(|| crate::transform::forward(&self.transform, self.focal_heights()))
    }

    pub fn geometry(&self) -> crate::crop::Geometry {
        let (w, h) = self.display_size();
        crate::crop::Geometry::new(w as f32, h as f32, self.angle).with_perspective(self.persp_forward())
    }

    /// Whether the matched lens has its distortion corrected always (see lens::builtin_distortion).
    pub fn builtin_distortion(&self) -> bool {
        self.lens_auto.is_some_and(|i| crate::lens::builtin_distortion(&self.exif.make, &self.lens_db.lenses[i]))
    }

    /// Which lens correction `settings` turn on for this photo.
    pub fn lens_active(&self, settings: &crate::lens::LensSettings) -> crate::lens::Active {
        use crate::lens::{Active, Source};
        if !settings.enabled {
            return Active::None;
        }
        let lensfun = if settings.profile.is_empty() { self.lens_auto } else { self.lens_db.find_key(&settings.profile) };
        let embedded = self.embedded.is_some();
        match settings.source {
            Source::Auto => match lensfun {
                Some(i) => Active::Lensfun(i),
                None if embedded => Active::Embedded,
                None => Active::None,
            },
            Source::Lensfun => lensfun.map_or(Active::None, Active::Lensfun),
            Source::Embedded if embedded => Active::Embedded,
            Source::Embedded => Active::None,
        }
    }

    /// The shader settings for these sliders. `view` is the part of the picture to draw (size and
    /// centre in image-UV units); the viewport and export differ only in that and in who applies
    /// the sRGB encoding. Spots, masks, the curve, the Color Mixer and black & white are added
    /// on top (see `add_colour` and spots/masks `fill_uniforms`).
    #[allow(clippy::too_many_arguments)]
    pub fn uniforms(&self, view: [f32; 4], shader_encodes_srgb: bool, a: &Adjust, tint: f32, sharpen: [f32; 10], presence: [f32; 3], lens_settings: &crate::lens::LensSettings) -> crate::pipeline::Uniforms {
        use crate::{color, lens, masks, profile, spots, tone, transform};
        // Lenses whose distortion correction is always applied get it here.
        let builtin;
        let lens_settings = if !lens_settings.enabled && self.builtin_distortion() {
            builtin = lens::LensSettings { enabled: true, source: lens::Source::Lensfun, profile: String::new(), profile_distortion: 100.0, profile_vignetting: 0.0, ..lens_settings.clone() };
            &builtin
        } else {
            lens_settings
        };
        let active = self.lens_active(lens_settings);
        let lens_gpu = lens::Gpu::new(lens_settings, &active, self.lens_db, self.exif, self.embedded, self.width / self.height.max(1.0));
        // Tint: off the Planckian locus (see CameraColor::wb_gains_tinted).
        let gains = self.color.wb_gains_tinted(a.kelvin, tint);
        let min_gain = gains[0].min(gains[1]).min(gains[2]);
        let fallback;
        let render = match self.render {
            Some(render) => render,
            None => {
                fallback = profile::builtin(self.color, true);
                &fallback
            }
        };
        let rows = |m: &color::Mat3| [[m[0][0], m[0][1], m[0][2], 0.0], [m[1][0], m[1][1], m[1][2], 0.0], [m[2][0], m[2][1], m[2][2], 0.0]];
        let table_dims = |t: &Option<profile::GpuTable>| match t {
            Some(t) => [t.dims[0] as f32, t.dims[1] as f32, t.dims[2] as f32, if t.srgb_value_axis { 1.0 } else { 0.0 }],
            None => [1.0, 1.0, 1.0, 0.0],
        };
        let (rot, rot_off) = match self.quarter_turns % 4 {
            0 => ([1.0, 0.0, 0.0, 1.0], [0.0, 0.0]),
            1 => ([0.0, 1.0, -1.0, 0.0], [0.0, 1.0]),
            2 => ([-1.0, 0.0, 0.0, -1.0], [1.0, 1.0]),
            _ => ([0.0, -1.0, 1.0, 0.0], [1.0, 0.0]),
        };
        let persp = self.persp_forward();
        crate::pipeline::Uniforms {
            cam_to_work: rows(&render.cam_to_work),
            work_to_srgb: rows(&render.work_to_srgb),
            luma: [render.luma[0], render.luma[1], render.luma[2], a.vibrance * 0.01],
            wb: [gains[0], gains[1], gains[2], min_gain],
            basic: [(a.exposure + render.exposure_bias).exp2(), a.contrast, a.saturation * 0.01, if shader_encodes_srgb { 1.0 } else { 0.0 }],
            tone: [a.whites * 0.01, a.highlights * 0.01, a.shadows * 0.01, a.blacks * 0.01],
            view,
            rot,
            rot_off: [rot_off[0], rot_off[1], render.post_contrast, render.exposure_bias],
            profile: [render.curve_mode, render.pre_saturation, if render.hue_sat.is_some() { 1.0 } else { 0.0 }, if render.look.is_some() { 1.0 } else { 0.0 }],
            hue_sat_dims: table_dims(&render.hue_sat),
            look_dims: table_dims(&render.look),
            straighten: {
                let (w, h) = self.display_size();
                let g = crate::crop::Geometry::new(w as f32, h as f32, self.angle);
                [g.cos, g.sin, g.aspect, 0.0]
            },
            crop: self.crop_display(),
            input: [self.input_mode as f32, 0.0, render.curve_white, render.shadow_fade],
            presence: [presence[0] / 100.0, presence[1] / 100.0, presence[2] / 100.0, 0.0],
            lens_dist: lens_gpu.dist,
            lens_geo: lens_gpu.geo,
            lens_str: lens_gpu.strength,
            tca_r: lens_gpu.tca_r,
            tca_b: lens_gpu.tca_b,
            vig: lens_gpu.vig,
            vig2: lens_gpu.vig2,
            fringe: lens_gpu.fringe,
            knots: lens_gpu.knots,
            scene: self.scene,
            scene2: self.scene2,
            spot_info: [0.0; 4],
            spot_a: [[0.0; 4]; spots::MAX_SPOTS],
            spot_b: [[0.0; 4]; spots::MAX_SPOTS],
            spot_c: [[0.0; 4]; spots::MAX_SPOTS],
            spot_box: [[0.0; 4]; spots::MAX_SPOTS],
            spot_pts: [[0.0; 4]; spots::MAX_POINTS / 2],
            spot_g: [[0.0; 4]; spots::MAX_SPOTS],
            spot_t: [[0.0; 4]; spots::MAX_SPOTS],
            curve_lut: [[0.0; 4]; tone::LUT_SIZE / 4],
            curve_info: [0.0; 4],
            hsl: [[0.0; 4]; 6],
            hsl_info: [0.0; 4],
            mono_info: [0.0; 4],
            mono_mix: [[0.0; 4]; 2],
            mask_info: [0.0; 4],
            mask_vals: [[0.0; 4]; masks::MAX_MASKS * 3],
            mask_wb: [[0.0; 4]; masks::MAX_MASKS],
            persp: {
                let back = persp.and_then(|f| transform::invert(&f));
                back.map_or([[0.0; 4]; 3], |m| m.map(|r| [r[0], r[1], r[2], 0.0]))
            },
            persp_info: [if persp.is_some() { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
            srgb_to_work: {
                let inv = color::invert(&render.work_to_srgb).unwrap_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
                rows(&inv)
            },
            noise: [sharpen[4] * 0.01, sharpen[5] * 0.01, sharpen[6] * 0.01, sharpen[7] * 0.01],
            noise2: [sharpen[8] * 0.01, sharpen[9] * 0.01, 0.0, 0.0],
            sharpen: {
                let [amount, radius, detail, masking, ..] = sharpen;
                [
                    // Slightly less than proportional at the top, as measured.
                    amount * (1.0 - 0.0005 * amount) * self.sharpen_scale,
                    radius,
                    0.01 + 0.24 * (detail * 0.01).powf(1.5),
                    masking * 0.01 * 0.05,
                ]
            },
        }
    }

    /// The sliders with tone and presence at zero, for measuring the photo's levels.
    pub fn scene_uniforms(&self, a: &Adjust, tint: f32, lens_settings: &crate::lens::LensSettings) -> crate::pipeline::Uniforms {
        let blank = Adjust { contrast: 1.0, saturation: 0.0, vibrance: 0.0, whites: 0.0, highlights: 0.0, shadows: 0.0, blacks: 0.0, ..*a };
        self.uniforms([1.0, 1.0, 0.5, 0.5], true, &blank, tint, [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 50.0, 0.0, 50.0, 50.0], [0.0; 3], lens_settings)
    }

    /// Size of the small render the levels are measured on.
    pub fn scene_size(&self) -> (u32, u32) {
        let (w, h) = (self.width, self.height);
        if w >= h {
            (192, ((192.0 * h / w.max(1.0)) as u32).max(16))
        } else {
            (((192.0 * w / h.max(1.0)) as u32).max(16), 192)
        }
    }
}

/// The photo's display levels from a small render with `Frame::scene_uniforms`: `scene` (share
/// of bright pixels, 98th percentile, median, 99.7th percentile) and `scene2` (98th percentile of
/// the darkest channel). None for an empty render; `scene2` alone when the levels are empty.
pub fn scene_levels(rgb: &[u16]) -> (Option<[f32; 4]>, Option<[f32; 4]>) {
    let mut levels: Vec<f32> = rgb.chunks_exact(3).map(|p| (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 65535.0).collect();
    let mut darkest: Vec<f32> = rgb.chunks_exact(3).map(|p| p[0].min(p[1]).min(p[2]) as f32 / 65535.0).collect();
    darkest.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let scene2 = darkest.get(darkest.len() * 98 / 100).map(|&d| [d, 0.0, 0.0, 0.0]);
    if levels.is_empty() {
        return (None, scene2);
    }
    levels.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = levels.len();
    let bright = levels.iter().filter(|&&l| l > 176.0 / 255.0).count() as f32 / n as f32;
    (Some([bright, levels[(n * 98 / 100).min(n - 1)], levels[n / 2], levels[(n * 997 / 1000).min(n - 1)]]), scene2)
}

/// Put the tone curve, the Color Mixer and black & white into the shader settings.
pub fn add_colour(u: &mut crate::pipeline::Uniforms, curve: &[[f32; 2]], regions: &[f32; 4], hsl: &[[f32; 8]; 3], mono: bool, mono_mix: &[f32; 8]) {
    use crate::tone;
    if !tone::curve_is_identity(curve, regions) {
        for (i, v) in tone::lut(curve, regions).iter().enumerate() {
            u.curve_lut[i / 4][i % 4] = *v;
        }
        u.curve_info[0] = 1.0;
    }
    if hsl.iter().flatten().any(|v| v.abs() > 1e-3) {
        u.hsl = tone::hsl_uniform(hsl);
        u.hsl_info[0] = 1.0;
    }
    if mono {
        u.mono_info[0] = 1.0;
        for (i, v) in mono_mix.iter().enumerate() {
            u.mono_mix[i / 4][i % 4] = v / 100.0;
        }
    }
}

/// The profile tables and matrices for `profile`. `kelvin` matters for Adobe's and Develop's own
/// profiles; `baseline` is the exposure added for raw files (see `Opened::baseline`).
#[allow(clippy::too_many_arguments)]
pub fn profile_render(
    profile: Profile,
    color: &crate::color::CameraColor,
    own: Option<&crate::profile::Own>,
    dcps: &[(String, dcp::Dcp, f32)],
    kelvin: f32,
    shadow_fade: f32,
    baseline: f32,
    file_baseline: Option<f32>,
    input_mode: u8,
) -> crate::profile::ProfileRender {
    use crate::profile;
    let fade = if profile == Profile::Develop { shadow_fade } else { 0.0 };
    let mut render = match profile {
        Profile::Linear => profile::builtin(color, false),
        Profile::Standard => profile::builtin(color, true),
        Profile::Develop => match own {
            Some(own) => profile::from_own(own, color, kelvin, baseline, fade / 100.0),
            None => profile::builtin(color, true),
        },
        Profile::Dcp(i) => match dcps.get(i) {
            Some((_, d, contrast)) => profile::from_dcp(d, color, kelvin, baseline, *contrast),
            None => profile::builtin(color, true),
        },
    };
    if input_mode == 2 {
        // A finished picture is already in sRGB with its tone curve: no camera matrix,
        // no base curve, whatever the profile choice says.
        render = profile::builtin(color, false);
        render.cam_to_work = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        render.pre_saturation = 1.0;
    } else if !matches!(profile, Profile::Dcp(_) | Profile::Develop) {
        render.exposure_bias += file_baseline.unwrap_or(0.0);
    }
    render
}

/// The profile a newly opened photo starts with: Develop's own, except for DNGs from phones,
/// drones and other cameras without a measured profile, which keep the older default (Adobe's
/// profile when installed, else Standard).
pub fn default_profile(path: &std::path::Path, camera: &str, own: Option<&crate::profile::Own>, dcps: &[(String, dcp::Dcp, f32)]) -> Profile {
    // DNGs written by phones, drones and other cameras carry their own colour data,
    // which the general correction was not made for. A DNG converted from a raw of
    // one of these makers looks like that raw.
    const RAW_MAKERS: [&str; 7] = ["canon", "nikon", "sony", "fujifilm", "panasonic", "olympus", "om"];
    let native_dng = crate::files::extension_of(path) == "dng" && !RAW_MAKERS.iter().any(|m| camera.split(' ').next().is_some_and(|w| w.eq_ignore_ascii_case(m)));
    let measured = own.is_some_and(|own| !own.is_general());
    if measured || !native_dng {
        Profile::Develop
    } else {
        older_default(dcps)
    }
}

/// What new photos opened with before 0.5.5: Adobe's profile when installed, else Standard.
pub fn older_default(dcps: &[(String, dcp::Dcp, f32)]) -> Profile {
    if dcps.is_empty() {
        Profile::Standard
    } else {
        Profile::Dcp(0)
    }
}

/// A profile by the name saved in a `.dvlp` file, if this computer has it.
pub fn profile_named(label: &str, dcps: &[(String, dcp::Dcp, f32)]) -> Option<Profile> {
    match label {
        "Linear" => Some(Profile::Linear),
        "Standard" => Some(Profile::Standard),
        "Develop" => Some(Profile::Develop),
        label => dcps.iter().position(|(l, _, _)| l == label).map(Profile::Dcp),
    }
}

/// The profile a saved edit asks for (`saved` is the name in its `.dvlp` file).
pub fn saved_profile(saved: &str, default: Profile, dcps: &[(String, dcp::Dcp, f32)]) -> Profile {
    match saved {
        // Never chosen: what new photos open with.
        crate::dvlp::DEFAULT_PROFILE => default,
        // The same before 0.5.5.
        "" => older_default(dcps),
        // A profile this computer does not have looks like Standard, as it always has.
        label => profile_named(label, dcps).unwrap_or(Profile::Standard),
    }
}
