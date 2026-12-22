//! HEIC / HEIF pictures, decoded by the operating system's own codec rather than a bundled
//! one: Windows Imaging Component on Windows (needs Microsoft's "HEIF Image Extensions" and
//! "HEVC Video Extensions", which most Windows 11 PCs have), and the built-in `sips` tool on
//! macOS. Both apply the picture's stored rotation, so no EXIF orientation is applied on top.

use image::ImageDecoder;
use std::path::Path;

#[cfg(windows)]
pub fn decode(path: &Path) -> Result<image::DynamicImage, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat48bppRGB, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
        WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

    let missing = |e: windows::core::Error| {
        format!(
            "Windows could not decode this HEIC file ({}). It needs the \"HEIF Image Extensions\" and \"HEVC Video Extensions\" from the Microsoft Store.",
            e.message()
        )
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: plain COM calls on objects created here; every buffer passed is sized for the
    // call that fills it, and `wide` outlives the call that reads it.
    unsafe {
        // Each thread that decodes must have COM set up; repeating it is harmless.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(missing)?;
        let decoder = factory
            .CreateDecoderFromFilename(PCWSTR(wide.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
            .map_err(missing)?;
        let frame = decoder.GetFrame(0).map_err(missing)?;
        // 16 bits per channel keeps the extra precision of 10-bit HEIC files.
        let converter = factory.CreateFormatConverter().map_err(missing)?;
        converter
            .Initialize(&frame, &GUID_WICPixelFormat48bppRGB, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .map_err(missing)?;
        let (mut width, mut height) = (0u32, 0u32);
        converter.GetSize(&mut width, &mut height).map_err(missing)?;
        if width == 0 || height == 0 || width as u64 * height as u64 > 400_000_000 {
            return Err("The HEIC picture has an unusable size.".into());
        }
        let stride = width * 6;
        let mut bytes = vec![0u8; stride as usize * height as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut bytes).map_err(missing)?;
        let pixels: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        image::ImageBuffer::from_raw(width, height, pixels)
            .map(image::DynamicImage::ImageRgb16)
            .ok_or_else(|| "The HEIC picture could not be read.".to_owned())
    }
}

#[cfg(target_os = "macos")]
pub fn decode(path: &Path) -> Result<image::DynamicImage, String> {
    // `sips` ships with macOS and reads HEIC natively; convert to a temporary PNG and read that.
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let temp = std::env::temp_dir().join(format!("develop-heic-{}-{unique}.png", std::process::id()));
    let output = std::process::Command::new("sips")
        .args(["-s", "format", "png"])
        .arg(path)
        .arg("--out")
        .arg(&temp)
        .output()
        .map_err(|e| format!("Could not run sips to read the HEIC file: {e}"))?;
    let result = if output.status.success() {
        image::open(&temp).map_err(|e| format!("Could not read the converted HEIC picture: {e}"))
    } else {
        Err(format!("macOS could not decode this HEIC file: {}", String::from_utf8_lossy(&output.stderr).trim()))
    };
    let _ = std::fs::remove_file(&temp);
    result
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn decode(_path: &Path) -> Result<image::DynamicImage, String> {
    Err("HEIC pictures are only supported on Windows and macOS.".into())
}

pub fn is_heic(path: &Path) -> bool {
    matches!(crate::files::extension_of(path).as_str(), "heic" | "heif")
}

/// Open any finished picture: HEIC through the system codec, the rest through `image`.
pub fn open_picture(path: &Path) -> Result<image::DynamicImage, String> {
    if is_heic(path) {
        return decode(path);
    }
    let failed = |e: image::ImageError| format!("Could not open the picture: {e}");
    // The header only: how big the picture is once decoded.
    let decoded = image::ImageReader::open(path).map_err(|e| format!("Could not open the picture: {e}"))?.into_decoder().map_err(failed)?.total_bytes();
    let file = std::fs::metadata(path).map_or(0, |m| m.len());
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(memory_for(decoded, file)?);
    let mut reader = image::ImageReader::open(path).map_err(|e| format!("Could not open the picture: {e}"))?;
    reader.limits(limits);
    reader.decode().map_err(failed)
}

/// `open_picture` for previews and thumbnails, which are made many at a time: big pictures take
/// turns, so a folder of them does not fill the memory. (A photo being opened does not wait.)
pub fn open_picture_in_turn(path: &Path) -> Result<image::DynamicImage, String> {
    static BIG: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let big = !is_heic(path) && image::ImageReader::open(path).ok().and_then(|r| r.into_decoder().ok()).is_some_and(|d| d.total_bytes() > TAKES_TURNS);
    let _turn = big.then(|| BIG.lock().unwrap_or_else(|e| e.into_inner()));
    open_picture(path)
}

/// Pictures bigger than this once decoded take turns (see `open_picture_in_turn`).
const TAKES_TURNS: u64 = 128 << 20;
/// What any picture may use while it is decoded, whatever its size.
const ALWAYS_ALLOWED: u64 = 512 << 20;
/// The most a picture file can grow when decoded: the compression TIFF and PNG use cannot pack
/// data tighter than about 1030 to 1.
const MOST_PACKED: u64 = 1100;

/// The memory a picture of `decoded` bytes, in a file of `file` bytes, may use while it is
/// decoded. `image`'s own limit is the same for every picture, and a full-size 16-bit TIFF saved
/// in one piece needs three times its size, so the limit follows the picture. A damaged file
/// that claims a size it cannot hold, or one this computer has no memory for, is refused.
fn memory_for(decoded: u64, file: u64) -> Result<u64, String> {
    let needed = decoded.saturating_mul(3).saturating_add(64 << 20);
    if needed <= ALWAYS_ALLOWED {
        return Ok(ALWAYS_ALLOWED);
    }
    if decoded > file.saturating_mul(MOST_PACKED) {
        return Err("Could not open the picture: the file is damaged (it is too small for the picture size it states).".into());
    }
    // Asked for and given back at once: running out part-way would close Develop.
    let fits = usize::try_from(needed).is_ok_and(|n| Vec::<u8>::new().try_reserve_exact(n).is_ok());
    if !fits {
        return Err("Could not open the picture: there is not enough free memory for a picture this big.".into());
    }
    Ok(needed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An uncompressed 16-bit RGB TIFF in one strip that states `w` x `h`, with `data` bytes of
    /// picture after the header.
    fn tiff(name: &str, w: u32, h: u32, data: u64) -> std::path::PathBuf {
        let mut b: Vec<u8> = b"II\x2a\0\x08\0\0\0".to_vec();
        let entries: [(u16, u16, u32, u32); 10] =
            [(256, 4, 1, w), (257, 4, 1, h), (258, 3, 3, 134), (259, 3, 1, 1), (262, 3, 1, 2), (273, 4, 1, 140), (277, 3, 1, 3), (278, 4, 1, h), (279, 4, 1, (w as u64 * h as u64 * 6).min(u32::MAX as u64) as u32), (284, 3, 1, 1)];
        b.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            b.extend(tag.to_le_bytes());
            b.extend(kind.to_le_bytes());
            b.extend(count.to_le_bytes());
            b.extend(value.to_le_bytes());
        }
        b.extend([0; 4]);
        b.extend([16, 0, 16, 0, 16, 0]);
        assert_eq!(b.len(), 140);
        let path = std::env::temp_dir().join(format!("develop-{}-{name}.tif", std::process::id()));
        std::fs::write(&path, &b).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_len(140 + data).unwrap();
        path
    }

    #[test]
    fn a_big_16_bit_tiff_in_one_piece_opens() {
        let (w, h) = (7000u32, 5000u32);
        let path = tiff("big", w, h, w as u64 * h as u64 * 6);
        let opened = open_picture(&path).map(|p| (p.width(), p.height(), p.color()));
        let in_turn = open_picture_in_turn(&path).map(|p| p.width());
        let _ = std::fs::remove_file(&path);
        assert_eq!(opened, Ok((w, h, image::ColorType::Rgb16)));
        assert_eq!(in_turn, Ok(w));
    }

    #[test]
    fn a_damaged_tiff_is_refused_not_a_crash() {
        for (name, w, h, data) in [("huge", 200_000, 200_000, 1000), ("most", u32::MAX, u32::MAX, 1000), ("cut", 7000, 5000, 1_000_000), ("none", 0, 0, 0)] {
            let path = tiff(name, w, h, data);
            let result = open_picture(&path);
            let _ = std::fs::remove_file(&path);
            assert!(result.is_err(), "{name}");
        }
    }

    #[test]
    fn the_limit_follows_the_picture() {
        assert_eq!(memory_for(1000, 1000), Ok(ALWAYS_ALLOWED));
        assert!(memory_for(250 << 20, 250 << 20).is_ok_and(|m| m >= 750 << 20));
        assert!(memory_for(250 << 20, 100).is_err());
        assert!(memory_for(u64::MAX, u64::MAX).is_err());
    }
}
