//! Very wide pictures stored in three colours (stitched panoramas saved as DNG). The decoder
//! refuses a picture more than 50 000 values wide or with more than 500 million values, and
//! counts all three colours, so it stops at about 16 600 pixels across. Such a file is read as
//! several narrower ones: groups of its columns of tiles, one after the other.

/// The decoder's own limits, in values (pixels times colours).
const WIDEST: usize = 50_000;
const MOST: usize = 500_000_000;
/// More pixels than this are refused: no computer would open them comfortably.
const MOST_PIXELS: usize = 500_000_000;

const COLOURS: usize = 3;

/// Where one tag of the picture's directory is in the file.
#[derive(Clone, Copy)]
struct Tag {
    at: usize,
    kind: u16,
    count: usize,
}

pub struct Wide {
    pub width: usize,
    pub height: usize,
    /// The part to show: left, top, width, height.
    pub crop: (usize, usize, usize, usize),
    /// Each group of columns: where it starts and how wide it is, in pixels.
    pub parts: Vec<(usize, usize)>,
    big_endian: bool,
    tile: usize,
    across: usize,
    down: usize,
    tags: std::collections::HashMap<u16, Tag>,
}

struct Reader<'a> {
    b: &'a [u8],
    big: bool,
}

impl Reader<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let v = self.b.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.big { u16::from_be_bytes(v) } else { u16::from_le_bytes(v) })
    }
    fn u32(&self, at: usize) -> Option<u32> {
        let v = self.b.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.big { u32::from_be_bytes(v) } else { u32::from_le_bytes(v) })
    }
    /// Where a tag's values are: in the tag itself when they fit.
    fn values(&self, t: Tag) -> Option<usize> {
        let size = match t.kind {
            3 => 2,
            4 => 4,
            5 => 8,
            _ => return None,
        };
        if t.count.checked_mul(size)? <= 4 { Some(t.at + 8) } else { Some(self.u32(t.at + 8)? as usize) }
    }
    fn number(&self, t: Tag, i: usize) -> Option<usize> {
        if i >= t.count {
            return None;
        }
        let at = self.values(t)?;
        match t.kind {
            3 => Some(self.u16(at + i * 2)? as usize),
            4 => Some(self.u32(at + i * 4)? as usize),
            5 => {
                let (n, d) = (self.u32(at + i * 8)?, self.u32(at + i * 8 + 4)?);
                (d > 0).then(|| (n as f64 / d as f64).round() as usize)
            }
            _ => None,
        }
    }
    fn directory(&self, at: usize) -> Option<(std::collections::HashMap<u16, Tag>, usize)> {
        let n = self.u16(at)? as usize;
        let mut tags = std::collections::HashMap::new();
        for i in 0..n {
            let at = at + 2 + i * 12;
            tags.insert(self.u16(at)?, Tag { at, kind: self.u16(at + 2)?, count: self.u32(at + 4)? as usize });
        }
        Some((tags, self.u32(at + 2 + n * 12).unwrap_or(0) as usize))
    }
}

