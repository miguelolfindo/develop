//! Rendering a photo with its edit, without a window: open the file, set up the profile, the
//! heal spots and the masks, and draw it on the GPU, the same way the desktop app does.

use std::path::Path;

use crate::dvlp::Saved;
use crate::edit::{self, Adjust};
use crate::pipeline::ImageRenderer;
use crate::{color, crop, lens, masks, profile, raw, spots};

/// A GPU connection made without a window.
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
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
        let (device, queue) = block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("develop engine"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits { max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d, ..wgpu::Limits::default() },
            },
            None,
        ))
        .map_err(|e| format!("The graphics device could not be opened: {e}"))?;
        Ok(Self { device, queue })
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
    masks_on_gpu: bool,
    scene: [f32; 4],
    scene2: [f32; 4],
    profile: profile::ProfileRender,
    profile_kelvin: f32,
    pub photo: crate::meta::PhotoMeta,
    /// What AI noise reduction did, when it was asked for.
    pub denoise_note: Option<String>,
}

impl<'a> Photo<'a> {
    /// Open `path` with `saved` (None: as it opens, with no edit). `exposure_shift` is added to
    /// the exposure after the edit is applied (for measuring only; the edit is not changed).
    pub fn open(gpu: &Gpu, lens_db: &'a lens::Database, path: &Path, saved: Option<&Saved>, exposure_shift: f32) -> Result<Self, String> {
        let image = raw::load(path, gpu.max_texture(), saved.is_some_and(|s| s.denoise))?;
        let mut renderer = ImageRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Bgra8Unorm);
        renderer.upload(&gpu.device, &gpu.queue, &image.mips);
        let color = color::CameraColor::new(image.xyz_to_cam, image.as_shot_wb);
        let (width, height) = (image.mips[0].width as f32, image.mips[0].height as f32);
        let own = profile::own(&image.camera);
        let dcps = edit::find_camera_profiles(&image.camera);
        let lens_auto = lens_db.auto_match(&image.exif);
        let maker = edit::maker_baseline(&image.exif.make, &image.exif.model) + image.exposure_compensation;
        let default = edit::default_profile(path, &image.camera, own.as_ref(), &dcps);

        // The photo as it opens, then its saved edit on top.
        let mut adjust = Adjust { kelvin: color.as_shot_kelvin, ..Adjust::default() };
        let mut sharpen = crate::dvlp::SHARPEN_DEFAULT;
        if image.input_mode == 2 {
            sharpen[0] = 0.0; // a finished picture has been sharpened already
        }
        let mut edit = Saved {
            values: adjust.to_array(),
            quarter_turns: image.quarter_turns,
            profile: crate::dvlp::DEFAULT_PROFILE.to_owned(),
            denoise: false,
            crop: crop::FULL,
            angle: 0.0,
            sharpen,
            tint: 0.0,
            presence: [0.0; 3],
            lens: lens::LensSettings::default(),
            spots: Vec::new(),
            curve: crate::tone::identity_curve(),
            regions: [0.0; 4],
            hsl: [[0.0; 8]; 3],
            mono: false,
            mono_mix: [0.0; 8],
            masks: Vec::new(),
            transform: crate::transform::DEFAULT,
            shadow_fade: crate::dvlp::SHADOW_FADE_DEFAULT,
        };
        let mut profile_choice = default;
        if let Some(saved) = saved {
            let mut values = saved.values;
            if values[0] <= 0.0 {
                values[0] = color.as_shot_kelvin;
            }
            adjust = Adjust::from_array(values);
            // 255 (settings in their stored form) means the camera's own orientation.
            let quarter_turns = if saved.quarter_turns < 4 { saved.quarter_turns } else { image.quarter_turns % 4 };
            edit = Saved { quarter_turns, ..saved.clone() };
            profile_choice = edit::saved_profile(&saved.profile, default, &dcps);
        }
        if exposure_shift != 0.0 {
            adjust.exposure = (adjust.exposure + exposure_shift).clamp(-5.0, 5.0);
        }

        let baseline = image.baseline_exposure.unwrap_or(edit::BASELINE_EXPOSURE + maker);
        let render = edit::profile_render(profile_choice, &color, own.as_ref(), &dcps, adjust.kelvin, edit.shadow_fade, baseline, image.baseline_exposure, image.input_mode);
        renderer.set_profile(&gpu.device, &gpu.queue, &render);

