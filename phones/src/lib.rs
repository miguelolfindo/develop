//! Drawing for Develop's phone apps: the desktop's engine (the same shader, profiles, lens
//! corrections, healing and masks) behind calls UniFFI makes for Kotlin and Swift, so a photo looks
//! the same on every device. The app shows the pixels and handles touch; everything that decides
//! how a photo looks or where its crop may go is here.
//!
//! The app makes one `Drawing`, opens photos with it and calls each photo's `set_edits` when a
//! slider moves and `draw` when the screen needs it. Every call may take a while (opening the most),
//! so make them off the main thread; a photo does one thing at a time.
//!
//! Areas and points: the *frame* is the picture as shown, turned and straightened, with 0..1 across
//! and down the whole picture (before cropping). The *picture* is the same before straightening and
//! perspective. See README.md.

use std::io::Read;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use develop_core::phone::{self, Settings};
use develop_engine::pipeline::ImageRenderer;
use develop_engine::render::{Gpu, Photo};
use develop_engine::{crop, lens, raw, transform, wgpu};

mod details;
mod auto;
mod heal;
mod masks;
pub use auto::{auto_looks, auto_looks_version, look_in, AutoChoice, AutoLook, LookOn, Looked};
pub use details::{picture_print, read_photo_details, PhotoDetails, PhotoFile};
pub use heal::{change_spot, new_spot_look, remove_spot, spot_looks, spot_sizes, AddedSpot, SpotLook, SpotOutline, SpotSizes, Touch, TouchedSpot};
pub use masks::*;

uniffi::setup_scaffolding!("develop_phones");
// The edit file's calls (develop-core) are in this library too.
develop_core::uniffi_reexport_scaffolding!();

/// What went wrong opening or drawing a photo.
#[derive(Clone, Debug, PartialEq, uniffi::Error)]
pub enum DrawError {
    /// This phone's graphics can't run the drawing.
    NoGraphics { reason: String },
    /// The photo can't be read.
    BadPhoto { reason: String },
    /// A setting that isn't one or can't hold its value (see `write_edits`).
    BadSettings { reason: String },
    /// The drawing itself failed (out of memory, or the graphics were lost). Make a new `Drawing`
    /// and open the photo again.
    Failed { reason: String },
}

impl std::fmt::Display for DrawError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DrawError::NoGraphics { reason } => write!(f, "This phone's graphics can't draw photos: {reason}"),
            DrawError::BadPhoto { reason } => write!(f, "The photo can't be opened: {reason}"),
            DrawError::BadSettings { reason } | DrawError::Failed { reason } => f.write_str(reason),
        }
    }
}

impl std::error::Error for DrawError {}

/// A size in pixels.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// A part of the frame: its left, top, right and bottom edges. 0, 0, 1, 1 is the whole picture; an
/// area may reach outside it.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Area {
    fn rect(self) -> crop::Rect {
        [self.left, self.top, self.right, self.bottom]
    }

    /// As the renderer takes it: x, y, width, height.
    fn region(self) -> [f32; 4] {
        [self.left, self.top, self.right - self.left, self.bottom - self.top]
    }
}

