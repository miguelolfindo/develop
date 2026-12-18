//! Making a small picture straight from a Bayer sensor's data, for working copies: demosaic and
//! shrink in one pass to twice the wanted size (averaging the pixels each one covers), then
//! halve it with a Lanczos filter for sharpness. On the processor, or on the GPU, which is
//! faster on computers with a weak processor. Both give the same picture.

use rayon::prelude::*;

/// The sensor data a small picture is made from.
pub struct Sensor<'a> {
    pub data: &'a [f32],
    pub width: usize,
    pub height: usize,
    /// Colour (0 = R, 1 = G, 2 = B) at [row & 1][col & 1].
    pub cfa: [[u8; 2]; 2],
    /// Visible area: x, y, width, height.
    pub crop: (usize, usize, usize, usize),
}

/// The size of the small picture for a visible area of `cw` x `ch` and a long side of `long`.
pub fn size(cw: usize, ch: usize, long: usize) -> (usize, usize) {
    let s = (long as f32 / cw.max(ch) as f32).min(1.0);
    (((cw as f32 * s).round() as usize).max(1), ((ch as f32 * s).round() as usize).max(1))
}

fn reflect(i: isize, n: isize) -> usize {
    (if i < 0 {
        -i
    } else if i >= n {
        2 * (n - 1) - i
    } else {
        i
    }) as usize
}

/// Malvar-He-Cutler demosaic at one pixel (the same formula as the editor's demosaic).
fn malvar_at(s: &Sensor, x: isize, y: isize) -> [f32; 3] {
    let (w, h) = (s.width as isize, s.height as isize);
    let p = |dx: isize, dy: isize| s.data[reflect(y + dy, h) * s.width + reflect(x + dx, w)];
    let c = p(0, 0);
    let (n, so, we, e) = (p(0, -1), p(0, 1), p(-1, 0), p(1, 0));
    let (n2, s2, w2, e2) = (p(0, -2), p(0, 2), p(-2, 0), p(2, 0));
    let diag = p(-1, -1) + p(1, -1) + p(-1, 1) + p(1, 1);
    let cfa_row = s.cfa[(y & 1) as usize];
    let here = cfa_row[(x & 1) as usize];
    let (r, g, b) = if here == 1 {
        let horiz = (5.0 * c + 4.0 * (we + e) - diag - (w2 + e2) + 0.5 * (n2 + s2)) * 0.125;
        let vert = (5.0 * c + 4.0 * (n + so) - diag - (n2 + s2) + 0.5 * (w2 + e2)) * 0.125;
        if cfa_row[((x & 1) ^ 1) as usize] == 0 {
            (horiz, c, vert)
        } else {
            (vert, c, horiz)
        }
    } else {
        let g = (4.0 * c + 2.0 * (n + so + we + e) - (n2 + s2 + w2 + e2)) * 0.125;
        let opposite = (6.0 * c + 2.0 * diag - 1.5 * (n2 + s2 + w2 + e2)) * 0.125;
        if here == 0 {
            (c, g, opposite)
        } else {
            (opposite, g, c)
        }
    };
    [r.max(0.0), g.max(0.0), b.max(0.0)]
}

/// The source pixels (start, end) an output pixel `i` of `n` covers out of `len`.
fn span(i: usize, n: usize, len: usize) -> (usize, usize) {
    let s = len as f32 / n as f32;
    let a = (i as f32 * s) as usize;
    let b = (((i + 1) as f32 * s) as usize).min(len).max(a + 1);
    (a, b)
}

/// Lanczos-3 weights for halving: output pixel x takes input pixels 2x-5 ..= 2x+6.
fn halving_weights() -> [f32; 12] {
    let lanczos = |d: f32| {
        if d.abs() < 1e-6 {
            1.0
        } else if d.abs() >= 3.0 {
            0.0
        } else {
            let a = std::f32::consts::PI * d;
            3.0 * a.sin() * (a / 3.0).sin() / (a * a)
        }
    };
    let mut w = [0f32; 12];
    for (k, v) in w.iter_mut().enumerate() {
        // Input pixel 2x-5+k has its centre at 2x-5+k+0.5; the output centre is at 2x+1.
        *v = lanczos((k as f32 - 5.0 + 0.5 - 1.0) / 2.0);
    }
    let sum: f32 = w.iter().sum();
    w.map(|v| v / sum)
}

