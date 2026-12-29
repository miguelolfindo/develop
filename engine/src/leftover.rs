//! Fills no edit uses any more: a removal was undone, or its photo deleted. Nothing deletes a fill at
//! that moment, since another computer, a phone or an undo may still want it. A look through the
//! edit files every so often does, once a fill has gone unused for a while. (Were one needed after
//! all, it would be made again from the edit, see `remove`.)

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

/// How long a fill has to go unused before it is deleted, and how often to look. In seconds.
pub const UNUSED_FOR: u64 = 30 * 86_400;
pub const EVERY: u64 = 7 * 86_400;

/// The note of when was last looked, and since when which fills are unused.
const NOTE: &str = "unused.txt";
const HEADER: &str = "Develop unused fills 1";

/// Delete the fills in `fills` that no edit file under `edits` has named for long enough. Does
/// nothing when it isn't time yet. How many went. When any folder or edit file can't be read, or
/// there are none, nothing is taken for unused: better a leftover than a fill gone too soon.
pub fn clear(fills: &Path, edits: &Path, now: u64) -> Result<usize, String> {
    let said = |what: &Path, e: std::io::Error| format!("{}: {e}", what.display());
    let mut there: HashSet<String> = HashSet::new();
    for e in std::fs::read_dir(fills).map_err(|e| said(fills, e))? {
        let file = e.map_err(|e| said(fills, e))?.file_name().to_string_lossy().into_owned();
        if let Some(name) = file.strip_suffix(".fill").filter(|n| crate::removals::is_name(n)) {
            there.insert(name.to_owned());
        }
    }
    if there.is_empty() {
        return Ok(0);
    }
    let note = fills.join(NOTE);
    let (checked, mut unused) = match std::fs::read_to_string(&note) {
        Ok(text) => read_note(&text, now),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (0, BTreeMap::new()),
        Err(e) => return Err(said(&note, e)),
    };
    if now < checked + EVERY {
        return Ok(0);
    }
    let mut left = there.clone();
    let looked = look(edits, &mut left).and_then(|n| if n > 0 { Ok(()) } else { Err(format!("no edit files in {}", edits.display())) });
    let mut gone = 0;
    if looked.is_ok() {
        // Used again, or gone already: forgotten.
        unused.retain(|name, _| left.contains(name));
        for name in left {
            let since = *unused.entry(name.clone()).or_insert(now);
            if now - since >= UNUSED_FOR && std::fs::remove_file(crate::remove::file(fills, &name)).is_ok() {
                unused.remove(&name);
                gone += 1;
            }
        }
    }
    // (Also after a look that failed: a big library isn't gone through again at every start.)
    let mut text = format!("{HEADER}\nchecked\t{now}\n");
    unused.iter().for_each(|(name, since)| text += &format!("{name}\t{since}\n"));
    let part = fills.join(format!("{NOTE}.{}.part", std::process::id()));
    std::fs::write(&part, text).and_then(|_| std::fs::rename(&part, &note)).map_err(|e| said(&note, e))?;
    looked.map(|_| gone)
}

/// (A time still to come, from a clock that was wrong, counts as now.)
fn read_note(text: &str, now: u64) -> (u64, BTreeMap<String, u64>) {
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) {
        return Default::default();
    }
    let mut unused: BTreeMap<String, u64> = lines.filter_map(|l| l.split_once('\t')).filter_map(|(n, t)| Some((n.to_owned(), t.parse::<u64>().ok()?.min(now)))).collect();
    (unused.remove("checked").unwrap_or(0), unused)
}

