//! Stage 1 (runs once per file, off the UI thread): decode the file, normalise black/white
//! levels, demosaic, and build the RGBA16F mip chain that gets uploaded to the GPU.
//!
//! The result is *camera-space* linear RGB. White balance and the camera -> sRGB matrix are
//! applied later in the shader, which is what lets the Kelvin slider work without re-decoding.

use std::path::Path;

use rayon::prelude::*;

use crate::color::Mat3;

pub struct MipLevel {
    pub width: u32,
    pub height: u32,
    /// RGBA, IEEE half-float bits, row-major.
    pub rgba: Vec<u16>,
}

/// How bright the recorded picture is, read from the sensor data before any edit (for Quick
/// rating's exposure check): the share of the picture where every colour reached the top of
/// what the camera records, and the brightness of its brightest parts (the 99th percentile of
/// the strongest colour, 1.0 = the top).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Levels {
    pub clipped: f32,
    pub high: f32,
}

/// How noisy the stored picture is: its brightness (`0.25 R + 0.5 G + 0.25 B`, as the noise
/// reduction reads it, 0 = black, 1 = the top) varies from pixel to pixel by a standard
/// deviation of `sqrt(signal * l + floor)` at brightness `l`. The first part grows with the light
/// (photon noise), the second is the sensor's own (read noise, strong at high ISO). Measured on
/// each picture rather than looked up per camera, so it fits any camera, ISO and file. Both 0
/// when it could not be measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Noise {
    pub signal: f32,
    pub floor: f32,
}

/// Brightness bins `noise_model` sorts samples into: from 1/2^14 to the top, a third of a stop
/// each.
const NOISE_BINS: usize = 42;
/// Samples a bin needs to count.
const NOISE_BIN_LEAST: usize = 300;
/// The most samples `noise_model` reads (spread evenly over the picture).
const NOISE_SAMPLES: usize = 2_000_000;
/// Bins whose noise is more than this share of their brightness are near black and left out.
const NOISE_CLIPPED: f64 = 0.5;

/// Measure `Noise` on the full-size level of the picture. The noise is read from differences
/// between pixels two apart in flat parts of the picture: in each brightness bin, the median
/// of those differences, which edges and texture hardly move. Then the two parts are fitted to
/// the bins (weighted least squares on the variance).
pub fn noise_model(level: &MipLevel) -> Noise {
    let (w, h) = (level.width as usize, level.height as usize);
    if w < 16 || h < 16 {
        return Noise::default();
    }
    let luma = |x: usize, y: usize| -> f32 {
        let p = &level.rgba[(y * w + x) * 4..];
        let [r, g, b] = [p[0], p[1], p[2]].map(|v| half::f16::from_bits(v).to_f32());
        0.25 * r + 0.5 * g + 0.25 * b
    };
    let stride = ((w * h) as f64 / NOISE_SAMPLES as f64).sqrt().ceil().max(1.0) as usize;
    let rows: Vec<usize> = (2..h - 2).step_by(stride).collect();
    let bin_of = |l: f32| -> Option<usize> {
        if !(l > 0.0) || l >= 0.95 {
            return None;
        }
        let b = ((l.log2() + 14.0) * 3.0).floor();
        (b >= 0.0 && (b as usize) < NOISE_BINS).then_some(b as usize)
    };
    let per_row: Vec<Vec<(u8, f32)>> = rows
        .par_iter()
        .map(|&y| {
            let mut out = Vec::new();
            for x in (2..w - 2).step_by(stride) {
                let (c, right, down) = (luma(x, y), luma(x + 2, y), luma(x, y + 2));
                // The brightness a sample is filed under comes from a wider patch, not the three
                // pixels differenced: in heavy noise their own mean goes up and down with the
                // noise, which files the calm samples low and the wild ones high.
                let mut mean = 0.0;
                for j in [y - 2, y, y + 2] {
                    for i in [x - 2, x, x + 2] {
                        mean += luma(i, j);
                    }
                }
                mean /= 9.0;
                if let Some(b) = bin_of(mean) {
                    out.push((b as u8, (c - right).abs()));
                    out.push((b as u8, (c - down).abs()));
                }
            }
            out
        })
        .collect();
    let mut bins: Vec<Vec<f32>> = vec![Vec::new(); NOISE_BINS];
    for (b, d) in per_row.into_iter().flatten() {
        bins[b as usize].push(d);
    }
    // Each bin: brightness at its middle, and the variance of one pixel (a difference of two
    // has twice the variance; the median of |d| is 0.6745 sigma for normal noise).
    let mut points: Vec<(f64, f64, f64)> = Vec::new();
    let mut clipped: Vec<(f64, f64)> = Vec::new();
    for (b, mut d) in bins.into_iter().enumerate() {
        if d.len() < NOISE_BIN_LEAST {
            continue;
        }
        let mid = d.len() / 2;
        d.select_nth_unstable_by(mid, f32::total_cmp);
        let sigma = d[mid] as f64 / 0.6745 / std::f64::consts::SQRT_2;
        let l = 2f64.powf((b as f64 + 0.5) / 3.0 - 14.0);
        // Near black, where the noise is as big as the brightness itself, values are cut off at
        // zero and the spread reads too small: such bins would drag the fit far too low. Cut off
        // only ever shrinks the spread, so the biggest of them is still a floor the noise is at
        // least as big as.
        if sigma > NOISE_CLIPPED * l {
            clipped.push((l, sigma * sigma));
            continue;
        }
        points.push((l, sigma * sigma, (d.len() as f64).sqrt()));
    }
    let mut noise = fit_noise(&points);
    // Only the bins darker than every measured one count: a bin in between can be an edge
    // (mixed brightness), not noise.
    let darkest = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    for (l, v) in clipped {
        if l < darkest {
            noise.floor = noise.floor.max((v - noise.signal as f64 * l) as f32);
        }
    }
    noise
}

/// Fit `variance = signal * l + floor` to (brightness, variance, weight) points, both parts at
/// least 0. Each point is weighted by `weight / variance`, so the dark bins (where the floor
/// shows) count as much as the bright ones.
fn fit_noise(points: &[(f64, f64, f64)]) -> Noise {
    if points.len() < 3 {
        return Noise::default();
    }
    let solve = |use_floor: bool, use_signal: bool| -> (f64, f64) {
        let (mut sxx, mut sx, mut s1, mut sxy, mut sy) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for &(l, v, n) in points {
            let wgt = n / (v * v).max(1e-30);
            sxx += wgt * l * l;
            sx += wgt * l;
            s1 += wgt;
            sxy += wgt * l * v;
            sy += wgt * v;
        }
        match (use_signal, use_floor) {
            (true, true) => {
                let det = sxx * s1 - sx * sx;
                if det.abs() < 1e-300 {
                    return (0.0, 0.0);
                }
                ((sxy * s1 - sx * sy) / det, (sxx * sy - sx * sxy) / det)
            }
            (true, false) => (sxy / sxx.max(1e-300), 0.0),
            _ => (0.0, sy / s1.max(1e-300)),
        }
    };
    let (mut a, mut b) = solve(true, true);
    if a < 0.0 {
        (a, b) = solve(false, true);
    } else if b < 0.0 {
        (a, b) = solve(true, false);
    }
    Noise { signal: a.max(0.0) as f32, floor: b.max(0.0) as f32 }
}

/// `Levels` from a small level of the picture (a few hundred pixels across is plenty).
pub fn levels(mips: &[MipLevel]) -> Levels {
    let Some(level) = mips.iter().rev().find(|m| m.width >= 400).or(mips.first()) else { return Levels::default() };
    let px = level.rgba.chunks_exact(4);
    let n = px.len().max(1);
    let mut strongest: Vec<f32> = Vec::with_capacity(n);
    let mut clipped = 0usize;
    for p in px {
        let [r, g, b] = [p[0], p[1], p[2]].map(|v| half::f16::from_bits(v).to_f32());
        // A colour at 97% of the top counts as clipped (the top is not always exactly 1.0).
        if r >= 0.97 && g >= 0.97 && b >= 0.97 {
            clipped += 1;
        }
        strongest.push(r.max(g).max(b));
    }
    strongest.sort_by(f32::total_cmp);
    let high = strongest.get(strongest.len() * 99 / 100).copied().unwrap_or(0.0);
    Levels { clipped: clipped as f32 / n as f32, high }
}

