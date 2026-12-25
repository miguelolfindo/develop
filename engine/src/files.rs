//! File types, and the shot details read straight from a photo file (EXIF and TIFF tags), without
//! decoding the picture.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Seconds since 1970 as the capture date's text form ("YYYY:MM:DD HH:MM:SS").
pub fn date_text(seconds: i64) -> String {
    let (days, rem) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!("{year:04}:{month:02}:{day:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// File types the app opens, lower case.
/// Finished pictures the app opens, lower case (raw formats come from the decoder: see
/// `raw_extensions`).
pub const PICTURE_EXTENSIONS: [&str; 7] = ["jpg", "jpeg", "png", "tif", "tiff", "heic", "heif"];

/// Every camera raw format the decoder reads, lower case, plus DNG. Kept here because a phone, which
/// has no decoder (see the `raws` feature), knows a raw by it too; a test compares the two.
const RAW_EXTENSIONS: [&str; 29] = [
    "ari", "arw", "cr2", "cr3", "crm", "crw", "dcr", "dcs", "dng", "erf", "iiq", "kdc", "mef", "mos", "mrw", "nef", "nrw", "orf", "ori", "pef", "raf", "raw", "rw2",
    "rwl", "srw", "3fr", "fff", "x3f", "qtk",
];

/// Every camera raw format, lower case.
pub fn raw_extensions() -> Vec<String> {
    RAW_EXTENSIONS.iter().map(|e| e.to_string()).collect()
}

/// Everything the app opens: raw formats and finished pictures, lower case.
pub fn all_extensions() -> Vec<String> {
    let mut list = raw_extensions();
    list.extend(PICTURE_EXTENSIONS.iter().map(|e| e.to_string()));
    list
}

pub fn extension_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn is_supported(path: &Path) -> bool {
    is_raw(path) || PICTURE_EXTENSIONS.contains(&extension_of(path).as_str())
}

/// True for the camera raw formats (as opposed to finished pictures such as JPEG).
pub fn is_raw(path: &Path) -> bool {
    RAW_EXTENSIONS.contains(&extension_of(path).as_str())
}

pub use develop_core::search::natural_cmp;

/// What a TIFF-structured file (ARW, NEF, DNG, TIFF, or the EXIF block of a JPEG) says about
/// itself, as far as the app needs.
#[derive(Default)]
pub struct TiffInfo {
    /// Embedded JPEG previews: offset and length.
    pub jpegs: Vec<(u64, u64)>,
    /// EXIF orientation (1 = as is, 3, 6, 8 = rotated).
    pub orientation: u16,
    /// Capture date, "YYYY:MM:DD HH:MM:SS".
    pub date: Option<String>,
    /// DNG BaselineExposure, in stops.
    pub baseline_exposure: Option<f32>,
    /// Fujifilm RAF RawExposureBias, in stops: how far the camera underexposed the raw
    /// (about -0.72 normally, a stop more in DR200 and so on).
    pub raw_exposure_bias: Option<f32>,
    /// DNG LinearizationTable: stored value -> linear value.
    pub linearization: Option<Vec<u16>>,
    /// Camera and lens, for lens-profile matching.
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens_make: Option<String>,
    pub lens_model: Option<String>,
    pub focal: Option<f32>,
    pub fnumber: Option<f32>,
    /// The camera's embedded lens corrections (tags 0x7037, 0x7035, 0x7032), each starting with
    /// its count.
    pub embedded_distortion: Vec<i32>,
    pub embedded_ca: Vec<i32>,
    pub embedded_vignetting: Vec<i32>,
}

impl TiffInfo {
    /// Camera and lens, for matching a lens profile.
    pub fn exif(&self) -> crate::lens::Exif {
        crate::lens::Exif {
            make: self.make.clone().unwrap_or_default(),
            model: self.model.clone().unwrap_or_default(),
            lens_make: self.lens_make.clone().unwrap_or_default(),
            lens_model: self.lens_model.clone().unwrap_or_default(),
            focal: self.focal.unwrap_or(0.0),
            fnumber: self.fnumber.unwrap_or(0.0),
        }
    }

    /// The camera's own lens corrections, when the file has them.
    pub fn embedded_corrections(&self) -> Option<crate::lens::Embedded> {
        let tail = |v: &Vec<i32>| v.get(1..).map(|s| s.to_vec()).unwrap_or_default();
        crate::lens::Embedded::from_tags(&tail(&self.embedded_distortion), &tail(&self.embedded_ca), &tail(&self.embedded_vignetting))
    }
}

/// Walk the directories of a TIFF structure that starts at `base` in `r`.
pub fn scan_tiff<R: Read + Seek>(r: &mut R, base: u64) -> Option<TiffInfo> {
    scan_tiff_as(r, base, false)
}

/// `scan_tiff`, treating the first directory as an EXIF directory when `root_is_exif` (Canon
/// CR3 keeps the EXIF directory in a TIFF structure of its own).
pub fn scan_tiff_as<R: Read + Seek>(r: &mut R, base: u64, root_is_exif: bool) -> Option<TiffInfo> {
    let mut head = [0u8; 8];
    r.seek(SeekFrom::Start(base)).ok()?;
    r.read_exact(&mut head).ok()?;
    let little = match &head[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |b: &[u8]| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) };
    let u32_at = |b: &[u8]| {
        let four = [b[0], b[1], b[2], b[3]];
        if little {
            u32::from_le_bytes(four)
        } else {
            u32::from_be_bytes(four)
        }
    };
    // 42 for TIFF; Panasonic RW2 uses 0x55 and Olympus ORF "RO" / "RS" with the same layout.
    if !matches!(u16_at(&head[2..]), 42 | 0x55 | 0x4F52 | 0x5352) {
        return None;
    }
    let mut info = TiffInfo { orientation: 1, ..Default::default() };
    // Directories still to read: (offset, is the EXIF directory).
    let mut queue = vec![(u32_at(&head[4..]) as u64, root_is_exif)];
    let mut date_time = None;
    let mut visited = 0;
    while let Some((ifd, is_exif)) = queue.pop() {
        visited += 1;
        if ifd == 0 || visited > 16 || r.seek(SeekFrom::Start(base + ifd)).is_err() {
            continue;
        }
        let mut count = [0u8; 2];
        if r.read_exact(&mut count).is_err() {
            continue;
        }
        let count = u16_at(&count) as usize;
        let mut entries = vec![0u8; count * 12 + 4];
        if r.read_exact(&mut entries).is_err() {
            continue;
        }
        let read_at = |r: &mut R, offset: u64, len: usize| -> Option<Vec<u8>> {
            let mut bytes = vec![0u8; len.min(1 << 17)];
            r.seek(SeekFrom::Start(base + offset)).ok()?;
            r.read_exact(&mut bytes).ok()?;
            Some(bytes)
        };
        let (mut jpeg_start, mut jpeg_len, mut strip_start, mut strip_len, mut compression) = (0u64, 0u64, 0u64, 0u64, 0u64);
        for entry in entries[..count * 12].chunks_exact(12) {
            let (tag, kind, n) = (u16_at(entry), u16_at(&entry[2..]), u32_at(&entry[4..]) as usize);
            let value = if kind == 3 { u16_at(&entry[8..]) as u64 } else { u32_at(&entry[8..]) as u64 };
            let text = |r: &mut R| -> Option<String> {
                let bytes = if n <= 4 { entry[8..8 + n].to_vec() } else { read_at(r, value, n)? };
                Some(String::from_utf8_lossy(&bytes).trim_end_matches('\0').trim().to_owned()).filter(|s| !s.is_empty())
            };
            match tag {
                0x0201 => jpeg_start = value,
                // Panasonic RW2: the embedded full JPEG preview (JpgFromRaw).
                0x002E if !is_exif && n > 1024 => info.jpegs.push((value, n as u64)),
                0x0202 => jpeg_len = value,
                0x0103 => compression = value,
                0x0111 if n == 1 => strip_start = value,
                0x0117 if n == 1 => strip_len = value,
                0x0112 if !is_exif && info.orientation == 1 => info.orientation = value as u16,
                0x0132 if !is_exif => date_time = text(r),
                0x9003 if is_exif => info.date = text(r),
                0x8769 => queue.push((value, true)),
                0x014A => {
                    // Sub-directories (DNG keeps its previews and the raw data there).
                    if n == 1 {
                        queue.push((value, false));
                    } else if let Some(bytes) = read_at(r, value, n.min(8) * 4) {
                        queue.extend(bytes.chunks_exact(4).map(|b| (u32_at(b) as u64, false)));
                    }
                }
                0x010F if !is_exif && info.make.is_none() => info.make = text(r),
                0x0110 if !is_exif && info.model.is_none() => info.model = text(r),
                0xA433 => info.lens_make = text(r),
                0xA434 => info.lens_model = text(r),
                0x920A | 0x829D if kind == 5 || kind == 10 => {
                    if let Some(b) = read_at(r, value, 8) {
                        let (num, den) = (u32_at(&b) as f32, u32_at(&b[4..]) as f32);
                        if den > 0.0 {
                            if tag == 0x920A {
                                info.focal = Some(num / den);
                            } else {
                                info.fnumber = Some(num / den);
                            }
                        }
                    }
                }
                0x7037 | 0x7035 | 0x7032 if matches!(kind, 3 | 8 | 4 | 9) && (1..=64).contains(&n) => {
                    let size = if kind == 3 || kind == 8 { 2 } else { 4 };
                    let bytes = if n * size <= 4 { Some(entry[8..8 + n * size].to_vec()) } else { read_at(r, value, n * size) };
                    if let Some(bytes) = bytes {
                        let values: Vec<i32> = bytes
                            .chunks_exact(size)
                            .map(|b| match kind {
                                3 => u16_at(b) as i32,
                                8 => u16_at(b) as i16 as i32,
                                4 => u32_at(b) as i32,
                                _ => u32_at(b) as i32,
                            })
                            .collect();
                        match tag {
                            0x7037 => info.embedded_distortion = values,
                            0x7035 => info.embedded_ca = values,
                            _ => info.embedded_vignetting = values,
                        }
                    }
                }
                0xC618 if kind == 3 && n >= 2 && info.linearization.is_none() => {
                    if let Some(bytes) = read_at(r, value, n * 2) {
                        info.linearization = Some(bytes.chunks_exact(2).map(u16_at).collect());
                    }
                }
                0xC62A => {
                    if let Some(b) = read_at(r, value, 8) {
                        let (num, den) = (u32_at(&b) as i32, u32_at(&b[4..]) as i32);
                        if den != 0 {
                            info.baseline_exposure = Some(num as f32 / den as f32);
                        }
                    }
                }
                _ => {}
            }
        }
        if jpeg_start > 0 && jpeg_len > 0 && jpeg_len < (64 << 20) {
            info.jpegs.push((jpeg_start, jpeg_len));
        } else if compression == 7 && strip_start > 0 && strip_len > 0 && strip_len < (64 << 20) {
            info.jpegs.push((strip_start, strip_len));
        }
        if !is_exif {
            queue.push((u32_at(&entries[count * 12..]) as u64, false));
        }
    }
    info.date = info.date.or(date_time);
    // Best preview first: the smallest that is still a real picture (not a postage stamp).
    info.jpegs.sort_by_key(|&(_, len)| (len < 30_000, len));
    Some(info)
}

/// Fill whatever `info` lacks from `other` (a second source of EXIF for the same photo).
pub fn fill_missing(info: &mut TiffInfo, other: TiffInfo) {
    info.date = info.date.take().or(other.date);
    info.make = info.make.take().or(other.make);
    info.model = info.model.take().or(other.model);
    info.lens_make = info.lens_make.take().or(other.lens_make);
    info.lens_model = info.lens_model.take().or(other.lens_model);
    info.focal = info.focal.or(other.focal);
    info.fnumber = info.fnumber.or(other.fnumber);
    if info.orientation == 1 {
        info.orientation = other.orientation;
    }
}

/// The EXIF of a JPEG held in memory (its offsets are relative to the EXIF block).
pub fn exif_of_jpeg(bytes: &[u8]) -> Option<TiffInfo> {
    let at = bytes.windows(6).take(256 * 1024).position(|w| w == b"Exif\0\0")? + 6;
    let mut info = scan_tiff(&mut std::io::Cursor::new(bytes), at as u64)?;
    info.jpegs.clear();
    Some(info)
}

/// The first `len` bytes, or all there are.
fn read_head<R: Read + Seek>(file: &mut R, len: usize) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    file.seek(SeekFrom::Start(0)).ok()?;
    file.by_ref().take(len as u64).read_to_end(&mut head).ok()?;
    Some(head)
}

