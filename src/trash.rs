//! Deleting photos: they go to the system's Recycle Bin (the Trash on a Mac), never away for good,
//! with the files that belong to them (Develop's edits, and an .xmp no other photo uses), so
//! they can be put back from there.

use std::path::{Path, PathBuf};

/// The photo and the files that go with it.
pub fn files_of(photo: &Path) -> Vec<PathBuf> {
    let mut out = vec![photo.to_path_buf()];
    let sidecar = crate::settings::sidecar_path(photo);
    if sidecar.is_file() {
        out.push(sidecar);
    }
    let (Some(dir), Some(name)) = (photo.parent(), photo.file_name().map(|n| n.to_string_lossy().into_owned())) else { return out };
    // DSC01234.ARW.xmp is this photo's; DSC01234.xmp only when no other photo is named DSC01234.
    let own = dir.join(format!("{name}.xmp"));
    if own.is_file() {
        out.push(own);
    }
    let base = name.split('.').next().unwrap_or(&name).to_owned();
    let shared = dir.join(format!("{base}.xmp"));
    if shared.is_file() {
        let others = std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n != name && n.split('.').next() == Some(base.as_str()) && develop_engine::files::is_supported(&e.path())
        });
        if !others {
            out.push(shared);
        }
    }
    out
}

/// Move these files to the Recycle Bin or Trash. Windows asks first when a folder has no Recycle
/// Bin (a folder on another computer, for example), since there they would be gone for good.
pub fn to_trash(files: &[PathBuf]) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    if develop_engine::apart::on() {
        return Err(crate::store::LEFT_ALONE.into());
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
        // The names one after another, each ended by a nul, and one more nul at the end.
        let mut from: Vec<u16> = Vec::new();
        for f in files {
            from.extend(f.display().to_string().replace('/', "\\").encode_utf16());
            from.push(0);
        }
        from.push(0);
        let mut op = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: windows::core::PCWSTR(from.as_ptr()),
            fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_WANTNUKEWARNING.0) as u16,
            ..Default::default()
        };
        let code = unsafe { SHFileOperationW(&mut op) };
        if code != 0 {
            return Err(format!("Windows could not move them to the Recycle Bin (error {code})."));
        }
        if op.fAnyOperationsAborted.as_bool() {
            return Err("Canceled: nothing more was deleted.".into());
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        // Finder's own delete, so Put Back works.
        let list: Vec<String> = files.iter().map(|f| format!("POSIX file \"{}\"", f.display().to_string().replace('\\', "\\\\").replace('"', "\\\""))).collect();
        let script = format!("tell application \"Finder\" to delete {{{}}}", list.join(", "));
        let ok = std::process::Command::new("osascript").arg("-e").arg(script).output().map(|o| o.status.success()).unwrap_or(false);
        if ok {
            Ok(())
        } else {
            Err("The Finder could not move them to the Trash.".into())
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let ok = std::process::Command::new("gio").arg("trash").args(files).status().map(|s| s.success()).unwrap_or(false);
        if ok {
            Ok(())
        } else {
            Err("Could not move them to the Trash.".into())
        }
    }
}

/// The word for the bin on this system.
pub const BIN: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_takes_its_edits_and_own_xmp_but_not_a_shared_one() {
        let dir = std::env::temp_dir().join(format!("develop-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["A.ARW", "A.ARW.dvlp", "A.ARW.xmp", "A.JPG", "A.xmp", "B.ARW", "B.xmp"] {
            std::fs::write(dir.join(n), "x").unwrap();
        }
        let names = |p: &str| -> Vec<String> { files_of(&dir.join(p)).iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect() };
        assert_eq!(names("A.ARW"), ["A.ARW", "A.ARW.dvlp", "A.ARW.xmp"]);
        assert_eq!(names("B.ARW"), ["B.ARW", "B.xmp"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