pub struct DecodedImage {
    /// Level 0 first. If the sensor image is larger than the GPU's texture limit the chain
    /// simply starts at the first level that fits.
    pub mips: Vec<MipLevel>,
    /// Size of the demosaiced sensor image before any GPU-limit reduction.
    pub full_width: u32,
    pub full_height: u32,
    pub xyz_to_cam: Mat3,
    pub as_shot_wb: [f32; 3],
    /// Clockwise quarter turns needed to display the picture upright.
    pub quarter_turns: u8,
    pub camera: String,
    /// Shot details (exposure, lens, date...) to write into exported files.
    pub photo: crate::meta::PhotoMeta,
    /// Whether AI denoise was applied, and a line about it (or about why it could not be).
    pub denoised: bool,
    pub denoise_note: Option<String>,
    /// What the texture holds: 0 = demosaiced Bayer raw, 1 = linear raw that was already RGB
    /// (linear DNG: iPhone ProRAW, Samsung Expert RAW...), 2 = a finished picture (JPEG, PNG,
    /// TIFF) turned back into linear light.
    pub input_mode: u8,
    /// DNG BaselineExposure in stops, when the file gives one.
    pub baseline_exposure: Option<f32>,
    /// Exposure (stops) to add for how the camera recorded this raw: Fujifilm underexposes
    /// DR200 / DR400 shots by a further stop or two, which this brings back.
    pub exposure_compensation: f32,
    /// Bits per sample in the file.
    pub bits: u8,
    /// Camera and lens, and the camera's own lens corrections (if the file has them), for lens correction.
    pub exif: crate::lens::Exif,
    pub embedded: Option<crate::lens::Embedded>,
    /// The picture's own noise, measured on its stored brightness (see `noise_model`).
    pub noise: Noise,
}

/// What the decoder produced.
#[cfg_attr(not(feature = "raws"), allow(dead_code))]
enum Pixels {
    Bayer(Bayer),
    /// Interleaved RGB of the visible area, black = 0, saturation = 1.
    Rgb { data: Vec<f32>, width: usize, height: usize },
}

/// Normalised Bayer mosaic: 0.0 = black level, 1.0 = sensor saturation.
struct Bayer {
    width: usize,
    height: usize,
    data: Vec<f32>,
    /// Colour (0 = R, 1 = G, 2 = B) at [row & 1][col & 1].
    cfa: [[u8; 2]; 2],
    /// Fujifilm X-Trans: colour at [row % 6][col % 6] instead of `cfa`.
    xtrans: Option<[[u8; 6]; 6]>,
    /// Visible area: x, y, width, height.
    crop: (usize, usize, usize, usize),
}

struct Meta {
    bits: u8,
    /// Camera and lens, for lens-profile matching.
    exif: crate::lens::Exif,
    xyz_to_cam: Mat3,
    as_shot_wb: [f32; 3],
    quarter_turns: u8,
    camera: String,
    photo: crate::meta::PhotoMeta,
}

/// A photo's shot details (camera, lens, exposure, date, artist, copyright, GPS), read from its
/// metadata without decoding the picture: for the EXIF section of Faces & Metadata.
pub fn photo_meta(path: &Path) -> crate::meta::PhotoMeta {
    #[cfg(feature = "raws")]
    let known = crate::files::is_raw(path)
        .then(|| {
            let source = rawler::rawsource::RawSource::new(path).ok()?;
            let decoder = rawler::get_decoder(&source).ok()?;
            decoder.raw_metadata(&source, &rawler::decoders::RawDecodeParams::default()).ok()
        })
        .flatten()
        .map(|md| decoder_meta(&md));
    #[cfg(not(feature = "raws"))]
    let known = None;
    photo_meta_with(path, known.unwrap_or_default())
}

/// Camera and lens of the photo at `path`, and the camera's own lens corrections, without decoding
/// the picture. None when the file doesn't say, or can't be read.
pub fn lens_details(path: &Path) -> Option<(crate::lens::Exif, Option<crate::lens::Embedded>)> {
    if let Some(info) = crate::files::tiff_info(path) {
        return Some((info.exif(), info.embedded_corrections()));
    }
    // Not a TIFF inside (Canon's CR3): the decoder knows where to look.
    let photo = photo_meta(path);
    let exif = lens_exif(photo.make.clone(), photo.model.clone(), &photo);
    (!exif.make.is_empty() || !exif.lens_model.is_empty()).then_some((exif, None))
}

fn lens_exif(make: String, model: String, photo: &crate::meta::PhotoMeta) -> crate::lens::Exif {
    let ratio = |r: Option<(u32, u32)>| r.map_or(0.0, |(n, d)| if d > 0 { n as f32 / d as f32 } else { 0.0 });
    crate::lens::Exif {
        make,
        model,
        lens_make: photo.lens_make.clone().unwrap_or_default(),
        lens_model: photo.lens_model.clone().unwrap_or_default(),
        focal: ratio(photo.focal_length),
        fnumber: ratio(photo.fnumber),
    }
}

/// Shot details as the decoder reads them.
#[cfg(feature = "raws")]
fn decoder_meta(md: &rawler::decoders::RawMetadata) -> crate::meta::PhotoMeta {
    let e = &md.exif;
    let r = |v: &rawler::formats::tiff::Rational| (v.n, v.d);
    crate::meta::PhotoMeta {
        make: md.make.clone(),
        model: md.model.clone(),
        lens_model: e.lens_model.clone(),
        lens_make: e.lens_make.clone(),
        exposure_time: e.exposure_time.as_ref().map(r),
        fnumber: e.fnumber.as_ref().map(r),
        iso: e.iso_speed.or(e.recommended_exposure_index).or(e.iso_speed_ratings.map(u32::from)),
        focal_length: e.focal_length.as_ref().map(r),
        exposure_bias: e.exposure_bias.as_ref().map(|v| (v.n, v.d)),
        date_time_original: e.date_time_original.clone().or_else(|| e.create_date.clone()),
        artist: e.artist.clone(),
        copyright: e.copyright.clone(),
        gps: e.gps.as_ref().and_then(|g| {
            let dms = |v: &[rawler::formats::tiff::Rational; 3]| [r(&v[0]), r(&v[1]), r(&v[2])];
            Some(crate::meta::Gps {
                latitude_ref: g.gps_latitude_ref.clone()?,
                latitude: dms(g.gps_latitude.as_ref()?),
                longitude_ref: g.gps_longitude_ref.clone()?,
                longitude: dms(g.gps_longitude.as_ref()?),
                altitude: g.gps_altitude.as_ref().map(|a| (g.gps_altitude_ref.unwrap_or(0), r(a))),
            })
        }),
    }
}

/// Shot details from the decoder, with what it leaves out (the lens for some cameras; everything
/// for JPEGs) taken from the file's own EXIF block.
fn photo_meta_with(path: &Path, mut photo: crate::meta::PhotoMeta) -> crate::meta::PhotoMeta {
    let missing = photo.lens_model.is_none() || photo.lens_make.is_none() || photo.make.is_empty() || photo.date_time_original.is_none() || photo.focal_length.is_none() || photo.fnumber.is_none();
    if missing {
        if let Some(info) = crate::files::tiff_info(path) {
            photo.lens_model = photo.lens_model.or(info.lens_model);
            photo.lens_make = photo.lens_make.or(info.lens_make);
            if photo.make.is_empty() {
                photo.make = info.make.unwrap_or_default();
            }
            if photo.model.is_empty() {
                photo.model = info.model.unwrap_or_default();
            }
            photo.date_time_original = photo.date_time_original.or(info.date);
            let thousandths = |v: f32| ((v * 1000.0).round() as u32, 1000);
            photo.focal_length = photo.focal_length.or(info.focal.filter(|v| *v > 0.0).map(thousandths));
            photo.fnumber = photo.fnumber.or(info.fnumber.filter(|v| *v > 0.0).map(thousandths));
        }
    }
    photo
}