/// Read `len` bytes of `file` at `offset`.
pub fn read_range<R: Read + Seek>(file: &mut R, offset: u64, len: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; len];
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// Fujifilm RAF: a fixed header points to an embedded JPEG, which carries the EXIF.
pub fn raf_info<R: Read + Seek>(file: &mut R) -> Option<TiffInfo> {
    let head = read_range(file, 0, 100)?;
    if !head.starts_with(b"FUJIFILMCCD-RAW") {
        return None;
    }
    let be = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]) as u64;
    let (offset, len) = (be(84), be(88));
    if len == 0 || len > (64 << 20) {
        return None;
    }
    let jpeg = read_range(file, offset, len as usize)?;
    let mut info = exif_of_jpeg(&jpeg).unwrap_or(TiffInfo { orientation: 1, ..Default::default() });
    info.jpegs = vec![(offset, len)];
    // The raw header directory: entries of (tag, size, data), big-endian.
    let (dir_offset, dir_len) = (be(92), be(96));
    if dir_len >= 4 && dir_len < (1 << 20) {
        if let Some(dir) = read_range(file, dir_offset, dir_len as usize) {
            let be16 = |i: usize| u16::from_be_bytes([dir[i], dir[i + 1]]);
            let count = u32::from_be_bytes([dir[0], dir[1], dir[2], dir[3]]);
            let mut p = 4usize;
            for _ in 0..count.min(512) {
                if p + 4 > dir.len() {
                    break;
                }
                let (tag, size) = (be16(p), be16(p + 2) as usize);
                if tag == 0x9650 && size >= 4 && p + 8 <= dir.len() {
                    let (num, den) = (be16(p + 4) as i16 as f32, be16(p + 6) as f32);
                    if den > 0.0 {
                        info.raw_exposure_bias = Some(num / den);
                    }
                }
                p += 4 + size;
            }
        }
    }
    Some(info)
}

