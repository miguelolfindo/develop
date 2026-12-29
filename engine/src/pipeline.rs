//! wgpu side: the RGBA16F image texture, the camera-profile lookup textures, the uniform
//! buffer, and the render pipeline that draws the image into egui's render pass.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use bytemuck::{Pod, Zeroable};
use wgpu;

use crate::profile::{GpuTable, ProfileRender, CURVE_LUT_SIZE};
use crate::raw::MipLevel;

/// Mirrors `Params` in shader.wgsl. Everything is a vec4 so there are no padding surprises.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Uniforms {
    pub cam_to_work: [[f32; 4]; 3],
    pub work_to_srgb: [[f32; 4]; 3],
    pub luma: [f32; 4],
    pub wb: [f32; 4],
    pub basic: [f32; 4],
    pub tone: [f32; 4],
    pub view: [f32; 4],
    pub rot: [f32; 4],
    pub rot_off: [f32; 4],
    pub profile: [f32; 4],
    pub hue_sat_dims: [f32; 4],
    pub look_dims: [f32; 4],
    /// Straighten: cos, sin of the angle, picture width / height; w = how much smaller the
    /// uploaded picture is than the photo, in halvings (see `edit::Frame::shrunk`).
    pub straighten: [f32; 4],
    /// Crop rectangle (x0, y0, x1, y1) in the straightened frame; outside it nothing is drawn.
    pub crop: [f32; 4],
    /// Sharpening: strength, radius in pixels, halo limit, masking threshold.
    pub sharpen: [f32; 4],
    /// Noise reduction: x = luminance, y = colour, z = luminance detail, w = luminance
    /// contrast; noise2: x = colour detail, y = colour smoothness (all 0..1), z and w = the
    /// picture's noise (`raw::Noise`: signal and floor parts).
    pub noise: [f32; 4],
    pub noise2: [f32; 4],
    /// x = input mode: 0 Bayer raw, 1 linear raw (already RGB), 2 finished picture.
    pub input: [f32; 4],
    /// Texture, clarity, dehaze (-1..1).
    pub presence: [f32; 4],
    /// Lens correction (see `lens::Gpu` for what each holds).
    pub lens_dist: [f32; 4],
    pub lens_geo: [f32; 4],
    pub lens_str: [f32; 4],
    pub tca_r: [f32; 4],
    pub tca_b: [f32; 4],
    pub vig: [f32; 4],
    pub vig2: [f32; 4],
    pub fringe: [f32; 4],
    pub knots: [[f32; 4]; 16],
    /// The photo's own display levels, from a small render with the tone sliders at zero:
    /// x = fraction of the frame above display level 176, y = 98th-percentile display
    /// level, z = median display level, w = 99.7th-percentile display level (0..1). The
    /// adaptive tone sliders read these.
    pub scene: [f32; 4],
    /// More of the same: x = 98th percentile of the darkest channel (min of R, G, B) on
    /// screen, the brightness of the photo's brightest near-neutral areas; yzw unused.
    pub scene2: [f32; 4],
    /// Spot removal: x = number of spots; yzw unused.
    pub spot_info: [f32; 4],
    /// Per spot: target centre (xy) and source centre (zw), in texture coordinates.
    pub spot_a: [[f32; 4]; crate::spots::MAX_SPOTS],
    /// Per spot: radius (fraction of the texture height), feather, opacity, 1 = clone.
    pub spot_b: [[f32; 4]; crate::spots::MAX_SPOTS],
    /// Per spot: first point in `spot_pts` and number of points (1 = circle).
    pub spot_c: [[f32; 4]; crate::spots::MAX_SPOTS],
    /// Per spot: bounding box of the target, brush included (x0, y0, x1, y1).
    pub spot_box: [[f32; 4]; crate::spots::MAX_SPOTS],
    /// Target points, two per entry (xy, zw).
    pub spot_pts: [[f32; 4]; crate::spots::MAX_POINTS / 2],
    /// Per Heal spot with worked-out gains (see `spots::HealGrid`): the grid's first node and
    /// 1 / spacing (texture coordinates), and its slot in the gain atlas (uv of node 0, last
    /// node index across and down).
    pub spot_g: [[f32; 4]; crate::spots::MAX_SPOTS],
    pub spot_t: [[f32; 4]; crate::spots::MAX_SPOTS],
    /// Tone curve lookup table (`tone::LUT_SIZE` entries, four per vec4) and x = 1 when it
    /// changes anything.
    pub curve_lut: [[f32; 4]; crate::tone::LUT_SIZE / 4],
    pub curve_info: [f32; 4],
    /// Color Mixer: hue, saturation, luminance for the eight colours (see tone::hsl_uniform),
    /// and x = 1 when any is moved.
    pub hsl: [[f32; 4]; 6],
    pub hsl_info: [f32; 4],
    /// Linear sRGB -> working space (the inverse of work_to_srgb), for the Color Mixer.
    pub srgb_to_work: [[f32; 4]; 3],
    /// Black & white: x = 1 when on; and how bright each colour becomes in grey (-1..1, eight
    /// values in two vec4).
    pub mono_info: [f32; 4],
    pub mono_mix: [[f32; 4]; 2],
    /// Masks (see masks.rs): x = number of masks, y = 1 + the mask shown as an overlay (0 =
    /// none); per mask three vec4 of local slider changes and the white balance change.
    pub mask_info: [f32; 4],
    pub mask_vals: [[f32; 4]; crate::masks::MAX_MASKS * 3],
    pub mask_wb: [[f32; 4]; crate::masks::MAX_MASKS],
    /// Perspective correction (see transform.rs): rows of the matrix from a point shown to the
    /// point of the displayed picture it comes from, in centred picture-height units; x of
    /// `persp_info` = 1 when on.
    pub persp: [[f32; 4]; 3],
    pub persp_info: [f32; 4],
}