/// The polynomials a DNG asks to be applied to each of the three colours (MapPolynomial in its
/// OpcodeList2, always big-endian), lowest power first. Only those for all of the area shown.
#[cfg(feature = "raws")]
fn polynomials(list: &[u8], (x, y, w, h): (usize, usize, usize, usize)) -> [Vec<Vec<f32>>; 3] {
    let mut out: [Vec<Vec<f32>>; 3] = Default::default();
    let number = |b: &[u8], at: usize| b.get(at..at + 4).map(|v| u32::from_be_bytes(v.try_into().unwrap()) as usize);
    let mut at = 4;
    for _ in 0..number(list, 0).unwrap_or(0) {
        let (Some(code), Some(size)) = (number(list, at), number(list, at + 12)) else { break };
        let Some(p) = list.get(at + 16..).and_then(|l| l.get(..size)) else { break };
        at += 16 + size;
        if code != 8 {
            continue;
        }
        let f = |i: usize| number(p, i * 4).unwrap_or(0);
        let whole = f(0) <= y && f(1) <= x && f(2) >= y + h && f(3) >= x + w && f(6) == 1 && f(7) == 1;
        let powers = f(8).saturating_add(1);
        if !whole || powers > 9 || p.len() < 36 + powers * 8 {
            continue;
        }
        let curve: Vec<f32> = p[36..36 + powers * 8].chunks_exact(8).map(|c| f64::from_be_bytes(c.try_into().unwrap()) as f32).collect();
        for colour in out.iter_mut().skip(f(4)).take(f(5)) {
            colour.push(curve.clone());
        }
    }
    out
}

/// No decoder in this build (the `raws` feature is off): phones open the server's working copies.
#[cfg(not(feature = "raws"))]
fn decode(_path: &Path) -> Result<(Pixels, Meta), String> {
    Err("Camera raws can't be opened in this build.".into())
}

/// The only function that decodes with the decoder crate.
#[cfg(feature = "raws")]
fn decode(path: &Path) -> Result<(Pixels, Meta), String> {
    use rawler::imgop::xyz::Illuminant;
    use rawler::{Orientation, RawImageData};

    let failed = |e: rawler::RawlerError| format!("Could not decode file: {e}");
    let source = rawler::rawsource::RawSource::new(path).map_err(|e| format!("Could not read file: {e}"))?;
    let decoder = rawler::get_decoder(&source).map_err(failed)?;
    let params = rawler::decoders::RawDecodeParams::default();
    // A panorama too wide for the decoder is read in parts (see wide.rs), here the first.
    let wide = crate::wide::plan(source.buf());
    if let (Some(w), Some(free)) = (&wide, wide.as_ref().and_then(|_| crate::wide::free_memory())) {
        if w.memory() > free {
            return Err(format!("this picture ({} x {}) needs about {:.1} GB of free memory, and there is {:.1} GB", w.width, w.height, w.memory() as f64 / 1e9, free as f64 / 1e9));
        }
    }
    let read_part = |w: &crate::wide::Wide, i: usize| -> Result<rawler::RawImage, String> {
        let part = rawler::rawsource::RawSource::new_from_shared_vec(std::sync::Arc::new(w.part(source.buf(), i)));
        let raw = rawler::get_decoder(&part).map_err(failed)?.raw_image(&part, &params, false).map_err(failed)?;
        if raw.cpp != 3 || (raw.width, raw.height) != (w.parts[i].1, w.height) {
            return Err("Could not decode file: a part of the picture has another size.".into());
        }
        Ok(raw)
    };
    let raw = match &wide {
        Some(w) => read_part(w, 0)?,
        None => decoder.raw_image(&source, &params, false).map_err(failed)?,
    };
    // Shot details for export. Missing metadata is not a reason to refuse the picture.
    let photo = photo_meta_with(path, decoder.raw_metadata(&source, &params).ok().map(|md| decoder_meta(&md)).unwrap_or_default());
    let (width, height) = wide.as_ref().map_or((raw.width, raw.height), |w| (w.width, w.height));
    if width < 8 || height < 8 {
        return Err("Raw image is too small.".into());
    }
    let crop = match raw.crop_area.or(raw.active_area) {
        _ if wide.is_some() => wide.as_ref().map_or((0, 0, width, height), |w| w.crop),
        Some(r) if r.d.w >= 8 && r.d.h >= 8 && r.p.x + r.d.w <= width && r.p.y + r.d.h <= height => {
            (r.p.x, r.p.y, r.d.w, r.d.h)
        }
        _ => (0, 0, width, height),
    };
    let quarter_turns = match raw.orientation {
        Orientation::Rotate90 => 1,
        Orientation::Rotate180 => 2,
        Orientation::Rotate270 => 3,
        _ => 0,
    };
    let matrix = raw
        .color_matrix
        .get(&Illuminant::D65)
        .or_else(|| raw.color_matrix.values().next())
        .filter(|m| m.len() >= 9)
        .ok_or("The decoder has no colour matrix for this camera.")?;
    let exif = lens_exif(raw.clean_make.clone(), raw.clean_model.clone(), &photo);
    let meta = Meta {
        exif,
        // The sensor's real depth, from its white level (the container is often 16-bit).
        bits: raw.whitelevel.as_vec().first().map_or(raw.bps as u8, |&w| if w > 1.5 { (w + 1.0).log2().ceil() as u8 } else { raw.bps as u8 }),
        xyz_to_cam: [[matrix[0], matrix[1], matrix[2]], [matrix[3], matrix[4], matrix[5]], [matrix[6], matrix[7], matrix[8]]],
        as_shot_wb: [raw.wb_coeffs[0], raw.wb_coeffs[1], raw.wb_coeffs[2]],
        quarter_turns,
        camera: format!("{} {}", raw.clean_make, raw.clean_model),
        photo,
    };

    // Linear raw (three colours per pixel already): no demosaic, just levels and crop.
    if raw.cpp == 3 {
        let (black, white) = (raw.blacklevel.as_vec(), raw.whitelevel.as_vec());
        let level = |v: &[f32], c: usize, fallback: f32| if v.is_empty() { fallback } else { v[c % v.len()] };
        let offset: [f32; 3] = std::array::from_fn(|c| level(&black, c, 0.0));
        let scale: [f32; 3] = std::array::from_fn(|c| 1.0 / (level(&white, c, 1.0) - offset[c]).max(1.0e-6));
        let (cx, cy, cw, ch) = crop;
        let mut data = vec![0f32; cw * ch * 3];
        // Lossy DNGs (smart previews, some phone raws) store 8-bit values that go
        // through the file's LinearizationTable; the decoder leaves that to us.
        let table = crate::files::tiff_info(path)
            .and_then(|info| info.linearization)
            .filter(|table| level(&white, 0, 1.0) < table.len() as f32 && table.iter().any(|&v| v as usize >= table.len()));
        // Some files store the colours along a curve, with the polynomials that undo it.
        let curves = decoder
            .ifd(rawler::decoders::WellKnownIFD::VirtualDngRawTags)
            .ok()
            .flatten()
            .and_then(|tags| match &tags.get_entry(rawler::tags::DngTag::OpcodeList2)?.value {
                rawler::formats::tiff::Value::Undefined(b) | rawler::formats::tiff::Value::Byte(b) => Some(polynomials(b, (cx, cy, cw, ch))),
                _ => None,
            })
            .unwrap_or_default();
        // The columns `left..left + across` of the picture, from `raw`, into their place.
        let mut take = |raw: &rawler::RawImage, left: usize, across: usize| {
            let (from, to) = (left.max(cx), (left + across).min(cx + cw));
            if from >= to {
                return;
            }
            let fill = |get: &(dyn Fn(usize, usize) -> f32 + Sync), data: &mut [f32]| {
                data.par_chunks_mut(cw * 3).enumerate().for_each(|(y, row)| {
                    let start = ((y + cy) * across + from - left) * 3;
                    for (i, v) in row[(from - cx) * 3..(to - cx) * 3].iter_mut().enumerate() {
                        *v = curves[i % 3].iter().fold(get(start + i, i % 3), |x, curve| {
                            let x = x.min(1.0);
                            curve.iter().rev().fold(0.0, |sum, c| sum * x + c).clamp(0.0, 1.0)
                        });
                    }
                });
            };
            let norm = |v: f32, c: usize| ((v - offset[c]) * scale[c]).max(0.0);
            match (&raw.data, &table) {
                (RawImageData::Integer(src), Some(table)) => {
                    let top = table.iter().copied().max().unwrap_or(1).max(1) as f32;
                    let last = table.len() - 1;
                    fill(&|i, _| table[(src[i] as usize).min(last)] as f32 / top, &mut data);
                }
                (RawImageData::Integer(src), None) => fill(&|i, c| norm(src[i] as f32, c), &mut data),
                (RawImageData::Float(src), _) => fill(&|i, c| norm(src[i], c), &mut data),
            }
        };
        match &wide {
            None => take(&raw, 0, width),
            Some(w) => {
                take(&raw, w.parts[0].0, w.parts[0].1);
                drop(raw);
                for (i, part) in w.parts.iter().enumerate().skip(1) {
                    take(&read_part(w, i)?, part.0, part.1);
                }
            }
        }
        return Ok((Pixels::Rgb { data, width: cw, height: ch }, meta));
    }
    if raw.cpp != 1 {
        return Err("This file is not a Bayer raw (unsupported sensor layout).".into());
    }

    let rawler::rawimage::RawPhotometricInterpretation::Cfa(cfa_config) = &raw.photometric else {
        return Err("This file is not a Bayer raw (unsupported sensor layout).".into());
    };
    let mut cfa = [[1u8; 2]; 2];
    for (r, row) in cfa.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = cfa_config.cfa.color_at(r, c) as u8;
        }
    }
    let xtrans = match (cfa_config.cfa.width, cfa_config.cfa.height) {
        (2, 2) => None,
        (6, 6) => {
            // rawler's DNG reader turns the DNG pattern (stored relative to the active area,
            // as the DNG specification says) the wrong way: it shifts it forward by the active
            // area's offset instead of back, which leaves a 6x6 X-Trans pattern off by twice
            // that offset (a 2x2 Bayer pattern is not affected). Undo that for DNG files.
            let (dy, dx) = match (crate::files::extension_of(path) == "dng", raw.active_area) {
                (true, Some(area)) => ((6 - (2 * area.p.y) % 6) % 6, (6 - (2 * area.p.x) % 6) % 6),
                _ => (0, 0),
            };
            let mut pattern = [[1u8; 6]; 6];
            for (r, row) in pattern.iter_mut().enumerate() {
                for (c, v) in row.iter_mut().enumerate() {
                    *v = cfa_config.cfa.color_at(r + dy, c + dx) as u8;
                }
            }
            Some(pattern)
        }
        _ => return Err("Unsupported colour filter array.".into()),
    };
    if cfa.iter().flatten().any(|c| *c > 2) || xtrans.is_some_and(|p| p.iter().flatten().any(|c| *c > 2)) {
        return Err("Unsupported colour filter array.".into());
    }

    let black = raw.blacklevel.as_bayer_array();
    let white = raw.whitelevel.as_bayer_array();
    let mut offset = [0f32; 4];
    let mut scale = [1f32; 4];
    for i in 0..4 {
        offset[i] = black[i];
        scale[i] = 1.0 / (white[i] - black[i]).max(1.0);
    }
    // X-Trans files give one black level per pattern site, all the same in practice: use the first.
    let uniform = xtrans.is_some();
    let norm = |y: usize, x: usize, v: f32| {
        let i = if uniform { 0 } else { (y & 1) * 2 + (x & 1) };
        ((v - offset[i]) * scale[i]).clamp(0.0, 1.0)
    };

    let mut data = vec![0f32; width * height];
    match &raw.data {
        RawImageData::Integer(src) => {
            data.par_chunks_mut(width).zip(src.par_chunks(width)).enumerate().for_each(|(y, (dst, src))| {
                for x in 0..width {
                    dst[x] = norm(y, x, src[x] as f32);
                }
            });
        }
        RawImageData::Float(src) => {
            data.par_chunks_mut(width).zip(src.par_chunks(width)).enumerate().for_each(|(y, (dst, src))| {
                for x in 0..width {
                    dst[x] = norm(y, x, src[x]);
                }
            });
        }
    }

    Ok((Pixels::Bayer(Bayer { width, height, data, cfa, xtrans, crop }), meta))
}