/// How to read this file in parts. None when the decoder can read it whole (nearly every file).
pub fn plan(file: &[u8]) -> Option<Wide> {
    let big = match file.get(..4)? {
        [b'I', b'I', 42, 0] => false,
        [b'M', b'M', 0, 42] => true,
        _ => return None,
    };
    let r = Reader { b: file, big };
    // The directories in the decoder's order: each with those inside it, then the next one.
    let mut waiting = vec![r.u32(4)? as usize];
    let mut seen = std::collections::HashSet::new();
    let tags = loop {
        let at = waiting.pop()?;
        if at == 0 || !seen.insert(at) || seen.len() > 64 {
            continue;
        }
        let Some((tags, next)) = r.directory(at) else { continue };
        let one = |t: u16| tags.get(&t).and_then(|t| r.number(*t, 0));
        if one(254).unwrap_or(0) & 1 == 0 && matches!(one(259), Some(1 | 7 | 8 | 34892 | 52546)) {
            break tags;
        }
        waiting.push(next);
        if let Some(inner) = tags.get(&330) {
            waiting.extend((0..inner.count.min(64)).rev().filter_map(|i| r.number(*inner, i)));
        }
    };
    let one = |t: u16| tags.get(&t).and_then(|t| r.number(*t, 0));
    let (width, height, tile, tall) = (one(256)?, one(257)?, one(322)?, one(323)?);
    if one(277)? != COLOURS || one(262)? != 34892 || width == 0 || height == 0 || tile == 0 || tall == 0 {
        return None;
    }
    let (across, down) = (width.div_ceil(tile), height.div_ceil(tall));
    let values = |columns: usize| columns.saturating_mul(tile).saturating_mul(COLOURS);
    let fits = |columns: usize| values(columns) <= WIDEST && values(columns).saturating_mul(down * tall) <= MOST;
    if fits(across) || down * tall > WIDEST || width.saturating_mul(height) > MOST_PIXELS {
        return None;
    }
    let whole = |t: u16| tags.get(&t).is_some_and(|t| t.kind == 4 && t.count == across * down && r.values(*t).and_then(|at| file.get(at..at + t.count * 4)).is_some());
    if !whole(324) || !whole(325) {
        return None;
    }
    let columns = (1..=across).take_while(|&n| fits(n)).last()?;
    let parts = (0..across).step_by(columns).map(|c| (c * tile, (columns * tile).min(width - c * tile))).collect();
    // The area to show, as the DNG says: inside the active area when there is one.
    let two = |t: u16, i: usize| tags.get(&t).and_then(|t| r.number(*t, i));
    let (left, top) = (two(50829, 1).unwrap_or(0) + two(50719, 0).unwrap_or(0), two(50829, 0).unwrap_or(0) + two(50719, 1).unwrap_or(0));
    let crop = match (two(50720, 0), two(50720, 1)) {
        (Some(w), Some(h)) if w >= 8 && h >= 8 && left + w <= width && top + h <= height => (left, top, w, h),
        _ => (0, 0, width, height),
    };
    Some(Wide { width, height, crop, parts, big_endian: big, tile, across, down, tags })
}

impl Wide {
    /// The file with only part `i` of the picture in it.
    pub fn part(&self, file: &[u8], i: usize) -> Vec<u8> {
        let mut out = file.to_vec();
        let (x, width) = self.parts[i];
        let (first, columns) = (x / self.tile, width.div_ceil(self.tile));
        let r = Reader { b: file, big: self.big_endian };
        let put = |out: &mut Vec<u8>, at: usize, v: u32| out[at..at + 4].copy_from_slice(&if self.big_endian { v.to_be_bytes() } else { v.to_le_bytes() });
        for t in [324, 325] {
            let tag = self.tags[&t];
            let list: Vec<u32> = (0..self.down).flat_map(|y| (first..first + columns).map(move |c| y * self.across + c)).map(|n| r.number(tag, n).unwrap_or(0) as u32).collect();
            // One value is kept in the tag itself.
            let at = if list.len() == 1 { tag.at + 8 } else { r.values(tag).unwrap_or(tag.at + 8) };
            put(&mut out, tag.at + 4, list.len() as u32);
            for (n, v) in list.into_iter().enumerate() {
                put(&mut out, at + n * 4, v);
            }
        }
        let tag = self.tags[&256];
        if tag.kind == 3 {
            let v = width as u16;
            out[tag.at + 8..tag.at + 10].copy_from_slice(&if self.big_endian { v.to_be_bytes() } else { v.to_le_bytes() });
        } else {
            put(&mut out, tag.at + 8, width as u32);
        }
        // The areas to show are for the whole picture: hidden from the decoder (as tags nobody uses).
        for (n, t) in [50719u16, 50720, 50829].into_iter().enumerate() {
            if let Some(tag) = self.tags.get(&t) {
                let v = 65000 + n as u16;
                out[tag.at..tag.at + 2].copy_from_slice(&if self.big_endian { v.to_be_bytes() } else { v.to_le_bytes() });
            }
        }
        out
    }