impl From<crop::Rect> for Area {
    fn from([left, top, right, bottom]: crop::Rect) -> Self {
        Self { left, top, right, bottom }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// A line drawn along something that should be upright or level, on the *picture*.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct GuideLine {
    pub from: Point,
    pub to: Point,
}

/// A drawn picture: red, green, blue and alpha, 8 bits each (sRGB), row by row from the top. Alpha is
/// 0 where there is no picture and 255 where there is.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Drawn {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A JPEG, HEIC, PNG or TIFF the phone's own decoder has opened.
#[derive(Clone, Debug, uniffi::Record)]
pub struct Picture {
    /// The file's name, with its extension.
    pub name: String,
    /// Red, green, blue and alpha, 8 bits each (sRGB), row by row. As the file stores the picture:
    /// turn off the decoder's own turning, and give `quarter_turns` instead (a crop is kept on the
    /// picture as stored, so the computer and the phone must agree on it).
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The size of the picture in the file, when `rgba` is a smaller copy; else the same as `width`
    /// and `height`.
    pub full_width: u32,
    pub full_height: u32,
    /// Quarter turns to the right that stand it upright: 0 for EXIF orientation 1, 1 for 6, 2 for 3
    /// and 3 for 8.
    pub quarter_turns: u8,
    /// From the picture's EXIF, for its lens profile; empty or 0 when not known.
    pub make: String,
    pub model: String,
    pub lens_make: String,
    pub lens_model: String,
    pub focal_length: f32,
    pub f_number: f32,
}

/// What an opened photo is like, whatever its edit.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PhotoInfo {
    /// The Temperature it opens at (`"temp"` in its settings; 0 there means this).
    pub as_shot_kelvin: f32,
    /// How the camera was held: `"turns"` for a photo that opens upright (255 there means this).
    pub quarter_turns: u8,
    /// The lens profile that fits it, if there is one.
    pub lens: Option<String>,
    /// The size of the original photo as its file stores it (not turned), which may be bigger than
    /// what is opened here: what 100% zoom means.
    pub full_size: Size,
}

/// How often each brightness (0 to 255) occurs in the finished picture, for each colour.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Histogram {
    pub red: Vec<u32>,
    pub green: Vec<u32>,
    pub blue: Vec<u32>,
}

/// What Upright may change.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum UprightMode {
    /// A balanced correction, held back where it would be strong.
    Auto,
    /// Only the angle.
    Level,
    /// The angle and Vertical.
    Vertical,
    /// The angle, Vertical and Horizontal.
    Full,
}

/// What Upright found: put these in `"angle"` and the first two numbers of `"transform"`.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct Upright {
    pub angle: f32,
    pub vertical: f32,
    pub horizontal: f32,
}

/// The lens profiles, read once.
fn lenses() -> &'static lens::Database {
    static LENSES: OnceLock<lens::Database> = OnceLock::new();
    LENSES.get_or_init(|| {
        let mut pack = Vec::new();
        let packed: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/lensfun.pack"));
        if flate2::read::ZlibDecoder::new(packed).read_to_end(&mut pack).is_err() {
            pack.clear();
        }
        let mut files = Vec::new();
        let mut rest = &pack[..];
        while let Some((name, text)) = next_file(&mut rest) {
            files.push((name, text));
        }
        lens::Database::from_files(files)
    })
}

/// The next file of the lens profiles' pack (see build.rs).
fn next_file<'a>(rest: &mut &'a [u8]) -> Option<(&'a str, &'a str)> {
    let mut take = |n: usize| {
        let (part, after) = rest.split_at_checked(n)?;
        *rest = after;
        Some(part)
    };
    let mut length = || take(4).and_then(|b| b.try_into().ok()).map(|b| u32::from_le_bytes(b) as usize);
    let (name, text) = (length()?, length()?);
    Some((std::str::from_utf8(take(name)?).ok()?, std::str::from_utf8(take(text)?).ok()?))
}

/// Run `work` with plenty of stack. An app calls from threads that have little (half a megabyte on an
/// iPhone), while a graphics driver may need several to compile the drawing code, on the first
/// drawing too. Starting a thread costs far less than drawing.
fn with_room<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        let thread = std::thread::Builder::new().name("develop drawing".into()).stack_size(32 << 20).spawn_scoped(s, work).expect("no room for a thread");
        thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The phone's graphics, ready to draw: make one and keep it. Making it takes a moment.
#[derive(uniffi::Object)]
pub struct Drawing {
    gpu: Arc<Gpu>,
    /// Holds the compiled drawing code each photo's renderer shares.
    first: ImageRenderer,
}