/// Canon CR3 (an ISO media file): the CMT1 box holds IFD0 (camera, orientation), CMT2 the
/// EXIF directory (date, lens, focal length), and the PRVW box a preview JPEG.
pub fn cr3_info<R: Read + Seek>(file: &mut R) -> Option<TiffInfo> {
    let head = read_head(file, 4 << 20)?;
    if head.get(4..8) != Some(b"ftyp") {
        return None;
    }
    let find = |tag: &[u8]| head.windows(4).position(|w| w == tag).filter(|&p| p >= 4);
    let box_end = |p: usize| p - 4 + u32::from_be_bytes([head[p - 4], head[p - 3], head[p - 2], head[p - 1]]) as usize;
    let mut cursor = std::io::Cursor::new(&head);
    let mut info = find(b"CMT1").and_then(|p| scan_tiff_as(&mut cursor, (p + 4) as u64, false)).unwrap_or(TiffInfo { orientation: 1, ..Default::default() });
    info.jpegs.clear();
    if let Some(exif) = find(b"CMT2").and_then(|p| scan_tiff_as(&mut cursor, (p + 4) as u64, true)) {
        fill_missing(&mut info, exif);
    }
    if let Some(p) = find(b"PRVW") {
        let end = box_end(p).min(head.len());
        if let Some(soi) = head[p..end.min(p + 64)].windows(2).position(|w| w == [0xFF, 0xD8]) {
            let start = p + soi;
            info.jpegs.push((start as u64, (end - start) as u64));
        }
    }
    Some(info)
}

