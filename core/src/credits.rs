//! Whose work is in Develop: one list for every device's About page, so that none forgets one.
//! README.md's Credits must name them too (a test below checks that).

/// The kinds of device Develop runs on, for what is only in some of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "phones", derive(uniffi::Enum))]
pub enum Device {
    Computer,
    Android,
    Iphone,
}

/// One line of the credits: `what` it does in Develop, whose it is (`name`), its licence, and
/// its page.
#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct Credit {
    pub what: String,
    pub name: String,
    pub license: String,
    pub link: String,
}

/// Develop itself: its licence line, for the same page.
pub const COPYRIGHT: &str = "Copyright (C) 2026 Miguel Olfindo";
/// Where Develop's own page is.
pub const HOME: &str = "https://github.com/miguelolfindo/develop";

const ALL: &[Device] = &[Device::Computer, Device::Android, Device::Iphone];
const COMPUTER: &[Device] = &[Device::Computer];
const PHONES: &[Device] = &[Device::Android, Device::Iphone];
const ANDROID: &[Device] = &[Device::Android];

/// What, whose, licence, page, and where it is.
const CREDITS: &[(&str, &str, &str, &str, &[Device])] = &[
    ("Lens profiles", "The Lensfun project", "CC BY-SA 3.0", "https://github.com/lensfun/lensfun", ALL),
    ("Colour profiles", "Made from the camera measurements in Physlight, by Weta Digital (Winquist and Thurston, 2022)", "Apache-2.0", "https://doi.org/10.5281/zenodo.6590768", ALL),
    ("Reading camera raws", "rawler, of the dnglab project", "LGPL-2.1", "https://github.com/dnglab/dnglab", COMPUTER),
    ("How Sony's own lens corrections are read", "The darktable project", "GPL-3.0", "https://github.com/darktable-org/darktable", COMPUTER),
    ("AI noise reduction", "RawNIND, by Brummer and De Vleeschouwer, as packaged by darktable-ai", "GPL-3.0", "https://github.com/darktable-org/darktable-ai", COMPUTER),
    ("Finding faces", "YuNet, by Shiqi Yu and others", "MIT", "https://github.com/opencv/opencv_zoo", COMPUTER),
    ("Recognizing people", "SFace, by Yaoyao Zhong and others", "Apache-2.0", "https://github.com/opencv/opencv_zoo", COMPUTER),
    ("Seeing whether eyes are open", "MediaPipe Face Mesh V2, by Google, as converted by fernandotonon", "Apache-2.0", "https://huggingface.co/fernandotonon/QtMeshEditor-facemesh-onnx", COMPUTER),
    ("Understanding pictures, for keywords and search", "CLIP ViT-B/32, by OpenAI, as converted by Xenova", "MIT", "https://huggingface.co/Xenova/clip-vit-base-patch32", COMPUTER),
    ("Running the AI models", "ONNX Runtime, by Microsoft, through ort", "MIT", "https://github.com/pykeio/ort", COMPUTER),
    ("Drawing photos on the graphics chip", "wgpu", "MIT or Apache-2.0", "https://github.com/gfx-rs/wgpu", ALL),
    ("Buttons, sliders and windows", "egui and eframe", "MIT or Apache-2.0", "https://github.com/emilk/egui", COMPUTER),
    ("Making the small copies of raws that phones edit", "libjxl, by the JPEG XL project, through jpegxl-rs", "BSD-3-Clause, GPL-3.0", "https://github.com/libjxl/libjxl", COMPUTER),
    ("Opening the small copies of raws", "jxl-oxide", "MIT or Apache-2.0", "https://github.com/tirr-c/jxl-oxide", ALL),
    ("Reading and writing pictures", "image, of the image-rs project", "MIT or Apache-2.0", "https://github.com/image-rs/image", ALL),
    ("The library's list", "SQLite, through rusqlite", "Public domain, MIT", "https://www.sqlite.org", ALL),
    ("Comparing names without their accents", "unicode-normalization", "MIT or Apache-2.0, Unicode-3.0", "https://github.com/unicode-rs/unicode-normalization", ALL),
    ("Working with macOS", "objc2, with changes", "MIT", "https://github.com/madsmtm/objc2", COMPUTER),
    ("Joining the app and Develop's drawing", "UniFFI, by Mozilla", "MPL-2.0", "https://github.com/mozilla/uniffi-rs", PHONES),
    ("Joining the app and Develop's drawing", "Java Native Access", "Apache-2.0", "https://github.com/java-native-access/jna", ANDROID),
    ("Buttons, sliders and screens", "Android Jetpack (AndroidX), with Compose, by Google", "Apache-2.0", "https://developer.android.com/jetpack/androidx", ANDROID),
    ("The app's language", "Kotlin, by JetBrains", "Apache-2.0", "https://github.com/JetBrains/kotlin", ANDROID),
    ("Doing work in the background", "kotlinx.coroutines, by JetBrains", "Apache-2.0", "https://github.com/Kotlin/kotlinx.coroutines", ANDROID),
    ("Small parts that Android Jetpack uses", "Guava's ListenableFuture, by Google", "Apache-2.0", "https://github.com/google/guava", ANDROID),
    ("Small parts that Android Jetpack uses", "JSpecify", "Apache-2.0", "https://github.com/jspecify/jspecify", ANDROID),
];