/// Malvar-He-Cutler high-quality linear demosaic (5x5), parallel over rows.
/// Returns interleaved RGB f32 for the crop area.
fn demosaic(b: &Bayer) -> Vec<f32> {
    let (w, h) = (b.width as isize, b.height as isize);
    let (cx, cy, cw, ch) = b.crop;
    let src = &b.data;
    // Mirror without repeating the edge sample, which keeps the CFA phase intact.
    let reflect = |i: isize, n: isize| -> usize {
        (if i < 0 {
            -i
        } else if i >= n {
            2 * (n - 1) - i
        } else {
            i
        }) as usize
    };

    let mut out = vec![0f32; cw * ch * 3];
    out.par_chunks_mut(cw * 3).enumerate().for_each(|(oy, row)| {
        let y = (oy + cy) as isize;
        let rows: [&[f32]; 5] = std::array::from_fn(|k| {
            let yy = reflect(y + k as isize - 2, h);
            &src[yy * b.width..(yy + 1) * b.width]
        });
        let cfa_row = b.cfa[(y & 1) as usize];

        for ox in 0..cw {
            let x = (ox + cx) as isize;
            let xs: [usize; 5] = std::array::from_fn(|k| reflect(x + k as isize - 2, w));
            let p = |dy: usize, dx: usize| rows[dy][xs[dx]];

            let c = p(2, 2);
            let (n, s, we, e) = (p(1, 2), p(3, 2), p(2, 1), p(2, 3));
            let (n2, s2, w2, e2) = (p(0, 2), p(4, 2), p(2, 0), p(2, 4));
            let diag = p(1, 1) + p(1, 3) + p(3, 1) + p(3, 3);

            let here = cfa_row[(x & 1) as usize];
            let (r, g, bl) = if here == 1 {
                // Green site: one chroma has neighbours left/right, the other above/below.
                let horiz = (5.0 * c + 4.0 * (we + e) - diag - (w2 + e2) + 0.5 * (n2 + s2)) * 0.125;
                let vert = (5.0 * c + 4.0 * (n + s) - diag - (n2 + s2) + 0.5 * (w2 + e2)) * 0.125;
                if cfa_row[((x & 1) ^ 1) as usize] == 0 {
                    (horiz, c, vert)
                } else {
                    (vert, c, horiz)
                }
            } else {
                let g = (4.0 * c + 2.0 * (n + s + we + e) - (n2 + s2 + w2 + e2)) * 0.125;
                let opposite = (6.0 * c + 2.0 * diag - 1.5 * (n2 + s2 + w2 + e2)) * 0.125;
                if here == 0 {
                    (c, g, opposite)
                } else {
                    (opposite, g, c)
                }
            };

            let o = ox * 3;
            row[o] = r.max(0.0);
            row[o + 1] = g.max(0.0);
            row[o + 2] = bl.max(0.0);
        }
    });
    out
}

