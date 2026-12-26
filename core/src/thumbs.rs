//! Small thumbnails, many in one piece: the file a Develop server packs a folder's thumbnails in,
//! and its answer when an app asks for a screenful at once. Both are the same bytes, so there is
//! one reader for the server, the desktop app and the phones.
//!
//! `DVTHUMB1`, then records one after another:
//!
//! | bytes | what |
//! |---|---|
//! | 1 | kind: 1 a picture (JPEG), 2 still being made (ask again), 3 none can be made |
//! | 2 | length of the name, in bytes |
//! | 4 | length of the picture, in bytes (0 without one) |
//! | 8 | stamp: which state of the photo the thumbnail was made from |
//! | 4 | check: FNV-1a (32 bits) of the 15 bytes above, the name and the picture |
//! | … | the name (UTF-8), then the picture |
//!
//! Numbers are little-endian. In a packed file a later record of the same name replaces an
//! earlier one, so it only ever grows at its end; a record cut short there (the power went out)
//! is left out, with everything before it kept. Kinds a newer server adds are skipped.

/// The first bytes, with the version of the format.
pub const MAGIC: [u8; 8] = *b"DVTHUMB1";
/// The part of a record before its name.
const HEAD: usize = 19;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "phones", derive(uniffi::Enum))]
pub enum ThumbnailState {
    /// The picture is here.
    Ready,
    /// The server is still making it: ask again.
    Later,
    /// The server can't make one for this photo: don't ask again until the photo changes.
    Unavailable,
}

/// One record. `at` is where its picture starts in the bytes read.
#[derive(Clone, Debug, PartialEq)]
pub struct Record<'a> {
    pub state: ThumbnailState,
    pub stamp: u64,
    pub name: &'a str,
    pub at: usize,
    pub picture: &'a [u8],
}

fn check(parts: [&[u8]; 3]) -> u32 {
    parts.iter().flat_map(|p| p.iter()).fold(0x811c9dc5, |h, b| (h ^ *b as u32).wrapping_mul(0x01000193))
}

/// Add a record to `out`. False (and nothing added) when the name or picture is too long.
pub fn put(out: &mut Vec<u8>, state: ThumbnailState, stamp: u64, name: &str, picture: &[u8]) -> bool {
    let (Ok(name_len), Ok(len)) = (u16::try_from(name.len()), u32::try_from(picture.len())) else { return false };
    let mut head = Vec::with_capacity(HEAD);
    head.push(match state {
        ThumbnailState::Ready => 1,
        ThumbnailState::Later => 2,
        ThumbnailState::Unavailable => 3,
    });
    head.extend(name_len.to_le_bytes());
    head.extend(len.to_le_bytes());
    head.extend(stamp.to_le_bytes());
    let sum = check([&head, name.as_bytes(), picture]);
    head.extend(sum.to_le_bytes());
    out.extend(head);
    out.extend(name.as_bytes());
    out.extend(picture);
    true
}

/// The records in `bytes`, and how many of the bytes are whole records (the rest was cut short).
/// None when these are not packed thumbnails of a version this reads.
pub fn read(bytes: &[u8]) -> Option<(Vec<Record<'_>>, usize)> {
    if !bytes.starts_with(&MAGIC) {
        return None;
    }
    let mut out = Vec::new();
    let mut at = MAGIC.len();
    while let Some(head) = bytes.get(at..).and_then(|b| b.get(..HEAD)) {
        let name_len = u16::from_le_bytes([head[1], head[2]]) as usize;
        let len = u32::from_le_bytes([head[3], head[4], head[5], head[6]]) as usize;
        let stamp = u64::from_le_bytes([head[7], head[8], head[9], head[10], head[11], head[12], head[13], head[14]]);
        let sum = u32::from_le_bytes([head[15], head[16], head[17], head[18]]);
        let rest = &bytes[at + HEAD..];
        let Some(body) = name_len.checked_add(len).and_then(|n| rest.get(..n)) else { break };
        let (name, picture) = body.split_at(name_len);
        if check([&head[..15], name, picture]) != sum {
            break;
        }
        let start = at + HEAD + name_len;
        at = start + len;
        let state = match head[0] {
            1 => ThumbnailState::Ready,
            2 => ThumbnailState::Later,
            3 => ThumbnailState::Unavailable,
            _ => continue,
        };
        let Ok(name) = std::str::from_utf8(name) else { continue };
        out.push(Record { state, stamp, name, at: start, picture });
    }
    Some((out, at))
}

/// A thumbnail in a server's answer, for the phone apps.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct Thumbnail {
    /// The photo, as it was asked for.
    pub path: String,
    pub state: ThumbnailState,
    /// The JPEG; empty unless `state` is ready.
    pub picture: Vec<u8>,
}

/// The bytes are not a server's thumbnails, or are of a newer kind than this version reads.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Error))]
pub enum ThumbnailsError {
    NotThumbnails,
}

impl std::fmt::Display for ThumbnailsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "These are not thumbnails this version can read")
    }
}

impl std::error::Error for ThumbnailsError {}

/// Whether a phone makes its own thumbnail of a photo on the server when the server has none
/// (`Unavailable`, or no `/v1/thumb`): true for HEIC, which every phone opens and not every server
/// does. It is made from the photo itself (`/v1/copy`), wherever the photo is shown: in folders,
/// folder covers, search results and lists. (Computers with Develop send the server pictures of
/// these, so it has one before long.)
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn phone_makes_thumbnail(path: String) -> bool {
    path.rsplit_once('.').is_some_and(|(_, end)| ["heic", "heif"].iter().any(|h| end.eq_ignore_ascii_case(h)))
}

