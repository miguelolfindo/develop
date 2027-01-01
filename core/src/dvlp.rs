//! The `.dvlp` edit file beside each photo (`DSC01234.ARW.dvlp`): a photo's settings, rating,
//! keywords, people and saved versions, as tab-separated lines.

use std::path::{Path, PathBuf};

/// Number of slider values stored per photo (the fields of `Adjust`, in order).
pub const VALUES: usize = 9;

#[derive(Clone, PartialEq, Debug)]
pub struct Saved {
    pub values: [f32; VALUES],
    pub quarter_turns: u8,
    pub profile: String,
    /// AI denoise switched on for this photo.
    pub denoise: bool,
    /// Crop rectangle (see crop.rs) on the picture as stored, and straighten angle in degrees.
    pub crop: [f32; 4],
    pub angle: f32,
    /// Sharpening: amount, radius, detail, masking.
    /// Sharpening (amount, radius, detail, masking), then noise reduction (luminance, color).
    pub sharpen: [f32; 10],
    /// Tint relative to the as-shot white balance: negative = greener, positive = more magenta.
    pub tint: f32,
    /// Texture, clarity, dehaze (-100..100).
    pub presence: [f32; 3],
    pub lens: crate::lens::LensSettings,
    /// Heal and clone spots (see spots.rs).
    pub spots: Vec<crate::spots::Spot>,
    /// Tone curve: the point curve (0..1) and the parametric regions (Highlights, Lights,
    /// Darks, Shadows, -100..100).
    pub curve: Vec<[f32; 2]>,
    pub regions: [f32; 4],
    /// Color Mixer: hue, saturation, luminance per colour (-100..100), see tone::COLOURS.
    pub hsl: [[f32; 8]; 3],
    /// Black & white, and how bright each colour becomes in grey (-100..100, see tone::COLOURS).
    pub mono: bool,
    pub mono_mix: [f32; 8],
    /// Masks: sliders that change only the parts brushed in (see masks.rs).
    pub masks: Vec<crate::masks::Mask>,
    /// Perspective correction: Vertical, Horizontal, Aspect, Scale, X and Y Offset (see
    /// transform.rs).
    pub transform: crate::transform::Settings,
    /// How much colour dark tones lose with Develop's own profile, 0..100 (100 = the profile as made).
    pub shadow_fade: f32,
    /// How much of AI Denoise's result is used, 0..100 (100 = all of it; the rest is the
    /// picture as decoded). Only counts while `denoise` is on.
    pub denoise_amount: f32,
    /// What was removed with Remove (see removals.rs). Not among the `settings` fields: it has a
    /// line of its own, which apps that don't know it keep (see `removed_lines`).
    pub removals: Vec<crate::removals::Removal>,
}

/// AI Denoise's amount a photo starts with: all of it, as before there was a choice.
pub const DENOISE_AMOUNT_DEFAULT: f32 = 100.0;

/// The profile name of a photo whose profile has not been chosen: what Develop opens new photos
/// with. (Edits from before 0.5.5 leave the name empty, which means the default of that time.)
pub const DEFAULT_PROFILE: &str = "Default";

pub const SHADOW_FADE_DEFAULT: f32 = 100.0;

/// A saved version of a photo's edit: a name, when it was saved (seconds since 1970), and the
/// settings. Versions live in the photo's sidecar, so they travel with it.
#[derive(Clone, PartialEq, Debug)]
pub struct Version {
    pub name: String,
    pub time: u64,
    pub saved: Saved,
}

/// A name made safe for the tab-separated files (no tabs or line breaks), at most 60 characters.
pub fn clean_name(name: &str) -> String {
    name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().chars().take(60).collect()
}

pub fn now_seconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Sharpening a photo starts with.
/// Sharpening (amount, radius, detail, masking), then noise reduction: luminance, color,
/// luminance detail, luminance contrast, color detail, color smoothness.
pub const SHARPEN_DEFAULT: [f32; 10] = [40.0, 1.0, 25.0, 0.0, 0.0, 0.0, 50.0, 0.0, 50.0, 50.0];

pub fn parse_line(line: &str) -> Option<(PathBuf, Saved)> {
    let mut fields = line.split('\t');
    let path = fields.next().filter(|p| !p.is_empty())?;
    let mut values = [0.0f32; VALUES];
    for value in &mut values {
        *value = fields.next()?.parse().ok().filter(|v: &f32| v.is_finite())?;
    }
    let quarter_turns = fields.next()?.parse::<u8>().ok()?;
    let profile = fields.next().unwrap_or("").to_owned();
    let denoise = fields.next() == Some("1");
    let mut number = || fields.next().and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite());
    let crop = match (number(), number(), number(), number()) {
        (Some(x0), Some(y0), Some(x1), Some(y1)) if x1 > x0 && y1 > y0 => [x0, y0, x1, y1],
        _ => crate::crop::FULL,
    };
    let angle = number().unwrap_or(0.0).clamp(-45.0, 45.0);
    let sharpen = match (number(), number(), number(), number()) {
        (Some(a), Some(r), Some(d), Some(m)) => [a.clamp(0.0, 150.0), r.clamp(0.5, 3.0), d.clamp(0.0, 100.0), m.clamp(0.0, 100.0), 0.0, 0.0, 50.0, 0.0, 50.0, 50.0],
        _ => SHARPEN_DEFAULT,
    };
    let tint = number().unwrap_or(0.0).clamp(-150.0, 150.0);
    let presence = [0; 3].map(|_| number().unwrap_or(0.0).clamp(-100.0, 100.0));
    let lens = crate::lens::LensSettings::from_fields(&mut fields);
    let spots = fields.next().map(crate::spots::from_field).unwrap_or_default();
    let curve = fields.next().map(crate::tone::curve_from_field).unwrap_or_else(crate::tone::identity_curve);
    let regions = fields.next().map(|f| crate::tone::numbers_from_field::<4>(f, -100.0, 100.0)).unwrap_or_default();
    let hsl_flat = fields.next().map(|f| crate::tone::numbers_from_field::<24>(f, -100.0, 100.0)).unwrap_or([0.0; 24]);
    let hsl = std::array::from_fn(|k| std::array::from_fn(|i| hsl_flat[k * 8 + i]));
    let mono = fields.next() == Some("1");
    let mono_mix = fields.next().map(|f| crate::tone::numbers_from_field::<8>(f, -100.0, 100.0)).unwrap_or_default();
    // Noise reduction, at the end of the line (added later: older lines have none, and an
    // older Develop ignores it).
    let mut sharpen = sharpen;
    for (i, value) in sharpen.iter_mut().enumerate().skip(4) {
        *value = fields.next().and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(SHARPEN_DEFAULT[i]).clamp(0.0, 100.0);
    }
    // Masks, after that (added in 0.5.2).
    let masks = fields.next().map(crate::masks::from_field).unwrap_or_default();
    // Perspective correction, after that.
    let transform = match fields.next().map(|f| crate::tone::numbers_from_field::<6>(f, -1000.0, 1000.0)) {
        Some(t) if t != [0.0; 6] => crate::transform::clamp(t),
        _ => crate::transform::DEFAULT,
    };
    // Shadow colour fade, after that (added in 0.5.5).
    let shadow_fade = fields.next().and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(SHADOW_FADE_DEFAULT).clamp(0.0, 100.0);
    // AI Denoise's amount, after that (added in 0.6.3).
    let denoise_amount = fields.next().and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(DENOISE_AMOUNT_DEFAULT).clamp(0.0, 100.0);
    Some((PathBuf::from(path), Saved { removals: Vec::new(), denoise_amount, shadow_fade, values, quarter_turns, profile, denoise, crop, angle, sharpen, tint, presence, lens, spots, curve, regions, hsl, mono, mono_mix, masks, transform }))
}

/// The settings saved in `photo`'s sidecar, read directly (command-line and MCP use).
pub fn read_sidecar(photo: &Path) -> Option<Saved> {
    std::fs::read_to_string(sidecar_path(photo)).ok().and_then(|text| parse_sidecar(&text).saved)
}

