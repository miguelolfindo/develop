//! AI raw denoise: the RawNIND UtNet2 Bayer model (darktable-ai's ONNX export, GPL-3.0),
//! run through ONNX Runtime. It works on the sensor data before demosaicing and returns a
//! clean, already-demosaiced picture in the camera's own colour, so it takes the place of
//! the demosaic step in stage 1.
//!
//! Model contract: input `[1, 4, 512, 512]` = R, G1, G2, B planes of an RGGB mosaic at half
//! resolution, black = 0 and sensor saturation = 1, no white balance. Output
//! `[1, 3, 1024, 1024]` = camera RGB at full resolution with an arbitrary gain and a small
//! colour shift, both matched back to the input, colour by colour, here.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use ort::session::Session;
use ort::value::Tensor;

const TILE: usize = 512;
/// Tiles overlap by this many (half-resolution) pixels and are cross-faded across it.
const OVERLAP: usize = 48;
/// The two RawNIND models: one for Bayer sensor data, one for pictures that are already
/// RGB (linear DNG from phones, for example).
#[derive(Clone, Copy, PartialEq)]
pub enum Model {
    Bayer,
    Linear,
}

impl Model {
    fn file(self) -> &'static str {
        match self {
            Model::Bayer => "rawnind_bayer.onnx",
            Model::Linear => "rawnind_linear.onnx",
        }
    }
}

/// Progress for the UI: tiles done in the high 16 bits, total tiles in the low 16.
pub static PROGRESS: AtomicU32 = AtomicU32::new(0);

pub fn progress() -> Option<(u32, u32)> {
    let p = PROGRESS.load(Ordering::Relaxed);
    (p & 0xffff != 0).then_some((p >> 16, p & 0xffff))
}

struct Engine {
    session: Mutex<Session>,
    device: &'static str,
}

/// ONNX Runtime allows one environment per process; both models share it.
static ENVIRONMENT: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();
static ENGINES: [OnceLock<Result<Engine, String>>; 2] = [OnceLock::new(), OnceLock::new()];

/// A model file: `models/<name>` beside the program, in a folder above it (development),
/// or in the app bundle's Resources (macOS).
pub fn model_path(model: Model) -> Option<PathBuf> {
    find_model(model.file())
}

/// Any model file by name, looked for as `model_path` does (also used by skin.rs).
pub fn find_model(file: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .take(4)
        .flat_map(|dir| [dir.join("models").join(file), dir.join(file), dir.join("Resources").join("models").join(file)])
        .find(|p| p.is_file())
}

/// The process's ONNX Runtime environment (one per process, shared by every model).
pub fn environment() -> Result<&'static ort::environment::Environment, String> {
    ENVIRONMENT
        .get_or_init(|| ort::init().with_name("develop").build().map_err(|e| format!("ONNX Runtime: {e}")))
        .as_ref()
        .map_err(|e| e.clone())
}

