//! Working copies for the phone: a raw's decoded, unedited camera data at 2048 pixels on the
//! long side, so the phone's engine applies the same edit the desktop would and a photo looks
//! the same on both.
//!
//! File layout: `DVWC`, the header's length (u32, little-endian), the header (JSON), then the
//! picture as JPEG XL: 16 bits per channel, camera RGB with the as-shot white balance applied,
//! divided by `headroom` and stored on a log curve (`log2(1 + x * (2^stops - 1)) / stops`) so
//! the shadows keep their detail through the lossy compression. Undo the curve, multiply by
//! `headroom` and divide by `white_balance` to get the camera's linear data back.

use std::path::Path;

/// Bumped whenever what a working copy holds changes: a helper on another version leaves the job
/// to the server, so a copy looks the same whichever machine made it.
pub const FORMAT: u32 = 2;
/// Long side in pixels.
pub const LONG: u32 = 2048;
/// Stops covered by the log curve.
pub const CURVE_STOPS: f32 = 14.0;
/// JPEG XL distance (lower = closer to the original; 1 = visually lossless at normal size).
pub const DISTANCE: f32 = 0.5;
const MAGIC: &[u8; 4] = b"DVWC";

/// What a helper must match to make working copies for a server: the format and the engine.
pub fn version() -> String {
    format!("{FORMAT}/{}", env!("CARGO_PKG_VERSION"))
}

/// The header and the JPEG XL picture of a working copy.
pub fn split(bytes: &[u8]) -> Result<(serde_json::Value, &[u8]), String> {
    if bytes.len() < 8 || &bytes[..4] != MAGIC {
        return Err("not a working copy".into());
    }
    let len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let header = bytes.get(8..8 + len).ok_or("working copy cut short")?;
    let header: serde_json::Value = serde_json::from_slice(header).map_err(|e| format!("working copy header: {e}"))?;
    Ok((header, &bytes[8 + len..]))
}

/// `copy` (a whole working copy) with the lens details of its raw at `path` in the header, for a
/// phone, which has no raw to read them from. The server adds them as it sends a copy, so copies
/// made before 0.6.4, which don't have them, need not be made again.
pub fn with_lens(copy: Vec<u8>, path: &Path) -> Vec<u8> {
    let Ok((mut header, picture)) = split(&copy) else { return copy };
    if !header["lens"].is_null() {
        return copy;
    }
    let Some((exif, embedded)) = crate::raw::lens_details(path) else { return copy };
    header["lens"] = lens_header(&exif, embedded.as_ref());
    pack(MAGIC, &header, picture)
}

fn lens_header(exif: &crate::lens::Exif, embedded: Option<&crate::lens::Embedded>) -> serde_json::Value {
    serde_json::json!({
        "make": exif.make,
        "model": exif.model,
        "lens_make": exif.lens_make,
        "lens_model": exif.lens_model,
        "focal": exif.focal,
        "fnumber": exif.fnumber,
        "embedded": embedded.map(|e| &e.knots),
    })
}

/// The lens details in a working copy's header. None in copies made before 0.6.4.
pub fn lens_from_header(header: &serde_json::Value) -> Option<(crate::lens::Exif, Option<crate::lens::Embedded>)> {
    let lens = header.get("lens").filter(|l| l.is_object())?;
    let text = |key: &str| lens[key].as_str().unwrap_or_default().to_owned();
    let number = |key: &str| lens[key].as_f64().map_or(0.0, |v| v as f32);
    let exif = crate::lens::Exif { make: text("make"), model: text("model"), lens_make: text("lens_make"), lens_model: text("lens_model"), focal: number("focal"), fnumber: number("fnumber") };
    let knots = serde_json::from_value::<Vec<[f32; 4]>>(lens["embedded"].clone()).ok().filter(|k| (2..=16).contains(&k.len()));
    Some((exif, knots.map(|knots| crate::lens::Embedded { knots })))
}

