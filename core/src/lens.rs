//! A photo's lens-correction settings as an edit stores them. The corrections themselves are in
//! the engine's `lens`.

/// Where profile corrections come from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    /// A Lensfun profile when one matches, else the camera's embedded data.
    Auto,
    Lensfun,
    Embedded,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::Auto, Source::Lensfun, Source::Embedded];

    pub fn label(self) -> &'static str {
        match self {
            Source::Auto => "Auto (Lensfun / Embedded)",
            Source::Lensfun => "Lensfun XML",
            Source::Embedded => "Camera Embedded",
        }
    }

    fn code(self) -> u8 {
        self as u8
    }

    fn from_code(code: u8) -> Self {
        match code {
            1 => Source::Lensfun,
            2 => Source::Embedded,
            _ => Source::Auto,
        }
    }
}

/// A photo's lens-correction settings.
#[derive(Clone, PartialEq, Debug)]
pub struct LensSettings {
    /// "Enable Profile Corrections".
    pub enabled: bool,
    pub source: Source,
    /// Chosen Lensfun lens (`Lens::key`), or empty for the automatic match.
    pub profile: String,
    /// Strength of the profile's distortion and vignetting corrections, percent (0..200).
    pub profile_distortion: f32,
    pub profile_vignetting: f32,
    /// Manual distortion, -100..100; positive straightens barrel distortion.
    pub distortion: f32,
    /// Enlarge just enough that the correction never shows empty borders.
    pub constrain: bool,
    /// Lateral chromatic aberration, -100..100.
    pub red_cyan: f32,
    pub blue_yellow: f32,
    /// Axial (longitudinal) fringe removal, 0..100.
    pub purple_amount: f32,
    pub purple_hue: f32,
    pub green_amount: f32,
    pub green_hue: f32,
    /// Manual vignette, -100..100, and its midpoint, 0..100.
    pub vignette: f32,
    pub midpoint: f32,
}

impl Default for LensSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            source: Source::Auto,
            profile: String::new(),
            profile_distortion: 100.0,
            profile_vignetting: 100.0,
            distortion: 0.0,
            constrain: true,
            red_cyan: 0.0,
            blue_yellow: 0.0,
            purple_amount: 0.0,
            purple_hue: 50.0,
            green_amount: 0.0,
            green_hue: 50.0,
            vignette: 0.0,
            midpoint: 50.0,
        }
    }
}

impl LensSettings {
    /// The settings as text fields for the settings files (the profile key last).
    pub fn to_fields(&self) -> String {
        let numbers = [
            self.enabled as u8 as f32,
            self.source.code() as f32,
            self.profile_distortion,
            self.profile_vignetting,
            self.distortion,
            self.constrain as u8 as f32,
            self.red_cyan,
            self.blue_yellow,
            self.purple_amount,
            self.purple_hue,
            self.green_amount,
            self.green_hue,
            self.vignette,
            self.midpoint,
        ];
        let mut text: Vec<String> = numbers.iter().map(|v| v.to_string()).collect();
        text.push(self.profile.replace(['\t', '\n', '\r'], " "));
        text.join("\t")
    }

    /// Read what `to_fields` wrote; anything missing keeps its default.
    pub fn from_fields<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Self {
        let mut s = Self::default();
        let mut next = || fields.next().and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite());
        let values: Vec<Option<f32>> = (0..14).map(|_| next()).collect();
        let get = |i: usize, default: f32, lo: f32, hi: f32| values[i].map_or(default, |v| v.clamp(lo, hi));
        if values[0].is_none() {
            return s;
        }
        s.enabled = get(0, 0.0, 0.0, 1.0) > 0.5;
        s.source = Source::from_code(get(1, 0.0, 0.0, 2.0) as u8);
        s.profile_distortion = get(2, 100.0, 0.0, 200.0);
        s.profile_vignetting = get(3, 100.0, 0.0, 200.0);
        s.distortion = get(4, 0.0, -100.0, 100.0);
        s.constrain = get(5, 1.0, 0.0, 1.0) > 0.5;
        s.red_cyan = get(6, 0.0, -100.0, 100.0);
        s.blue_yellow = get(7, 0.0, -100.0, 100.0);
        s.purple_amount = get(8, 0.0, 0.0, 100.0);
        s.purple_hue = get(9, 50.0, 0.0, 100.0);
        s.green_amount = get(10, 0.0, 0.0, 100.0);
        s.green_hue = get(11, 50.0, 0.0, 100.0);
        s.vignette = get(12, 0.0, -100.0, 100.0);
        s.midpoint = get(13, 50.0, 0.0, 100.0);
        drop(next);
        s.profile = fields.next().unwrap_or("").trim().to_owned();
        s
    }
}