/// A few colours of a photo, to show until its thumbnail comes.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct TinyPreview {
    pub width: u32,
    pub height: u32,
    /// Row by row, four bytes for each pixel: red, green, blue, and 255.
    pub pixels: Vec<u8>,
}

/// Read a photo's `tiny` in the server's answer to `/v1/list`: `6x4:`, then each pixel's red, green
/// and blue in hexadecimal. None for anything else (a newer kind, say): show the plain card.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn read_tiny_preview(tiny: String) -> Option<TinyPreview> {
    let (size, colours) = tiny.split_once(':')?;
    let (w, h) = size.split_once('x')?;
    let side = |s: &str| s.parse::<u32>().ok().filter(|n| (1..=64).contains(n));
    let (width, height) = (side(w)?, side(h)?);
    if colours.len() != (width * height * 6) as usize || !colours.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&colours[at..at + 2], 16).ok();
    let pixels = (0..colours.len()).step_by(6).map(|at| Some([byte(at)?, byte(at + 2)?, byte(at + 4)?, 255])).collect::<Option<Vec<_>>>()?.concat();
    Some(TinyPreview { width, height, pixels })
}

/// The thumbnails in a server's answer to `POST /v1/thumbs`. Ones cut short (the connection
/// dropped) are left out: ask for those again.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn read_thumbnails(answer: Vec<u8>) -> Result<Vec<Thumbnail>, ThumbnailsError> {
    let (records, _) = read(&answer).ok_or(ThumbnailsError::NotThumbnails)?;
    Ok(records.into_iter().map(|r| Thumbnail { path: r.name.to_owned(), state: r.state, picture: r.picture.to_vec() }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_previews() {
        let t = read_tiny_preview("2x1:cad0db0000FF".into()).unwrap();
        assert_eq!((t.width, t.height, t.pixels), (2, 1, vec![0xca, 0xd0, 0xdb, 255, 0, 0, 0xff, 255]));
        for bad in ["", "2x1", "2x1:cad0db", "0x0:", "2x1:cad0db0000fg", "2x1:cad0db0000+f", "999x999:00", "x:", "2x1x3:00", "1x1:éééééé", "1x1:ééé"] {
            assert_eq!(read_tiny_preview(bad.into()), None, "{bad}");
        }
    }

    fn sample() -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        assert!(put(&mut b, ThumbnailState::Ready, 7, "Trip/é 1.ARW", b"jpeg one"));
        assert!(put(&mut b, ThumbnailState::Later, 0, "Trip/2.ARW", b""));
        assert!(put(&mut b, ThumbnailState::Unavailable, u64::MAX, "Trip/3.ARW", b""));
        b
    }

    #[test]
    fn what_is_written_reads_back() {
        let b = sample();
        let (r, whole) = read(&b).unwrap();
        assert_eq!(whole, b.len());
        assert_eq!((r[0].name, r[0].stamp, r[0].picture), ("Trip/é 1.ARW", 7, &b"jpeg one"[..]));
        assert_eq!(&b[r[0].at..r[0].at + 8], b"jpeg one");
        assert_eq!((r[1].state, r[2].state, r[2].stamp), (ThumbnailState::Later, ThumbnailState::Unavailable, u64::MAX));
        assert_eq!(read_thumbnails(b).unwrap().len(), 3);
        assert_eq!(["p/a.HEIC", "p/b.heif", "p/c.jpg", "heic"].map(|p| phone_makes_thumbnail(p.into())), [true, true, false, false]);
        assert_eq!(read_thumbnails(b"<html>".to_vec()), Err(ThumbnailsError::NotThumbnails));
        assert!(!put(&mut Vec::new(), ThumbnailState::Ready, 0, &"x".repeat(70_000), b""));
    }

    #[test]
    fn cut_short_keeps_what_is_whole() {
        let b = sample();
        let mut seen = 0;
        for n in MAGIC.len()..b.len() {
            let (r, whole) = read(&b[..n]).unwrap();
            assert!(whole <= n && r.len() >= seen && r.len() < 3);
            seen = r.len();
        }
        assert_eq!(seen, 2);
    }

    #[test]
    fn kinds_added_later_are_skipped() {
        let mut b = MAGIC.to_vec();
        put(&mut b, ThumbnailState::Ready, 1, "a", b"x");
        let head: Vec<u8> = [&[9u8][..], &1u16.to_le_bytes(), &2u32.to_le_bytes(), &5u64.to_le_bytes()].concat();
        let sum = check([&head, b"b", b"yy"]);
        b.extend([&head[..], &sum.to_le_bytes(), b"byy"].concat());
        put(&mut b, ThumbnailState::Ready, 1, "c", b"z");
        assert_eq!(read(&b).unwrap().0.iter().map(|r| r.name).collect::<Vec<_>>(), ["a", "c"]);
    }

    #[test]
    fn damaged_bytes_never_crash() {
        let good = sample();
        let mut seed = 1u64;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for _ in 0..20_000 {
            let mut b = good.clone();
            for _ in 0..1 + next(6) {
                let i = next(b.len());
                b[i] = next(256) as u8;
            }
            b.truncate(next(b.len() + 1));
            if let Some((_, whole)) = read(&b) {
                assert!(whole <= b.len());
            }
        }
    }
}