/// The sidecar that holds `photo`'s settings and rating: `DSC01234.ARW.dvlp` beside it.
pub fn sidecar_path(photo: &Path) -> PathBuf {
    sidecar_with(photo, SIDECAR_EXTENSION)
}

pub fn sidecar_with(photo: &Path, extension: &str) -> PathBuf {
    let mut name = photo.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".");
    name.push(extension);
    let real = photo.with_file_name(name);
    match crate::apart::dir() {
        Some(own) => crate::apart::edit_file(own, &real),
        None => real,
    }
}

pub const SIDECAR_EXTENSION: &str = "dvlp";

/// Earlier versions' sidecar extension; such files are read and replaced by `.dvlp` ones.
pub const LEGACY_SIDECAR_EXTENSION: &str = "srp";

pub const SIDECAR_HEADER: &str = "Develop settings\t1";

/// The header of a version 2 file: one whose settings are only in the `named` line. Read since
/// 0.6.2; written only once every app reads it (Develop mobile included). Until then a file
/// keeps header 1 and its positional `settings` line, and may carry a `named` line beside it.
pub const SIDECAR_HEADER_V2: &str = "Develop settings\t2";

/// The settings by name, for the `named` line: each key, the first of the positional fields it
/// takes (see `saved_fields`), and how many (several are joined with commas). The order of the
/// fields is fixed by `saved_fields`; `the_named_keys_cover_every_settings_field` checks this
/// table against it.
pub(crate) const NAMED: [(&str, usize, usize); 32] = [
    ("temp", 0, 1),
    ("exposure", 1, 1),
    ("contrast", 2, 1),
    ("saturation", 3, 1),
    ("vibrance", 4, 1),
    ("whites", 5, 1),
    ("highlights", 6, 1),
    ("shadows", 7, 1),
    ("blacks", 8, 1),
    ("turns", 9, 1),
    ("profile", 10, 1),
    ("denoise", 11, 1),
    ("crop", 12, 4),
    ("angle", 16, 1),
    ("sharpen", 17, 4),
    ("tint", 21, 1),
    ("texture", 22, 1),
    ("clarity", 23, 1),
    ("dehaze", 24, 1),
    ("lens", 25, 14),
    ("lens_profile", 39, 1),
    ("spots", 40, 1),
    ("curve", 41, 1),
    ("regions", 42, 1),
    ("hsl", 43, 1),
    ("mono", 44, 1),
    ("mono_mix", 45, 1),
    ("noise", 46, 6),
    ("masks", 52, 1),
    ("transform", 53, 1),
    ("shadow_fade", 54, 1),
    ("denoise_amount", 55, 1),
];

/// How many positional fields `saved_fields` writes.
pub(crate) const FIELDS: usize = 56;

/// A short check of a `settings` line's fields (FNV-1a, 64 bits, as hex): the `named` line
/// records it as `base`, so a reader can tell whether the `settings` line was changed since (by
/// an app that doesn't write `named` lines), and then go by the `settings` line.
pub fn fields_check(fields: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in fields.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The `named` line for `s`: `named`, then `v=2`, `base=` (see `fields_check`) and one
/// `key=value` per setting, tab-separated. A value is what that field holds in the `settings`
/// line (several fields joined with commas), so both lines read the same; `extra` (keys this
/// version doesn't know) are written back after.
pub fn named_line(s: &Saved, extra: &[(String, String)]) -> String {
    let fields = saved_fields(s);
    let parts: Vec<&str> = fields.split('\t').collect();
    let mut out = vec!["named".to_owned(), "v=2".to_owned(), format!("base={}", fields_check(&fields))];
    for (key, start, count) in NAMED {
        if start + count <= parts.len() {
            out.push(format!("{key}={}", parts[start..start + count].join(",")));
        }
    }
    out.extend(extra.iter().map(|(k, v)| format!("{k}={v}")));
    out.join("\t")
}

/// Whether the `named` line should be written beside the `settings` line: off until the phones
/// read it (turned on with the `DEVELOP_DVLP_NAMED` environment variable set to 1, for testing).
pub fn write_named() -> bool {
    std::env::var("DEVELOP_DVLP_NAMED").is_ok_and(|v| v.trim() == "1")
}

/// Read a `named` line (after `named\t`): the settings, the `base` it records, and the keys this
/// version doesn't know. Keys that are missing keep their starting values.
pub(crate) fn parse_named(rest: &str) -> (Option<Saved>, Option<String>, Vec<(String, String)>) {
    let base_fields = saved_fields(&starting(crate::color::KELVIN_DEFAULT, false));
    let mut parts: Vec<String> = base_fields.split('\t').map(str::to_owned).collect();
    let (mut base, mut extra, mut any) = (None, Vec::new(), false);
    for item in rest.split('\t') {
        let Some((key, value)) = item.split_once('=') else { continue };
        match key {
            "v" => {}
            "base" => base = Some(value.to_owned()),
            _ => match NAMED.iter().find(|(k, _, _)| *k == key) {
                Some(&(_, start, count)) if parts.len() == FIELDS => {
                    let values: Vec<&str> = if count == 1 { vec![value] } else { value.split(',').collect() };
                    for (i, v) in values.into_iter().take(count).enumerate() {
                        parts[start + i] = v.to_owned();
                    }
                    any = true;
                }
                _ => extra.push((key.to_owned(), value.to_owned())),
            },
        }
    }
    let saved = any.then(|| parse_line(&format!("photo\t{}", parts.join("\t"))).map(|(_, s)| s)).flatten();
    (saved, base, extra)
}

/// The settings fields of a stored line (everything after the path).
pub fn saved_fields(s: &Saved) -> String {
    let values: Vec<String> = s.values.iter().map(|v| v.to_string()).collect();
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        values.join("\t"),
        s.quarter_turns,
        s.profile,
        s.denoise as u8,
        s.crop[0],
        s.crop[1],
        s.crop[2],
        s.crop[3],
        s.angle,
        s.sharpen[0],
        s.sharpen[1],
        s.sharpen[2],
        s.sharpen[3],
        s.tint,
        s.presence[0],
        s.presence[1],
        s.presence[2],
        s.lens.to_fields(),
        crate::spots::to_field(&s.spots),
        crate::tone::curve_to_field(&s.curve),
        crate::tone::numbers_to_field(&s.regions),
        crate::tone::numbers_to_field(&s.hsl.concat()),
        s.mono as u8,
        crate::tone::numbers_to_field(&s.mono_mix),
        s.sharpen[4],
        s.sharpen[5],
        s.sharpen[6],
        s.sharpen[7],
        s.sharpen[8],
        s.sharpen[9],
        crate::masks::to_field(&s.masks),
        crate::tone::numbers_to_field(&s.transform),
        s.shadow_fade,
        s.denoise_amount
    )
}

/// The lines that say what was removed from the photo: `removed`, the version's name (empty: the
/// photo's own edit) and the removals. An app that doesn't know them keeps them as they are; one
/// that writes them again leaves out the ones it read (see `is_removed_line`).
pub fn removed_lines(saved: Option<&Saved>, versions: &[Version]) -> Vec<String> {
    let line = |name: &str, s: &Saved| (!s.removals.is_empty()).then(|| format!("{REMOVED}{name}\t{}", crate::removals::to_field(&s.removals)));
    saved.and_then(|s| line("", s)).into_iter().chain(versions.iter().filter_map(|v| line(&clean_name(&v.name), &v.saved))).collect()
}

const REMOVED: &str = "removed\t";

pub fn is_removed_line(line: &str) -> bool {
    line.starts_with(REMOVED)
}

/// What goes together in an edit file: of the lines in one group, all are kept from one side.
fn group(line: &str) -> String {
    let mut fields = line.split('\t');
    let kind = fields.next().unwrap_or("");
    match kind {
        "rating" | "rated" | "checks" => "stars".to_owned(),
        "settings" | "named" | "phone" => "edit".to_owned(),
        // (A removal's line starts with the version it belongs to, none for the edit itself.)
        "removed" | "version" => match fields.next().unwrap_or("") {
            "" => "edit".to_owned(),
            name => format!("version\t{name}"),
        },
        other => other.to_owned(),
    }
}