/// Export renders into half floats and converts on the CPU, so 16-bit output is real 16-bit.
const EXPORT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The small off-screen picture the scopes are measured from uses the same pipeline.
pub const SCOPE_FORMAT: wgpu::TextureFormat = EXPORT_FORMAT;
/// Export is rendered in square tiles of this size, which bounds GPU memory whatever the
/// picture size. 2048 * 8 bytes per row also satisfies wgpu's 256-byte row alignment.
const EXPORT_TILE: u32 = 2048;

/// The line of the shader that leaves the spots out, and the one it replaces.
const WITHOUT_SPOTS: [&str; 2] = ["const WITH_SPOTS: bool = true;", "const WITH_SPOTS: bool = false;"];

/// The drawing code compiled for the window, and for export into half floats.
struct Pipelines {
    window: wgpu::RenderPipeline,
    export: wgpu::RenderPipeline,
}

impl Pipelines {
    /// `together`: both at once, for DirectX, which takes seconds over each. Never with OpenGL:
    /// one thread at a time can use it, and wgpu panics in a thread kept waiting over a second.
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, target_format: wgpu::TextureFormat, spots: bool, together: bool) -> Self {
        let mut source = std::borrow::Cow::Borrowed(include_str!("shader.wgsl"));
        if !spots {
            source = source.replace(WITHOUT_SPOTS[0], WITHOUT_SPOTS[1]).into();
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("raw shader"), source: wgpu::ShaderSource::Wgsl(source) });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("raw pipeline layout"),
            bind_group_layouts: &[layout],
            push_constant_ranges: &[],
        });
        let make = |format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("raw pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState { module: &shader, entry_point: "vs_main", buffers: &[] },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: "fs_main",
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
            })
        };
        if !together {
            return Self { window: make(target_format), export: make(EXPORT_FORMAT) };
        }
        std::thread::scope(|s| {
            let export = s.spawn(|| make(EXPORT_FORMAT));
            Self { window: make(target_format), export: export.join().unwrap() }
        })
    }
}

/// What does not depend on the photo: the compiled drawing code and how pictures are read.
/// Compiling takes a while, so renderers for several photos share one (see `another`).
struct Shared {
    /// The drawing code, for any photo. Where compiling it is slow it may still be on its way (see
    /// `new_quick`): asking for it then waits.
    whole: std::sync::OnceLock<Pipelines>,
    /// The same without spots, which compiles in a fraction of the time; only from `new_quick`.
    spotless: Option<Pipelines>,
    /// While `new_quick` is still compiling `whole` in the background.
    preparing: AtomicBool,
    /// For compiling `whole` later (`new_quick`).
    device: Option<std::sync::Arc<wgpu::Device>>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    table_sampler: wgpu::Sampler,
    target_format: wgpu::TextureFormat,
    blit_pipeline: wgpu::RenderPipeline,
    blit_layout: wgpu::BindGroupLayout,
}

fn has_spots(uniforms: &Uniforms) -> bool {
    uniforms.spot_info[0] > 0.0
}

impl Shared {
    /// The drawing code for a photo with these settings.
    fn pipelines(&self, uniforms: &Uniforms) -> &Pipelines {
        self.choose(has_spots(uniforms))
    }

    /// The same for what is only shown and drawn again shortly: while the whole drawing code is
    /// being compiled, the photo is drawn without its spots instead of keeping the window waiting
    /// (see `ImageRenderer::preparing_spots`).
    fn pipelines_for(&self, spots: &AtomicBool) -> &Pipelines {
        self.choose(spots.load(Relaxed) && !self.preparing.load(Relaxed))
    }

    fn choose(&self, spots: bool) -> &Pipelines {
        match &self.spotless {
            Some(quick) if !spots => quick,
            _ => self.whole(),
        }
    }