fn engine(model: Model) -> Result<&'static Engine, String> {
    ENGINES[model as usize]
        .get_or_init(|| {
            let path = model_path(model).ok_or_else(|| format!("The denoise model ({}) was not found.", model.file()))?;
            let text = |e: ort::Error| format!("ONNX Runtime: {e}");
            let environment = environment()?;
            // GPU first (DirectML on any DirectX 12 card, CoreML on a Mac); the processor if that
            // fails. darktable found the Bayer model overflows in half precision on Apple's GPU and
            // Neural Engine, so on a Mac that one runs on the processor.
            let use_gpu = !(cfg!(target_os = "macos") && model == Model::Bayer);
            let gpu = || -> Result<Session, String> {
                let mut builder = Session::builder(environment)
                    .map_err(text)?
                    .with_parallel_execution(false)
                    .map_err(|e| e.to_string())?
                    .with_memory_pattern(false)
                    .map_err(|e| e.to_string())?
                    .with_execution_providers([gpu_provider()])
                    .map_err(|e| e.to_string())?;
                builder.commit_from_file(&path).map_err(text)
            };
            let attempt = if use_gpu { gpu() } else { Err(String::new()) };
            let (session, device) = match attempt {
                Ok(session) => (session, "GPU"),
                Err(_) => {
                    let mut builder = Session::builder(environment).map_err(text)?;
                    (builder.commit_from_file(&path).map_err(text)?, "CPU")
                }
            };
            Ok(Engine { session: Mutex::new(session), device })
        })
        .as_ref()
        .map_err(|e| e.clone())
}
/// The GPU backend for this platform: DirectML on Windows (any DirectX 12 card), CoreML on
/// macOS. Elsewhere there is none and the model runs on the processor.
/// Open a model where it runs fastest on this computer: on the graphics chip (DirectML on
/// Windows, CoreML on a Mac) and on the processor, each timed on a blank input of `shape` (twice;
/// the first run sets things up). The graphics chip is kept when it is clearly faster; the
/// processor otherwise, and whenever the graphics chip can't run it. `input` names the model's
/// input when it has several. Returns the session and where it runs ("GPU" or "CPU").
/// `DEVELOP_AI_DEVICE=cpu` or `gpu` chooses instead.
pub fn open_fastest(path: &std::path::Path, shape: &[usize], input: Option<&str>) -> Result<(Session, &'static str), String> {
    let environment = environment()?;
    let text = |e: ort::Error| format!("ONNX Runtime: {e}");
    let time = |session: &mut Session| -> Option<f32> {
        let mut best = f32::MAX;
        for _ in 0..2 {
            let n: usize = shape.iter().product();
            let tensor = Tensor::from_array((shape.to_vec(), vec![0f32; n].into_boxed_slice())).ok()?;
            let t = std::time::Instant::now();
            let ok = match input {
                Some(name) => session.run(ort::inputs![name => tensor]).is_ok(),
                None => session.run(ort::inputs![tensor]).is_ok(),
            };
            if !ok {
                return None;
            }
            best = t.elapsed().as_secs_f32();
        }
        Some(best)
    };
    // DEVELOP_AI_DEVICE=cpu or gpu: the user's choice instead of the timing.
    let choice = std::env::var("DEVELOP_AI_DEVICE").unwrap_or_default().to_ascii_lowercase();
    let mut cpu = Session::builder(environment).map_err(text)?.commit_from_file(path).map_err(text)?;
    if cfg!(not(any(windows, target_os = "macos"))) || choice == "cpu" {
        return Ok((cpu, "CPU"));
    }
    let gpu = Session::builder(environment)
        .map_err(text)
        .and_then(|b| b.with_parallel_execution(false).map_err(|e| e.to_string()))
        .and_then(|b| b.with_memory_pattern(false).map_err(|e| e.to_string()))
        .and_then(|b| b.with_execution_providers([gpu_provider()]).map_err(|e| e.to_string()))
        .and_then(|mut b| b.commit_from_file(path).map_err(text));
    let Ok(mut gpu) = gpu else { return Ok((cpu, "CPU")) };
    if choice == "gpu" {
        return Ok((gpu, "GPU"));
    }
    let cpu_time = time(&mut cpu);
    match (time(&mut gpu), cpu_time) {
        (Some(g), Some(c)) if g < c * 0.85 => Ok((gpu, "GPU")),
        (Some(_), None) => Ok((gpu, "GPU")),
        _ => Ok((cpu, "CPU")),
    }
}

#[cfg(windows)]
fn gpu_provider() -> ort::ep::ExecutionProviderDispatch {
    ort::ep::DirectML::default().build().error_on_failure()
}