/// The credits for one kind of device, in the order to show them.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn credits(device: Device) -> Vec<Credit> {
    CREDITS
        .iter()
        .filter(|c| c.4.contains(&device))
        .map(|c| Credit { what: c.0.into(), name: c.1.into(), license: c.2.into(), link: c.3.into() })
        .collect()
}

/// Notices that must be shown as they are, word for word.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn notices(device: Device) -> Vec<String> {
    match device {
        Device::Computer => vec!["This product includes DNG technology under license by Adobe.".into()],
        _ => Vec::new(),
    }
}

/// Every other piece of open-source software inside, one line each: its name, licence and page.
/// (`parts.txt` is made by tools/parts.py from what the programs are really built from.)
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn parts(device: Device) -> Vec<Credit> {
    let letter = match device {
        Device::Computer => 'c',
        Device::Android => 'a',
        Device::Iphone => 'i',
    };
    include_str!("parts.txt")
        .lines()
        .filter_map(|l| {
            let mut f = l.split('|');
            let (name, license, link, on) = (f.next()?, f.next()?, f.next()?, f.next()?);
            on.contains(letter).then(|| Credit { what: String::new(), name: name.into(), license: license.into(), link: link.into() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_readme_names_everyone_too() {
        let readme = include_str!("../../README.md");
        let credits = &readme[readme.find("## Credits").unwrap()..];
        for c in CREDITS {
            assert!(credits.contains(c.3), "README.md's Credits leaves out {} ({})", c.1, c.3);
        }
        for d in ALL {
            for n in notices(*d) {
                assert!(credits.split_whitespace().collect::<Vec<_>>().join(" ").contains(&n));
            }
        }
    }

    #[test]
    fn each_device_names_what_it_has() {
        let has = |d, name: &str| parts(d).iter().any(|p| p.name.split(", ").any(|n| n == name));
        for d in ALL {
            assert!(!credits(*d).is_empty() && credits(*d).iter().all(|c| c.link.starts_with("https://")));
            assert!(has(*d, "wgpu") && has(*d, "serde_json"));
            // The phones' library is kept free of it (see phones/README.md).
            assert_eq!(has(*d, "rawler"), *d == Device::Computer);
        }
    }

    /// A part added or taken out since the list was made is noticed here.
    #[test]
    fn the_parts_are_those_in_the_build() {
        let lock = include_str!("../../Cargo.lock");
        let names: std::collections::HashSet<&str> = lock.lines().filter_map(|l| l.strip_prefix("name = \"")?.strip_suffix('"')).collect();
        for l in include_str!("parts.txt").lines() {
            for name in l.split('|').next().unwrap().split(", ") {
                assert!(names.contains(name), "{name} is no longer in the build: run tools/parts.py");
            }
        }
    }
}