    /// The whole drawing code: waits for it if it is being compiled, and compiles it here if that
    /// has not begun (or did not work out).
    fn whole(&self) -> &Pipelines {
        self.whole.get_or_init(|| Pipelines::new(self.device.as_ref().expect("compiled in `new`"), &self.layout, self.target_format, true, true))
    }
}

pub struct ImageRenderer {
    shared: std::sync::Arc<Shared>,
    uniform_buf: wgpu::Buffer,
    /// The photo with its smaller copies.
    image: wgpu::Texture,
    image_view: wgpu::TextureView,
    hue_sat_view: wgpu::TextureView,
    look_view: wgpu::TextureView,
    curve_view: wgpu::TextureView,
    /// Healing gains, one slot per spot (see `spots::HealGrid`).
    heal_texture: wgpu::Texture,
    heal_view: wgpu::TextureView,
    /// Where each mask applies, one layer per mask (see masks.rs), and its size.
    mask_texture: wgpu::Texture,
    mask_view: wgpu::TextureView,
    pub mask_size: (u32, u32),
    bind_group: wgpu::BindGroup,
    /// Settings and bindings for rendering the picture small for the scopes.
    scope_uniform_buf: wgpu::Buffer,
    scope_bind_group: wgpu::BindGroup,
    /// Settings and bindings for the "before" half of the A/B split.
    before_uniform_buf: wgpu::Buffer,
    before_bind_group: wgpu::BindGroup,
    /// Whether the settings last written to each of the three have spots.
    spots: AtomicBool,
    scope_spots: AtomicBool,
    before_spots: AtomicBool,
    /// True when the surface format is not sRGB, i.e. the shader must encode gamma itself.
    pub shader_encodes_srgb: bool,
    /// Drawing at reduced size while a slider is dragged, then stretched over the canvas.
    draft: Option<Draft>,
    /// Where `render_view` draws, kept between draws of the same size.
    offscreen: Option<Offscreen>,
}

struct Offscreen {
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
    row_bytes: u32,
}

/// The reduced-size picture drawn while a slider is dragged.
struct Draft {
    size: (u32, u32),
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

const BLIT_SHADER: &str = "
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
struct VsOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VsOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: VsOut;
    out.pos = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(p.x, 1.0 - p.y);
    return out;
}
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(picture, linear_sampler, in.uv);
}
";

fn texture_entry(binding: u32, dimension: wgpu::TextureViewDimension) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

/// What one tile of an export is drawn on and read back through.
struct ExportTile {
    size: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// Wait until the GPU is done with `buffer` and it can be read; false when it can't be.
struct OnCard<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    image: &'a wgpu::Texture,
}

impl OnCard<'_> {
    fn part(&self, level: usize, [x, y, w, h]: crate::remove::Area) -> (wgpu::ImageCopyTexture<'_>, wgpu::Extent3d) {
        let place = wgpu::ImageCopyTexture { texture: self.image, mip_level: level as u32, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All };
        (place, wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 })
    }
}

/// How many rows go to or from the graphics card at once, so that the memory it takes stays small.
const ROWS: u32 = 512;

impl crate::remove::Levels for OnCard<'_> {
    fn sizes(&self) -> Vec<(u32, u32)> {
        (0..self.image.mip_level_count()).map(|l| ((self.image.width() >> l).max(1), (self.image.height() >> l).max(1))).collect()
    }

    fn read(&self, level: usize, [x, y, w, h]: crate::remove::Area) -> Result<Vec<u16>, String> {
        let row = (w * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for start in (0..h).step_by(ROWS as usize) {
            let rows = ROWS.min(h - start);
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("part of the photo"),
                size: row as u64 * rows as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = self.device.create_command_encoder(&Default::default());
            let (from, size) = self.part(level, [x, y + start, w, rows]);
            encoder.copy_texture_to_buffer(from, wgpu::ImageCopyBuffer { buffer: &buffer, layout: wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(rows) } }, size);
            self.queue.submit(Some(encoder.finish()));
            if !wait_mapped(self.device, &buffer) {
                return Err("The graphics card could not hand the photo back.".into());
            }
            let data = buffer.slice(..).get_mapped_range();
            for r in data.chunks_exact(row as usize) {
                out.extend_from_slice(bytemuck::cast_slice(&r[..w as usize * 8]));
            }
        }
        Ok(out)
    }

    fn write(&mut self, level: usize, [x, y, w, h]: crate::remove::Area, rgba: &[u16]) {
        let row = w as usize * 4;
        for start in (0..h).step_by(ROWS as usize) {
            let rows = ROWS.min(h - start);
            let (to, size) = self.part(level, [x, y + start, w, rows]);
            let part = &rgba[start as usize * row..(start + rows) as usize * row];
            self.queue.write_texture(to, bytemuck::cast_slice(part), wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(rows) }, size);
            self.queue.submit(std::iter::empty());
        }
    }
}