#[cfg(target_os = "macos")]
fn gpu_provider() -> ort::ep::ExecutionProviderDispatch {
    ort::ep::CoreML::default().build().error_on_failure()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn gpu_provider() -> ort::ep::ExecutionProviderDispatch {
    ort::ep::CPU::default().build()
}

pub struct Denoised {
    /// Interleaved RGB, `2 * width` by `2 * height` of the planes given.
    pub rgb: Vec<f32>,
    /// A line for the info panel: device, time, tiles.
    pub note: String,
}

/// Tile start positions covering `n` with tiles of `TILE`, overlapping by at least `OVERLAP`.
fn starts(n: usize) -> Vec<usize> {
    if n <= TILE {
        return vec![0];
    }
    let stride = TILE - OVERLAP;
    let count = (n - TILE).div_ceil(stride) + 1;
    (0..count).map(|i| (i * stride).min(n - TILE)).collect()
}

fn mirror(i: usize, n: usize) -> usize {
    if i < n {
        i
    } else {
        (2 * n).saturating_sub(i + 2).min(n - 1)
    }
}

/// Denoise four half-resolution Bayer planes (R, G1, G2, B), each `width * height`.
pub fn run(planes: &[Vec<f32>; 4], width: usize, height: usize) -> Result<Denoised, String> {
    let started = std::time::Instant::now();
    let engine = engine(Model::Bayer)?;
    let mut session = engine.session.lock().map_err(|_| "The denoiser is unavailable.".to_owned())?;

    let (out_w, out_h) = (width * 2, height * 2);
    let mut sum = vec![0f32; out_w * out_h * 3];
    let mut weight = vec![0f32; out_w * out_h];
    let (xs, ys) = (starts(width), starts(height));
    let total = (xs.len() * ys.len()) as u32;
    let mut done = 0u32;
    PROGRESS.store(total.min(0xffff), Ordering::Relaxed);

    // Cross-fade weight along one axis of a tile, in output pixels.
    let ramp: Vec<f32> = (0..TILE * 2).map(|i| ((i.min(TILE * 2 - 1 - i) + 1) as f32 / (OVERLAP * 2) as f32).min(1.0)).collect();
    // For matching the model's gain to the input, per colour (see `channel_gains`).
    let (mut input_total, mut output_total) = ([0f64; 3], [0f64; 3]);

    let result = (|| -> Result<(), String> {
        for &ty in &ys {
            for &tx in &xs {
                let mut input = vec![0f32; 4 * TILE * TILE];
                for (c, plane) in planes.iter().enumerate() {
                    let dst = &mut input[c * TILE * TILE..(c + 1) * TILE * TILE];
                    for y in 0..TILE {
                        let row = mirror(ty + y, height) * width;
                        for x in 0..TILE {
                            dst[y * TILE + x] = plane[row + mirror(tx + x, width)];
                        }
                    }
                }
                // The mosaic's colours: R, the mean of G1 and G2, and B.
                let plane_sum = |c: usize| input[c * TILE * TILE..(c + 1) * TILE * TILE].iter().map(|&v| v as f64).sum::<f64>();
                input_total[0] += plane_sum(0);
                input_total[1] += 0.5 * (plane_sum(1) + plane_sum(2));
                input_total[2] += plane_sum(3);

                let tensor = Tensor::from_array(([1usize, 4, TILE, TILE], input.into_boxed_slice())).map_err(|e| e.to_string())?;
                let outputs = session.run(ort::inputs![tensor]).map_err(|e| format!("Denoise failed: {e}"))?;
                let (_, data) = outputs[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
                let side = TILE * 2;
                if data.len() != 3 * side * side {
                    return Err("The denoise model returned an unexpected size.".into());
                }
                // Each output pixel stands for a quarter of an input sample's area.
                for (c, total) in output_total.iter_mut().enumerate() {
                    *total += data[c * side * side..(c + 1) * side * side].iter().map(|&v| v as f64).sum::<f64>() * 0.25;
                }

                for y in 0..side.min(out_h - ty * 2) {
                    let oy = ty * 2 + y;
                    for x in 0..side.min(out_w - tx * 2) {
                        let ox = tx * 2 + x;
                        let w = ramp[y] * ramp[x];
                        let o = oy * out_w + ox;
                        weight[o] += w;
                        for c in 0..3 {
                            sum[o * 3 + c] += w * data[c * side * side + y * side + x];
                        }
                    }
                }
                done += 1;
                PROGRESS.store((done.min(0xffff) << 16) | total.min(0xffff), Ordering::Relaxed);
            }
        }
        Ok(())
    })();
    PROGRESS.store(0, Ordering::Relaxed);
    result?;

    let gains = channel_gains(input_total, output_total);
    use rayon::prelude::*;
    sum.par_chunks_mut(3).zip(weight.par_iter()).for_each(|(rgb, &w)| {
        for (v, g) in rgb.iter_mut().zip(gains) {
            *v = (*v * g / w.max(1e-6)).max(0.0);
        }
    });
    let note = format!("AI denoise: {:.1} s on the {} ({total} tiles)", started.elapsed().as_secs_f32(), engine.device);
    Ok(Denoised { rgb: sum, note })
}

/// How far a colour's gain may stray from the overall one: past this the model's output is
/// not to be trusted for that colour, and the overall gain is used instead.
const CHANNEL_GAIN_SPREAD: f32 = 1.25;

/// Gains that bring the Bayer model's output back to the input, per colour. The model's
/// overall brightness is arbitrary, and it also shifts the colours a little (warmer, as seen on
/// Sony raws): matching each colour's total to the mosaic's undoes both, so denoise changes the
/// noise and not the colour, the same as the plain demosaic it stands in for. A colour that
/// would need a gain far from the others' is held near the overall gain.
fn channel_gains(input: [f64; 3], output: [f64; 3]) -> [f32; 3] {
    let (all_in, all_out): (f64, f64) = (input.iter().sum(), output.iter().sum());
    let overall = if all_out.abs() > 1e-9 { (all_in / all_out) as f32 } else { 1.0 };
    std::array::from_fn(|c| {
        if output[c].abs() <= 1e-9 || overall <= 0.0 {
            return overall;
        }
        let g = (input[c] / output[c]) as f32;
        if g > 0.0 { g.clamp(overall / CHANNEL_GAIN_SPREAD, overall * CHANNEL_GAIN_SPREAD) } else { overall }
    })
}

/// Denoise a picture that is already RGB (a linear DNG), interleaved, `width` x `height`,
/// in linear Rec.2020 with black = 0. Tiles of 512 x 512 in, 512 x 512 out.
pub fn run_linear(rgb: &[f32], width: usize, height: usize) -> Result<Denoised, String> {
    let started = std::time::Instant::now();
    let engine = engine(Model::Linear)?;
    let mut session = engine.session.lock().map_err(|_| "The denoiser is unavailable.".to_owned())?;

    let mut sum = vec![0f32; width * height * 3];
    let mut weight = vec![0f32; width * height];
    let (xs, ys) = (starts(width), starts(height));
    let total = (xs.len() * ys.len()) as u32;
    let mut done = 0u32;
    PROGRESS.store(total.min(0xffff), Ordering::Relaxed);
    let ramp: Vec<f32> = (0..TILE).map(|i| ((i.min(TILE - 1 - i) + 1) as f32 / OVERLAP as f32).min(1.0)).collect();
    // Per colour, so the model's colour drift is undone as well as its brightness.
    let (mut input_total, mut output_total) = ([0f64; 3], [0f64; 3]);

    let result = (|| -> Result<(), String> {
        for &ty in &ys {
            for &tx in &xs {
                let mut input = vec![0f32; 3 * TILE * TILE];
                for y in 0..TILE {
                    let row = mirror(ty + y, height) * width;
                    for x in 0..TILE {
                        let p = (row + mirror(tx + x, width)) * 3;
                        for c in 0..3 {
                            input[c * TILE * TILE + y * TILE + x] = rgb[p + c];
                        }
                    }
                }
                for (c, plane) in input.chunks_exact(TILE * TILE).enumerate() {
                    input_total[c] += plane.iter().map(|&v| v as f64).sum::<f64>();
                }
                let tensor = Tensor::from_array(([1usize, 3, TILE, TILE], input.into_boxed_slice())).map_err(|e| e.to_string())?;
                let outputs = session.run(ort::inputs![tensor]).map_err(|e| format!("Denoise failed: {e}"))?;
                let (_, data) = outputs[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
                if data.len() != 3 * TILE * TILE {
                    return Err("The denoise model returned an unexpected size.".into());
                }
                for (c, plane) in data.chunks_exact(TILE * TILE).enumerate() {
                    output_total[c] += plane.iter().map(|&v| v as f64).sum::<f64>();
                }
                for y in 0..TILE.min(height - ty) {
                    for x in 0..TILE.min(width - tx) {
                        let w = ramp[y] * ramp[x];
                        let o = (ty + y) * width + tx + x;
                        weight[o] += w;
                        for c in 0..3 {
                            sum[o * 3 + c] += w * data[c * TILE * TILE + y * TILE + x];
                        }
                    }
                }
                done += 1;
                PROGRESS.store((done.min(0xffff) << 16) | total.min(0xffff), Ordering::Relaxed);
            }
        }
        Ok(())
    })();
    PROGRESS.store(0, Ordering::Relaxed);
    result?;

    // The model's overall brightness is arbitrary (even its sign), and it drifts colour a
    // little (warmer on Samsung Expert RAW files): match each colour to the input.
    let gains: [f32; 3] = std::array::from_fn(|c| if output_total[c].abs() > 1e-9 { (input_total[c] / output_total[c]) as f32 } else { 1.0 });
    use rayon::prelude::*;
    sum.par_chunks_mut(3).zip(weight.par_iter()).for_each(|(px, &w)| {
        // Not clamped here: in Rec.2020, saturated colours (cyan lights, say) have negative
        // values, and clamping them would add their opposite colour. The caller clamps after
        // converting back to camera colour.
        for (v, g) in px.iter_mut().zip(gains) {
            *v *= g / w.max(1e-6);
        }
    });
    let note = format!("AI denoise: {:.1} s on the {} ({total} tiles)", started.elapsed().as_secs_f32(), engine.device);
    Ok(Denoised { rgb: sum, note })
}
#[cfg(test)]
mod tests {
    use super::channel_gains;

    #[test]
    fn denoise_output_is_matched_to_the_mosaic_per_colour() {
        // An output twice as bright overall, with red 10% high and blue 10% low (warmer).
        let input = [100.0, 200.0, 80.0];
        let output = [220.0, 400.0, 144.0];
        let g = channel_gains(input, output);
        for c in 0..3 {
            assert!((output[c] as f32 * g[c] - input[c] as f32).abs() < 1e-3, "colour {c} back to the input");
        }
    }

    #[test]
    fn a_colour_far_off_is_held_near_the_overall_gain() {
        let g = channel_gains([100.0, 100.0, 100.0], [100.0, 100.0, 10.0]);
        let overall = 300.0 / 210.0;
        assert!((g[2] - overall * 1.25).abs() < 1e-4);
        assert_eq!(channel_gains([1.0, 1.0, 1.0], [0.0, 0.0, 0.0]), [1.0; 3]);
    }
}
