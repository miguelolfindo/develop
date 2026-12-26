//! `looks <raw> <working copy>...` (in pairs): each Auto look on a raw as the desktop works it out
//! (without AI Denoise) and on its working copy as a phone does, and how far the two pictures are
//! apart, each drawn from the raw (levels of 255).

use develop_core::phone::{read_edits, saved, starting_edits};
use develop_engine::{auto, lens, pipeline::ImageRenderer, raw, render, wgpu};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let drawing = develop_phones::Drawing::new().unwrap();
    let gpu = render::Gpu::new(false).unwrap();
    let db = lens::Database::load();
    for pair in args.chunks_exact(2) {
        let path = std::path::Path::new(&pair[0]);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let phone = drawing.open_working_copy(name.clone(), std::fs::read(&pair[1]).unwrap(), None).unwrap();
        let renderer = ImageRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
        let mut desktop = render::Photo::from_image(&gpu, renderer, &db, path, raw::load(path, gpu.max_texture(), false).unwrap(), None, 0.0).unwrap();
        println!("{name}: as shot {} K, phone {} K", desktop.color.as_shot_kelvin, phone.info().as_shot_kelvin);
        let start = read_edits(starting_edits(0.0, false)).unwrap().settings.unwrap();
        for choice in develop_phones::auto_looks() {
            let look = develop_engine::looks::LOOKS.iter().find(|l| l.1 == choice.name).unwrap().0;
            let t = std::time::Instant::now();
            let on = phone.put_look_on(start.clone(), choice.look, 100.0, None).unwrap();
            let took = t.elapsed();
            desktop.set_edit(&gpu, Some(&saved(&start).unwrap()), 0.0).unwrap();
            let ours = auto::put_on(look, 100.0, None, auto::Denoise::default(), &mut desktop.canvas(&gpu)).unwrap();
            let a = desktop.render_at(&gpu, 900, 600).unwrap();
            desktop.set_edit(&gpu, Some(&saved(&on.settings).unwrap()), 0.0).unwrap();
            let b = desktop.render_at(&gpu, 900, 600).unwrap();
            let mean = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b) as f64 / 257.0).sum::<f64>() / a.len() as f64;
            let theirs = develop_engine::looks::Active::from_text(&on.on.note).unwrap();
            println!("  {:<9} {took:>6.0?} apart by {mean:.2}\n    computer {:?}\n    phone    {:?}", choice.name, ours.values, theirs.values);
        }
    }
}