/// Halve an RGB picture of 2w x 2h to w x h with the Lanczos-3 filter (rows, then columns).
fn halve(mid: &[f32], w: usize, h: usize) -> Vec<f32> {
    let (mw, mh) = (w * 2, h * 2);
    let k = halving_weights();
    let mut rows = vec![0f32; w * mh * 3];
    rows.par_chunks_mut(w * 3).enumerate().for_each(|(y, out)| {
        let src = &mid[y * mw * 3..(y + 1) * mw * 3];
        for x in 0..w {
            let mut acc = [0f32; 3];
            for (t, wt) in k.iter().enumerate() {
                let i = (2 * x + t).saturating_sub(5).min(mw - 1);
                for c in 0..3 {
                    acc[c] += wt * src[i * 3 + c];
                }
            }
            out[x * 3..x * 3 + 3].copy_from_slice(&acc);
        }
    });
    let mut out = vec![0f32; w * h * 3];
    out.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        for (t, wt) in k.iter().enumerate() {
            let sy = (2 * y + t).saturating_sub(5).min(mh - 1);
            let src = &rows[sy * w * 3..(sy + 1) * w * 3];
            for (o, s) in row.iter_mut().zip(src) {
                *o += wt * s;
            }
        }
        for v in row.iter_mut() {
            *v = v.max(0.0);
        }
    });
    out
}

