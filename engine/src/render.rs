//! Rendering a photo with its edit, without a window: open the file, set up the profile, the
//! heal spots and the masks, and draw it on the GPU, the same way the desktop app does.

use std::path::Path;

use crate::dvlp::Saved;
use crate::edit::{self, Adjust};
use crate::pipeline::ImageRenderer;
use crate::{color, crop, lens, masks, profile, raw, spots};

/// What to ask of a graphics chip: the usual limits and the biggest pictures it takes; of a phone or
/// a basic chip (OpenGL) that has less of something, what it has. An error when that is too little to
/// draw with.
pub fn limits(adapter: &wgpu::Adapter) -> Result<wgpu::Limits, String> {
    let has = adapter.limits();
    // The whole edit goes to the GPU in one block, which small graphics chips may not take.
    let (needs, takes) = (std::mem::size_of::<crate::pipeline::Uniforms>() as u32, has.max_uniform_buffer_binding_size);
    if takes < needs {
        let info = adapter.get_info();
        return Err(format!("{} ({:?}) is too limited ({takes} of {needs} bytes for the settings).", info.name, info.backend));
    }
    let usual = wgpu::Limits::default();
    let limits = if usual.check_limits(&has) { usual } else { has.clone() };
    Ok(wgpu::Limits { max_texture_dimension_2d: has.max_texture_dimension_2d, ..limits })
}

/// A GPU connection made without a window.
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// The graphics chip, and what it is used through.
    pub name: String,
}

impl Gpu {
    /// The GPU, with the limits the desktop app uses. `software` asks for the processor-based
    /// fallback adapter (for machines without a usable graphics chip).
    pub fn new(software: bool) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::util::backend_bits_from_env().unwrap_or(wgpu::Backends::PRIMARY | wgpu::Backends::GL), ..Default::default() });
        let ask = |fallback: bool| {
            block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: fallback,
            }))
        };
        // Processor-based graphics: Vulkan's (lavapipe) when installed, else OpenGL's
        // (llvmpipe), which is not reported as a fallback adapter but runs on the processor.
        let adapter = match software {
            true => ask(true).or_else(|| ask(false).filter(|a| a.get_info().device_type == wgpu::DeviceType::Cpu)),
            false => ask(false),
        }
        .ok_or("No graphics adapter was found.")?;
        let info = adapter.get_info();
        let name = format!("{} ({:?})", info.name, info.backend);
        let limits = limits(&adapter)?;
        let (device, queue) = block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("develop engine"),
                required_features: wgpu::Features::empty(),
                required_limits: limits,
            },
            None,
        ))
        .map_err(|e| format!("The graphics device could not be opened: {e}"))?;
        Ok(Self { device, queue, name })
    }

    pub fn max_texture(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }
}

/// Wait for a future without an async runtime (wgpu's requests complete on their own).
pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn noop(_: *const ()) {}
    fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// A rendered photo: 16-bit RGB, row by row, with its shot details.
pub struct Rendered {
    pub rgb: Vec<u16>,
    pub width: u32,
    pub height: u32,
    pub photo: crate::meta::PhotoMeta,
    /// What AI noise reduction did, when it was asked for.
    pub denoise_note: Option<String>,
}

/// Render `path` with `saved` (None: as it opens, with no edit) at full size.
pub fn render(gpu: &Gpu, lens_db: &lens::Database, path: &Path, saved: Option<&Saved>) -> Result<Rendered, String> {
    let mut photo = Photo::open(gpu, lens_db, path, saved, 0.0)?;
    let (rgb, width, height) = photo.render_full(gpu)?;
    Ok(Rendered { rgb, width, height, photo: photo.photo, denoise_note: photo.denoise_note })
}

/// A crop that cuts nothing off.
const EVERYTHING: [f32; 4] = [-99.0, -99.0, 99.0, 99.0];

/// `Frame::scene2` before a photo has been measured.
const SCENE2_DEFAULT: [f32; 4] = [0.8, 0.0, 0.0, 0.0];