/// A working copy read back: its header, and the camera's linear data (interleaved RGB, as
/// the raw decoder gives it, before white balance) at the copy's size.
pub struct Opened {
    pub header: serde_json::Value,
    pub rgb: Vec<f32>,
    pub width: u32,
    pub height: u32,
}

/// Read a working copy (as the server keeps it): undo the JPEG XL, the log curve, the headroom
/// and the white balance, as the module's notes describe.
pub fn decode(bytes: &[u8]) -> Result<Opened, String> {
    let (header, jxl) = split(bytes)?;
    if header["format"].as_u64() != Some(FORMAT as u64) {
        return Err(format!("working copy format {} (this Develop reads {FORMAT})", header["format"]));
    }
    let image = jxl_oxide::JxlImage::builder().read(std::io::Cursor::new(jxl)).map_err(|e| format!("working copy picture: {e}"))?;
    let render = image.render_frame(0).map_err(|e| format!("working copy picture: {e}"))?;
    let mut stream = render.stream_no_alpha();
    let (width, height, channels) = (stream.width(), stream.height(), stream.channels() as usize);
    if channels != 3 || header["width"].as_u64() != Some(width as u64) || header["height"].as_u64() != Some(height as u64) {
        return Err("working copy picture does not match its header".into());
    }
    let mut encoded = vec![0f32; width as usize * height as usize * 3];
    stream.write_to_buffer(&mut encoded);
    let number = |v: &serde_json::Value, default: f32| v.as_f64().map_or(default, |x| x as f32);
    let stops = number(&header["curve"]["stops"], CURVE_STOPS);
    let headroom = number(&header["headroom"], 1.0).max(1e-6);
    let wb: [f32; 3] = std::array::from_fn(|c| number(&header["white_balance"][c], 1.0).max(1e-6));
    let top = 2f32.powf(stops) - 1.0;
    let rgb = encoded
        .chunks_exact(3)
        .flat_map(|p| [0, 1, 2].map(|c| ((p[c].clamp(0.0, 1.0) * stops).exp2() - 1.0) / top * headroom / wb[c]))
        .collect();
    Ok(Opened { header, rgb, width, height })
}

/// A working copy before compression: the header and the curve-encoded 16-bit picture.
pub struct Prepared {
    pub header: serde_json::Value,
    pub width: u32,
    pub height: u32,
    /// RGB, 16 bits per channel, on the log curve.
    pub data: Vec<u16>,
    /// "GPU" or "processor" (for the helper's log; not sent).
    pub made_on: &'static str,
}

/// Temperature and Tint as the phone applies them, worked out the desktop's way: for Kelvin at
/// 33 steps evenly spaced in mired from KELVIN_MIN to KELVIN_MAX, and Tint at -150, -75, 0, 75
/// and 150 (Kelvin outer, Tint inner), the R, G, B factors to multiply the copy by. Each is the
/// desktop's gains for that setting (divided by their smallest, as the editor does) over the
/// same for the photo as it opens (as-shot Kelvin, Tint 0), so the as-opened setting is 1, 1, 1.
fn wb_table(color: &crate::color::CameraColor) -> serde_json::Value {
    use crate::color::{KELVIN_MAX, KELVIN_MIN};
    let (hi, lo) = (1e6 / KELVIN_MIN, 1e6 / KELVIN_MAX);
    let mut gains = Vec::with_capacity(33 * 5);
    for i in 0..33 {
        let kelvin = 1e6 / (hi - (hi - lo) * i as f32 / 32.0);
        for tint in [-150.0, -75.0, 0.0, 75.0, 150.0] {
            gains.push(color.gains_from_opening(kelvin, tint).map(|g| (g * 1e5).round() / 1e5));
        }
    }
    serde_json::json!({
        "kelvin": { "from": KELVIN_MIN, "to": KELVIN_MAX, "steps": 33, "spacing": "mired" },
        "tint": [-150, -75, 0, 75, 150],
        "gains": gains,
    })
}

