//! Shot details carried from the photo file into exports.

/// What the camera recorded about the shot, read once when the file is opened.
#[derive(Clone, Debug, Default)]
pub struct PhotoMeta {
    pub make: String,
    pub model: String,
    pub lens_model: Option<String>,
    pub lens_make: Option<String>,
    pub exposure_time: Option<(u32, u32)>,
    pub fnumber: Option<(u32, u32)>,
    pub iso: Option<u32>,
    pub focal_length: Option<(u32, u32)>,
    pub exposure_bias: Option<(i32, i32)>,
    pub date_time_original: Option<String>,
    pub artist: Option<String>,
    pub copyright: Option<String>,
    pub gps: Option<Gps>,
}

#[derive(Clone, Debug, Default)]
pub struct Gps {
    /// "N" or "S", then degrees / minutes / seconds as rationals.
    pub latitude_ref: String,
    pub latitude: [(u32, u32); 3],
    /// "E" or "W".
    pub longitude_ref: String,
    pub longitude: [(u32, u32); 3],
    /// 0 = above sea level, 1 = below; metres.
    pub altitude: Option<(u8, (u32, u32))>,
}
