//! `draw <out folder> <long side> <working copy or picture>... -- <edit.dvlp>...`: draw each photo
//! with each edit through the calls the phone apps use, as PNGs, with how long each step takes. Run
//! on a phone, a simulator and a computer, the pictures show whether they draw alike.

use develop_core::phone::read_edits;
use develop_phones::{Area, Drawing, Picture};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, long, rest @ ..] = &args[..] else { panic!("see the top of this file") };
    let long: u32 = long.parse().unwrap();
    let split = rest.iter().position(|a| a == "--").unwrap_or(rest.len());
    let edits = rest.get(split + 1..).unwrap_or_default();
    let stem = |p: &str| std::path::Path::new(p).file_stem().unwrap().to_string_lossy().into_owned();
    let t = Instant::now();
    let drawing = Drawing::new().unwrap();
    println!("{} ready in {:.0?}", drawing.graphics(), t.elapsed());
    for file in &rest[..split] {
        let t = Instant::now();
        let photo = if file.ends_with(".dvwc") {
            drawing.open_working_copy(stem(file) + ".raw", std::fs::read(file).unwrap(), None).unwrap()
        } else {
            let p = image::open(file).unwrap().into_rgba8();
            let (width, height) = p.dimensions();
            let name = std::path::Path::new(file).file_name().unwrap().to_string_lossy().into_owned();
            let picture = Picture { name, rgba: p.into_raw(), width, height, full_width: width, full_height: height, quarter_turns: 0, make: String::new(), model: String::new(), lens_make: String::new(), lens_model: String::new(), focal_length: 0.0, f_number: 0.0 };
            drawing.open_picture(picture, None).unwrap()
        };
        println!("{}: opened in {:.0?}", stem(file), t.elapsed());
        for edit in edits {
            let settings = read_edits(std::fs::read_to_string(edit).unwrap()).unwrap().settings.unwrap();
            let t = Instant::now();
            photo.set_edits(settings).unwrap();
            let set = t.elapsed();
            let t = Instant::now();
            let small = photo.draw_finished(Some(long)).unwrap();
            let first = t.elapsed();
            // The screen while a slider moves: the same size again.
            let t = Instant::now();
            for _ in 0..5 {
                photo.draw(photo.crop(), small.width, small.height, true).unwrap();
            }
            let again = t.elapsed() / 5;
            // The crop screen, and a part enlarged. The photo's edge must not fall on the middle of a
            // pixel, where devices may round either way.
            let name = format!("{out}/{}-{}", stem(file), stem(edit));
            for (what, d) in [("", small), ("-uncropped", photo.draw(Area { left: -0.11, top: -0.11, right: 1.11, bottom: 1.11 }, long / 2, long / 2, false).unwrap()), ("-close", photo.draw(Area { left: 0.4, top: 0.4, right: 0.5, bottom: 0.5 }, long / 2, long / 2, true).unwrap())] {
                image::RgbaImage::from_raw(d.width, d.height, d.rgba).unwrap().save(format!("{name}{what}.png")).unwrap();
            }
            println!("  {}: settings {set:.0?}, first drawing {first:.0?}, then {again:.1?} each", stem(edit));
        }
    }
}