/// Decode the raw at `path` into a working copy's picture: the heavy part, done by the server
/// or a desktop helper. A Bayer raw goes straight from the sensor data to the small size, on
/// `gpu` when given (see `Maker`), else on the processor; other raws take the editor's path.
pub fn prepare(path: &Path, gpu: Option<&crate::shrink::OnGpu>) -> Result<Prepared, String> {
    let (rgb, w, h, image, made_on) = match crate::raw::load_small(path, LONG as usize, gpu)? {
        Some(small) => (small.rgb, small.width as u32, small.height as u32, small.image, small.made_on),
        None => {
            let image = crate::raw::load(path, 16384, false)?;
            if image.input_mode == 2 {
                return Err("not a raw".into());
            }
            // The smallest level at least LONG pixels on the long side, then resized to LONG.
            let mip = image.mips.iter().rev().find(|m| m.width.max(m.height) >= LONG).unwrap_or(&image.mips[0]);
            let rgb: Vec<f32> = mip.rgba.chunks(4).flat_map(|p| [0, 1, 2].map(|c| half::f16::from_bits(p[c]).to_f32())).collect();
            let buf = image::ImageBuffer::<image::Rgb<f32>, _>::from_raw(mip.width, mip.height, rgb).ok_or("bad picture size")?;
            let s = (LONG as f32 / mip.width.max(mip.height) as f32).min(1.0);
            let (w, h) = (((mip.width as f32 * s).round() as u32).max(1), ((mip.height as f32 * s).round() as u32).max(1));
            let small = if (w, h) == (mip.width, mip.height) { buf } else { image::imageops::resize(&buf, w, h, image::imageops::FilterType::Lanczos3) };
            (small.into_raw(), w, h, image, "processor")
        }
    };

    let wb = image.as_shot_wb;
    let headroom = wb.iter().cloned().fold(1.0f32, f32::max);
    let top = 2f32.powf(CURVE_STOPS) - 1.0;
    let data: Vec<u16> = rgb
        .chunks_exact(3)
        .flat_map(|p| {
            [0, 1, 2].map(|c| {
                let x = (p[c] * wb[c] / headroom).clamp(0.0, 1.0);
                ((1.0 + x * top).log2() / CURVE_STOPS * 65535.0).round() as u16
            })
        })
        .collect();
    let source = std::fs::metadata(path).ok();
    // The white balance the camera recorded, as Develop's Temperature slider reads it, so the
    // phone opens the photo at the same Kelvin as the desktop.
    let color = crate::color::CameraColor::new(image.xyz_to_cam, image.as_shot_wb);
    let header = serde_json::json!({
        "format": FORMAT,
        "engine": env!("CARGO_PKG_VERSION"),
        "width": w,
        "height": h,
        "full_width": image.full_width,
        "full_height": image.full_height,
        "quarter_turns": image.quarter_turns,
        "camera": image.camera,
        "make": image.photo.make,
        "model": image.photo.model,
        "lens_model": image.photo.lens_model,
        "lens": lens_header(&image.exif, image.embedded.as_ref()),
        "xyz_to_cam": image.xyz_to_cam,
        "white_balance": wb,
        "as_shot_kelvin": color.as_shot_kelvin,
        "wb_table": wb_table(&color),
        "headroom": headroom,
        "curve": { "kind": "log2", "stops": CURVE_STOPS },
        "input_mode": image.input_mode,
        "baseline_exposure": image.baseline_exposure,
        "exposure_compensation": image.exposure_compensation,
        "source_bytes": source.as_ref().map(|m| m.len()),
    });
    Ok(Prepared { header, width: w, height: h, data, made_on })
}

/// What is said of a photo that made the raw reader stop.
pub const CRASHED: &str = "the raw reader can't open this photo";

