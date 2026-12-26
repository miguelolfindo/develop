//! What Develop's phone apps call: a photo's edit file read into settings by name and written
//! back, the file a photo starts with, an edit made on a phone taken in, and the temperature
//! scale for pictures. With the `phones` feature, UniFFI makes the same calls for Kotlin and
//! Swift from this one definition; without it, this is plain Rust.
//!
//! Settings go by the names of the `named` line (see `dvlp::NAMED` and docs/dvlp-v2.md), and a
//! value is text exactly as the file holds it, so nothing is lost or rounded on the way through.
//! Anything wrong comes back as an `EditsError`.

use std::collections::HashMap;

use crate::color;
use crate::dvlp::{self, Saved, FIELDS, NAMED};

/// What went wrong reading or writing an edit file.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Error))]
pub enum EditsError {
    /// The text is not a Develop edit file of a kind this version reads, or it is damaged. Never
    /// write over such a file: what is in it would be lost.
    NotAnEditFile,
    /// A setting name this version doesn't have.
    UnknownSetting { name: String },
    /// A value that setting can't hold.
    BadValue { name: String, value: String },
}

impl std::fmt::Display for EditsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditsError::NotAnEditFile => write!(f, "This is not a Develop edit file this version can read"),
            EditsError::UnknownSetting { name } => write!(f, "There is no setting called \"{name}\""),
            EditsError::BadValue { name, value } => write!(f, "The setting \"{name}\" can't be \"{value}\""),
        }
    }
}

impl std::error::Error for EditsError {}

/// A photo's settings by name.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct Settings {
    /// Every setting, as text (`"exposure"` -> `"0.7"`; several numbers are joined with commas,
    /// as in `"crop"` -> `"0,0,1,1"`). When writing, a name left out gets its starting value.
    pub values: HashMap<String, String>,
    /// Settings a newer Develop added that this version has no names for. Hand them back as
    /// they are, so they are kept.
    pub newer: Vec<String>,
}

/// A saved version of the edit.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct EditVersion {
    pub name: String,
    /// When it was saved, in seconds since 1970.
    pub time: i64,
    pub settings: Settings,
}

/// The phone an edit came from (written by the computer when it takes the edit in).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct FromPhone {
    pub name: String,
    /// When it was saved there, in seconds since 1970.
    pub time: i64,
}

/// Everything in a photo's edit file.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct EditFile {
    /// None for a photo that only has stars, keywords and the like.
    pub settings: Option<Settings>,
    /// Stars, 0 to 5. Change them with `set_stars`.
    pub rating: i32,
    /// Someone took the stars off (`set_stars` with 0), which the computer then does too. With
    /// 0 stars and this false, the file says nothing about stars and the computer keeps its own.
    #[cfg_attr(feature = "phones", uniffi(default = false))]
    pub stars_cleared: bool,
    /// When a person gave the stars, in seconds since 1970, so the newest count when they were
    /// changed in two places. `set_stars` keeps it; hand it back as it is. None when not known.
    #[cfg_attr(feature = "phones", uniffi(default = None))]
    pub rated: Option<i64>,
    /// How many of the stars Quick rating gave. Set it to 0 when someone sets the stars
    /// themselves; `counted` stays.
    pub quick_stars: i32,
    /// The Quick rating checks that have counted for this photo.
    pub counted: Vec<String>,
    pub keywords: Vec<String>,
    pub people: Vec<String>,
    /// In the file's order.
    pub versions: Vec<EditVersion>,
    /// The name of the version shown for the photo.
    pub star: Option<String>,
    pub phone: Option<FromPhone>,
    /// Lines this version has no place for above. Hand them back as they are, so they are kept.
    pub other: Vec<String>,
}

fn seconds(time: u64) -> i64 {
    i64::try_from(time).unwrap_or(i64::MAX)
}

/// The fields of a settings line past the ones this version knows.
fn newer_fields(fields: &str) -> Vec<String> {
    fields.trim_end_matches('\r').split('\t').skip(FIELDS).map(str::to_owned).collect()
}

fn by_name(saved: &Saved, newer: Vec<String>) -> Settings {
    let fields = dvlp::saved_fields(saved);
    let parts: Vec<&str> = fields.split('\t').collect();
    let values = NAMED.iter().filter_map(|&(key, start, count)| Some((key.to_owned(), parts.get(start..start + count)?.join(",")))).collect();
    Settings { values, newer }
}

/// Whether `value` is something the setting `name` (made of `count` numbers) can hold. The file
/// reader itself is lenient (it puts a starting value in place of what it can't read), which
/// would hide a mistake in an app.
fn holds(name: &str, count: usize, value: &str) -> bool {
    let numbers = |n: usize| {
        let parts: Vec<&str> = value.split(',').collect();
        parts.len() == n && parts.iter().all(|p| p.parse::<f32>().is_ok_and(f32::is_finite))
    };
    let items = |separator: char| value.split(separator).filter(|i| !i.trim().is_empty()).count();
    // A tab or a line break would end the field; anything else can come out of a file, so it can
    // go back in.
    if value.contains(['\t', '\n']) {
        return false;
    }
    match name {
        "profile" | "lens_profile" => true,
        "denoise" | "mono" => matches!(value, "0" | "1"),
        "turns" => value.parse::<u8>().is_ok(),
        "spots" => crate::spots::from_field(value).len() == items(';').min(crate::spots::MAX_SPOTS),
        "masks" => crate::masks::from_field(value).len() == items(';').min(crate::masks::MAX_MASKS),
        "curve" => items(';') >= 2 && crate::tone::curve_from_field(value).len() == items(';'),
        "regions" => numbers(4),
        "hsl" => numbers(24),
        "mono_mix" => numbers(8),
        "transform" => numbers(6),
        "crop" => numbers(4) && crate::tone::numbers_from_field::<4>(value, f32::MIN, f32::MAX).chunks(2).collect::<Vec<_>>().windows(2).all(|c| c[1][0] > c[0][0] && c[1][1] > c[0][1]),
        _ => numbers(count),
    }
}