/// `ours`, about to be written over `disk`, with what was put in that file since it was `before`
/// (the text last read or written here, empty when none was seen) and isn't touched here: an
/// edit saved by another device, or one that could not be read at the time. Where both changed
/// the same thing, ours counts. None when there is nothing to take over.
pub fn with_changes_since(before: &str, ours: &str, disk: &str) -> Option<String> {
    if disk.trim().is_empty() || disk == before || disk == ours {
        return None;
    }
    let lines = |text: &str| -> Vec<(String, Vec<String>)> {
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for line in text.lines().skip(1).map(str::trim_end).filter(|l| !l.is_empty()) {
            let id = group(line);
            match groups.iter_mut().find(|g| g.0 == id) {
                Some(g) => g.1.push(line.to_owned()),
                None => groups.push((id, vec![line.to_owned()])),
            }
        }
        groups
    };
    let (was, mut here, there) = (lines(before), lines(ours), lines(disk));
    let of = |groups: &[(String, Vec<String>)], id: &str| groups.iter().find(|g| g.0 == id).map(|g| g.1.clone());
    let mut changed = false;
    here.retain_mut(|(id, own)| {
        let (b, d) = (of(&was, id), of(&there, id));
        if b.as_ref() != Some(own) || d.as_ref() == Some(own) {
            return true;
        }
        changed = true;
        *own = d.unwrap_or_default();
        !own.is_empty()
    });
    for (id, theirs) in there {
        // (Known before and not here any more: taken off here.)
        if of(&here, &id).is_none() && of(&was, &id).is_none() {
            here.push((id, theirs));
            changed = true;
        }
    }
    changed.then(|| {
        let first = ours.lines().next().unwrap_or(SIDECAR_HEADER);
        std::iter::once(first.to_owned()).chain(here.into_iter().flat_map(|g| g.1)).map(|l| l + "\n").collect()
    })
}

/// What a sidecar holds.
#[derive(Default)]
pub struct Sidecar {
    pub saved: Option<Saved>,
    pub rating: u8,
    /// The file says "no stars" outright (`rating` 0), as a phone does when someone takes the
    /// stars off there. A file without a `rating` line says nothing about stars.
    pub stars_cleared: bool,
    /// When a person last changed the stars (seconds since 1970) and what they were then. A
    /// `rated` line; it counts only while the stars are still those (see `stars_time`).
    pub rated: Option<(u64, u8)>,
    pub versions: Vec<Version>,
    /// Keywords, in the order added.
    pub keywords: Vec<String>,
    /// Names of the people in the photo (see people.rs); plain words, no face data.
    pub people: Vec<String>,
    /// The edit came from Develop mobile: the phone's name and when it was saved there
    /// (seconds since 1970). A `phone` line; cleared when the photo is edited here again.
    pub phone: Option<(String, u64)>,
    /// The version shown for the photo (a `star` line naming it), set by Develop mobile; kept
    /// as it is here.
    pub star: Option<String>,
    /// Quick rating: how many of the stars it gave, and which checks have counted for the
    /// photo (each counts once, ever). A `checks` line; see `Checks`.
    pub checks: Checks,
    /// Lines this version doesn't know (written by a newer Develop or by Develop mobile): kept
    /// as they are, in order. The version 2 lines read below (`named`, `source`, `history`,
    /// `lr`) are kept here too, so every writer carries them over as they are; so are the
    /// `keyword` lines, which say when each keyword was added or taken off (keywords.rs).
    pub other: Vec<String>,
    /// Version 2 (see `named_line`): keys in the `named` line this version doesn't know.
    pub named_extra: Vec<(String, String)>,
    /// Where the edit came from: a kind (`preset`, `import`, `copy`, `auto`) and a name.
    pub source: Option<(String, String)>,
    /// What was done to the photo, oldest first.
    pub history: Vec<History>,
    /// Imported values that Develop doesn't apply yet, by the names they came with
    /// (`Temperature`, `Texture`...), kept so they can be applied once Develop can.
    pub lr: Vec<(String, String)>,
}

impl Sidecar {
    /// When a person gave the stars the photo has now. None when that isn't known: files from
    /// before 0.6.6, and stars changed since by an app that doesn't write the time. 0: nobody
    /// gave any (Quick rating may have).
    pub fn stars_time(&self) -> Option<u64> {
        self.rated.filter(|(_, stars)| *stars == self.rating).map(|(time, _)| time)
    }

    /// Whether the file says anything about stars.
    fn says_stars(&self) -> bool {
        self.rating > 0 || self.stars_cleared || self.rated.is_some()
    }
}

/// The `rated` line: when a person gave the stars, and how many there are.
pub fn rated_line(time: u64, stars: u8) -> String {
    format!("rated\t{time}\t{stars}")
}

/// The time to note for stars Quick rating changed to `stars`. They are not a person's, so they
/// never count as newer than stars someone gave: the time stays that person's, or 0 when nobody
/// gave any. None (not known) stays so.
pub fn quick_stars_time(before: Option<u64>, stars_before: u8) -> Option<u64> {
    before.or((stars_before == 0).then_some(0))
}

/// The time to note for stars a person changes now, `before` being the time noted for the ones
/// they saw: later than that in any case, also when a clock was wrong.
pub fn stars_changed_now(before: Option<u64>) -> u64 {
    crate::clock::now().max(before.map_or(0, |t| t.saturating_add(1)))
}

/// One `history` line: when (seconds since 1970), which app (`Develop 0.6.2 Windows`, `Develop
/// mobile Android`...), and what was done, in a few words.
#[derive(Clone, Debug, PartialEq)]
pub struct History {
    pub time: u64,
    pub app: String,
    pub action: String,
}

/// What Quick rating has done to a photo: `stars` of its stars came from Quick rating, and
/// `counted` are the checks that gave them (focus, exposure, eyes, burst, edge). When someone
/// sets the stars themselves, the stars become theirs (`stars` 0) and the checks stay counted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checks {
    pub stars: u8,
    pub counted: Vec<String>,
}

impl Checks {
    pub fn is_empty(&self) -> bool {
        self.stars == 0 && self.counted.is_empty()
    }

    /// The `checks` line, or None when there is nothing to record.
    pub fn line(&self) -> Option<String> {
        (!self.is_empty()).then(|| format!("checks\t{}\t{}", self.stars, self.counted.join(",")))
    }

    pub fn parse(rest: &str) -> Checks {
        let (stars, list) = rest.split_once('\t').unwrap_or((rest, ""));
        let mut counted: Vec<String> = Vec::new();
        for c in list.split(',').map(|c| c.trim().to_ascii_lowercase()).filter(|c| !c.is_empty() && c.chars().all(|ch| ch.is_ascii_alphanumeric())) {
            if !counted.contains(&c) {
                counted.push(c);
            }
        }
        Checks { stars: stars.trim().parse::<u8>().unwrap_or(0).min(5), counted }
    }
}

/// Lines `parse_sidecar` reads itself; any other line is kept in `Sidecar::other`.
const KNOWN_LINES: [&str; 9] = ["settings\t", "rating\t", "rated\t", "keywords\t", "people\t", "star\t", "phone\t", "version\t", "checks\t"];

/// Words for the keywords and people lines: no tabs or line breaks, at most 60 characters, no
/// empty ones, and no repeats (ignoring case).
pub fn clean_words(words: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in words {
        let w = clean_name(&w);
        if !w.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&w)) {
            out.push(w);
        }
    }
    out
}