#[uniffi::export]
impl Drawing {
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, DrawError> {
        with_room(|| {
            let gpu = Gpu::new(false).map_err(|reason| DrawError::NoGraphics { reason })?;
            let first = ImageRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
            let drawing = Self { gpu: Arc::new(gpu), first };
            // Some drivers prepare the code only when something is drawn, which would hold up the
            // first photo instead: draw a small grey one now.
            let grey = raw::Picture { name: "grey.png".into(), rgba: vec![128; 16 * 16 * 4], width: 16, height: 16, full_width: 16, full_height: 16, quarter_turns: 0, exif: lens::Exif::default() };
            let grey = raw::from_picture(grey, drawing.gpu.max_texture()).and_then(|image| drawing.open("grey.png", image, None).map_err(|e| e.to_string())).map_err(failed)?;
            grey.finished(None)?;
            grey.finished(Some(8))?;
            Ok(Arc::new(drawing))
        })
    }

    /// The graphics chip and how it is used, for a report when something is wrong.
    pub fn graphics(&self) -> String {
        self.gpu.name.clone()
    }

    /// Open a raw's working copy, as the server sends it. `name` is the raw's file name; `settings`
    /// its edit (none: as it opens).
    pub fn open_working_copy(&self, name: String, copy: Vec<u8>, settings: Option<Settings>) -> Result<Arc<DrawnPhoto>, DrawError> {
        with_room(|| {
            let image = raw::from_working_copy(std::path::Path::new(&name), &copy, self.gpu.max_texture()).map_err(|reason| DrawError::BadPhoto { reason })?;
            self.open(&name, image, settings)
        })
    }

    /// Open a finished picture.
    pub fn open_picture(&self, picture: Picture, settings: Option<Settings>) -> Result<Arc<DrawnPhoto>, DrawError> {
        let name = picture.name.clone();
        let exif = lens::Exif { make: picture.make, model: picture.model, lens_make: picture.lens_make, lens_model: picture.lens_model, focal: picture.focal_length, fnumber: picture.f_number };
        let picture = raw::Picture {
            name: picture.name,
            rgba: picture.rgba,
            width: picture.width,
            height: picture.height,
            full_width: picture.full_width,
            full_height: picture.full_height,
            quarter_turns: picture.quarter_turns,
            exif,
        };
        with_room(|| {
            let image = raw::from_picture(picture, self.gpu.max_texture()).map_err(|reason| DrawError::BadPhoto { reason })?;
            self.open(&name, image, settings)
        })
    }
}

impl Drawing {
    fn open(&self, name: &str, image: raw::DecodedImage, settings: Option<Settings>) -> Result<Arc<DrawnPhoto>, DrawError> {
        let saved = settings.as_ref().map(read).transpose()?;
        let quarter_turns = image.quarter_turns;
        let full_size = Size { width: image.full_width, height: image.full_height };
        let renderer = self.first.another(&self.gpu.device, &self.gpu.queue);
        let photo = Photo::from_image(&self.gpu, renderer, lenses(), std::path::Path::new(name), image, saved.as_ref(), 0.0).map_err(failed)?;
        Ok(Arc::new(DrawnPhoto { gpu: self.gpu.clone(), quarter_turns, full_size, photo: Mutex::new(photo) }))
    }
}

fn read(settings: &Settings) -> Result<develop_core::dvlp::Saved, DrawError> {
    phone::saved(settings).map_err(|e| DrawError::BadSettings { reason: e.to_string() })
}

fn failed(reason: String) -> DrawError {
    DrawError::Failed { reason }
}

/// A photo opened with its edit. It keeps the picture in graphics memory: let go of it (Kotlin:
/// `close()` or `destroy()`) when it is no longer shown.
#[derive(uniffi::Object)]
pub struct DrawnPhoto {
    gpu: Arc<Gpu>,
    quarter_turns: u8,
    full_size: Size,
    photo: Mutex<Photo<'static>>,
}