/// The settings line's fields for `settings`, checked.
fn to_fields(settings: &Settings) -> Result<String, EditsError> {
    let mut named = Vec::new();
    for (name, value) in &settings.values {
        let Some(&(_, _, count)) = NAMED.iter().find(|(k, _, _)| k == name) else {
            return Err(EditsError::UnknownSetting { name: name.clone() });
        };
        if !holds(name, count, value) {
            return Err(EditsError::BadValue { name: name.clone(), value: value.clone() });
        }
        named.push(format!("{name}={value}"));
    }
    let saved = dvlp::parse_named(&named.join("\t")).0.unwrap_or_else(|| dvlp::starting(color::KELVIN_DEFAULT, false));
    let mut fields = dvlp::saved_fields(&saved);
    for field in &settings.newer {
        fields.push('\t');
        fields.push_str(&one_line(field));
    }
    Ok(fields)
}

/// `settings` as the engine takes them, checked (for drawing the photo; see the `phones` crate).
pub fn saved(settings: &Settings) -> Result<Saved, EditsError> {
    dvlp::parse_line(&format!("photo\t{}", to_fields(settings)?)).map(|(_, saved)| saved).ok_or(EditsError::NotAnEditFile)
}

/// `saved` by name: `settings` with what the engine changed in it.
pub fn settings(saved: &Saved, newer: Vec<String>) -> Settings {
    by_name(saved, newer)
}

/// Text that stays within its place in the file.
fn one_line(text: &str) -> String {
    text.replace(['\t', '\n', '\r'], " ")
}

fn check_readable(text: &str) -> Result<(), EditsError> {
    match text.lines().next().map(str::trim_end) {
        Some(dvlp::SIDECAR_HEADER | dvlp::SIDECAR_HEADER_V2) if !dvlp::unreadable(text) => Ok(()),
        _ => Err(EditsError::NotAnEditFile),
    }
}

/// Read a photo's edit file (version 1 or 2).
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn read_edits(text: String) -> Result<EditFile, EditsError> {
    check_readable(&text)?;
    let side = dvlp::parse_sidecar(&text);
    // The fields a newer Develop added, which `parse_sidecar` leaves out. It keeps the versions
    // whose fields it can read, in order, and so does this.
    let newer = text.lines().filter_map(|l| l.strip_prefix("settings\t")).last().map(newer_fields).unwrap_or_default();
    let version_fields = text
        .lines()
        .filter_map(|l| l.strip_prefix("version\t")?.splitn(3, '\t').nth(2))
        .filter(|fields| dvlp::parse_line(&format!("photo\t{fields}")).is_some());
    Ok(EditFile {
        settings: side.saved.as_ref().map(|s| by_name(s, newer)),
        rating: side.rating.into(),
        stars_cleared: side.stars_cleared,
        rated: side.stars_time().map(seconds),
        quick_stars: side.checks.stars.into(),
        counted: side.checks.counted,
        keywords: side.keywords,
        people: side.people,
        versions: side.versions.iter().zip(version_fields).map(|(v, fields)| EditVersion { name: v.name.clone(), time: seconds(v.time), settings: by_name(&v.saved, newer_fields(fields)) }).collect(),
        star: side.star,
        phone: side.phone.map(|(name, time)| FromPhone { name, time: seconds(time) }),
        other: side.other,
    })
}

/// Write an edit file, as Develop on the computer writes it (version 1).
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn write_edits(file: EditFile) -> Result<String, EditsError> {
    let mut lines = vec![dvlp::SIDECAR_HEADER.to_owned()];
    if let Some(s) = &file.settings {
        lines.push(format!("settings\t{}", to_fields(s)?));
    }
    let rating = file.rating.clamp(0, 5);
    if rating > 0 {
        lines.push(format!("rating\t{rating}"));
    } else if file.stars_cleared {
        lines.push("rating\t0".to_owned());
    }
    lines.extend(file.rated.map(|t| dvlp::rated_line(t.max(0) as u64, rating as u8)));
    let checks = dvlp::Checks::parse(&format!("{}\t{}", file.quick_stars.clamp(0, 5), one_line(&file.counted.join(","))));
    lines.extend(checks.line());
    for (kind, words) in [("keywords", file.keywords), ("people", file.people)] {
        let words = dvlp::clean_words(words);
        if !words.is_empty() {
            lines.push(format!("{kind}\t{}", words.join("\t")));
        }
    }
    for v in &file.versions {
        lines.push(format!("version\t{}\t{}\t{}", dvlp::clean_name(&v.name), v.time.max(0), to_fields(&v.settings)?));
    }
    if let Some(star) = file.star.map(|s| dvlp::clean_name(&s)).filter(|s| !s.is_empty()) {
        lines.push(format!("star\t{star}"));
    }
    if let Some(p) = &file.phone {
        lines.push(format!("phone\t{}\t{}", dvlp::clean_name(&p.name), p.time.max(0)));
    }
    lines.extend(file.other.iter().map(|l| l.replace(['\n', '\r'], " ")).filter(|l| !l.trim().is_empty()));
    Ok(lines.join("\n") + "\n")
}