/// Demosaic for Fujifilm X-Trans (6x6 pattern). Green first, from the green sites around
/// each pixel (the 3x3 neighbourhood always has some, orthogonal ones weighted double); then
/// red and blue as colour differences against that green, averaged over the sites of that
/// colour in the 5x5 neighbourhood with inverse-distance weights. Returns interleaved RGB
/// for the crop area.
fn demosaic_xtrans(b: &Bayer) -> Vec<f32> {
    let pattern = b.xtrans.expect("X-Trans pattern");
    let (w, h) = (b.width, b.height);
    let (cx, cy, cw, ch) = b.crop;
    let colour = |y: usize, x: usize| pattern[y % 6][x % 6];
    let src = &b.data;

    // Pass 1: a full green plane.
    let mut green = vec![0f32; w * h];
    green.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            if colour(y, x) == 1 {
                row[x] = src[y * w + x];
                continue;
            }
            let (mut sum, mut weight) = (0.0f32, 0.0f32);
            for radius in 1..=2isize {
                for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        let (yy, xx) = (y as isize + dy, x as isize + dx);
                        if (dy == 0 && dx == 0) || yy < 0 || xx < 0 || yy >= h as isize || xx >= w as isize {
                            continue;
                        }
                        let (yy, xx) = (yy as usize, xx as usize);
                        if colour(yy, xx) == 1 {
                            let wgt = if dy == 0 || dx == 0 { 2.0 } else { 1.0 } / (dy * dy + dx * dx) as f32;
                            sum += wgt * src[yy * w + xx];
                            weight += wgt;
                        }
                    }
                }
                if weight > 0.0 {
                    break;
                }
            }
            row[x] = if weight > 0.0 { sum / weight } else { src[y * w + x] };
        }
    });

    // Pass 2: red and blue as differences from green.
    let mut out = vec![0f32; cw * ch * 3];
    out.par_chunks_mut(cw * 3).enumerate().for_each(|(oy, row)| {
        let y = oy + cy;
        for ox in 0..cw {
            let x = ox + cx;
            let g = green[y * w + x];
            let here = colour(y, x);
            let mut rgb = [0f32; 3];
            rgb[1] = g;
            for c in [0u8, 2u8] {
                if here == c {
                    rgb[c as usize] = src[y * w + x];
                    continue;
                }
                let (mut sum, mut weight) = (0.0f32, 0.0f32);
                for dy in -2isize..=2 {
                    for dx in -2isize..=2 {
                        let (yy, xx) = (y as isize + dy, x as isize + dx);
                        if yy < 0 || xx < 0 || yy >= h as isize || xx >= w as isize {
                            continue;
                        }
                        let (yy, xx) = (yy as usize, xx as usize);
                        if colour(yy, xx) == c {
                            let wgt = 1.0 / (1 + dy * dy + dx * dx) as f32;
                            sum += wgt * (src[yy * w + xx] - green[yy * w + xx]);
                            weight += wgt;
                        }
                    }
                }
                rgb[c as usize] = g + if weight > 0.0 { sum / weight } else { 0.0 };
            }
            let o = ox * 3;
            row[o] = rgb[0].max(0.0);
            row[o + 1] = rgb[1].max(0.0);
            row[o + 2] = rgb[2].max(0.0);
        }
    });
    out
}

/// 2x2 box downsample of interleaved RGB.
fn downsample(src: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0f32; nw * nh * 3];
    out.par_chunks_mut(nw * 3).enumerate().for_each(|(y, row)| {
        let y0 = (y * 2).min(h - 1);
        let y1 = (y * 2 + 1).min(h - 1);
        for x in 0..nw {
            let x0 = (x * 2).min(w - 1);
            let x1 = (x * 2 + 1).min(w - 1);
            for ch in 0..3 {
                let s = src[(y0 * w + x0) * 3 + ch]
                    + src[(y0 * w + x1) * 3 + ch]
                    + src[(y1 * w + x0) * 3 + ch]
                    + src[(y1 * w + x1) * 3 + ch];
                row[x * 3 + ch] = s * 0.25;
            }
        }
    });
    (out, nw, nh)
}

fn to_rgba16f(src: &[f32], w: usize, h: usize) -> MipLevel {
    let one = half::f16::from_f32(1.0).to_bits();
    let mut rgba = vec![0u16; w * h * 4];
    rgba.par_chunks_mut(w * 4).zip(src.par_chunks(w * 3)).for_each(|(dst, src)| {
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(3)) {
            d[0] = half::f16::from_f32(s[0]).to_bits();
            d[1] = half::f16::from_f32(s[1]).to_bits();
            d[2] = half::f16::from_f32(s[2]).to_bits();
            d[3] = one;
        }
    });
    MipLevel { width: w as u32, height: h as u32, rgba }
}

/// AI denoise in place of the plain demosaic: run the model on the mosaic, then keep the
/// plain demosaic where the sensor is close to saturation (no noise there, and the
/// highlight recovery in the shader relies on the exact clipped values).
fn denoised_rgb(b: &Bayer, plain: &[f32]) -> Result<(Vec<f32>, String), String> {
    // The model wants RGGB: start from the first red site.
    let (oy, ox) = (0..2)
        .flat_map(|y| (0..2).map(move |x| (y, x)))
        .find(|&(y, x)| b.cfa[y][x] == 0 && b.cfa[y][x ^ 1] == 1 && b.cfa[y ^ 1][x] == 1 && b.cfa[y ^ 1][x ^ 1] == 2)
        .ok_or("AI denoise needs a standard Bayer sensor.")?;
    let (pw, ph) = ((b.width - ox) / 2, (b.height - oy) / 2);
    let plane = |dy: usize, dx: usize| -> Vec<f32> {
        let mut out = vec![0f32; pw * ph];
        out.par_chunks_mut(pw).enumerate().for_each(|(y, row)| {
            let src = &b.data[(oy + 2 * y + dy) * b.width..];
            for (x, v) in row.iter_mut().enumerate() {
                *v = src[ox + 2 * x + dx];
            }
        });
        out
    };
    let planes = [plane(0, 0), plane(0, 1), plane(1, 0), plane(1, 1)];
    let result = crate::denoise::run(&planes, pw, ph)?;

    let (cx, cy, cw, _) = b.crop;
    let (mw, mh) = (pw * 2, ph * 2);
    let mut out = plain.to_vec();
    out.par_chunks_mut(cw * 3).enumerate().for_each(|(row, line)| {
        let y = row + cy;
        if y < oy || y - oy >= mh {
            return;
        }
        let my = y - oy;
        for (col, px) in line.chunks_exact_mut(3).enumerate() {
            let x = col + cx;
            if x < ox || x - ox >= mw {
                continue;
            }
            let mx = x - ox;
            let p = (my / 2) * pw + mx / 2;
            let brightest = planes[0][p].max(planes[1][p]).max(planes[2][p]).max(planes[3][p]);
            let t = ((brightest - 0.80) / 0.15).clamp(0.0, 1.0);
            let keep_plain = t * t * (3.0 - 2.0 * t);
            let m = &result.rgb[(my * mw + mx) * 3..][..3];
            for c in 0..3 {
                px[c] = m[c] + (px[c] - m[c]) * keep_plain;
            }
        }
    });
    Ok((out, result.note))
}