/// The EXIF of a HEIC (an ISO media file): its `meta` box lists what is in the file (`iinf`) and
/// where (`iloc`), the EXIF among it.
fn heic_info<R: Read + Seek>(file: &mut R) -> Option<TiffInfo> {
    fn number(b: &[u8], at: &mut usize, bytes: usize) -> Option<u64> {
        let v = b.get(*at..at.checked_add(bytes)?)?.iter().fold(0u64, |v, b| v << 8 | *b as u64);
        *at += bytes;
        Some(v)
    }
    /// The boxes in `b`: their kind and what is in them.
    fn boxes(b: &[u8]) -> Vec<(&[u8], &[u8])> {
        let (mut all, mut at) = (Vec::new(), 0);
        while let Some(head) = b.get(at..at + 8) {
            let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
            let Some(inside) = len.checked_add(at).and_then(|end| b.get(at + 8..end)) else { break };
            all.push((&b[at + 4..at + 8], inside));
            at += len;
        }
        all
    }
    // The boxes of the file itself, up to `meta`, which comes near its start.
    let mut at = 0u64;
    let mut meta = None;
    for _ in 0..16 {
        let head = read_range(file, at, 16)?;
        let mut len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64;
        if at == 0 && &head[4..8] != b"ftyp" {
            return None;
        }
        if len == 1 {
            len = u64::from_be_bytes(head[8..16].try_into().ok()?);
        }
        if &head[4..8] == b"meta" {
            if !(12..8 << 20).contains(&len) {
                return None;
            }
            // (Four bytes of version come before the boxes in it.)
            meta = Some(read_range(file, at + 12, len as usize - 12)?);
            break;
        }
        if len < 8 {
            return None;
        }
        at = at.checked_add(len)?;
    }
    let meta = meta?;
    let inside = boxes(&meta);
    let part = |kind: &[u8]| inside.iter().find(|(k, _)| *k == kind).map(|(_, b)| *b);

    let iinf = part(b"iinf")?;
    let first = if *iinf.first()? == 0 { 6 } else { 8 };
    let exif = boxes(iinf.get(first..)?).into_iter().find_map(|(kind, b)| {
        let id = match *b.first()? {
            2 => 2,
            3 => 4,
            _ => return None,
        };
        let mut p = 4;
        let item = number(b, &mut p, id)?;
        (kind == b"infe" && b.get(p + 2..p + 6)? == b"Exif").then_some(item)
    })?;

    let iloc = part(b"iloc")?;
    let version = *iloc.first()?;
    let id_size = if version < 2 { 2 } else { 4 };
    let mut p = 4;
    let sizes = number(iloc, &mut p, 2)?;
    let size = |shift: u32| (sizes >> shift & 15) as usize;
    let (offset_size, length_size, base_size) = (size(12), size(8), size(4));
    let index_size = if version == 0 { 0 } else { size(0) };
    let items = number(iloc, &mut p, id_size)?;
    for _ in 0..items {
        let id = number(iloc, &mut p, id_size)?;
        // How it is kept: 0 is in the file, by its place there.
        let kept = if version == 0 { 0 } else { number(iloc, &mut p, 2)? & 15 };
        number(iloc, &mut p, 2)?;
        let base = number(iloc, &mut p, base_size)?;
        for n in 0..number(iloc, &mut p, 2)? {
            number(iloc, &mut p, index_size)?;
            let offset = number(iloc, &mut p, offset_size)?;
            number(iloc, &mut p, length_size)?;
            if id == exif && n == 0 {
                if kept != 0 {
                    return None;
                }
                // It begins with how far on the EXIF itself starts.
                let start = base.checked_add(offset)?;
                let skip = u32::from_be_bytes(read_range(file, start, 4)?.try_into().ok()?) as u64;
                let mut info = scan_tiff(file, start.checked_add(4 + skip)?)?;
                info.jpegs.clear();
                return Some(info);
            }
        }
    }
    None
}

/// Camera, lens and when it was taken, of a photo of any kind (`ext`: its file name's extension,
/// in small letters). As `tiff_info`, and for HEIC too. Not for how a HEIC is turned: what reads
/// its picture has turned it already.
pub fn shot_of<R: Read + Seek>(file: &mut R, ext: &str) -> Option<TiffInfo> {
    match ext {
        "heic" | "heif" => heic_info(file),
        _ => info_of(file, ext),
    }
}

/// `shot_of` for a file.
pub fn shot_info(path: &Path) -> Option<TiffInfo> {
    shot_of(&mut File::open(path).ok()?, &extension_of(path))
}