/// A photo opened with its edit and kept on the GPU, so it can be drawn more than once (for
/// example at other white balances, as Auto white balance does).
pub struct Photo<'a> {
    lens_db: &'a lens::Database,
    renderer: ImageRenderer,
    pub color: color::CameraColor,
    exif: lens::Exif,
    embedded: Option<lens::Embedded>,
    width: f32,
    height: f32,
    input_mode: u8,
    lens_auto: Option<usize>,
    own: Option<profile::Own>,
    dcps: Vec<(String, crate::dcp::Dcp, f32)>,
    profile_choice: edit::Profile,
    baseline: f32,
    file_baseline: Option<f32>,
    /// The sliders. Change `kelvin`, `exposure` (or `tint` in `edit`) and draw again.
    pub adjust: Adjust,
    /// The edit as applied (camera orientation filled in, crop refit to the geometry).
    pub edit: Saved,
    grids: Vec<Option<spots::HealGrid>>,
    drawn: masks::Drawn,
    /// The stroke being painted, and on which mask (see `paint_view`). Setting an edit ends it.
    pub painting: Option<(usize, masks::Stroke)>,
    /// The mask to show in red on a screen.
    pub shown_mask: Option<usize>,
    /// The small copy of the picture that healing and masks are worked out on.
    preview: spots::Preview,
    /// How the camera was held (quarter turns), and how much smaller the picture is than the photo.
    camera_turns: u8,
    shrunk: f32,
    default_profile: edit::Profile,
    /// What the levels (`scene`) were measured for.
    scene_for: Option<(edit::Profile, Box<crate::pipeline::Uniforms>)>,
    scene: [f32; 4],
    scene2: [f32; 4],
    noise: raw::Noise,
    profile: profile::ProfileRender,
    /// What `profile` was worked out for: the profile, temperature and shadow fade.
    profile_for: (edit::Profile, f32, f32),
    pub photo: crate::meta::PhotoMeta,
    /// What AI noise reduction did, when it was asked for.
    pub denoise_note: Option<String>,
    /// How bright the recorded picture is, before any edit (see `raw::Levels`).
    pub levels: raw::Levels,
    /// Stops the camera recorded below its usual exposure on purpose (see
    /// `DecodedImage::exposure_compensation`), for judging how much a dark shot needs pushing.
    pub exposure_compensation: f32,
}