/// Run `work`, so that a photo that makes the raw reader stop (it panics on some files) is that
/// photo's failure only, and not the end of the thread that makes everybody's copies.
pub fn guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| Err(CRASHED.into()))
}

/// Makes working copies on this computer, on the GPU only where that is faster: on a computer
/// with a weak processor. The first photo is made both ways to decide; the choice is kept.
pub struct Maker {
    gpu: Option<crate::shrink::OnGpu>,
    use_gpu: std::sync::OnceLock<bool>,
    /// What the first-photo test found, for the log.
    pub note: std::sync::Mutex<String>,
}

impl Maker {
    /// `try_gpu`: false on a file server (its processor is all it should use).
    pub fn new(try_gpu: bool) -> Self {
        let gpu = if try_gpu { crate::shrink::OnGpu::new() } else { None };
        Self { gpu, use_gpu: std::sync::OnceLock::new(), note: std::sync::Mutex::new(String::new()) }
    }

    /// Ask the maker to use the processor or the GPU from now on, skipping the test.
    pub fn with_choice(self, use_gpu: bool) -> Self {
        let _ = self.use_gpu.set(use_gpu && self.gpu.is_some());
        self
    }

    /// The graphics chip's name, if there is a usable one.
    pub fn gpu_name(&self) -> Option<&str> {
        self.gpu.as_ref().map(|g| g.name.as_str())
    }

    /// Whether the GPU is used, once the first photo has decided it.
    pub fn choice(&self) -> Option<bool> {
        self.use_gpu.get().copied()
    }

    pub fn prepare(&self, path: &Path) -> Result<Prepared, String> {
        let Some(gpu) = &self.gpu else { return prepare(path, None) };
        if let Some(&use_gpu) = self.use_gpu.get() {
            return prepare(path, use_gpu.then_some(gpu));
        }
        // The first photo: each way twice (the first run of each sets things up), keep the faster.
        let time = |g: Option<&crate::shrink::OnGpu>| -> Result<(f32, Prepared), String> {
            let _ = prepare(path, g)?;
            let t = std::time::Instant::now();
            let p = prepare(path, g)?;
            Ok((t.elapsed().as_secs_f32(), p))
        };
        let (cpu, p) = time(None)?;
        let use_gpu = match time(Some(gpu)) {
            // The GPU must be clearly faster: otherwise the processor, which every computer has.
            Ok((g, pg)) if pg.made_on == "GPU" && g < cpu * 0.85 => {
                *self.note.lock().unwrap() = format!("GPU ({}) {g:.2} s vs processor {cpu:.2} s: using the GPU", gpu.name);
                let _ = self.use_gpu.set(true);
                return Ok(pg);
            }
            Ok((g, _)) => {
                *self.note.lock().unwrap() = format!("GPU ({}) {g:.2} s vs processor {cpu:.2} s: using the processor", gpu.name);
                false
            }
            Err(e) => {
                *self.note.lock().unwrap() = format!("GPU failed ({e}): using the processor");
                false
            }
        };
        let _ = self.use_gpu.set(use_gpu);
        Ok(p)
    }
}

fn pack(magic: &[u8; 4], header: &serde_json::Value, body: &[u8]) -> Vec<u8> {
    let header = serde_json::to_vec(header).unwrap_or_default();
    let mut out = Vec::with_capacity(8 + header.len() + body.len());
    out.extend_from_slice(magic);
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(body);
    out
}

/// What a desktop helper sends back to a server that doesn't take finished copies (0.6.7 and
/// before): the prepared picture, lossless (16-bit PNG), for the server to compress.
pub fn to_upload(p: &Prepared) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    let bytes: Vec<u8> = p.data.iter().flat_map(|v| v.to_ne_bytes()).collect();
    let encoder = image::codecs::png::PngEncoder::new_with_quality(&mut png, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Paeth);
    image::ImageEncoder::write_image(encoder, &bytes, p.width, p.height, image::ExtendedColorType::Rgb16).map_err(|e| e.to_string())?;
    Ok(pack(UPLOAD_MAGIC, &p.header, &png))
}