/// A capture date as "YYYY:MM:DD HH:MM:SS", or none when the camera's clock wasn't set.
pub fn real_date(date: String) -> Option<String> {
    let day = date.get(..19)?;
    (day.starts_with(|c: char| c.is_ascii_digit()) && !day.starts_with("0000")).then(|| day.to_owned())
}

/// Read a file's TIFF / EXIF information: directly for ARW, NEF, CR2, RW2, DNG and TIFF,
/// from the embedded JPEG for RAF, from the metadata boxes for CR3, and from the EXIF block
/// for JPEG. `None` for files without any (PNG, or a JPEG with no EXIF).
pub fn tiff_info(path: &Path) -> Option<TiffInfo> {
    info_of(&mut File::open(path).ok()?, &extension_of(path))
}

fn info_of<R: Read + Seek>(file: &mut R, ext: &str) -> Option<TiffInfo> {
    match ext {
        "raf" => raf_info(file),
        "cr3" => cr3_info(file),
        "rw2" => {
            // Some of the EXIF (the lens, for one) is only in the embedded JPEG preview.
            let mut info = scan_tiff(file, 0)?;
            if info.lens_model.is_none() {
                let largest = info.jpegs.iter().copied().max_by_key(|&(_, len)| len);
                if let Some(exif) = largest.and_then(|(o, l)| read_range(file, o, l as usize)).and_then(|j| exif_of_jpeg(&j)) {
                    fill_missing(&mut info, exif);
                }
            }
            Some(info)
        }
        "jpg" | "jpeg" => {
            let head = read_head(file, 256 * 1024)?;
            let at = head.windows(6).position(|w| w == b"Exif\0\0")? + 6;
            let mut info = scan_tiff(&mut std::io::Cursor::new(&head), at as u64)?;
            info.jpegs.clear(); // offsets would be relative to the EXIF block; not needed
            Some(info)
        }
        "png" | "heic" | "heif" => None,
        _ => scan_tiff(file, 0),
    }
}

/// How much of a photo's start `date_from_head` reads. Measured on a file server over the network:
/// 256 KB found every Sony date; 64 KB or 32 KB missed a few (which then need the slow read), and
/// the time per photo is about the same (the drive's time to open a file dominates).
pub const HEAD_KB: usize = 256;

/// The capture date from the start of the file, read in one go (256 KB; the EXIF block of
/// TIFF-based raw files and JPEGs is near the start). Over the network one read instead of many
/// small ones is what makes a big folder's dates quick. None when it isn't there.
pub fn date_from_head(path: &Path) -> Option<String> {
    let ext = extension_of(path);
    if matches!(ext.as_str(), "raf" | "cr3" | "heic" | "heif" | "png") {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut head = vec![0u8; HEAD_KB * 1024];
    let mut n = 0;
    while n < head.len() {
        match file.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    head.truncate(n);
    let base = if matches!(ext.as_str(), "jpg" | "jpeg") { head.windows(6).position(|w| w == b"Exif\0\0")? as u64 + 6 } else { 0 };
    let info = scan_tiff(&mut std::io::Cursor::new(&head), base)?;
    info.date.filter(|d| d.len() >= 19 && !d.starts_with("0000"))
}

/// Diagnostic: for the first `n` photos in `dir`, how long the quick and the full date reading
/// take, and whether they agree.
pub fn dates_report(dir: &Path, n: usize) -> String {
    if let Some(threads) = std::env::var("DEVELOP_DATES_THREADS").ok().and_then(|v| v.parse::<usize>().ok()) {
        use rayon::prelude::*;
        let photos: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| is_supported(p)).take(n).collect();
        let t = std::time::Instant::now();
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        let found = pool.install(|| photos.par_iter().filter(|p| date_from_head(p).is_some()).count());
        return format!("{} photos: {found} dates found, {:.0} ms in all, {:.1} ms per photo
", photos.len(), t.elapsed().as_secs_f64() * 1000.0, t.elapsed().as_secs_f64() * 1000.0 / photos.len().max(1) as f64);
    }
    let mut out = String::new();
    let photos: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| is_supported(p)).take(n).collect();
    let (mut quick_ms, mut full_ms, mut found, mut agree) = (0.0, 0.0, 0, 0);
    for p in &photos {
        // Whichever runs first reads the file cold; DEVELOP_DATES_FULL_FIRST picks which.
        let full_first = std::env::var_os("DEVELOP_DATES_FULL_FIRST").is_some();
        let (mut quick, mut full) = (None, None);
        for step in 0..2 {
            if (step == 0) == full_first {
                let t = std::time::Instant::now();
                full = tiff_info(p).and_then(|i| i.date);
                full_ms += t.elapsed().as_secs_f64() * 1000.0;
            } else {
                let t = std::time::Instant::now();
                quick = date_from_head(p);
                quick_ms += t.elapsed().as_secs_f64() * 1000.0;
            }
        }
        found += quick.is_some() as usize;
        agree += (quick.is_some() && quick == full) as usize;
    }
    let k = photos.len().max(1) as f64;
    out += &format!("{} photos: quick read found a date in {found}, agreeing with the full read in {agree}; quick {:.1} ms each, full {:.1} ms each
", photos.len(), quick_ms / k, full_ms / k);
    out
}

/// The EXIF orientation recorded in a file (1 = as is, 3, 6, 8 = rotated).
pub fn exif_orientation(path: &Path) -> Option<u16> {
    tiff_info(path).map(|info| info.orientation)
}

/// When the picture was taken, for people to read ("18 Nov 2026, 21:42"), from the EXIF
/// capture date; None when the file doesn't record one.
pub fn taken_text(path: &Path) -> Option<String> {
    taken_text_of(&tiff_info(path).and_then(|info| info.date)?)
}

/// "2026:09:01 18:44:12" as "1 Sep 2026, 18:44".
pub fn taken_text_of(date: &str) -> Option<String> {
    let date = Some(date).filter(|d| d.len() >= 16 && !d.starts_with("0000"))?;
    let num = |r: std::ops::Range<usize>| date.get(r).and_then(|s| s.parse::<usize>().ok());
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let name = months.get(month.checked_sub(1)?)?;
    Some(format!("{day} {name} {year}, {}", date.get(11..16)?))
}

/// When the picture was taken, as sortable text: the EXIF capture date, or else the
/// file's modified time in the same form.
pub fn capture_date(path: &Path) -> String {
    if let Some(date) = date_from_head(path).or_else(|| shot_info(path).and_then(|info| info.date)).filter(|d| d.len() >= 19 && !d.starts_with("0000")) {
        return date;
    }
    let seconds = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);
    date_text(seconds)
}

// ---- previews inside raw files (no raw decoding) ----

/// Turn a picture upright by its EXIF orientation.
pub fn upright(image: image::DynamicImage, orientation: u16) -> image::DynamicImage {
    match orientation {
        3 => image.rotate180(),
        6 => image.rotate90(),
        8 => image.rotate270(),
        _ => image,
    }
}

/// The width and height a JPEG says it has, from its frame header (no decoding).
pub fn jpeg_size(head: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < head.len() {
        if head[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = head[i + 1];
        // Start of frame (baseline, progressive...), not DHT (C4), JPG (C8) or DAC (CC).
        if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
            let h = u16::from_be_bytes([head[i + 5], head[i + 6]]) as u32;
            let w = u16::from_be_bytes([head[i + 7], head[i + 8]]) as u32;
            return Some((w, h));
        }
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) || marker == 0xFF {
            i += if marker == 0xFF { 1 } else { 2 };
            continue;
        }
        let len = u16::from_be_bytes([head[i + 2], head[i + 3]]) as usize;
        i += 2 + len;
    }
    None
}