impl<'a> Photo<'a> {
    /// Open `path` with `saved` (None: as it opens, with no edit). `exposure_shift` is added to
    /// the exposure after the edit is applied (for measuring only; the edit is not changed).
    pub fn open(gpu: &Gpu, lens_db: &'a lens::Database, path: &Path, saved: Option<&Saved>, exposure_shift: f32) -> Result<Self, String> {
        let image = raw::load_with(path, gpu.max_texture(), saved.is_some_and(|s| s.denoise), saved.map_or(1.0, |s| s.denoise_amount / 100.0))?;
        let renderer = ImageRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Bgra8Unorm);
        Self::from_image(gpu, renderer, lens_db, path, image, saved, exposure_shift)
    }

    /// `open` for a picture already read (`path` is only its name), drawn with `renderer`.
    pub fn from_image(gpu: &Gpu, mut renderer: ImageRenderer, lens_db: &'a lens::Database, path: &Path, image: raw::DecodedImage, saved: Option<&Saved>, exposure_shift: f32) -> Result<Self, String> {
        let levels = raw::levels(&image.mips);
        renderer.upload(&gpu.device, &gpu.queue, &image.mips);
        let color = color::CameraColor::new(image.xyz_to_cam, image.as_shot_wb);
        let own = profile::own(&image.camera);
        let dcps = edit::find_camera_profiles(&image.camera);
        let default_profile = edit::default_profile(path, &image.camera, own.as_ref(), &dcps);
        let baseline = edit::opening_exposure(image.baseline_exposure, &image.exif.make, &image.exif.model, image.exposure_compensation);
        let profile_for = (default_profile, color.as_shot_kelvin, crate::dvlp::SHADOW_FADE_DEFAULT);
        let render = edit::profile_render(profile_for.0, &color, own.as_ref(), &dcps, profile_for.1, profile_for.2, baseline, image.baseline_exposure, image.input_mode);
        renderer.set_profile(&gpu.device, &gpu.queue, &render);
        let mut photo = Photo {
            lens_db,
            renderer,
            exif: image.exif.clone(),
            embedded: image.embedded,
            width: image.mips[0].width as f32,
            height: image.mips[0].height as f32,
            input_mode: image.input_mode,
            lens_auto: lens_db.auto_match(&image.exif),
            own,
            dcps,
            profile_choice: default_profile,
            baseline,
            file_baseline: image.baseline_exposure,
            adjust: Adjust { kelvin: color.as_shot_kelvin, ..Adjust::default() },
            edit: crate::dvlp::starting(color.as_shot_kelvin, image.input_mode == 2),
            color,
            grids: Vec::new(),
            drawn: masks::Drawn::default(),
            painting: None,
            shown_mask: None,
            // Heal spots and masks are drawn on a reduced copy of the picture.
            preview: spots::Preview::from_mips(&image.mips, 2400),
            camera_turns: image.quarter_turns,
            shrunk: edit::shrunk(image.mips[0].width.max(image.mips[0].height), image.full_width.max(image.full_height)),
            default_profile,
            scene_for: None,
            scene: edit::SCENE_DEFAULT,
            scene2: SCENE2_DEFAULT,
            noise: image.noise,
            profile: render,
            profile_for,
            photo: image.photo,
            denoise_note: image.denoise_note,
            levels,
            exposure_compensation: image.exposure_compensation,
        };
        photo.set_edit(gpu, saved, exposure_shift)?;
        Ok(photo)
    }

    /// Put `saved` on the photo (None: as it opens, with no edit), for the next drawing. Only what
    /// the change touches is worked out again, so it can follow a slider.
    pub fn set_edit(&mut self, gpu: &Gpu, saved: Option<&Saved>, exposure_shift: f32) -> Result<(), String> {
        self.apply_edit(gpu, saved, exposure_shift, false);
        self.measure_scene(gpu)
    }

    /// `set_edit` without measuring the photo's levels for it. `moving`: something is being dragged, a
    /// mask's area perhaps.
    fn apply_edit(&mut self, gpu: &Gpu, saved: Option<&Saved>, exposure_shift: f32, moving: bool) {
        self.painting = None;
        // The photo as it opens, then its saved edit on top.
        let as_shot = self.color.as_shot_kelvin;
        self.adjust = Adjust { kelvin: as_shot, ..Adjust::default() };
        // The same starting edit the server gives a phone (see dvlp::starting).
        self.edit = Saved { quarter_turns: self.camera_turns, ..crate::dvlp::starting(as_shot, self.input_mode == 2) };
        self.profile_choice = self.default_profile;
        if let Some(saved) = saved {
            let mut values = saved.values;
            if values[0] <= 0.0 {
                values[0] = as_shot;
            }
            self.adjust = Adjust::from_array(values);
            // 255 (settings in their stored form) means the camera's own orientation.
            let quarter_turns = if saved.quarter_turns < 4 { saved.quarter_turns } else { self.camera_turns % 4 };
            self.edit = Saved { quarter_turns, ..saved.clone() };
            self.profile_choice = edit::saved_profile(&saved.profile, self.default_profile, &self.dcps);
        }
        if exposure_shift != 0.0 {
            self.adjust.exposure = (self.adjust.exposure + exposure_shift).clamp(-5.0, 5.0);
        }
        self.sync_profile(gpu);

        let n = self.edit.spots.len().min(spots::MAX_SPOTS);
        // Found by what they depend on, not by place: taking an early spot away moves the later
        // ones up without changing them.
        let mut had = std::mem::take(&mut self.grids);
        for i in 0..n {
            if self.edit.spots[i].clone {
                self.grids.push(None);
                continue;
            }
            let key = spots::heal_key(&self.edit.spots, i, &self.preview);
            let same = |g: &Option<spots::HealGrid>| g.as_ref().is_some_and(|g| g.key == key);
            let grid = if had.get(i).is_some_and(same) {
                had[i].take()
            } else {
                let grid = match had.iter().position(same) {
                    Some(j) => had[j].clone(),
                    None => Some(self.preview.heal_grid(&self.edit.spots, i, &self.grids)),
                };
                if let Some(grid) = &grid {
                    self.renderer.write_heal_grid(&gpu.queue, i, grid);
                }
                grid
            };
            self.grids.push(grid);
        }
        self.sync_masks(gpu, moving);
        // A straightened or perspective-corrected photo's crop is fit inside the picture again.
        if !crate::transform::is_identity(&self.edit.transform) || self.edit.angle != 0.0 {
            let inside = self.frame().geometry().constrain(crop::to_display(self.edit.quarter_turns, self.edit.crop));
            self.edit.crop = crop::to_stored(self.edit.quarter_turns, inside);
        }
    }

    /// Bring the masks' pictures on the GPU up to date.
    fn sync_masks(&mut self, gpu: &Gpu, moving: bool) {
        if self.edit.masks.is_empty() {
            return;
        }
        let drawn = &mut self.drawn;
        drawn.sync(&self.edit.masks, self.painting.as_ref().map(|(i, s)| (*i, s)), moving, &self.preview);
        let (w, h) = drawn.size;
        if w == 0 || h == 0 {
            return;
        }
        let mut pending = std::mem::take(&mut drawn.pending);
        if drawn.gpu_size != (w, h) {
            self.renderer.set_mask_size(&gpu.device, w as u32, h as u32);
            drawn.gpu_size = (w, h);
            pending = (0..drawn.layers.len()).map(|i| (i, 0, h)).collect();
        }
        let mut zeros = Vec::new();
        for (i, y0, y1) in pending {
            let data = &drawn.layers[i].data;
            if data.is_empty() && zeros.is_empty() {
                zeros = vec![0u8; w * h];
            }
            self.renderer.write_mask_rows(&gpu.queue, i, if data.is_empty() { &zeros } else { data }, y0, y1);
        }
    }

    /// Work the profile out again when it, the temperature or the shadow fade has changed.
    fn sync_profile(&mut self, gpu: &Gpu) {
        let wanted = (self.profile_choice, self.adjust.kelvin, self.edit.shadow_fade);
        if self.profile_for != wanted {
            self.profile = edit::profile_render(wanted.0, &self.color, self.own.as_ref(), &self.dcps, wanted.1, wanted.2, self.baseline, self.file_baseline, self.input_mode);
            self.renderer.set_profile(&gpu.device, &gpu.queue, &self.profile);
            self.profile_for = wanted;
        }
    }

    /// What to draw to measure the photo's levels for the edit as it is, and at what size: a small
    /// picture with the tone sliders at zero. None when they are measured already.
    fn scene_wanted(&self) -> Option<(Box<crate::pipeline::Uniforms>, u32, u32)> {
        // Worked out from the edit alone, never from what was drawn before, so the same edit always
        // looks the same.
        let frame = edit::Frame { scene: edit::SCENE_DEFAULT, scene2: SCENE2_DEFAULT, ..self.frame() };
        let uniforms = Box::new(frame.scene_uniforms(&self.adjust, self.edit.tint, &self.edit.lens));
        if self.scene_for.as_ref().is_some_and(|(profile, u)| *profile == self.profile_choice && bytemuck::bytes_of(&**u) == bytemuck::bytes_of(&*uniforms)) {
            return None;
        }
        let (w, h) = frame.scene_size();
        Some((uniforms, w, h))
    }

    /// Take the levels from `small`, the picture `scene_wanted` asked for.
    fn set_scene(&mut self, uniforms: Box<crate::pipeline::Uniforms>, small: &[u16]) {
        let (scene, scene2) = edit::scene_levels(small);
        self.scene = scene.unwrap_or(edit::SCENE_DEFAULT);
        self.scene2 = scene2.unwrap_or(SCENE2_DEFAULT);
        self.scene_for = Some((self.profile_choice, uniforms));
    }

    /// Measure the photo's levels, unless they are for this edit already.
    fn measure_scene(&mut self, gpu: &Gpu) -> Result<(), String> {
        let Some((uniforms, w, h)) = self.scene_wanted() else { return Ok(()) };
        let small = self.renderer.render_full(&gpu.device, &gpu.queue, &uniforms, w, h, [0.0, 0.0, 1.0, 1.0])?;
        self.set_scene(uniforms, &small);
        Ok(())
    }

    fn frame(&self) -> edit::Frame<'_> {
        edit::Frame {
            color: &self.color,
            exif: &self.exif,
            embedded: self.embedded.as_ref(),
            width: self.width,
            height: self.height,
            input_mode: self.input_mode,
            lens_db: self.lens_db,
            lens_auto: self.lens_auto,
            render: Some(&self.profile),
            quarter_turns: self.edit.quarter_turns,
            angle: self.edit.angle,
            crop: self.edit.crop,
            transform: self.edit.transform,
            sharpen_scale: edit::SHARPEN_SCALE,
            scene: self.scene,
            scene2: self.scene2,
            noise: self.noise,
            shrunk: self.shrunk,
        }
    }

    /// The shader settings for the whole edit. `view`: the part of the picture to draw (size and
    /// centre; see `Frame::uniforms`).
    fn uniforms(&self, view: [f32; 4]) -> crate::pipeline::Uniforms {
        let (adjust, edit) = (&self.adjust, &self.edit);
        let mut u = self.frame().uniforms(view, true, adjust, edit.tint, edit.sharpen, edit.presence, &edit.lens);
        let current: Vec<Option<&spots::HealGrid>> = self.grids.iter().map(Option::as_ref).collect();
        spots::fill_uniforms(&edit.spots, &current, self.width / self.height.max(1.0), &mut u);
        if !edit.masks.is_empty() && self.drawn.gpu_size.0 > 0 {
            let color = &self.color;
            masks::fill_uniforms(&edit.masks, self.painting.as_ref().map(|p| p.0), adjust.kelvin, edit.tint, edit::CONTRAST_UNITS, |k, t| color.wb_gains_tinted(k, t), &mut u);
        }
        edit::add_colour(&mut u, &edit.curve, &edit.regions, &edit.hsl, edit.mono, &edit.mono_mix);
        u
    }

    /// `uniforms` for a part of the picture on a screen: with the mask to show, and the whole
    /// picture when not `cropped`.
    fn for_screen(&self, region: [f32; 4], cropped: bool) -> crate::pipeline::Uniforms {
        let mut u = self.uniforms(Self::view(region));
        if !cropped {
            u.crop = EVERYTHING;
        }
        if let Some(i) = self.shown_mask.filter(|&i| i < self.edit.masks.len() && self.drawn.gpu_size.0 > 0) {
            u.mask_info[1] = (i + 1) as f32;
        }
        u
    }

    /// `render_view` while a stroke is being painted (`painting`): only what was painted since the
    /// last time is worked out, and nothing else of the edit.
    pub fn paint_view(&mut self, gpu: &Gpu, region: [f32; 4], width: u32, height: u32, cropped: bool) -> Result<Vec<u8>, String> {
        self.sync_masks(gpu, false);
        self.render_view(gpu, region, width, height, cropped)
    }

    /// The stroke being painted is done: it goes on its mask as `stroke` (as it is stored).
    pub fn paint_done(&mut self, stroke: masks::Stroke) {
        let Some((i, _)) = self.painting.take() else { return };
        let Some(m) = self.edit.masks.get_mut(i) else { return };
        self.drawn.finish(i, &m.strokes, &stroke, &self.preview);
        m.strokes.push(stroke);
    }

    /// Draw the photo as it opens, unedited, in the edit's shape (turns, crop, straightening and
    /// perspective) and profile: the "before" to compare with. See `render_view` for the rest.
    pub fn render_before(&mut self, gpu: &Gpu, region: [f32; 4], width: u32, height: u32, cropped: bool) -> Result<Vec<u8>, String> {
        let start = crate::dvlp::starting(self.color.as_shot_kelvin, self.input_mode == 2);
        let mut u = self.frame().uniforms(Self::view(region), true, &Adjust::from_array(start.values), start.tint, start.sharpen, start.presence, &start.lens);
        if !cropped {
            u.crop = EVERYTHING;
        }
        self.renderer.render_view(&gpu.device, &gpu.queue, &u, width, height)
    }

    /// `region` (x, y, width, height) as `Frame::uniforms` takes it: size, then centre.
    fn view(region: [f32; 4]) -> [f32; 4] {
        [region[2], region[3], region[0] + region[2] * 0.5, region[1] + region[3] * 0.5]
    }

    /// The crop on the displayed picture (x0, y0, x1, y1), fitted inside it.
    pub fn crop_display(&self) -> crop::Rect {
        self.frame().crop_display()
    }

    /// Where points of the picture lie, stored and shown.
    pub fn map(&self) -> crate::map::PictureMap {
        crate::map::PictureMap::new(&self.uniforms([1.0, 1.0, 0.5, 0.5]), self.width / self.height.max(1.0))
    }

    /// `spots::add` on this photo: `list` is any list of spots, not only the ones drawn now.
    pub fn add_spot(&self, list: &mut Vec<spots::Spot>, path: &[[f32; 2]], brush: &spots::Spot) -> Option<usize> {
        let mut grids: Vec<Option<spots::HealGrid>> = Vec::with_capacity(list.len());
        for i in 0..list.len() {
            let grid = (!list[i].clone).then(|| {
                let key = spots::heal_key(list, i, &self.preview);
                self.grids.iter().flatten().find(|g| g.key == key).cloned().unwrap_or_else(|| self.preview.heal_grid(list, i, &grids))
            });
            grids.push(grid);
        }
        spots::add(list, path, brush, &self.preview, &grids, self.width / self.height.max(1.0))
    }

    /// Upright: the Vertical, Horizontal and angle that make the photo's lines stand straight, from
    /// `drawn` lines (on the displayed picture) or, when there are none, the photo's own. None when
    /// it has no lines to go by.
    pub fn upright(&self, mode: crate::transform::Upright, drawn: Vec<crate::transform::Line>) -> Option<(f32, f32, f32)> {
        let frame = self.frame();
        let lines = if drawn.is_empty() { crate::transform::photo_lines(&self.preview, &frame, &self.adjust, &self.edit.lens) } else { drawn };
        let (w, h) = frame.display_size();
        (!lines.is_empty()).then(|| crate::transform::solve(&lines, w as f32 / h.max(1) as f32, frame.focal_heights(), mode))
    }

    /// The lens profile matched to the photo, if any.
    pub fn lens_name(&self) -> Option<&str> {
        self.lens_auto.map(|i| self.lens_db.lenses[i].model.as_str())
    }

    /// The displayed picture's shape with this edit's turns, straightening and perspective.
    pub fn geometry(&self) -> crop::Geometry {
        self.frame().geometry()
    }

    /// Draw a part of the picture for a screen, `width` x `height` pixels of 8-bit RGBA. `region`
    /// is x, y, width and height in the straightened frame (0..1 = the whole picture, as in
    /// `Frame::crop_region`) and may reach outside it; what shows no picture is transparent.
    /// `cropped`: leave out what the crop cuts off, as in the finished photo.
    pub fn render_view(&mut self, gpu: &Gpu, region: [f32; 4], width: u32, height: u32, cropped: bool) -> Result<Vec<u8>, String> {
        self.sync_profile(gpu);
        let u = self.for_screen(region, cropped);
        self.renderer.render_view(&gpu.device, &gpu.queue, &u, width, height)
    }

    /// `set_edit` and `render_view` in one, for a slider on the move: the picture is drawn with the
    /// levels of the step before (hardly ever visible), while the ones for `saved` are measured in
    /// the same go, so there is one wait for the GPU instead of two. Once the slider rests, draw
    /// with `set_edit` and `render_view`: the levels are then ready, and the picture exact.
    #[allow(clippy::too_many_arguments)]
    pub fn render_moving(&mut self, gpu: &Gpu, saved: Option<&Saved>, region: [f32; 4], width: u32, height: u32, cropped: bool) -> Result<Vec<u8>, String> {
        self.apply_edit(gpu, saved, 0.0, true);
        let u = self.for_screen(region, cropped);
        let wanted = self.scene_wanted();
        let (view, small) = self.renderer.render_view_and(&gpu.device, &gpu.queue, &u, width, height, wanted.as_ref().map(|(u, w, h)| (&**u, *w, *h)))?;
        if let (Some((uniforms, _, _)), Some(small)) = (wanted, small) {
            self.set_scene(uniforms, &small);
        }
        Ok(view)
    }

    /// The finished picture's size at full resolution.
    pub fn output_size(&self) -> (u32, u32) {
        self.frame().output_size()
    }

    /// Draw at full size.
    pub fn render_full(&mut self, gpu: &Gpu) -> Result<(Vec<u16>, u32, u32), String> {
        let (w, h) = self.output_size();
        self.render_at(gpu, w, h).map(|rgb| (rgb, w, h))
    }

    /// The photo for Auto (see auto.rs), which then works on its sliders.
    pub fn canvas<'p>(&'p mut self, gpu: &'p Gpu) -> impl crate::auto::Canvas + use<'p, 'a> {
        OnGpu { photo: self, gpu }
    }

    /// Draw the whole picture at `width` x `height` (straight from the GPU, no resizing after).
    pub fn render_at(&mut self, gpu: &Gpu, width: u32, height: u32) -> Result<Vec<u16>, String> {
        // The profile depends on the white balance, which may have been changed in `adjust`.
        self.sync_profile(gpu);
        let u = self.uniforms([1.0, 1.0, 0.5, 0.5]);
        let region = self.frame().crop_region();
        self.renderer.render_full(&gpu.device, &gpu.queue, &u, width, height, region)
    }
}