/// The small picture on the processor: interleaved RGB, `size(..)` pixels.
pub fn on_processor(s: &Sensor, long: usize) -> (Vec<f32>, usize, usize) {
    let (cx, cy, cw, ch) = s.crop;
    let (w, h) = size(cw, ch, long);
    let (mw, mh) = (w * 2, h * 2);
    let mut mid = vec![0f32; mw * mh * 3];
    mid.par_chunks_mut(mw * 3).enumerate().for_each(|(my, row)| {
        let (y0, y1) = span(my, mh, ch);
        for mx in 0..mw {
            let (x0, x1) = span(mx, mw, cw);
            let mut acc = [0f32; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = malvar_at(s, (x + cx) as isize, (y + cy) as isize);
                    acc[0] += p[0];
                    acc[1] += p[1];
                    acc[2] += p[2];
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as f32;
            row[mx * 3..mx * 3 + 3].copy_from_slice(&[acc[0] / n, acc[1] / n, acc[2] / n]);
        }
    });
    (halve(&mid, w, h), w, h)
}

const SHADER: &str = r#"
struct P { width: u32, height: u32, cx: u32, cy: u32, cw: u32, ch: u32, mw: u32, mh: u32, cfa: vec4<u32>, ow: u32, oh: u32, pad0: u32, pad1: u32, k0: vec4<f32>, k1: vec4<f32>, k2: vec4<f32> };
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var raw: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> mid: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> rows: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> outp: array<vec4<f32>>;
fn refl(i: i32, n: i32) -> i32 { if (i < 0) { return -i; } if (i >= n) { return 2 * (n - 1) - i; } return i; }
fn px(x: i32, y: i32) -> f32 { return textureLoad(raw, vec2<i32>(refl(x, i32(p.width)), refl(y, i32(p.height))), 0).r; }
fn cfa_at(x: i32, y: i32) -> u32 { return p.cfa[u32((y & 1) * 2 + (x & 1))]; }
fn malvar(x: i32, y: i32) -> vec3<f32> {
    let c = px(x, y);
    let n = px(x, y - 1); let s = px(x, y + 1); let we = px(x - 1, y); let e = px(x + 1, y);
    let n2 = px(x, y - 2); let s2 = px(x, y + 2); let w2 = px(x - 2, y); let e2 = px(x + 2, y);
    let diag = px(x - 1, y - 1) + px(x + 1, y - 1) + px(x - 1, y + 1) + px(x + 1, y + 1);
    let here = cfa_at(x, y);
    var r: f32; var g: f32; var b: f32;
    if (here == 1u) {
        let horiz = (5.0 * c + 4.0 * (we + e) - diag - (w2 + e2) + 0.5 * (n2 + s2)) * 0.125;
        let vert = (5.0 * c + 4.0 * (n + s) - diag - (n2 + s2) + 0.5 * (w2 + e2)) * 0.125;
        if (cfa_at(x ^ 1, y) == 0u) { r = horiz; g = c; b = vert; } else { r = vert; g = c; b = horiz; }
    } else {
        let gg = (4.0 * c + 2.0 * (n + s + we + e) - (n2 + s2 + w2 + e2)) * 0.125;
        let opp = (6.0 * c + 2.0 * diag - 1.5 * (n2 + s2 + w2 + e2)) * 0.125;
        if (here == 0u) { r = c; g = gg; b = opp; } else { r = opp; g = gg; b = c; }
    }
    return max(vec3<f32>(r, g, b), vec3<f32>(0.0));
}
fn span(i: u32, n: u32, len: u32) -> vec2<u32> {
    let s = f32(len) / f32(n);
    let a = u32(f32(i) * s);
    return vec2<u32>(a, max(min(u32(f32(i + 1u) * s), len), a + 1u));
}
fn k(t: u32) -> f32 { if (t < 4u) { return p.k0[t]; } if (t < 8u) { return p.k1[t - 4u]; } return p.k2[t - 8u]; }
@compute @workgroup_size(8, 8)
fn shrink(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.mw || id.y >= p.mh) { return; }
    let xs = span(id.x, p.mw, p.cw); let ys = span(id.y, p.mh, p.ch);
    var acc = vec3<f32>(0.0);
    for (var y = ys.x; y < ys.y; y++) { for (var x = xs.x; x < xs.y; x++) { acc += malvar(i32(x + p.cx), i32(y + p.cy)); } }
    mid[id.y * p.mw + id.x] = vec4<f32>(acc / f32((ys.y - ys.x) * (xs.y - xs.x)), 0.0);
}
@compute @workgroup_size(8, 8)
fn halve_rows(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.ow || id.y >= p.mh) { return; }
    var acc = vec4<f32>(0.0);
    for (var t = 0u; t < 12u; t++) { let i = min(u32(max(i32(2u * id.x + t) - 5, 0)), p.mw - 1u); acc += k(t) * mid[id.y * p.mw + i]; }
    rows[id.y * p.ow + id.x] = acc;
}
@compute @workgroup_size(8, 8)
fn halve_cols(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.ow || id.y >= p.oh) { return; }
    var acc = vec4<f32>(0.0);
    for (var t = 0u; t < 12u; t++) { let i = min(u32(max(i32(2u * id.y + t) - 5, 0)), p.mh - 1u); acc += k(t) * rows[i * p.ow + id.x]; }
    outp[id.y * p.ow + id.x] = max(acc, vec4<f32>(0.0));
}
"#;

/// The GPU, set up for making small pictures (kept and reused between photos).
pub struct OnGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    shrink: wgpu::ComputePipeline,
    halve_rows: wgpu::ComputePipeline,
    halve_cols: wgpu::ComputePipeline,
    /// The graphics chip's name.
    pub name: String,
}