/// A picture of the photo for analysis (faces, content), long side at most `max_side`, upright:
/// the smallest preview inside a raw file that is still at least that big (many raw files hold
/// a full-size one too, which takes ten times as long to decode), or the picture itself. Fast:
/// no raw decoding.
pub fn preview(path: &Path, max_side: u32) -> Option<image::RgbImage> {
    preview_as(path, max_side, true)
}

/// The same picture as a JPEG.
pub fn preview_jpeg(path: &Path, max_side: u32) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 80).encode_image(&preview(path, max_side)?).ok()?;
    Some(bytes)
}

/// The same picture with more detail, for small faces: the smallest preview at least `side`
/// across (the biggest there is when none are), at its own size.
pub fn preview_large(path: &Path, side: u32) -> Option<image::RgbImage> {
    preview_as(path, side, false)
}

fn preview_as(path: &Path, max_side: u32, resize: bool) -> Option<image::RgbImage> {
    let info = tiff_info(path);
    let orientation = info.as_ref().map_or(1, |i| i.orientation);
    let finish = |decoded: image::DynamicImage| upright(if resize { decoded.thumbnail(max_side, max_side) } else { decoded }, orientation).to_rgb8();
    if !is_raw(path) {
        return crate::heic::open_picture_in_turn(path).ok().map(finish);
    }
    let mut file = File::open(path).ok()?;
    // Each preview's size, from the start of its header.
    let mut sized: Vec<(u64, u64, Option<(u32, u32)>)> = info?
        .jpegs
        .into_iter()
        .map(|(offset, len)| {
            let mut head = vec![0u8; (len as usize).min(64 * 1024)];
            let size = (file.seek(SeekFrom::Start(offset)).is_ok() && file.read_exact(&mut head).is_ok()).then(|| jpeg_size(&head)).flatten();
            (offset, len, size)
        })
        .collect();
    // Big enough ones first, smallest of those first; then the rest, largest first.
    let big_enough = |s: &Option<(u32, u32)>| s.is_some_and(|(w, h)| w.max(h) >= max_side);
    sized.sort_by_key(|(_, len, size)| {
        let area = size.map_or(*len, |(w, h)| w as u64 * h as u64);
        if big_enough(size) { (0, area) } else { (1, u64::MAX - area) }
    });
    for (offset, len, _) in sized {
        let mut bytes = vec![0u8; len as usize];
        if file.seek(SeekFrom::Start(offset)).is_err() || file.read_exact(&mut bytes).is_err() {
            continue;
        }
        if let Ok(decoded) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) {
            return Some(finish(decoded));
        }
    }
    decoder_preview(path).map(finish)
}