fn wait_mapped(device: &wgpu::Device, buffer: &wgpu::Buffer) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    // Look until it is really done. (A blocking wait gives up after 5 seconds and then counts the
    // work as finished, which breaks on slow processor-based graphics, where one tile can take
    // longer.)
    loop {
        device.poll(wgpu::Maintain::Poll);
        match rx.try_recv() {
            Ok(result) => return result.is_ok(),
            Err(std::sync::mpsc::TryRecvError::Empty) => std::thread::sleep(std::time::Duration::from_micros(200)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return false,
        }
    }
}

impl ImageRenderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, target_format: wgpu::TextureFormat) -> Self {
        let this = Self::prepare(device, queue, target_format, None);
        let _ = this.shared.whole.set(Pipelines::new(device, &this.shared.layout, target_format, true, false));
        this
    }

    /// Ready to draw photos without spots, with the rest compiled in the background: for DirectX,
    /// whose compiler takes several times as long over the whole drawing code. Only for DirectX, as
    /// it compiles in several threads (see `Pipelines::new`).
    pub fn new_quick(device: &std::sync::Arc<wgpu::Device>, queue: &wgpu::Queue, target_format: wgpu::TextureFormat) -> Self {
        let this = Self::prepare(device, queue, target_format, Some(device.clone()));
        let shared = this.shared.clone();
        shared.preparing.store(true, Relaxed);
        std::thread::spawn(move || {
            // Also when it fails, so that the next drawing tries again.
            struct Done(std::sync::Arc<Shared>);
            impl Drop for Done {
                fn drop(&mut self) {
                    self.0.preparing.store(false, Relaxed);
                }
            }
            Done(shared).0.whole();
        });
        this
    }

    /// Spots are not shown yet, as the drawing code for them is still being compiled: draw again
    /// shortly. What is read back (`render_full`, `render_view`) waits for them instead.
    pub fn preparing_spots(&self) -> bool {
        self.shared.preparing.load(Relaxed)
    }

    /// Everything but the whole drawing code; with `quick`, the version without spots.
    fn prepare(device: &wgpu::Device, queue: &wgpu::Queue, target_format: wgpu::TextureFormat, quick: Option<std::sync::Arc<wgpu::Device>>) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("raw bind group layout"),
            entries: &[
                texture_entry(0, wgpu::TextureViewDimension::D2),
                sampler_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Uniforms>() as u64),
                    },
                    count: None,
                },
                texture_entry(3, wgpu::TextureViewDimension::D3),
                texture_entry(4, wgpu::TextureViewDimension::D3),
                texture_entry(5, wgpu::TextureViewDimension::D2),
                sampler_entry(6),
                texture_entry(7, wgpu::TextureViewDimension::D2),
                texture_entry(8, wgpu::TextureViewDimension::D2Array),
            ],
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("raw sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // Hue is cyclic, so the table's hue axis wraps; saturation and value clamp.
        let table_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("profile table sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // Stretching the reduced-size picture over the canvas while a slider is dragged.
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("draft blit shader"), source: wgpu::ShaderSource::Wgsl(BLIT_SHADER.into()) });
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("draft blit layout"),
            entries: &[texture_entry(0, wgpu::TextureViewDimension::D2), sampler_entry(1)],
        });
        let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("draft blit pipeline layout"), bind_group_layouts: &[&blit_layout], push_constant_ranges: &[] });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("draft blit pipeline"),
            layout: Some(&blit_pipeline_layout),
            vertex: wgpu::VertexState { module: &blit_shader, entry_point: "vs_main", buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: "fs_main",
                // Blended, not copied: around the picture the draft is transparent (cleared, and
                // the picture's shader leaves it untouched there), and copying it painted the
                // canvas's grey surround black while a slider was dragged. The picture itself is
                // opaque, and its edges are already premultiplied (transparent black outside).
                targets: &[Some(wgpu::ColorTargetState { format: target_format, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
        });
        let shared = Shared { whole: Default::default(), preparing: AtomicBool::new(false), spotless: quick.is_some().then(|| Pipelines::new(device, &layout, target_format, false, true)), device: quick, layout, sampler, table_sampler, target_format, blit_pipeline, blit_layout };
        Self::with(device, queue, std::sync::Arc::new(shared))
    }

    /// A renderer for another photo, sharing this one's compiled drawing code.
    pub fn another(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self::with(device, queue, self.shared.clone())
    }

    fn with(device: &wgpu::Device, queue: &wgpu::Queue, shared: std::sync::Arc<Shared>) -> Self {
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("raw uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // 1-texel placeholders so the bind group is always valid.
        let image = Self::create_image(device, 1, 1, 1);
        let image_view = image.create_view(&Default::default());
        let one_texel = [0u16; 4];
        let hue_sat_view = Self::upload_lut(device, queue, wgpu::TextureDimension::D3, [1, 1, 1], &one_texel);
        let look_view = Self::upload_lut(device, queue, wgpu::TextureDimension::D3, [1, 1, 1], &one_texel);
        let curve_view = Self::upload_lut(device, queue, wgpu::TextureDimension::D2, [1, 1, 1], &one_texel);
        let atlas = crate::spots::HEAL_ATLAS as u32;
        let heal_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("healing gains"),
            size: wgpu::Extent3d { width: atlas, height: atlas, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let heal_view = heal_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let (mask_texture, mask_view) = Self::create_masks(device, 1, 1);

        let scope_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scope uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let before_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("before uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut this = Self {
            before_bind_group: Self::placeholder_bind_group(device, &shared.layout, &before_uniform_buf),
            before_uniform_buf,
            scope_bind_group: Self::placeholder_bind_group(device, &shared.layout, &scope_uniform_buf),
            scope_uniform_buf,
            bind_group: Self::placeholder_bind_group(device, &shared.layout, &uniform_buf),
            shader_encodes_srgb: !shared.target_format.is_srgb(),
            shared,
            uniform_buf,
            image,
            image_view,
            hue_sat_view,
            look_view,
            curve_view,
            heal_texture,
            heal_view,
            mask_texture,
            mask_view,
            mask_size: (1, 1),
            spots: AtomicBool::new(false),
            scope_spots: AtomicBool::new(false),
            before_spots: AtomicBool::new(false),
            draft: None,
            offscreen: None,
        };
        this.rebuild_bind_group(device);
        this
    }

    /// The struct needs *a* bind group before the real one can be built from its own fields;
    /// this one is replaced immediately and never drawn with.
    fn placeholder_bind_group(
        device: &wgpu::Device,
        _layout: &wgpu::BindGroupLayout,
        uniform_buf: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() }],
        })
    }

    fn create_image(device: &wgpu::Device, width: u32, height: u32, mips: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("raw image"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            // (Read back by Remove, see `levels`.)
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    /// Create and fill a small RGBA16F lookup texture (2D or 3D).
    fn upload_lut(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        dimension: wgpu::TextureDimension,
        dims: [u32; 3],
        rgba: &[u16],
    ) -> wgpu::TextureView {
        let size = wgpu::Extent3d { width: dims[0], height: dims[1], depth_or_array_layers: dims[2] };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("profile lookup"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(rgba),
            wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(dims[0] * 8), rows_per_image: Some(dims[1]) },
            size,
        );
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn make_bind_group(&self, device: &wgpu::Device, uniform_buf: &wgpu::Buffer) -> wgpu::BindGroup {
        fn view(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(view) }
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("raw bind group"),
            layout: &self.shared.layout,
            entries: &[
                view(0, &self.image_view),
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.shared.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: uniform_buf.as_entire_binding() },
                view(3, &self.hue_sat_view),
                view(4, &self.look_view),
                view(5, &self.curve_view),
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&self.shared.table_sampler) },
                view(7, &self.heal_view),
                view(8, &self.mask_view),
            ],
        })
    }

    /// Upload a Heal spot's gains into atlas slot `slot`.
    pub fn write_heal_grid(&self, queue: &wgpu::Queue, slot: usize, grid: &crate::spots::HealGrid) {
        use crate::spots::{HEAL_CELL, HEAL_SLOTS_X};
        let texels: Vec<u16> = grid.log.iter().flat_map(|v| [v[0], v[1], v[2], 0.0]).map(|v| half::f16::from_f32(v).to_bits()).collect();
        queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &self.heal_texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: ((slot % HEAL_SLOTS_X) * HEAL_CELL) as u32, y: ((slot / HEAL_SLOTS_X) * HEAL_CELL) as u32, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&texels),
            wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(grid.nx as u32 * 8), rows_per_image: Some(grid.ny as u32) },
            wgpu::Extent3d { width: grid.nx as u32, height: grid.ny as u32, depth_or_array_layers: 1 },
        );
    }

    fn create_masks(device: &wgpu::Device, width: u32, height: u32) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("masks"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: crate::masks::MAX_MASKS as u32 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        (texture, view)
    }

    /// Make the masks' texture afresh, `width` x `height`, all layers empty.
    pub fn set_mask_size(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        (self.mask_texture, self.mask_view) = Self::create_masks(device, width, height);
        self.mask_size = (width, height);
        self.rebuild_bind_group(device);
    }

    /// Upload rows `y0..y1` of mask layer `layer` (`data` is the whole layer, row-major).
    pub fn write_mask_rows(&self, queue: &wgpu::Queue, layer: usize, data: &[u8], y0: usize, y1: usize) {
        let (w, h) = (self.mask_size.0 as usize, self.mask_size.1 as usize);
        if data.len() != w * h || y0 >= y1.min(h) {
            return;
        }
        let y1 = y1.min(h);
        queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &self.mask_texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: y0 as u32, z: layer as u32 },
                aspect: wgpu::TextureAspect::All,
            },
            &data[y0 * w..y1 * w],
            wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(w as u32), rows_per_image: Some((y1 - y0) as u32) },
            wgpu::Extent3d { width: w as u32, height: (y1 - y0) as u32, depth_or_array_layers: 1 },
        );
    }

    fn rebuild_bind_group(&mut self, device: &wgpu::Device) {
        self.bind_group = self.make_bind_group(device, &self.uniform_buf);
        self.scope_bind_group = self.make_bind_group(device, &self.scope_uniform_buf);
        self.before_bind_group = self.make_bind_group(device, &self.before_uniform_buf);
    }

    /// What `render_full` draws a `width` x `height` picture on, a tile at a time.
    fn export_tile(&self, device: &wgpu::Device, width: u32, height: u32) -> ExportTile {
        // Small pictures need no full tile (rows must stay a multiple of 256 bytes: 32 pixels).
        let size = EXPORT_TILE.min(width.max(height).max(1).div_ceil(32) * 32);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("export tile"),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: EXPORT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("export readback"),
            size: (size * 8 * size) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("export uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = self.make_bind_group(device, &uniform_buf);
        ExportTile { size, texture, view, readback, uniform_buf, bind_group }
    }

    /// Draw the tile at pixel `at` of a picture of `size` (see `render_full`) and copy it to where
    /// `read_tile` reads it, once `encoder`'s work is submitted.
    #[allow(clippy::too_many_arguments)]
    fn draw_tile(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, export: &ExportTile, uniforms: &Uniforms, size: (u32, u32), region: [f32; 4], at: (u32, u32)) {
        let ((width, height), (x0, y0), tile) = (size, at, export.size);
        // The tile covers image pixels [x0, x0 + tile) x [y0, y0 + tile); whatever
        // falls outside the picture is discarded by the shader and cropped in `read_tile`.
        let mut u = *uniforms;
        u.view = [
            tile as f32 / width as f32 * region[2],
            tile as f32 / height as f32 * region[3],
            region[0] + (x0 as f32 + tile as f32 * 0.5) / width as f32 * region[2],
            region[1] + (y0 as f32 + tile as f32 * 0.5) / height as f32 * region[3],
        ];
        u.basic[3] = 1.0; // the float target does not encode sRGB for us
        queue.write_buffer(&export.uniform_buf, 0, bytemuck::bytes_of(&u));
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("export pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &export.view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.shared.pipelines(uniforms).export);
            pass.set_bind_group(0, &export.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture { texture: &export.texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::ImageCopyBuffer { buffer: &export.readback, layout: wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(tile * 8), rows_per_image: Some(tile) } },
            wgpu::Extent3d { width: tile, height: tile, depth_or_array_layers: 1 },
        );
    }

    /// Put the tile `draw_tile` drew at `at` in its place in `out`, the picture of `size`.
    fn read_tile(device: &wgpu::Device, export: &ExportTile, size: (u32, u32), at: (u32, u32), out: &mut [u16]) -> Result<(), String> {
        if !wait_mapped(device, &export.readback) {
            return Err("The GPU could not hand the rendered image back.".into());
        }
        let ((width, height), (x0, y0), tile) = (size, at, export.size);
        {
            let data = export.readback.slice(..).get_mapped_range();
            let texels: &[u16] = bytemuck::cast_slice(&data);
            let copy_w = (width - x0).min(tile) as usize;
            let copy_h = (height - y0).min(tile) as usize;
            for ty in 0..copy_h {
                let src = &texels[ty * tile as usize * 4..];
                let dst = &mut out[((y0 as usize + ty) * width as usize + x0 as usize) * 3..][..copy_w * 3];
                for (d, s) in dst.chunks_exact_mut(3).zip(src.chunks_exact(4)) {
                    for c in 0..3 {
                        let v = half::f16::from_bits(s[c]).to_f32();
                        // NaN compares false both ways and so lands on 0.
                        d[c] = if v >= 1.0 { 65535 } else if v > 0.0 { (v * 65535.0 + 0.5) as u16 } else { 0 };
                    }
                }
            }
        }
        export.readback.unmap();
        Ok(())
    }

    /// Render `region` of the picture (x, y, width, height in the straightened frame, 0..1 =
    /// the whole picture) at `width` x `height` pixels
    /// with the given settings and read it back as sRGB-encoded 16-bit RGB, row-major.
    /// `uniforms` are the same ones the viewport uses; only the view rectangle is replaced.
    pub fn render_full(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uniforms: &Uniforms,
        width: u32,
        height: u32,
        region: [f32; 4],
    ) -> Result<Vec<u16>, String> {
        let export = self.export_tile(device, width, height);
        let tile = export.size;
        let (w, h) = (width as usize, height as usize);
        let mut out = vec![0u16; w * h * 3];
        let mut y0 = 0u32;
        while y0 < height {
            let mut x0 = 0u32;
            while x0 < width {
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("export") });
                self.draw_tile(queue, &mut encoder, &export, uniforms, (width, height), region, (x0, y0));
                queue.submit(Some(encoder.finish()));
                Self::read_tile(device, &export, (width, height), (x0, y0), &mut out)?;
                x0 += tile;
            }
            y0 += tile;
        }
        Ok(out)
    }

    /// Stage 1 hand-off: copy the demosaiced mip chain into a fresh RGBA16F texture.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, mips: &[MipLevel]) {
        let Some(base) = mips.first() else { return };
        let texture = Self::create_image(device, base.width, base.height, mips.len() as u32);

        // Upload in bands and flush between them so the staging memory stays small
        // (a full 61 MP level is ~480 MB).
        const BAND_BYTES: usize = 32 << 20;
        for (level, mip) in mips.iter().enumerate() {
            let row_bytes = mip.width as usize * 8;
            let band_rows = (BAND_BYTES / row_bytes).max(1);
            let bytes: &[u8] = bytemuck::cast_slice(&mip.rgba);
            let mut y = 0usize;
            while y < mip.height as usize {
                let rows = band_rows.min(mip.height as usize - y);
                queue.write_texture(
                    wgpu::ImageCopyTexture {
                        texture: &texture,
                        mip_level: level as u32,
                        origin: wgpu::Origin3d { x: 0, y: y as u32, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &bytes[y * row_bytes..(y + rows) * row_bytes],
                    wgpu::ImageDataLayout {
                        offset: 0,
                        bytes_per_row: Some(row_bytes as u32),
                        rows_per_image: Some(rows as u32),
                    },
                    wgpu::Extent3d { width: mip.width, height: rows as u32, depth_or_array_layers: 1 },
                );
                queue.submit(std::iter::empty());
                y += rows;
            }
        }

        self.image_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.image = texture;
        self.rebuild_bind_group(device);
    }

    /// The photo as it is on the graphics card, to read and change parts of it (see `remove`).
    pub fn levels<'a>(&'a self, device: &'a wgpu::Device, queue: &'a wgpu::Queue) -> impl crate::remove::Levels + 'a {
        OnCard { device, queue, image: &self.image }
    }

    /// Upload a profile's lookup tables. Cheap (a few hundred kilobytes at most), so it is
    /// simply redone whenever the profile or the white-balance temperature changes.
    pub fn set_profile(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, profile: &ProfileRender) {
        let one_texel = [0u16; 4];
        let table = |t: &Option<GpuTable>| match t {
            Some(t) => Self::upload_lut(device, queue, wgpu::TextureDimension::D3, t.dims, &t.rgba),
            None => Self::upload_lut(device, queue, wgpu::TextureDimension::D3, [1, 1, 1], &one_texel),
        };
        self.hue_sat_view = table(&profile.hue_sat);
        self.look_view = table(&profile.look);
        self.curve_view = match &profile.curve {
            Some(c) => Self::upload_lut(device, queue, wgpu::TextureDimension::D2, [CURVE_LUT_SIZE as u32, 1, 1], c),
            None => Self::upload_lut(device, queue, wgpu::TextureDimension::D2, [1, 1, 1], &one_texel),
        };
        self.rebuild_bind_group(device);
    }

    /// Settings for the scopes' small rendering: the same as the viewport's, but always the
    /// whole cropped picture and always display-encoded.
    pub fn write_scope_uniforms(&self, queue: &wgpu::Queue, uniforms: &Uniforms) {
        self.scope_spots.store(has_spots(uniforms), Relaxed);
        queue.write_buffer(&self.scope_uniform_buf, 0, bytemuck::bytes_of(uniforms));
    }

    /// Draw the finished picture into `target` (the scopes' off-screen texture).
    pub fn render_scope_source(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scope source"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.shared.pipelines_for(&self.scope_spots).export);
        pass.set_bind_group(0, &self.scope_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Settings for the "before" half of the A/B split (the photo's defaults).
    pub fn write_before_uniforms(&self, queue: &wgpu::Queue, uniforms: &Uniforms) {
        self.before_spots.store(has_spots(uniforms), Relaxed);
        queue.write_buffer(&self.before_uniform_buf, 0, bytemuck::bytes_of(uniforms));
    }

    /// Draw the picture into a render pass (the window's), with the "before" settings for the A/B
    /// split when `before`.
    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, before: bool) {
        pass.set_pipeline(&self.shared.pipelines_for(if before { &self.before_spots } else { &self.spots }).window);
        pass.set_bind_group(0, if before { &self.before_bind_group } else { &self.bind_group }, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Draw the picture at `size` (smaller than the canvas) into an off-screen texture, for
    /// `draw_draft` to stretch over the canvas: while a slider is dragged, so a basic graphics
    /// chip keeps up. Same shader and settings as `draw`, at fewer pixels.
    pub fn render_draft(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, size: (u32, u32)) {
        let size = (size.0.max(1), size.1.max(1));
        if self.draft.as_ref().map(|d| d.size) != Some(size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("draft picture"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.shared.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("draft blit bind group"),
                layout: &self.shared.blit_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.shared.sampler) },
                ],
            });
            self.draft = Some(Draft { size, view, bind_group });
        }
        let Some(draft) = &self.draft else { return };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("draft picture"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &draft.view,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.shared.pipelines_for(&self.spots).window);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Draw the part of the picture `uniforms` asks for at `width` x `height` and hand it back as
    /// 8-bit RGBA, row by row, ready for a screen: how a phone app shows the photo. Same shader
    /// and settings as `draw`; what lies outside the picture or its crop is transparent. Needs a
    /// renderer made for `Rgba8Unorm`.
    pub fn render_view(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, uniforms: &Uniforms, width: u32, height: u32) -> Result<Vec<u8>, String> {
        self.render_view_and(device, queue, uniforms, width, height, None).map(|(view, _)| view)
    }

    /// `render_view`, and with it, in the same go, what `render_full` gives for the whole of a
    /// `small` picture (its settings and size; no bigger than one tile): one wait for the GPU
    /// instead of two, for following a slider.
    pub fn render_view_and(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, uniforms: &Uniforms, width: u32, height: u32, small: Option<(&Uniforms, u32, u32)>) -> Result<(Vec<u8>, Option<Vec<u16>>), String> {
        let most = device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > most || height > most {
            return Err(format!("A picture of {width} x {height} can't be drawn."));
        }
        if self.offscreen.as_ref().map(|o| o.size) != Some((width, height)) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("view"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.shared.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let row_bytes = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("view readback"),
                size: row_bytes as u64 * height as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            self.offscreen = Some(Offscreen { size: (width, height), texture, view, readback, row_bytes });
        }
        self.write_uniforms(queue, uniforms);
        if has_spots(uniforms) {
            self.shared.whole();
        }
        let Some(off) = &self.offscreen else { return Err("Nothing to draw on.".into()) };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("view") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("view"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &off.view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            self.draw(&mut pass, false);
        }
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture { texture: &off.texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::ImageCopyBuffer { buffer: &off.readback, layout: wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(off.row_bytes), rows_per_image: Some(height) } },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        let small = small.filter(|&(_, w, h)| w > 0 && h > 0 && w.max(h) <= EXPORT_TILE).map(|(u, w, h)| {
            let export = self.export_tile(device, w, h);
            self.draw_tile(queue, &mut encoder, &export, u, (w, h), [0.0, 0.0, 1.0, 1.0], (0, 0));
            (export, w, h)
        });
        queue.submit(Some(encoder.finish()));
        if !wait_mapped(device, &off.readback) {
            return Err("The GPU could not hand the picture back.".into());
        }
        let row = width as usize * 4;
        let mut out = Vec::with_capacity(row * height as usize);
        for line in off.readback.slice(..).get_mapped_range().chunks_exact(off.row_bytes as usize) {
            out.extend_from_slice(&line[..row]);
        }
        off.readback.unmap();
        let small = match small {
            Some((export, w, h)) => {
                let mut rgb = vec![0u16; (w * h * 3) as usize];
                Self::read_tile(device, &export, (w, h), (0, 0), &mut rgb)?;
                Some(rgb)
            }
            None => None,
        };
        Ok((out, small))
    }

    /// Stretch the picture `render_draft` drew over the canvas; false when there is none.
    pub fn draw_draft<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) -> bool {
        let Some(draft) = &self.draft else { return false };
        pass.set_pipeline(&self.shared.blit_pipeline);
        pass.set_bind_group(0, &draft.bind_group, &[]);
        pass.draw(0..3, 0..1);
        true
    }

    pub fn write_uniforms(&self, queue: &wgpu::Queue, uniforms: &Uniforms) {
        self.spots.store(has_spots(uniforms), Relaxed);
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(uniforms));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_spots_can_be_left_out() {
        assert_eq!(include_str!("shader.wgsl").matches(super::WITHOUT_SPOTS[0]).count(), 1);
    }
}
