//! Changes someone hadn't saved when the phone closed the app: what going on with them means, and
//! what to say about it. Each app keeps them in its own way.

use crate::phone::{settings_line, EditFile};

/// How to go on with changes that weren't saved.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct UnsavedChanges {
    /// The version to go on with, by name; none for the photo's main edit.
    pub version: Option<String>,
    /// What to tell the person.
    pub line: String,
}

/// `version`: the name of the version the changes were made on, none for the main edit. `base`: the
/// `settings_line` of what was saved there then, none when there was none. `file`: the photo's edit
/// file as it is now, none for a photo of the phone's own or when it can't be had.
#[cfg_attr(feature = "phones", uniffi::export(default(version = None, base = None, file = None)))]
pub fn unsaved_changes(version: Option<String>, base: Option<String>, file: Option<EditFile>) -> UnsavedChanges {
    let kept = version.clone().filter(|name| file.as_ref().is_some_and(|f| f.versions.iter().any(|v| v.name == *name)));
    let mut line = "Your unsaved changes are back".to_owned();
    if version.is_some() && kept.is_none() {
        line += ". The version they were made on is gone, so they're on the main edit";
    } else if let Some(f) = &file {
        let there = match &kept {
            Some(name) => f.versions.iter().find(|v| v.name == *name).map(|v| &v.settings),
            None => f.settings.as_ref(),
        };
        if there.and_then(|s| settings_line(s.clone()).ok()) != base {
            line += ". The edit on your server has changed since";
        }
    }
    UnsavedChanges { version: kept, line }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone::{read_edits, starting_edits, EditVersion, Settings};

    #[test]
    fn going_on_with_unsaved_changes() {
        let set = |exposure: &str| {
            let mut s = read_edits(starting_edits(0.0, true)).unwrap().settings.unwrap();
            s.values.insert("exposure".into(), exposure.into());
            s
        };
        let line = |s: &Settings| settings_line(s.clone()).ok();
        let (main, soft) = (set("0.5"), set("1"));
        let file = EditFile { settings: Some(main.clone()), versions: vec![EditVersion { name: "Soft".into(), time: 1, settings: soft.clone() }], ..Default::default() };
        let go = |version: Option<&str>, base: Option<String>, file: Option<&EditFile>| {
            let u = unsaved_changes(version.map(str::to_owned), base, file.cloned());
            (u.version, u.line)
        };
        let back = "Your unsaved changes are back".to_owned();
        let changed = back.clone() + ". The edit on your server has changed since";
        // A photo of the phone's own.
        assert_eq!(go(None, None, None), (None, back.clone()));
        assert_eq!(go(None, line(&main), Some(&file)), (None, back.clone()));
        assert_eq!(go(Some("Soft"), line(&soft), Some(&file)), (Some("Soft".into()), back.clone()));
        assert_eq!(go(Some("Soft"), line(&main), Some(&file)), (Some("Soft".into()), changed.clone()));
        assert_eq!(go(None, None, Some(&file)), (None, changed));
        assert_eq!(go(Some("Hard"), line(&main), Some(&file)), (None, back.clone() + ". The version they were made on is gone, so they're on the main edit"));
        // Only stars then and now.
        assert_eq!(go(None, None, Some(&EditFile::default())), (None, back));
        // The file writes numbers its own way: the same settings are the same line.
        assert_eq!(line(&set("0.50")), line(&main));
    }
}