/// Read what a helper sent back, checking it was made by this format and engine.
pub fn from_upload(bytes: &[u8]) -> Result<Prepared, String> {
    if bytes.len() < 8 || &bytes[..4] != UPLOAD_MAGIC {
        return Err("not a helper upload".into());
    }
    let len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let header: serde_json::Value = serde_json::from_slice(bytes.get(8..8 + len).ok_or("upload cut short")?).map_err(|e| e.to_string())?;
    if header["format"].as_u64() != Some(FORMAT as u64) || header["engine"].as_str() != Some(env!("CARGO_PKG_VERSION")) {
        return Err(format!("made by another version ({} / {})", header["format"], header["engine"]));
    }
    let img = image::load_from_memory_with_format(&bytes[8 + len..], image::ImageFormat::Png).map_err(|e| e.to_string())?.into_rgb16();
    let (width, height) = img.dimensions();
    if header["width"].as_u64() != Some(width as u64) || header["height"].as_u64() != Some(height as u64) {
        return Err("picture size does not match its header".into());
    }
    Ok(Prepared { header, width, height, data: img.into_raw(), made_on: "" })
}

const UPLOAD_MAGIC: &[u8; 4] = b"DVWU";

/// Whether what a helper sent back is a finished working copy (see `finished`).
pub fn is_finished(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// Check a working copy a helper finished itself: made by this format and engine, and a picture
/// of the size it says. The same version of Develop has the same encoder, so it is as if the
/// server had made it.
pub fn finished(bytes: &[u8]) -> Result<(), String> {
    let (header, jxl) = split(bytes)?;
    if header["format"].as_u64() != Some(FORMAT as u64) || header["engine"].as_str() != Some(env!("CARGO_PKG_VERSION")) {
        return Err(format!("made by another version ({} / {})", header["format"], header["engine"]));
    }
    let image = jxl_oxide::JxlImage::builder().read(std::io::Cursor::new(jxl)).map_err(|e| format!("working copy picture: {e}"))?;
    if header["width"].as_u64() != Some(image.width() as u64) || header["height"].as_u64() != Some(image.height() as u64) {
        return Err("picture size does not match its header".into());
    }
    if !image.is_loading_done() {
        return Err("working copy cut short".into());
    }
    Ok(())
}

/// Compress a prepared picture into the working copy sent to the phone.
#[cfg(feature = "encode")]
pub fn encode(p: &Prepared) -> Result<Vec<u8>, String> {
    // As many threads as background work may use here.
    let threads = rayon::current_num_threads().min(crate::threads::background()).max(1);
    let runner = jpegxl_rs::ThreadsRunner::new(None, Some(threads)).ok_or("JPEG XL encoder: no threads")?;
    let mut encoder = jpegxl_rs::encoder_builder().parallel_runner(&runner).quality(DISTANCE).build().map_err(|e| format!("JPEG XL encoder: {e}"))?;
    let jxl: jpegxl_rs::encode::EncoderResult<u16> = encoder.encode::<u16, u16>(&p.data, p.width, p.height).map_err(|e| format!("JPEG XL encoding: {e}"))?;
    Ok(pack(MAGIC, &p.header, &jxl.data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_details_travel_in_the_header() {
        let header = serde_json::json!({ "format": FORMAT });
        assert!(lens_from_header(&header).is_none());
        // Not a photo: the copy stays as it is.
        let copy = pack(MAGIC, &header, b"picture");
        assert_eq!(with_lens(copy.clone(), Path::new("no such file.arw")), copy);
        let knots = vec![[1.0, 1.0, 1.0, 0.0], [0.98, 1.001, 0.999, 0.2]];
        let sent = serde_json::json!({ "lens": { "lens_model": "50mm F1.4", "focal": 50.0, "embedded": knots } });
        let (exif, embedded) = lens_from_header(&sent).unwrap();
        assert_eq!((exif.lens_model.as_str(), exif.focal, exif.fnumber), ("50mm F1.4", 50.0, 0.0));
        assert_eq!(embedded.unwrap().knots, knots);
    }

    #[cfg(feature = "encode")]
    #[test]
    fn a_finished_copy_is_checked() {
        let copy = |engine: &str, says: u32| {
            let data: Vec<u16> = (0..64 * 40 * 3).map(|i| (i * 7 % 60000) as u16).collect();
            let header = serde_json::json!({ "format": FORMAT, "engine": engine, "width": says, "height": 40 });
            encode(&Prepared { header, width: 64, height: 40, data, made_on: "" }).unwrap()
        };
        let good = copy(env!("CARGO_PKG_VERSION"), 64);
        assert!(is_finished(&good));
        finished(&good).unwrap();
        // Cut short on the way, of another size than it says, by another engine, or not a picture.
        assert!(finished(&good[..good.len() - 20]).is_err());
        assert!(finished(&copy(env!("CARGO_PKG_VERSION"), 65)).is_err());
        assert!(finished(&copy("0.0.1", 64)).is_err());
        let header = serde_json::json!({ "format": FORMAT, "engine": env!("CARGO_PKG_VERSION"), "width": 64, "height": 40 });
        assert!(finished(&pack(MAGIC, &header, b"not a picture")).is_err());
    }

    #[test]
    fn upload_round_trip() {
        let data: Vec<u16> = (0..6 * 4 * 3).map(|i| (i * 900) as u16).collect();
        let header = serde_json::json!({ "format": FORMAT, "engine": env!("CARGO_PKG_VERSION"), "width": 6, "height": 4 });
        let p = Prepared { header, width: 6, height: 4, data: data.clone(), made_on: "" };
        let back = from_upload(&to_upload(&p).unwrap()).unwrap();
        assert_eq!(back.data, data);
        assert!(!is_finished(&to_upload(&p).unwrap()));
        // Another engine's upload is refused.
        let other = Prepared { header: serde_json::json!({ "format": FORMAT, "engine": "0.0.1", "width": 6, "height": 4 }), width: 6, height: 4, data, made_on: "" };
        assert!(from_upload(&to_upload(&other).unwrap()).is_err());
    }
}

#[cfg(test)]
mod wb_table_tests {
    /// Needs a real raw: set DEVELOP_TEST_RAW to one (skipped otherwise).
    #[test]
    fn the_table_is_one_at_the_photo_as_it_opens() {
        let Ok(path) = std::env::var("DEVELOP_TEST_RAW") else { return };
        let p = super::prepare(std::path::Path::new(&path), None).unwrap();
        let t = &p.header["wb_table"];
        let gains: Vec<[f64; 3]> = serde_json::from_value(t["gains"].clone()).unwrap();
        assert_eq!(gains.len(), 165);
        let k = p.header["as_shot_kelvin"].as_f64().unwrap();
        let mired = |k: f64| 1e6 / k;
        let step = (mired(2000.0) - mired(k)) / ((mired(2000.0) - mired(12000.0)) / 32.0);
        let (i, f) = (step.floor() as usize, step.fract());
        let at = |i: usize, c: usize| gains[i * 5 + 2][c];
        let g: Vec<f64> = (0..3).map(|c| at(i, c) * (1.0 - f) + at(i + 1, c) * f).collect();
        eprintln!("as shot {k} K -> {g:?}; 2000 K {:?}; 12000 K {:?}; tint +150 at shot {:?}", gains[2], gains[32 * 5 + 2], gains[i * 5 + 4]);
        assert!(g.iter().all(|v| (v - 1.0).abs() < 0.03), "{g:?}");
        assert!(gains[2][2] > gains[32 * 5 + 2][2], "a warmer setting adds blue");
    }
}

#[cfg(all(test, feature = "encode"))]
mod decode_tests {
    /// The desktop reads a working copy as libjxl (the server's own library) does: the same
    /// values, so the photo opens on the copy as it shows on the phones.
    #[test]
    fn a_copy_reads_as_libjxl_reads_it() {
        let (w, h) = (96u32, 64u32);
        let wb = [2.0f32, 1.0, 1.5];
        let headroom = 2.0;
        // A smooth picture, as photos are.
        let camera: Vec<f32> = (0..w * h).flat_map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            let l = 0.02 + 0.4 * x * (1.0 - 0.5 * y);
            [l * 1.1, l, l * 0.8]
        }).collect();
        let top = 2f32.powf(super::CURVE_STOPS) - 1.0;
        let data: Vec<u16> = camera.chunks_exact(3).flat_map(|p| [0, 1, 2].map(|c| {
            let x = (p[c] * wb[c] / headroom).clamp(0.0, 1.0);
            ((1.0 + x * top).log2() / super::CURVE_STOPS * 65535.0).round() as u16
        })).collect();
        let header = serde_json::json!({ "format": super::FORMAT, "width": w, "height": h, "white_balance": wb, "headroom": headroom, "curve": { "kind": "log2", "stops": super::CURVE_STOPS } });
        let bytes = super::encode(&super::Prepared { header, width: w, height: h, data, made_on: "" }).unwrap();
        let back = super::decode(&bytes).unwrap();
        assert_eq!((back.width, back.height), (w, h));
        // The same picture through libjxl, undone the same way.
        let (_, jxl) = super::split(&bytes).unwrap();
        let (_, lib): (_, Vec<u16>) = jpegxl_rs::decoder_builder().build().unwrap().decode_with::<u16>(jxl).unwrap();
        let undo = |v: f32, c: usize| ((v * super::CURVE_STOPS).exp2() - 1.0) / top * headroom / wb[c];
        let worst = back.rgb.iter().enumerate().map(|(i, a)| {
            let b = undo(lib[i] as f32 / 65535.0, i % 3);
            ((a - b) / b.max(0.01)).abs()
        }).fold(0.0f32, f32::max);
        assert!(worst < 0.01, "largest difference from libjxl {worst}");
        // And both close to what went in.
        let off = back.rgb.iter().zip(&camera).map(|(a, b)| ((a - b) / b.max(0.01)).abs()).sum::<f32>() / camera.len() as f32;
        assert!(off < 0.03, "average difference from the camera data {off}");
    }
}

#[cfg(all(test, feature = "encode"))]
mod bench {
    /// Measures working copies made on the processor: `DEVELOP_WC_BENCH=<folder of raws>`,
    /// `DEVELOP_WC_N` photos (default 10). Prints the time and size of each copy.
    #[test]
    #[ignore]
    fn working_copy_cost() {
        let Ok(dir) = std::env::var("DEVELOP_WC_BENCH") else { return };
        let n: usize = std::env::var("DEVELOP_WC_N").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
        let mut raws: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| crate::files::is_raw(p)).collect();
        raws.sort();
        let (mut ms, mut bytes, mut raw_bytes) = (0.0, 0u64, 0u64);
        for p in raws.iter().take(n) {
            let t = std::time::Instant::now();
            let copy = super::encode(&super::prepare(p, None).unwrap()).unwrap();
            ms += t.elapsed().as_secs_f64() * 1000.0;
            bytes += copy.len() as u64;
            raw_bytes += std::fs::metadata(p).unwrap().len();
        }
        let k = raws.len().min(n) as f64;
        println!("WCBENCH {k} copies: {:.0} ms each, {:.2} MB each, raw {:.1} MB each", ms / k, bytes as f64 / k / 1e6, raw_bytes as f64 / k / 1e6);
    }
}