/// Take the names that the edit files in `dir` and the folders in it mention out of `left`. How
/// many edit files there are.
fn look(dir: &Path, left: &mut HashSet<String>) -> Result<usize, String> {
    let said = |what: &Path, e: std::io::Error| format!("{}: {e}", what.display());
    let (mut folders, mut found) = (vec![dir.to_path_buf()], 0);
    while let Some(folder) = folders.pop() {
        for e in std::fs::read_dir(&folder).map_err(|e| said(&folder, e))? {
            let e = e.map_err(|e| said(&folder, e))?;
            let (name, path) = (e.file_name().to_string_lossy().into_owned(), e.path());
            if e.file_type().map_err(|e| said(&path, e))?.is_dir() {
                if !crate::folders::left_out(&name) {
                    folders.push(path);
                }
            } else if name.contains(".dvlp") {
                // Whatever version of Develop wrote it: a name anywhere in it counts.
                let bytes = std::fs::read(&path).map_err(|e| said(&path, e))?;
                let text = String::from_utf8_lossy(&bytes);
                found += 1;
                if text.contains("removed") {
                    left.retain(|name| !text.contains(name.as_str()));
                }
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remove::{file, FOLDER};

    #[test]
    fn a_fill_goes_only_after_no_edit_used_it_for_a_while() {
        let top = std::env::temp_dir().join(format!("develop-leftover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let (fills, photos) = (top.join(FOLDER), top.join("2025").join("07"));
        std::fs::create_dir_all(&fills).unwrap();
        std::fs::create_dir_all(&photos).unwrap();
        for name in ["aa11", "bb22", "cc33"] {
            std::fs::write(file(&fills, name), name).unwrap();
        }
        std::fs::write(fills.join("mine.txt"), "x").unwrap();
        let there = || ["aa11", "bb22", "cc33"].map(|n| file(&fills, n).is_file());
        let edit = photos.join("a.ARW.dvlp");
        let start = 1_800_000_000;

        // No edit files at all: more likely a drive that isn't there than a library without edits.
        assert!(clear(&fills, &top, start).is_err());
        let one = start + EVERY;
        std::fs::write(&edit, "removed\t\t0,aa11,|0,0.05,0.5,0.5\nremoved\tWarm\t1,,bb22|0,0.05,0.5,0.5\n").unwrap();
        assert_eq!(clear(&fills, &top, one), Ok(0));
        // Named in a version only is used; the third is unused from now on.
        assert_eq!(clear(&fills, &top, one + UNUSED_FOR - 1), Ok(0));
        assert_eq!(there(), [true; 3]);
        // Not time to look yet.
        assert_eq!(clear(&fills, &top, one + UNUSED_FOR), Ok(0));
        assert_eq!(there(), [true; 3]);

        // Used again in between (by an edit the server set aside): the time starts over.
        let two = one + UNUSED_FOR + EVERY;
        let other = photos.join("b.ARW.dvlp.before-1");
        std::fs::write(&other, "removed\t\t0,cc33,|0,0.05,0.5,0.5\n").unwrap();
        assert_eq!(clear(&fills, &top, two), Ok(0));
        std::fs::remove_file(&other).unwrap();
        assert_eq!(clear(&fills, &top, two + EVERY), Ok(0));
        assert_eq!(there(), [true; 3]);

        // Long enough, but an edit file can't be read (here a link to nowhere).
        let three = two + EVERY + UNUSED_FOR;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(top.join("nowhere"), &other).unwrap();
            assert!(clear(&fills, &top, three).is_err());
            assert_eq!(there(), [true; 3]);
            std::fs::remove_file(&other).unwrap();
        }
        assert_eq!(clear(&fills, &top, three + EVERY), Ok(1));
        assert_eq!(there(), [true, true, false]);
        assert!(fills.join("mine.txt").is_file() && edit.is_file());

        // The edit goes back to nothing: both go, after the same while.
        std::fs::write(&edit, "settings\t\n").unwrap();
        let four = three + 2 * EVERY;
        assert_eq!(clear(&fills, &top, four), Ok(0));
        assert_eq!(clear(&fills, &top, four + UNUSED_FOR), Ok(2));
        assert_eq!(there(), [false; 3]);
        std::fs::remove_dir_all(&top).unwrap();
    }
}