/// One line that is the same for the same settings, to see whether anyone changed them since.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn settings_line(settings: Settings) -> Result<String, EditsError> {
    to_fields(&settings)
}

/// The edit file of a photo nobody has edited. `kelvin` is its as-shot temperature (0 = worked
/// out when the photo opens); `picture`: a JPEG, HEIC, PNG or TIFF rather than a raw.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn starting_edits(kelvin: f32, picture: bool) -> String {
    dvlp::starting_file(if kelvin.is_finite() { kelvin } else { 0.0 }, picture)
}

/// The name a phone's own version goes by.
fn phone_name(phone: &str) -> String {
    Some(dvlp::clean_name(phone)).filter(|n| !n.is_empty()).unwrap_or_else(|| "Phone".to_owned())
}

/// The photo's edit saved on this phone: `settings` become the photo's, and are kept as the
/// version named after the phone, in place of its earlier one. `now` is in seconds since 1970.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn save_on_phone(mut file: EditFile, settings: Settings, phone: String, now: i64) -> EditFile {
    let name = phone_name(&phone);
    file.versions.retain(|v| dvlp::clean_name(&v.name) != name);
    file.versions.push(EditVersion { name, time: now, settings: settings.clone() });
    file.settings = Some(settings);
    file
}

/// The stars someone gave the photo on this phone, 0 to take them off. They are the person's own:
/// none are Quick rating's any more, while the checks it counted stay counted.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn set_stars(mut file: EditFile, stars: i32) -> EditFile {
    file.rated = Some(seconds(dvlp::stars_changed_now(file.rated.map(|t| t.max(0) as u64))));
    file.rating = stars.clamp(0, 5);
    file.stars_cleared = file.rating == 0;
    file.quick_stars = 0;
    file
}

/// An edit made on a phone taken into the photo's edit file, as the computer does it (see
/// `dvlp::with_phone_edit`): `ours` is the file beside the photo (empty when it has none),
/// `theirs` the phone's, saved by `phone` at `saved_at`; `here` names this device. None when
/// `ours` already has this phone edit or a newer one.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn merge_phone_edit(ours: String, theirs: String, phone: String, saved_at: i64, here: String) -> Result<Option<String>, EditsError> {
    if !ours.trim().is_empty() {
        check_readable(&ours)?;
    }
    check_readable(&theirs)?;
    Ok(dvlp::with_phone_edit(&ours, &theirs, &phone, saved_at.max(0) as u64, &here))
}

/// An edit made on a phone without a connection, put together with the photo's file.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct OfflineMerge {
    /// The edit file to save.
    pub text: String,
    /// The edit had been changed in both places: the name of the version the phone's went to, for
    /// telling the person. None when nothing had to be put aside.
    pub aside: Option<String>,
}