    /// About the most memory opening it takes, in bytes: the picture in 32-bit colour, and the
    /// part being read.
    pub fn memory(&self) -> u64 {
        let widest = self.parts.iter().map(|p| p.1).max().unwrap_or(0);
        (self.width * self.height * 12 * 3 / 2 + widest * self.height * 6 * 2) as u64
    }
}

/// The memory a program can still use here, where the system tells (Linux, and the limit of the
/// container it runs in).
pub fn free_memory() -> Option<u64> {
    let read = |p: &str| std::fs::read_to_string(p).ok();
    let number = |p: &str| read(p)?.trim().parse::<u64>().ok();
    let machine = read("/proc/meminfo")?.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.trim().trim_end_matches("kB").trim().parse::<u64>().ok())? * 1024;
    let room = |limit: &str, used: &str| Some(number(limit)?.saturating_sub(number(used)?));
    let container = room("/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory.current").or_else(|| room("/sys/fs/cgroup/memory/memory.limit_in_bytes", "/sys/fs/cgroup/memory/memory.usage_in_bytes"));
    Some(container.map_or(machine, |c| c.min(machine)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DNG of `across` x `down` uncompressed tiles of 16 x 16, three colours, each value its
    /// own column number plus the row.
    fn dng(width: usize, height: usize) -> Vec<u8> {
        let (across, down) = (width.div_ceil(16), height.div_ceil(16));
        let n = across * down;
        let tags: Vec<(u16, u16, u32, u32)> = vec![(254, 4, 1, 0), (256, 4, 1, width as u32), (257, 4, 1, height as u32), (259, 3, 1, 1), (262, 3, 1, 34892), (277, 3, 1, 3), (322, 4, 1, 16), (323, 4, 1, 16), (324, 4, n as u32, 0), (325, 4, n as u32, 0)];
        let lists = 8 + 2 + tags.len() * 12 + 4;
        let mut out = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
        out.extend((tags.len() as u16).to_le_bytes());
        for (t, k, c, v) in tags {
            let v = match t {
                324 => lists as u32,
                325 => (lists + n * 4) as u32,
                _ => v,
            };
            out.extend(t.to_le_bytes());
            out.extend(k.to_le_bytes());
            out.extend(c.to_le_bytes());
            out.extend(v.to_le_bytes());
        }
        out.extend([0; 4]);
        out.extend((0..n as u32).flat_map(|i| i.to_le_bytes()));
        out.extend((0..n as u32).flat_map(|i| (i + 7).to_le_bytes()));
        out
    }

    #[test]
    fn an_ordinary_picture_is_left_to_the_decoder() {
        assert!(plan(&dng(9000, 40)).is_none());
        assert!(plan(b"not a picture").is_none());
        assert!(plan(&dng(9000, 40)[..60]).is_none());
    }

    #[test]
    fn a_very_wide_one_is_read_in_parts_that_cover_it() {
        let file = dng(17001, 40);
        let w = plan(&file).unwrap();
        assert_eq!((w.width, w.height, w.crop), (17001, 40, (0, 0, 17001, 40)));
        assert_eq!(w.parts.len(), 2);
        assert_eq!(w.parts.iter().map(|p| p.1).sum::<usize>(), 17001);
        assert_eq!(w.parts[1].0, w.parts[0].1);
        let second = w.part(&file, 1);
        assert_eq!(second.len(), file.len());
        let r = Reader { b: &second, big: false };
        let (tags, _) = r.directory(8).unwrap();
        assert_eq!(r.number(tags[&256], 0), Some(w.parts[1].1));
        // Its first tile, and the first one of its second row.
        let (first, columns) = (w.parts[1].0 / 16, w.parts[1].1.div_ceil(16));
        assert_eq!(r.number(tags[&324], 0), Some(first));
        assert_eq!(r.number(tags[&324], columns), Some(w.across + first));
        assert_eq!(r.number(tags[&325], columns), Some(w.across + first + 7));
        assert_eq!(tags[&324].count, columns * 3);
    }
}
