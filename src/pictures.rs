//! Pictures for the People view: photo thumbnails and face close-ups, read from the photos'
//! previews on a few background threads, only when they come into view.
//!
//! On a big library on a network drive this is most of the waiting in the People view, so:
//! - what is on screen now is made first: the asks of the newest frame are taken first, top
//!   card first (the order they were drawn in), and asks for cards scrolled past (not drawn for
//!   a moment) are dropped before they are made;
//! - each picture made is kept on this computer (`thumbs/people` in the settings folder), so a
//!   photo is read over the network once, not every time it is shown.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

/// What to make from a photo: its thumbnail, or a close-up of the face in this box (fractions
/// of the picture, x, y, w, h).
#[derive(Clone, PartialEq, Eq, Hash)]
struct Want {
    path: PathBuf,
    /// The face box in thousandths, so it can be a key.
    face: Option<[u16; 4]>,
    /// For a close-up: its size in pixels.
    side: u16,
}

enum State {
    /// Asked for, and when it was last drawn (still wanted).
    Pending(Instant),
    /// Made, on the graphics card, and when it was last drawn.
    Ready(egui::TextureHandle, Instant),
    Failed,
}

/// Asks waiting for a worker, with the frame each was asked in, in the order asked.
#[derive(Default)]
struct Queue {
    waiting: Vec<(u64, Want)>,
    closed: bool,
}

pub struct Pictures {
    map: HashMap<Want, State>,
    queue: Arc<(Mutex<Queue>, Condvar)>,
    done: Receiver<(Want, Option<egui::ColorImage>)>,
    /// Counts frames (`poll` is called once a frame), to tell the asks of each apart.
    frame: u64,
    /// How many are made at once.
    gate: Arc<crate::workers::Gate>,
}

/// Longest side of a thumbnail, and of a face close-up, in pixels.
const THUMB: u32 = 480;
const CLOSE_UP: u32 = 640;
/// A face close-up on a photo card.
const CARD_FACE: u32 = 320;
/// An ask not drawn for this long (its card was scrolled away) is dropped if not started.
const STALE: Duration = Duration::from_millis(400);
/// How many made pictures are kept on the graphics card at most (a thumbnail is about 1 MB
/// there, so about 1 GB: room left for other programs using the card).
const KEEP_ON_CARD: usize = 1000;

impl Drop for Pictures {
    fn drop(&mut self) {
        let (lock, wake) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.closed = true;
        }
        wake.notify_all();
        self.gate.close();
    }
}