pub fn parse_sidecar(text: &str) -> Sidecar {
    let mut out = Sidecar::default();
    let (mut settings_fields, mut named) = (None, None);
    let mut removed: Vec<(String, Vec<crate::removals::Removal>)> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("settings\t") {
            out.saved = parse_line(&format!("photo\t{rest}")).map(|(_, s)| s);
            settings_fields = Some(rest.trim_end_matches('\r').to_owned());
        } else if let Some(stars) = line.strip_prefix("rating\t") {
            let stars = stars.trim().parse::<u8>();
            out.stars_cleared = stars == Ok(0);
            out.rating = stars.unwrap_or(0).min(5);
        } else if let Some(rest) = line.strip_prefix("rated\t") {
            out.rated = rest.split_once('\t').and_then(|(time, stars)| Some((time.trim().parse().ok()?, stars.trim().parse().ok()?)));
        } else if let Some(rest) = line.strip_prefix("keywords\t") {
            out.keywords = clean_words(rest.split('\t').map(str::to_owned));
        } else if let Some(rest) = line.strip_prefix("people\t") {
            out.people = clean_words(rest.split('\t').map(str::to_owned));
        } else if let Some(name) = line.strip_prefix("star\t") {
            out.star = Some(clean_name(name)).filter(|n| !n.is_empty());
        } else if let Some(rest) = line.strip_prefix("phone\t") {
            let (name, time) = rest.rsplit_once('\t').unwrap_or((rest, "0"));
            out.phone = Some((clean_name(name), time.trim().parse().unwrap_or(0)));
        } else if let Some(rest) = line.strip_prefix("checks\t") {
            out.checks = Checks::parse(rest);
        } else if let Some(rest) = line.strip_prefix("version\t") {
            // version <tab> name <tab> time <tab> settings fields
            let mut parts = rest.splitn(3, '\t');
            if let (Some(name), Some(time), Some(fields)) = (parts.next(), parts.next(), parts.next()) {
                if let Some((_, saved)) = parse_line(&format!("photo\t{fields}")) {
                    out.versions.push(Version { name: clean_name(name), time: time.trim().parse().unwrap_or(0), saved });
                }
            }
        } else if !line.trim().is_empty() && line != SIDECAR_HEADER && !line.starts_with("Develop settings") && !KNOWN_LINES.iter().any(|k| line.starts_with(k)) {
            let line = line.trim_end_matches('\r');
            // Version 2 lines: read, and kept in `other` as well so writers carry them over.
            if let Some(rest) = line.strip_prefix("named\t") {
                named = Some(parse_named(rest));
            } else if let Some(rest) = line.strip_prefix(REMOVED) {
                if let Some((name, field)) = rest.split_once('\t') {
                    removed.push((clean_name(name), crate::removals::from_field(field)));
                }
            } else if let Some(rest) = line.strip_prefix("source\t") {
                let (kind, name) = rest.split_once('\t').unwrap_or((rest, ""));
                out.source = Some((clean_name(kind), clean_name(name)));
            } else if let Some(rest) = line.strip_prefix("history\t") {
                let mut f = rest.splitn(3, '\t');
                if let (Some(time), Some(app), Some(action)) = (f.next(), f.next(), f.next()) {
                    out.history.push(History { time: time.trim().parse().unwrap_or(0), app: clean_name(app), action: action.trim().to_owned() });
                }
            } else if let Some(rest) = line.strip_prefix("lr\t") {
                out.lr.extend(rest.split('\t').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())));
            }
            out.other.push(line.to_owned());
        }
    }
    // Someone took the stars off (a computer writes no `rating 0`).
    if out.rating == 0 && out.stars_time().is_some_and(|t| t > 0) {
        out.stars_cleared = true;
    }
    // A `named` line stands when there is no `settings` line (a version 2 file), or when the
    // `settings` line is the one it was written with; otherwise an app that doesn't know
    // `named` lines changed the edit since, and the `settings` line wins.
    if let Some((saved, base, extra)) = named {
        let current = match (&settings_fields, &base) {
            (None, _) => true,
            (Some(fields), Some(base)) => fields_check(fields) == *base,
            (Some(_), None) => false,
        };
        if current && saved.is_some() {
            out.saved = saved;
        }
        out.named_extra = extra;
    }
    // The first line for an edit counts: when a phone's file is taken in, ours come first.
    for (name, removals) in removed.into_iter().rev() {
        if name.is_empty() {
            if let Some(s) = &mut out.saved {
                s.removals = removals;
            }
        } else if let Some(v) = out.versions.iter_mut().find(|v| v.name == name) {
            v.saved.removals = removals;
        }
    }
    out
}

/// The lines about keywords once a phone's file is taken in: the newest change to each counts
/// (see keywords.rs).
fn keywords_of(mine: &Sidecar, theirs: &Sidecar) -> Vec<String> {
    let (words, changes) = crate::keywords::merged((&mine.keywords, &mine.other), (&theirs.keywords, &theirs.other), None);
    let mut lines = Vec::new();
    if !words.is_empty() {
        lines.push(format!("keywords\t{}", words.join("\t")));
    }
    lines.extend(changes);
    lines
}

/// Lines either side doesn't know, ours first, each once. (Not those of `keywords_of`, nor those
/// of `removed_lines`, which are written again from the edits they belong to.)
fn other_lines(mine: &Sidecar, theirs: &Sidecar) -> Vec<String> {
    let mut out = mine.other.clone();
    for l in &theirs.other {
        if !out.contains(l) {
            out.push(l.clone());
        }
    }
    out.retain(|l| !is_removed_line(l));
    crate::keywords::without_changes(out)
}

/// A photo's edit as it opens before anyone edits it: Temperature at `kelvin` (0 = as shot,
/// worked out when the photo opens), the profile new photos open with, and every other setting
/// at its starting value. `finished`: a JPEG or other finished picture (already sharpened).
/// Quarter turns 255: the camera's own orientation.
pub fn starting(kelvin: f32, finished: bool) -> Saved {
    let mut sharpen = SHARPEN_DEFAULT;
    if finished {
        sharpen[0] = 0.0;
    }
    let mut values = crate::edit::Adjust::default().to_array();
    values[0] = kelvin;
    Saved {
        values,
        quarter_turns: 255,
        profile: DEFAULT_PROFILE.to_owned(),
        denoise: false,
        crop: crate::crop::FULL,
        angle: 0.0,
        sharpen,
        tint: 0.0,
        presence: [0.0; 3],
        lens: crate::lens::LensSettings::default(),
        spots: Vec::new(),
        curve: crate::tone::identity_curve(),
        regions: [0.0; 4],
        hsl: [[0.0; 8]; 3],
        mono: false,
        mono_mix: [0.0; 8],
        masks: Vec::new(),
        transform: crate::transform::DEFAULT,
        shadow_fade: SHADOW_FADE_DEFAULT,
        denoise_amount: DENOISE_AMOUNT_DEFAULT,
        removals: Vec::new(),
    }
}

/// `starting` as an edit file.
pub fn starting_file(kelvin: f32, finished: bool) -> String {
    format!("{SIDECAR_HEADER}\nsettings\t{}\n", saved_fields(&starting(kelvin, finished)))
}

/// Whether an edit file holds something this version can't read: made by a newer Develop,
/// damaged, or not an edit file at all. Such a file must never be written over: whatever is in
/// it would be lost. An empty file holds nothing.
pub fn unreadable(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    let first = text.lines().next().unwrap_or("").trim_end();
    if !matches!(first, SIDECAR_HEADER | SIDECAR_HEADER_V2) {
        // A later kind of file; or, with no header, nothing Develop knows.
        if first.starts_with("Develop settings") || !text.lines().any(|l| KNOWN_LINES.iter().any(|k| l.starts_with(k))) {
            return true;
        }
    }
    // The photo's own edit is there, but damaged. (A damaged version beside a good edit doesn't
    // stop the photo being edited.)
    text.lines().any(|l| l.starts_with("settings\t") || l.starts_with("named\t")) && parse_sidecar(text).saved.is_none()
}

/// The text of an edit file on the disk: None when there is none (or it is empty). An error, in
/// words for the user, when there is one that can't be read (see `unreadable`), or that the disk
/// won't give: it is still there, so it must not be taken for a photo without edits.
pub fn read_file(file: &Path) -> Result<Option<String>, String> {
    let said = |why: &str| format!("this photo's edit file ({}) {why}, so it was left as it is", file.file_name().unwrap_or_default().to_string_lossy());
    match std::fs::read(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(said(&format!("could not be opened ({e})"))),
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) if text.trim().is_empty() => Ok(None),
            Ok(text) if !unreadable(&text) => Ok(Some(text)),
            _ => Err(said("is damaged or was made by a newer version of Develop")),
        },
    }
}