struct OnGpu<'p, 'a> {
    photo: &'p mut Photo<'a>,
    gpu: &'p Gpu,
}

impl crate::auto::Canvas for OnGpu<'_, '_> {
    fn dials(&mut self) -> crate::auto::Dials<'_> {
        let Photo { adjust, edit, .. } = &mut *self.photo;
        crate::auto::Dials { adjust, presence: &mut edit.presence, tint: &mut edit.tint, luminance: &mut edit.sharpen[4], curve: &mut edit.curve }
    }

    fn as_shot(&self) -> f32 {
        self.photo.color.as_shot_kelvin
    }

    fn size(&self) -> (u32, u32) {
        self.photo.output_size()
    }

    fn all_pixels(&self) -> bool {
        self.photo.shrunk < 0.1
    }

    fn draw(&mut self, part: [f32; 4], width: u32, height: u32) -> Option<Vec<u8>> {
        let (photo, gpu) = (&mut *self.photo, self.gpu);
        photo.sync_profile(gpu);
        photo.measure_scene(gpu).ok()?;
        let u = photo.uniforms([1.0, 1.0, 0.5, 0.5]);
        let c = photo.frame().crop_region();
        let region = [c[0] + part[0] * c[2], c[1] + part[1] * c[3], part[2] * c[2], part[3] * c[3]];
        let rgb16 = photo.renderer.render_full(&gpu.device, &gpu.queue, &u, width, height, region).ok()?;
        Some(rgb16.iter().map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8).collect())
    }
}