        // Heal spots and masks, drawn on a reduced copy of the picture.
        let preview = spots::Preview::from_mips(&image.mips, 2400);
        let n = edit.spots.len().min(spots::MAX_SPOTS);
        let grids: Vec<Option<spots::HealGrid>> = (0..n).map(|i| (!edit.spots[i].clone).then(|| preview.heal_grid(&edit.spots, i))).collect();
        for (i, grid) in grids.iter().enumerate() {
            if let Some(grid) = grid {
                renderer.write_heal_grid(&gpu.queue, i, grid);
            }
        }
        let mut masks_on_gpu = false;
        if !edit.masks.is_empty() {
            let mut drawn = masks::Drawn::default();
            drawn.sync(&edit.masks, None, &preview);
            let (w, h) = drawn.size;
            if w > 0 && h > 0 {
                renderer.set_mask_size(&gpu.device, w as u32, h as u32);
                let zeros = vec![0u8; w * h];
                for (i, layer) in drawn.layers.iter().enumerate() {
                    renderer.write_mask_rows(&gpu.queue, i, if layer.data.is_empty() { &zeros } else { &layer.data }, 0, h);
                }
                masks_on_gpu = true;
            }
        }

        let profile_kelvin = adjust.kelvin;
        let mut photo = Photo {
            lens_db,
            renderer,
            color,
            exif: image.exif,
            embedded: image.embedded,
            width,
            height,
            input_mode: image.input_mode,
            lens_auto,
            own,
            dcps,
            profile_choice,
            baseline,
            file_baseline: image.baseline_exposure,
            adjust,
            edit,
            grids,
            masks_on_gpu,
            scene: edit::SCENE_DEFAULT,
            scene2: [0.8, 0.0, 0.0, 0.0],
            profile: render,
            profile_kelvin,
            photo: image.photo,
            denoise_note: image.denoise_note,
        };
        // A straightened or perspective-corrected photo's crop is fit inside the picture again.
        if !crate::transform::is_identity(&photo.edit.transform) || photo.edit.angle != 0.0 {
            let inside = photo.frame().geometry().constrain(crop::to_display(photo.edit.quarter_turns, photo.edit.crop));
            photo.edit.crop = crop::to_stored(photo.edit.quarter_turns, inside);
        }

        // The photo's levels, measured on a small render with the tone sliders at zero.
        let (scene_uniforms, (sw, sh)) = {
            let frame = photo.frame();
            (frame.scene_uniforms(&photo.adjust, photo.edit.tint, &photo.edit.lens), frame.scene_size())
        };
        let small = photo.renderer.render_full(&gpu.device, &gpu.queue, &scene_uniforms, sw, sh, [0.0, 0.0, 1.0, 1.0])?;
        let (scene, scene2) = edit::scene_levels(&small);
        if let Some(scene2) = scene2 {
            photo.scene2 = scene2;
        }
        if let Some(scene) = scene {
            photo.scene = scene;
        }
        Ok(photo)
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
        }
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

    /// Draw the whole picture at `width` x `height` (straight from the GPU, no resizing after).
    pub fn render_at(&mut self, gpu: &Gpu, width: u32, height: u32) -> Result<Vec<u16>, String> {
        // The profile depends on the white balance: work it out again when that has changed.
        if self.adjust.kelvin != self.profile_kelvin {
            self.profile = edit::profile_render(self.profile_choice, &self.color, self.own.as_ref(), &self.dcps, self.adjust.kelvin, self.edit.shadow_fade, self.baseline, self.file_baseline, self.input_mode);
            self.renderer.set_profile(&gpu.device, &gpu.queue, &self.profile);
            self.profile_kelvin = self.adjust.kelvin;
        }
        let frame = self.frame();
        let (adjust, edit) = (&self.adjust, &self.edit);
        let mut u = frame.uniforms([1.0, 1.0, 0.5, 0.5], true, adjust, edit.tint, edit.sharpen, edit.presence, &edit.lens);
        let current: Vec<Option<&spots::HealGrid>> = self.grids.iter().map(Option::as_ref).collect();
        spots::fill_uniforms(&edit.spots, &current, self.width / self.height.max(1.0), &mut u);
        if self.masks_on_gpu {
            let color = &self.color;
            masks::fill_uniforms(&edit.masks, adjust.kelvin, edit.tint, edit::CONTRAST_UNITS, |k, t| color.wb_gains_tinted(k, t), &mut u);
        }
        edit::add_colour(&mut u, &edit.curve, &edit.regions, &edit.hsl, edit.mono, &edit.mono_mix);
        let region = frame.crop_region();
        self.renderer.render_full(&gpu.device, &gpu.queue, &u, width, height, region)
    }
}