/// Whether `text` is an edit file Develop can use: the header, then settings (or at least a
/// rating, keywords, versions, or a keyword taken off). What Develop mobile sends the server must be one.
pub fn is_edit_file(text: &str) -> bool {
    if !matches!(text.lines().next().map(str::trim_end), Some(SIDECAR_HEADER | SIDECAR_HEADER_V2)) {
        return false;
    }
    let side = parse_sidecar(text);
    if unreadable(text) {
        return false;
    }
    side.saved.is_some() || side.rating > 0 || side.stars_cleared || !side.keywords.is_empty() || !side.versions.is_empty() || crate::keywords::any_change(&side.other)
}

/// A photo's edit file with an edit made on a phone taken in: the phone's settings become the
/// photo's; every device's edit is kept as a version named after that device (`here` is this
/// computer's name): what the photo had here before, and the phone's, each replacing that
/// device's earlier version. Stars given or taken off on the phone are the photo's, unless they
/// were changed here later (see `stars_of`); so with each keyword added or taken off; a `phone` line
/// says which phone and when. None when `ours` already holds this phone edit or a newer one.
pub fn with_phone_edit(ours: &str, phone_text: &str, phone: &str, saved_at: u64, here: &str) -> Option<String> {
    let mine = parse_sidecar(ours);
    if mine.phone.as_ref().is_some_and(|(_, t)| *t >= saved_at) {
        return None;
    }
    let theirs = parse_sidecar(phone_text);
    if theirs.saved.is_some() && theirs.saved == mine.saved {
        return Some(versions_only(&mine, &theirs, saved_at));
    }
    let mut lines = vec![SIDECAR_HEADER.to_owned()];
    let settings = theirs.saved.clone().or_else(|| mine.saved.clone());
    if let Some(s) = &settings {
        lines.push(format!("settings\t{}", saved_fields(s)));
    }
    lines.extend(stars_of(&mine, &theirs, false));
    lines.extend(keywords_of(&mine, &theirs));
    if !mine.people.is_empty() {
        lines.push(format!("people\t{}", mine.people.join("\t")));
    }
    // The phone's versions by name: one edited on the phone comes back with a later time and
    // replaces the copy here, rather than standing beside it as a second one of the same name.
    let mut versions = mine.versions.clone();
    for v in &theirs.versions {
        let newest_here = versions.iter().filter(|m| m.name == v.name).map(|m| m.time).max();
        if newest_here.is_none_or(|t| v.time >= t) {
            versions.retain(|m| m.name != v.name);
            versions.push(v.clone());
        }
    }
    // One version per device, named after it: a later edit on the same device replaces it.
    let mut keep = |name: &str, saved: &Saved, time: u64| {
        let name = clean_name(name);
        versions.retain(|v| v.name != name);
        versions.push(Version { name, time, saved: saved.clone() });
    };
    if let (Some(before), Some(after)) = (&mine.saved, &theirs.saved) {
        // The edit made here, unless the phone only took it over unchanged or it is kept already.
        if before != after && !mine.versions.iter().any(|v| v.saved == *before) {
            keep(here, before, now_seconds());
        }
    }
    if let Some(after) = &theirs.saved {
        keep(phone, after, saved_at);
    }
    for v in &versions {
        lines.push(format!("version\t{}\t{}\t{}", clean_name(&v.name), v.time, saved_fields(&v.saved)));
    }
    if let Some(star) = theirs.star.as_ref().or(mine.star.as_ref()) {
        lines.push(format!("star\t{}", clean_name(star)));
    }
    lines.push(format!("phone\t{}\t{saved_at}", clean_name(phone)));
    lines.extend(removed_lines(settings.as_ref(), &versions));
    lines.extend(other_lines(&mine, &theirs));
    Some(lines.join("\n") + "\n")
}

/// The lines about stars once a phone's file is taken in. When both sides say when their stars
/// were given, the newest are the photo's. Otherwise the phone's are, and a phone file that says
/// nothing about stars leaves the ones here, or clears them when `silence_clears` (phone apps
/// from before a file could say so) and it isn't known when the ones here were given.
fn stars_of(mine: &Sidecar, theirs: &Sidecar, silence_clears: bool) -> Vec<String> {
    let phones = match (mine.stars_time(), theirs.stars_time()) {
        (Some(here), Some(there)) => there >= here,
        (Some(_), None) => theirs.says_stars(),
        (None, _) => silence_clears || theirs.rating > 0 || theirs.stars_cleared,
    };
    let from = if phones { theirs } else { mine };
    let mut checks = from.checks.clone();
    // No stars left, so none of them Quick rating's; its checks stay counted.
    if phones && theirs.rating == 0 && theirs.stars_cleared {
        checks.stars = 0;
        if checks.counted.is_empty() {
            checks.counted = mine.checks.counted.clone();
        }
    }
    let mut lines = Vec::new();
    if from.rating > 0 {
        lines.push(format!("rating\t{}", from.rating));
    }
    lines.extend(from.stars_time().map(|t| rated_line(t, from.rating)));
    lines.extend(checks.line());
    lines
}

/// Whether `ours` (the edit file beside the photo) already holds the phone edit `phone_text`
/// (saved by `phone` at `saved_at`), merged by Develop and maybe changed since: taking it in
/// again would change nothing that matters (the edit, versions, rating, keywords, star). The
/// server then gives phones `ours`, which is newer, instead of the phone's own copy.
pub fn holds_phone_edit(ours: &str, phone_text: &str, phone: &str, saved_at: u64) -> bool {
    let Some(merged) = with_phone_edit(ours, phone_text, phone, saved_at, "") else { return true };
    let (a, b) = (parse_sidecar(&merged), parse_sidecar(ours));
    // Taken in as the phone's version, and the photo edited here since: ours is the newer edit.
    let edit = parse_sidecar(phone_text).saved;
    if b.versions.iter().any(|v| v.name == clean_name(phone) && v.time >= saved_at && Some(&v.saved) == edit.as_ref()) {
        return true;
    }
    let versions = |s: &Sidecar| s.versions.iter().map(|v| (v.name.clone(), v.saved.clone())).collect::<Vec<_>>();
    a.saved == b.saved && versions(&a) == versions(&b) && a.rating == b.rating && a.keywords == b.keywords && a.star == b.star
}

