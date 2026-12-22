//! `develop-engine <photo> <out.png> [--long <pixels>] [--software]`: render a photo with the edit
//! in its `.dvlp` file, without a window, as 16-bit PNG. `--long` scales the long edge down.

use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // `develop-engine --diff a.png b.png`: how far two pictures differ, at their full bit depth.
    if args.get(1).map(String::as_str) == Some("--diff") {
        let load = |i: usize| image::open(args.get(i).map(String::as_str).unwrap_or("")).map(|p| p.into_rgb16());
        match (load(2), load(3)) {
            (Ok(a), Ok(b)) if a.dimensions() == b.dimensions() => {
                let (mut max, mut sum) = (0u32, 0u64);
                // How many pixels differ by more than 1, 2 and 8 steps of 8-bit (257 each).
                let mut over = [0usize; 3];
                for (p, q) in a.as_raw().chunks_exact(3).zip(b.as_raw().chunks_exact(3)) {
                    let d = (0..3).map(|i| (p[i] as i32 - q[i] as i32).unsigned_abs()).max().unwrap_or(0);
                    max = max.max(d);
                    sum += (0..3).map(|i| (p[i] as i32 - q[i] as i32).unsigned_abs() as u64).sum::<u64>();
                    for (k, t) in [257, 514, 2056].iter().enumerate() {
                        over[k] += (d > *t) as usize;
                    }
                }
                let n = (a.as_raw().len() / 3).max(1) as f64;
                println!(
                    "max {max} mean {:.4} of 65535; pixels off by more than 1, 2, 8 levels of 255: {:.4}% {:.4}% {:.4}%",
                    sum as f64 / a.as_raw().len().max(1) as f64,
                    over[0] as f64 * 100.0 / n,
                    over[1] as f64 * 100.0 / n,
                    over[2] as f64 * 100.0 / n
                );
            }
            (Ok(a), Ok(b)) => println!("size {:?} {:?}", a.dimensions(), b.dimensions()),
            (a, b) => println!("unreadable {:?} {:?}", a.err(), b.err()),
        }
        return;
    }
    let (Some(input), Some(output)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: develop-engine <photo> <out.png> [--long <pixels>] [--software]");
        std::process::exit(2);
    };
    let long = args.iter().position(|a| a == "--long").and_then(|i| args.get(i + 1)?.parse::<u32>().ok());
    let software = args.iter().any(|a| a == "--software");
    let started = std::time::Instant::now();
    let result = (|| -> Result<(), String> {
        let gpu = develop_engine::render::Gpu::new(software)?;
        let lens_db = develop_engine::lens::Database::load();
        let input = PathBuf::from(input);
        let saved = develop_engine::dvlp::read_sidecar(&input);
        let r = develop_engine::render::render(&gpu, &lens_db, &input, saved.as_ref())?;
        if let Some(note) = &r.denoise_note {
            eprintln!("{note}");
        }
        let mut img = image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(r.width, r.height, r.rgb).ok_or("bad size")?;
        if let Some(long) = long.filter(|&l| l < r.width.max(r.height)) {
            let s = long as f32 / r.width.max(r.height) as f32;
            img = image::imageops::resize(&img, ((r.width as f32 * s).round() as u32).max(1), ((r.height as f32 * s).round() as u32).max(1), image::imageops::FilterType::Lanczos3);
        }
        img.save(output).map_err(|e| e.to_string())?;
        Ok(())
    })();
    match result {
        Ok(()) => eprintln!("rendered in {:.2} s", started.elapsed().as_secs_f32()),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
