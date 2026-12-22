//! `compare <raw> <working copy> <long side> <out folder> <edit.dvlp>...`: draw a raw as the desktop
//! does and its working copy as a phone does, with each edit, and say how far they differ (levels of
//! 255). Writes both pictures.

use develop_core::phone::read_edits;
use develop_engine::{lens, pipeline::ImageRenderer, raw, render, wgpu};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, raw_file, copy, long, out, edits @ ..] = &args[..] else { panic!("see the top of this file") };
    let long: u32 = long.parse().unwrap();
    let path = std::path::Path::new(raw_file);
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let drawing = develop_phones::Drawing::new().unwrap();
    let t = std::time::Instant::now();
    let phone = drawing.open_working_copy(name.clone(), std::fs::read(copy).unwrap(), None).unwrap();
    let opened = t.elapsed();
    println!("{name}: phone opens in {opened:.0?}, {:?} on {}", phone.info(), drawing.graphics());
    let gpu = render::Gpu::new(false).unwrap();
    let db = lens::Database::load();
    let renderer = ImageRenderer::new(&gpu.device, &gpu.queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut desktop = render::Photo::from_image(&gpu, renderer, &db, path, raw::load(path, gpu.max_texture(), false).unwrap(), None, 0.0).unwrap();
    for edit in edits {
        let edit = std::path::Path::new(edit);
        let settings = read_edits(std::fs::read_to_string(edit).unwrap()).unwrap().settings.unwrap();
        desktop.set_edit(&gpu, Some(&develop_core::phone::saved(&settings).unwrap()), 0.0).unwrap();
        phone.set_edits(settings).unwrap();
        let t = std::time::Instant::now();
        let a = phone.draw_finished(Some(long)).unwrap();
        let took = t.elapsed();
        let c = desktop.crop_display();
        let b = desktop.render_view(&gpu, [c[0], c[1], c[2] - c[0], c[3] - c[1]], a.width, a.height, true).unwrap();
        let mut off: Vec<u8> = a.rgba.chunks_exact(4).zip(b.chunks_exact(4)).map(|(p, q)| (0..4).map(|i| p[i].abs_diff(q[i])).max().unwrap()).collect();
        let mean = off.iter().map(|&d| d as f64).sum::<f64>() / off.len() as f64;
        let shift: Vec<f64> = (0..3).map(|i| a.rgba.chunks_exact(4).zip(b.chunks_exact(4)).map(|(p, q)| p[i] as f64 - q[i] as f64).sum::<f64>() / off.len() as f64).collect();
        off.sort();
        let stem = edit.file_stem().unwrap().to_string_lossy();
        println!("  {stem:<10} {}x{} {took:.0?}: mean {mean:.2}, half within {}, 95% within {}, 99.5% within {}; overall shift {shift:.2?}", a.width, a.height, off[off.len() / 2], off[off.len() * 95 / 100], off[off.len() * 995 / 1000]);
        for (who, rgba) in [("phone", a.rgba), ("desktop", b)] {
            image::RgbaImage::from_raw(a.width, a.height, rgba).unwrap().save(format!("{out}/{name}-{stem}-{who}.png")).unwrap();
        }
    }
}