impl DrawnPhoto {
    fn finished(&self, long_side: Option<u32>) -> Result<Drawn, DrawError> {
        let mut photo = self.photo();
        // The red mask is for the screen.
        let shown = photo.shown_mask.take();
        let drawn = self.finished_of(&mut photo, long_side);
        photo.shown_mask = shown;
        drawn
    }

    fn finished_of(&self, photo: &mut Photo<'static>, long_side: Option<u32>) -> Result<Drawn, DrawError> {
        let (w, h) = photo.output_size();
        if let Some(long) = long_side.filter(|&l| l < w.max(h)) {
            let s = long.max(1) as f32 / w.max(h) as f32;
            let (width, height) = (((w as f32 * s).round() as u32).max(1), ((h as f32 * s).round() as u32).max(1));
            let area = Area::from(photo.crop_display());
            let rgba = photo.render_view(&self.gpu, area.region(), width, height, true).map_err(failed)?;
            return Ok(Drawn { width, height, rgba });
        }
        let (rgb, width, height) = photo.render_full(&self.gpu).map_err(failed)?;
        let level = |v: u16| ((v as u32 * 255 + 32767) / 65535) as u8;
        let rgba = rgb.chunks_exact(3).flat_map(|p| [level(p[0]), level(p[1]), level(p[2]), 255]).collect();
        Ok(Drawn { width, height, rgba })
    }