/// A phone edit that leaves the main edit as it is: a version edited, added or deleted on the
/// phone. The phone's list of versions is taken as it is (it started from this file), except
/// versions here that it doesn't have and that were saved here after the phone saved (made or
/// edited meanwhile), which stay. No version for the phone, and the photo is not marked as
/// edited on it. Its rating is taken as it is, unless the stars were changed here later, so taking
/// them off on the phone clears them here too; keywords as for any phone edit.
fn versions_only(mine: &Sidecar, theirs: &Sidecar, saved_at: u64) -> String {
    let mut lines = vec![SIDECAR_HEADER.to_owned()];
    if let Some(s) = &mine.saved {
        lines.push(format!("settings\t{}", saved_fields(s)));
    }
    lines.extend(stars_of(mine, theirs, true));
    lines.extend(keywords_of(mine, theirs));
    if !mine.people.is_empty() {
        lines.push(format!("people\t{}", mine.people.join("\t")));
    }
    let mut versions = theirs.versions.clone();
    for v in &mine.versions {
        match versions.iter_mut().find(|t| t.name == v.name) {
            // A version both have: the one saved last wins (edited here after the phone last
            // read the file, the phone's copy is the older one).
            Some(t) if v.time > t.time => *t = v.clone(),
            Some(_) => {}
            None if v.time > saved_at => versions.push(v.clone()),
            None => {}
        }
    }
    for v in &versions {
        lines.push(format!("version\t{}\t{}\t{}", clean_name(&v.name), v.time, saved_fields(&v.saved)));
    }
    if let Some(star) = theirs.star.as_ref().or(mine.star.as_ref()) {
        lines.push(format!("star\t{}", clean_name(star)));
    }
    if let Some((name, time)) = &mine.phone {
        lines.push(format!("phone\t{}\t{time}", clean_name(name)));
    }
    lines.extend(removed_lines(mine.saved.as_ref(), &versions));
    lines.extend(other_lines(mine, theirs));
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod removed_tests {
    use super::*;
    use crate::removals::{Removal, Stroke, Way};

    fn removed(x: f32, name: &str) -> Vec<Removal> {
        vec![Removal { strokes: vec![Stroke { points: vec![[x, 0.5]], radius: 0.05, erase: false }], way: Way::Network, fills: [name.into(), String::new()] }]
    }

    fn file(saved: &Saved, versions: &[Version]) -> String {
        let mut lines = vec![SIDECAR_HEADER.to_owned(), format!("settings\t{}", saved_fields(saved))];
        lines.extend(versions.iter().map(|v| format!("version\t{}\t{}\t{}", v.name, v.time, saved_fields(&v.saved))));
        lines.extend(removed_lines(Some(saved), versions));
        lines.join("\n") + "\n"
    }

    #[test]
    fn each_edit_keeps_what_was_removed_from_it() {
        let main = Saved { removals: removed(0.25, "aa"), ..starting(5200.0, false) };
        let versions = [
            Version { name: "Warm".into(), time: 5, saved: Saved { removals: removed(0.75, "bb"), ..starting(6000.0, false) } },
            Version { name: "Plain".into(), time: 6, saved: starting(5000.0, false) },
        ];
        let side = parse_sidecar(&file(&main, &versions));
        assert_eq!(side.saved.as_ref(), Some(&main));
        assert_eq!(side.versions, versions);
        // Kept as well by an app that doesn't know the lines: they are among the others.
        assert_eq!(side.other.iter().filter(|l| is_removed_line(l)).count(), 2);
        // The version is gone (deleted by such an app): its line means nothing.
        let orphan = file(&main, &versions).lines().filter(|l| !l.starts_with("version\tWarm")).collect::<Vec<_>>().join("\n");
        assert_eq!(parse_sidecar(&orphan).versions, versions[1..]);
    }

    #[test]
    fn a_phones_edit_brings_its_own_removals_and_ours_go_to_the_version_kept() {
        let ours = Saved { removals: removed(0.25, "aa"), ..starting(5200.0, false) };
        let mut theirs = Saved { removals: removed(0.75, "bb"), ..starting(5200.0, false) };
        theirs.values[1] = 1.0;
        let merged = parse_sidecar(&with_phone_edit(&file(&ours, &[]), &file(&theirs, &[]), "Pixel", 100, "Studio PC").unwrap());
        assert_eq!(merged.saved.as_ref(), Some(&theirs));
        let version = |n: &str| merged.versions.iter().find(|v| v.name == n).map(|v| v.saved.clone());
        assert_eq!(version("Studio PC"), Some(ours.clone()));
        assert_eq!(version("Pixel"), Some(theirs));
        assert_eq!(merged.other.iter().filter(|l| is_removed_line(l)).count(), 3);
    }
}

#[cfg(test)]
mod named_tests {
    use super::*;

    #[test]
    fn ai_denoise_amount_is_kept_and_older_lines_use_all_of_it() {
        let mut s = starting(5200.0, true);
        s.denoise_amount = 60.0;
        let line = format!("a.ARW\t{}", saved_fields(&s));
        assert_eq!(parse_line(&line).unwrap().1.denoise_amount, 60.0);
        // A line from before 0.6.3 ends one field earlier.
        let older = line.rsplit_once('\t').unwrap().0.to_owned();
        assert_eq!(parse_line(&older).unwrap().1.denoise_amount, DENOISE_AMOUNT_DEFAULT);
    }

    fn edited() -> Saved {
        let mut s = starting(5200.0, false);
        s.values[1] = 0.7;
        s.values[6] = -35.0;
        s.crop = [0.1, 0.05, 0.9, 0.95];
        s.tint = 8.0;
        s.presence = [10.0, -5.0, 3.0];
        s.lens.profile = "Some, lens = 24-70".to_owned();
        s.curve = vec![[0.0, 0.0], [0.25, 0.2], [1.0, 1.0]];
        s.hsl[0][2] = 15.0;
        s.sharpen[4] = 22.0;
        s.shadow_fade = 60.0;
        s
    }

    #[test]
    fn the_named_keys_cover_every_settings_field() {
        // If a field is added to the settings line, this fails until NAMED (and FIELDS) say
        // where it goes.
        assert_eq!(saved_fields(&edited()).split('\t').count(), FIELDS);
        let mut covered = [false; FIELDS];
        for (_, start, count) in NAMED {
            for slot in covered.iter_mut().skip(start).take(count) {
                assert!(!*slot, "a field named twice");
                *slot = true;
            }
        }
        assert!(covered.iter().all(|c| *c), "a field without a name: {covered:?}");
    }

    #[test]
    fn a_version_2_file_reads_the_same_edit() {
        let s = edited();
        let v2 = format!("{SIDECAR_HEADER_V2}\n{}\nrating\t4\n", named_line(&s, &[]));
        let side = parse_sidecar(&v2);
        assert_eq!(side.saved.as_ref(), Some(&s));
        assert_eq!(side.rating, 4);
        assert!(is_edit_file(&v2));
    }

    #[test]
    fn a_named_line_beside_settings_gives_way_when_settings_changed_since() {
        let s = edited();
        let named = named_line(&s, &[("future_slider".to_owned(), "12".to_owned())]);
        let both = format!("{SIDECAR_HEADER}\nsettings\t{}\n{named}\n", saved_fields(&s));
        let side = parse_sidecar(&both);
        assert_eq!(side.saved.as_ref(), Some(&s));
        assert_eq!(side.named_extra, [("future_slider".to_owned(), "12".to_owned())]);
        assert_eq!(side.other, [named.clone()], "kept for writers that don't know it");
        // An older app changed the exposure and kept the named line as it was: the settings
        // line wins.
        let mut later = s.clone();
        later.values[1] = -1.0;
        let stale = format!("{SIDECAR_HEADER}\nsettings\t{}\n{named}\n", saved_fields(&later));
        assert_eq!(parse_sidecar(&stale).saved.as_ref(), Some(&later));
    }

    #[test]
    fn source_history_and_imported_values_are_read_and_kept() {
        let text = format!(
            "{SIDECAR_HEADER}\nsource\timport\tDSC01234.xmp\nhistory\t1766300000\tDevelop 0.6.2 Windows\tImported settings\nlr\tTexture=12\tGrainAmount=20\n"
        );
        let side = parse_sidecar(&text);
        assert_eq!(side.source, Some(("import".to_owned(), "DSC01234.xmp".to_owned())));
        assert_eq!(side.history, [History { time: 1766300000, app: "Develop 0.6.2 Windows".to_owned(), action: "Imported settings".to_owned() }]);
        assert_eq!(side.lr, [("Texture".to_owned(), "12".to_owned()), ("GrainAmount".to_owned(), "20".to_owned())]);
        assert_eq!(side.other.len(), 3);
    }
}

#[cfg(test)]
mod phone_tests {
    use super::*;

    #[test]
    fn quick_rating_lines_are_read_and_kept_through_a_phone_edit() {
        let ours = format!("{SIDECAR_HEADER}\nrating\t3\nchecks\t1\tfocus,exposure\nfuture\tsomething new\n");
        let side = parse_sidecar(&ours);
        assert_eq!((side.rating, side.checks.stars), (3, 1));
        assert_eq!(side.checks.counted, ["focus", "exposure"]);
        assert_eq!(side.other, ["future\tsomething new"]);
        // A phone edit without a rating keeps ours, with its Quick rating stars and lines we
        // don't know yet.
        let phone = format!("{SIDECAR_HEADER}\nkeywords\tbeach\n");
        let merged = parse_sidecar(&with_phone_edit(&ours, &phone, "phone", 10, "here").unwrap());
        assert_eq!((merged.rating, merged.checks.stars, merged.other.len()), (3, 1, 1));
        // A rating set on the phone wins, with the phone's Quick rating line (none).
        let phone = format!("{SIDECAR_HEADER}\nrating\t5\n");
        let merged = parse_sidecar(&with_phone_edit(&ours, &phone, "phone", 10, "here").unwrap());
        assert_eq!((merged.rating, merged.checks.stars), (5, 0));
    }

    #[test]
    fn an_edit_made_here_after_the_phones_is_the_one_phones_get() {
        let f = |ev: f32| { let mut s = starting(5200.0, false); s.values[1] = ev; saved_fields(&s) };
        let phone = format!("{SIDECAR_HEADER}\nsettings\t{}\n", f(1.0));
        let taken = with_phone_edit(&format!("{SIDECAR_HEADER}\nsettings\t{}\n", f(0.0)), &phone, "Pixel", 10, "PC").unwrap();
        // The computer changes the edit and drops the phone line, as settings.rs does.
        let later = taken.lines().filter(|l| !l.starts_with("phone\t")).map(|l| if l.starts_with("settings\t") { format!("settings\t{}", f(2.0)) } else { l.to_owned() }).collect::<Vec<_>>().join("\n");
        assert!(holds_phone_edit(&later, &phone, "Pixel", 10), "the phone gets the edit made here");
        assert!(!holds_phone_edit(&later, &format!("{SIDECAR_HEADER}\nsettings\t{}\n", f(3.0)), "Pixel", 20), "a newer one from the phone is still the phone's");
    }

    #[test]
    fn stars_cleared_on_the_phone_with_an_edit_stay_cleared() {
        let fields = |ev: f32| {
            let mut s = starting(5200.0, false);
            s.values[1] = ev;
            saved_fields(&s)
        };
        let ours = format!("{SIDECAR_HEADER}\nsettings\t{}\nrating\t3\nchecks\t1\tfocus\n", fields(0.0));
        // Cleared: the phone says so.
        let phone = format!("{SIDECAR_HEADER}\nsettings\t{}\nrating\t0\nchecks\t0\tfocus\n", fields(1.0));
        let text = with_phone_edit(&ours, &phone, "Pixel", 10, "PC").unwrap();
        let merged = parse_sidecar(&text);
        assert_eq!((merged.rating, merged.checks.stars), (0, 0), "{text}");
        assert_eq!(merged.checks.counted, ["focus"], "a check that counted stays counted");
        // Nothing said about stars: the ones here stay.
        let phone = format!("{SIDECAR_HEADER}\nsettings\t{}\n", fields(1.0));
        let merged = parse_sidecar(&with_phone_edit(&ours, &phone, "Pixel", 10, "PC").unwrap());
        assert_eq!((merged.rating, merged.checks.stars), (3, 1));
        // Stars cleared on a photo that has nothing else is an edit file too.
        assert!(is_edit_file(&format!("{SIDECAR_HEADER}\nrating\t0\n")));
        assert!(!is_edit_file(&format!("{SIDECAR_HEADER}\n")));
    }

    #[test]
    fn the_newest_stars_count() {
        let file = |stars: &str| format!("{SIDECAR_HEADER}\n{stars}");
        let settings = |ev: f32| { let mut s = starting(5200.0, false); s.values[1] = ev; format!("settings\t{}\n", saved_fields(&s)) };
        let (old, new) = ("rating\t2\nrated\t100\t2\n", "rating\t4\nrated\t200\t4\n");
        let cleared = "rating\t0\nrated\t300\t0\n";
        // With an edit of the photo, and with the photo's edit as it was.
        for (here, there) in [(0.0, 1.0), (0.0, 0.0)] {
            let taken = |ours: &str, theirs: &str| {
                let (ours, theirs) = (file(&(settings(here) + ours)), file(&(settings(there) + theirs)));
                let text = with_phone_edit(&ours, &theirs, "Pixel", 1000, "PC").unwrap();
                assert!(holds_phone_edit(&text, &theirs, "Pixel", 1000));
                let side = parse_sidecar(&text);
                (side.rating, side.stars_time())
            };
            assert_eq!(taken(old, new), (4, Some(200)));
            assert_eq!(taken(new, old), (4, Some(200)), "changed here after the phone's");
            assert_eq!(taken(cleared, new), (0, Some(300)), "taken off here since");
            assert_eq!(taken(new, cleared), (0, Some(300)));
            assert_eq!(taken(new, ""), (4, Some(200)), "the phone says nothing");
            // One side doesn't say when: as before there were times, the phone's.
            assert_eq!(taken(new, "rating\t1\n"), (1, None));
            assert_eq!(taken("rating\t1\n", old), (2, Some(100)));
            // An app that doesn't know the line changed the stars and left it: not a time for them.
            assert_eq!(taken(new, "rating\t5\nrated\t100\t2\n"), (5, None));
            // Quick rating's stars (nobody's: time 0) give way to a person's, whenever given.
            assert_eq!(taken("rating\t1\nrated\t0\t1\nchecks\t1\tfocus\n", old), (2, Some(100)));
            assert_eq!(taken(old, "rating\t1\nrated\t0\t1\nchecks\t1\tfocus\n"), (2, Some(100)));
        }
        assert_eq!((quick_stars_time(Some(50), 3), quick_stars_time(None, 0), quick_stars_time(None, 3)), (Some(50), Some(0), None));
        let far = now_seconds() + 1_000_000;
        assert_eq!(stars_changed_now(Some(far)), far + 1, "a change of stars someone saw is later than they are");
        assert!(is_edit_file(&file("rated\t300\t0\n")), "stars taken off is something to know");
    }

    #[test]
    fn a_version_edited_on_the_phone_replaces_its_copy_here() {
        let base = parse_line("p\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\tDefault").unwrap().1;
        let fields = |ev: f32| { let mut s = base.clone(); s.values[1] = ev; saved_fields(&s) };
        let ours = format!("{SIDECAR_HEADER}\nsettings\t{}\nversion\tVersion 1\t100\t{}\nversion\tVersion 1\t150\t{}\n", fields(0.5), fields(0.0), fields(0.2));
        let phone = format!("{SIDECAR_HEADER}\nsettings\t{}\nversion\tVersion 1\t200\t{}\n", fields(-1.0), fields(-1.8));
        let out = parse_sidecar(&with_phone_edit(&ours, &phone, "Phone", 200, "PC").unwrap());
        let ones: Vec<&Version> = out.versions.iter().filter(|v| v.name == "Version 1").collect();
        assert_eq!(ones.len(), 1, "one Version 1, not three");
        assert_eq!(ones[0].time, 200);
        assert_eq!(ones[0].saved.values[1], -1.8);
    }

    #[test]
    fn version_changes_alone_make_no_phone_version() {
        let main = parse_line("p\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\tDefault").unwrap().1;
        let mut other = main.clone();
        other.values[1] = 0.5;
        let (m, o) = (saved_fields(&main), saved_fields(&other));
        let ours = format!("{SIDECAR_HEADER}\nsettings\t{m}\nrating\t3\nversion\tV a\t5\t{m}\nversion\tV b\t6\t{m}\nversion\tMade here later\t50\t{m}\n");
        // The phone edited V a, deleted V b, added Version 1; the main edit is as it was.
        let theirs = format!("{SIDECAR_HEADER}\nsettings\t{m}\nrating\t3\nversion\tV a\t20\t{o}\nversion\tVersion 1\t21\t{o}\n");
        let merged = parse_sidecar(&with_phone_edit(&ours, &theirs, "Pixel", 30, "Desk").unwrap());
        let names: Vec<&str> = merged.versions.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["V a", "Version 1", "Made here later"]);
        assert_eq!(merged.versions[0].saved, other);
        assert_eq!(merged.saved, Some(main));
        assert_eq!(merged.rating, 3);
        assert!(merged.phone.is_none());
        // Stars taken off on the phone, nothing else changed: cleared here too.
        let theirs = format!("{SIDECAR_HEADER}\nsettings\t{m}\nversion\tV a\t5\t{m}\nversion\tV b\t6\t{m}\n");
        assert_eq!(parse_sidecar(&with_phone_edit(&ours, &theirs, "Pixel", 30, "Desk").unwrap()).rating, 0);
    }

    #[test]
    fn a_version_edited_here_after_the_phone_read_the_file_is_kept() {
        let base = parse_line("p\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\tDefault").unwrap().1;
        let fields = |ev: f32| { let mut s = base.clone(); s.values[1] = ev; saved_fields(&s) };
        // The phone saved at 100 with Version 1 as it was then (time 50); Version 1 was edited
        // here at 150, after the phone read the file.
        let ours = format!("{SIDECAR_HEADER}\nsettings\t{}\nversion\tVersion 1\t150\t{}\n", fields(0.0), fields(0.7));
        let phone = format!("{SIDECAR_HEADER}\nsettings\t{}\nversion\tVersion 1\t50\t{}\nversion\tPhone look\t90\t{}\n", fields(0.0), fields(0.2), fields(-0.5));
        let out = parse_sidecar(&with_phone_edit(&ours, &phone, "Pixel", 100, "PC").unwrap());
        let v1 = out.versions.iter().find(|v| v.name == "Version 1").unwrap();
        assert_eq!((v1.time, v1.saved.values[1]), (150, 0.7), "the later edit here stays");
        assert!(out.versions.iter().any(|v| v.name == "Phone look"), "the phone's new version comes in");
        // And the other way: a version the phone edited later wins.
        let phone = format!("{SIDECAR_HEADER}\nsettings\t{}\nversion\tVersion 1\t200\t{}\n", fields(0.0), fields(-1.0));
        let out = parse_sidecar(&with_phone_edit(&ours, &phone, "Pixel", 200, "PC").unwrap());
        assert_eq!(out.versions[0].saved.values[1], -1.0);
    }

    #[test]
    fn a_file_that_took_in_the_phone_edit_holds_it() {
        let base = parse_line("p\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\tDefault").unwrap().1;
        let fields = |ev: f32| { let mut s = base.clone(); s.values[1] = ev; saved_fields(&s) };
        let ours = format!("{SIDECAR_HEADER}\nsettings\t{}\n", fields(0.0));
        let phone = format!("{SIDECAR_HEADER}\nsettings\t{}\nversion\tPhone look\t90\t{}\n", fields(0.0), fields(-0.5));
        assert!(!holds_phone_edit(&ours, &phone, "Pixel", 100));
        let merged = with_phone_edit(&ours, &phone, "Pixel", 100, "PC").unwrap();
        assert!(holds_phone_edit(&merged, &phone, "Pixel", 100));
        // Edited here since (the phone's version made warmer here, later): still holds it, and
        // the file here is the newer one.
        let later = merged.replace(&format!("Phone look\t90\t{}", fields(-0.5)), &format!("Phone look\t300\t{}", fields(0.4)));
        assert!(holds_phone_edit(&later, &phone, "Pixel", 100));
    }

    #[test]
    fn star_is_kept_through_a_phone_edit() {
        let fields = saved_fields(&parse_line("p\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\tDefault").unwrap().1);
        let ours = format!("{SIDECAR_HEADER}\nsettings\t{fields}\nstar\tV desk\n");
        let theirs = format!("{SIDECAR_HEADER}\nsettings\t{fields}\n");
        let merged = with_phone_edit(&ours, &theirs, "Pixel", 10, "Desk").unwrap();
        assert_eq!(parse_sidecar(&merged).star.as_deref(), Some("V desk"));
        let theirs = format!("{SIDECAR_HEADER}\nsettings\t{fields}\nstar\tPixel\n");
        let merged = with_phone_edit(&ours, &theirs, "Pixel", 11, "Desk").unwrap();
        assert_eq!(parse_sidecar(&merged).star.as_deref(), Some("Pixel"));
    }

    #[test]
    fn a_phone_edit_keeps_the_earlier_edit_as_a_version() {
        let mut desk = Saved { values: [0.0; VALUES], ..parse_sidecar(&format!("{SIDECAR_HEADER}\n")).saved.unwrap_or_else(|| parse_line("p\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\tDefault").unwrap().1) };
        desk.values[1] = 0.5;
        let mut phone = desk.clone();
        phone.values[1] = -1.0;
        let ours = format!("{SIDECAR_HEADER}\nsettings\t{}\nrating\t2\nkeywords\tbeach\n", saved_fields(&desk));
        let theirs = format!("{SIDECAR_HEADER}\nsettings\t{}\nkeywords\tsunset\n", saved_fields(&phone));
        let text = with_phone_edit(&ours, &theirs, "Pixel", 100, "Studio PC").unwrap();
        let side = parse_sidecar(&text);
        assert_eq!(side.saved.as_ref(), Some(&phone), "the phone's edit is the photo's now");
        assert_eq!(side.versions.len(), 2);
        assert_eq!((side.versions[0].name.as_str(), &side.versions[0].saved), ("Studio PC", &desk), "the desktop edit is kept, named after the computer");
        assert_eq!((side.versions[1].name.as_str(), &side.versions[1].saved), ("Pixel", &phone), "the phone's edit, named after the phone");
        assert_eq!(side.rating, 2);
        assert_eq!(side.keywords, vec!["beach".to_owned(), "sunset".to_owned()]);
        assert_eq!(side.phone, Some(("Pixel".to_owned(), 100)));
        assert!(with_phone_edit(&text, &theirs, "Pixel", 100, "Studio PC").is_none(), "the same phone edit is taken in once");
        // A later edit on the same phone replaces that phone's version.
        let mut again = phone.clone();
        again.values[1] = -2.0;
        let later = with_phone_edit(&text, &format!("{SIDECAR_HEADER}\nsettings\t{}\n", saved_fields(&again)), "Pixel", 200, "Studio PC").unwrap();
        let side = parse_sidecar(&later);
        assert_eq!(side.versions.iter().filter(|v| v.name == "Pixel").count(), 1);
        assert_eq!(side.versions.iter().find(|v| v.name == "Pixel").map(|v| &v.saved), Some(&again));
        assert!(!is_edit_file("{\"exposure\": 1}"));
        assert!(is_edit_file(&theirs));
    }

    #[test]
    fn what_was_put_in_the_file_meanwhile_is_kept() {
        let text = |lines: &[&str]| std::iter::once(SIDECAR_HEADER).chain(lines.iter().copied()).map(|l| format!("{l}\n")).collect::<String>();
        let disk = text(&["settings\t0\t1", "rating\t3", "keywords\tbeach", "version\tV1\t5\t0", "removed\tV1\tx", "later\tthing"]);
        // Never seen (it could not be read): only the stars given here replace the file's.
        let out = with_changes_since("", &text(&["rating\t5", "rated\t9\t5"]), &disk).unwrap();
        assert_eq!(out, text(&["rating\t5", "rated\t9\t5", "settings\t0\t1", "keywords\tbeach", "version\tV1\t5\t0", "removed\tV1\tx", "later\tthing"]));
        // Seen, and then the keywords changed elsewhere while the edit changed here.
        let before = text(&["settings\t0\t0", "rating\t3", "keywords\tsea"]);
        let there = text(&["settings\t0\t0", "rating\t3", "keywords\tsea\tsand"]);
        assert_eq!(with_changes_since(&before, &text(&["settings\t0\t7", "rating\t3", "keywords\tsea"]), &there).unwrap(), text(&["settings\t0\t7", "rating\t3", "keywords\tsea\tsand"]));
        // Taken off here: it stays off. Taken off there: off as well.
        assert_eq!(with_changes_since(&before, &text(&["settings\t0\t0"]), &there).unwrap_or_default(), "");
        assert_eq!(with_changes_since(&before, &text(&["settings\t0\t7", "rating\t3", "keywords\tsea"]), &text(&["settings\t0\t0", "rating\t3"])).unwrap(), text(&["settings\t0\t7", "rating\t3"]));
        // Changed in both places: ours. Nothing changed there, or no file: nothing to do.
        assert_eq!(with_changes_since(&before, &text(&["settings\t0\t7", "rating\t3", "keywords\tsea"]), &text(&["settings\t0\t9", "rating\t3", "keywords\tsea"])), None);
        assert_eq!(with_changes_since(&before, &text(&["rating\t1"]), &before), None);
        assert_eq!(with_changes_since(&before, &text(&["rating\t1"]), ""), None);
    }
}
