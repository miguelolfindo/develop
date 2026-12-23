//! `slide <long side> <edit.dvlp> <working copy>...`: how long each step of a dragged slider takes
//! through the calls the phone apps use.

use develop_core::phone::read_edits;
use develop_phones::Drawing;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [long, edit, files @ ..] = &args[..] else { panic!("see the top of this file") };
    let long: u32 = long.parse().unwrap();
    let start = read_edits(std::fs::read_to_string(edit).unwrap()).unwrap().settings.unwrap();
    let drawing = Drawing::new().unwrap();
    println!("{}", drawing.graphics());
    for file in files {
        let photo = drawing.open_working_copy("photo.raw".into(), std::fs::read(file).unwrap(), None).unwrap();
        photo.set_edits(start.clone()).unwrap();
        let size = photo.draw_finished(Some(long)).unwrap();
        for slider in ["exposure", "shadows"] {
            let (mut set, mut draw, mut moving) = (Vec::new(), Vec::new(), Vec::new());
            for i in 0..60 {
                let step = |v: f32| {
                    let mut s = start.clone();
                    s.values.insert(slider.into(), v.to_string());
                    s
                };
                let t = Instant::now();
                photo.set_edits(step(i as f32 / 60.0)).unwrap();
                set.push(t.elapsed());
                let t = Instant::now();
                photo.draw(photo.crop(), size.width, size.height, true).unwrap();
                draw.push(t.elapsed());
            }
            for i in 0..60 {
                let mut s = start.clone();
                s.values.insert(slider.into(), (i as f32 / 60.0).to_string());
                let t = Instant::now();
                photo.draw_moving(s, photo.crop(), size.width, size.height, true).unwrap();
                moving.push(t.elapsed());
            }
            // At rest: the exact picture, however the slider got there.
            let mut last = start.clone();
            last.values.insert(slider.into(), "0.4".into());
            let moved = photo.draw_moving(last.clone(), photo.crop(), size.width, size.height, true).unwrap();
            photo.set_edits(last.clone()).unwrap();
            let rest = photo.draw(photo.crop(), size.width, size.height, true).unwrap();
            let fresh = drawing.open_working_copy("photo.raw".into(), std::fs::read(file).unwrap(), Some(last)).unwrap();
            let exact = fresh.draw(fresh.crop(), size.width, size.height, true).unwrap();
            assert!(rest == exact, "{slider}: the picture at rest is not exact");
            let off = moved.rgba.iter().zip(&exact.rgba).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            let mid = |v: &mut Vec<Duration>| {
                v.sort();
                v[v.len() / 2]
            };
            println!("  {slider}: settings {:.1?} + drawing {:.1?}, or moving {:.1?}, at {} x {}; after a jump off by {off} at most, at rest exact", mid(&mut set), mid(&mut draw), mid(&mut moving), size.width, size.height);
        }
    }
}