/// AI denoise for a raw file that is already RGB (linear DNG): camera colour is turned into
/// white-balanced linear Rec.2020, which the RawNIND linear model expects, and back again.
fn denoised_linear(data: &[f32], width: usize, height: usize, meta: &Meta) -> Result<(Vec<f32>, String), String> {
    use crate::color::{invert, mul, Mat3};
    const REC2020_FROM_XYZ: Mat3 = [[1.716_651, -0.355_671, -0.253_366], [-0.666_684, 1.616_481, 0.015_769], [0.017_640, -0.042_771, 0.942_103]];
    let cam_from_xyz = meta.xyz_to_cam;
    let xyz_from_cam = invert(&cam_from_xyz).ok_or("The camera colour matrix cannot be inverted.")?;
    // Camera -> Rec.2020, scaled so that the camera's white (1 / white-balance gains) comes
    // out neutral: each row then sums to one once the gains are applied.
    let mut m = mul(&REC2020_FROM_XYZ, &xyz_from_cam);
    let gains = meta.as_shot_wb;
    let g = if gains[1] > 0.0 { gains[1] } else { 1.0 };
    for row in m.iter_mut() {
        for (c, v) in row.iter_mut().enumerate() {
            *v *= if gains[c] > 0.0 { gains[c] / g } else { 1.0 };
        }
        let sum: f32 = row.iter().sum();
        if sum.abs() > 1.0e-6 {
            for v in row.iter_mut() {
                *v /= sum;
            }
        }
    }
    let back = invert(&m).ok_or("The colour conversion cannot be inverted.")?;
    let apply = |m: &Mat3, src: &[f32], dst: &mut [f32]| {
        dst.par_chunks_mut(3).zip(src.par_chunks(3)).for_each(|(d, s)| {
            for r in 0..3 {
                d[r] = m[r][0] * s[0] + m[r][1] * s[1] + m[r][2] * s[2];
            }
        });
    };
    let mut rec2020 = vec![0f32; data.len()];
    apply(&m, data, &mut rec2020);
    // Phones store very dark data and brighten it with a large baseline exposure (+3 EV on
    // the Galaxy S24 Ultra). The model, trained on normally exposed pictures, casts the
    // shadows of data that dark red, so it is brightened first (to an average of 0.25, at
    // most 32x) and darkened again afterwards.
    let mean = rec2020.par_iter().map(|&v| v.max(0.0) as f64).sum::<f64>() / rec2020.len().max(1) as f64;
    let k = if mean > 1e-6 { (0.25 / mean as f32).clamp(1.0, 32.0) } else { 1.0 };
    let lifted: Vec<f32> = rec2020.par_iter().map(|v| v * k).collect();
    let mut result = crate::denoise::run_linear(&lifted, width, height)?;
    drop(lifted);
    result.rgb.par_iter_mut().for_each(|v| *v /= k);
    // The linear model also draws coloured (mostly red) fringes around bright edges. Its
    // brightness detail is clean, so that is kept, and the colour comes from the original,
    // smoothed to take out colour noise, as colour noise reduction does.
    // Colour is carried as each channel's share of the brightness, averaged over a few
    // pixels weighted by brightness, so it never goes negative next to bright detail.
    let luma = |p: &[f32]| 0.2627 * p[0] + 0.6780 * p[1] + 0.0593 * p[2];
    let mut colour = rec2020;
    box_blur_rgb(&mut colour, width, height, 2);
    box_blur_rgb(&mut colour, width, height, 2);
    result.rgb.par_chunks_mut(3).zip(colour.par_chunks(3)).for_each(|(p, c)| {
        let y = luma(p).max(0.0);
        let around = luma(c);
        if around > 1e-9 {
            for i in 0..3 {
                p[i] = y * c[i] / around;
            }
        } else {
            p.fill(y);
        }
    });
    drop(colour);
    let mut out = vec![0f32; data.len()];
    apply(&back, &result.rgb, &mut out);
    out.par_iter_mut().for_each(|v| *v = v.max(0.0));
    Ok((out, result.note))
}

/// Box blur of interleaved RGB, `radius` pixels each way, horizontally then vertically.
fn box_blur_rgb(data: &mut [f32], width: usize, height: usize, radius: usize) {
    if width == 0 || height == 0 {
        return;
    }
    let pass = |src: &[f32], dst: &mut [f32], len: usize, lines: usize, at: &(dyn Fn(usize, usize) -> usize + Sync)| {
        let dst_ptr = dst.as_mut_ptr() as usize;
        (0..lines).into_par_iter().for_each(|line| {
            let mut acc = [0f32; 3];
            let r = radius as isize;
            let clampi = |i: isize| i.clamp(0, len as isize - 1) as usize;
            for i in -r..=r {
                let o = at(line, clampi(i)) * 3;
                for c in 0..3 {
                    acc[c] += src[o + c];
                }
            }
            let n = (2 * radius + 1) as f32;
            for i in 0..len as isize {
                let o = at(line, i as usize) * 3;
                // SAFETY: each line writes only its own pixels.
                unsafe {
                    let d = (dst_ptr as *mut f32).add(o);
                    for c in 0..3 {
                        *d.add(c) = acc[c] / n;
                    }
                }
                let (add, sub) = (at(line, clampi(i + r + 1)) * 3, at(line, clampi(i - r)) * 3);
                for c in 0..3 {
                    acc[c] += src[add + c] - src[sub + c];
                }
            }
        });
    };
    let mut temp = vec![0f32; data.len()];
    pass(data, &mut temp, width, height, &|line, i| line * width + i);
    pass(&temp, data, height, width, &|line, i| i * width + line);
}

/// A finished picture (JPEG, PNG, TIFF, HEIC): decode it and turn its sRGB values back into
/// linear light, so the same sliders work on it. It has no camera matrix or raw white
/// balance; it is described as a "camera" whose colour is already sRGB.
fn load_picture(path: &Path) -> Result<(Vec<f32>, usize, usize, Meta), String> {
    let decoded = crate::heic::open_picture(path)?;
    let bits = (decoded.color().bits_per_pixel() / decoded.color().channel_count().max(1) as u16) as u8;
    let rgb = decoded.into_rgb32f();
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    if w < 8 || h < 8 {
        return Err("The picture is too small.".into());
    }
    let mut data = rgb.into_raw();
    data.par_iter_mut().for_each(|v| *v = linear_from_srgb(*v));
    let quarter_turns = match crate::files::exif_orientation(path) {
        Some(6) => 1,
        Some(3) => 2,
        Some(8) => 3,
        _ => 0,
    };
    let info = crate::files::tiff_info(path);
    let exif = info.as_ref().map(|i| i.exif()).unwrap_or_default();
    let meta = Meta {
        exif,
        bits,
        // XYZ (D65) to linear sRGB.
        xyz_to_cam: crate::color::SRGB_FROM_XYZ,
        as_shot_wb: [1.0, 1.0, 1.0],
        quarter_turns,
        camera: format!("{} picture", crate::files::extension_of(path).to_uppercase()),
        photo: crate::meta::PhotoMeta::default(),
    };
    Ok((data, w, h, meta))
}

/// Stage 1 for any supported file: decode (and demosaic or denoise a Bayer raw), then build
/// the mip chain. `max_dim` is the GPU's maximum 2D texture size. With `denoise`, the AI
/// denoiser runs on a Bayer raw's sensor data first.
pub fn load(path: &Path, max_dim: u32, denoise: bool) -> Result<DecodedImage, String> {
    load_with(path, max_dim, denoise, 1.0)
}

/// `load`, keeping `amount` (0..1) of AI Denoise's result and the rest of the picture as
/// decoded, so some natural grain can be kept.
pub fn load_with(path: &Path, max_dim: u32, denoise: bool, amount: f32) -> Result<DecodedImage, String> {
    let amount = amount.clamp(0.0, 1.0);
    let denoise = denoise && amount > 0.0;
    let keep = |plain: &[f32], clean: Vec<f32>| -> Vec<f32> {
        if amount >= 1.0 || plain.len() != clean.len() {
            return clean;
        }
        plain.par_iter().zip(clean.par_iter()).map(|(p, c)| p + (c - p) * amount).collect()
    };
    let (mut denoised, mut denoise_note) = (false, None);
    let (rgb, full_w, full_h, meta, input_mode) = if crate::files::is_raw(path) {
        match decode(path)? {
            (Pixels::Bayer(bayer), meta) if bayer.xtrans.is_some() => {
                // X-Trans: demosaic first; the result is camera RGB like a linear DNG, so the
                // linear denoise model applies (input mode 1).
                let (_, _, w, h) = bayer.crop;
                let mut rgb = demosaic_xtrans(&bayer);
                if denoise {
                    match denoised_linear(&rgb, w, h, &meta) {
                        Ok((clean, note)) => {
                            rgb = keep(&rgb, clean);
                            denoised = true;
                            denoise_note = Some(note);
                        }
                        Err(message) => denoise_note = Some(format!("AI denoise did not run: {message}")),
                    }
                }
                (rgb, w, h, meta, 1u8)
            }
            (Pixels::Bayer(bayer), meta) => {
                let (_, _, w, h) = bayer.crop;
                let mut rgb = demosaic(&bayer);
                if denoise {
                    match denoised_rgb(&bayer, &rgb) {
                        Ok((clean, note)) => {
                            rgb = keep(&rgb, clean);
                            denoised = true;
                            denoise_note = Some(note);
                        }
                        Err(message) => denoise_note = Some(format!("AI denoise did not run: {message}")),
                    }
                }
                (rgb, w, h, meta, 0u8)
            }
            (Pixels::Rgb { mut data, width, height }, meta) => {
                if denoise {
                    match denoised_linear(&data, width, height, &meta) {
                        Ok((clean, note)) => {
                            data = keep(&data, clean);
                            denoised = true;
                            denoise_note = Some(note);
                        }
                        Err(message) => denoise_note = Some(format!("AI denoise did not run: {message}")),
                    }
                }
                (data, width, height, meta, 1u8)
            }
        }
    } else {
        let (data, w, h, meta) = load_picture(path)?;
        (data, w, h, meta, 2u8)
    };

    let mips = mip_chain(rgb, full_w, full_h, max_dim)?;

    Ok(finish(path, mips, full_w, full_h, meta, input_mode, denoised, denoise_note))
}

