//! Keywords found by looking at a photo: the words looked for, and which of them fit.
//!
//! The picture model (CLIP, OpenAI, MIT licence; `models/clip_*`) turns a picture into 512
//! numbers, its text model turns a phrase into 512 numbers, and how alike they are says how well
//! the phrase describes the picture. Here is what everyone who looks shares: how a picture is
//! handed to the model, the built-in words with their numbers, and how sure a word has to be.
//! The model itself is run by the desktop app (its clip.rs) and by Develop server (look.rs).

use std::sync::OnceLock;

use crate::library::{Automatic, LIKELY, VERY_LIKELY};

/// The picture model's file.
pub const MODEL: &str = "clip_vision_quantized.onnx";
/// The picture model takes squares of this side.
pub const SIDE: usize = 224;
const MEAN: [f32; 3] = [0.481_454_66, 0.457_827_5, 0.408_210_73];
const STD: [f32; 3] = [0.268_629_54, 0.261_302_58, 0.275_777_1];
/// How many numbers stand for a picture or a phrase.
pub const NUMBERS: usize = 512;

/// The words looked for, unless someone keeps their own list.
pub const BUILT_IN: &[&str] = &[
    "portrait", "people", "group", "family", "children", "baby", "couple", "wedding", "bride", "groom", "party", "dinner", "restaurant", "food", "drink", "coffee", "cake",
    "landscape", "mountain", "beach", "sea", "lake", "river", "waterfall", "forest", "tree", "flower", "garden", "park", "field", "desert", "snow", "sky", "clouds", "sunset", "sunrise",
    "night", "city", "street", "building", "architecture", "church", "temple", "bridge", "interior", "home", "kitchen", "office", "market", "shop",
    "car", "motorcycle", "bicycle", "boat", "airplane", "train", "bus", "road",
    "dog", "cat", "bird", "horse", "animal", "wildlife", "insect",
    "sport", "running", "swimming", "concert", "music", "stage", "dance", "fire", "candles", "christmas", "birthday",
    "black and white", "close-up", "macro", "silhouette", "reflection", "rain", "fog",
];

/// The numbers of the built-in words' phrases, in half precision (written by the desktop app's test
/// `clip::numbers`, which also checks that they are the text model's).
const BUILT_IN_NUMBERS: &[u8] = include_bytes!("words.bin");

/// Of the built-in words, those often found where they don't belong: a running car isn't
/// "running", and not every couple or white dress is a wedding. They have to stand out more.
const HARD: &[&str] = &[
    "baby", "bird", "boat", "bride", "candles", "concert", "couple", "dance", "desert", "fire", "groom", "music", "reflection", "running", "silhouette", "swimming", "wedding",
];

/// Changes when the same words would be found differently, so that photos are looked at again.
const RULES: &str = "1";

/// A word looked for, with its phrase's numbers.
#[derive(Clone, Debug)]
pub struct Word {
    pub text: String,
    pub numbers: Vec<f32>,
}

/// How far a word has to stand out from the typical word to be found: as a suggestion, which
/// someone still picks, and by itself, likely or very likely right. From looking through what was
/// found in photos of all kinds, then trying it on other photos.
const SUGGESTED: f32 = 0.022;
const BARS: [f32; 2] = [0.030, 0.040];
const HARD_BARS: [f32; 2] = [0.048, 0.055];
/// And it has to be this close to the word that fits best.
const NEAR_BEST: f32 = 0.03;
/// At most this many words for one photo.
pub const MOST: usize = 5;

/// Phrase a keyword the way the model was trained to read captions.
pub fn phrase(word: &str) -> String {
    format!("a photo of {}", if word.starts_with(|c: char| "aeiou".contains(c)) { format!("an {word}") } else { format!("a {word}") })
}

pub fn built_in() -> &'static [Word] {
    static WORDS: OnceLock<Vec<Word>> = OnceLock::new();
    WORDS.get_or_init(|| {
        let numbers: Vec<f32> = BUILT_IN_NUMBERS.chunks_exact(2).map(|b| half::f16::from_le_bytes([b[0], b[1]]).to_f32()).collect();
        BUILT_IN.iter().zip(numbers.chunks_exact(NUMBERS)).map(|(w, n)| Word { text: w.to_string(), numbers: normalised(n.to_vec()) }).collect()
    })
}

/// A list of words by a short name: the same words, the same name. Photos looked at with another
/// list are looked at again.
pub fn list_name(words: &[String]) -> String {
    let text = format!("{RULES}\n{}", words.join("\n"));
    format!("{:016x}", text.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)))
}

/// Someone's own list as they typed it, one word or short phrase a line (`#` starts a remark).
pub fn read_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let word = line.chars().filter(|c| !c.is_control()).collect::<String>();
        let word = word.split_whitespace().collect::<Vec<_>>().join(" ");
        if !word.is_empty() && !word.starts_with('#') && word.chars().count() <= 60 && !out.iter().any(|w| w.eq_ignore_ascii_case(&word)) {
            out.push(word);
        }
    }
    out
}

pub fn normalised(mut v: Vec<f32>) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= norm);
    v
}

pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// A picture of any size as the model takes it: 1 x 3 x 224 x 224, the middle of the picture.
pub fn picture_input(rgb: &image::RgbImage) -> Vec<f32> {
    // Shortest side to 224 (bicubic), then the centre 224 x 224.
    let side = SIDE as u32;
    let (w, h) = rgb.dimensions();
    let scale = SIDE as f32 / w.min(h).max(1) as f32;
    let (nw, nh) = (((w as f32 * scale).round() as u32).max(side), ((h as f32 * scale).round() as u32).max(side));
    let resized = image::imageops::resize(rgb, nw, nh, image::imageops::FilterType::CatmullRom);
    let (x0, y0) = ((nw - side) / 2, (nh - side) / 2);
    let mut input = vec![0f32; 3 * SIDE * SIDE];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let p = resized.get_pixel(x0 + x as u32, y0 + y as u32);
            for c in 0..3 {
                input[c * SIDE * SIDE + y * SIDE + x] = (p[c] as f32 / 255.0 - MEAN[c]) / STD[c];
            }
        }
    }
    input
}

/// The words nearest a picture, best first, each with how far it stands out. Scores sit in a
/// narrow band for every picture, so what matters is standing out from the typical word, which
/// the built-in words give whatever is looked for.
fn standing_out(picture: &[f32], words: &[Word]) -> Vec<(String, f32)> {
    if picture.len() != NUMBERS {
        return Vec::new();
    }
    let mut usual: Vec<f32> = built_in().iter().map(|w| similarity(picture, &w.numbers)).collect();
    usual.sort_by(f32::total_cmp);
    let typical = usual[usual.len() / 2];
    let mut scored: Vec<(String, f32)> = words.iter().map(|w| (w.text.clone(), similarity(picture, &w.numbers) - typical)).collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    let best = scored.first().map_or(0.0, |s| s.1).max(usual[usual.len() - 1] - typical);
    scored.retain(|s| s.1 >= best - NEAR_BEST);
    scored.truncate(MOST);
    scored
}

/// Keywords to suggest for a picture, best first, for someone to pick from.
pub fn suggest(picture: &[f32], words: &[Word]) -> Vec<(String, f32)> {
    let mut found = standing_out(picture, words);
    found.retain(|(_, s)| *s >= SUGGESTED);
    found
}

/// The keywords a picture gets by itself, best first.
pub fn find(picture: &[f32], words: &[Word]) -> Vec<Automatic> {
    let sure = |word: &str, s: f32| {
        let bars = if HARD.contains(&word) { HARD_BARS } else { BARS };
        if s >= bars[1] { Some(VERY_LIKELY) } else { (s >= bars[0]).then_some(LIKELY) }
    };
    standing_out(picture, words).into_iter().filter_map(|(word, s)| Some(Automatic { sure: sure(&word, s)?, word })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_words_have_their_numbers() {
        assert_eq!(BUILT_IN_NUMBERS.len(), BUILT_IN.len() * NUMBERS * 2);
        assert!(HARD.iter().all(|h| BUILT_IN.contains(h)));
        // Each word's own phrase is nearer to it than to any other.
        let words = built_in();
        for (i, w) in words.iter().enumerate() {
            let near = (0..words.len()).max_by(|a, b| similarity(&w.numbers, &words[*a].numbers).total_cmp(&similarity(&w.numbers, &words[*b].numbers)));
            assert_eq!(near, Some(i), "{}", w.text);
        }
    }

    /// A picture that is so much like some of the built-in words, and like the others not at all.
    fn like(which: &[(&str, f32)]) -> (Vec<f32>, Vec<Word>) {
        let axis = |i: usize| (0..NUMBERS).map(|n| if n == i { 1.0 } else { 0.0 }).collect::<Vec<f32>>();
        let words: Vec<Word> = which.iter().enumerate().map(|(i, (w, _))| Word { text: w.to_string(), numbers: axis(i) }).collect();
        let mut picture = vec![0.0; NUMBERS];
        // (The typical word is taken off, so each stands out by exactly what is asked.)
        let typical = |p: &[f32]| {
            let mut s: Vec<f32> = built_in().iter().map(|w| similarity(p, &w.numbers)).collect();
            s.sort_by(f32::total_cmp);
            (s[s.len() / 2], s[s.len() - 1])
        };
        for _ in 0..50 {
            let t = typical(&picture).0;
            which.iter().enumerate().for_each(|(i, (_, s))| picture[i] = t + s);
        }
        assert!(typical(&picture).1 - typical(&picture).0 < 0.03, "no built-in word is nearer");
        (picture, words)
    }

    #[test]
    fn words_that_often_mislead_have_to_stand_out_more() {
        let (picture, words) = like(&[("beach", 0.041), ("sea", 0.031), ("wedding", 0.0455), ("dog", 0.029), ("cat", 0.0)]);
        let found: Vec<_> = find(&picture, &words).into_iter().map(|a| (a.word, a.sure)).collect();
        assert_eq!(found, [("beach".to_owned(), VERY_LIKELY), ("sea".to_owned(), LIKELY)]);
        let suggested: Vec<_> = suggest(&picture, &words).into_iter().map(|s| s.0).collect();
        assert_eq!(suggested, ["wedding", "beach", "sea", "dog"]);
        // Far behind the best one: not that.
        let (picture, words) = like(&[("wedding", 0.07), ("beach", 0.035)]);
        assert_eq!(find(&picture, &words).into_iter().map(|a| (a.word, a.sure)).collect::<Vec<_>>(), [("wedding".to_owned(), VERY_LIKELY)]);
        // A photo that couldn't be read.
        assert!(find(&[], &words).is_empty());
    }

    #[test]
    fn someones_own_list() {
        let list = read_list("# mine\n scuba   diving \n\nRobot\nrobot\n");
        assert_eq!(list, ["scuba diving", "Robot"]);
        assert_eq!(list_name(&list), list_name(&read_list("scuba diving\r\nRobot")));
        assert_ne!(list_name(&list), list_name(&list[..1]));
    }
}