impl OnGpu {
    /// A real graphics chip (not processor-based graphics), or None.
    pub fn new() -> Option<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::util::backend_bits_from_env().unwrap_or(wgpu::Backends::PRIMARY), ..Default::default() });
        let adapter = crate::render::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, compatible_surface: None, force_fallback_adapter: false }))?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            return None;
        }
        let limits = wgpu::Limits {
            max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d,
            max_storage_buffer_binding_size: adapter.limits().max_storage_buffer_binding_size,
            max_buffer_size: adapter.limits().max_buffer_size,
            ..wgpu::Limits::default()
        };
        let (device, queue) = crate::render::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("working copies"), required_features: wgpu::Features::empty(), required_limits: limits }, None)).ok()?;
        let storage = |binding| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                storage(2),
                storage(3),
                storage(4),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("working copy shrink"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let pipe = |entry| device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(entry), layout: Some(&pl), module: &module, entry_point: entry });
        let (shrink, halve_rows, halve_cols) = (pipe("shrink"), pipe("halve_rows"), pipe("halve_cols"));
        Some(Self { device, queue, layout, shrink, halve_rows, halve_cols, name: info.name })
    }

    /// The small picture on the GPU: interleaved RGB, `size(..)` pixels.
    pub fn run(&self, s: &Sensor, long: usize) -> Result<(Vec<f32>, usize, usize), String> {
        use wgpu::util::DeviceExt;
        let (device, queue) = (&self.device, &self.queue);
        let (cx, cy, cw, ch) = s.crop;
        let (w, h) = size(cw, ch, long);
        let (mw, mh) = (w * 2, h * 2);
        if s.width.max(s.height) as u32 > device.limits().max_texture_dimension_2d {
            return Err("sensor larger than the GPU's texture limit".into());
        }
        let tex = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: s.width as u32, height: s.height as u32, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::R32Float, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(s.data),
        );
        let k = halving_weights();
        let c = |r: usize, cc: usize| s.cfa[r][cc] as u32;
        let ints: [u32; 16] = [s.width as u32, s.height as u32, cx as u32, cy as u32, cw as u32, ch as u32, mw as u32, mh as u32, c(0, 0), c(0, 1), c(1, 0), c(1, 1), w as u32, h as u32, 0, 0];
        let mut params: Vec<u8> = bytemuck::cast_slice(&ints).to_vec();
        params.extend_from_slice(bytemuck::cast_slice(&k));
        let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &params, usage: wgpu::BufferUsages::UNIFORM });
        let buf = |n: usize, extra| device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (n * 16) as u64, usage: wgpu::BufferUsages::STORAGE | extra, mapped_at_creation: false });
        let (mid, rows, out) = (buf(mw * mh, wgpu::BufferUsages::empty()), buf(w * mh, wgpu::BufferUsages::empty()), buf(w * h, wgpu::BufferUsages::COPY_SRC));
        let back = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (w * h * 16) as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let view = tex.create_view(&Default::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 2, resource: mid.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: rows.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: out.as_entire_binding() },
            ],
        });
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, &bg, &[]);
            pass.set_pipeline(&self.shrink);
            pass.dispatch_workgroups((mw as u32).div_ceil(8), (mh as u32).div_ceil(8), 1);
            pass.set_pipeline(&self.halve_rows);
            pass.dispatch_workgroups((w as u32).div_ceil(8), (mh as u32).div_ceil(8), 1);
            pass.set_pipeline(&self.halve_cols);
            pass.dispatch_workgroups((w as u32).div_ceil(8), (h as u32).div_ceil(8), 1);
        }
        enc.copy_buffer_to_buffer(&out, 0, &back, 0, (w * h * 16) as u64);
        queue.submit([enc.finish()]);
        let slice = back.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        // Polled rather than waited on: a long wait can fail on some drivers.
        let started = std::time::Instant::now();
        loop {
            device.poll(wgpu::Maintain::Poll);
            if let Ok(r) = rx.try_recv() {
                r.map_err(|e| format!("GPU read-back failed: {e}"))?;
                break;
            }
            if started.elapsed().as_secs() > 60 {
                return Err("the GPU did not finish".into());
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        let rgb: Vec<f32> = bytemuck::cast_slice::<u8, f32>(&slice.get_mapped_range()).chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        back.unmap();
        Ok((rgb, w, h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halving_keeps_flat_colour() {
        let (w, h) = (5, 3);
        let mid: Vec<f32> = (0..w * 2 * h * 2).flat_map(|_| [0.25, 0.5, 0.75]).collect();
        let out = halve(&mid, w, h);
        assert!(out.chunks(3).all(|p| (p[0] - 0.25).abs() < 1e-5 && (p[1] - 0.5).abs() < 1e-5 && (p[2] - 0.75).abs() < 1e-5));
    }
}