/// The picture at `w` x `h` and at half of that, a quarter and so on, for the GPU.
fn mip_chain(mut rgb: Vec<f32>, mut w: usize, mut h: usize, max_dim: u32) -> Result<Vec<MipLevel>, String> {
    let mut mips = Vec::new();
    loop {
        if w.max(h) <= max_dim as usize {
            mips.push(to_rgba16f(&rgb, w, h));
        }
        if w.max(h) <= 64 {
            break;
        }
        (rgb, w, h) = downsample(&rgb, w, h);
    }
    if mips.is_empty() {
        return Err("Image does not fit in a GPU texture.".into());
    }
    Ok(mips)
}

/// A finished picture (JPEG, HEIC and the like) that a phone's own decoder has opened.
pub struct Picture {
    /// The file's name.
    pub name: String,
    /// 8-bit sRGB, red, green, blue and alpha (not used), row by row, lying as it is stored in the
    /// file: not turned.
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The size of the picture in the file, when `rgba` is a smaller copy of it.
    pub full_width: u32,
    pub full_height: u32,
    /// Quarter turns to the right that stand it upright (from the file's orientation).
    pub quarter_turns: u8,
    pub exif: crate::lens::Exif,
}

/// `load` for a finished picture that is already decoded.
pub fn from_picture(p: Picture, max_dim: u32) -> Result<DecodedImage, String> {
    let (w, h) = (p.width as usize, p.height as usize);
    if w < 8 || h < 8 {
        return Err("The picture is too small.".into());
    }
    if p.rgba.len() != w * h * 4 {
        return Err("The picture's pixels don't match its size.".into());
    }
    let linear: Vec<f32> = (0..256).map(|v| linear_from_srgb(v as f32 / 255.0)).collect();
    let rgb: Vec<f32> = p.rgba.chunks_exact(4).flat_map(|q| [q[0], q[1], q[2]]).map(|v| linear[v as usize]).collect();
    drop(p.rgba);
    let mips = mip_chain(rgb, w, h, max_dim)?;
    Ok(DecodedImage {
        noise: mips.first().map(noise_model).unwrap_or_default(),
        mips,
        full_width: p.full_width.max(p.width),
        full_height: p.full_height.max(p.height),
        xyz_to_cam: crate::color::SRGB_FROM_XYZ,
        as_shot_wb: [1.0; 3],
        quarter_turns: p.quarter_turns % 4,
        camera: format!("{} picture", crate::files::extension_of(Path::new(&p.name)).to_uppercase()),
        photo: crate::meta::PhotoMeta::default(),
        denoised: false,
        denoise_note: None,
        input_mode: 2,
        bits: 8,
        embedded: None,
        exposure_compensation: 0.0,
        exif: p.exif,
        baseline_exposure: None,
    })
}