/// A finished picture for a phone to edit: a JPEG at most `max_side` on its long side (never
/// enlarged), turned as the file stores it, with the turn that stands it upright, the camera and
/// lens, and the file's own size in its EXIF. A crop is kept on the picture as stored, so a copy
/// that was upright without saying so would put it in the wrong place.
pub fn picture_copy(path: &Path, max_side: u32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let picture = crate::heic::open_picture_in_turn(path)?;
    let (width, height) = (picture.width(), picture.height());
    let small = if width.max(height) > max_side { picture.thumbnail(max_side, max_side) } else { picture }.to_rgb8();
    let mut bytes = Vec::new();
    let mut jpeg = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 92);
    jpeg.set_exif_metadata(copy_exif(&tiff_info(path).unwrap_or_default(), width, height)).map_err(|e| e.to_string())?;
    jpeg.encode_image(&small).map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// The EXIF block (a TIFF structure) of `picture_copy`.
fn copy_exif(info: &TiffInfo, width: u32, height: u32) -> Vec<u8> {
    let text = |tag: u16, s: &Option<String>| s.as_ref().map(|s| [s.as_bytes(), &[0]].concat()).map(|b| (tag, 2u16, b.len() as u32, b));
    let number = |tag: u16, v: Option<f32>| v.filter(|v| (0.01..1e5).contains(v)).map(|v| (tag, 5u16, 1, [((v * 1000.0).round() as u32).to_le_bytes(), 1000u32.to_le_bytes()].concat()));
    let long = |tag: u16, v: u32| Some((tag, 4u16, 1, v.to_le_bytes().to_vec()));
    let turned = if matches!(info.orientation, 3 | 6 | 8) { info.orientation } else { 1 };
    // Each directory's entries go in the order of their tags.
    let camera = [text(0x010F, &info.make), text(0x0110, &info.model), Some((0x0112, 3, 1, turned.to_le_bytes().to_vec())), long(0x8769, 0)];
    let shot = [number(0x829D, info.fnumber), number(0x920A, info.focal), long(0xA002, width), long(0xA003, height), text(0xA433, &info.lens_make), text(0xA434, &info.lens_model)];
    let mut out = b"II\x2A\0\x08\0\0\0".to_vec();
    for entries in [&camera[..], &shot[..]] {
        let entries: Vec<_> = entries.iter().flatten().collect();
        let mut after = out.len() + 2 + entries.len() * 12 + 4;
        let mut values = Vec::new();
        out.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            out.extend([tag.to_le_bytes(), kind.to_le_bytes()].concat());
            out.extend(count.to_le_bytes());
            let mut value = value.clone();
            if *tag == 0x8769 {
                // The second directory follows the first one's values; this is its last entry.
                value = (after as u32).to_le_bytes().to_vec();
            }
            if value.len() <= 4 {
                value.resize(4, 0);
                out.extend(value);
            } else {
                value.resize(value.len().next_multiple_of(2), 0);
                out.extend((after as u32).to_le_bytes());
                after += value.len();
                values.extend(value);
            }
        }
        out.extend([0; 4]);
        out.extend(values);
    }
    out
}

/// The embedded preview of a raw file, as the decoder finds it.
#[cfg(feature = "raws")]
pub fn decoder_preview(path: &Path) -> Option<image::DynamicImage> {
    let source = rawler::rawsource::RawSource::new(path).ok()?;
    let decoder = rawler::get_decoder(&source).ok()?;
    let params = rawler::decoders::RawDecodeParams::default();
    decoder
        .preview_image(&source, &params)
        .ok()
        .flatten()
        .or_else(|| decoder.thumbnail_image(&source, &params).ok().flatten())
}

/// No decoder in this build (the `raws` feature is off).
#[cfg(not(feature = "raws"))]
pub fn decoder_preview(_path: &Path) -> Option<image::DynamicImage> {
    None
}