    fn photo(&self) -> MutexGuard<'_, Photo<'static>> {
        // A call that failed half-way leaves nothing the next `set_edits` doesn't put right.
        self.photo.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[uniffi::export]
impl DrawnPhoto {
    pub fn info(&self) -> PhotoInfo {
        let photo = self.photo();
        PhotoInfo { as_shot_kelvin: photo.color.as_shot_kelvin, quarter_turns: self.quarter_turns, lens: photo.lens_name().map(str::to_owned), full_size: self.full_size }
    }

    /// Give the photo these settings; the next `draw` shows them. While a slider is dragged, use
    /// `draw_moving`.
    pub fn set_edits(&self, settings: Settings) -> Result<(), DrawError> {
        let saved = read(&settings)?;
        with_room(|| self.photo().set_edit(&self.gpu, Some(&saved), 0.0).map_err(failed))
    }

    /// Draw `area` of the frame at `width` x `height` pixels, for the screen. The area can be any
    /// part at any zoom; give it the shape of the pixels asked for (see `frame_shape`) or the
    /// picture is stretched. `cropped`: show only what the crop keeps, as normal; without it, all of
    /// the picture (for the crop screen).
    pub fn draw(&self, area: Area, width: u32, height: u32, cropped: bool) -> Result<Drawn, DrawError> {
        let rgba = with_room(|| self.photo().render_view(&self.gpu, area.region(), width, height, cropped).map_err(failed))?;
        Ok(Drawn { width, height, rgba })
    }

    /// `set_edits` and `draw` in one, for while a slider is being dragged: quicker, because the phone
    /// waits for its graphics once instead of twice. The brightness the photo is judged by is that of
    /// the step before, so when the slider comes to rest, call `set_edits` and `draw` for the exact
    /// picture.
    pub fn draw_moving(&self, settings: Settings, area: Area, width: u32, height: u32, cropped: bool) -> Result<Drawn, DrawError> {
        let saved = read(&settings)?;
        let rgba = with_room(|| self.photo().render_moving(&self.gpu, Some(&saved), area.region(), width, height, cropped).map_err(failed))?;
        Ok(Drawn { width, height, rgba })
    }

    /// `draw`, of the photo as it was before its edit but turned, cropped and straightened alike, to
    /// compare with.
    pub fn draw_before(&self, area: Area, width: u32, height: u32, cropped: bool) -> Result<Drawn, DrawError> {
        let rgba = with_room(|| self.photo().render_before(&self.gpu, area.region(), width, height, cropped).map_err(failed))?;
        Ok(Drawn { width, height, rgba })
    }

    /// The finished photo (cropped), at most `long_side` pixels on its long side: for sharing a copy
    /// or for a small picture. None: every pixel this photo has.
    pub fn draw_finished(&self, long_side: Option<u32>) -> Result<Drawn, DrawError> {
        with_room(|| self.finished(long_side))
    }

    /// The finished photo's size at every pixel this photo has.
    pub fn finished_size(&self) -> Size {
        let (width, height) = self.photo().output_size();
        Size { width, height }
    }

    /// The finished photo's histogram, from a small drawing of it.
    pub fn histogram(&self) -> Result<Histogram, DrawError> {
        let small = self.draw_finished(Some(512))?;
        let mut counts = [vec![0u32; 256], vec![0u32; 256], vec![0u32; 256]];
        for p in small.rgba.chunks_exact(4).filter(|p| p[3] > 0) {
            for (count, &v) in counts.iter_mut().zip(p) {
                count[v as usize] += 1;
            }
        }
        let [red, green, blue] = counts;
        Ok(Histogram { red, green, blue })
    }

    /// The whole picture's width / height as shown (turned, before cropping).
    pub fn frame_shape(&self) -> f32 {
        self.photo().geometry().aspect
    }

    /// The crop on the frame, fitted inside the picture when it is straightened or its perspective is
    /// corrected.
    pub fn crop(&self) -> Area {
        self.photo().crop_display().into()
    }

    /// `area` as the `"crop"` setting.
    pub fn crop_setting(&self, area: Area) -> String {
        crop::to_stored(self.photo().edit.quarter_turns, area.rect()).map(|v| v.to_string()).join(",")
    }

    /// Whether all of `area` shows picture (no empty corners), so it can be the crop.
    pub fn crop_fits(&self, area: Area) -> bool {
        self.photo().geometry().inside(area.rect())
    }

    /// `area` moved and made smaller, in its own shape, until it fits.
    pub fn fit_crop(&self, area: Area) -> Area {
        self.photo().geometry().constrain(area.rect()).into()
    }

    /// As far from the crop `from` towards `wanted` as fits: where a drag stops at the edge.
    pub fn move_crop(&self, from: Area, wanted: Area) -> Area {
        self.photo().geometry().toward(from.rect(), wanted.rect()).into()
    }

    /// Where a point of the frame lies on the picture before straightening and perspective, on which
    /// guide lines are kept.
    pub fn frame_to_picture(&self, point: Point) -> Point {
        let [x, y] = self.photo().map().frame_to_picture([point.x, point.y]);
        Point { x, y }
    }

    /// `frame_to_picture`, back.
    pub fn picture_to_frame(&self, point: Point) -> Point {
        let [x, y] = self.photo().map().picture_to_frame([point.x, point.y]);
        Point { x, y }
    }

    /// Straighten the photo by its own lines. None: it has none to go by.
    pub fn upright(&self, mode: UprightMode) -> Option<Upright> {
        let mode = match mode {
            UprightMode::Auto => transform::Upright::Auto,
            UprightMode::Level => transform::Upright::Level,
            UprightMode::Vertical => transform::Upright::Vertical,
            UprightMode::Full => transform::Upright::Full,
        };
        with_room(|| self.photo().upright(mode, Vec::new()).map(rounded))
    }

    /// Straighten the photo by lines drawn on it (`GuideLine`). None: no lines.
    pub fn upright_by_lines(&self, lines: Vec<GuideLine>) -> Option<Upright> {
        if lines.is_empty() {
            return None;
        }
        let lines = lines.iter().map(|l| transform::Line { a: [l.from.x, l.from.y], b: [l.to.x, l.to.y], weight: 1.0 }).collect();
        self.photo().upright(transform::Upright::Guided, lines).map(rounded)
    }
}

/// As the desktop keeps them.
fn rounded((vertical, horizontal, angle): (f32, f32, f32)) -> Upright {
    Upright { angle: (angle * 100.0).round() / 100.0, vertical: (vertical * 10.0).round() / 10.0, horizontal: (horizontal * 10.0).round() / 10.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lens_profiles_are_in_the_library() {
        let db = lenses();
        assert!(db.problems.is_empty(), "{:?}", db.problems);
        let folder = std::fs::read_dir("../lensfun").map_or(0, |d| d.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "xml")).count());
        assert_eq!(db.files, folder);
    }

    #[test]
    fn a_damaged_pack_ends_quietly() {
        let mut rest: &[u8] = &[4, 0, 0, 0, 9, 0, 0, 0, b'a'];
        assert!(next_file(&mut rest).is_none());
        assert!(next_file(&mut &b""[..]).is_none());
    }

    /// Skipped on a computer without usable graphics.
    #[test]
    fn a_picture_opens_draws_and_crops() {
        // From a thread as small as a phone's.
        std::thread::Builder::new().stack_size(512 << 10).spawn(open_draw_and_crop).unwrap().join().unwrap();
    }

    fn open_draw_and_crop() {
        let Ok(drawing) = Drawing::new() else { return };
        let (width, height) = (300u32, 200u32);
        let rgba: Vec<u8> = (0..height).flat_map(|y| (0..width).flat_map(move |x| [(x * 255 / width) as u8, (y * 255 / height) as u8, 90, 255])).collect();
        let picture = |rgba| Picture { name: "a.jpg".into(), rgba, width, height, full_width: 1200, full_height: 800, quarter_turns: 1, make: String::new(), model: String::new(), lens_make: String::new(), lens_model: String::new(), focal_length: 0.0, f_number: 0.0 };
        assert!(matches!(drawing.open_picture(picture(vec![0; 7]), None), Err(DrawError::BadPhoto { .. })));
        assert!(matches!(drawing.open_working_copy("a.arw".into(), b"nonsense".to_vec(), None), Err(DrawError::BadPhoto { .. })));
        let photo = drawing.open_picture(picture(rgba), None).unwrap();
        // Turned upright, and drawn as it is.
        assert_eq!(photo.finished_size(), Size { width: 200, height: 300 });
        let plain = photo.draw_finished(None).unwrap();
        assert_eq!((plain.width, plain.height, plain.rgba.len()), (200, 300, 200 * 300 * 4));
        let edit = |changes: &[(&str, &str)]| {
            let mut s = phone::read_edits(phone::starting_edits(0.0, true)).unwrap().settings.unwrap();
            s.values.extend(changes.iter().map(|(k, v)| (k.to_string(), v.to_string())));
            s
        };
        // The same edit gives the same picture whatever was drawn in between.
        photo.set_edits(edit(&[("exposure", "1"), ("highlights", "-80"), ("angle", "8")])).unwrap();
        assert_ne!(photo.draw_finished(None).unwrap().rgba, plain.rgba);
        let c = photo.crop();
        assert!(c.left > 0.0 && photo.crop_fits(c) && !photo.crop_fits(Area { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 }));
        photo.set_edits(edit(&[])).unwrap();
        assert_eq!(photo.draw_finished(None).unwrap().rgba, plain.rgba);
        // A dragged slider: after the last step, the picture is the same as if it had never moved.
        let whole = Area { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 };
        let last = edit(&[("exposure", "0.8"), ("highlights", "-80"), ("shadows", "60")]);
        photo.set_edits(last.clone()).unwrap();
        let exact = photo.draw(whole, 200, 300, true).unwrap();
        for exposure in ["-2", "0.1", "0.8"] {
            let mut step = last.clone();
            step.values.insert("exposure".into(), exposure.into());
            photo.draw_moving(step, whole, 200, 300, true).unwrap();
        }
        photo.set_edits(last).unwrap();
        assert_eq!(photo.draw(whole, 200, 300, true).unwrap(), exact);
        photo.set_edits(edit(&[])).unwrap();
        assert_eq!(photo.draw_finished(None).unwrap().rgba, plain.rgba);
        // A crop chosen on the frame comes back as chosen, whatever the turns.
        let chosen = Area { left: 0.1, top: 0.2, right: 0.6, bottom: 0.9 };
        photo.set_edits(edit(&[("crop", &photo.crop_setting(chosen))])).unwrap();
        let back = photo.crop();
        assert!([back.left - 0.1, back.top - 0.2, back.right - 0.6, back.bottom - 0.9].iter().all(|d| d.abs() < 1e-5), "{back:?}");
        // Outside the crop nothing shows, unless the whole picture is asked for.
        let whole = Area { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 };
        assert_eq!(photo.draw(whole, 20, 30, true).unwrap().rgba[3], 0);
        assert_eq!(photo.draw(whole, 20, 30, false).unwrap().rgba[3], 255);
        let bad = Settings { values: [("exposuer".to_string(), "1".to_string())].into(), newer: Vec::new() };
        assert!(matches!(photo.set_edits(bad), Err(DrawError::BadSettings { .. })));
        assert_eq!(photo.histogram().unwrap().red.iter().sum::<u32>(), 100 * 210);
    }

    /// Skipped on a computer without usable graphics.
    #[test]
    fn a_tap_mends_a_speck() {
        let Ok(drawing) = Drawing::new() else { return };
        // A smooth picture with one dark speck, taken with the camera on its side.
        let (width, height) = (600u32, 400u32);
        let speck = |x: u32, y: u32| (x as f32 - 200.0).hypot(y as f32 - 120.0) < 5.0;
        let rgba: Vec<u8> = (0..height).flat_map(|y| (0..width).flat_map(move |x| if speck(x, y) { [10, 10, 10, 255] } else { [(90 + x / 10) as u8, (100 + y / 10) as u8, 120, 255] })).collect();
        let picture = Picture { name: "a.jpg".into(), rgba, width, height, full_width: width, full_height: height, quarter_turns: 1, make: String::new(), model: String::new(), lens_make: String::new(), lens_model: String::new(), focal_length: 0.0, f_number: 0.0 };
        let photo = drawing.open_picture(picture, None).unwrap();
        let edit = |changes: &[(&str, &str)]| {
            let mut s = phone::read_edits(phone::starting_edits(0.0, true)).unwrap().settings.unwrap();
            s.values.extend(changes.iter().map(|(k, v)| (k.to_string(), v.to_string())));
            s
        };
        // Also straightened, and with perspective.
        for more in [&[][..], &[("angle", "6"), ("transform", "20,-10,0,100,0,0")][..]] {
            photo.set_edits(edit(more)).unwrap();
            // Where the speck is on the frame: the darkest place.
            let whole = Area { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 };
            let size = photo.photo().map().aspect();
            let (w, h) = (400u32, (400.0 * size) as u32);
            let level = |d: &Drawn, i: usize| if d.rgba[i * 4 + 3] == 255 { d.rgba[i * 4] } else { 255 };
            let before = photo.draw(whole, w, h, false).unwrap();
            let dark = (0..(w * h) as usize).filter(|&i| level(&before, i) < 40).collect::<Vec<_>>();
            assert!(!dark.is_empty());
            let middle = dark[dark.len() / 2];
            let at = Point { x: ((middle as u32 % w) as f32 + 0.5) / w as f32, y: ((middle as u32 / w) as f32 + 0.5) / h as f32 };
            let look = SpotLook { size: 0.03, ..new_spot_look() };
            assert_eq!(photo.add_spot(String::new(), vec![Point { x: -0.2, y: 0.5 }], look), AddedSpot::Outside);
            assert_eq!(photo.add_spot(String::new(), vec![], look), AddedSpot::Outside);
            let AddedSpot::Added { spots: added, index: 0 } = photo.add_spot(String::new(), vec![at], look) else { panic!() };
            assert_eq!(spot_looks(added.clone()).len(), 1);
            let with = |spots: &str| edit(&[more, &[("spots", spots)][..]].concat());
            photo.set_edits(with(&added)).unwrap();
            let after = photo.draw(whole, w, h, false).unwrap();
            assert!(dark.iter().all(|&i| level(&after, i) > 80), "the speck is gone");
            // The outline goes around it.
            let edges = photo.spot_outlines(added.clone());
            let ring = &edges[0].target;
            let mid = ring.iter().fold([0.0, 0.0], |m, p| [m[0] + p.x / ring.len() as f32, m[1] + p.y / ring.len() as f32]);
            assert!((mid[0] - at.x).abs() < 0.01 && (mid[1] - at.y).abs() < 0.01, "{mid:?} {at:?}");
            // A finger beside it finds it; one far away doesn't.
            // (On the side away from the place it copies from.)
            let from = &edges[0].source;
            let away = if from.iter().map(|p| p.y).sum::<f32>() / from.len() as f32 > at.y { -1.0 } else { 1.0 };
            let near = Point { x: at.x, y: at.y + away * 0.06 };
            let on = photo.touch(added.clone(), Some(0), near, 0.05).drag.unwrap();
            assert_eq!(on, TouchedSpot { index: 0, source: false });
            assert_eq!(photo.touch(added.clone(), Some(0), near, 0.0), Touch { drag: None, tap: None });
            // Dragged away and back in small steps: exactly as it was, and drawn as it was.
            for step in [0.05, 0.1, 0.0] {
                let moved = photo.move_spot(added.clone(), on, at, Point { y: at.y + step, ..at });
                assert_eq!(moved == added, step == 0.0);
                photo.draw_moving(with(&moved), whole, w, h, false).unwrap();
            }
            photo.set_edits(with(&added)).unwrap();
            assert_eq!(photo.draw(whole, w, h, false).unwrap(), after);
            // Taken away again: as before.
            assert_eq!(remove_spot(added.clone(), 0), "");
            photo.set_edits(with("")).unwrap();
            assert_eq!(photo.draw(whole, w, h, false).unwrap(), before);
            // Strokes, up to as many as a photo can have.
            let line = |i: usize| (0..200).map(|k| Point { x: 0.3 + k as f32 * 0.002, y: 0.15 + i as f32 * 0.011 }).collect::<Vec<_>>();
            let thin = SpotLook { size: spot_sizes().smallest, ..look };
            assert!(photo.stroke_outline(line(0), thin.size).len() > 20);
            let mut list = String::new();
            let mut n = 0;
            let full = loop {
                match photo.add_spot(list.clone(), line(n), thin) {
                    AddedSpot::Added { spots, index } => {
                        assert_eq!(index as usize, n);
                        (list, n) = (spots, n + 1);
                        photo.set_edits(with(&list)).unwrap();
                    }
                    other => break other,
                }
            };
            assert!(n > 5 && n <= 64 && matches!(&full, AddedSpot::Full { line } if !line.is_empty()), "{n} {full:?}");
            // With the first taken away the others move up, and are drawn as in a photo opened with them.
            let fewer = remove_spot(list, 0);
            photo.set_edits(with(&fewer)).unwrap();
            let moved_up = photo.draw(whole, w, h, false).unwrap();
            photo.set_edits(with("")).unwrap();
            photo.set_edits(with(&fewer)).unwrap();
            assert_eq!(photo.draw(whole, w, h, false).unwrap(), moved_up);
        }
        let one = change_spot("0.5,0.5,0.6,0.5,0.01,0.5,1,0".into(), 0, SpotLook { size: 9.0, feather: f32::NAN, opacity: 0.5, clone: true });
        assert_eq!(spot_looks(one), [SpotLook { size: spot_sizes().biggest, feather: 0.5, opacity: 0.5, clone: true }]);
        assert_eq!(change_spot("".into(), 3, new_spot_look()), "");
    }
}