impl Pictures {
    pub fn new(ctx: &egui::Context) -> Self {
        let (done_tx, done) = mpsc::channel();
        let queue: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        // As many at once as the drives keep up with, measured (see workers::Gate), below the
        // window's priority.
        let gate = crate::workers::Gate::new("face close-ups");
        for _ in 0..crate::workers::picture_threads() {
            let (queue, done_tx, ctx, gate) = (queue.clone(), done_tx.clone(), ctx.clone(), gate.clone());
            std::thread::spawn(move || {
                crate::workers::lower_priority();
                loop {
                    if !gate.enter() {
                        return;
                    }
                    let waiting;
                    let want = {
                        let (lock, wake) = &*queue;
                        let Ok(mut q) = lock.lock() else { return };
                        loop {
                            if q.closed {
                                return;
                            }
                            if let Some(w) = next(&mut q.waiting) {
                                waiting = !q.waiting.is_empty();
                                break w;
                            }
                            q = match wake.wait(q) {
                                Ok(q) => q,
                                Err(_) => return,
                            };
                        }
                    };
                    let image = std::panic::catch_unwind(|| make(&want)).ok().flatten();
                    gate.leave(true, waiting);
                    if done_tx.send((want, image)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { map: HashMap::new(), queue, done, frame: 0, gate }
    }

    /// Take in pictures finished since the last frame, and drop asks for cards no longer drawn.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        while let Ok((want, image)) = self.done.try_recv() {
            let state = match image {
                Some(image) => State::Ready(ctx.load_texture(format!("people-{}-{:?}-{}", want.path.display(), want.face, want.side), image, egui::TextureOptions::LINEAR), Instant::now()),
                None => State::Failed,
            };
            self.map.insert(want, state);
        }
        let now = Instant::now();
        // Pictures stay on the graphics card while Develop is open (scrolling back is
        // instant), up to a limit: past it, those not drawn for longest are let go (they come
        // back quickly from the copy on this computer).
        let ready = self.map.values().filter(|s| matches!(s, State::Ready(..))).count();
        if ready > KEEP_ON_CARD {
            let mut drawn: Vec<(Instant, Want)> = self.map.iter().filter_map(|(w, s)| match s {
                State::Ready(_, t) => Some((*t, w.clone())),
                _ => None,
            }).collect();
            drawn.sort_by_key(|(t, _)| *t);
            for (_, w) in drawn.into_iter().take(ready - KEEP_ON_CARD * 3 / 4) {
                self.map.remove(&w);
            }
        }
        let stale: Vec<Want> = self.map.iter().filter(|(_, s)| matches!(s, State::Pending(t) if now.duration_since(*t) > STALE)).map(|(w, _)| w.clone()).collect();
        if stale.is_empty() {
            return;
        }
        let Ok(mut q) = self.queue.0.lock() else { return };
        let stale: std::collections::HashSet<Want> = stale.into_iter().collect();
        let mut dropped = Vec::new();
        q.waiting.retain(|(_, w)| {
            let keep = !stale.contains(w);
            if !keep {
                dropped.push(w.clone());
            }
            keep
        });
        drop(q);
        // Not started: forgotten, so it is asked for again if its card comes back (a card still
        // on screen asks again when next drawn: make sure that frame comes).
        for w in &dropped {
            self.map.remove(w);
        }
        if !dropped.is_empty() {
            ctx.request_repaint();
        }
        // Being made already: let it finish.
        for w in stale {
            if let Some(State::Pending(t)) = self.map.get_mut(&w) {
                *t = now;
            }
        }
    }

    fn get(&mut self, want: Want) -> Option<egui::TextureHandle> {
        match self.map.get_mut(&want) {
            Some(State::Ready(t, seen)) => {
                *seen = Instant::now();
                Some(t.clone())
            }
            Some(State::Pending(seen)) => {
                *seen = Instant::now();
                None
            }
            Some(State::Failed) => None,
            None => {
                let (lock, wake) = &*self.queue;
                if let Ok(mut q) = lock.lock() {
                    q.waiting.push((self.frame, want.clone()));
                    wake.notify_one();
                }
                self.map.insert(want, State::Pending(Instant::now()));
                None
            }
        }
    }

    /// A photo's thumbnail (asked for if not made yet).
    pub fn thumb(&mut self, path: &Path) -> Option<egui::TextureHandle> {
        self.get(Want { path: path.to_path_buf(), face: None, side: 0 })
    }

    /// Whether a photo's thumbnail is still being made (asked for if not made yet): for showing
    /// that it is coming rather than an empty card.
    pub fn thumb_pending(&mut self, path: &Path) -> bool {
        let want = Want { path: path.to_path_buf(), face: None, side: 0 };
        let _ = self.get(want.clone());
        matches!(self.map.get(&want), Some(State::Pending(_)))
    }

    /// A close-up of the face in `area` (asked for if not made yet).
    pub fn face(&mut self, path: &Path, area: [f32; 4]) -> Option<egui::TextureHandle> {
        self.face_sized(path, area, CLOSE_UP)
    }

    /// A smaller close-up of the face in `area`, for a photo card.
    pub fn card_face(&mut self, path: &Path, area: [f32; 4]) -> Option<egui::TextureHandle> {
        self.face_sized(path, area, CARD_FACE)
    }

    fn face_sized(&mut self, path: &Path, area: [f32; 4], side: u32) -> Option<egui::TextureHandle> {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 1000.0).round() as u16;
        self.get(Want { path: path.to_path_buf(), face: Some([q(area[0]), q(area[1]), q(area[2]), q(area[3])]), side: side as u16 })
    }
}

/// Where a made picture is kept on this computer: named after the photo (its path, size and
/// time, so an edited or replaced photo gets a new one) and what was made from it.
fn cache_file(want: &Want) -> Option<PathBuf> {
    let meta = std::fs::metadata(&want.path).ok()?;
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let key = format!("{}|{}|{modified}|{:?}|{}", want.path.display(), meta.len(), want.face, want.side);
    for byte in key.bytes() {
        hash = (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    crate::settings::settings_dir().map(|d| d.join("thumbs").join("people").join(format!("{:02x}", hash >> 56)).join(format!("{hash:016x}.jpg")))
}

/// The ask to make next: of the newest frame's asks (what was scrolled to last is on screen
/// now), the first drawn, so the screen fills from the top.
pub fn next<T>(waiting: &mut Vec<(u64, T)>) -> Option<T> {
    let newest = waiting.last()?.0;
    let first = waiting.iter().rposition(|(f, _)| *f != newest).map_or(0, |i| i + 1);
    Some(waiting.remove(first).1)
}

fn make(want: &Want) -> Option<egui::ColorImage> {
    let cache = cache_file(want);
    if let Some(image) = cache.as_deref().and_then(|c| image::open(c).ok()).map(|i| i.to_rgb8()) {
        return Some(egui::ColorImage::from_rgb([image.width() as usize, image.height() as usize], image.as_raw()));
    }
    let picture = match want.face {
        None => crate::filmstrip::preview(&want.path, THUMB)?,
        Some(face) => {
            // Only as big a preview as the close-up needs: the crop is about twice the face, so
            // a face a tenth of the picture wide needs a picture five times the close-up wide.
            // (A full-size preview takes ten times as long to read as the usual one.)
            let out = want.side.max(1) as f32;
            let biggest = (face[2].max(face[3]) as f32 / 1000.0).max(0.001);
            let need = (out / (2.0 * biggest)).ceil().clamp(THUMB as f32, 4000.0) as u32;
            let pic = crate::filmstrip::preview(&want.path, need)?;
            let (w, h) = (pic.width() as f32, pic.height() as f32);
            let [x, y, fw, fh] = face.map(|v| v as f32 / 1000.0);
            // A square around the face with room for hair and chin.
            let side = (fw * w).max(fh * h) * 2.0;
            let (cx, cy) = ((x + fw / 2.0) * w, (y + fh / 2.0) * h);
            let x0 = (cx - side / 2.0).clamp(0.0, (w - 1.0).max(0.0));
            let y0 = (cy - side / 2.0).clamp(0.0, (h - 1.0).max(0.0));
            let s = side.min(w - x0).min(h - y0).max(1.0);
            let crop = image::imageops::crop_imm(&pic, x0 as u32, y0 as u32, s as u32, s as u32).to_image();
            let out = (s as u32).min(want.side as u32).max(1);
            image::imageops::resize(&crop, out, out, image::imageops::FilterType::CatmullRom)
        }
    };
    if let Some(cache) = cache {
        if let Some(dir) = cache.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Written beside, then put in place: a half-written file is never read back.
        let temp = cache.with_extension("tmp");
        let saved = std::fs::File::create(&temp).ok().is_some_and(|f| {
            let mut out = std::io::BufWriter::new(f);
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88).encode_image(&picture).is_ok()
        });
        if !saved || std::fs::rename(&temp, &cache).is_err() {
            let _ = std::fs::remove_file(&temp);
        }
    }
    Some(egui::ColorImage::from_rgb([picture.width() as usize, picture.height() as usize], picture.as_raw()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_screen_fills_from_the_top() {
        // Frame 1 drew cards a, b (then they were scrolled past); frame 2 drew c, d, e.
        let mut waiting = vec![(1, "a"), (1, "b"), (2, "c"), (2, "d"), (2, "e")];
        let order: Vec<&str> = std::iter::from_fn(|| super::next(&mut waiting)).collect();
        assert_eq!(order, ["c", "d", "e", "a", "b"]);
    }
}