/// A model file by name: in `models` beside the program or in a folder above it (development), or
/// in the app bundle's Resources (macOS).
pub fn find_model(file: &str) -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .take(4)
        .flat_map(|dir| [dir.join("models").join(file), dir.join(file), dir.join("Resources").join("models").join(file)])
        .find(|p| p.is_file())
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn a_phones_copy_is_turned_as_the_file_and_says_so() {
        let folder = std::env::temp_dir().join(format!("develop-copy-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("a.jpg");
        // Lying down in the file, red on the left; orientation 6 stands it up with red on top.
        let lying = image::RgbImage::from_fn(300, 200, |x, _| image::Rgb(if x < 150 { [250, 0, 0] } else { [0, 0, 250] }));
        let info = TiffInfo { orientation: 6, make: Some("Maker".into()), model: Some("M".into()), lens_model: Some("50mm F1.8".into()), focal: Some(50.0), fnumber: Some(1.8), ..Default::default() };
        let mut bytes = Vec::new();
        let mut jpeg = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95);
        image::ImageEncoder::set_exif_metadata(&mut jpeg, copy_exif(&info, 300, 200)).unwrap();
        jpeg.encode_image(&lying).unwrap();
        std::fs::write(&path, bytes).unwrap();
        for (side, size) in [(120, (120, 80)), (2048, (300, 200))] {
            let copy = picture_copy(&path, side).unwrap();
            let says = exif_of_jpeg(&copy).unwrap();
            assert_eq!((says.orientation, says.make.as_deref(), says.model.as_deref(), says.lens_model.as_deref()), (6, Some("Maker"), Some("M"), Some("50mm F1.8")));
            assert_eq!((says.lens_make, says.focal, says.fnumber), (None, Some(50.0), Some(1.8)));
            let picture = image::load_from_memory(&copy).unwrap().to_rgb8();
            assert_eq!(picture.dimensions(), size);
            assert!(picture.get_pixel(5, 40)[0] > 200 && picture.get_pixel(size.0 - 5, 40)[2] > 200);
        }
        let _ = std::fs::remove_dir_all(folder);
    }

    /// A TIFF structure with a camera, a lens and a date.
    fn exif() -> Vec<u8> {
        let text: [(u16, &[u8]); 2] = [(0x9003, b"2026:12:24 18:30:00\0"), (0xA434, b"24mm F2.8\0")];
        let mut t = b"II*\0\x08\0\0\0".to_vec();
        let entry = |t: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: u32| {
            t.extend(tag.to_le_bytes());
            t.extend(kind.to_le_bytes());
            t.extend(count.to_le_bytes());
            t.extend(value.to_le_bytes());
        };
        // Make and model, then the EXIF directory at 50, then the texts at 80.
        t.extend(3u16.to_le_bytes());
        entry(&mut t, 0x010F, 2, 5, 80);
        entry(&mut t, 0x0110, 2, 4, u32::from_le_bytes(*b"One\0"));
        entry(&mut t, 0x8769, 4, 1, 50);
        t.extend([0; 4]);
        t.extend(2u16.to_le_bytes());
        entry(&mut t, text[0].0, 2, text[0].1.len() as u32, 86);
        entry(&mut t, text[1].0, 2, text[1].1.len() as u32, 106);
        t.extend([0; 4]);
        t.extend(b"Acme\0\0");
        t.extend(text[0].1);
        t.extend(text[1].1);
        t
    }

    #[test]
    fn a_heic_says_camera_lens_and_date() {
        let boxed = |kind: &[u8], inside: &[u8]| [&(inside.len() as u32 + 8).to_be_bytes()[..], kind, inside].concat();
        let infe = |id: u8, kind: &[u8]| boxed(b"infe", &[&[2, 0, 0, 0, 0, id, 0, 0], kind, b"\0"].concat());
        let heic = |at: u32| {
            let iinf = boxed(b"iinf", &[&[0, 0, 0, 0, 0, 2][..], &infe(1, b"hvc1"), &infe(7, b"Exif")].concat());
            // Offsets and lengths of four bytes; the picture first, then the EXIF.
            let place = |id: u8, at: u32| [&[0, id, 0, 0, 0, 0, 0, 1][..], &at.to_be_bytes(), &[0, 0, 0, 9]].concat();
            let iloc = boxed(b"iloc", &[&[1, 0, 0, 0, 0x44, 0, 0, 2][..], &place(1, 5), &place(7, at)].concat());
            let meta = boxed(b"meta", &[&[0; 4][..], &iinf, &iloc].concat());
            [boxed(b"ftyp", b"heic\0\0\0\0"), meta, boxed(b"mdat", b"")].concat()
        };
        let at = heic(0).len() as u32;
        let whole = [heic(at), vec![0, 0, 0, 6], b"Exif\0\0".to_vec(), exif()].concat();
        let read = |b: &[u8], ext: &str| shot_of(&mut std::io::Cursor::new(b), ext);
        let i = read(&whole, "heic").unwrap();
        assert_eq!((i.make.as_deref(), i.model.as_deref(), i.lens_model.as_deref(), i.date.as_deref()), (Some("Acme"), Some("One"), Some("24mm F2.8"), Some("2026:12:24 18:30:00")));
        // Cut off anywhere, or something else: nothing, and no crash.
        for n in 0..whole.len() {
            let _ = read(&whole[..n], "heic");
        }
        for n in 0..at as usize {
            let mut b = whole.clone();
            b[n] = 0xFF;
            let _ = read(&b, "heic");
        }
        assert!(read(&exif(), "heic").is_none());
        assert_eq!((real_date("2026:12:24 18:30:00.12".into()).as_deref(), real_date("0000:00:00 00:00:00".into()), real_date("    :  :     :  :  ".into())), (Some("2026:12:24 18:30:00"), None, None));
    }

    #[test]
    fn natural_order_ignores_case_and_reads_numbers() {
        let mut v = vec!["trip 10", "Trip 9", "beach", "Zoo", "2024", "2023"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["2023", "2024", "beach", "Trip 9", "trip 10", "Zoo"]);
    }

    #[cfg(feature = "raws")]
    #[test]
    fn the_raw_formats_are_the_decoders() {
        let mut decoder: Vec<String> = rawler::decoders::supported_extensions().iter().map(|e| e.to_lowercase()).chain(["dng".to_owned()]).collect();
        let mut ours = raw_extensions();
        decoder.sort();
        decoder.dedup();
        ours.sort();
        assert_eq!(ours, decoder);
    }

    #[test]
    fn file_types_ignore_case() {
        assert!(is_supported(Path::new("IMG_1.heic")) && is_supported(Path::new("IMG_1.HEIC")));
        assert!(is_raw(Path::new("a.arw")) && is_raw(Path::new("a.ARW")));
    }
}