/// Put an edit made on `phone` without a connection (`mine`, made on `base`) together with the
/// photo's file as it is now (`there`), which may have changed meanwhile. `base` is None and
/// `there` empty when there was or is no file. `now` is in seconds since 1970.
///
/// What only one side changed is taken from that side. Settings changed on both are never
/// replaced: the ones in `there` stay, and the phone's become a version beside them. Stars can't be
/// kept twice: the newest count, or those in `there` when it isn't known which are. So do those of
/// the version shown. Of a keyword added in one place and taken off in the other, the newest counts. Doing it again with the result, when an answer got lost on the way, changes
/// nothing.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn merge_offline_edit(base: Option<String>, mine: String, there: String, phone: String, now: i64) -> Result<OfflineMerge, EditsError> {
    let read = |text: String| if text.trim().is_empty() { Ok(EditFile::default()) } else { read_edits(text) };
    let base = read(base.unwrap_or_default())?;
    let mine = read_edits(mine)?;
    let mut file = read(there)?;
    let phone = phone_name(&phone);
    // Settings compare as they are written, so one that is left out counts as its starting value.
    let line = |s: &Settings| to_fields(s);
    let main = |f: &EditFile| f.settings.as_ref().map(line).transpose();
    let (was, here, theirs) = (main(&base)?, main(&mine)?, main(&file)?);

    // Beside the others under a name not taken, unless an earlier try put it there already.
    let beside = |file: &mut EditFile, name: &str, settings: &Settings, time: i64| -> Result<String, EditsError> {
        let wanted = line(settings)?;
        // Short enough that the file's limit on a name (`clean_name`) doesn't cut the ending off.
        let name = format!("{}, offline", name.chars().take(45).collect::<String>().trim_end());
        for number in 1.. {
            let name = if number == 1 { name.clone() } else { format!("{name} {number}") };
            match file.versions.iter().find(|v| v.name == name) {
                Some(v) if line(&v.settings)? != wanted => {}
                Some(_) => return Ok(name),
                None => {
                    file.versions.push(EditVersion { name: name.clone(), time, settings: settings.clone() });
                    return Ok(name);
                }
            }
        }
        unreachable!("a free name is found long before the numbers run out")
    };

    let mut aside = None;
    if let Some(settings) = mine.settings.as_ref().filter(|_| here != was && here != theirs) {
        if theirs == was {
            file = save_on_phone(file, settings.clone(), phone.clone(), now);
        } else {
            aside = Some(beside(&mut file, &phone, settings, now)?);
        }
    }
    let same = |a: &EditFile, b: &EditFile| (a.rating, a.rated) == (b.rating, b.rated);
    let newer = matches!((mine.rated, file.rated), (Some(here), Some(there)) if here > there);
    if !same(&mine, &base) && (newer || same(&file, &base) || (mine.rated.is_none() && file.rating == base.rating)) {
        (file.rating, file.stars_cleared, file.rated, file.quick_stars) = (mine.rating, mine.rating == 0, mine.rated, 0);
    }
    for v in &mine.versions {
        let new = line(&v.settings)?;
        let before = base.versions.iter().find(|b| b.name == v.name).map(|b| line(&b.settings)).transpose()?;
        // Not touched on the phone, or the phone's own version, which went with its edit above.
        if before.as_ref() == Some(&new) || (v.name == phone && here.as_ref() == Some(&new)) {
            continue;
        }
        match file.versions.iter().position(|t| t.name == v.name) {
            None => file.versions.push(v.clone()),
            Some(i) => {
                let current = line(&file.versions[i].settings)?;
                if before.as_ref() == Some(&current) {
                    file.versions[i] = v.clone();
                } else if current != new {
                    beside(&mut file, &v.name, &v.settings, v.time)?;
                }
            }
        }
    }
    // Versions removed on the phone go, unless they were changed meanwhile.
    for b in base.versions.iter().filter(|b| !mine.versions.iter().any(|v| v.name == b.name)) {
        let before = line(&b.settings)?;
        file.versions.retain(|v| v.name != b.name || line(&v.settings).is_ok_and(|now| now != before));
    }
    let (keywords, changes) = crate::keywords::merged((&file.keywords, &file.other), (&mine.keywords, &mine.other), Some(&base.keywords));
    file.keywords = keywords;
    file.other = crate::keywords::without_changes(file.other);
    file.other.extend(changes);
    file.people.retain(|w| mine.people.contains(w) || !base.people.contains(w));
    for w in &mine.people {
        if !base.people.contains(w) && !file.people.contains(w) {
            file.people.push(w.clone());
        }
    }
    if mine.star != base.star && file.star == base.star {
        file.star = mine.star;
    }
    Ok(OfflineMerge { text: write_edits(file)?, aside })
}

/// The as-shot temperature of a JPEG, HEIC, PNG or TIFF. Such a picture states no white balance,
/// so this is only where its Temperature starts; show it as warmer or cooler than the picture
/// (`kelvin_to_relative`). A raw's own as-shot temperature is in its working copy.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn picture_as_shot_kelvin() -> f32 {
    color::CameraColor::new(color::SRGB_FROM_XYZ, [1.0; 3]).as_shot_kelvin
}

/// The Temp slider of a picture (-100 cooler to +100 warmer, 0 = as it is) for a stored
/// Temperature. A stored 0 means as shot.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn kelvin_to_relative(kelvin: f32, as_shot: f32) -> f32 {
    if kelvin == 0.0 {
        return 0.0;
    }
    color::relative_from_kelvin(kelvin, as_shot)
}

/// What to multiply red, green and blue (linear light) by.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct Gains {
    pub red: f32,
    pub green: f32,
    pub blue: f32,
}

/// White balance of a JPEG, HEIC, PNG or TIFF at a stored Temperature (0 = as shot) and Tint,
/// against the picture as it opens, which is 1, 1, 1. A raw's are in its working copy.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn picture_gains(kelvin: f32, tint: f32) -> Gains {
    let picture = color::CameraColor::new(color::SRGB_FROM_XYZ, [1.0; 3]);
    let kelvin = if kelvin.is_finite() && kelvin > 0.0 { kelvin } else { picture.as_shot_kelvin };
    let tint = if tint.is_finite() { tint } else { 0.0 };
    let [red, green, blue] = picture.gains_from_opening(kelvin, tint);
    Gains { red, green, blue }
}

/// How much brighter than its data a raw opens, in stops. All four come from the working copy's
/// header: `baseline_exposure` (None when the header has null there), `make`, `model` and
/// `exposure_compensation` (0 when missing).
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn raw_opening_exposure(baseline_exposure: Option<f32>, make: String, model: String, exposure_compensation: f32) -> f32 {
    crate::edit::opening_exposure(baseline_exposure, &make, &model, exposure_compensation)
}