fn linear_from_srgb(v: f32) -> f32 {
    let s = v.clamp(0.0, 1.0);
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// A raw's working copy (see workcopy.rs) as a decoded image: the same camera data the raw
/// gives, at the copy's size (2048 pixels on the long side), so the editor can show the photo
/// with its edit before the raw itself is decoded, and the raw then replaces it with no change
/// in colour. The size reported is the raw's own, so crops and masks carry over. The file
/// itself is read only for its lens details and orientation, when it can be (it may be on a
/// drive that is off).
pub fn from_working_copy(path: &Path, bytes: &[u8], max_dim: u32) -> Result<DecodedImage, String> {
    let copy = crate::workcopy::decode(bytes)?;
    let h = &copy.header;
    let number = |v: &serde_json::Value| v.as_f64().map(|x| x as f32);
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
    let xyz_to_cam: Mat3 = serde_json::from_value(h["xyz_to_cam"].clone()).map_err(|_| "working copy without a colour matrix")?;
    let as_shot_wb: [f32; 3] = serde_json::from_value(h["white_balance"].clone()).map_err(|_| "working copy without a white balance")?;
    let (w, ht) = (copy.width as usize, copy.height as usize);
    let full_w = h["full_width"].as_u64().map_or(w, |v| v as usize);
    let full_h = h["full_height"].as_u64().map_or(ht, |v| v as usize);
    let mips = mip_chain(copy.rgb, w, ht, max_dim)?;
    // Shot details for exports come with the raw (exports wait for it).
    let photo = crate::meta::PhotoMeta { make: text(&h["make"]), model: text(&h["model"]), lens_model: Some(text(&h["lens_model"])).filter(|t| !t.is_empty()), ..Default::default() };
    // A copy made before its header had the raw's lens details: they are read from the raw, which
    // a phone doesn't have (the server adds them for it, see `workcopy::with_lens`).
    let (exif, embedded) = crate::workcopy::lens_from_header(h).or_else(|| lens_details(path)).unwrap_or_default();
    let or = |found: String, key: &str| if found.is_empty() { text(&h[key]) } else { found };
    let exif = crate::lens::Exif { make: or(exif.make, "make"), model: or(exif.model, "model"), lens_model: or(exif.lens_model, "lens_model"), ..exif };
    let noise = mips.first().map(noise_model).unwrap_or_default();
    Ok(DecodedImage {
        noise,
        mips,
        full_width: full_w as u32,
        full_height: full_h as u32,
        xyz_to_cam,
        as_shot_wb,
        quarter_turns: h["quarter_turns"].as_u64().map_or(0, |q| q as u8),
        camera: text(&h["camera"]),
        photo,
        denoised: false,
        denoise_note: None,
        input_mode: h["input_mode"].as_u64().map_or(0, |m| m as u8),
        bits: 16,
        embedded,
        exposure_compensation: number(&h["exposure_compensation"]).unwrap_or(0.0),
        exif,
        baseline_exposure: number(&h["baseline_exposure"]),
    })
}

/// The picture's details that come with every decoded image.
#[allow(clippy::too_many_arguments)]
fn finish(path: &Path, mips: Vec<MipLevel>, full_w: usize, full_h: usize, meta: Meta, input_mode: u8, denoised: bool, denoise_note: Option<String>) -> DecodedImage {
    let info = crate::files::tiff_info(path);
    let noise = mips.first().map(noise_model).unwrap_or_default();
    DecodedImage {
        noise,
        mips,
        full_width: full_w as u32,
        full_height: full_h as u32,
        xyz_to_cam: meta.xyz_to_cam,
        as_shot_wb: meta.as_shot_wb,
        // The decoder does not report how the camera was held for ARW files, so read the
        // file's own orientation tag (6 = turn right, 3 = upside down, 8 = turn left).
        quarter_turns: match info.as_ref().map(|i| i.orientation) {
            Some(6) => 1,
            Some(3) => 2,
            Some(8) => 3,
            Some(_) => 0,
            None => meta.quarter_turns,
        },
        camera: meta.camera,
        photo: meta.photo,
        denoised,
        denoise_note,
        input_mode,
        bits: meta.bits,
        embedded: info.as_ref().and_then(|i| i.embedded_corrections()),
        exposure_compensation: exposure_compensation_of(info.as_ref()),
        exif: meta.exif,
        baseline_exposure: if crate::files::extension_of(path) == "dng" { info.and_then(|i| i.baseline_exposure) } else { None },
    }
}

/// A small picture of a raw for a working copy: `long` pixels on the long side, interleaved
/// linear RGB in camera colour. A Bayer raw goes straight from the sensor data to the small
/// size (on `gpu` when given, else the processor), without the full-size picture the editor
/// needs. None for other files: those take `load`.
pub struct Small {
    pub rgb: Vec<f32>,
    pub width: usize,
    pub height: usize,
    /// The picture's details (`mips` is empty).
    pub image: DecodedImage,
    /// Where it was made: "GPU" or "processor".
    pub made_on: &'static str,
}

pub fn load_small(path: &Path, long: usize, gpu: Option<&crate::shrink::OnGpu>) -> Result<Option<Small>, String> {
    if !crate::files::is_raw(path) {
        return Ok(None);
    }
    let (bayer, meta) = match decode(path)? {
        (Pixels::Bayer(b), meta) if b.xtrans.is_none() => (b, meta),
        _ => return Ok(None),
    };
    let sensor = crate::shrink::Sensor { data: &bayer.data, width: bayer.width, height: bayer.height, cfa: bayer.cfa, crop: bayer.crop };
    let on_gpu = gpu.and_then(|g| g.run(&sensor, long).ok());
    let made_on = if on_gpu.is_some() { "GPU" } else { "processor" };
    let (rgb, width, height) = on_gpu.unwrap_or_else(|| crate::shrink::on_processor(&sensor, long));
    let (_, _, cw, ch) = bayer.crop;
    drop(bayer);
    let image = finish(path, Vec::new(), cw, ch, meta, 0, false, None);
    Ok(Some(Small { rgb, width, height, image, made_on }))
}

/// Fujifilm's RawExposureBias at DR100 (stops); anything below this is DR200 and up.
const FUJI_NORMAL_BIAS: f32 = -0.72;

/// Exposure (stops) to add for how the camera recorded the raw: Fujifilm DR200 / DR400 shots
/// are underexposed by a further stop or two, which this brings back.
pub fn exposure_compensation_of(info: Option<&crate::files::TiffInfo>) -> f32 {
    info.and_then(|i| i.raw_exposure_bias).map_or(0.0, |bias| -(bias - FUJI_NORMAL_BIAS)).clamp(0.0, 3.0)
}

/// Diagnostic (`app --dump-raw <file> <out.txt>`): what the decoder reports for a raw file.
#[cfg(feature = "raws")]
pub fn describe(path: &Path) -> String {
    use rawler::RawImageData;
    let run = || -> Result<String, String> {
        let source = rawler::rawsource::RawSource::new(path).map_err(|e| e.to_string())?;
        let decoder = rawler::get_decoder(&source).map_err(|e| e.to_string())?;
        let raw = decoder.raw_image(&source, &rawler::decoders::RawDecodeParams::default(), false).map_err(|e| e.to_string())?;
        let (kind, min, max, mean) = match &raw.data {
            RawImageData::Integer(d) => {
                let (lo, hi) = d.iter().fold((u16::MAX, 0u16), |(lo, hi), &v| (lo.min(v), hi.max(v)));
                ("integer", lo as f64, hi as f64, d.iter().map(|&v| v as f64).sum::<f64>() / d.len().max(1) as f64)
            }
            RawImageData::Float(d) => {
                let (lo, hi) = d.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
                ("float", lo as f64, hi as f64, d.iter().map(|&v| v as f64).sum::<f64>() / d.len().max(1) as f64)
            }
        };
        Ok(format!(
            "camera: {} {}\nsize: {} x {}, cpp {}, bps {}\nphotometric: {:?}\nblack: {:?}\nwhite: {:?}\nwb: {:?}\ndata: {kind}, min {min}, max {max}, mean {mean:.2}\ncrop: {:?}\nactive: {:?}\nmatrices: {:?}\ntiff info: baseline exposure {:?}\nlinearization table: {:?}\n",
            raw.clean_make,
            raw.clean_model,
            raw.width,
            raw.height,
            raw.cpp,
            raw.bps,
            raw.photometric,
            raw.blacklevel.as_vec(),
            raw.whitelevel.as_vec(),
            raw.wb_coeffs,
            raw.crop_area,
            raw.active_area,
            raw.color_matrix,
            crate::files::tiff_info(path).and_then(|i| i.baseline_exposure),
            crate::files::tiff_info(path).and_then(|i| i.linearization).map(|t| (t.len(), t.iter().step_by((t.len() / 8).max(1)).copied().collect::<Vec<u16>>(), t.last().copied())),
        ))
    };
    let mut text = run().unwrap_or_else(|e| format!("could not decode: {e}"));
    // What lens matching sees.
    if let Ok((_, meta)) = decode(path) {
        let e = &meta.exif;
        let db = crate::lens::Database::load();
        let camera = db.find_camera(&e.make, &e.model).map(|c| format!("{} {} ({}, crop {})", c.maker, c.model, c.mount, c.crop));
        let lens = db.auto_match(e).map(|i| format!("{} {}", db.lenses[i].maker, db.lenses[i].model));
        text += &format!(
            "exif: make {:?}, model {:?}, lens make {:?}, lens model {:?}, focal {}, f/{}\nlensfun: {} files, camera {:?}, lens {:?}\n",
            e.make, e.model, e.lens_make, e.lens_model, e.focal, e.fnumber, db.files, camera, lens
        );
    }
    text
}
#[cfg(test)]
mod noise_tests {
    use super::{noise_model, MipLevel};

    /// A level with flat patches at several brightnesses and noise of a known model
    /// (a simple deterministic generator, so the test needs nothing else).
    fn noisy_level(signal: f32, floor: f32) -> MipLevel {
        let (w, h) = (1200usize, 800usize);
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut normal = || {
            // Box-Muller from two uniforms.
            let mut u = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                ((state >> 11) as f64 + 0.5) / (1u64 << 53) as f64
            };
            let (a, b) = (u(), u());
            ((-2.0 * a.ln()).sqrt() * (2.0 * std::f64::consts::PI * b).cos()) as f32
        };
        let levels = [0.002f32, 0.006, 0.02, 0.06, 0.15, 0.4];
        let mut rgba = vec![0u16; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let l = levels[x * levels.len() / w];
                let v = l + (signal * l + floor).sqrt() * normal();
                let p = &mut rgba[(y * w + x) * 4..][..4];
                // The same value in every colour, so the brightness has exactly this noise.
                let bits = half::f16::from_f32(v).to_bits();
                p.copy_from_slice(&[bits, bits, bits, half::f16::from_f32(1.0).to_bits()]);
            }
        }
        MipLevel { width: w as u32, height: h as u32, rgba }
    }

    #[cfg(feature = "raws")]
    #[test]
    fn a_dngs_polynomials_are_read_for_their_colour() {
        let one = |code: u32, bottom: u32, plane: u32, planes: u32, curve: &[f64]| {
            let mut b: Vec<u8> = [code, 0x0103_0000, 0, 36 + curve.len() as u32 * 8, 0, 0, bottom, 100, plane, planes, 1, 1, curve.len() as u32 - 1].iter().flat_map(|v| v.to_be_bytes()).collect();
            b.extend(curve.iter().flat_map(|v| v.to_be_bytes()));
            b
        };
        let mut list = 4u32.to_be_bytes().to_vec();
        list.extend(one(8, 50, 0, 1, &[0.0, 0.5, 0.5]));
        list.extend(one(9, 50, 0, 3, &[1.0]));
        list.extend(one(8, 20, 1, 1, &[1.0]));
        list.extend(one(8, 50, 1, 2, &[0.25, 0.75]));
        let got = super::polynomials(&list, (0, 0, 100, 50));
        assert_eq!(got, [vec![vec![0.0, 0.5, 0.5]], vec![vec![0.25, 0.75]], vec![vec![0.25, 0.75]]]);
        assert_eq!(super::polynomials(&list[..70], (0, 0, 100, 50))[1].len(), 0);
        assert_eq!(super::polynomials(&[], (0, 0, 1, 1)), <[Vec<Vec<f32>>; 3]>::default());
    }

    #[test]
    fn the_noise_model_is_measured_from_the_picture() {
        for (signal, floor) in [(2.5e-4f32, 1.6e-5f32), (2.0e-5, 1.0e-7)] {
            let n = noise_model(&noisy_level(signal, floor));
            assert!((n.signal / signal - 1.0).abs() < 0.2, "signal part {} for {signal}", n.signal);
            assert!((n.floor / floor - 1.0).abs() < 0.35, "floor {} for {floor}", n.floor);
        }
    }

    #[test]
    fn a_clean_picture_has_next_to_no_noise() {
        let n = noise_model(&noisy_level(0.0, 0.0));
        assert!(n.signal < 1e-7 && n.floor < 1e-9, "{n:?}");
    }
}