/// The Temperature to store for a picture's Temp slider.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn relative_to_kelvin(relative: f32, as_shot: f32) -> f32 {
    color::kelvin_from_relative(relative, as_shot)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An edit with something in every kind of setting.
    fn edited() -> Saved {
        let mut s = dvlp::starting(5200.0, false);
        s.values[1] = 0.7;
        s.crop = [0.1, 0.05, 0.9, 0.95];
        s.lens.profile = "Some, lens = 24-70".to_owned();
        s.curve = vec![[0.0, 0.0], [0.25, 0.2], [1.0, 1.0]];
        s.spots = crate::spots::from_field("0.3,0.4,0.36,0.42,0.02,0.5,1,0;0.7,0.6,0.65,0.55,0.015,0.3,0.8,1,0.71,0.62");
        s.masks = crate::masks::from_field("Sky|1|10,-5,-0.7,12,-30,20,0,0,15,25,10,20|0.12,0.6,0.8,0,1,0.2,0.2,0.5,0.25");
        s
    }

    fn v1() -> String {
        let f = dvlp::saved_fields(&edited());
        format!("{}\nsettings\t{f}\nrating\t3\nchecks\t2\tfocus,eyes\nkeywords\tbeach\tsunset\npeople\tAna\nversion\tV one\t50\t{f}\nstar\tV one\nphone\tMy phone\t40\nfuture\tsomething new\n", dvlp::SIDECAR_HEADER)
    }

    fn set(s: &mut Settings, name: &str, value: &str) {
        s.values.insert(name.to_owned(), value.to_owned());
    }

    #[test]
    fn a_version_1_file_comes_back_the_same() {
        let file = read_edits(v1()).unwrap();
        let s = file.settings.as_ref().unwrap();
        assert_eq!(s.values.len(), NAMED.len());
        assert_eq!((s.values["exposure"].as_str(), s.values["crop"].as_str()), ("0.7", "0.1,0.05,0.9,0.95"));
        assert_eq!((file.rating, file.quick_stars, file.versions.len()), (3, 2, 1));
        assert_eq!(write_edits(file).unwrap(), v1());
    }

    #[test]
    fn a_version_2_file_reads_the_same_settings_and_is_written_as_version_1() {
        let v2 = format!("{}\n{}\nrating\t4\n", dvlp::SIDECAR_HEADER_V2, dvlp::named_line(&edited(), &[]));
        let mut file = read_edits(v2).unwrap();
        assert_eq!(file.settings, read_edits(v1()).unwrap().settings);
        set(file.settings.as_mut().unwrap(), "exposure", "-1.5");
        let text = write_edits(file).unwrap();
        assert!(text.starts_with("Develop settings\t1\nsettings\t"));
        // The old `named` line is still there, and gives way to the changed settings.
        assert!(text.contains("\nnamed\t"));
        assert_eq!(dvlp::parse_sidecar(&text).saved.unwrap().values[1], -1.5);
    }

    #[test]
    fn a_file_from_long_ago_gets_starting_values() {
        // The first files ended after the crop; everything later has its starting value.
        let file = read_edits("Develop settings\t1\nsettings\t5600\t0.4\t1.09\t0\t0\t-100\t-27\t-41\t-10\t0\tStandard\t0\n".into()).unwrap();
        let v = file.settings.unwrap().values;
        assert_eq!((v["temp"].as_str(), v["profile"].as_str(), v["sharpen"].as_str(), v["denoise_amount"].as_str()), ("5600", "Standard", "40,1,25,0", "100"));
    }

    #[test]
    fn settings_from_a_newer_develop_are_kept() {
        let f = dvlp::saved_fields(&edited());
        let text = format!("Develop settings\t1\nsettings\t{f}\t12\tnew\nversion\tbroken\t1\tx\nversion\tA\t5\t{f}\t7\n");
        let file = read_edits(text).unwrap();
        assert_eq!(file.settings.as_ref().unwrap().newer, ["12", "new"]);
        assert_eq!((file.versions.len(), &file.versions[0].settings.newer[..]), (1, &["7".to_owned()][..]));
        let mut settings = file.settings.clone().unwrap();
        set(&mut settings, "exposure", "1");
        let out = write_edits(save_on_phone(file, settings, "Phone".into(), 9)).unwrap();
        assert!(out.lines().filter(|l| l.ends_with("\t12\tnew")).count() == 2, "{out}");
    }

    #[test]
    fn mistakes_come_back_as_errors() {
        assert_eq!(read_edits(String::new()), Err(EditsError::NotAnEditFile));
        assert_eq!(read_edits("{\"exposure\": 1}".into()), Err(EditsError::NotAnEditFile));
        assert_eq!(read_edits("Develop settings\t3\n".into()), Err(EditsError::NotAnEditFile));
        let with = |name: &str, value: &str| {
            let mut file = read_edits(v1()).unwrap();
            set(file.settings.as_mut().unwrap(), name, value);
            write_edits(file)
        };
        assert_eq!(with("exposuer", "1"), Err(EditsError::UnknownSetting { name: "exposuer".into() }));
        for (name, value) in [
            ("exposure", "NaN"), ("exposure", "0,7"), ("exposure", ""), ("exposure", "1\t2"), ("denoise", "true"), ("turns", "-1"), ("crop", "0,0,1"), ("crop", "0.5,0,0.5,1"),
            ("crop", "0,0.9,1,0.1"), ("hsl", "1,2"), ("curve", "0,0"), ("spots", "1,2,x"), ("masks", "Sky"), ("profile", "a\nrating\t5"),
        ] {
            assert_eq!(with(name, value), Err(EditsError::BadValue { name: name.into(), value: value.into() }), "{name}");
        }
        for (name, value) in [("exposure", "-0.35"), ("turns", "255"), ("spots", ""), ("masks", ""), ("transform", "10,0,0,100,0,0"), ("profile", "")] {
            assert!(with(name, value).is_ok(), "{name} {value}");
        }
        assert_eq!(merge_phone_edit(v1(), "nothing".into(), "P".into(), 1, "PC".into()), Err(EditsError::NotAnEditFile));
    }

    #[test]
    fn text_cannot_add_lines_to_the_file() {
        let mut file = read_edits(v1()).unwrap();
        file.keywords = vec!["a\nrating\t5".into()];
        file.counted = vec!["focus\nrating\t5".into()];
        file.versions[0].name = "b\nrating\t5".into();
        file.star = Some("c\nrating\t5".into());
        file.other = vec!["future\tx\nrating\t5".into()];
        file.settings.as_mut().unwrap().newer = vec!["d\nrating\t5".into()];
        assert_eq!(dvlp::parse_sidecar(&write_edits(file).unwrap()).rating, 3);
    }

    #[test]
    fn an_edit_on_the_phone_replaces_its_own_version_and_goes_into_the_computers_file() {
        let start = read_edits(v1()).unwrap();
        let mut settings = start.settings.clone().unwrap();
        set(&mut settings, "exposure", "1");
        let once = save_on_phone(start, settings.clone(), "My\tphone".into(), 100);
        set(&mut settings, "exposure", "2");
        let twice = save_on_phone(once, settings, "My phone".into(), 200);
        assert_eq!(twice.versions.iter().map(|v| (v.name.as_str(), v.time)).collect::<Vec<_>>(), [("V one", 50), ("My phone", 200)]);
        let theirs = write_edits(twice).unwrap();

        let merged = merge_phone_edit(v1(), theirs.clone(), "My phone".into(), 200, "PC".into()).unwrap().unwrap();
        let side = dvlp::parse_sidecar(&merged);
        assert_eq!(side.saved.unwrap().values[1], 2.0);
        assert_eq!(side.versions.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["V one", "My phone"], "the computer's edit was kept already, as V one");
        assert_eq!((side.rating, side.phone, side.other.len()), (3, Some(("My phone".to_owned(), 200)), 1));
        assert_eq!(merge_phone_edit(merged, theirs.clone(), "My phone".into(), 200, "PC".into()), Ok(None), "taken in once");
        assert!(merge_phone_edit(String::new(), theirs, "My phone".into(), 200, "PC".into()).unwrap().is_some(), "a photo without a file");
    }

    fn with_exposure(value: &str) -> Settings {
        let mut s = read_edits(starting_edits(5200.0, false)).unwrap().settings.unwrap();
        set(&mut s, "exposure", value);
        s
    }

    /// `text` with its edit changed on `device`.
    fn edit_on(text: &str, value: &str, device: &str) -> String {
        write_edits(save_on_phone(read_edits(text.into()).unwrap(), with_exposure(value), device.into(), 100)).unwrap()
    }

    /// The exposure of the photo's edit ("") or of a version.
    fn exposure(file: &EditFile, version: &str) -> Option<String> {
        let settings = if version.is_empty() { file.settings.as_ref() } else { file.versions.iter().find(|v| v.name == version).map(|v| &v.settings) };
        settings.map(|s| s.values["exposure"].clone())
    }

    fn offline_base() -> String {
        write_edits(set_stars(read_edits(edit_on(&starting_edits(5200.0, false), "0.4", "Desk")).unwrap(), 3)).unwrap()
    }

    fn offline(base: &str, mine: &str, there: &str) -> (EditFile, OfflineMerge) {
        let m = merge_offline_edit(Some(base.into()), mine.into(), there.into(), "Phone".into(), 200).unwrap();
        let again = merge_offline_edit(Some(base.into()), mine.into(), m.text.clone(), "Phone".into(), 300).unwrap();
        assert_eq!(again.text, m.text, "sent again after a lost answer");
        (read_edits(m.text.clone()).unwrap(), m)
    }

    #[test]
    fn offline_what_one_side_changed_is_taken_from_it() {
        let base = offline_base();
        let there = write_edits(set_stars(read_edits(base.clone()).unwrap(), 5)).unwrap();
        let (f, m) = offline(&base, &edit_on(&base, "1", "Phone"), &there);
        assert_eq!((m.aside, f.rating), (None, 5));
        assert_eq!(["", "Phone", "Desk"].map(|v| exposure(&f, v).unwrap()), ["1", "1", "0.4"]);
        // Only the computer changed it: its edit stays, and the phone's stars go in.
        let mine = write_edits(set_stars(read_edits(base.clone()).unwrap(), 0)).unwrap();
        let (f, m) = offline(&base, &mine, &edit_on(&base, "-2", "Desk"));
        assert_eq!((m.aside, f.rating, f.stars_cleared, exposure(&f, "").unwrap().as_str()), (None, 0, true, "-2"));
        // A photo that had no file on either side.
        let m = merge_offline_edit(None, edit_on(&starting_edits(5200.0, false), "1", "Phone"), String::new(), "Phone".into(), 5).unwrap();
        assert_eq!((m.aside, exposure(&read_edits(m.text).unwrap(), "").unwrap().as_str()), (None, "1"));
    }

    #[test]
    fn offline_the_newest_stars_count() {
        let at = |text: &str, stars: i32, time: Option<i64>| {
            let mut f = set_stars(read_edits(text.into()).unwrap(), stars);
            f.rated = time;
            write_edits(f).unwrap()
        };
        let plain = edit_on(&starting_edits(5200.0, false), "0.4", "Desk");
        // Both with times, one without, and a photo nobody had given stars before.
        for base in [at(&plain, 3, Some(100)), at(&plain, 3, None), plain] {
            let stars = |mine: &str, there: &str| {
                let (f, _) = offline(&base, mine, there);
                (f.rating, f.rated)
            };
            assert_eq!(stars(&at(&base, 5, Some(300)), &at(&base, 1, Some(200))), (5, Some(300)));
            assert_eq!(stars(&at(&base, 5, Some(300)), &at(&base, 1, Some(400))), (1, Some(400)));
            assert_eq!(stars(&at(&base, 0, Some(300)), &at(&base, 1, Some(200))), (0, Some(300)));
            assert_eq!(stars(&at(&base, 5, Some(300)), &base), (5, Some(300)), "only the phone changed them");
            assert_eq!(stars(&base, &at(&base, 1, Some(50))), (1, Some(50)), "only the computer did");
            assert_eq!(stars(&at(&base, 5, Some(300)), &at(&base, 1, None)), (1, None), "not known which: those there");
            assert_eq!(stars(&at(&base, 5, None), &at(&base, 1, Some(200))), (1, Some(200)));
        }
    }

    #[test]
    fn offline_an_edit_changed_on_both_sides_is_kept_twice() {
        let base = offline_base();
        let (f, m) = offline(&base, &edit_on(&base, "1", "Phone"), &edit_on(&base, "-0.5", "Desk"));
        assert_eq!(m.aside.as_deref(), Some("Phone, offline"));
        assert_eq!(["", "Phone, offline"].map(|v| exposure(&f, v).unwrap()), ["-0.5", "1"]);
        // A later, different one goes beside the first.
        let (f, m) = offline(&base, &edit_on(&base, "2", "Phone"), &m.text);
        assert_eq!(m.aside.as_deref(), Some("Phone, offline 2"));
        assert_eq!(["", "Phone, offline", "Phone, offline 2"].map(|v| exposure(&f, v).unwrap()), ["-0.5", "1", "2"]);
        // A name as long as a name can be still gives every version its own.
        let long = "n".repeat(90);
        let mut there = edit_on(&base, "-0.5", "Desk");
        for value in ["1", "2", "3"] {
            there = merge_offline_edit(Some(base.clone()), edit_on(&base, value, &long), there, long.clone(), 200).unwrap().text;
        }
        let names: std::collections::HashSet<_> = read_edits(there).unwrap().versions.into_iter().map(|v| v.name).collect();
        assert_eq!(names.len(), 4, "{names:?}");
    }

    #[test]
    fn offline_versions_keywords_and_unknown_lines() {
        let version = |name: &str, value: &str| EditVersion { name: name.into(), time: 5, settings: with_exposure(value) };
        let mut b = read_edits(offline_base()).unwrap();
        b.versions.extend([version("One", "0.1"), version("Two", "0.2")]);
        b.keywords = vec!["beach".into(), "old".into()];
        let base = write_edits(b.clone()).unwrap();
        // The phone changes One, removes Two, adds Night and swaps a keyword.
        let mut m = b.clone();
        m.versions.retain(|v| v.name != "Two");
        m.versions.iter_mut().find(|v| v.name == "One").unwrap().settings = with_exposure("0.7");
        m.versions.push(version("Night", "-2"));
        m.keywords = vec!["beach".into(), "sunset".into()];
        m.star = Some("Night".into());
        let mine = write_edits(m).unwrap();

        let mut t = b.clone();
        t.keywords.push("desk".into());
        t.other = vec!["future\tsomething new".into()];
        let (f, _) = offline(&base, &mine, &write_edits(t).unwrap());
        assert_eq!(["One", "Two", "Night"].map(|v| exposure(&f, v)), [Some("0.7".into()), None, Some("-2".into())]);
        assert_eq!((f.keywords, f.star.as_deref(), f.other.len()), (vec!["beach".into(), "desk".into(), "sunset".to_owned()], Some("Night"), 1));

        // Changed on the computer too: One is kept twice, and Two stays.
        let mut t = b;
        t.versions.retain(|v| v.name == "Desk");
        t.versions.extend([version("One", "3"), version("Two", "4")]);
        t.rating = 4;
        let (f, _) = offline(&base, &mine, &write_edits(t).unwrap());
        assert_eq!(["One", "One, offline", "Two"].map(|v| exposure(&f, v).unwrap()), ["3", "0.7", "4"]);
        assert_eq!(f.rating, 4);
    }

    #[test]
    fn a_new_photo_starts_with_a_file_that_reads() {
        for picture in [false, true] {
            let shot = picture_as_shot_kelvin();
            let file = read_edits(starting_edits(shot, picture)).unwrap();
            let v = &file.settings.as_ref().unwrap().values;
            assert_eq!(v["temp"].parse::<f32>().unwrap(), shot);
            assert_eq!(v["sharpen"].split(',').next(), Some(if picture { "0" } else { "40" }));
            assert_eq!(write_edits(file).unwrap(), starting_edits(shot, picture));
        }
        assert_eq!(starting_edits(f32::NAN, true), starting_edits(0.0, true));
    }

    #[test]
    fn a_pictures_temperature_is_relative() {
        let shot = picture_as_shot_kelvin();
        assert_eq!((relative_to_kelvin(0.0, shot), kelvin_to_relative(shot, shot), kelvin_to_relative(0.0, shot)), (shot, 0.0, 0.0));
        for r in [-100.0, -40.0, 25.0, 100.0] {
            assert!((kelvin_to_relative(relative_to_kelvin(r, shot), shot) - r).abs() < 0.5);
        }
        for bad in [f32::NAN, f32::INFINITY, -1.0, 0.0] {
            assert!(relative_to_kelvin(bad, bad).is_finite() && !relative_to_kelvin(10.0, bad).is_nan());
        }
    }

    #[test]
    fn stars_taken_off_on_the_phone_are_said_so_in_its_file() {
        let start = read_edits(v1()).unwrap();
        assert_eq!((start.rating, start.stars_cleared, start.quick_stars), (3, false, 2));
        let cleared = set_stars(start.clone(), 0);
        assert_eq!((cleared.rating, cleared.quick_stars, cleared.counted.len()), (0, 0, 2));
        let mut settings = cleared.settings.clone().unwrap();
        set(&mut settings, "exposure", "1");
        let theirs = write_edits(save_on_phone(cleared, settings, "Pixel".into(), 200)).unwrap();
        assert!(read_edits(theirs.clone()).unwrap().stars_cleared, "still said after the phone reads its own file");
        let merged = read_edits(merge_phone_edit(v1(), theirs, "Pixel".into(), 200, "PC".into()).unwrap().unwrap()).unwrap();
        assert_eq!((merged.rating, merged.quick_stars, merged.counted), (0, 0, start.counted.clone()));
        let given = set_stars(set_stars(start, 0), 4);
        assert_eq!((given.rating, given.stars_cleared), (4, false));
    }

    #[test]
    fn a_file_with_anything_unreadable_is_an_error() {
        for text in ["Develop settings\t1\nsettings\t5200\t0.", "Develop settings\t9\n", "Develop settings\t2\nnamed\t"] {
            assert_eq!(read_edits(text.into()), Err(EditsError::NotAnEditFile), "{text}");
            assert_eq!(merge_phone_edit(text.into(), v1(), "Pixel".into(), 1, "PC".into()), Err(EditsError::NotAnEditFile), "{text}");
            assert_eq!(merge_offline_edit(Some(v1()), v1(), text.into(), "Pixel".into(), 1), Err(EditsError::NotAnEditFile), "{text}");
        }
    }

    #[test]
    fn a_pictures_gains_are_one_as_it_opens_and_never_darken_it() {
        let opens = Gains { red: 1.0, green: 1.0, blue: 1.0 };
        assert_eq!(picture_gains(0.0, 0.0), opens);
        assert_eq!(picture_gains(picture_as_shot_kelvin(), 0.0), opens);
        let warm = picture_gains(9000.0, 0.0);
        assert!(warm.red > warm.green && warm.green > warm.blue, "{warm:?}");
        let magenta = picture_gains(0.0, 60.0);
        assert!(magenta.red > magenta.green && magenta.blue > magenta.green, "{magenta:?}");
        for (k, t) in [(9000.0, 0.0), (3500.0, 0.0), (0.0, 60.0), (0.0, -60.0)] {
            let g = picture_gains(k, t);
            assert!((g.red.min(g.green).min(g.blue) - 1.0).abs() < 0.01, "{k} {t}: {g:?}");
        }
    }

    #[test]
    fn a_raw_opens_as_bright_as_on_the_computer() {
        let stops = |stated, make: &str, model: &str, compensation| raw_opening_exposure(stated, make.into(), model.into(), compensation);
        assert_eq!(stops(None, "SONY", "ILCE-7M4", 0.0), 0.35);
        assert_eq!(stops(None, "FUJIFILM", "X-T5", 1.0), 1.35);
        assert!((stops(None, "Panasonic", "DC-G9", 0.0) - 0.68).abs() < 1e-6);
        assert_eq!(stops(Some(0.1), "Panasonic", "DC-G9", 1.0), 0.1, "what the file states wins");
    }

    /// Damaged files (cut short, or with bytes changed) give an error or an edit, never a crash.
    #[test]
    fn damaged_files_never_crash() {
        let whole = format!("{}{}\n", v1(), dvlp::named_line(&edited(), &[]));
        let mut seed = 1u32;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % n
        };
        let junk = ["\t", "\n", ",", ";", "|", "/", "=", "-", "9999999999", "NaN", "inf", "é", "\u{0}", ""];
        for round in 0..3000 {
            let mut chars: Vec<String> = whole.chars().map(String::from).collect();
            for _ in 0..1 + round % 8 {
                // Leave the header whole, or nothing after it is read.
                let at = 19 + next(chars.len() - 19);
                chars[at] = junk[next(junk.len())].to_owned();
            }
            if round % 3 == 0 {
                chars.truncate(19 + next(chars.len() - 19));
            }
            let text = chars.concat();
            let _ = merge_phone_edit(whole.clone(), text.clone(), "P".into(), round as i64, "PC".into());
            let _ = merge_phone_edit(text.clone(), whole.clone(), "P".into(), i64::MIN, "PC".into());
            let _ = merge_offline_edit(Some(text.clone()), whole.clone(), text.clone(), "P".into(), 1);
            let _ = merge_offline_edit(Some(whole.clone()), text.clone(), whole.clone(), "P".into(), 1);
            if let Ok(file) = read_edits(text) {
                // What was read can always be written, and the settings read the same again (by
                // themselves: here the `named` line may be damaged too).
                let written = write_edits(file.clone());
                assert!(written.is_ok(), "round {round}: {written:?}");
                let alone = write_edits(EditFile { other: Vec::new(), ..file.clone() }).unwrap();
                assert_eq!(read_edits(alone).unwrap().settings, file.settings, "round {round}");
            }
        }
    }
}
