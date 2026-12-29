//! Develop: a GPU raw photo processor.
//!
//! Stage 1 (raw.rs, background thread, once per file): decode -> normalise -> demosaic -> GPU texture.
//! Stage 2 (shader.wgsl, every frame): white balance, exposure, tone, contrast, saturation, sRGB.
//! Moving a slider only rewrites a ~150-byte uniform buffer.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clip;
use develop_engine::color;
use develop_engine::auto;
use develop_engine::autowb;
use develop_engine::crop;
mod cull;
use develop_engine::dcp;
use develop_engine::denoise;
mod explorer;
mod export;
mod faces;
mod fills;
mod filmstrip;
mod freeze;
mod focus;
mod headless;
use develop_engine::heic;
use develop_engine::lens;
mod library;
use develop_engine::looks;
use develop_engine::masks;
use mask_areas::Tool;
mod mcp;
mod mover;
use develop_engine::measure;
mod network;
mod pane;
mod people;
mod store;
mod pictures;
mod prefs;
mod quick;
mod settings_window;
mod pipeline {
    pub use crate::paint::ImageCallback;
    pub use develop_engine::pipeline::*;
}
use develop_engine::profile;
use develop_engine::raw;
mod scopes;
mod settings;
use develop_engine::skin;
mod spots {
    pub use crate::screen_map::ScreenMap;
    pub use develop_engine::spots::*;
}
mod mask_areas;
mod screen_map;
mod paint;
mod phone_helper;
mod background;
mod tray;
mod phones_tab;
mod about_tab;
mod uploads;
mod theme;
use develop_engine::tone;
use develop_engine::transform;
mod todng;
mod trash;
mod remove_tool;
mod ui;
mod update;
mod watch;
mod workers;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Instant;

use eframe::{egui, egui_wgpu, wgpu};

use color::{CameraColor, KELVIN_DEFAULT, KELVIN_MAX, KELVIN_MIN};
use pipeline::{ImageCallback, ImageRenderer, Uniforms};
use raw::DecodedImage;
use develop_engine::edit::{self, find_camera_profiles, maker_baseline, Adjust, Profile, BASELINE_EXPOSURE, CONTRAST_UNITS, SCENE_DEFAULT, SHARPEN_SCALE};

/// The person page: their faces, the face that stands for them, their name, named people who
/// look like them, possible matches, and every other name.
type PersonViewData = (Vec<people::Face>, Option<people::Face>, Option<String>, Vec<String>, Vec<(people::Face, f32)>, Vec<String>, Vec<f32>);

/// The faces of a person that may not be them (see `people::recheck`).
struct PersonCheck {
    id: u32,
    generation: u64,
    doubts: Vec<people::Doubt>,
    job: Option<std::sync::mpsc::Receiver<Vec<people::Doubt>>>,
}

/// "Find more" on a person's page: the faces found that look like them, for the user to check
/// before they are added (wrong ones dropped), and the search still running.
struct PersonFind {
    id: u32,
    /// What was looked for ("Erin", "the 3 picked").
    what: String,
    job: Option<std::sync::mpsc::Receiver<Vec<people::Found>>>,
    found: Vec<people::Found>,
    /// Faces the user said are not them (by key and face).
    dropped: std::collections::HashSet<(String, u8)>,
    /// Faces picked, to drop several at once.
    picked: std::collections::HashSet<(String, u8)>,
    /// Showing the faces that were once taken out of their photos, instead of the new ones.
    taken_out: bool,
    /// A folder with photos of them that is not in the library: most of its photos have never
    /// been looked at for faces, so nothing in them can be found.
    outside: Option<PathBuf>,
}

/// Which of a person's photos the person page shows, in what order.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum PersonShow {
    #[default]
    All,
    /// Least like the person's average face first: wrong ones (other people, things that
    /// aren't faces) come up first.
    LeastAlike,
    /// Only those well below the rest (see UNLIKE).
    Unlike,
    /// Only those that may be someone else (see `people::recheck`), most doubtful first.
    Check,
}

/// Faces this unlike a person's average face are shown under "Least like …": in a real library
/// most such faces were other people, things that aren't faces, or the person as a small child.
const UNLIKE: f32 = 0.30;

/// When this run started (for measuring).
pub fn started() -> std::time::Instant {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *START.get_or_init(std::time::Instant::now)
}

/// With DEVELOP_TIMING set to a file, note how long `what` took (for measuring slow folders).
/// While a slider (or anything else outside the picture) is being dragged, the size to draw the
/// picture at: half the canvas, at most 1280 pixels on the long side. The picture is drawn
/// sharp again as soon as the drag ends. None when nothing is dragged or the canvas is small.
fn draft_size(ctx: &egui::Context, canvas: egui::Rect) -> Option<(u32, u32)> {
    let dragging = ctx.dragged_id().is_some() && ctx.input(|i| i.pointer.primary_down() && i.pointer.press_origin().is_some_and(|p| !canvas.contains(p)));
    if !dragging {
        return None;
    }
    if !settings_window::use_smaller() {
        settings_window::note_full_frame(ctx.frame_nr(), ctx.input(|i| i.unstable_dt));
        ctx.request_repaint();
        return None;
    }
    let ppp = ctx.pixels_per_point();
    let (w, h) = (canvas.width() * ppp, canvas.height() * ppp);
    let scale = 0.5_f32.min(1280.0 / w.max(h));
    (w * scale >= 64.0).then(|| ((w * scale).round() as u32, (h * scale).round() as u32))
}

/// A Temperature as the slider shows it: Kelvin when the file states its white balance, else
/// warmer (+) or cooler (-) than the picture as it is (see color::relative_from_kelvin).
fn temperature_text(color: &CameraColor, kelvin: f32) -> String {
    if color.kelvin_stated {
        format!("{kelvin:.0} K")
    } else {
        let r = color::relative_from_kelvin(kelvin, color.as_shot_kelvin).round().clamp(-100.0, 100.0);
        if r > 0.0 { format!("temperature +{r:.0}") } else { format!("temperature {r:.0}") }
    }
}

pub fn timing(what: &str, since: std::time::Instant) {
    if let Some(file) = std::env::var_os("DEVELOP_TIMING") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
            let _ = writeln!(f, "{:>8.0} ms  {what}", since.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

/// The name in the window's title.
const TITLE: &str = if cfg!(feature = "trial") { "Develop - Remove test (kept apart from your real edits)" } else { "Develop" };

fn main() -> eframe::Result<()> {
    started();
    if cfg!(feature = "trial") {
        // Before anything is read or written.
        let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("Test version data"))).expect("the folder of the program");
        develop_engine::apart::set(beside);
        std::env::set_var("DEVELOP_NO_UPDATE_CHECK", "1");
        // No server: a port where nothing answers.
        std::env::set_var("DEVELOP_SERVER", "http://127.0.0.1:9");
    }
    // Where the AI models run, as chosen in Settings (the environment variable still wins).
    if std::env::var_os("DEVELOP_AI_DEVICE").is_none() && prefs::ai_device() != "auto" {
        std::env::set_var("DEVELOP_AI_DEVICE", prefs::ai_device());
    }
    // Diagnostic: `app --dump-dcp <profile.dcp> <out.txt>` writes a summary of a camera profile.
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 4 && args[1] == "--dump-dcp" {
        let text = match dcp::load(std::path::Path::new(&args[2])) {
            Ok(profile) => dcp::describe(&profile),
            Err(e) => e,
        };
        let _ = std::fs::write(&args[3], text);
        return Ok(());
    }

    // `app --quick-measure <list> <out>`: Quick rating's measuring, run by the window in its own
    // process (see quick.rs).
    if args.len() >= 4 && args[1] == "--quick-measure" {
        quick::measure_cli(std::path::Path::new(&args[2]), std::path::Path::new(&args[3]));
        return Ok(());
    }

    // `app --mcp`: an MCP server on stdin / stdout for AI assistants (see mcp.rs).
    // `app --mcp-http <port> [--mcp-token <token>]`: the same over HTTP on this computer.
    if args.len() >= 2 && args[1] == "--mcp" {
        mcp::serve_stdio();
        return Ok(());
    }
    if args.len() >= 3 && args[1] == "--mcp-http" {
        #[cfg(windows)]
        unsafe {
            // A windowed program has no console: use the terminal it was started from.
            let _ = windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
        let port = args[2].parse().unwrap_or(8765);
        let token = args.iter().position(|a| a == "--mcp-token").and_then(|i| args.get(i + 1)).cloned();
        mcp::serve_http(port, token);
        return Ok(());
    }

    // `app --to-dng <folder> [--embed] <raw files...>`: convert to DNG and quit (scripted use
    // and tests). Prints one line per file.
    if args.len() >= 4 && args[1] == "--to-dng" {
        let dir = PathBuf::from(&args[2]);
        let embed = args.iter().any(|a| a == "--embed");
        for file in args[3..].iter().filter(|a| *a != "--embed") {
            match todng::convert_one(std::path::Path::new(file), &dir, embed, None) {
                Ok(out) => println!("{file} -> {}
    {}", out.display(), todng::describe(std::path::Path::new(file))),
                Err(e) => println!("{file}: {e}"),
            }
        }
        return Ok(());
    }
    // Diagnostic: `app --dump-network <out.txt>` lists what the folder tree's Network entry
    // finds: mapped drives, computers and each computer's shares.
    if args.len() >= 3 && args[1] == "--dump-network" {
        let saved = settings::NetworkPlaces::load().list;
        let mut text = String::new();
        for letter in 'A'..='Z' {
            let drive = PathBuf::from(format!("{letter}:\\"));
            if let Some(share) = network::drive_share(&drive) {
                text += &format!("drive {letter}: -> {share}\n");
            }
        }
        for computer in network::computers(&saved) {
            text += &format!("computer {} ({})\n", computer.label, computer.path.display());
            if let Some(host) = network::host_of_entry(&computer.path) {
                match network::shares(&host, &saved) {
                    Ok(shares) => {
                        for share in shares {
                            let folders = std::fs::read_dir(&share.path).map(|d| d.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).count());
                            text += &format!("    share {} ({}) -> {}\n", share.label, share.path.display(), folders.map_or_else(|e| format!("not readable: {e}"), |n| format!("{n} folders")));
                        }
                    }
                    Err(e) => text += &format!("    {e}\n"),
                }
            }
        }
        let _ = std::fs::write(&args[2], text);
        return Ok(());
    }
    // Diagnostic: `app --dump-clip "<phrase>" <photos...>`: the CLIP models' inputs and outputs,
    // the phrase's tokens, and for each photo its suggested keywords and its score for the phrase.
    // `--ai-bench <folder> <out>`: how long finding faces and reading content takes per photo
    // (DEVELOP_BENCH_N photos), and what it found.
    if args.len() >= 4 && args[1] == "--ai-bench" {
        let n = std::env::var("DEVELOP_BENCH_N").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
        let mut photos: Vec<PathBuf> = std::fs::read_dir(&args[2]).map(|d| d.flatten().map(|e| e.path()).filter(|p| filmstrip::is_supported(p)).collect()).unwrap_or_default();
        photos.sort();
        photos.truncate(n);
        let mut out = String::new();
        let (mut t_pre, mut t_faces, mut t_clip) = (0.0f64, 0.0f64, 0.0f64);
        for (i, photo) in photos.iter().enumerate() {
            let t = std::time::Instant::now();
            let Some(pic) = filmstrip::preview(photo, 1600) else { continue };
            let pre = t.elapsed().as_secs_f64();
            let t = std::time::Instant::now();
            let found = people::find_faces_in(&pic, &format!("bench|{i}"), photo);
            let faces = t.elapsed().as_secs_f64();
            let t = std::time::Instant::now();
            let clip = clip::image_embedding(&pic).unwrap_or_default();
            let cl = t.elapsed().as_secs_f64();
            // The first photo also loads the models: not counted.
            if i > 0 {
                t_pre += pre;
                t_faces += faces;
                t_clip += cl;
            }
            let boxes: Vec<String> = found.iter().map(|(_, b, p)| format!("{:.3},{:.3},{:.3},{:.3}:{}", b[0], b[1], b[2], b[3], p.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(","))).collect();
            out.push_str(&format!("{}	{:.3}	{:.3}	{:.3}	{}	{}	{}
", photo.file_name().unwrap_or_default().to_string_lossy(), pre, faces, cl, found.len(), boxes.join(" "), clip.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(",")));
        }
        let m = (photos.len().max(2) - 1) as f64;
        out.push_str(&format!("average per photo (after the first): preview {:.3} s, faces {:.3} s, content {:.3} s
", t_pre / m, t_faces / m, t_clip / m));
        let _ = std::fs::write(&args[3], out);
        return Ok(());
    }
    // `--outliers-report <out>`: for each named person's faces, how like the person they are
    // (to their average face, and to their three most alike faces), with the face's picture.
    if args.len() >= 3 && args[1] == "--outliers-report" {
        let p = people::People::load();
        let _ = std::fs::write(&args[2], p.outliers_report());
        return Ok(());
    }
    // `--people-bench <out>`: how long the People list takes to work out for this library.
    if args.len() >= 3 && args[1] == "--people-bench" {
        let t = std::time::Instant::now();
        let p = people::People::load();
        let mut out = format!("load {:.3} s
", t.elapsed().as_secs_f64());
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let list = p.list();
            out.push_str(&format!("list {:.3} s ({} shown)
", t.elapsed().as_secs_f64(), list.len()));
        }
        let t = std::time::Instant::now();
        let g = p.generation();
        out.push_str(&format!("generation check {:.4} s ({g})
", t.elapsed().as_secs_f64()));
        let t = std::time::Instant::now();
        let ids: Vec<u32> = p.list().iter().take(40).map(|e| e.0).collect();
        for id in &ids {
            let _ = p.best_face(*id);
        }
        out.push_str(&format!("40 best faces {:.4} s
", t.elapsed().as_secs_f64()));
        if let Some(id) = ids.first() {
            let t = std::time::Instant::now();
            let m = p.maybe(*id);
            out.push_str(&format!("possible matches for the first person {:.3} s ({})
", t.elapsed().as_secs_f64(), m.len()));
        }
        out.push_str(&format!("{}
", p.sizes()));
        // Naming: the names of every photo of the largest named person, the old way (photo by
        // photo, a sample of 100) and in one pass.
        if let Some(&(id, ..)) = p.list().iter().find(|e| e.1.is_some()) {
            let photos = p.photos_of(id);
            let t = std::time::Instant::now();
            for photo in photos.iter().take(100) {
                let ids: Vec<u32> = p.faces.iter().filter(|f| &f.photo == photo).map(|f| f.person).collect();
                let _ = ids;
            }
            let each = t.elapsed().as_secs_f64() / photos.len().min(100).max(1) as f64;
            out.push_str(&format!("old way, photo by photo: about {:.1} s for {} photos
", each * photos.len() as f64, photos.len()));
            let t = std::time::Instant::now();
            let _ = p.names_for(&photos);
            out.push_str(&format!("one pass: {:.3} s
", t.elapsed().as_secs_f64()));
        }
        let all: Vec<PathBuf> = p.seen.values().map(|(photo, _)| photo.clone()).collect();
        let t = std::time::Instant::now();
        let _ = p.names_for(&all);
        out.push_str(&format!("names of all {} photos in one pass: {:.3} s
", all.len(), t.elapsed().as_secs_f64()));
        let mut p = p;
        let t = std::time::Instant::now();
        p.save_all();
        out.push_str(&format!("save everything {:.3} s
", t.elapsed().as_secs_f64()));
        let _ = std::fs::write(&args[2], out);
        return Ok(());
    }
    // `--models-match <models.tsv> <out>`: whether the small update would be used here.
    if args.len() >= 4 && args[1] == "--models-match" {
        let list = std::fs::read_to_string(&args[2]).unwrap_or_default();
        let _ = std::fs::write(&args[3], if update::models_match(&list) { "small" } else { "full" });
        return Ok(());
    }
    // `--apply-update <package>`: install a downloaded update, as the Update button does.
    if args.len() >= 3 && args[1] == "--apply-update" {
        if let Err(e) = update::put_in_place(Path::new(&args[2])).and_then(|_| update::install(Path::new(&args[2]))) {
            eprintln!("{e}");
        }
        return Ok(());
    }
    // `--dates-report <folder> <out>`: how quickly capture dates read there.
    if args.len() >= 4 && args[1] == "--dates-report" {
        let n = std::env::var("DEVELOP_DATES_N").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
        let _ = std::fs::write(&args[3], filmstrip::dates_report(Path::new(&args[2]), n));
        return Ok(());
    }
    // Test hooks for shared libraries: `--share-library <folder>` (as Share this library does)
    // and `--rename-person <name or #n> <new name>` (as naming in the People view does).
    if args.len() >= 3 && args[1] == "--share-library" {
        let folder = PathBuf::from(&args[2]);
        let text = match store::make_shared(&folder) {
            Ok(()) => {
                let mut people = people::People::load();
                people.save_all();
                let mut pictures = clip::Pictures::load();
                pictures.save_all();
                format!("shared {}: {} faces, {} people
", folder.display(), people.faces.len(), people.people.len())
            }
            Err(e) => format!("failed: {e}
"),
        };
        if let Some(out) = args.get(3) {
            let _ = std::fs::write(out, text);
        }
        return Ok(());
    }
    // `--share-group <top> <out>`: as Share all on the library folders in <top>.
    // `--library-add <folder> <out>` and `--library-look <out>`: as adding a folder to the
    // library, and as looking for what another computer shared; then the work that follows.
    if args.len() >= 3 && ["--share-group", "--library-add", "--library-look"].contains(&args[1].as_str()) {
        let ctx = egui::Context::default();
        let mut library = library::Library::load();
        let folder = PathBuf::from(&args[2]);
        let mut text = String::new();
        match args[1].as_str() {
            "--share-group" => {
                let folders = library.to_share(&folder);
                text += &format!("sharing {}\n", folders.len());
                library.share(folders, Some(folder.clone()));
            }
            "--library-add" => library.add_folder(folder.clone(), &ctx),
            _ => {
                for _ in 0..100 {
                    library.look_for_shared(&ctx);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        let work = loop {
            let work = library.take_work();
            if work.is_some() || !library.status().0 {
                break work;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        if let Some(work) = work {
            text += &format!("work: share {}, take in {}\n", work.make.len(), work.join.len());
            let (again, told) = work.run(&|_, _| {});
            library = again;
            text += &format!("told: {told:?}\n");
        }
        let (faces, names) = library.people.lock().map(|p| (p.faces.len(), p.list().into_iter().filter_map(|e| e.1).collect::<Vec<_>>())).unwrap_or_default();
        text += &format!("{faces} faces; names {names:?}\n");
        for f in library.folders() {
            text += &format!("{}\t{}\n", f.display(), if library.is_shared(f) { "shared" } else { "local" });
        }
        let out = if args[1] == "--library-look" { &args[2] } else { args.get(3).unwrap_or(&args[2]) };
        let _ = std::fs::write(out, text);
        return Ok(());
    }
    if args.len() >= 4 && args[1] == "--stop-sharing" {
        let folder = PathBuf::from(&args[2]);
        let everyone = args[3] == "everyone";
        let mut people = people::People::load();
        let mut pictures = clip::Pictures::load();
        store::set_not_shared_here(&folder, true);
        let places = store::places();
        people.use_places(&places);
        pictures.use_places(&places);
        let mut text = format!("copied here: {} faces, {} people\n", people.faces.len(), people.people.len());
        if everyone {
            match store::retire_shared(&folder) {
                Ok(kept) => text += &format!("kept as {}\n", kept.display()),
                Err(e) => text += &format!("failed: {e}\n"),
            }
            store::set_not_shared_here(&folder, false);
        }
        if let Some(out) = args.get(4) {
            let _ = std::fs::write(out, text);
        }
        return Ok(());
    }
    if args.len() >= 3 && args[1] == "--share-again" {
        let folder = PathBuf::from(&args[2]);
        store::set_not_shared_here(&folder, false);
        store::drop_local_under(&folder);
        let people = people::People::load();
        if let Some(out) = args.get(3) {
            let _ = std::fs::write(out, format!("{} faces, {} people
", people.faces.len(), people.people.len()));
        }
        return Ok(());
    }
    if args.len() >= 4 && args[1] == "--rename-person" {
        let mut people = people::People::load();
        let list = people.list();
        let id = match args[2].strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
            Some(n) => list.get(n).map(|e| e.0),
            None => list.iter().find(|e| e.1.as_deref() == Some(args[2].as_str())).map(|e| e.0),
        };
        if let Some(id) = id {
            people.rename(id, &args[3]);
            people.save();
        }
        return Ok(());
    }
    // `--regroup-moves <out.tsv>`: the faces Regroup would move (key, face, from, to by file
    // ids), without saving anything; `--undo-regroup <moves.tsv>` puts such faces back.
    if args.len() >= 3 && args[1] == "--regroup-moves" {
        let p = people::People::load();
        let plan = people::regroup_plan(p.regroup_input());
        let mut text = String::new();
        let mut count = 0;
        for (key, n, from, to) in plan.moves() {
            if let (Some(f), Some(t)) = (p.uid_of(from), p.uid_of(to)) {
                text += &format!("{key}\t{n}\t{f}\t{t}\n");
                count += 1;
            }
        }
        std::fs::write(&args[2], text).expect("writing the moves");
        println!("{count} moves written");
        return Ok(());
    }
    if args.len() >= 3 && args[1] == "--undo-regroup" {
        let text = std::fs::read_to_string(&args[2]).expect("reading the moves");
        let moves = people::read_moves(&text);
        let mut p = people::People::load();
        let (back, touched) = p.undo_moves(&moves);
        p.save();
        println!("{} moves read; {back} faces put back, in {} photos", moves.len(), touched.len());
        // The photos' people lines, as they were (the library's search follows on its next pass).
        let names = p.names_for(&touched);
        use rayon::prelude::*;
        let written = names.par_iter().filter(|(photo, names)| settings::write_people_line(photo, names)).count();
        println!("{written} of {} photos' people lines written", names.len());
        return Ok(());
    }
    // `--recheck-report`: how many faces the recheck flags for each named person, and how long it takes.
    if args.len() >= 2 && args[1] == "--recheck-report" {
        let p = people::People::load();
        let mut named: Vec<(u32, String, usize)> = p.list().into_iter().filter_map(|(id, n, ..)| n.map(|n| (id, n, p.faces.iter().filter(|f| f.person == id).count()))).collect();
        named.sort_by(|a, b| b.2.cmp(&a.2));
        for (id, name, count) in named.into_iter().take(args.get(2).and_then(|n| n.parse().ok()).unwrap_or(8)) {
            let started = std::time::Instant::now();
            let doubts = p.recheck_input(id).map(people::recheck).unwrap_or_default();
            let mut like: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
            for d in &doubts {
                *like.entry(d.like.as_ref().map_or("unlike".to_owned(), |(n, _)| n.clone())).or_default() += 1;
            }
            let mut like: Vec<(String, usize)> = like.into_iter().collect();
            like.sort_by(|a, b| b.1.cmp(&a.1));
            like.truncate(3);
            println!("{name} ({count} faces): {} to check, {:.1} s; {like:?}", doubts.len(), started.elapsed().as_secs_f32());
        }
        return Ok(());
    }
    // `--find-report [n]`: how many faces "Find more" finds for the n people with most faces, and how long it takes.
    if args.len() >= 2 && args[1] == "--find-report" {
        let p = people::People::load();
        let mut named: Vec<(u32, String, usize)> = p.list().into_iter().filter_map(|(id, n, ..)| n.map(|n| (id, n, p.faces.iter().filter(|f| f.person == id).count()))).collect();
        named.sort_by(|a, b| b.2.cmp(&a.2));
        for (id, name, count) in named.into_iter().take(args.get(2).and_then(|n| n.parse().ok()).unwrap_or(8)) {
            let started = std::time::Instant::now();
            let found = p.find_input(id, &Default::default()).map(people::find_like).unwrap_or_default();
            let low = found.iter().filter(|f| f.score < 0.7).count();
            println!("{name} ({count} faces): {} found ({low} below 70% alike), {:.1} s", found.len(), started.elapsed().as_secs_f32());
        }
        return Ok(());
    }
    // `--close-bench <list> <out>`: faces (`photo<tab>x,y,w,h` a line) fingerprinted again from
    // each photo's biggest preview (for measuring): `line<tab>size<tab>print`.
    if args.len() >= 4 && args[1] == "--close-bench" {
        use rayon::prelude::*;
        let text = std::fs::read_to_string(&args[2]).unwrap_or_default();
        let mut by: std::collections::BTreeMap<&str, Vec<(usize, [f32; 4])>> = Default::default();
        for (i, l) in text.lines().enumerate() {
            let Some((photo, a)) = l.split_once('\t') else { continue };
            let v: Vec<f32> = a.split(',').filter_map(|x| x.parse().ok()).collect();
            if v.len() == 4 {
                by.entry(photo).or_default().push((i, [v[0], v[1], v[2], v[3]]));
            }
        }
        let rows: Vec<String> = by
            .into_iter()
            .collect::<Vec<_>>()
            .into_par_iter()
            .flat_map_iter(|(photo, faces)| {
                let t = std::time::Instant::now();
                let pic = filmstrip::preview_large(std::path::Path::new(photo), 6000);
                let ms = t.elapsed().as_millis();
                faces.into_iter().map(move |(i, a)| match &pic {
                    Some(p) => format!("{i}\t{}x{}\t{ms}\t{}\n", p.width(), p.height(), people::fingerprint_close(p, a).map_or(String::new(), |v| store::pack(&v))),
                    None => format!("{i}\tnone\t{ms}\t\n"),
                }).collect::<Vec<_>>()
            })
            .collect();
        let _ = std::fs::write(&args[3], rows.concat());
        return Ok(());
    }
    // `--sort-groups`: split the mixed unnamed groups as the first start does, and save (for
    // testing, on a copy of a library).
    if args.len() >= 2 && args[1] == "--sort-groups" {
        let mut p = people::People::load();
        let before = p.sizes();
        let started = std::time::Instant::now();
        let split = p.sort_groups();
        println!("{before}; {split} split in {:.1} s; {}", started.elapsed().as_secs_f32(), p.sizes());
        p.save();
        return Ok(());
    }
    // `--match-report <name>`: why "Find more" finds what it finds for one person (for
    // measuring): how alike the unnamed faces are, and which of its limits each falls under.
    if args.len() >= 3 && args[1] == "--match-report" {
        println!("{}", people::People::load().match_report(&args[2]));
        return Ok(());
    }
    // `--face-check <photo> <out-folder> [x,y,w,h ...]`: the faces found in a photo now, and the
    // given face areas drawn on the preview faces are found in and on the bigger one cards use.
    if args.len() >= 4 && args[1] == "--face-check" {
        let photo = PathBuf::from(&args[2]);
        let out = PathBuf::from(&args[3]);
        let _ = std::fs::create_dir_all(&out);
        let mut report = String::new();
        let areas: Vec<[f32; 4]> = args[4..].iter().filter_map(|a| {
            let v: Vec<f32> = a.split(',').filter_map(|x| x.parse().ok()).collect();
            (v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
        }).collect();
        for side in [480u32, 600, 1600, 4000] {
            let Some(pic) = filmstrip::preview(&photo, side) else { report += &format!("preview {side}: none\n"); continue };
            report += &format!("preview {side}: {}x{}\n", pic.width(), pic.height());
            if side == 1600 {
                for (n, a, _) in people::find_faces_in(&pic, "check", &photo) {
                    report += &format!("  found now: {n} {:.4},{:.4},{:.4},{:.4}\n", a[0], a[1], a[2], a[3]);
                }
            }
            let mut img = image::DynamicImage::ImageRgb8(pic).to_rgb8();
            let (w, h) = (img.width() as f32, img.height() as f32);
            for a in &areas {
                let (x0, y0, x1, y1) = ((a[0] * w) as i32, (a[1] * h) as i32, ((a[0] + a[2]) * w) as i32, ((a[1] + a[3]) * h) as i32);
                for t in 0..4 {
                    for x in x0..=x1 {
                        for y in [y0 + t, y1 - t] {
                            if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
                                img.put_pixel(x as u32, y as u32, image::Rgb([255, 40, 40]));
                            }
                        }
                    }
                    for y in y0..=y1 {
                        for x in [x0 + t, x1 - t] {
                            if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
                                img.put_pixel(x as u32, y as u32, image::Rgb([255, 40, 40]));
                            }
                        }
                    }
                }
            }
            let small = image::imageops::resize(&img, 1200, (1200.0 * h / w) as u32, image::imageops::FilterType::Triangle);
            let _ = small.save(out.join(format!("preview-{side}.jpg")));
        }
        let _ = std::fs::write(out.join("report.txt"), report);
        return Ok(());
    }
    // `--unread-report <out>`: the photos in the library a pass would read again (faces or
    // content not known), and whether a preview of each can be made.
    if args.len() >= 3 && args[1] == "--unread-report" {
        let listed: Vec<(PathBuf, String)> = library::index_stamps()
            .into_iter()
            .filter_map(|(path, size, time)| {
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some((path, people::key_of(&name, size, time)))
            })
            .collect();
        let pairs: Vec<(&std::path::Path, &str)> = listed.iter().map(|(p, k)| (p.as_path(), k.as_str())).collect();
        let mut pe = people::People::load();
        let (faces_known, _) = pe.known_all(pairs.iter().copied(), |_| true);
        let mut pics = clip::Pictures::load();
        pics.rekey(&pairs, |_| true);
        let set: std::collections::HashSet<&std::path::Path> = listed.iter().map(|(p, _)| p.as_path()).collect();
        let mut out = String::new();
        let (mut nf, mut nc) = (0, 0);
        for (((path, k), f), _) in listed.iter().zip(&faces_known).zip(0..) {
            let c = pics.known(path, k, |p| set.contains(p));
            if *f && c {
                continue;
            }
            nf += !*f as usize;
            nc += !c as usize;
            let t = std::time::Instant::now();
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            let pic = filmstrip::preview(path, 1600);
            out += &format!("{}\tfaces {}\tcontent {}\t{} MB\tpreview {}\t{:.1} s\n", path.display(), if *f { "known" } else { "NEW" }, if c { "known" } else { "NEW" }, size / 1_000_000, pic.map_or("FAILED".to_owned(), |p| format!("{}x{}", p.width(), p.height())), t.elapsed().as_secs_f32());
            let _ = std::fs::write(&args[2], format!("{} listed; faces not known {nf}, content not known {nc}\n{out}", listed.len()));
        }
        let _ = std::fs::write(&args[2], format!("{} listed; faces not known {nf}, content not known {nc}\n{out}", listed.len()));
        return Ok(());
    }
    // `--view-bench <name>`: how long the person view's work takes for one person (for measuring).
    if args.len() >= 3 && args[1] == "--view-bench" {
        let mut p = people::People::load();
        let id = p.list().into_iter().find(|(_, n, ..)| n.as_deref() == Some(args[2].as_str())).map(|(id, ..)| id).unwrap_or(0);
        let t = std::time::Instant::now();
        let lap = |what: &str| println!("{what}: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
        let g = p.shown_generation();
        lap(&format!("summary (generation {g})"));
        let faces = p.faces_of(id);
        lap(&format!("faces_of ({} faces)", faces.len()));
        let _ = p.likeness(id, &faces);
        lap("likeness");
        let _ = p.similar_named(id);
        lap("similar_named");
        let m = p.maybe(id);
        lap(&format!("maybe ({})", m.len()));
        let _: Vec<_> = p.list();
        lap("list");
        let input = p.recheck_input(id);
        lap("recheck_input");
        let doubts = input.map(people::recheck).unwrap_or_default();
        lap(&format!("recheck ({})", doubts.len()));
        let in_set: std::collections::HashSet<&std::path::Path> = faces.iter().map(|f| f.photo.as_path()).collect();
        let n = doubts.iter().filter(|d| in_set.contains(d.photo.as_path())).count();
        lap(&format!("doubts filter, per frame ({n})"));
        let print = p.faces[0].print.clone();
        p.add_faces(std::path::Path::new("bench.jpg"), "bench|1|t1", vec![(0, [0.0; 4], print)]);
        lap("add_faces (one face)");
        let g2 = p.shown_generation();
        lap(&format!("summary after a new face (generation {g2})"));
        if args.get(3).map(String::as_str) == Some("save") {
            p.save();
            lap("save");
        }
        return Ok(());
    }
    // `--regroup-report`: what Regroup would move in the library, without saving anything.
    if args.len() >= 2 && args[1] == "--regroup-report" {
        let mut p = people::People::load();
        let before: std::collections::HashMap<String, usize> = p.list().into_iter().filter_map(|(id, n, ..)| n.map(|n| (n, p.faces.iter().filter(|f| f.person == id).count()))).collect();
        let groups = p.list().len();
        let was: Vec<u32> = p.faces.iter().map(|f| f.person).collect();
        let loaded = started().elapsed();
        let (moved, touched, skipped) = p.regroup();
        println!("faces {}, groups shown {groups}; regroup moves {moved} faces in {} photos; skipped {skipped:?}; loaded in {:.1} s, regrouped in {:.1} s", p.faces.len(), touched.len(), loaded.as_secs_f32(), (started().elapsed() - loaded).as_secs_f32());
        // Every face that moved, and every face already named, for a contact sheet.
        if let Some(out) = args.get(2) {
            let mut lines = String::new();
            for (f, w) in p.faces.iter().zip(&was) {
                if let Some(name) = p.name_of(f.person) {
                    let how = if *w == f.person { "had" } else { "moved" };
                    lines += &format!("{name}	{how}	{}	{}	{}
", f.key, f.n, f.photo.display());
                }
            }
            let _ = std::fs::write(out, lines);
        }
        let mut names: Vec<(String, usize, usize)> = p.list().into_iter().filter_map(|(id, n, ..)| n.map(|n| { let now = p.faces.iter().filter(|f| f.person == id).count(); (n.clone(), *before.get(&n).unwrap_or(&0), now) })).collect();
        names.sort_by(|a, b| b.2.cmp(&a.2));
        for (n, b, a) in names {
            println!("  {n}: {b} -> {a} faces");
        }
        println!("groups shown after: {}", p.list().len());
        return Ok(());
    }
    if args.len() >= 3 && args[1] == "--dump-clip" {
        print!("{}", clip::describe());
        println!("tokens of {:?}: {:?}", args[2], clip::tokens(&args[2]));
        let phrase = clip::text_embedding(&args[2]);
        for file in &args[3..] {
            let path = PathBuf::from(file);
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let Some(pic) = filmstrip::preview(&path, 448) else {
                println!("{name}: no preview");
                continue;
            };
            let started = std::time::Instant::now();
            match clip::image_embedding(&pic) {
                Ok(e) => {
                    let took = started.elapsed().as_millis();
                    let score = phrase.as_ref().map(|p| clip::similarity(p, &e)).unwrap_or(0.0);
                    let words: Vec<String> = clip::suggest(&e).unwrap_or_default().iter().map(|(w, s)| format!("{w} {s:.3}")).collect();
                    let mut all: Vec<(String, f32)> = develop_engine::auto_words::built_in().iter().map(|w| (w.text.clone(), clip::similarity(&w.numbers, &e))).collect();
                    all.sort_by(|a, b| b.1.total_cmp(&a.1));
                    let mut sorted: Vec<f32> = all.iter().map(|x| x.1).collect();
                    sorted.sort_by(f32::total_cmp);
                    println!("   median {:.3}; top: {}", sorted[sorted.len() / 2], all.iter().take(8).map(|(w, s)| format!("{w} {s:.3}")).collect::<Vec<_>>().join(", "));
                    println!("{name} ({took} ms): phrase {score:.3} | {}", words.join(", "));
                }
                Err(e) => println!("{name}: {e}"),
            }
        }
        return Ok(());
    }
    // Diagnostic: `app --dump-faces <folder for face crops> <photos...>` finds the faces in each
    // photo's preview, saves each lined-up face, and prints how alike every pair is.
    if args.len() >= 4 && args[1] == "--dump-faces" {
        let out = PathBuf::from(&args[2]);
        let _ = std::fs::create_dir_all(&out);
        let mut all: Vec<(String, Vec<f32>)> = Vec::new();
        for file in &args[3..] {
            let path = PathBuf::from(file);
            let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let Some(pic) = filmstrip::preview(&path, 1600) else {
                println!("{name}: no preview");
                continue;
            };
            let (w, h) = (pic.width() as usize, pic.height() as usize);
            match skin::faces(pic.as_raw(), w, h) {
                Ok(found) => {
                    println!("{name}: {w}x{h}, {} faces", found.len());
                    for (i, f) in found.iter().enumerate() {
                        let crop = faces::align(pic.as_raw(), w, h, &f.landmarks);
                        let _ = image::save_buffer(out.join(format!("{name}-{i}.png")), &crop, 112, 112, image::ColorType::Rgb8);
                        match faces::fingerprint(pic.as_raw(), w, h, &f.landmarks) {
                            Ok(fp) => all.push((format!("{name}-{i}"), fp)),
                            Err(e) => println!("  {i}: {e}"),
                        }
                        println!("  {i}: box {:.0},{:.0} {:.0}x{:.0} score {:.2}", f.x, f.y, f.w, f.h, f.score);
                    }
                }
                Err(e) => println!("{name}: {e}"),
            }
        }
        for (i, (a, fa)) in all.iter().enumerate() {
            for (b, fb) in &all[i + 1..] {
                println!("{a} ~ {b}: {:.3}", faces::similarity_of(fa, fb));
            }
        }
        return Ok(());
    }
    if args.len() >= 4 && args[1] == "--dump-raw" {
        let _ = std::fs::write(&args[3], raw::describe(std::path::Path::new(&args[2])));
        return Ok(());
    }

    // `app <photo> --export <file> ...` and `--auto-wb <file>` (how the MCP server renders and
    // measures): no window at all, so
    // nothing flashes up on screen while an assistant works. Falls back to a window if the GPU
    // cannot be reached without one.
    let scripted = args.len() >= 4 && (args[2] == "--export" || args.iter().any(|a| a == "--auto-wb"));
    if scripted && headless::run(std::env::args_os().nth(1).map(PathBuf::from)) {
        return Ok(());
    }

    // `app --background`: the icon by the clock, and what runs while the window is closed (see
    // background.rs).
    if args.get(1).is_some_and(|a| a == "--background") {
        background::run();
        return Ok(());
    }
    // Develop is running with its window hidden: that one comes back.
    if args.len() <= 2 && background::ask_hidden(std::env::args_os().nth(1).map(PathBuf::from).as_deref()) {
        return Ok(());
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_icon(app_icon())
            // DEVELOP_WINDOW=<width>x<height>: another starting size (screenshots).
            .with_inner_size(
                std::env::var("DEVELOP_WINDOW")
                    .ok()
                    .and_then(|v| v.split_once('x').and_then(|(w, h)| Some([w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?])))
                    .unwrap_or([1600.0, 1000.0]),
            )
            .with_min_inner_size([900.0, 600.0])
            .with_drag_and_drop(true),
        wgpu_options: egui_wgpu::WgpuConfiguration {
            // A 61 MP frame is 9504 px wide; wgpu's default limit is 8192. Ask for what the GPU has.
            device_descriptor: Arc::new(|adapter| {
                let required_limits = develop_engine::render::limits(adapter).unwrap_or_else(|e| {
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Error)
                        .set_title("Develop")
                        .set_description(format!("Develop can't draw photos with this computer's graphics. Updating the graphics driver may help.\n\n{e}"))
                        .show();
                    std::process::exit(1)
                });
                wgpu::DeviceDescriptor {
                    label: Some("develop device"),
                    required_features: wgpu::Features::empty(),
                    required_limits,
                }
            }),
            ..Default::default()
        },
        #[cfg(windows)]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::windows::EventLoopBuilderExtWindows;
            builder.with_msg_hook(|msg| {
                show_to_close(msg);
                false
            });
        })),
        ..Default::default()
    };

    eframe::run_native(
        TITLE,
        options,
        Box::new(|cc| Box::new(App::new(cc, std::env::args_os().nth(1).map(PathBuf::from)))),
    )
}

/// Asked to close while minimised (from the taskbar, for one): bring the window back first. It is
/// not drawn while minimised, so it would neither close nor show the question it may ask.
#[cfg(windows)]
fn show_to_close(msg: *const std::ffi::c_void) {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, ShowWindow, MSG, SC_CLOSE, SW_SHOWNOACTIVATE, WM_CLOSE, WM_SYSCOMMAND};
    // SAFETY: winit hands over the message it has just taken from this thread's queue.
    unsafe {
        let msg = &*(msg as *const MSG);
        // (Windows keeps the last four bits of a system command for itself.)
        let close = msg.message == WM_CLOSE || (msg.message == WM_SYSCOMMAND && msg.wParam.0 as u32 & 0xFFF0 == SC_CLOSE);
        if close && IsIconic(msg.hwnd).as_bool() {
            let _ = ShowWindow(msg.hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

/// The window icon (also the taskbar icon while the app runs).
/// The start-up box: shown at once while the library is read in the background.
struct Starting {
    rx: std::sync::mpsc::Receiver<StartMsg>,
    /// How far along (0..1), and what is being read; the bar eases toward it.
    target: f32,
    shown: f32,
    step: String,
    logo: Option<egui::TextureHandle>,
    /// Sharing library folders from here: not to be cut off by closing the window.
    sharing: bool,
    /// Data files written when it began (see store::WRITTEN).
    written: usize,
}

enum StartMsg {
    Progress(f32, String),
    /// The library, and what to say about sharing it (and whether that went well).
    Done(library::Library, Option<(String, bool)>),
}

impl Starting {
    fn begin(ctx: &egui::Context, work: library::Work) -> Self {
        let sharing = !work.make.is_empty();
        let (tx, rx) = std::sync::mpsc::channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let report = |f: f32, step: &str| {
                let _ = tx.send(StartMsg::Progress(f, step.to_owned()));
                c.request_repaint();
            };
            let (library, told) = work.run(&report);
            let _ = tx.send(StartMsg::Done(library, told));
            c.request_repaint();
        });
        Self { rx, target: 0.0, shown: 0.0, step: "the photo index".into(), logo: None, sharing, written: store::WRITTEN.load(std::sync::atomic::Ordering::Relaxed) }
    }
}

/// The copyright year on the start-up box.
const COPYRIGHT_YEAR: &str = "2026";

fn app_icon() -> egui::IconData {
    match image::load_from_memory(include_bytes!("../assets/icon-256.png")) {
        Ok(icon) => {
            let rgba = icon.to_rgba8();
            egui::IconData { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() }
        }
        Err(_) => egui::IconData::default(),
    }
}

/// The base rendering applied underneath the sliders.
/// Time left, in words ("under a minute", "4 min", "1.5 hours").
fn time_left(seconds: f32) -> String {
    let seconds = seconds.ceil() as usize;
    match seconds {
        0..=59 => "under a minute".to_owned(),
        60..=5399 => format!("{} min", (seconds + 30) / 60),
        _ => format!("{:.1} hours", seconds as f32 / 3600.0),
    }
}

/// A photo being dragged out of the People view onto another person.
struct DragFace {
    /// Each photo with the person (group) it is taken from.
    items: Vec<(u32, PathBuf)>,
}

/// The corner button of a photo card in the People view.
#[derive(Clone, Copy, PartialEq)]
enum CardButton {
    /// × on hover: take the photo out of this person.
    Remove,
    /// ✓ always: yes, this is them.
    Confirm,
}

/// Pick with a click (one), Ctrl-click (add or remove) or Shift-click (a run from `anchor`).
fn pick(selected: &mut std::collections::BTreeSet<PathBuf>, anchor: &mut Option<PathBuf>, list: &[PathBuf], index: usize, m: egui::Modifiers) {
    let photo = list[index].clone();
    if m.command {
        if !selected.remove(&photo) {
            selected.insert(photo.clone());
        }
        *anchor = Some(photo);
    } else if m.shift {
        let from = anchor.as_ref().and_then(|a| list.iter().position(|p| p == a)).unwrap_or(index);
        let (a, b) = (from.min(index), from.max(index));
        *selected = list[a..=b].iter().cloned().collect();
    } else {
        *selected = std::iter::once(photo.clone()).collect();
        *anchor = Some(photo);
    }
}

/// Card size for rows that run edge to edge (about `wish` wide), unless too few to fill a row.
fn justified(width: f32, count: usize, wish: f32, gap: f32) -> f32 {
    let columns = (((width + gap) / (wish + gap)).floor() as usize).max(1);
    if count >= columns { (width - gap * (columns - 1) as f32) / columns as f32 - 0.05 } else { wish }
}

/// One photo card in the People view: the photo with the face outlined, a caption under it and
/// a corner button. Returns the card's response and whether the corner button was clicked.
#[allow(clippy::too_many_arguments)]
/// A small spinner in the middle of a card whose picture is still being made.
fn loading_mark(ui: &mut egui::Ui, inner: egui::Rect) {
    let spot = egui::Rect::from_center_size(inner.center(), egui::Vec2::splat(18.0));
    egui::Spinner::new().size(18.0).color(theme::FADED).paint_at(ui, spot);
}

fn person_card(ui: &mut egui::Ui, pictures: &mut pictures::Pictures, photo: &Path, area: [f32; 4], card: f32, picked: bool, dimmed: bool, button: CardButton, caption: &str, id: egui::Id, face_only: bool) -> (egui::Response, bool) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(card, card + 18.0), egui::Sense::click_and_drag());
    let tile = egui::Rect::from_min_size(rect.min, egui::Vec2::splat(card));
    if !ui.is_rect_visible(rect) {
        return (response, false);
    }
    let hovered = ui.rect_contains_pointer(rect);
    let painter = ui.painter().clone();
    let border = if picked {
        egui::Stroke::new(2.0_f32, theme::ACCENT)
    } else if hovered {
        egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(60))
    } else {
        theme::hairline()
    };
    painter.rect(tile, 6.0, if picked { egui::Color32::from_rgb(0x1C, 0x1F, 0x26) } else { theme::WELL }, border);
    let inner = tile.shrink(6.0);
    let tint = if dimmed { egui::Color32::from_gray(90) } else { egui::Color32::WHITE };
    if face_only {
        // The face filling the card (a square close-up around it).
        match pictures.card_face(photo, area) {
            Some(t) => {
                egui::Image::new(&t).rounding(4.0).tint(tint).paint_at(ui, inner);
            }
            None => loading_mark(ui, inner),
        }
    } else if pictures.thumb_pending(photo) {
        loading_mark(ui, inner);
    } else if let Some(t) = pictures.thumb(photo) {
        let size = t.size_vec2();
        let scale = (inner.width() / size.x).min(inner.height() / size.y);
        let pic = egui::Rect::from_center_size(inner.center(), size * scale);
        painter.image(t.id(), pic, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
        let [x, y, w, h] = area;
        let face_rect = egui::Rect::from_min_size(pic.min + egui::vec2(x * pic.width(), y * pic.height()), egui::vec2(w * pic.width(), h * pic.height())).expand(3.0);
        let outline = if button == CardButton::Confirm { theme::TEAL } else { theme::ACCENT };
        painter.rect_stroke(face_rect, 3.0, egui::Stroke::new(1.5_f32, outline));
    }
    let mut job = egui::text::LayoutJob::single_section(caption.to_owned(), egui::TextFormat { font_id: theme::font(11.0), color: theme::FADED, ..Default::default() });
    job.wrap = egui::text::TextWrapping { max_width: card, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.fonts(|f| f.layout_job(job));
    painter.galley(egui::pos2(tile.center().x - galley.size().x / 2.0, tile.bottom() + 3.0), galley, theme::FADED);
    let b_rect = egui::Rect::from_center_size(tile.right_top() + egui::vec2(-15.0, 15.0), egui::Vec2::splat(22.0));
    let (tip, sense) = match button {
        CardButton::Remove => ("Not this person: take this photo out of the set", egui::Sense::click()),
        CardButton::Confirm => ("Yes, this is them: add the photo to this person", egui::Sense::click()),
    };
    let b = ui.interact(b_rect, id.with("corner"), sense).on_hover_text(tip);
    // Magnifying glass, top left: hover it to see the boxed face up close (not needed when the
    // card already shows the face).
    if !face_only {
    let m_rect = egui::Rect::from_center_size(tile.left_top() + egui::vec2(15.0, 15.0), egui::Vec2::splat(22.0));
    let m = ui.interact(m_rect, id.with("zoom"), egui::Sense::hover());
    let m_fill = if m.hovered() { theme::ELEVATED } else { egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xD0) };
    painter.circle(m_rect.center(), 11.0, m_fill, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(if m.hovered() { 120 } else { 50 })));
    let (c, glass) = (m_rect.center() + egui::vec2(-1.5, -1.5), egui::Stroke::new(1.5_f32, theme::TEXT_BRIGHT));
    painter.circle_stroke(c, 4.5, glass);
    painter.line_segment([c + egui::vec2(3.3, 3.3), c + egui::vec2(7.0, 7.0)], egui::Stroke::new(2.0_f32, theme::TEXT_BRIGHT));
    if m.hovered() {
        m.on_hover_ui(|ui| {
            const SIDE: f32 = 280.0;
            match pictures.face(photo, area) {
                Some(t) => {
                    ui.add(egui::Image::new(&t).fit_to_exact_size(egui::Vec2::splat(SIDE)).rounding(6.0));
                }
                None => {
                    let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(SIDE), egui::Sense::hover());
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "Loading…", theme::font(12.0), theme::FADED);
                }
            }
        });
    }
    }
    match button {
        CardButton::Remove if hovered => {
            let fill = if b.hovered() { egui::Color32::from_rgb(0xB9, 0x3B, 0x3B) } else { egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0) };
            painter.circle(b_rect.center(), 11.0, fill, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(60)));
            painter.text(b_rect.center(), egui::Align2::CENTER_CENTER, "×", theme::font(15.0), theme::TEXT_BRIGHT);
        }
        CardButton::Confirm => {
            let fill = if b.hovered() { theme::TEAL } else { egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0) };
            let mark = if b.hovered() { egui::Color32::from_rgb(0x11, 0x12, 0x14) } else { theme::TEAL };
            painter.circle(b_rect.center(), 11.0, fill, egui::Stroke::new(1.5_f32, theme::TEAL));
            let c = b_rect.center();
            painter.add(egui::Shape::line(vec![c + egui::vec2(-5.0, 0.5), c + egui::vec2(-1.5, 4.0), c + egui::vec2(5.0, -3.5)], egui::Stroke::new(2.0_f32, mark)));
        }
        _ => {}
    }
    (response, b.clicked())
}

/// What the left panel shows.
#[derive(Clone, Copy, PartialEq)]
enum LeftTab {
    Folders = 0,
    FacesMetadata = 1,
}

/// Open the system file browser at `path`: the file selected, or the folder itself.
fn reveal_in_folder(path: &Path) {
    let result = if cfg!(windows) {
        if path.is_file() {
            // Explorer reads `/select,"path"` itself: the usual quoting of the whole argument
            // ("/select,O:\a b\c.jpg" in quotes) makes it ignore the path when the path has a
            // space, and it opens Documents instead. Explorer also wants backslashes.
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let shown = path.display().to_string().replace('/', "\\");
                std::process::Command::new("explorer").raw_arg(format!("/select,\"{shown}\"")).spawn()
            }
            #[cfg(not(windows))]
            {
                std::process::Command::new("explorer").arg(path).spawn()
            }
        } else {
            std::process::Command::new("explorer").arg(path).spawn()
        }
    } else if cfg!(target_os = "macos") {
        if path.is_file() {
            std::process::Command::new("open").arg("-R").arg(path).spawn()
        } else {
            std::process::Command::new("open").arg(path).spawn()
        }
    } else {
        std::process::Command::new("xdg-open").arg(path.parent().filter(|_| path.is_file()).unwrap_or(path)).spawn()
    };
    let _ = result;
}

struct Loaded {
    name: String,
    /// Longer details, shown on hover.
    info: String,
    /// For the header and the telemetry bar.
    camera: String,
    /// When it was taken ("18 Nov 2026, 21:42"), if the file records it.
    taken: Option<String>,
    ext: String,
    full_size: (u32, u32),
    bits: u8,
    seconds: f32,
    /// Camera and lens for lens correction, and the camera's own embedded corrections.
    exif: lens::Exif,
    embedded: Option<lens::Embedded>,
    width: f32,
    height: f32,
    color: CameraColor,
    /// The raw file on disk.
    path: PathBuf,
    /// Shot details to write into exports.
    photo: export::PhotoMeta,
    /// The picture's own noise, for noise reduction (see `raw::noise_model`).
    noise: develop_engine::raw::Noise,
}

/// An Auto look waiting for the answer to `look_run::already_edited`.
struct LookAsk {
    look: looks::Look,
    photos: Vec<PathBuf>,
    edited: std::collections::HashSet<PathBuf>,
    replace: bool,
}

/// An export of several photos: each is opened in turn, exported with its own remembered
/// settings, and the photo that was open is brought back at the end.
struct Batch {
    queue: std::collections::VecDeque<PathBuf>,
    dir: PathBuf,
    total: usize,
    done: usize,
    failed: Vec<String>,
    /// The photo being worked on, and whether its export has been started.
    current: Option<PathBuf>,
    exporting: bool,
    return_to: Option<PathBuf>,
    /// Close the app when finished (command-line batch).
    quit: bool,
    /// Put this Auto look on each photo instead of exporting it.
    look: Option<looks::Look>,
    /// The photo whose new AI Denoise setting shows once it is opened again.
    stale: Option<PathBuf>,
}

/// The open photo for Auto: its sliders, and drawing it.
impl auto::Canvas for App {
    fn dials(&mut self) -> auto::Dials<'_> {
        auto::Dials { adjust: &mut self.adjust, presence: &mut self.presence, tint: &mut self.tint, luminance: &mut self.sharpen[4], curve: &mut self.curve }
    }

    fn as_shot(&self) -> f32 {
        self.loaded.as_ref().map_or(self.adjust.kelvin, |l| l.color.as_shot_kelvin)
    }

    fn size(&self) -> (u32, u32) {
        self.loaded.as_ref().map_or((0, 0), |l| self.output_size(l))
    }

    fn draw(&mut self, part: [f32; 4], width: u32, height: u32) -> Option<Vec<u8>> {
        self.sync_profile();
        self.sync_removals_now();
        let loaded = self.loaded.as_ref()?;
        self.sync_heal();
        let uniforms = self.uniforms(loaded, [1.0, 1.0, 0.5, 0.5], true);
        let c = self.crop_region();
        let region = [c[0] + part[0] * c[2], c[1] + part[1] * c[3], part[2] * c[2], part[3] * c[3]];
        let rs = &self.render_state;
        let renderer = rs.renderer.read();
        let rgb16 = renderer.callback_resources.get::<ImageRenderer>()?.render_full(&rs.device, &rs.queue, &uniforms, width, height, region).ok()?;
        Some(rgb16.iter().map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8).collect())
    }
}

/// `stem.ext` in `dir`, or `stem-2.ext`, `stem-3.ext`... if that name is taken.
fn free_name(dir: &std::path::Path, stem: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{n}.{ext}"));
        n += 1;
    }
    path
}

/// A drag in progress in crop mode: which part of the frame (none = rotating), and how
/// things stood when it began.
#[derive(Clone, Copy)]
struct CropDrag {
    handle: Option<crop::Handle>,
    start: crop::Rect,
    origin: egui::Pos2,
    angle: f32,
}

type LoadResult = Result<(DecodedImage, PathBuf, f32), String>;

/// One photo's edit history: the settings before each change (undo), the ones undone
/// (redo), and the settings last recorded.
#[derive(Default)]
struct History {
    undo: Vec<settings::Saved>,
    redo: Vec<settings::Saved>,
    committed: Option<settings::Saved>,
}

/// Mask brush radius limits, as fractions of the picture height.
const MASK_MIN: f32 = masks::MIN_RADIUS;
const MASK_MAX: f32 = masks::MAX_RADIUS;

/// How long the note "Changed by another program" shows.
const OUTSIDE_NOTE_TIME: std::time::Duration = std::time::Duration::from_secs(10);
/// Steps of undo kept per photo.
const HISTORY_STEPS: usize = 200;

/// What the background reader of folders' sidecars sends back: parts of a folder as they are
/// read (for the filmstrip's stars and marks), then the whole folder.
enum FolderPart {
    Early(PathBuf, Vec<(PathBuf, String)>),
    Done(settings::FolderRead),
}

struct App {
    /// Undo / redo, per photo, for as long as the app is open.
    history: std::collections::HashMap<PathBuf, History>,
    /// Update check on launch, the newer release offered, and its download.
    update_check: Option<Receiver<Result<Option<update::Release>, String>>>,
    update_offer: Option<update::Release>,
    update_download: Option<Receiver<update::Progress>>,
    update_fraction: f32,
    update_status: Option<String>,
    /// The open photo's display levels with the tone sliders at zero (`Uniforms::scene`), and
    /// the settings they were measured for.
    scene: std::cell::Cell<[f32; 4]>,
    scene2: std::cell::Cell<[f32; 4]>,
    scene_for: std::cell::RefCell<String>,
    render_state: egui_wgpu::RenderState,
    max_texture: u32,
    adjust: Adjust,
    loaded: Option<Loaded>,
    loading: Option<(String, Receiver<LoadResult>)>,
    /// The photo being opened's working copy, when it may come before the raw (see load_photo).
    copy_loading: Option<Receiver<LoadResult>>,
    /// The raw of the photo showing on its working copy: swapped in once it is decoded.
    full_loading: Option<Receiver<LoadResult>>,
    /// The photo shows on its working copy; its raw is still being decoded.
    stand_in: bool,
    /// An export asked for while the photo showed on its working copy: it starts once the raw is in.
    export_after_full: Option<PathBuf>,
    /// The file being decoded, so the filmstrip can highlight it straight away.
    loading_path: Option<PathBuf>,
    /// Thumbnails of the open file's folder, along the bottom of the window.
    filmstrip: filmstrip::Filmstrip,
    /// Each photo's remembered settings, and the open photo's defaults (what it would show
    /// with nothing remembered). `remember` is off for command-line test runs.
    store: settings::Store,
    defaults: Option<settings::Saved>,
    remember: bool,
    /// Watches the filmstrip's folder for sidecars changed by another program (an AI
    /// assistant through the MCP server, another copy of Develop).
    folder_watch: Option<watch::FolderWatch>,
    /// Photos changed by another program, waiting to be taken in (the open photo waits while
    /// a slider is being dragged or a number typed).
    outside: std::collections::HashSet<PathBuf>,
    /// When the open photo was last changed by another program, for the note under its name.
    outside_note: Option<(PathBuf, Instant)>,
    /// How the edit panel's top gives way in a short window.
    pane: pane::Pane,
    /// The settings the open photo's filmstrip thumbnail currently shows.
    thumb_shows: Option<settings::Saved>,
    /// Settings copied with "Copy settings", in the form they are stored.
    clipboard: Option<settings::Saved>,
    /// What a right-click menu on the picture asked for, handled on the next frame.
    menu_action: Option<filmstrip::Action>,
    /// Last-used export settings on disk, the last export folder and the named presets.
    presets: export::Presets,
    preset_name: String,
    batch: Option<Batch>,
    /// Folder tree on the left, and the folder and photo to come back to on the next start.
    /// AI denoise: whether the open photo has it, a switch waiting to be applied on the next
    /// load (the checkbox, a paste, or `--denoise 1`), and a request to load the photo again.
    denoise: bool,
    denoise_override: Option<bool>,
    reload: bool,
    /// Zoom and position to restore after a reload (so a denoise switch can be compared).
    keep_view: Option<(Option<f32>, egui::Vec2)>,
    /// Whether the open file is a Bayer raw the AI denoiser can work on.
    can_denoise: bool,
    /// What kind of file is open (see `DecodedImage::input_mode`), and a DNG's own baseline
    /// exposure in stops.
    input_mode: u8,
    file_baseline: Option<f32>,
    /// Extra baseline exposure for the open photo's camera maker (see maker_baseline).
    maker_baseline: f32,
    /// Side panels shown ([ and ] toggle them), the A/B split and where its divider is
    /// (0..1 across the canvas), the clipping warning, and the small app icon in the top bar.
    show_left: bool,
    show_right: bool,
    /// What the left panel shows (Folders or Faces & Metadata), and the window layout saved
    /// between runs.
    left_tab: LeftTab,
    layout: settings::Layout,
    /// The name box of a person being named should take the keyboard (once, when it opens).
    rename_focus: bool,
    ab_split: bool,
    ab_pos: f32,
    clipping: bool,
    /// Presence (texture, clarity, dehaze) and lens correction of the open photo, the Lensfun
    /// profiles found, the profile matched to the open photo, and the maker picked in the panel.
    presence: [f32; 3],
    /// How much colour dark tones lose with Develop's own profile (0..100).
    shadow_fade: f32,
    /// AI Denoise's amount, 0..100 (see `Saved::denoise_amount`); a change opens the photo again.
    denoise_amount: f32,
    /// The amount the open picture was decoded with.
    denoise_amount_used: f32,
    /// Develop's own profile for the open photo's camera.
    own_profile: Option<profile::Own>,
    /// The Auto look on the open photo, if one was picked since it was opened.
    look: Option<looks::Active>,
    /// The look, and the settings, to bring back once the photo is open again (AI Denoise).
    look_kept: Option<(PathBuf, looks::Active, settings::Saved)>,
    /// `--look`: 1..4 = Neutral, Portrait, Punchy, De-log, put on once the photo is ready (testing).
    pending_look: Option<(usize, f32)>,
    /// Tone curve (point curve and parametric regions) and Color Mixer of the open photo, the
    /// mixer tab shown (0 hue, 1 saturation, 2 luminance), and the curve point being dragged.
    curve: Vec<[f32; 2]>,
    regions: [f32; 4],
    hsl: [[f32; 8]; 3],
    hsl_tab: usize,
    /// Black & white, and its mix (how bright each colour becomes, -100..100).
    mono: bool,
    mono_mix: [f32; 8],
    /// Develop presets, the name typed for a new one, and whether it takes white balance.
    develop_presets: settings::Presets,
    develop_preset_name: String,
    preset_wb: bool,
    /// The name typed for a new version, and a version shown as "before" in the A/B split.
    version_name: String,
    compare: Option<settings::Saved>,
    /// A version to switch to once its photo has opened (clicked in the filmstrip).
    pending_version: Option<(PathBuf, usize)>,
    /// Export the photo once `pending_version` is open ("Export this version…").
    pending_version_export: bool,
    /// The version being edited (photo, version name): the sliders change that version, not
    /// the photo's main edit, and save to it as they go.
    editing_version: Option<(PathBuf, String)>,
    /// The UI size last saved (1.0 = as Windows or macOS scales the screen).
    ui_size: f32,
    /// The Settings window, while open.
    settings_win: Option<settings_window::Window>,
    /// DEVELOP_SHOW: screens to open once the photo is in (screenshots).
    screenshot_show: Option<String>,
    curve_drag: Option<usize>,
    /// The white balance eyedropper is waiting for a click on the picture (W).
    wb_pick: bool,
    /// The person being named in the People list, and the name typed so far.
    person_rename: Option<(u32, String)>,
    /// Faces' small pictures for the People list, by file.
    face_textures: std::collections::HashMap<PathBuf, Option<egui::TextureHandle>>,
    /// The shot details of the photo shown in the EXIF section (read once per photo).
    exif_shown: Option<(PathBuf, export::PhotoMeta)>,
    /// The person shown in the main pane (the People view), its pictures, and the People list's
    /// filter and whether it shows everyone.
    person_view: Option<u32>,
    /// A photo opened from a person's page: whose page to go back to, and the filmstrip results it
    /// came with (once other photos are shown, the way back goes).
    person_return: Option<(u32, String, u64)>,
    people_pictures: pictures::Pictures,
    people_filter: String,
    people_show_all: bool,
    /// The person a dragged photo would go to (the face under the pointer), for the drag label.
    drop_hint: Option<String>,
    /// Move to…: the summary waiting for a yes, the move under way (with its last progress), and
    /// how the last one ended.
    move_plan: Option<mover::Plan>,
    move_job: Option<mover::Job>,
    move_progress: (u64, u64, String),
    /// Before copying: files checked against the destination, of all.
    move_check: Option<(usize, usize)>,
    /// The person page's faces, possible matches and names, for the people library as it was
    /// (its generation) and that person: worked out once, not on every frame.
    person_view_data: Option<(u64, u32, std::rc::Rc<PersonViewData>)>,
    /// The recheck of the person shown: for which person and people data, the doubtful faces
    /// found, and the check still running (in the background).
    person_check: Option<PersonCheck>,
    person_find: Option<PersonFind>,
    /// `--person N`: open that person once the library has been read.
    person_at_start: Option<usize>,
    /// Face pictures the People list may still read from disk this frame.
    face_loads_left: usize,
    /// Writes people's names into `.dvlp` files of folders not open, in the background.
    names_writer: Option<std::sync::mpsc::Sender<(PathBuf, Vec<String>)>>,
    /// Reads the `.dvlp` files of the folders of library search results, in the background (a
    /// search can span hundreds of folders on a network drive), and the folders asked for.
    folder_reader: Option<(mpsc::Sender<PathBuf>, mpsc::Receiver<FolderPart>)>,
    folders_asked: std::collections::HashSet<PathBuf>,
    /// Folders whose edits other parts of the window want read (photos picked on a person's
    /// page): read in the background like the results' folders.
    folders_wanted: Vec<PathBuf>,
    /// The library search running in the background.
    search_job: Option<mpsc::Receiver<library::Found>>,
    /// The search results whose folders were last sent to be read (`results_serial`).
    result_dirs_serial: u64,
    /// The person page: all their photos, least alike first, or only the unlike ones.
    person_show: PersonShow,
    /// The person page's cards: the face up close, or the whole photo with the face boxed.
    person_cards_face: bool,
    /// While the library is read at start: the start-up box, and what waits for the library.
    starting: Option<Starting>,
    /// Library folders being shared in the background (the window carries on meanwhile).
    sharing: Option<Starting>,
    /// The sharing details window is open (from the top bar).
    sharing_open: bool,
    move_result: Option<(String, bool)>,
    /// The folder whose capture dates were last asked of the library's index.
    dates_asked: Option<PathBuf>,
    /// A library folder the user asked to share (the question showing), and how it went.
    share_ask: Option<PathBuf>,
    /// A shared library folder the user asked to stop sharing (the question showing).
    unshare_ask: Option<PathBuf>,
    share_result: Option<(String, bool)>,
    /// Send to the server: the photos and the batch name being typed.
    send_ask: Option<(Vec<PathBuf>, String)>,
    /// Photos to move to the Recycle Bin or Trash, once the user says yes.
    delete_ask: Option<Vec<PathBuf>>,
    /// What went wrong deleting, to show.
    delete_note: Option<String>,
    /// Tests only (DEVELOP_SHOW=deleteyes): answer the Delete question with yes.
    delete_test_yes: bool,
    /// Asked before an Auto look goes on several photos of which some are edited.
    look_ask: Option<LookAsk>,
    /// Quick rating: its window, the ticks chosen, and what the last run added (for Undo).
    quick: Option<quick::Window>,
    quick_choices: quick::Choices,
    quick_undo: Option<(Vec<(PathBuf, Vec<String>, u8)>, std::time::Instant)>,
    /// Connect to a server with a code: address, code, address away from home.
    connect_ask: Option<(String, String, String)>,
    /// Filing for uploads: pattern, and the folder for photos with no date (None: skip them).
    filing_ask: Option<(String, Option<String>, Option<bool>)>,
    /// The filing window waits for the server's answer.
    filing_wait: bool,
    /// What the last Find more or Undo did, shown for a few seconds.
    regroup_note: Option<(String, std::time::Instant)>,
    /// The last faces added (Find more) are kept, so it can be undone.
    regroup_undo: bool,
    /// Closing while faces are being read: the question is showing, or the user said quit.
    quit_asked: bool,
    quit_ok: bool,
    /// Photos picked in the People view (click, Ctrl-click, Shift-click), to drag or take out
    /// together, and the one Shift-click counts from.
    person_selected: std::collections::BTreeSet<PathBuf>,
    person_anchor: Option<PathBuf>,
    /// The same for the possible matches under the divider.
    maybe_selected: std::collections::BTreeSet<PathBuf>,
    maybe_anchor: Option<PathBuf>,
    /// Library folders and their index (search across folders).
    library: library::Library,
    /// Whether the library was indexing on the last frame (to search again when it finishes).
    library_was_indexing: bool,
    /// Keyword suggestions for the open photo (CLIP), worked out in the background.
    suggestions: Option<(PathBuf, Vec<(String, f32)>)>,
    /// The automatic keywords of the photos the Keywords section works on, with how many of them
    /// have each; for the library's revision they were gathered at.
    automatic: (u64, Vec<PathBuf>, Vec<(develop_engine::library::Automatic, usize)>),
    suggest_job: Option<(PathBuf, Receiver<Vec<(String, f32)>>)>,
    /// The keyword being typed in the Keywords section.
    keyword_draft: String,
    /// The last Auto white balance's result, shown under the buttons.
    auto_wb_note: Option<String>,
    /// `--auto-wb-skin 1`: with `--auto-wb`, go by skin only (the Skin button).
    auto_wb_skin: bool,
    /// `--auto-wb <file>`: find the white balance, write the result there as JSON, and quit
    /// (with `--with-settings 1`; for the MCP server).
    pending_auto_wb: Option<PathBuf>,
    /// Scroll the edit panel to the Tone Curve and Color Mixer on the next frame (`--show-curve`,
    /// for testing).
    curve_reveal: bool,
    /// Open the Presets and Versions sections on the next frame (`--open-sections`, testing).
    sections_reveal: bool,
    /// Command-line runs: apply the photo's saved settings (`--with-settings 1`, used by the
    /// MCP server's previews and exports) without remembering anything.
    with_settings: bool,
    lens: lens::LensSettings,
    lens_db: lens::Database,
    lens_auto: Option<usize>,
    lens_make_pick: Option<String>,
    icon: Option<egui::TextureHandle>,
    /// Crop of the open photo (on the picture as stored), the crop the user last asked for
    /// (rotating shrinks the real one to fit; rotating back restores this), and the
    /// straighten angle in degrees.
    /// Sharpening: amount (0-150), radius (px), detail (0-100), masking (0-100).
    /// Sharpening (amount, radius, detail, masking), then noise reduction (luminance, color).
    sharpen: [f32; 10],
    /// Tint, -150 (green) to +150 (magenta), relative to the as-shot white balance.
    tint: f32,
    /// Strength per unit of Amount (`--sharpen-scale` overrides).
    sharpen_scale: f32,
    crop: crop::Rect,
    crop_wish: crop::Rect,
    angle: f32,
    crop_mode: bool,
    /// Locked ratio as (width, height), and its name in the Ratio list.
    crop_ratio: Option<(f32, f32)>,
    crop_ratio_label: String,
    crop_drag: Option<CropDrag>,
    crop_presets: settings::CropPresets,
    new_ratio: (f32, f32),
    new_ratio_name: String,
    explorer: explorer::Explorer,
    session: settings::Session,
    error: Option<String>,
    /// Screen pixels per image pixel; `None` = fit to window.
    zoom: Option<f32>,
    /// Image point (0..1, in display orientation) shown at the centre of the viewport.
    center: egui::Vec2,
    quarter_turns: u8,
    profile: Profile,
    /// What the open photo starts with when nothing was chosen for it.
    default_profile: Profile,
    /// Installed camera profiles available for the open file's camera: (label, profile).
    dcps: Vec<(String, dcp::Dcp, f32)>,
    baseline_exposure: f32,
    /// What the shader is currently set up to render, and the (profile, temperature,
    /// baseline) it was built for.
    render: Option<profile::ProfileRender>,
    render_key: Option<(Profile, i32, u32, u32)>,
    /// Export settings (kept while the app runs), whether the dialog is showing, the export
    /// in progress, and the outcome of the last one.
    export: export::Settings,
    export_open: bool,
    export_job: Option<Receiver<Result<String, String>>>,
    /// Helping the file server make working copies for the phone, while the user isn't busy.
    phone_helper: Option<phone_helper::PhoneHelper>,
    /// The same for the server on this computer, when that is on.
    phone_here: Option<phone_helper::PhoneHelper>,
    /// Whether this window is open or hidden, for what runs without it.
    standby: background::Standby,
    export_status: Option<Result<String, String>>,
    /// `--export <file>`: export as soon as the picture is ready, then quit.
    pending_export: Option<PathBuf>,
    quit_after_export: bool,
    /// Show the "Export complete" window for the export that just finished, and the file or
    /// folder it went to.
    export_popup: bool,
    export_last: Option<PathBuf>,
    /// A Convert to DNG run: its events, how far it is (done, total, current file), and the
    /// switch that stops it.
    dng_job: Option<Receiver<todng::Event>>,
    dng_progress: (usize, usize, String),
    dng_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// The export dialog's DNG choice (original raw data instead of a rendered picture), and
    /// whether to embed the original raw file in it.
    export_dng: bool,
    export_dng_embed: bool,
    /// Spot removal: the open photo's spots, the tool switched on (Q), the spot selected, the
    /// circle being dragged (spot, source rather than target, grab offset), circles hidden
    /// (H), the brush (size as a fraction of the picture height, feather, opacity, clone),
    /// and a small copy of the photo for choosing sources.
    spots: Vec<spots::Spot>,
    spot_tool: bool,
    spot_selected: Option<usize>,
    spot_drag: Option<(usize, bool, [f32; 2])>,
    /// The stroke being painted (texture coordinates).
    spot_paint: Option<Vec<[f32; 2]>>,
    /// Healing gains worked out for the Heal spots, by spot index (= atlas slot); see
    /// `sync_heal`.
    heal_grids: std::cell::RefCell<Vec<Option<spots::HealGrid>>>,
    /// Stroke outlines already traced (see `spot_edges`).
    spot_outlines: std::cell::RefCell<std::collections::HashMap<u64, std::rc::Rc<Vec<[[f32; 2]; 2]>>>>,
    spot_hide: bool,
    /// Remove (see remove_tool.rs).
    remove: remove_tool::RemoveTool,
    spot_brush: spots::Spot,
    spot_preview: spots::Preview,
    /// Open the Heal section on the next frame (the tool was just switched on).
    spot_reveal: bool,
    /// Masks: the open photo's masks, the brush switched on (K), the mask selected, the
    /// brush for new strokes (size, feather, flow, erase, Auto Mask; its points hold a stroke
    /// built from the command line), the stroke being painted, the red overlay (O), and
    /// opening the Masks section on the next frame.
    masks: Vec<masks::Mask>,
    mask_tool: bool,
    mask_selected: Option<usize>,
    mask_brush: masks::Stroke,
    mask_paint: Option<masks::Stroke>,
    /// The gradient and round areas: which tool is on, the area selected, the one being dragged.
    mask_areas: mask_areas::Areas,
    /// The brush as it was before Dodge or Burn made it a gentle one.
    mask_brush_usual: Option<masks::Stroke>,
    mask_overlay: bool,
    /// The same for Dodge and Burn, where the red would hide what is being judged.
    mask_overlay_gentle: bool,
    mask_reveal: bool,
    /// The panel is in its selection mode (it goes to its top when that begins).
    mask_panel_on: bool,
    /// The masks' pictures as drawn and sent to the GPU (see `sync_masks`).
    mask_state: std::cell::RefCell<masks::Drawn>,
    /// Faces on the photo (F): shown or not, the face being named (which face, and the name
    /// typed so far), the open photo's content key (how its faces are filed) and how the camera
    /// turned it (its faces were found on the upright preview), and a search for faces under way
    /// for a photo never looked at.
    /// Perspective correction (Transform): the sliders, the grid over the photo, Guided Upright
    /// (on, the lines drawn, the line being drawn from), Upright waiting for the photo (from the
    /// command line) and a note on what Upright did.
    transform: transform::Settings,
    /// The photo, perspective and angle the crop was last fitted inside.
    fitted_for: Option<(PathBuf, [u32; 6], u32)>,
    transform_grid: bool,
    /// Open the Transform section and scroll to it on the next frame.
    transform_reveal: bool,
    guide_tool: bool,
    guides: Vec<transform::Line>,
    guide_drag: Option<[f32; 2]>,
    upright_wanted: Option<transform::Upright>,
    upright_note: Option<String>,
    show_faces: bool,
    face_naming: Option<(u8, String, bool)>,
    face_key: String,
    camera_turns: u8,
    face_search: Option<String>,
    /// `--name value` pairs from the command line, applied to the first file opened.
    overrides: Vec<(String, f32)>,
    /// `--focus-out <file>`: with `--export`, also measure focus on the full-size picture and
    /// write the report there (for the MCP server).
    focus_out: Option<PathBuf>,
    /// `--info-out <file>`: with `--export`, also write the photo's own (as-shot) white balance
    /// and the temperature used, as JSON (for the MCP server).
    info_out: Option<PathBuf>,
    /// `--exposure-shift <stops>`: added to the exposure after the saved edit is applied, for a
    /// measuring render only (the MCP server judges skin with the faces at 20%).
    exposure_shift: f32,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        let render_state = cc.wgpu_render_state.clone().expect("eframe must run with the wgpu renderer");
        let mut app = Self::with_gpu(&cc.egui_ctx, render_state, initial);
        app.standby = background::Standby::new(cc);
        app
    }

    /// The app on a GPU connection: a window's (see `new`), or one made without a window for
    /// exports (see headless.rs).
    fn with_gpu(egui_ctx: &egui::Context, render_state: egui_wgpu::RenderState, initial: Option<PathBuf>) -> Self {
        // Settings from versions that kept them under another folder name.
        settings::migrate_legacy_settings();
        // How many threads background work may use, before any worker is made.
        workers::load_choice();
        timing("start: before the window's set-up", started());
        let t = std::time::Instant::now();
        theme::apply(egui_ctx);
        timing("start: fonts", t);
        let t = std::time::Instant::now();
        let renderer = if render_state.adapter.get_info().backend == wgpu::Backend::Dx12 {
            ImageRenderer::new_quick(&render_state.device, &render_state.queue, render_state.target_format)
        } else {
            ImageRenderer::new(&render_state.device, &render_state.queue, render_state.target_format)
        };
        render_state.renderer.write().callback_resources.insert(renderer);
        let scopes = scopes::Scopes::new(&render_state.device, render_state.target_format);
        render_state.renderer.write().callback_resources.insert(scopes);
        timing("start: GPU programs", t);
        let max_texture = render_state.device.limits().max_texture_dimension_2d;

        let mut app = Self {
            history: std::collections::HashMap::new(),
            update_check: None,
            update_offer: None,
            update_download: None,
            update_fraction: 0.0,
            update_status: None,
            scene: std::cell::Cell::new(SCENE_DEFAULT),
            scene2: std::cell::Cell::new([0.8, 0.0, 0.0, 0.0]),
            scene_for: std::cell::RefCell::new(String::new()),
            render_state,
            max_texture,
            adjust: Adjust::default(),
            loaded: None,
            loading: None,
            copy_loading: None,
            full_loading: None,
            stand_in: false,
            export_after_full: None,
            loading_path: None,
            filmstrip: filmstrip::Filmstrip::new(egui_ctx),
            store: settings::Store::load(),
            defaults: None,
            // `app file.ARW --something ...` is a test or batch run: start from defaults and
            // leave the remembered settings alone.
            remember: {
                let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
                args.len() <= 2 || std::env::var_os("DEVELOP_REMEMBER").is_some() || (args.len() == 4 && (args[2] == "--export-dialog" || args[2] == "--search" || args[2] == "--person")) || (args.len() == 5 && args[2] == "--move-preview")
            },
            folder_watch: None,
            outside: Default::default(),
            outside_note: None,
            pane: pane::Pane::default(),
            thumb_shows: None,
            clipboard: None,
            menu_action: None,
            presets: export::Presets::disabled(),
            preset_name: String::new(),
            batch: None,
            denoise: false,
            denoise_override: {
                let args: Vec<String> = std::env::args().collect();
                args.iter().position(|a| a == "--denoise").and_then(|i| args.get(i + 1)).map(|v| v == "1")
            },
            reload: false,
            keep_view: None,
            can_denoise: true,
            input_mode: 0,
            file_baseline: None,
            maker_baseline: 0.0,
            show_left: true,
            show_right: true,
            left_tab: LeftTab::Folders,
            layout: settings::Layout::load(),
            rename_focus: false,
            ab_split: false,
            ab_pos: 0.5,
            clipping: false,
            presence: [0.0; 3],
            curve: tone::identity_curve(),
            regions: [0.0; 4],
            hsl: [[0.0; 8]; 3],
            hsl_tab: 1,
            mono: false,
            mono_mix: [0.0; 8],
            develop_presets: settings::Presets::load(),
            develop_preset_name: String::new(),
            preset_wb: false,
            version_name: String::new(),
            compare: None,
            pending_version: None,
            pending_version_export: false,
            editing_version: None,
            ui_size: 1.0,
            settings_win: None,
            screenshot_show: None,
            curve_drag: None,
            wb_pick: false,
            auto_wb_note: None,
            keyword_draft: String::new(),
            suggestions: None,
            automatic: Default::default(),
            suggest_job: None,
            // Read in the background (see Starting): the window shows the start-up box at once.
            library: library::Library::empty(),
            person_rename: None,
            face_textures: std::collections::HashMap::new(),
            exif_shown: None,
            person_view: None,
            person_return: None,
            people_pictures: pictures::Pictures::new(egui_ctx),
            people_filter: String::new(),
            people_show_all: false,
            drop_hint: None,
            regroup_note: None,
            regroup_undo: people::People::regroup_undo_kept(),
            share_ask: None,
            unshare_ask: None,
            share_result: None,
            send_ask: None,
            delete_ask: None,
            delete_note: None,
            delete_test_yes: false,
            look_ask: None,
            quick: None,
            quick_choices: quick::Choices::default(),
            quick_undo: None,
            connect_ask: None,
            filing_ask: None,
            filing_wait: false,
            dates_asked: None,
            move_plan: None,
            move_job: None,
            move_progress: (0, 0, String::new()),
            move_check: None,
            person_view_data: None,
            person_check: None,
            person_find: None,
            person_at_start: None,
            face_loads_left: 0,
            names_writer: None,
            folder_reader: None,
            folders_asked: Default::default(),
            folders_wanted: Vec::new(),
            search_job: None,
            result_dirs_serial: 0,
            person_show: PersonShow::All,
            person_cards_face: false,
            starting: None,
            sharing: None,
            sharing_open: false,
            move_result: None,
            quit_asked: false,
            quit_ok: false,
            person_selected: Default::default(),
            person_anchor: None,
            maybe_selected: Default::default(),
            maybe_anchor: None,
            library_was_indexing: false,
            auto_wb_skin: std::env::args().collect::<Vec<_>>().windows(2).any(|w| w[0] == "--auto-wb-skin" && w[1] == "1"),
            pending_auto_wb: {
                let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
                args.iter().position(|a| a == "--auto-wb").and_then(|i| args.get(i + 1)).map(PathBuf::from)
            },
            curve_reveal: false,
            sections_reveal: false,
            with_settings: false,
            lens: lens::LensSettings::default(),
            lens_db: lens::Database::load(),
            lens_auto: None,
            lens_make_pick: None,
            icon: image::load_from_memory(include_bytes!("../assets/icon-256.png")).ok().map(|icon| {
                let small = icon.resize(72, 72, image::imageops::FilterType::Lanczos3).to_rgba8();
                let pixels = egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw());
                egui_ctx.load_texture("app icon", pixels, egui::TextureOptions::LINEAR)
            }),
            sharpen: settings::SHARPEN_DEFAULT,
            tint: 0.0,
            sharpen_scale: SHARPEN_SCALE,
            crop: crop::FULL,
            crop_wish: crop::FULL,
            angle: 0.0,
            crop_mode: false,
            crop_ratio: None,
            crop_ratio_label: "Free".to_owned(),
            crop_drag: None,
            crop_presets: settings::CropPresets::load(),
            new_ratio: (4.0, 5.0),
            new_ratio_name: String::new(),
            explorer: explorer::Explorer::new(),
            session: settings::Session::load(),
            error: None,
            zoom: None,
            center: egui::vec2(0.5, 0.5),
            quarter_turns: 0,
            profile: Profile::Develop,
            default_profile: Profile::Develop,
            dcps: Vec::new(),
            baseline_exposure: BASELINE_EXPOSURE,
            render: None,
            render_key: None,
            shadow_fade: settings::SHADOW_FADE_DEFAULT,
            denoise_amount: settings::DENOISE_AMOUNT_DEFAULT,
            denoise_amount_used: settings::DENOISE_AMOUNT_DEFAULT,
            own_profile: None,
            look: None,
            look_kept: None,
            pending_look: None,
            export: export::Settings::default(),
            export_open: false,
            export_job: None,
            phone_helper: None,
            phone_here: None,
            standby: Default::default(),
            export_status: None,
            pending_export: {
                let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
                args.iter().position(|a| a == "--export").and_then(|i| args.get(i + 1)).map(PathBuf::from)
            },
            quit_after_export: false,
            export_popup: false,
            export_last: None,
            dng_job: None,
            dng_progress: (0, 0, String::new()),
            dng_cancel: None,
            export_dng: false,
            export_dng_embed: false,
            spots: Vec::new(),
            spot_tool: false,
            spot_selected: None,
            spot_drag: None,
            spot_paint: None,
            spot_outlines: Default::default(),
            heal_grids: Default::default(),
            spot_hide: false,
            remove: Default::default(),
            spot_brush: spots::Spot::brush(),
            spot_preview: spots::Preview::default(),
            spot_reveal: false,
            masks: Vec::new(),
            mask_tool: false,
            mask_selected: None,
            mask_brush: masks::Stroke::brush(),
            mask_paint: None,
            mask_areas: Default::default(),
            mask_brush_usual: None,
            mask_overlay: true,
            mask_overlay_gentle: false,
            mask_reveal: false,
            mask_panel_on: false,
            mask_state: Default::default(),
            transform: transform::DEFAULT,
            fitted_for: None,
            transform_grid: false,
            transform_reveal: false,
            guide_tool: false,
            guides: Vec::new(),
            guide_drag: None,
            upright_wanted: None,
            upright_note: None,
            show_faces: false,
            face_naming: None,
            face_key: String::new(),
            camera_turns: 0,
            face_search: None,
            overrides: {
                let args: Vec<String> = std::env::args().skip(2).collect();
                args.chunks_exact(2).filter_map(|p| Some((p[0].clone(), p[1].parse().ok()?))).collect()
            },
            focus_out: {
                let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
                args.iter().position(|a| a == "--focus-out").and_then(|i| args.get(i + 1)).map(PathBuf::from)
            },
            exposure_shift: {
                let args: Vec<String> = std::env::args().collect();
                args.iter().position(|a| a == "--exposure-shift").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(0.0)
            },
            info_out: {
                let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
                args.iter().position(|a| a == "--info-out").and_then(|i| args.get(i + 1)).map(PathBuf::from)
            },
        };
        if app.remember {
            let (presets, last) = export::Presets::load(settings::export_file());
            app.presets = presets;
            if let Some(last) = last {
                app.export = last;
            }
        }
        // Test / scripting: `app first.ARW [--export-long 800 ...] --batch-export <folder> more.ARW ...`
        // exports the first file and every further raw file named after the folder, then quits.
        let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
        if let (Some(i), Some(first)) = (args.iter().position(|a| a == "--batch-export"), &initial) {
            if let Some(dir) = args.get(i + 1) {
                let mut queue = std::collections::VecDeque::from([first.clone()]);
                queue.extend(
                    args[i + 2..].iter().map(PathBuf::from).filter(|p| filmstrip::is_raw(p)),
                );
                app.batch = Some(Batch {
                    total: queue.len(),
                    queue,
                    dir: PathBuf::from(dir),
                    done: 0,
                    failed: Vec::new(),
                    current: None,
                    exporting: false,
                    return_to: None,
                    quit: true,
                    // `--batch-look <n>` before it: put this Auto look on them instead.
                    look: args.iter().position(|a| a == "--batch-look").and_then(|i| args.get(i + 1)?.to_str()?.parse::<usize>().ok()).and_then(|n| looks::LOOKS.get(n.checked_sub(1)?)).map(|l| l.0),
                    stale: None,
                });
            }
        }
        if app.remember {
            // The layout of the last run.
            app.left_tab = if app.layout.left_tab == 1 { LeftTab::FacesMetadata } else { LeftTab::Folders };
            app.filmstrip.grid_card = app.layout.grid_card.clamp(filmstrip::GRID_MIN, filmstrip::GRID_MAX);
            app.filmstrip.set_grid(app.layout.grid);
        }
        if let Some(path) = initial {
            app.filmstrip.set_grid(false);
            // DEVELOP_VERSION=<n>: open the photo editing its version n (1 = V1; screenshots).
            if let Some(n) = std::env::var("DEVELOP_VERSION").ok().and_then(|v| v.trim().parse::<usize>().ok()).filter(|n| *n > 0) {
                app.pending_version = Some((path.clone(), n - 1));
            }
            app.start_loading(path, egui_ctx);
        } else if app.remember {
            // Started without a file: come back to the photo and folder of the last session.
            if let Some(photo) = app.session.photo.clone().filter(|p| p.is_file()) {
                app.start_loading(photo, egui_ctx);
            }
            if let Some(folder) = app.session.folder.clone().filter(|p| p.is_dir()) {
                app.filmstrip.set_folder(Some(&folder));
            }
        }
        app.starting = Some(Starting::begin(egui_ctx, library::Work::default()));
        timing("start: window set up", started());
        // `--search <words>` (or `library:<words>`): start with the filmstrip searched (tests and
        // screenshots), after the photo's folder is showing.
        let args: Vec<String> = std::env::args().collect();
        if let Some(words) = args.iter().position(|a| a == "--search").and_then(|i| args.get(i + 1)) {
            app.filmstrip.set_search(words);
        }
        // `--person <n>`: start with the n-th person of the People list open (tests and screenshots).
        if let Some(n) = args.iter().position(|a| a == "--person").and_then(|i| args.get(i + 1)).and_then(|n| n.parse::<usize>().ok()) {
            // Once the library has been read.
            app.person_at_start = Some(n);
            // DEVELOP_PERSON_SHOW=least|unlike: open the person page that way (screenshots).
            app.person_show = match std::env::var("DEVELOP_PERSON_SHOW").as_deref() {
                Ok("least") => PersonShow::LeastAlike,
                Ok("unlike") => PersonShow::Unlike,
                _ => PersonShow::All,
            };
            app.person_cards_face = std::env::var("DEVELOP_PERSON_CARDS").is_ok_and(|v| v == "face");
            // DEVELOP_PEOPLE_ALL: the People list with everyone shown (measuring).
            app.people_show_all |= std::env::var_os("DEVELOP_PEOPLE_ALL").is_some();
        }
        // DEVELOP_SHARE=<folder>: start with Share this library…'s question showing, and with
        // DEVELOP_SHARE_NOW go straight into it (tests and screenshots).
        if let Some(folder) = std::env::var_os("DEVELOP_SHARE") {
            app.share_ask = Some(PathBuf::from(folder));
        }
        // `--move-preview <folder> <into>`: start with Move to…'s summary showing (screenshots).
        if let Some(i) = args.iter().position(|a| a == "--move-preview") {
            if let (Some(from), Some(into)) = (args.get(i + 1), args.get(i + 2)) {
                app.move_plan = mover::plan(Path::new(from), Path::new(into)).ok();
            }
        }
        // The UI size the user chose (on top of the system's own display scaling).
        if let Some(z) = ui_size_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| t.trim().parse::<f32>().ok()) {
            app.ui_size = z.clamp(0.5, 3.0);
            egui_ctx.set_zoom_factor(app.ui_size);
        }
        // DEVELOP_ZOOM=<factor>: draw everything larger (screenshots for phones).
        if let Some(z) = std::env::var("DEVELOP_ZOOM").ok().and_then(|v| v.trim().parse::<f32>().ok()) {
            egui_ctx.set_zoom_factor(z.clamp(0.5, 4.0));
            app.ui_size = z.clamp(0.5, 4.0);
        }
        // DEVELOP_SHOW=settings,quick,quickfold,mask,noinfo: open those screens once the photo is
        // in (screenshots for the user guide).
        app.screenshot_show = std::env::var("DEVELOP_SHOW").ok();
        if app.screenshot_show.as_deref().is_some_and(|s| s.contains("noinfo")) {
            prefs::set_flag("photo_info", false);
        }
        // DEVELOP_HIDE=left,right: start with those panels closed (screenshots).
        if let Ok(hide) = std::env::var("DEVELOP_HIDE") {
            app.show_left &= !hide.contains("left");
            app.show_right &= !hide.contains("right");
        }
        // Look for a newer release in the background, except in scripted runs
        // (`app file.ARW --export ...`) and when DEVELOP_NO_UPDATE_CHECK is set.
        let scripted = std::env::args().skip(1).any(|a| a.starts_with("--"));
        if !scripted && std::env::var_os("DEVELOP_NO_UPDATE_CHECK").is_none() {
            let (tx, rx) = mpsc::channel();
            let ctx = egui_ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(update::check());
                ctx.request_repaint();
            });
            app.update_check = Some(rx);
        }
        app
    }

    /// The "Update available" dialog: the new version's release notes, and downloading and
    /// installing it.
    fn update_dialog(&mut self, ctx: &egui::Context) {
        freeze::step("update dialog");
        if let Some(rx) = &self.update_check {
            if let Ok(result) = rx.try_recv() {
                self.update_check = None;
                if let Ok(Some(release)) = result {
                    if settings::skipped_update().as_deref() != Some(release.version.as_str()) {
                        self.update_offer = Some(release);
                    }
                }
            }
        }
        if let Some(rx) = &self.update_download {
            let mut finished = None;
            while let Ok(progress) = rx.try_recv() {
                match progress {
                    update::Progress::Downloading(fraction) => self.update_fraction = fraction,
                    // Past the end: putting it in place.
                    update::Progress::Installing => self.update_fraction = 2.0,
                    other => finished = Some(other),
                }
            }
            match finished {
                Some(update::Progress::Ready(path)) => {
                    self.update_download = None;
                    // The program can't be replaced while its icon or its server runs.
                    background::stop();
                    match update::install(&path) {
                        // The installer (Windows) or the swap script (macOS) takes over once
                        // Develop has closed: closed, not hidden.
                        Ok(()) => {
                            self.library.save_progress();
                            self.store.flush(true);
                            self.quit_ok = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(message) => {
                            self.update_status = Some(message);
                            background::start();
                        }
                    }
                }
                Some(update::Progress::Failed(message)) => {
                    self.update_download = None;
                    self.update_status = Some(message);
                }
                _ => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            }
        }
        let Some(release) = self.update_offer.clone() else { return };
        let (mut start, mut later, mut skip) = (false, false, false);
        egui::Window::new("Update available")
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(540.0)
            .show(ctx, |ui| {
                ui.label(egui::RichText::new(format!("Develop {} is available", release.version)).font(theme::bold(16.0)).color(theme::TEXT));
                ui.label(egui::RichText::new(format!("You have version {}. What's new:", update::current())).font(theme::font(12.5)).color(theme::FADED));
                ui.add_space(6.0);
                ui::hairline(ui);
                egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.add_space(4.0);
                    update::show_notes(ui, &release.notes);
                });
                ui::hairline(ui);
                ui.add_space(8.0);
                if update::needs_administrator() {
                    ui.label(egui::RichText::new("This copy is for everyone on this computer. An administrator has to approve the update, and Develop will close in the other accounts too.").font(theme::font(12.0)).color(theme::TEXT_HEADER));
                    ui.add_space(4.0);
                }
                if let Some(status) = &self.update_status {
                    ui.label(egui::RichText::new(status).font(theme::font(12.0)).color(ui.visuals().error_fg_color));
                    ui.add_space(4.0);
                }
                if self.update_download.is_some() {
                    let bar = if self.update_fraction >= 0.0 { egui::ProgressBar::new(self.update_fraction).show_percentage() } else { egui::ProgressBar::new(0.0).animate(true) };
                    let bar = if self.update_fraction > 1.5 { egui::ProgressBar::new(1.0).animate(true).text("Installing...") } else { bar.text(format!("Downloading {}...", release.asset_name)) };
                    ui.add(bar);
                } else {
                    ui.horizontal(|ui| {
                        if ui::button(ui, "Download and install", egui::vec2(0.0, 30.0), ui::Look::primary(), theme::bold(13.0), None)
                            .on_hover_text("Downloads the installer, then closes Develop to install it")
                            .clicked()
                        {
                            start = true;
                        }
                        if self.update_status.is_some()
                            && ui::button(ui, "Download it yourself", egui::vec2(0.0, 30.0), ui::Look::raised(), theme::font(13.0), None).on_hover_text("Opens the download page in your browser").clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(format!("https://github.com/{}/releases/latest", update::REPOSITORY)));
                        }
                        if ui::button(ui, "Later", egui::vec2(0.0, 30.0), ui::Look::ghost(), theme::font(13.0), None).clicked() {
                            later = true;
                        }
                        if ui::button(ui, "Skip this version", egui::vec2(0.0, 30.0), ui::Look::ghost(), theme::font(13.0), None).clicked() {
                            skip = true;
                        }
                    });
                }
            });
        if start {
            self.update_status = None;
            self.update_fraction = 0.0;
            let (tx, rx) = mpsc::channel();
            let (job, repaint) = (release.clone(), ctx.clone());
            std::thread::spawn(move || {
                update::download(&job, &tx);
                repaint.request_repaint();
            });
            self.update_download = Some(rx);
        }
        if skip {
            settings::skip_update(&release.version);
        }
        if later || skip {
            self.update_offer = None;
            self.update_status = None;
        }
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let picked = rfd::FileDialog::new()
            .set_title("Open photo")
            .add_filter("Photos", &filmstrip::all_extensions().iter().flat_map(|e| [e.clone(), e.to_uppercase()]).collect::<Vec<String>>())
            .add_filter("All files", &["*"])
            .pick_file();
        if let Some(path) = picked {
            self.start_loading(path, ctx);
        }
    }

    /// Stage 1 runs on its own thread so the window stays responsive while 61 MP is demosaiced.
    fn start_loading(&mut self, path: PathBuf, ctx: &egui::Context) {
        if self.loading.is_some() {
            return;
        }
        // Opening a library search result keeps the results showing.
        if !(self.filmstrip.showing_results() && self.filmstrip.shows(&path)) {
            self.filmstrip.set_folder(path.parent());
        }
        self.load_photo(path, ctx);
    }

    /// Open `path` and leave the filmstrip as it is (a batch export goes through photos of many
    /// folders; following each would read every one of them and lose what was showing).
    fn load_photo(&mut self, path: PathBuf, ctx: &egui::Context) {
        if self.loading.is_some() {
            return;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.loading_path = Some(path.clone());
        self.editing_version = None;
        self.store.save_soon();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let max_texture = self.max_texture;
        if self.remember {
            if let Some(dir) = path.parent() {
                self.store.load_folder(dir);
            }
        }
        let remembered = self.remember && self.store.get(&path).is_some_and(|s| s.denoise);
        let denoise = self.denoise_override.take().unwrap_or(remembered);
        // AI Denoise's amount: as set now when the photo is opened again for it, else as kept.
        let again_for_amount = self.loaded.as_ref().is_some_and(|l| l.path == path);
        let amount = match (again_for_amount, self.remember.then(|| self.store.get(&path)).flatten()) {
            (true, _) => self.denoise_amount,
            (false, Some(s)) => s.denoise_amount,
            (false, None) => settings::DENOISE_AMOUNT_DEFAULT,
        };
        self.denoise_amount_used = amount;
        // A raw opens on its working copy when the server has one ready (it holds the same
        // camera data at 2048 pixels, so the edit looks the same), while the raw is decoded
        // alongside and then swapped in (see poll_loader). Not for exports and batches, which
        // need the raw, nor for a photo opened again (AI Denoise), which shows already.
        self.copy_loading = None;
        self.full_loading = None;
        self.stand_in = false;
        self.export_after_full = None;
        let again = self.loaded.as_ref().is_some_and(|l| l.path == path);
        if prefs::flag("open_on_copy", true) && develop_engine::files::is_raw(&path) && !again && self.batch.is_none() && self.pending_export.is_none() && self.overrides.is_empty() {
            let (quick_tx, quick_rx) = mpsc::channel();
            let (path, ctx) = (path.clone(), ctx.clone());
            std::thread::spawn(move || {
                let started = Instant::now();
                // How long to wait for the server: it is only worth it while the raw is still
                // being decoded, and a copy that comes later is not used.
                let copy = crate::phone_helper::working_copy(&path, std::time::Duration::from_secs(20));
                let opened = copy.and_then(|bytes| std::panic::catch_unwind(|| raw::from_working_copy(&path, &bytes, max_texture)).ok()?.ok());
                if let Some(image) = opened {
                    let _ = quick_tx.send(Ok((image, path, started.elapsed().as_secs_f32())));
                    ctx.request_repaint();
                }
            });
            self.copy_loading = Some(quick_rx);
        }
        std::thread::spawn(move || {
            let started = Instant::now();
            let result = std::panic::catch_unwind(|| raw::load_with(&path, max_texture, denoise, amount / 100.0))
                .unwrap_or_else(|_| Err("The decoder crashed on this file.".to_owned()))
                .map(|image| (image, path, started.elapsed().as_secs_f32()));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.error = None;
        self.loading = Some((name, rx));
    }

    /// The raw of a photo showing on its working copy: when decoded, it takes the copy's place
    /// with the edit, view and everything else as they are.
    fn poll_full(&mut self) {
        let Some(rx) = &self.full_loading else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("The loader stopped unexpectedly.".to_owned()),
        };
        self.full_loading = None;
        match result {
            Ok((image, path, seconds)) if self.stand_in && self.loaded.as_ref().is_some_and(|l| l.path == path) => self.swap_in_full(image, seconds),
            Ok(_) => {}
            Err(e) => {
                if self.stand_in {
                    self.error = Some(format!("The raw could not be read ({e}): this photo shows its working copy, so exports wait."));
                }
            }
        }
    }

    /// Put the decoded raw in place of the working copy it was opened on. Only what comes from
    /// the picture itself changes; the edit, the view and the tools stay as they are.
    fn swap_in_full(&mut self, image: DecodedImage, seconds: f32) {
        {
            let rs = &self.render_state;
            let mut renderer = rs.renderer.write();
            if let Some(res) = renderer.callback_resources.get_mut::<ImageRenderer>() {
                res.upload(&rs.device, &rs.queue, &image.mips);
            }
        }
        let shown = &image.mips[0];
        let Some(loaded) = &mut self.loaded else { return };
        // Zoom is in picture pixels. Below 100% the same view is kept on the bigger picture; at
        // 100% and above (asked for to see detail) it now shows the raw's own pixels.
        if let Some(z) = self.zoom.as_mut().filter(|z| **z < 1.0) {
            *z *= loaded.width / (shown.width as f32).max(1.0);
        }
        loaded.width = shown.width as f32;
        loaded.height = shown.height as f32;
        loaded.full_size = (image.full_width, image.full_height);
        loaded.bits = image.bits;
        loaded.seconds = seconds;
        loaded.exif = image.exif.clone();
        loaded.embedded = image.embedded.clone();
        loaded.photo = image.photo.clone();
        loaded.noise = image.noise;
        loaded.color = CameraColor::new(image.xyz_to_cam, image.as_shot_wb);
        loaded.info = loaded.info.replace("\nOpened on its working copy; the raw is being read", "");
        if self.export.artist.is_empty() {
            self.export.artist = image.photo.artist.clone().unwrap_or_default();
        }
        if self.export.copyright.is_empty() {
            self.export.copyright = image.photo.copyright.clone().unwrap_or_default();
        }
        self.remove.photo_replaced((image.xyz_to_cam, image.as_shot_wb));
        self.spot_preview = spots::Preview::from_mips(&image.mips, 2400);
        self.heal_grids.borrow_mut().clear();
        *self.mask_state.borrow_mut() = masks::Drawn::default();
        self.lens_auto = self.lens_db.auto_match(&image.exif);
        self.input_mode = image.input_mode;
        self.file_baseline = image.baseline_exposure;
        self.maker_baseline = maker_baseline(&image.exif.make, &image.exif.model) + image.exposure_compensation;
        self.can_denoise = match image.input_mode {
            0 => denoise::model_path(denoise::Model::Bayer).is_some(),
            1 => denoise::model_path(denoise::Model::Linear).is_some(),
            _ => false,
        };
        self.denoise = image.denoised;
        self.stand_in = false;
        self.render_key = None;
        timing(&format!("raw swapped in for the working copy after {seconds:.1} s"), Instant::now());
    }

    fn poll_loader(&mut self) {
        freeze::step("poll loader");
        self.poll_full();
        let Some((_, rx)) = &self.loading else { return };
        // The working copy, if it comes before the raw: shown now, the raw swapped in later.
        let quick = self.copy_loading.as_ref().and_then(|q| q.try_recv().ok());
        let (result, stand_in) = match quick {
            Some(result) => {
                let full = self.loading.take().map(|(_, rx)| rx);
                self.full_loading = full;
                (result, true)
            }
            None => match rx.try_recv() {
                Ok(result) => (result, false),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => (Err("The loader stopped unexpectedly.".to_owned()), false),
            },
        };
        self.copy_loading = None;
        self.stand_in = stand_in;
        self.loading = None;
        self.loading_path = None;

        match result {
            Ok((image, path, seconds)) => {
                {
                    let rs = &self.render_state;
                    let mut renderer = rs.renderer.write();
                    if let Some(res) = renderer.callback_resources.get_mut::<ImageRenderer>() {
                        res.upload(&rs.device, &rs.queue, &image.mips);
                    }
                }
                let color = CameraColor::new(image.xyz_to_cam, image.as_shot_wb);
                let shown = &image.mips[0];
                let reduced = if shown.width != image.full_width {
                    format!(" (shown at {} × {}: GPU texture limit)", shown.width, shown.height)
                } else {
                    String::new()
                };
                self.adjust = Adjust { kelvin: color.as_shot_kelvin, ..Adjust::default() };
                self.reset_crop();
                self.crop_drag = None;
                self.sharpen = settings::SHARPEN_DEFAULT;
                self.tint = 0.0;
                self.presence = [0.0; 3];
                self.shadow_fade = settings::SHADOW_FADE_DEFAULT;
                self.denoise_amount = settings::DENOISE_AMOUNT_DEFAULT;
                self.look = None;
                self.own_profile = profile::own(&image.camera);
                self.curve = tone::identity_curve();
                self.regions = [0.0; 4];
                self.hsl = [[0.0; 8]; 3];
                self.mono = false;
                self.mono_mix = [0.0; 8];
                self.compare = None;
                self.curve_drag = None;
                self.spots.clear();
                self.spot_selected = None;
                self.spot_drag = None;
                self.remove.clear();
                self.remove.photo_replaced((image.xyz_to_cam, image.as_shot_wb));
                self.spot_preview = spots::Preview::from_mips(&image.mips, 2400);
                self.heal_grids.borrow_mut().clear();
                self.transform = transform::DEFAULT;
                self.guides.clear();
                self.guide_drag = None;
                self.upright_note = None;
                self.masks.clear();
                self.mask_selected = None;
                self.mask_paint = None;
                self.mask_areas.reset();
                // A new photo: its masks are drawn afresh, on a new (empty) texture.
                *self.mask_state.borrow_mut() = masks::Drawn::default();
                self.lens = lens::LensSettings::default();
                self.lens_make_pick = None;
                self.lens_auto = self.lens_db.auto_match(&image.exif);
                self.input_mode = image.input_mode;
                self.file_baseline = image.baseline_exposure;
                self.maker_baseline = maker_baseline(&image.exif.make, &image.exif.model) + image.exposure_compensation;
                // Bayer raws use one RawNIND model, linear DNGs (phones) the other.
                self.can_denoise = match image.input_mode {
                    0 => denoise::model_path(denoise::Model::Bayer).is_some(),
                    1 => denoise::model_path(denoise::Model::Linear).is_some(),
                    _ => false,
                };
                if image.input_mode == 2 {
                    self.sharpen[0] = 0.0; // a finished picture has been sharpened already
                }
                // Every new photo opens with the default, whatever the photo before it used. A
                // photo's saved edit brings its own profile back further down.
                self.dcps = find_camera_profiles(&image.camera);
                self.default_profile = edit::default_profile(&path, &image.camera, self.own_profile.as_ref(), &self.dcps);
                self.profile = self.default_profile;
                self.render_key = None;
                // Optional start-up values: `app file.ARW --highlights -100 --exposure -1 ...`
                // `--profile`: -1 = Develop, 0 = Linear, 1 = Standard, 2 = first installed profile, 3 = second...
                self.zoom = None;
                self.center = egui::vec2(0.5, 0.5);
                if let Some((zoom, center)) = self.keep_view.take() {
                    self.zoom = zoom;
                    self.center = center;
                }
                for (name, value) in std::mem::take(&mut self.overrides) {
                    let a = &mut self.adjust;
                    match name.as_str() {
                        "--profile" => {
                            self.profile = match value as i32 {
                                -1 => Profile::Develop,
                                0 => Profile::Linear,
                                n if n >= 2 && ((n - 2) as usize) < self.dcps.len() => Profile::Dcp((n - 2) as usize),
                                _ => Profile::Standard,
                            }
                        }
                        "--baseline" => self.baseline_exposure = value.clamp(-3.0, 3.0),
                        // Export settings for `--export <file>` (format comes from the name).
                        "--export-dialog" => self.export_open = value > 0.5,
                        "--export-quality" => self.export.quality = value.clamp(1.0, 100.0) as u8,
                        "--export-bits" => self.export.sixteen_bit = value >= 16.0,
                        "--export-long" => {
                            self.export.resize = export::Resize::LongEdge;
                            self.export.resize_value = value;
                        }
                        "--export-percent" => {
                            self.export.resize = export::Resize::Percent;
                            self.export.resize_value = value;
                        }
                        "--export-metadata" => {
                            self.export.metadata = match value as i32 {
                                0 => export::Metadata::None,
                                1 => export::Metadata::CopyrightOnly,
                                _ => export::Metadata::All,
                            }
                        }
                        // View, for testing: zoom in screen pixels per image pixel, centre 0..1.
                        "--zoom" => self.zoom = Some(value.clamp(0.01, 16.0)),
                        "--cx" => self.center.x = value.clamp(0.0, 1.0),
                        "--cy" => self.center.y = value.clamp(0.0, 1.0),
                        "--kelvin" => a.kelvin = value.clamp(KELVIN_MIN, KELVIN_MAX),
                        "--exposure" => a.exposure = value.clamp(-5.0, 5.0),
                        "--contrast" => a.contrast = value.clamp(0.5, 2.0),
                        "--saturation" => a.saturation = value.clamp(-100.0, 100.0),
                        "--vibrance" => a.vibrance = value.clamp(-100.0, 100.0),
                        "--whites" => a.whites = value.clamp(-100.0, 100.0),
                        "--highlights" => a.highlights = value.clamp(-100.0, 100.0),
                        "--shadows" => a.shadows = value.clamp(-100.0, 100.0),
                        "--blacks" => a.blacks = value.clamp(-100.0, 100.0),
                        // Crop, for testing: straighten angle, the four sides (0..1), crop mode.
                        "--shadow-fade" => self.shadow_fade = value.clamp(0.0, 100.0),
                        "--look" => self.pending_look = Some((value as usize, self.pending_look.map_or(100.0, |(_, s)| s))),
                        "--look-strength" => self.pending_look = Some((self.pending_look.map_or(0, |(l, _)| l), value.clamp(0.0, 100.0))),
                        "--tint" => self.tint = value.clamp(-150.0, 150.0),
                        // Presence and lens correction, for testing.
                        "--texture" => self.presence[0] = value.clamp(-100.0, 100.0),
                        "--clarity" => self.presence[1] = value.clamp(-100.0, 100.0),
                        "--dehaze" => self.presence[2] = value.clamp(-100.0, 100.0),
                        // Tone curve and Color Mixer, for testing: regions, a point at the middle
                        // (`--curve-mid 0.6` puts 0.5 at 0.6), and `--hsl-s-blue -100` and so on.
                        "--curve-highlights" => self.regions[0] = value.clamp(-100.0, 100.0),
                        "--curve-lights" => self.regions[1] = value.clamp(-100.0, 100.0),
                        "--curve-darks" => self.regions[2] = value.clamp(-100.0, 100.0),
                        "--curve-shadows" => self.regions[3] = value.clamp(-100.0, 100.0),
                        "--curve-mid" => self.curve = vec![[0.0, 0.0], [0.5, value.clamp(0.0, 1.0)], [1.0, 1.0]],
                        // `--curve-x 0.25 --curve-y 0.4 ...`: a point curve point by point (0..1);
                        // the first point replaces the straight curve.
                        "--curve-x" => {
                            if self.curve == tone::identity_curve() {
                                self.curve.clear();
                            }
                            self.curve.push([value.clamp(0.0, 1.0), f32::NAN]);
                        }
                        "--curve-y" => {
                            if let Some(p) = self.curve.iter_mut().find(|p| p[1].is_nan()) {
                                p[1] = value.clamp(0.0, 1.0);
                            }
                            self.curve.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal));
                        }
                        other if other.starts_with("--hsl-") => {
                            let mut parts = other.trim_start_matches("--hsl-").splitn(2, '-');
                            let kind = match parts.next() {
                                Some("h") => 0,
                                Some("s") => 1,
                                _ => 2,
                            };
                            if let Some(i) = parts.next().and_then(|name| tone::COLOURS.iter().position(|c| c.0.eq_ignore_ascii_case(name))) {
                                self.hsl[kind][i] = value.clamp(-100.0, 100.0);
                            }
                        }
                        "--lens" => self.lens.enabled = value > 0.5,
                        "--lens-source" => self.lens.source = [lens::Source::Auto, lens::Source::Lensfun, lens::Source::Embedded][(value as usize).min(2)],
                        "--lens-distortion" => self.lens.distortion = value.clamp(-100.0, 100.0),
                        "--lens-profile-distortion" => self.lens.profile_distortion = value.clamp(0.0, 200.0),
                        "--lens-profile-vignetting" => self.lens.profile_vignetting = value.clamp(0.0, 200.0),
                        "--lens-constrain" => self.lens.constrain = value > 0.5,
                        "--lens-vignette" => self.lens.vignette = value.clamp(-100.0, 100.0),
                        "--red-cyan" => self.lens.red_cyan = value.clamp(-100.0, 100.0),
                        "--purple" => self.lens.purple_amount = value.clamp(0.0, 100.0),
                        "--sharpen" => self.sharpen[0] = value.clamp(0.0, 150.0),
                        "--sharpen-radius" => self.sharpen[1] = value.clamp(0.5, 3.0),
                        "--sharpen-detail" => self.sharpen[2] = value.clamp(0.0, 100.0),
                        "--sharpen-masking" => self.sharpen[3] = value.clamp(0.0, 100.0),
                        "--noise-luminance" => self.sharpen[4] = value.clamp(0.0, 100.0),
                        "--noise-color" => self.sharpen[5] = value.clamp(0.0, 100.0),
                        "--noise-luminance-detail" => self.sharpen[6] = value.clamp(0.0, 100.0),
                        "--noise-luminance-contrast" => self.sharpen[7] = value.clamp(0.0, 100.0),
                        "--noise-color-detail" => self.sharpen[8] = value.clamp(0.0, 100.0),
                        "--noise-color-smoothness" => self.sharpen[9] = value.clamp(0.0, 100.0),
                        "--sharpen-scale" => self.sharpen_scale = value,
                        "--angle" => self.angle = value.clamp(-45.0, 45.0),
                        // Perspective, for testing: the sliders; `--upright 1..4` (Level, Vertical,
                        // Full, Auto); a guide with `--guide-ax 0.2 --guide-ay 0.1 --guide-bx 0.25
                        // --guide-by 0.9` (the last adds it and solves); `--grid 1`, `--guide-tool 1`.
                        "--vertical" => self.transform[0] = value.clamp(-100.0, 100.0),
                        "--horizontal" => self.transform[1] = value.clamp(-100.0, 100.0),
                        "--t-aspect" => self.transform[2] = value.clamp(-100.0, 100.0),
                        "--t-scale" => self.transform[3] = value.clamp(50.0, 150.0),
                        "--t-x" => self.transform[4] = value.clamp(-100.0, 100.0),
                        "--t-y" => self.transform[5] = value.clamp(-100.0, 100.0),
                        "--grid" => self.transform_grid = value > 0.5,
                        "--guide-tool" => {
                            self.guide_tool = value > 0.5;
                            self.transform_reveal = true;
                        }
                        "--upright" => {
                            self.upright_wanted = match value as i32 {
                                1 => Some(transform::Upright::Level),
                                2 => Some(transform::Upright::Vertical),
                                3 => Some(transform::Upright::Full),
                                4 => Some(transform::Upright::Auto),
                                _ => None,
                            }
                        }
                        "--guide-ax" => self.guides.push(transform::Line { a: [value, 0.0], b: [0.0, 0.0], weight: 1.0 }),
                        "--guide-ay" => {
                            if let Some(g) = self.guides.last_mut() {
                                g.a[1] = value;
                            }
                        }
                        "--guide-bx" => {
                            if let Some(g) = self.guides.last_mut() {
                                g.b[0] = value;
                            }
                        }
                        "--guide-by" => {
                            if let Some(g) = self.guides.last_mut() {
                                g.b[1] = value;
                            }
                            self.upright_wanted = Some(transform::Upright::Guided);
                        }
                        "--crop-l" => self.crop[0] = value,
                        "--crop-t" => self.crop[1] = value,
                        "--crop-r" => self.crop[2] = value,
                        "--crop-b" => self.crop[3] = value,
                        "--crop-mode" => self.crop_mode = value > 0.5,
                        // Spots, for testing: `--spot-x 0.4 --spot-y 0.6 --spot-r 0.01` adds a
                        // healed spot there with an automatic source (`--spot-clone 1` first
                        // for clone); `--spot-px 0.5 --spot-py 0.6` before `--spot-r` makes it
                        // a stroke through more points; `--spot-tool 1` shows the tool.
                        "--spot-x" => self.spot_brush.x = value,
                        "--spot-y" => self.spot_brush.y = value,
                        "--spot-px" => self.spot_brush.path.push([value, self.spot_brush.y]),
                        "--spot-py" => {
                            if let Some(p) = self.spot_brush.path.last_mut() {
                                p[1] = value;
                            }
                        }
                        "--spot-clone" => self.spot_brush.clone = value > 0.5,
                        "--spot-feather" => self.spot_brush.feather = value.clamp(0.0, 1.0),
                        "--spot-r" => {
                            let mut spot = std::mem::take(&mut self.spot_brush.path);
                            spot.insert(0, [self.spot_brush.x, self.spot_brush.y]);
                            let radius = value.clamp(spots::MIN_RADIUS, spots::MAX_RADIUS);
                            self.sync_heal();
                            let [dx, dy] = self.spot_preview.find_offset(&spot, radius, &self.spot_preview.layers(&self.spots, &self.heal_grids.borrow()));
                            let (x, y) = (spot[0][0], spot[0][1]);
                            self.spots.push(spots::Spot { x, y, sx: x + dx, sy: y + dy, path: spot[1..].to_vec(), radius, ..self.spot_brush.clone() });
                            self.spot_selected = Some(self.spots.len() - 1);
                        }
                        "--spot-tool" => self.set_spot_tool(value > 0.5),
                        // Remove, for testing: a stroke through `--remove-px 0.4 --remove-py 0.6`
                        // (again for more points), ended by `--remove-r 0.02` (`--remove-e 0.02`
                        // erases); `--remove-go 0` or `1` fills it (the network, or pieces).
                        "--remove-px" => self.spot_brush.path.push([value, 0.5]),
                        "--remove-py" => {
                            if let Some(p) = self.spot_brush.path.last_mut() {
                                p[1] = value;
                            }
                        }
                        "--remove-r" | "--remove-e" => {
                            let points = std::mem::take(&mut self.spot_brush.path);
                            self.remove_stroke(points, value, name == "--remove-e");
                        }
                        "--remove-go" => self.remove_now(value as usize),
                        "--remove-tool" => self.set_remove_tool(value > 0.5),
                        "--wb-pick" => self.wb_pick = value > 0.5,
                        "--show-curve" => self.curve_reveal = value > 0.5,
                        // Black & white, for testing: `--mono 1 --mono-yellow 60`.
                        "--mono" => self.mono = value > 0.5,
                        // Masks, for testing: `--mask-new 1` adds a mask; `--mask-x 0.4 --mask-y
                        // 0.6` starts a stroke, `--mask-px 0.5 --mask-py 0.6` adds points, and
                        // `--mask-r 0.05` paints it onto the selected mask (a new one if none);
                        // `--mask-auto 1`, `--mask-erase 1`, `--mask-feather`, `--mask-flow`
                        // set the brush first; `--mask-exposure 1` (any slider) sets the selected
                        // mask's slider; `--mask-tool 1` shows the brush, `--mask-overlay 0`
                        // hides the overlay.
                        // `--faces 1` shows the faces found on the photo.
                        "--faces" => self.show_faces = value > 0.5,
                        "--face-naming" => self.face_naming = Some((value as u8, String::new(), true)),
                        "--mask-new" => self.new_mask(),
                        // `--mask-dodge 1`: a Dodge mask (0: Burn). `--mask-shape 1`: the points so far
                        // as a gradient, 2 a round area, 3 all but a round area, in the selected mask;
                        // `--mask-draw 1` waits for a gradient to be drawn, 2 for a round area.
                        "--mask-dodge" => self.new_dodge(value > 0.5),
                        "--mask-draw" => self.draw_area(value > 1.5),
                        "--mask-shape" => {
                            let points = std::mem::take(&mut self.mask_brush.points);
                            let aspect = self.loaded.as_ref().map_or(1.0, |l| l.width / l.height.max(1.0));
                            if let [a, .., b] = points[..] {
                                let mut shape = masks::Shape::drawn(value > 1.5, a, b, aspect, false);
                                if let masks::Shape::Round { outside, .. } = &mut shape {
                                    *outside = value > 2.5;
                                }
                                if self.mask_selected.filter(|&i| i < self.masks.len()).is_none() {
                                    self.new_mask();
                                }
                                if let Some(i) = self.mask_selected.filter(|&i| i < self.masks.len()) {
                                    self.masks[i].strokes.push(masks::Stroke::area(shape, self.mask_brush.feather, self.mask_brush.erase));
                                    self.mask_areas.selected = Some(self.masks[i].strokes.len() - 1);
                                    self.mask_areas.tool = Tool::Areas;
                                }
                            }
                        }
                        "--mask-tool" => self.set_mask_tool(value > 0.5),
                        "--mask-overlay" => *self.overlay_on() = value > 0.5,
                        "--mask-auto" => self.mask_brush.auto = value > 0.5,
                        "--mask-erase" => self.mask_brush.erase = value > 0.5,
                        "--mask-feather" => self.mask_brush.feather = value.clamp(0.0, 1.0),
                        "--mask-flow" => self.mask_brush.flow = value.clamp(0.0, 1.0),
                        "--mask-x" => self.mask_brush.points = vec![[value, 0.5]],
                        "--mask-y" | "--mask-py" => {
                            if let Some(p) = self.mask_brush.points.last_mut() {
                                p[1] = value;
                            }
                        }
                        "--mask-px" => self.mask_brush.points.push([value, 0.5]),
                        "--mask-r" => {
                            let points = std::mem::take(&mut self.mask_brush.points);
                            if !points.is_empty() {
                                if self.mask_selected.filter(|&i| i < self.masks.len()).is_none() {
                                    self.new_mask();
                                }
                                if let Some(i) = self.mask_selected.filter(|&i| i < self.masks.len()) {
                                    self.masks[i].strokes.push(masks::Stroke { points, radius: value.clamp(MASK_MIN, MASK_MAX), ..self.mask_brush.clone() });
                                }
                            }
                        }
                        other if other.starts_with("--mask-") => {
                            let name = other.trim_start_matches("--mask-");
                            if let (Some(k), Some(i)) = (masks::SLIDERS.iter().position(|s| s.0.eq_ignore_ascii_case(name)), self.mask_selected.filter(|&i| i < self.masks.len())) {
                                self.masks[i].values[k] = value.clamp(masks::SLIDERS[k].1, masks::SLIDERS[k].2);
                            }
                        }
                        other if other.starts_with("--mono-") => {
                            if let Some(i) = tone::COLOURS.iter().position(|c| c.0.eq_ignore_ascii_case(other.trim_start_matches("--mono-"))) {
                                self.mono_mix[i] = value.clamp(-100.0, 100.0);
                            }
                        }
                        "--open-sections" => self.sections_reveal = value > 0.5,
                        "--with-settings" => self.with_settings = value > 0.5,
                        // `--wb-x 0.3 --wb-y 0.6`: what a click there with the eyedropper sets
                        // (texture coordinates), for testing.
                        "--wb-x" => self.spot_brush.sx = value,
                        "--wb-y" => {
                            let sample = self.spot_preview.average(self.spot_brush.sx, value, 2);
                            if let Some((kelvin, tint)) = color.neutral_for(sample) {
                                self.adjust.kelvin = kelvin;
                                self.tint = tint;
                            }
                        }
                        // Canvas HUD toggles, for testing.
                        "--clipping" => self.clipping = value > 0.5,
                        "--export-panel" => self.export_open = value > 0.5,
                        "--export-dng" => self.export_dng = value > 0.5,
                        "--ab" => {
                            self.ab_split = value > 0.0;
                            self.ab_pos = value.clamp(0.02, 0.98);
                        }
                        _ => {}
                    }
                }
                self.quarter_turns = image.quarter_turns;
                self.camera_turns = image.quarter_turns % 4;
                self.face_key = people::key(&path);
                if self.face_naming.as_ref().is_some_and(|f| !f.2) {
                    self.face_naming = None;
                }
                settings_window::new_photo();
                self.loaded = Some(Loaded {
                    name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    info: format!(
                        "{}\n{} × {}{}\n{}loaded in {:.1} s",
                        image.camera,
                        image.full_width,
                        image.full_height,
                        reduced,
                        if color.kelvin_stated { format!("As shot: {:.0} K · ", color.as_shot_kelvin) } else { String::new() },
                        seconds
                    ),
                    camera: image.camera.clone(),
                    taken: filmstrip::taken_text(&path),
                    ext: filmstrip::extension_of(&path),
                    full_size: (image.full_width, image.full_height),
                    bits: image.bits,
                    seconds,
                    exif: image.exif.clone(),
                    embedded: image.embedded.clone(),
                    width: shown.width as f32,
                    height: shown.height as f32,
                    color,
                    path,
                    photo: image.photo.clone(),
                    noise: image.noise,
                });
                // Offer the camera's own artist / copyright text unless the user typed some.
                if self.export.artist.is_empty() {
                    self.export.artist = image.photo.artist.clone().unwrap_or_default();
                }
                if self.export.copyright.is_empty() {
                    self.export.copyright = image.photo.copyright.clone().unwrap_or_default();
                }
                self.export_status = None;
                if self.stand_in {
                    if let Some(l) = &mut self.loaded {
                        l.info.push_str("\nOpened on its working copy; the raw is being read");
                    }
                }
                // Bring back what this photo was last left at.
                self.denoise = false;
                self.defaults = Some(self.snapshot());
                // The camera's preview stands for the defaults; an edited photo's thumbnail
                // is drawn again once it is open.
                self.thumb_shows = self.defaults.clone();
                if self.remember || self.with_settings {
                    let saved = match self.remember {
                        true => self.loaded.as_ref().and_then(|l| self.store.get(&l.path)).cloned(),
                        false => self.loaded.as_ref().and_then(|l| settings::read_sidecar(&l.path)),
                    };
                    if let Some(saved) = saved {
                        self.apply_saved(&saved);
                        if saved.quarter_turns < 4 {
                            self.quarter_turns = saved.quarter_turns;
                        }
                        self.crop = saved.crop;
                        self.crop_wish = saved.crop;
                        self.angle = saved.angle;
                        self.transform = saved.transform;
                        self.render_key = None;
                        self.thumb_shows = None;
                    }
                }
                // An Auto look is still on after the photo was opened again for AI Denoise.
                if let Some((path, look, saved)) = self.look_kept.take() {
                    if self.loaded.as_ref().is_some_and(|l| l.path == path) {
                        if !self.remember {
                            self.apply_saved(&saved);
                            self.render_key = None;
                        }
                        self.look = Some(look);
                    }
                }
                self.denoise = image.denoised;
                if self.exposure_shift != 0.0 {
                    self.adjust.exposure = (self.adjust.exposure + std::mem::take(&mut self.exposure_shift)).clamp(-5.0, 5.0);
                    self.render_key = None;
                }
                if let (Some(note), Some(loaded)) = (&image.denoise_note, &mut self.loaded) {
                    loaded.info.push('\n');
                    loaded.info.push_str(note);
                }
                if image.denoised {
                    self.thumb_shows = None;
                }
            }
            Err(message) => self.error = Some(message),
        }
    }

    /// Keep the open photo's filmstrip thumbnail showing its edit: once the mouse is let go
    /// after a change, render the picture small with the current settings, show it in the
    /// strip and save it for next time. Back at the defaults, the camera's preview returns.
    /// Render a thumbnail for one of the open photo's versions that has none yet (one a
    /// frame), and save it for the filmstrip. The version's settings are put on the photo for
    /// the render and the current edit is put straight back.
    fn update_version_thumbs(&mut self, ctx: &egui::Context) {
        let Some(path) = self.loaded.as_ref().map(|l| l.path.clone()) else { return };
        if self.render.is_none() || self.loading.is_some() || self.pending_version.is_some() || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let versions = self.store.versions(&path).to_vec();
        let Some(version) = versions.iter().find(|v| {
            let key = settings::version_key(&path, v);
            !self.filmstrip.has_version_thumb(&key) && !settings::version_thumb_file(&key).is_some_and(|f| f.is_file())
        }) else {
            return;
        };
        // (Fills still coming, or the raw they may have to be made from.)
        if self.remove.busy() || (self.stand_in && !version.saved.removals.is_empty()) {
            return;
        }
        let key = settings::version_key(&path, version);
        let (current, look) = (self.snapshot(), self.look);
        self.restore_snapshot(&version.saved);
        self.sync_removals();
        if self.removals_waiting() {
            self.restore_snapshot(&current);
            self.look = look;
            self.sync_removals();
            return;
        }
        let rendered = self.loaded.as_ref().and_then(|loaded| {
            let (width, height) = self.output_size(loaded);
            let thumb_h = 200u32;
            let thumb_w = ((width as f32 * thumb_h as f32 / height.max(1) as f32).round() as u32).max(1);
            self.sync_heal();
            let uniforms = self.uniforms(loaded, [1.0, 1.0, 0.5, 0.5], true);
            let rs = &self.render_state;
            let renderer = rs.renderer.read();
            renderer
                .callback_resources
                .get::<ImageRenderer>()
                .and_then(|res| res.render_full(&rs.device, &rs.queue, &uniforms, thumb_w, thumb_h, self.crop_region()).ok())
                .map(|rgb16| (rgb16, thumb_w, thumb_h))
        });
        self.restore_snapshot(&current);
        self.look = look;
        self.sync_removals();
        let Some((rgb16, w, h)) = rendered else { return };
        let rgb8: Vec<u8> = rgb16.iter().map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8).collect();
        if let Some(file) = settings::version_thumb_file(&key) {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = image::save_buffer_with_format(&file, &rgb8, w, h, image::ColorType::Rgb8, image::ImageFormat::Jpeg);
        }
        self.filmstrip.set_version_thumb(ctx, &key, egui::ColorImage::from_rgb([w as usize, h as usize], &rgb8));
        ctx.request_repaint();
    }

    /// Take the Auto look off: the Tone sliders, Vibrance and Saturation go to zero, the others
    /// back to what they were.
    fn remove_look(&mut self) {
        let Some(active) = self.look.take() else { return };
        auto::take_off(active, self);
        self.render_key = None;
        if active.denoised && self.denoise {
            self.denoise_override = Some(false);
            self.reload = true;
        }
    }

    /// Put an Auto look on the open photo (see auto.rs for the steps).
    fn apply_look(&mut self, look: looks::Look, strength: f32) {
        if self.loading.is_some() || self.loaded.is_none() {
            return;
        }
        let was = self.look.take();
        let denoise = auto::Denoise { can: self.can_denoise, on: self.denoise };
        self.look = auto::put_on(look, strength, was, denoise, self);
        self.render_key = None;
        self.sync_profile();
        if self.look.is_some_and(|l| l.denoised) && !self.denoise {
            self.denoise_override = Some(true);
            self.reload = true;
        }
    }

    /// The Auto section: a button for each look, and how strongly the picked one is applied.
    fn auto_panel(&mut self, ui: &mut egui::Ui) {
        let ready = self.loaded.is_some() && self.loading.is_none() && self.batch.is_none() && self.export_job.is_none();
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        let targets = self.filmstrip.targets(open.as_deref());
        // Looks on several photos are kept with each photo, so edits have to be saved.
        let several = self.remember && targets.len() > 1;
        if several {
            ui.label(ui::dim(format!("For the {} selected photos", targets.len()), 11.5));
            ui.add_space(4.0);
        }
        let mut picked = None;
        ui.columns(looks::LOOKS.len(), |columns| {
            for (column, (look, name, hint)) in columns.iter_mut().zip(looks::LOOKS) {
                let on = !several && self.look.is_some_and(|l| l.look == look);
                let width = column.available_width();
                let style = if on { ui::Look::teal() } else { ui::Look::bordered() };
                if column
                    .add_enabled_ui(ready, |ui| ui::button(ui, name, egui::vec2(width, 24.0), style, theme::font(12.0), None))
                    .inner
                    .on_hover_text(format!("{hint}. Worked out for this photo: the Tone sliders, white balance, color, texture, clarity and dehaze, and AI Denoise when a raw photo is noisy. Click again to take it off. Undo goes back."))
                    .clicked()
                {
                    picked = Some((look, on));
                }
            }
        });
        match picked {
            Some((look, _)) if several => self.ask_look_batch(look, targets),
            Some((_, true)) => self.remove_look(),
            Some((look, false)) => self.apply_look(look, 100.0),
            None => {}
        }
        if let Some(mut active) = self.look {
            ui.add_space(8.0);
            let mut strength = active.strength;
            if ui::pro_slider(ui, "Strength", &mut strength, 0.0..=100.0, 100.0, "", theme::ACCENT) {
                auto::set_strength(&mut active, strength, self);
                self.render_key = None;
                self.look = Some(active);
            }
        }
    }

    /// Auto white balance for the open photo (see autowb.rs): sets temperature (and, without
    /// faces, tint); exposure is left as it is. One Undo step goes back.
    fn auto_white_balance(&mut self, skin_only: bool) -> Option<autowb::Outcome> {
        if self.loaded.is_none() || self.loading.is_some() {
            return None;
        }
        let outcome = auto::white_balance(self, skin_only);
        self.render_key = None;
        self.sync_profile();
        let temp = self.loaded.as_ref().map_or_else(|| format!("{:.0} K", outcome.kelvin), |l| temperature_text(&l.color, outcome.kelvin));
        let how = match outcome.method {
            autowb::Method::Skin if skin_only => format!("From skin: {temp}, tint {:.0}", outcome.tint),
            autowb::Method::Skin => format!("From skin: {temp}"),
            autowb::Method::Neutral => format!("From neutral areas: {temp}, tint {:.0}", outcome.tint),
            autowb::Method::Unchanged => "Nothing to measure: unchanged".to_owned(),
        };
        self.auto_wb_note = Some(match outcome.check.first() {
            Some(c) if outcome.method != autowb::Method::Unchanged => format!("{how} ({c})"),
            _ => how,
        });
        Some(outcome)
    }

    /// The photo has spots that are not shown yet: just after starting with DirectX, while the
    /// drawing code for them is still being compiled.
    fn preparing_spots(&self) -> bool {
        !self.spots.is_empty() && self.render_state.renderer.read().callback_resources.get::<ImageRenderer>().is_some_and(|r| r.preparing_spots())
    }

    fn update_thumbnail(&mut self, ctx: &egui::Context) {
        let (Some(loaded), Some(defaults)) = (&self.loaded, &self.defaults) else { return };
        if self.render.is_none() || self.loading.is_some() || self.preparing_spots() || self.removals_waiting() {
            return;
        }
        let current = self.snapshot();
        if self.thumb_shows.as_ref() == Some(&current) || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let cache = settings::thumb_file(&loaded.path);
        if current == *defaults {
            if let Some(file) = &cache {
                let _ = std::fs::remove_file(file);
            }
            self.filmstrip.reload(&loaded.path);
        } else {
            let (width, height) = self.output_size(loaded);
            let thumb_h = 200u32;
            let thumb_w = ((width as f32 * thumb_h as f32 / height.max(1) as f32).round() as u32).max(1);
            self.sync_heal();
            let uniforms = self.uniforms(loaded, [1.0, 1.0, 0.5, 0.5], true);
            let rendered = {
                let rs = &self.render_state;
                let renderer = rs.renderer.read();
                renderer
                    .callback_resources
                    .get::<ImageRenderer>()
                    .and_then(|res| res.render_full(&rs.device, &rs.queue, &uniforms, thumb_w, thumb_h, self.crop_region()).ok())
            };
            if let Some(rgb16) = rendered {
                let rgb8: Vec<u8> = rgb16.iter().map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8).collect();
                if let Some(file) = &cache {
                    if let Some(dir) = file.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = image::save_buffer_with_format(
                        file,
                        &rgb8,
                        thumb_w,
                        thumb_h,
                        image::ColorType::Rgb8,
                        image::ImageFormat::Jpeg,
                    );
                }
                let picture = egui::ColorImage::from_rgb([thumb_w as usize, thumb_h as usize], &rgb8);
                self.filmstrip.set_thumb(ctx, &loaded.path, picture);
            }
        }
        self.thumb_shows = Some(current);
    }

    fn apply_saved(&mut self, saved: &settings::Saved) {
        freeze::step("apply saved");
        let mut values = saved.values;
        if values[0] <= 0.0 {
            values[0] = self.loaded.as_ref().map_or(KELVIN_DEFAULT, |l| l.color.as_shot_kelvin);
        }
        self.adjust = Adjust::from_array(values);
        self.sharpen = saved.sharpen;
        self.presence = saved.presence;
        self.shadow_fade = saved.shadow_fade;
        self.denoise_amount = saved.denoise_amount;
        self.look = None;
        self.curve = saved.curve.clone();
        self.regions = saved.regions;
        self.hsl = saved.hsl;
        self.mono = saved.mono;
        self.mono_mix = saved.mono_mix;
        self.curve_drag = None;
        self.spots = saved.spots.clone();
        self.remove.list = saved.removals.clone();
        self.spot_selected = self.spot_selected.filter(|&i| i < self.spots.len());
        self.spot_drag = None;
        self.masks = saved.masks.clone();
        self.mask_selected = self.mask_selected.filter(|&i| i < self.masks.len());
        self.mask_paint = None;
        self.mask_areas.reset();
        self.lens = saved.lens.clone();
        self.tint = saved.tint;
        self.profile = edit::saved_profile(&saved.profile, self.default_profile, &self.dcps);
        self.render_key = None;
    }

    /// `saved` in the form it is stored and copied: white balance 0 when it is the photo's
    /// own, rotation 255 when it is the camera's, so it can be pasted onto other photos.
    fn storable(&self, mut saved: settings::Saved) -> settings::Saved {
        if let Some(defaults) = &self.defaults {
            if saved.values[0] == defaults.values[0] {
                saved.values[0] = 0.0;
            }
            if saved.quarter_turns == defaults.quarter_turns {
                saved.quarter_turns = 255;
            }
        }
        saved
    }

    /// Carry out a click or menu choice from the filmstrip or the picture's right-click menu.
    fn apply_action(&mut self, action: filmstrip::Action, ctx: &egui::Context) {
        freeze::step("apply action");
        use filmstrip::Action;
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        match action {
            // The open photo's own card while a version is edited: back to its main edit.
            Action::Open(path) if open.as_ref() == Some(&path) && self.editing_version.is_some() => self.edit_main(),
            Action::Open(path) => self.start_loading(path, ctx),
            Action::ToDng(targets, embed) => self.start_dng(targets, embed, ctx),
            Action::Export(targets) => {
                if targets.len() == 1 && open.as_ref() == Some(&targets[0]) {
                    self.export_dialog_for(targets, ctx);
                } else if !targets.is_empty() {
                    self.start_batch(targets);
                }
            }
            Action::Copy(path) => {
                self.store.read_folder_of(&path);
                self.clipboard = if open.as_ref() == Some(&path) {
                    Some(self.storable(self.snapshot()))
                } else {
                    self.store.get(&path).cloned()
                };
                // Also put a line of text on the system clipboard. On Windows, Ctrl+V only
                // reaches Develop when the clipboard holds text, so without this a paste after
                // copying a screenshot (or with an empty clipboard) did nothing.
                if self.clipboard.is_some() {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ctx.output_mut(|o| o.copied_text = format!("Develop settings copied from {name}"));
                }
            }
            Action::Paste(targets) => {
                let Some(copied) = self.clipboard.clone() else { return };
                for target in targets {
                    if open.as_ref() == Some(&target) {
                        // (What was removed belongs to each photo alone.)
                        self.apply_saved(&settings::Saved { removals: self.remove.list.clone(), ..copied.clone() });
                        if copied.denoise != self.denoise {
                            self.denoise_override = Some(copied.denoise);
                            self.reload = true;
                        }
                    } else {
                        // Not open: store the settings, keep the photo's own rotation, and
                        // drop its saved thumbnail (it shows the old edit).
                        let mut saved = copied.clone();
                        let existing = self.store.get(&target);
                        saved.quarter_turns = existing.map_or(255, |s| s.quarter_turns);
                        saved.crop = existing.map_or(crop::FULL, |s| s.crop);
                        saved.angle = existing.map_or(0.0, |s| s.angle);
                        saved.transform = existing.map_or(transform::DEFAULT, |s| s.transform);
                        saved.removals = existing.map_or_else(Vec::new, |s| s.removals.clone());
                        self.store.put(&target, saved);
                        if let Some(file) = settings::thumb_file(&target) {
                            let _ = std::fs::remove_file(file);
                        }
                        self.filmstrip.reload(&target);
                    }
                }
            }
            Action::OpenVersion(path, n) => {
                if open.as_ref() == Some(&path) {
                    self.edit_version(&path, n);
                } else {
                    self.pending_version = Some((path.clone(), n));
                    self.start_loading(path, ctx);
                }
            }
            Action::Send(targets) => {
                uploads::refresh_rules();
                self.send_ask = Some((targets, String::new()));
            }
            Action::QuickRate(targets) => {
                if self.quick.is_none() {
                    self.quick = Some(quick::Window::open(targets, ctx));
                }
            }
            Action::Delete(targets) => {
                if !targets.is_empty() {
                    self.delete_ask = Some(targets);
                }
            }
            Action::RemoveQuick(targets) => {
                for target in targets {
                    self.store.remove_quick_stars(&target);
                }
                self.quick_undo = None;
            }
            Action::DeleteVersion(path, n) => {
                let mut versions = self.store.versions(&path).to_vec();
                if n < versions.len() {
                    if let Some(file) = settings::version_thumb_file(&settings::version_key(&path, &versions[n])) {
                        let _ = std::fs::remove_file(file);
                    }
                    versions.remove(n);
                    self.store.set_versions(&path, versions);
                }
            }
            Action::Rate(targets, stars) => {
                for target in targets {
                    self.store.set_rating(&target, stars);
                }
            }
            Action::CopyVersion(path, n) => {
                self.store.read_folder_of(&path);
                let editing = self.editing_version.as_ref().is_some_and(|(p, name)| *p == path && self.store.versions(&path).get(n).is_some_and(|v| v.name == *name));
                self.clipboard = if editing { Some(self.storable(self.snapshot())) } else { self.store.versions(&path).get(n).map(|v| v.saved.clone()) };
                if let Some(v) = self.store.versions(&path).get(n) {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ctx.output_mut(|o| o.copied_text = format!("Develop settings copied from {name}, {}", v.name));
                }
            }
            Action::PasteVersion(path, n) => {
                let Some(copied) = self.clipboard.clone() else { return };
                let mut versions = self.store.versions(&path).to_vec();
                let Some(v) = versions.get_mut(n) else { return };
                // The version keeps its own rotation, crop and perspective, as a pasted photo does.
                let mut saved = copied;
                saved.quarter_turns = v.saved.quarter_turns;
                saved.crop = v.saved.crop;
                saved.angle = v.saved.angle;
                saved.transform = v.saved.transform;
                saved.removals = v.saved.removals.clone();
                if let Some(file) = settings::version_thumb_file(&settings::version_key(&path, v)) {
                    let _ = std::fs::remove_file(file);
                }
                v.saved = saved.clone();
                let name = v.name.clone();
                self.store.set_versions(&path, versions);
                if self.editing_version.as_ref().is_some_and(|(p, n)| *p == path && *n == name) {
                    self.restore_snapshot(&saved);
                }
            }
            Action::ExportVersion(path, n) => {
                // Open the photo at that version (as clicking it does), then export it.
                if open.as_ref() == Some(&path) && self.loading.is_none() {
                    self.edit_version(&path, n);
                    self.export_dialog_for(vec![path], ctx);
                } else {
                    self.pending_version = Some((path.clone(), n));
                    self.pending_version_export = true;
                    self.start_loading(path, ctx);
                }
            }
        }
    }

    /// The open photo's settings in the form they are remembered.
    fn snapshot(&self) -> settings::Saved {
        settings::Saved {
            denoise: self.denoise,
            crop: self.crop,
            angle: self.angle,
            transform: self.transform,
            sharpen: self.sharpen,
            tint: self.tint,
            presence: self.presence,
            shadow_fade: self.shadow_fade,
            denoise_amount: self.denoise_amount,
            curve: self.curve.clone(),
            regions: self.regions,
            hsl: self.hsl,
            mono: self.mono,
            mono_mix: self.mono_mix,
            lens: self.lens.clone(),
            spots: self.spots.clone(),
            removals: self.remove.list.clone(),
            masks: self.masks.clone(),
            values: self.adjust.to_array(),
            quarter_turns: self.quarter_turns % 4,
            profile: match self.profile {
                Profile::Linear => "Linear".to_owned(),
                Profile::Standard => "Standard".to_owned(),
                Profile::Develop => "Develop".to_owned(),
                Profile::Dcp(i) => self.dcps.get(i).map_or_else(|| "Standard".to_owned(), |(l, _, _)| l.clone()),
            },
        }
    }

    /// Rebuild the profile's matrices and lookup tables when the profile changes, or when the
    /// white-balance temperature moves under a profile whose tables depend on it.
    fn sync_profile(&mut self) {
        freeze::step("sync profile");
        let Some(loaded) = &self.loaded else { return };
        let kelvin = match self.profile {
            Profile::Dcp(_) | Profile::Develop => self.adjust.kelvin.round() as i32,
            _ => 0,
        };
        let fade = if self.profile == Profile::Develop { self.shadow_fade } else { 0.0 };
        let key = (self.profile, kelvin, (self.baseline_exposure + self.maker_baseline).to_bits(), fade.to_bits());
        if self.render_key == Some(key) {
            return;
        }
        // A DNG states its own baseline exposure; other raws use the constant.
        let baseline = self.file_baseline.unwrap_or(self.baseline_exposure + self.maker_baseline);
        let render = edit::profile_render(self.profile, &loaded.color, self.own_profile.as_ref(), &self.dcps, self.adjust.kelvin, self.shadow_fade, baseline, self.file_baseline, self.input_mode);
        {
            let rs = &self.render_state;
            let mut renderer = rs.renderer.write();
            if let Some(res) = renderer.callback_resources.get_mut::<ImageRenderer>() {
                res.set_profile(&rs.device, &rs.queue, &render);
            }
        }
        self.render = Some(render);
        self.render_key = Some(key);
    }

    /// Everything the shader needs for the current settings. `view` is the part of the
    /// picture to draw (size and centre in image-UV units); the viewport and export differ
    /// only in that and in who applies the sRGB encoding.
    fn uniforms(&self, loaded: &Loaded, view: [f32; 4], shader_encodes_srgb: bool) -> Uniforms {
        self.measure_scene(loaded);
        let mut u = self.uniforms_with(loaded, view, shader_encodes_srgb, &self.adjust, self.tint, self.sharpen, self.presence, &self.lens);
        // Only gains worked out for the spots as they are now: call `sync_heal` first, or a spot
        // changed since the last one is copied without being matched to its surroundings.
        let grids = self.heal_grids.borrow();
        let current: Vec<Option<&spots::HealGrid>> = (0..self.spots.len().min(spots::MAX_SPOTS))
            .map(|i| grids.get(i).and_then(|g| g.as_ref()).filter(|g| !self.spots[i].clone && g.key == spots::heal_key(&self.spots, i, &self.spot_preview)))
            .collect();
        spots::fill_uniforms(&self.spots, &current, loaded.width / loaded.height.max(1.0), &mut u);
        // Masks, once their pictures are on the GPU at the photo's size.
        if !self.masks.is_empty() && self.mask_state.borrow().gpu_size.0 > 0 {
            masks::fill_uniforms(&self.masks, self.mask_paint.as_ref().and(self.mask_selected), self.adjust.kelvin, self.tint, CONTRAST_UNITS, |k, t| loaded.color.wb_gains_tinted(k, t), &mut u);
        }
        // Tone curve and Color Mixer (the "before" view and the scene measurement leave them out).
        edit::add_colour(&mut u, &self.curve, &self.regions, &self.hsl, self.mono, &self.mono_mix);
        u
    }

    /// Measure the photo's display levels (`Uniforms::scene`) when the photo or the settings
    /// they depend on (exposure, white balance, profile, lens) have changed: a small render
    /// with the tone and presence sliders at zero, read back from the GPU.
    fn measure_scene(&self, loaded: &Loaded) {
        freeze::step("measure scene");
        let key = format!(
            "{}|{:?}|{}|{}|{}|{:?}|{:?}",
            loaded.name, loaded.full_size, self.adjust.exposure, self.adjust.kelvin, self.tint, self.lens, self.profile
        );
        if *self.scene_for.borrow() == key {
            return;
        }
        let frame = self.edit_frame(loaded);
        let (w, h) = frame.scene_size();
        let uniforms = frame.scene_uniforms(&self.adjust, self.tint, &self.lens);
        let rendered = {
            let rs = &self.render_state;
            let renderer = rs.renderer.read();
            renderer.callback_resources.get::<ImageRenderer>().and_then(|res| res.render_full(&rs.device, &rs.queue, &uniforms, w, h, [0.0, 0.0, 1.0, 1.0]).ok())
        };
        let Some(rgb) = rendered else { return };
        let (scene, scene2) = edit::scene_levels(&rgb);
        if let Some(scene2) = scene2 {
            self.scene2.set(scene2);
        }
        let Some(scene) = scene else { return };
        self.scene.set(scene);
        *self.scene_for.borrow_mut() = key;
    }

    /// The same picture with the photo's default sliders: the "before" of the A/B split.
    /// Profile, crop, rotation and denoise stay as they are.
    fn uniforms_before(&self, loaded: &Loaded, view: [f32; 4], shader_encodes_srgb: bool) -> Uniforms {
        // A version picked for comparison is the "before", with its colour treatment.
        if let Some(v) = &self.compare {
            let mut u = self.uniforms_with(loaded, view, shader_encodes_srgb, &Adjust::from_array(v.values), v.tint, v.sharpen, v.presence, &v.lens);
            edit::add_colour(&mut u, &v.curve, &v.regions, &v.hsl, v.mono, &v.mono_mix);
            // Only the open edit's masks are drawn, so a version shows its masks when they are
            // the same ones (its sliders may differ).
            if !v.masks.is_empty() && self.mask_state.borrow().gpu_size.0 > 0 && v.masks.iter().map(|m| &m.strokes).eq(self.masks.iter().map(|m| &m.strokes)) {
                masks::fill_uniforms(&v.masks, None, Adjust::from_array(v.values).kelvin, v.tint, CONTRAST_UNITS, |k, t| loaded.color.wb_gains_tinted(k, t), &mut u);
            }
            return u;
        }
        match &self.defaults {
            Some(d) => self.uniforms_with(loaded, view, shader_encodes_srgb, &Adjust::from_array(d.values), d.tint, d.sharpen, d.presence, &d.lens),
            None => self.uniforms(loaded, view, shader_encodes_srgb),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn uniforms_with(&self, loaded: &Loaded, view: [f32; 4], shader_encodes_srgb: bool, a: &Adjust, tint: f32, sharpen: [f32; 10], presence: [f32; 3], lens_settings: &lens::LensSettings) -> Uniforms {
        self.edit_frame(loaded).uniforms(view, shader_encodes_srgb, a, tint, sharpen, presence, lens_settings)
    }

    /// The open photo as the engine sees it (see edit::Frame).
    fn edit_frame<'a>(&'a self, loaded: &'a Loaded) -> edit::Frame<'a> {
        edit::Frame {
            color: &loaded.color,
            exif: &loaded.exif,
            embedded: loaded.embedded.as_ref(),
            width: loaded.width,
            height: loaded.height,
            input_mode: self.input_mode,
            lens_db: &self.lens_db,
            lens_auto: self.lens_auto,
            render: self.render.as_ref(),
            quarter_turns: self.quarter_turns,
            angle: self.angle,
            crop: self.crop,
            transform: self.transform,
            sharpen_scale: self.sharpen_scale,
            scene: self.scene.get(),
            scene2: self.scene2.get(),
            noise: loaded.noise,
            shrunk: edit::shrunk(loaded.width.max(loaded.height) as u32, loaded.full_size.0.max(loaded.full_size.1)),
        }
    }

    /// The crop rectangle as it lies on the displayed (quarter-turned) picture.
    fn crop_display(&self) -> crop::Rect {
        crop::to_display(self.quarter_turns, self.crop)
    }

    fn set_crop_display(&mut self, rect: crop::Rect) {
        self.crop = crop::to_stored(self.quarter_turns, rect);
    }

    /// Size in pixels of what is shown and exported: the displayed picture after cropping.
    fn output_size(&self, loaded: &Loaded) -> (u32, u32) {
        self.edit_frame(loaded).output_size()
    }

    /// The crop as `render_full` wants it: x, y, width, height.
    fn crop_region(&self) -> [f32; 4] {
        let c = self.crop_display();
        [c[0], c[1], c[2] - c[0], c[3] - c[1]]
    }

    fn geometry(&self) -> Option<crop::Geometry> {
        Some(self.edit_frame(self.loaded.as_ref()?).geometry())
    }

    /// The lens's focal length in heights of the displayed picture (for the perspective
    /// correction).
    fn focal_heights(&self, loaded: &Loaded) -> f32 {
        self.edit_frame(loaded).focal_heights()
    }

    /// The perspective correction (picture -> shown), when the sliders change anything.
    fn persp_forward(&self, loaded: &Loaded) -> Option<transform::M3> {
        self.edit_frame(loaded).persp_forward()
    }

    /// Upright: find the photo's straight lines (or take the drawn guides) and set Vertical,
    /// Horizontal and the angle so they stand straight. The crop is fitted inside again.
    fn upright(&mut self, mode: transform::Upright) {
        let Some(loaded) = &self.loaded else { return };
        let (w, h) = self.display_size(loaded);
        let aspect = w as f32 / h.max(1) as f32;
        let focal = self.focal_heights(loaded);
        let lines: Vec<transform::Line> = if mode == transform::Upright::Guided {
            self.guides.clone()
        } else {
            transform::photo_lines(&self.spot_preview, &self.edit_frame(loaded), &self.adjust, &self.lens)
        };
        if lines.is_empty() {
            self.upright_note = Some(match mode {
                transform::Upright::Guided => "Draw a line along something that should be straight.".to_owned(),
                _ => "No straight lines found to set it by.".to_owned(),
            });
            return;
        }
        let (v, hz, angle) = transform::solve(&lines, aspect, focal, mode);
        if std::env::var_os("DEVELOP_DEBUG_UPRIGHT").is_some() {
            eprintln!("upright {mode:?}: {} lines, focal {focal:.2} heights -> vertical {v:.1}, horizontal {hz:.1}, angle {angle:.2}", lines.len());
        }
        self.transform[0] = (v * 10.0).round() / 10.0;
        self.transform[1] = (hz * 10.0).round() / 10.0;
        self.angle = (angle * 100.0).round() / 100.0;
        self.refit_crop();
        self.upright_note = Some(match mode {
            transform::Upright::Guided => format!("Set from {} guide{}.", lines.len(), if lines.len() == 1 { "" } else { "s" }),
            _ => format!("Set from {} straight lines.", lines.len()),
        });
    }

    /// The "Transform" section: Upright, the guides, and the sliders.
    fn transform_panel(&mut self, ui: &mut egui::Ui) {
        let amber = theme::ACCENT;
        let has = self.loaded.is_some();
        ui.add_enabled_ui(has, |ui| {
            ui.label(egui::RichText::new("Upright").font(theme::font(12.0)).color(theme::TEXT_HEADER));
            let mut run = None;
            ui.columns(4, |cols| {
                let modes = [
                    ("Auto", transform::Upright::Auto, "A balanced correction: the angle, and the tilt where the photo's lines call for it, held back where it would be strong"),
                    ("Level", transform::Upright::Level, "Only the angle, so the horizon and level lines lie level"),
                    ("Vertical", transform::Upright::Vertical, "The angle and Vertical: upright lines (buildings, poles) stand straight"),
                    ("Full", transform::Upright::Full, "The angle, Vertical and Horizontal: upright and level lines both straight"),
                ];
                for (col, (label, mode, hint)) in cols.iter_mut().zip(modes) {
                    let width = col.available_width();
                    if ui::button(col, label, egui::vec2(width, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(hint).clicked() {
                        run = Some(mode);
                    }
                }
            });
            ui.add_space(4.0);
            ui.columns(2, |cols| {
                let width = cols[0].available_width();
                let look = if self.guide_tool { ui::Look::teal() } else { ui::Look::bordered() };
                let text = if self.guide_tool { "Done" } else { "Guided" };
                if ui::button(&mut cols[0], text, egui::vec2(width, 24.0), look, theme::font(12.0), None)
                    .on_hover_text("Draw two to four lines on the photo along things that should be upright or level; the photo is turned to match")
                    .clicked()
                {
                    self.guide_tool = !self.guide_tool;
                    self.guide_drag = None;
                    if self.guide_tool {
                        self.spot_tool = false;
                        self.mask_tool = false;
                        self.crop_mode = false;
                        self.wb_pick = false;
                    }
                }
                let width = cols[1].available_width();
                if cols[1]
                    .add_enabled_ui(!self.guides.is_empty(), |ui| ui::button(ui, "Clear Guides", egui::vec2(width, 24.0), ui::Look::secondary(), theme::font(12.0), None))
                    .inner
                    .clicked()
                {
                    self.guides.clear();
                }
            });
            if let Some(mode) = run {
                self.upright(mode);
            }
            if let Some(note) = &self.upright_note {
                ui.label(ui::dim(note.as_str(), 11.0));
            }
            ui.add_space(6.0);
            let before = (self.transform, self.angle);
            for i in 0..6 {
                let (name, lo, hi, default, unit, hint) = transform::SLIDERS[i];
                if i == 2 {
                    // The angle is the Crop section's, shown here too.
                    ui::pro_slider_with(ui, "Rotate", &mut self.angle, -45.0..=45.0, 0.0, "°", amber, 2, 0.01, false);
                }
                let decimals = if i < 2 { 1 } else { 0 };
                ui::pro_slider_with(ui, name, &mut self.transform[i], lo..=hi, default, unit, amber, decimals, if i < 2 { 0.1 } else { 1.0 }, false);
                let _ = hint;
            }
            if (self.transform, self.angle) != before {
                self.refit_crop();
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui::toggle(ui, &mut self.transform_grid, "Grid").on_hover_text("Lines over the photo, to judge what is straight");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::button(ui, "Reset", egui::vec2(58.0, 22.0), ui::Look::secondary(), theme::font(12.0), None).on_hover_text("Set every Transform slider back (the angle too)").clicked() {
                        self.transform = transform::DEFAULT;
                        self.angle = 0.0;
                        self.upright_note = None;
                        self.refit_crop();
                    }
                });
            });
        });
    }

    /// Guided Upright on the photo: drag to draw a line along something that should be upright
    /// or level; each line drawn sets the photo again. Right-click a line to remove it.
    fn guide_input(guides: &mut Vec<transform::Line>, guide_drag: &mut Option<[f32; 2]>, wanted: &mut Option<transform::Upright>, ui: &egui::Ui, response: &egui::Response, map: &spots::ScreenMap, pan: bool) {
        let inside = |t: [f32; 2]| (0.0..=1.0).contains(&t[0]) && (0.0..=1.0).contains(&t[1]);
        if response.drag_started_by(egui::PointerButton::Primary) && !pan {
            if let Some(t) = ui.input(|i| i.pointer.press_origin()).map(|o| map.to_picture(o)).filter(|&t| inside(t)) {
                *guide_drag = Some(t);
            }
        }
        if guide_drag.is_some() && !ui.input(|i| i.pointer.primary_down()) {
            let start = guide_drag.take();
            if let (Some(a), Some(p)) = (start, response.interact_pointer_pos().or(ui.input(|i| i.pointer.latest_pos()))) {
                let b = map.to_picture(p);
                let (sa, sb) = (map.picture_to_screen(a), map.picture_to_screen(b));
                if inside(b) && (sa - sb).length() > 20.0 {
                    if guides.len() >= 4 {
                        guides.remove(0);
                    }
                    guides.push(transform::Line { a, b, weight: 1.0 });
                    *wanted = Some(transform::Upright::Guided);
                }
            }
        }
        if response.secondary_clicked() {
            if let Some(p) = response.interact_pointer_pos() {
                let near = guides.iter().position(|g| {
                    let (a, b) = (map.picture_to_screen(g.a), map.picture_to_screen(g.b));
                    let ab = b - a;
                    let t = ((p - a).dot(ab) / ab.length_sq().max(1.0)).clamp(0.0, 1.0);
                    (a + ab * t - p).length() < 8.0
                });
                if let Some(i) = near {
                    guides.remove(i);
                    if !guides.is_empty() {
                        *wanted = Some(transform::Upright::Guided);
                    }
                }
            }
        }
    }

    /// The guides and the line being drawn, and a hint, over the photo.
    fn guide_overlay(&self, ui: &egui::Ui, response: &egui::Response, map: &spots::ScreenMap, rect: egui::Rect) {
        let painter = ui.painter().with_clip_rect(rect);
        let shadow = egui::Stroke::new(3.5_f32, egui::Color32::from_black_alpha(130));
        let line = egui::Stroke::new(1.75_f32, theme::ACCENT);
        let draw = |a: egui::Pos2, b: egui::Pos2| {
            painter.line_segment([a, b], shadow);
            painter.line_segment([a, b], line);
            for p in [a, b] {
                painter.circle(p, 4.0, theme::ACCENT, egui::Stroke::new(1.0_f32, egui::Color32::BLACK));
            }
        };
        for g in &self.guides {
            draw(map.picture_to_screen(g.a), map.picture_to_screen(g.b));
        }
        if let (Some(a), Some(p)) = (self.guide_drag, response.interact_pointer_pos().or(response.hover_pos())) {
            draw(map.picture_to_screen(a), p);
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let hint = format!("Guided  ·  Drag along something that should be upright or level ({} of 4 drawn)  ·  Right-click a line to remove it  ·  Esc done", self.guides.len());
        let galley = painter.layout_no_wrap(hint, theme::font(11.5), theme::TEXT);
        let back = egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 10.0 + galley.size().y * 0.5 + 4.0), galley.size() + egui::vec2(16.0, 8.0));
        painter.rect_filled(back, 5.0, egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xD8));
        painter.galley(back.min + egui::vec2(8.0, 4.0), galley, theme::TEXT);
    }

    /// Even lines over the shown photo, to judge what is straight.
    fn grid_overlay(&self, ui: &egui::Ui, rect: egui::Rect, photo: egui::Rect) {
        let painter = ui.painter().with_clip_rect(rect.intersect(photo));
        let thin = egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(70));
        let step = (photo.width().min(photo.height()) / 8.0).max(24.0);
        let mut x = photo.left() + step;
        while x < photo.right() {
            painter.line_segment([egui::pos2(x, photo.top()), egui::pos2(x, photo.bottom())], thin);
            x += step;
        }
        let mut y = photo.top() + step;
        while y < photo.bottom() {
            painter.line_segment([egui::pos2(photo.left(), y), egui::pos2(photo.right(), y)], thin);
            y += step;
        }
    }

    /// After the straighten angle changed: fit the wanted crop inside the turned picture.
    fn refit_crop(&mut self) {
        if let Some(geometry) = self.geometry() {
            let fitted = geometry.constrain(crop::to_display(self.quarter_turns, self.crop_wish));
            self.set_crop_display(fitted);
        }
    }

    fn reset_crop(&mut self) {
        self.crop = crop::FULL;
        self.crop_wish = crop::FULL;
        self.angle = 0.0;
    }

    /// Lock the crop to `ratio` (width, height), turned to match the crop's current
    /// orientation, and shrink the crop to that shape. `None` frees it.
    fn set_crop_ratio(&mut self, label: String, ratio: Option<(f32, f32)>) {
        self.crop_ratio_label = label;
        self.crop_ratio = ratio;
        let (Some((w, h)), Some(geometry)) = (ratio, self.geometry()) else { return };
        let c = self.crop_display();
        let portrait = (c[2] - c[0]) * geometry.aspect < (c[3] - c[1]);
        let (w, h) = if portrait == (w > h) { (h, w) } else { (w, h) };
        self.crop_ratio = Some((w, h));
        self.set_crop_display(crop::with_ratio(c, w / h / geometry.aspect));
        self.crop_wish = self.crop;
        self.crop_mode = true;
        self.zoom = None;
    }

    /// The "Crop" section of the inspector.
    fn crop_panel(&mut self, ui: &mut egui::Ui) {
        const STANDARD: [(&str, f32, f32); 8] = [
            ("1 : 1", 1.0, 1.0),
            ("5 : 4", 5.0, 4.0),
            ("4 : 3", 4.0, 3.0),
            ("3 : 2", 3.0, 2.0),
            ("7 : 5", 7.0, 5.0),
            ("16 : 10", 16.0, 10.0),
            ("16 : 9", 16.0, 9.0),
            ("2 : 1", 2.0, 1.0),
        ];
        let has = self.loaded.is_some();
        ui.add_enabled_ui(has, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let reset_width = 58.0;
                let (text, look) = if self.crop_mode { ("Done Cropping", ui::Look::teal()) } else { ("Crop & Straighten", ui::Look::raised()) };
                let width = ui.available_width() - reset_width - 6.0;
                let hint = "R. Drag the frame or its edges to crop; drag outside the frame to rotate. Enter or double-click to finish.";
                if ui::button(ui, text, egui::vec2(width, 28.0), look, theme::font(12.5), Some(ui::Icon::Crop)).on_hover_text(hint).clicked() {
                    self.crop_mode = !self.crop_mode;
                    self.crop_wish = self.crop;
                    self.zoom = None;
                }
                if ui::button(ui, "Reset", egui::vec2(reset_width, 28.0), ui::Look::secondary(), theme::font(12.0), None).on_hover_text("Clear the crop and the angle").clicked() {
                    self.reset_crop();
                }
            });
        });
        ui.add_space(6.0);

        let mut pick: Option<(String, Option<(f32, f32)>)> = None;
        let mut swap = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Ratio").color(theme::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().interact_size.y = 24.0;
                if ui
                    .add_enabled_ui(has && self.crop_ratio.is_some(), |ui| ui::button(ui, "Swap", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None))
                    .inner
                    .on_hover_text("Landscape / portrait")
                    .clicked()
                {
                    swap = true;
                }
                egui::ComboBox::from_id_source("crop_ratio").selected_text(self.crop_ratio_label.clone()).width(130.0).show_ui(ui, |ui| {
                    if ui.selectable_label(self.crop_ratio.is_none(), "Free").clicked() {
                        pick = Some(("Free".to_owned(), None));
                    }
                    if let Some(loaded) = &self.loaded {
                        let (w, h) = self.display_size(loaded);
                        if ui.selectable_label(self.crop_ratio_label == "Original", "Original").clicked() {
                            pick = Some(("Original".to_owned(), Some((w as f32, h as f32))));
                        }
                    }
                    for (label, w, h) in STANDARD {
                        if ui.selectable_label(self.crop_ratio_label == label, label).clicked() {
                            pick = Some((label.to_owned(), Some((w, h))));
                        }
                    }
                    if !self.crop_presets.list.is_empty() {
                        ui.separator();
                    }
                    for (name, w, h) in &self.crop_presets.list {
                        if ui.selectable_label(self.crop_ratio_label == *name, format!("{name}  ({w} : {h})")).clicked() {
                            pick = Some((name.clone(), Some((*w, *h))));
                        }
                    }
                });
            });
        });
        if has {
            if let Some((label, ratio)) = pick {
                self.set_crop_ratio(label, ratio);
            }
            if swap {
                if let (Some((w, h)), Some(geometry)) = (self.crop_ratio, self.geometry()) {
                    self.crop_ratio = Some((h, w));
                    let c = self.crop_display();
                    // Same centre, the other orientation, as large as fits where it was.
                    let (cx, cy) = ((c[0] + c[2]) * 0.5, (c[1] + c[3]) * 0.5);
                    let side = (c[2] - c[0]).max((c[3] - c[1]) / geometry.aspect);
                    let around = [cx - side * 0.5, cy - side * geometry.aspect * 0.5, cx + side * 0.5, cy + side * geometry.aspect * 0.5];
                    let wanted = crop::with_ratio(around, h / w / geometry.aspect);
                    self.set_crop_display(geometry.constrain(wanted));
                    self.crop_wish = self.crop;
                }
            }
        }
        ui.add_space(6.0);

        let mut angle = self.angle;
        ui::pro_slider(ui, "Angle", &mut angle, -45.0..=45.0, 0.0, "°", theme::ACCENT);
        if has && angle != self.angle {
            self.angle = angle;
            self.refit_crop();
        }

        // Save a ratio of your own.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(egui::RichText::new("New ratio").color(theme::TEXT));
            ui.add(egui::DragValue::new(&mut self.new_ratio.0).speed(0.1).clamp_range(0.1..=1000.0));
            ui.label(egui::RichText::new(":").color(theme::FADED));
            ui.add(egui::DragValue::new(&mut self.new_ratio.1).speed(0.1).clamp_range(0.1..=1000.0));
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add(egui::TextEdit::singleline(&mut self.new_ratio_name).desired_width(ui.available_width() - 116.0).hint_text("name (optional)"));
            if ui::button(ui, "Save", egui::vec2(50.0, 22.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Keep this ratio in the Ratio list").clicked() {
                let (w, h) = self.new_ratio;
                let typed = self.new_ratio_name.trim().to_owned();
                let name = if typed.is_empty() { format!("{w} : {h}") } else { typed };
                self.crop_presets.add(&name, w, h);
                if has {
                    self.set_crop_ratio(name, Some((w, h)));
                }
            }
            let selected = self.crop_ratio_label.clone();
            let is_preset = self.crop_presets.list.iter().any(|(n, _, _)| *n == selected);
            if ui
                .add_enabled_ui(is_preset, |ui| ui::button(ui, "Delete", egui::vec2(54.0, 22.0), ui::Look::secondary(), theme::font(12.0), None))
                .inner
                .on_hover_text("Remove the selected saved ratio")
                .clicked()
            {
                self.crop_presets.remove(&selected);
                self.crop_ratio = None;
                self.crop_ratio_label = "Free".to_owned();
            }
        });
    }

    /// The picture area while cropping: the whole (straightened) picture with the crop
    /// frame over it. Drag the frame to move it, its edges or corners to resize, and
    /// anywhere outside it to rotate.
    fn crop_viewport(&mut self, ui: &mut egui::Ui, rect: egui::Rect, response: &egui::Response) {
        let Some(full) = self.loaded.as_ref().map(|l| self.display_size(l)).map(|(w, h)| egui::vec2(w as f32, h as f32)) else { return };
        let ppp = ui.ctx().pixels_per_point();
        let view_px = rect.size() * ppp;
        // How many frame units the viewport spans, for a given angle.
        let persp = self.loaded.as_ref().and_then(|l| self.persp_forward(l));
        let span_for = |angle: f32| {
            let (bw, bh) = crop::Geometry::new(full.x, full.y, angle).with_perspective(persp).bounds();
            let dims = egui::vec2(full.x * bw, full.y * bh);
            let fit = (view_px.x / dims.x).min(view_px.y / dims.y) * 0.9;
            view_px / (dims * fit) * egui::vec2(bw, bh)
        };
        let half = egui::vec2(0.5, 0.5);
        let frame_rect = |c: crop::Rect, span: egui::Vec2| {
            let at = |x: f32, y: f32| rect.min + rect.size() * (half + egui::vec2(x - 0.5, y - 0.5) / span);
            egui::Rect::from_min_max(at(c[0], c[1]), at(c[2], c[3]))
        };

        let span = span_for(self.angle);
        let shown = self.crop_display();
        let on_screen = frame_rect(shown, span);
        let tolerance = 14.0;
        let handle_at = |p: egui::Pos2| -> Option<crop::Handle> {
            if !on_screen.expand(tolerance).contains(p) {
                return None; // outside the frame: rotate
            }
            let left = (p.x - on_screen.left()).abs() < tolerance;
            let top = (p.y - on_screen.top()).abs() < tolerance;
            Some(crop::Handle {
                left,
                right: !left && (p.x - on_screen.right()).abs() < tolerance,
                top,
                bottom: !top && (p.y - on_screen.bottom()).abs() < tolerance,
            })
        };

        if let Some(p) = response.hover_pos() {
            let icon = match handle_at(p) {
                None => egui::CursorIcon::Grab,
                Some(h) if h.is_move() => egui::CursorIcon::Move,
                Some(h) if (h.left && h.top) || (h.right && h.bottom) => egui::CursorIcon::ResizeNwSe,
                Some(h) if (h.right && h.top) || (h.left && h.bottom) => egui::CursorIcon::ResizeNeSw,
                Some(h) if h.left || h.right => egui::CursorIcon::ResizeHorizontal,
                Some(_) => egui::CursorIcon::ResizeVertical,
            };
            ui.ctx().set_cursor_icon(icon);
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(origin) = response.interact_pointer_pos() {
                self.crop_drag = Some(CropDrag { handle: handle_at(origin), start: shown, origin, angle: self.angle });
            }
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let (Some(drag), Some(p)) = (self.crop_drag, response.interact_pointer_pos()) {
                let geometry = crop::Geometry::new(full.x, full.y, self.angle).with_perspective(persp);
                match drag.handle {
                    Some(handle) => {
                        let delta = (p - drag.origin) / rect.size() * span;
                        let ratio = self.crop_ratio.map(|(w, h)| w / h / geometry.aspect);
                        let wanted = crop::dragged(drag.start, handle, (delta.x, delta.y), ratio);
                        self.set_crop_display(geometry.toward(shown, wanted));
                        self.crop_wish = self.crop;
                    }
                    None => {
                        // Turn the picture with the pointer, about the middle of the frame.
                        let centre = on_screen.center();
                        let mut turn = ((p - centre).angle() - (drag.origin - centre).angle()).to_degrees();
                        if turn > 180.0 {
                            turn -= 360.0;
                        } else if turn < -180.0 {
                            turn += 360.0;
                        }
                        self.angle = (drag.angle - turn).clamp(-45.0, 45.0);
                        self.refit_crop();
                    }
                }
            }
        }
        let rotating = self.crop_drag.is_some_and(|d| d.handle.is_none());
        if response.drag_stopped() {
            self.crop_drag = None;
        }
        let finish = response.double_clicked() || (!ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Enter)));

        // Draw the whole straightened picture, then the frame over it.
        if self.preparing_spots() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
        let span = span_for(self.angle);
        self.sync_heal();
        if let Some(loaded) = &self.loaded {
            let renderer = self.render_state.renderer.read();
            if let Some(res) = renderer.callback_resources.get::<ImageRenderer>() {
                let mut uniforms = self.uniforms(loaded, [span.x, span.y, 0.5, 0.5], res.shader_encodes_srgb);
                uniforms.crop = [-9.0, -9.0, 9.0, 9.0];
                res.write_uniforms(&self.render_state.queue, &uniforms);
            }
        }
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, ImageCallback { before: false, draft: None }));

        let frame = frame_rect(self.crop_display(), span);
        // Whole pixels, so the four shaded panels meet without a visible seam.
        let frame = egui::Rect::from_min_max(frame.min.round(), frame.max.round());
        let painter = ui.painter().with_clip_rect(rect);
        let shade = egui::Color32::from_black_alpha(150);
        painter.rect_filled(egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), frame.top())), 0.0, shade);
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(rect.left(), frame.bottom()), rect.max), 0.0, shade);
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(rect.left(), frame.top()), frame.left_bottom()), 0.0, shade);
        painter.rect_filled(egui::Rect::from_min_max(frame.right_top(), egui::pos2(rect.right(), frame.bottom())), 0.0, shade);
        let lines = if rotating { 8 } else { 3 };
        let thin = egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(if rotating { 70 } else { 110 }));
        for i in 1..lines {
            let t = i as f32 / lines as f32;
            let x = frame.left() + frame.width() * t;
            let y = frame.top() + frame.height() * t;
            painter.line_segment([egui::pos2(x, frame.top()), egui::pos2(x, frame.bottom())], thin);
            painter.line_segment([egui::pos2(frame.left(), y), egui::pos2(frame.right(), y)], thin);
        }
        painter.rect_stroke(frame, 0.0, egui::Stroke::new(1.5_f32, egui::Color32::WHITE));
        for corner in [frame.left_top(), frame.right_top(), frame.left_bottom(), frame.right_bottom()] {
            painter.rect_filled(egui::Rect::from_center_size(corner, egui::vec2(9.0, 9.0)), 1.0, egui::Color32::WHITE);
        }
        let label = match &self.loaded {
            Some(loaded) => {
                let (w, h) = self.output_size(loaded);
                format!("{w} × {h} px   {:.1}°", self.angle)
            }
            None => String::new(),
        };
        let pos = rect.left_bottom() + egui::vec2(10.0, -8.0);
        let font = egui::FontId::proportional(13.0);
        painter.text(pos + egui::vec2(1.0, 1.0), egui::Align2::LEFT_BOTTOM, &label, font.clone(), egui::Color32::BLACK);
        painter.text(pos, egui::Align2::LEFT_BOTTOM, &label, font, egui::Color32::from_gray(220));

        if finish {
            self.crop_mode = false;
            self.crop_drag = None;
        }
    }

    /// Size of the picture as displayed (after rotation), in pixels.
    fn display_size(&self, loaded: &Loaded) -> (u32, u32) {
        self.edit_frame(loaded).display_size()
    }

    /// Render the picture at full size on the GPU, then resize, encode and write it on a
    /// background thread. The GPU part takes a moment and runs here; the slow part (resize
    /// and compression) does not block the window.
    fn start_export(&mut self, path: PathBuf, ctx: &egui::Context) {
        freeze::step("start export");
        // Exports are made from the raw: one asked for while the photo shows its working copy
        // starts once the raw is in.
        if self.stand_in {
            self.export_after_full = Some(path);
            self.export_status = Some(Ok("Exporting once the full picture is read…".to_owned()));
            return;
        }
        self.sync_removals();
        if self.removals_waiting() {
            self.export_after_full = Some(path);
            self.export_status = Some(Ok("Exporting once what was removed is filled in…".to_owned()));
            return;
        }
        if let Some(e) = self.removal_failed() {
            self.export_status = Some(Err(format!("Not exported: something you removed would show. {e}")));
            return;
        }
        self.fit_crop_to_geometry();
        self.sync_heal();
        self.sync_masks();
        let Some(loaded) = &self.loaded else { return };
        if self.export_job.is_some() {
            return;
        }
        let (width, height) = self.output_size(loaded);
        let region = self.crop_region();
        let uniforms = self.uniforms(loaded, [1.0, 1.0, 0.5, 0.5], true);
        let rendered = {
            let rs = &self.render_state;
            let renderer = rs.renderer.read();
            match renderer.callback_resources.get::<ImageRenderer>() {
                Some(res) => res.render_full(&rs.device, &rs.queue, &uniforms, width, height, region),
                None => Err("The renderer is not ready.".to_owned()),
            }
        };
        let rgb = match rendered {
            Ok(rgb) => rgb,
            Err(message) => {
                self.export_status = Some(Err(message));
                return;
            }
        };

        let settings = self.export.clone();
        let meta = loaded.photo.clone();
        let path_for_reveal = path.clone();
        let focus_out = self.focus_out.take();
        if let Some(info_path) = self.info_out.take() {
            let info = serde_json::json!({
                "as_shot_temperature": loaded.color.as_shot_kelvin.round(),
                "temperature": self.adjust.kelvin.round(),
                "temperature_stated": loaded.color.kelvin_stated,
            });
            let _ = std::fs::write(info_path, info.to_string());
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            if let Some(focus_path) = focus_out {
                if let Err(e) = focus::write(&focus_path, &rgb, width, height) {
                    eprintln!("Focus measurement failed: {e}");
                }
            }
            let result = export::save(&path, rgb, width, height, &settings, &meta).map(|saved| {
                format!(
                    "Saved {} × {} px, {:.1} MB in {:.1} s\n{}",
                    saved.width,
                    saved.height,
                    saved.bytes as f64 / 1.0e6,
                    started.elapsed().as_secs_f32(),
                    path.display()
                )
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.export_status = None;
        self.export_job = Some(rx);
        if self.batch.is_none() {
            self.export_last = Some(path_for_reveal);
        }
    }

    fn poll_export(&mut self, ctx: &egui::Context) {
        freeze::step("poll export");
        let Some(rx) = &self.export_job else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("The export stopped unexpectedly.".to_owned()),
        };
        self.export_job = None;
        self.export_status = Some(result);
        if self.batch.is_none() && !self.quit_after_export {
            self.export_popup = true;
        }
        if self.quit_after_export {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// The photos Export applies to: those picked on a person's page while it is open, else the
    /// filmstrip selection, or else the open photo.
    fn export_targets(&self) -> Vec<PathBuf> {
        // (While "Find more" shows its finds, the page's own picks are out of sight.)
        if self.person_view.is_some() && self.person_find.is_none() && !self.person_selected.is_empty() {
            return self.person_selected.iter().cloned().collect();
        }
        match &self.loaded {
            Some(loaded) => self.filmstrip.targets(Some(&loaded.path)),
            None => Vec::new(),
        }
    }

    /// Ask for a folder, then export every one of `targets` into it.
    fn start_batch(&mut self, targets: Vec<PathBuf>) {
        let mut dialog = rfd::FileDialog::new().set_title(if targets.len() == 1 { "Export 1 photo to folder".to_owned() } else { format!("Export {} photos to folder", targets.len()) });
        let start = self.presets.last_dir.clone().or_else(|| self.loaded.as_ref().and_then(|l| l.path.parent().map(PathBuf::from)));
        if let Some(dir) = start {
            dialog = dialog.set_directory(dir);
        }
        if let Some(dir) = dialog.pick_folder() {
            self.presets.last_dir = Some(dir.clone());
            self.export_status = None;
            self.batch = Some(Batch {
                total: targets.len(),
                queue: targets.into(),
                dir,
                done: 0,
                failed: Vec::new(),
                current: None,
                exporting: false,
                return_to: self.loaded.as_ref().map(|l| l.path.clone()),
                quit: false,
                look: None,
                stale: None,
            });
        }
    }

    /// Put an Auto look on several photos, asking first what to do with those already edited.
    fn ask_look_batch(&mut self, look: looks::Look, photos: Vec<PathBuf>) {
        // (Settings back at the photo's own are not kept, so what is kept is an edit.)
        let edited: std::collections::HashSet<_> = photos
            .iter()
            .filter(|p| {
                self.store.read_folder_of(p);
                self.store.contains(p) || !self.store.versions(p).is_empty()
            })
            .cloned()
            .collect();
        if edited.is_empty() {
            self.start_look_batch(look, photos);
        } else {
            self.look_ask = Some(LookAsk { look, photos, edited, replace: false });
        }
    }

    fn look_ask_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = &mut self.look_ask else { return };
        let words = develop_engine::look_run::already_edited(ask.edited.len() as u32, ask.photos.len() as u32);
        let (Some(words), Some((_, name, _))) = (words, looks::LOOKS.iter().find(|l| l.0 == ask.look)) else { return };
        let left = ask.photos.len() - if ask.replace { 0 } else { ask.edited.len() };
        let (mut go, mut cancel) = (false, false);
        egui::Window::new(format!("Auto: {name}")).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(words.question);
            ui.add_space(6.0);
            ui.radio_value(&mut ask.replace, false, words.skip);
            ui.radio_value(&mut ask.replace, true, words.replace);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let what = if left == 1 { "Put it on 1 photo".to_owned() } else { format!("Put it on {left} photos") };
                go = ui.add_enabled_ui(left > 0, |ui| ui::button(ui, &what, egui::vec2(0.0, 28.0), ui::Look::primary(), theme::font(12.5), None)).inner.clicked();
                cancel = ui::button(ui, "Cancel", egui::vec2(90.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked();
            });
            cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if go || cancel {
            let Some(ask) = self.look_ask.take().filter(|_| go) else { return };
            self.start_look_batch(ask.look, ask.photos.into_iter().filter(|p| ask.replace || !ask.edited.contains(p)).collect());
        }
    }

    /// Put an Auto look on several photos: each is opened in turn, worked out and saved, and the
    /// photo that was open comes back at the end.
    fn start_look_batch(&mut self, look: looks::Look, targets: Vec<PathBuf>) {
        if self.batch.is_some() || self.export_job.is_some() {
            return;
        }
        self.export_status = None;
        self.batch = Some(Batch {
            total: targets.len(),
            queue: targets.into(),
            dir: PathBuf::new(),
            done: 0,
            failed: Vec::new(),
            current: None,
            exporting: false,
            return_to: self.loaded.as_ref().map(|l| l.path.clone()),
            quit: false,
            look: Some(look),
            stale: None,
        });
    }

    /// One step of a batch export; called every frame while one is running.
    fn advance_batch(&mut self, ctx: &egui::Context) {
        freeze::step("advance batch");
        if self.loading.is_some() || self.export_job.is_some() {
            return;
        }
        let Some(mut batch) = self.batch.take() else { return };
        ctx.request_repaint();
        let name_of = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let open = self.loaded.as_ref().map(|l| l.path.clone());

        match batch.current.clone() {
            // Pick the next photo and open it (unless it is the one already open).
            None => match batch.queue.pop_front() {
                Some(next) => {
                    if open.as_ref() != Some(&next) {
                        self.load_photo(next.clone(), ctx);
                    }
                    batch.current = Some(next);
                    batch.exporting = false;
                }
                None if batch.look.is_some() => {
                    if !batch.failed.is_empty() {
                        self.error = Some(format!("Auto could not open: {}", batch.failed.join(", ")));
                    }
                    if batch.quit {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else if let Some(back) = batch.return_to.filter(|p| open.as_ref() != Some(p)) {
                        self.load_photo(back, ctx);
                    } else if open.is_some() && batch.stale == open {
                        self.denoise_override = Some(true);
                        self.reload = true;
                    }
                    return;
                }
                None => {
                    let mut message = format!("Exported {} of {} photos to\n{}", batch.done, batch.total, batch.dir.display());
                    if !batch.failed.is_empty() {
                        message.push_str(&format!("\nFailed: {}", batch.failed.join(", ")));
                    }
                    self.export_status = Some(if batch.failed.is_empty() { Ok(message) } else { Err(message) });
                    if !batch.quit {
                        self.export_last = Some(batch.dir.clone());
                        self.export_popup = true;
                    }
                    if batch.quit {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else if let Some(back) = batch.return_to.filter(|p| open.as_ref() != Some(p)) {
                        self.load_photo(back, ctx);
                    }
                    return; // the batch is finished and stays removed
                }
            },
            // The photo has finished opening: export it.
            Some(photo) if !batch.exporting => {
                if open.as_ref() != Some(&photo) {
                    batch.failed.push(name_of(&photo)); // it could not be opened
                    batch.current = None;
                } else if self.removals_waiting() {
                    // What was removed is being filled in: in a moment.
                } else if let (Some(look), true) = (batch.look, self.render_key.is_some()) {
                    self.apply_look(look, 100.0);
                    // A noisy raw: save the AI Denoise switch with the photo; it is cleaned when it
                    // is opened next, not now.
                    if std::mem::take(&mut self.reload) {
                        self.denoise_override = None;
                        self.denoise = true;
                        batch.stale = Some(photo);
                    }
                    batch.done += 1;
                    batch.current = None;
                } else if batch.look.is_none() && self.render_key.is_some() {
                    let stem = photo.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "export".to_owned());
                    let _ = std::fs::create_dir_all(&batch.dir);
                    let target = free_name(&batch.dir, &stem, self.export.format.extension());
                    self.start_export(target, ctx);
                    if self.export_job.is_some() {
                        batch.exporting = true;
                    } else {
                        batch.failed.push(name_of(&photo));
                        batch.current = None;
                    }
                }
            }
            // Its export has finished.
            Some(photo) => {
                match &self.export_status {
                    Some(Ok(_)) => batch.done += 1,
                    _ => batch.failed.push(name_of(&photo)),
                }
                batch.current = None;
            }
        }
        self.batch = Some(batch);
    }

    /// Ask where to save, then export with the current settings.
    fn export_dialog(&mut self, ctx: &egui::Context) {
        let targets = self.export_targets();
        self.export_dialog_for(targets, ctx);
    }

    /// Whether `targets` is just the open photo.
    fn only_open(&self, targets: &[PathBuf]) -> bool {
        matches!((targets, &self.loaded), ([one], Some(loaded)) if *one == loaded.path)
    }

    /// Export `targets`: the open photo through a save dialog, others into a folder.
    fn export_dialog_for(&mut self, targets: Vec<PathBuf>, ctx: &egui::Context) {
        if !targets.is_empty() && !self.only_open(&targets) {
            self.start_batch(targets);
            return;
        }
        let Some(loaded) = &self.loaded else { return };
        let format = self.export.format;
        let mut stem = loaded.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "export".to_owned());
        // A version's export is named after it too ("DSC01234 Warm look").
        if let Some((_, name)) = self.editing_version.as_ref().filter(|(p, _)| *p == loaded.path) {
            let name: String = name.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).collect();
            if !name.trim().is_empty() {
                stem = format!("{stem} {}", name.trim());
            }
        }
        let mut dialog = rfd::FileDialog::new()
            .set_title("Export")
            .set_file_name(format!("{stem}.{}", format.extension()))
            .add_filter(format.label(), &[format.extension()]);
        if let Some(dir) = self.presets.last_dir.as_deref().or(loaded.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(mut path) = dialog.save_file() {
            self.presets.last_dir = path.parent().map(PathBuf::from);
            // Make sure the name carries the right extension for the chosen format.
            let ok = path.extension().and_then(|e| e.to_str()).and_then(export::Format::from_extension) == Some(format);
            if !ok {
                let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
                name.push(format!(".{}", format.extension()));
                path.set_file_name(name);
            }
            if path == loaded.path {
                self.export_status = Some(Err("Refusing to overwrite the raw file.".to_owned()));
                return;
            }
            self.start_export(path, ctx);
        }
    }

    fn export_window(&mut self, ctx: &egui::Context) {
        if !self.export_open {
            return;
        }
        let Some(loaded) = &self.loaded else {
            self.export_open = false;
            return;
        };
        let (width, height) = self.output_size(loaded);
        let has_location = loaded.photo.gps.is_some();
        let busy = self.export_job.is_some() || self.batch.is_some() || self.dng_job.is_some();
        let count = self.export_targets().len();
        let progress = self.batch.as_ref().map(|b| ((b.done + b.failed.len() + 1).min(b.total), b.total));
        let mut cancel = false;
        let mut open = true;
        let mut export_now = false;
        egui::Window::new("Export").open(&mut open).collapsible(false).resizable(false).default_width(340.0).show(ctx, |ui| {
            // Presets: pick one to load it; type a name and Save to keep the current settings.
            ui.horizontal(|ui| {
                ui.label("Preset");
                let current = self.presets.list.iter().find(|(_, p)| *p == self.export).map(|(n, _)| n.clone());
                egui::ComboBox::from_id_source("export_preset")
                    .selected_text(current.clone().unwrap_or_else(|| "Custom".to_owned()))
                    .width(190.0)
                    .show_ui(ui, |ui| {
                        if self.presets.list.is_empty() {
                            ui.weak("No presets saved yet");
                        }
                        for (name, preset) in &self.presets.list {
                            if ui.selectable_label(current.as_deref() == Some(name.as_str()), name).clicked() {
                                self.export = preset.clone();
                                self.preset_name = name.clone();
                            }
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label("Save as");
                ui.add(egui::TextEdit::singleline(&mut self.preset_name).desired_width(130.0).hint_text("preset name"));
                let name = self.preset_name.trim().to_owned();
                if ui.add_enabled(!name.is_empty(), egui::Button::new("Save")).on_hover_text("Keep the settings below under this name").clicked() {
                    self.presets.add(&name, &self.export);
                }
                let exists = self.presets.list.iter().any(|(n, _)| *n == name);
                if ui.add_enabled(exists, egui::Button::new("Delete")).clicked() {
                    self.presets.remove(&name);
                }
            });
            ui.separator();
            let s = &mut self.export;
            egui::Grid::new("export_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Format");
                let dng = &mut self.export_dng;
                let shown = if *dng { "DNG (original raw)".to_owned() } else { s.format.label().to_owned() };
                egui::ComboBox::from_id_source("export_format").selected_text(shown).show_ui(ui, |ui| {
                    for f in export::Format::ALL {
                        if ui.selectable_label(!*dng && s.format == f, f.label()).clicked() {
                            s.format = f;
                            *dng = false;
                        }
                    }
                    if ui
                        .selectable_label(*dng, "DNG (original raw)")
                        .on_hover_text("The original raw data in the open DNG format, losslessly compressed, for editing elsewhere")
                        .clicked()
                    {
                        *dng = true;
                    }
                });
                ui.end_row();

                if *dng {
                    ui.label("Contents");
                    ui.label("Original raw data, lossless.\nDevelop's edits are saved beside it (.dvlp);\nother apps open it unedited.");
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.export_dng_embed, "Embed the original raw file")
                        .on_hover_text("Stores the original raw file inside the DNG so it can be extracted again (about twice the size)");
                    ui.end_row();
                    ui.label("Artist");
                    ui.add(egui::TextEdit::singleline(&mut s.artist).desired_width(200.0));
                    ui.end_row();
                    return;
                }

                if s.format == export::Format::Jpeg {
                    ui.label("Quality");
                    ui.scope(|ui| {
                        theme::amber_slider(ui);
                        ui.add(egui::Slider::new(&mut s.quality, 1..=100));
                    });
                    ui.end_row();
                } else {
                    ui.label("Bit depth");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut s.sixteen_bit, false, "8-bit");
                        ui.radio_value(&mut s.sixteen_bit, true, "16-bit");
                    });
                    ui.end_row();
                }

                ui.label("Color space");
                ui.label("sRGB");
                ui.end_row();

                ui.label("Size");
                ui.horizontal(|ui| {
                    let before = s.resize;
                    egui::ComboBox::from_id_source("export_resize").selected_text(s.resize.label()).show_ui(ui, |ui| {
                        for r in export::Resize::ALL {
                            ui.selectable_value(&mut s.resize, r, r.label());
                        }
                    });
                    if s.resize != before {
                        s.resize_value = s.resize.default_value();
                    }
                    match s.resize {
                        export::Resize::Original => {}
                        export::Resize::Megapixels => {
                            ui.add(egui::DragValue::new(&mut s.resize_value).speed(0.1).clamp_range(0.1..=400.0).suffix(s.resize.unit()));
                        }
                        export::Resize::Percent => {
                            ui.add(egui::DragValue::new(&mut s.resize_value).speed(0.5).clamp_range(1.0..=400.0).suffix(s.resize.unit()));
                        }
                        _ => {
                            ui.add(egui::DragValue::new(&mut s.resize_value).speed(4.0).clamp_range(16.0..=30000.0).fixed_decimals(0).suffix(s.resize.unit()));
                        }
                    }
                });
                ui.end_row();

                ui.label("");
                ui.add_enabled(s.resize != export::Resize::Original, egui::Checkbox::new(&mut s.no_enlarge, "Don't enlarge"));
                ui.end_row();

                let (tw, th) = export::target_size(s, width, height);
                ui.label("Output");
                ui.label(format!("{tw} × {th} px  ({:.1} MP)", tw as f64 * th as f64 / 1.0e6));
                ui.end_row();

                ui.label("Resolution");
                ui.add(egui::DragValue::new(&mut s.ppi).clamp_range(1..=2400).suffix(" ppi"))
                    .on_hover_text("Print size hint written to the file. It does not change the pixels.");
                ui.end_row();

                ui.label("Metadata");
                egui::ComboBox::from_id_source("export_metadata").selected_text(s.metadata.label()).show_ui(ui, |ui| {
                    for m in export::Metadata::ALL {
                        let hover = match m {
                            export::Metadata::All => "Camera, lens, exposure, capture date, artist and copyright",
                            export::Metadata::CopyrightOnly => "Artist and copyright only",
                            export::Metadata::None => "No metadata at all",
                        };
                        ui.selectable_value(&mut s.metadata, m, m.label()).on_hover_text(hover);
                    }
                });
                ui.end_row();
                if s.format == export::Format::Tiff && s.metadata == export::Metadata::All {
                    ui.label("");
                    ui.weak("TIFF: camera, date, artist and copyright only");
                    ui.end_row();
                }

                let is_tiff = s.format == export::Format::Tiff;
                let writes_metadata = s.metadata != export::Metadata::None;
                ui.label("");
                ui.add_enabled(
                    writes_metadata && !is_tiff && s.metadata == export::Metadata::All && has_location,
                    egui::Checkbox::new(&mut s.remove_location, "Remove location"),
                )
                .on_disabled_hover_text(if has_location { "Location is only written with \"All\"" } else { "This file has no location data" });
                ui.end_row();

                ui.label("Artist");
                ui.add_enabled(writes_metadata, egui::TextEdit::singleline(&mut s.artist).desired_width(200.0));
                ui.end_row();

                ui.label("Copyright");
                ui.add_enabled(writes_metadata, egui::TextEdit::singleline(&mut s.copyright).desired_width(200.0));
                ui.end_row();
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = if count > 1 { format!("Export {count} photos…") } else { "Export…".to_owned() };
                let hint = if count > 1 { "Each selected photo is exported with its own settings, into a folder you choose" } else { "Choose where to save" };
                // The dialog's main action, so it looks like the Export button in the side pane.
                let clicked = ui
                    .add_enabled_ui(!busy, |ui| ui::button(ui, &label, egui::vec2(150.0, 32.0), ui::Look::primary(), theme::bold(13.5), None))
                    .inner
                    .on_hover_text(hint)
                    .clicked();
                if clicked {
                    export_now = true;
                }
                if busy {
                    ui.spinner();
                    match progress {
                        Some((at, total)) => {
                            ui.label(format!("Exporting {at} of {total}…"));
                            if ui.button("Cancel").clicked() {
                                cancel = true;
                            }
                        }
                        None => {
                            ui.label("Exporting…");
                        }
                    }
                }
            });
            match &self.export_status {
                Some(Ok(message)) => {
                    ui.add_space(4.0);
                    ui.label(message);
                }
                Some(Err(message)) => {
                    ui.add_space(4.0);
                    ui.colored_label(ui.visuals().error_fg_color, message);
                }
                None => {}
            }
        });
        if !open {
            self.export_open = false;
        }
        if cancel {
            if let Some(batch) = &mut self.batch {
                batch.total -= batch.queue.len();
                batch.queue.clear();
            }
        }
        if export_now {
            if self.export_dng {
                let targets = self.export_targets();
                if !targets.is_empty() && !self.only_open(&targets) {
                    self.start_dng(targets, self.export_dng_embed, ctx);
                } else {
                    self.export_dng_file(ctx);
                }
            } else {
                self.export_dialog(ctx);
            }
        }
    }

    /// The open photo's settings as the edit history records them (the AI denoise switch is
    /// left out: changing it reopens the photo).
    fn history_snapshot(&self) -> settings::Saved {
        settings::Saved { denoise: false, ..self.snapshot() }
    }

    /// Record a change in the open photo's history once it is finished: not while a slider
    /// is being dragged or a number typed, so one drag is one undo step.
    fn track_history(&mut self, ctx: &egui::Context) {
        freeze::step("track history");
        if self.loading.is_some() {
            return;
        }
        let Some(path) = self.loaded.as_ref().map(|l| l.path.clone()) else { return };
        let now = self.history_snapshot();
        let busy = ctx.input(|i| i.pointer.any_down()) || ctx.wants_keyboard_input();
        let history = self.history.entry(path).or_default();
        match &history.committed {
            None => history.committed = Some(now),
            Some(before) if *before != now && !busy => {
                history.undo.push(before.clone());
                if history.undo.len() > HISTORY_STEPS {
                    history.undo.remove(0);
                }
                history.redo.clear();
                history.committed = Some(now);
            }
            _ => {}
        }
    }

    /// Take in edits, ratings and versions that another program saved for photos of the
    /// folder (an AI assistant through the MCP server, another copy of Develop): the newer
    /// change wins. The open photo shows them at once, and Undo brings back what it had.
    fn take_outside_changes(&mut self, ctx: &egui::Context) {
        freeze::step("take outside changes");
        let Some(watch) = &mut self.folder_watch else { return };
        let settled = watch.settled(ctx);
        let dir = watch.dir().to_path_buf();
        self.outside.extend(settled.photos);
        if settled.everything {
            self.outside.extend(self.store.photos_in(&dir));
        }
        // Photos added or removed outside Develop: the filmstrip lists the folder again.
        if settled.files || settled.everything {
            self.filmstrip.refresh();
        }
        // Not while a photo is opening: its settings are put on it when it is ready.
        if self.outside.is_empty() || self.loading.is_some() {
            return;
        }
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        let busy = ctx.input(|i| i.pointer.any_down()) || ctx.wants_keyboard_input();
        for photo in std::mem::take(&mut self.outside) {
            if busy && open.as_ref() == Some(&photo) {
                self.outside.insert(photo);
                continue;
            }
            if !self.store.reload_sidecar(&photo) {
                continue;
            }
            ctx.request_repaint();
            if open.as_ref() != Some(&photo) {
                // Its saved thumbnail shows the old edit.
                if let Some(file) = settings::thumb_file(&photo) {
                    let _ = std::fs::remove_file(file);
                }
                self.filmstrip.reload(&photo);
                continue;
            }
            // A version is being edited: the main edit's change shows when it is gone back to.
            if self.editing_version.as_ref().is_some_and(|(p, _)| *p == photo) {
                continue;
            }
            let Some(defaults) = self.defaults.clone() else { continue };
            let theirs = self.store.get(&photo).cloned().unwrap_or_else(|| self.storable(defaults));
            if theirs == self.storable(self.snapshot()) {
                continue; // only the rating or versions changed
            }
            if theirs.denoise != self.denoise {
                // AI denoise is part of opening the photo: open it again with the new switch.
                self.denoise = theirs.denoise;
                self.denoise_override = Some(theirs.denoise);
                self.reload = true;
            }
            self.restore_snapshot(&theirs);
            self.outside_note = Some((photo, Instant::now()));
            ctx.request_repaint_after(OUTSIDE_NOTE_TIME);
        }
    }

    /// Put a recorded state back on the open photo.
    fn restore_snapshot(&mut self, saved: &settings::Saved) {
        self.apply_saved(saved);
        // 255 (settings saved in their stored form, as by the MCP server) means the camera's
        // own orientation.
        self.quarter_turns = match saved.quarter_turns {
            q if q < 4 => q,
            _ => self.defaults.as_ref().map_or(self.quarter_turns, |d| d.quarter_turns % 4),
        };
        self.crop = saved.crop;
        self.crop_wish = saved.crop;
        self.angle = saved.angle;
        self.transform = saved.transform;
        self.render_key = None;
    }

    fn can_undo(&self) -> bool {
        self.loaded.as_ref().and_then(|l| self.history.get(&l.path)).is_some_and(|h| !h.undo.is_empty())
    }

    fn can_redo(&self) -> bool {
        self.loaded.as_ref().and_then(|l| self.history.get(&l.path)).is_some_and(|h| !h.redo.is_empty())
    }

    /// Step the open photo back (`back`) or forward through its history.
    fn step_history(&mut self, back: bool) {
        let Some(path) = self.loaded.as_ref().map(|l| l.path.clone()) else { return };
        let current = self.history_snapshot();
        let Some(history) = self.history.get_mut(&path) else { return };
        let target = if back { history.undo.pop() } else { history.redo.pop() };
        let Some(target) = target else { return };
        let here = history.committed.clone().unwrap_or(current);
        if back {
            history.redo.push(here);
        } else {
            history.undo.push(here);
        }
        history.committed = Some(target.clone());
        let auto_denoised = back && self.denoise && self.look.is_some_and(|l| l.denoised);
        self.restore_snapshot(&target);
        // Back to before an Auto look: the AI Denoise it switched on goes as well.
        if auto_denoised && auto::sliders(self)[..looks::REPLACED].iter().all(|v| v.abs() < 1e-3) {
            self.denoise_override = Some(false);
            self.reload = true;
        }
    }

    /// Convert the open photo to a DNG file chosen with a save dialog, in the background.
    fn export_dng_file(&mut self, ctx: &egui::Context) {
        let Some(photo) = self.loaded.as_ref().map(|l| l.path.clone()) else { return };
        if self.dng_job.is_some() {
            return;
        }
        let stem = photo.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "photo".to_owned());
        let mut dialog = rfd::FileDialog::new().set_title("Export as DNG").set_file_name(format!("{stem}.dng")).add_filter("DNG", &["dng"]);
        if let Some(dir) = self.presets.last_dir.as_deref().or(photo.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(mut target) = dialog.save_file() else { return };
        if target.extension().map_or(true, |e| !e.eq_ignore_ascii_case("dng")) {
            target.set_extension("dng");
        }
        self.presets.last_dir = target.parent().map(PathBuf::from);
        self.store.flush(true);
        let (embed, artist) = (self.export_dng_embed, Some(self.export.artist.clone()).filter(|a| !a.is_empty()));
        let (tx, rx) = mpsc::channel();
        let (job_target, repaint, name) = (target.clone(), ctx.clone(), photo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        std::thread::spawn(move || {
            let _ = tx.send(todng::Event::Progress { done: 0, total: 1, name });
            let started = Instant::now();
            let result = todng::convert_to(&photo, &job_target, embed, artist).map(|out| {
                let size = std::fs::metadata(&out).map_or(0, |m| m.len());
                format!("Saved DNG, {:.1} MB in {:.1} s\n{}", size as f64 / 1.0e6, started.elapsed().as_secs_f32(), out.display())
            });
            let _ = tx.send(todng::Event::Finished(result));
            repaint.request_repaint();
        });
        self.dng_progress = (0, 1, String::new());
        self.dng_cancel = None;
        self.dng_job = Some(rx);
        self.export_last = Some(target);
    }

    /// Ask for a folder, then convert `targets` to DNG there in the background.
    fn start_dng(&mut self, targets: Vec<PathBuf>, embed: bool, ctx: &egui::Context) {
        if self.dng_job.is_some() || targets.is_empty() {
            return;
        }
        let title = if targets.len() > 1 { format!("Convert {} photos to DNG in folder", targets.len()) } else { "Convert to DNG in folder".to_owned() };
        let mut dialog = rfd::FileDialog::new().set_title(title);
        if let Some(dir) = targets[0].parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(dir) = dialog.pick_folder() else { return };
        // The edits on show must be in their sidecars before those are copied.
        self.store.flush(true);
        let artist = Some(self.export.artist.clone()).filter(|a| !a.is_empty());
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (stop, repaint, folder) = (cancel.clone(), ctx.clone(), dir.clone());
        std::thread::spawn(move || {
            todng::convert_all(targets, folder, embed, artist, tx, stop);
            repaint.request_repaint();
        });
        self.dng_progress = (0, 0, String::new());
        self.dng_cancel = Some(cancel);
        self.dng_job = Some(rx);
        self.export_last = Some(dir);
    }

    /// Export progress (a bar with the percentage done) while exporting, then a window saying
    /// it is complete, with the way to the exported files.
    fn export_windows(&mut self, ctx: &egui::Context) {
        freeze::step("export windows");
        // Convert to DNG: take in its progress; when it is done, the completion window below
        // shows the result.
        if let Some(rx) = &self.dng_job {
            let mut finished = None;
            while let Ok(event) = rx.try_recv() {
                match event {
                    todng::Event::Progress { done, total, name } => self.dng_progress = (done, total, name),
                    todng::Event::Finished(result) => finished = Some(result),
                }
            }
            if let Some(result) = finished {
                self.dng_job = None;
                self.dng_cancel = None;
                self.export_status = Some(result);
                self.export_popup = true;
            }
        }
        if self.dng_job.is_some() {
            let (done, total, name) = self.dng_progress.clone();
            let mut cancel = false;
            egui::Window::new("Converting to DNG").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.label(egui::RichText::new(format!("Converting photo {} of {}", (done + 1).min(total.max(1)), total.max(1))).font(theme::bold(14.0)).color(theme::TEXT));
                ui.label(egui::RichText::new(name).font(theme::font(12.0)).color(theme::FADED));
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).show_percentage().desired_width(360.0));
                ui.add_space(6.0);
                if ui::button(ui, "Cancel", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.5), None).on_hover_text("Stop after the photo being converted").clicked() {
                    cancel = true;
                }
            });
            if cancel {
                if let Some(flag) = &self.dng_cancel {
                    flag.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        let window = |title: &str| egui::Window::new(title.to_owned()).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).default_width(380.0);
        let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some(batch) = self.batch.as_ref().filter(|b| !b.quit) {
            let finished = batch.done + batch.failed.len();
            let fraction = finished as f32 / batch.total.max(1) as f32;
            let current = batch.current.as_deref().map(name_of).unwrap_or_default();
            let mut cancel = false;
            let auto = batch.look.is_some();
            let doing = if auto { "Auto" } else { "Exporting" };
            window(doing).show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.label(egui::RichText::new(format!("{doing}{} {} of {}", if auto { ": photo" } else { " photo" }, (finished + 1).min(batch.total), batch.total)).font(theme::bold(14.0)).color(theme::TEXT));
                ui.label(egui::RichText::new(current).font(theme::font(12.0)).color(theme::FADED));
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(fraction).show_percentage().desired_width(360.0));
                ui.add_space(6.0);
                if !auto {
                    ui.label(egui::RichText::new(format!("To {}", batch.dir.display())).font(theme::font(11.5)).color(theme::FADED));
                }
                ui.add_space(4.0);
                let hint = if auto { "Stop after this photo. Photos already done keep their look" } else { "Stop after the photo being exported" };
                if ui::button(ui, "Cancel", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.5), None).on_hover_text(hint).clicked() {
                    cancel = true;
                }
            });
            if cancel {
                if let Some(batch) = &mut self.batch {
                    batch.queue.clear();
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        if self.export_job.is_some() && !self.quit_after_export {
            let file = self.export_last.as_deref().map(name_of).unwrap_or_default();
            window("Exporting").show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.label(egui::RichText::new("Exporting").font(theme::bold(14.0)).color(theme::TEXT));
                ui.label(egui::RichText::new(file).font(theme::font(12.0)).color(theme::FADED));
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(0.0).animate(true).desired_width(360.0).text("Saving…"));
            });
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        if !self.export_popup {
            return;
        }
        let Some(status) = self.export_status.clone() else {
            self.export_popup = false;
            return;
        };
        let (title, message, ok) = match status {
            Ok(message) => ("Export complete", message, true),
            Err(message) => ("Export finished with problems", message, false),
        };
        let mut close = false;
        window(title).show(ctx, |ui| {
            ui.set_min_width(360.0);
            ui.horizontal(|ui| {
                let (mark, color) = if ok { ("✔", theme::TEAL) } else { ("⚠", ui.visuals().error_fg_color) };
                ui.label(egui::RichText::new(mark).font(theme::bold(18.0)).color(color));
                ui.label(egui::RichText::new(title).font(theme::bold(14.0)).color(theme::TEXT));
            });
            ui.add_space(4.0);
            ui.label(egui::RichText::new(message).font(theme::font(12.0)).color(theme::TEXT));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui::button(ui, "OK", egui::vec2(72.0, 28.0), ui::Look::primary(), theme::bold(13.0), None).clicked() {
                    close = true;
                }
                if let Some(target) = self.export_last.clone() {
                    if ui::button(ui, "Show in folder", egui::vec2(0.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked() {
                        reveal_in_folder(&target);
                        close = true;
                    }
                }
            });
        });
        if close {
            self.export_popup = false;
        }
    }

    /// Work out the healing gains of Heal spots that are new or have changed (reusing any
    /// already worked out for the same spot, if it only moved in the list) and upload them
    /// to the spot's atlas slot. Called before anything is drawn, while nothing holds the
    /// renderer; it costs nothing when no spot has changed.
    fn sync_heal(&self) {
        freeze::step("sync heal");
        if self.loaded.is_none() || self.spot_preview.width == 0 {
            return;
        }
        let n = self.spots.len().min(spots::MAX_SPOTS);
        let mut grids = self.heal_grids.borrow_mut();
        let mut changed = Vec::new();
        let mut fresh: Vec<Option<spots::HealGrid>> = Vec::with_capacity(n);
        for i in 0..n {
            if self.spots[i].clone {
                fresh.push(None);
                continue;
            }
            let key = spots::heal_key(&self.spots, i, &self.spot_preview);
            if grids.get(i).and_then(|g| g.as_ref()).is_some_and(|g| g.key == key) {
                fresh.push(grids[i].clone());
                continue;
            }
            let started = std::time::Instant::now();
            let grid = grids.iter().flatten().find(|g| g.key == key).cloned().unwrap_or_else(|| self.spot_preview.heal_grid(&self.spots, i, &fresh));
            if std::env::var_os("DEVELOP_DEBUG_HEAL").is_some() {
                eprintln!("heal grid {i}: {} x {} in {:.1} ms", grid.nx, grid.ny, started.elapsed().as_secs_f64() * 1000.0);
            }
            changed.push(i);
            fresh.push(Some(grid));
        }
        *grids = fresh;
        if changed.is_empty() {
            return;
        }
        let rs = &self.render_state;
        let renderer = rs.renderer.read();
        if let Some(res) = renderer.callback_resources.get::<ImageRenderer>() {
            for i in changed {
                if let Some(grid) = &grids[i] {
                    res.write_heal_grid(&rs.queue, i, grid);
                }
            }
        }
    }

    /// Draw the masks' pictures that are new or have changed, paint the newest part of the
    /// stroke being painted, and send what changed to the GPU. Called once a frame, before
    /// anything holds the renderer.
    fn fit_crop_to_geometry(&mut self) {
        let Some(path) = self.loaded.as_ref().map(|l| l.path.clone()) else { return };
        let now = (path, self.transform.map(f32::to_bits), self.angle.to_bits());
        if self.fitted_for.as_ref() != Some(&now) {
            if self.fitted_for.as_ref().is_some_and(|f| f.0 == now.0) || !transform::is_identity(&self.transform) || self.angle != 0.0 {
                self.refit_crop();
            }
            self.fitted_for = Some(now);
        }
    }

    fn sync_masks(&self) {
        freeze::step("sync masks");
        if self.loaded.is_none() || self.spot_preview.width == 0 {
            return;
        }
        let painting = self.mask_paint.as_ref().and_then(|s| self.mask_selected.filter(|&i| i < self.masks.len()).map(|i| (i, s)));
        let mut state = self.mask_state.borrow_mut();
        // Nothing to draw (a photo without masks gets no texture at all).
        if self.masks.is_empty() && state.layers.iter().all(|l| l.key == 0) {
            return;
        }
        let started = std::time::Instant::now();
        state.sync(&self.masks, painting, self.mask_areas.changing(), &self.spot_preview);
        if std::env::var_os("DEVELOP_DEBUG_MASKS").is_some() && !state.pending.is_empty() {
            eprintln!("masks: {} uploads after {:.1} ms", state.pending.len(), started.elapsed().as_secs_f64() * 1000.0);
        }
        let (w, h) = state.size;
        if state.pending.is_empty() && state.gpu_size == (w, h) {
            return;
        }
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let Some(res) = renderer.callback_resources.get_mut::<ImageRenderer>() else { return };
        if state.gpu_size != (w, h) {
            res.set_mask_size(&rs.device, w as u32, h as u32);
            state.gpu_size = (w, h);
            let all: Vec<(usize, usize, usize)> = (0..state.layers.len()).filter(|&i| !state.layers[i].data.is_empty()).map(|i| (i, 0, h)).collect();
            state.pending = all;
        }
        let pending = std::mem::take(&mut state.pending);
        // DEVELOP_MASK_DUMP=<folder>: write each mask as it is sent, as a picture (for testing).
        if let Some(dir) = std::env::var_os("DEVELOP_MASK_DUMP") {
            for &(i, _, _) in &pending {
                if let Some(layer) = state.layers.get(i).filter(|l| !l.data.is_empty()) {
                    let _ = image::GrayImage::from_raw(w as u32, h as u32, layer.data.clone()).map(|g| g.save(std::path::Path::new(&dir).join(format!("mask{}.png", i + 1))));
                }
            }
        }
        let mut zeros = Vec::new();
        for (i, y0, y1) in pending {
            let Some(layer) = state.layers.get(i) else { continue };
            let data = if layer.data.is_empty() {
                if zeros.is_empty() {
                    zeros = vec![0u8; w * h];
                }
                &zeros
            } else {
                &layer.data
            };
            res.write_mask_rows(&rs.queue, i, data, y0, y1);
        }
    }

    /// Where a point of the upright picture (as faces were found on it) lies on the stored
    /// picture.
    fn upright_to_stored(&self, p: [f32; 2]) -> [f32; 2] {
        match self.camera_turns {
            1 => [p[1], 1.0 - p[0]],
            2 => [1.0 - p[0], 1.0 - p[1]],
            3 => [1.0 - p[1], p[0]],
            _ => p,
        }
    }

    /// The faces found in the open photo, outlined with their names; click one to name it.
    /// A photo never looked at for faces (not in the library yet) is looked at now.
    fn face_overlay(&mut self, ui: &mut egui::Ui, map: &spots::ScreenMap, rect: egui::Rect) {
        freeze::step("face overlay");
        let Some(path) = self.loaded.as_ref().map(|l| l.path.clone()) else { return };
        let key = self.face_key.clone();
        let (faces, known, names) = match freeze::lock(&self.library.people, "the people data") {
            Ok(p) => (p.faces_in(&key), p.seen.contains_key(&key), p.names()),
            Err(_) => return,
        };
        if !known && self.face_search.as_deref() != Some(key.as_str()) {
            // Look for faces now, in the background (about a tenth of a second).
            self.face_search = Some(key.clone());
            let people = self.library.people.clone();
            let ctx = ui.ctx().clone();
            let key = key.clone();
            std::thread::spawn(move || {
                let found = filmstrip::preview(&path, 1600).map(|pic| people::find_faces_in(&pic, &key, &path)).unwrap_or_default();
                if let Ok(mut p) = people.lock() {
                    if !p.seen.contains_key(&key) {
                        p.add_faces(&path, &key, found);
                        p.save();
                    }
                }
                ctx.request_repaint();
            });
        }
        let painter = ui.painter().with_clip_rect(rect);
        let note = |text: &str| {
            let galley = painter.layout_no_wrap(text.to_owned(), theme::font(11.5), theme::TEXT);
            let back = egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 10.0 + galley.size().y * 0.5 + 4.0), galley.size() + egui::vec2(16.0, 8.0));
            painter.rect_filled(back, 5.0, egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xD8));
            painter.galley(back.min + egui::vec2(8.0, 4.0), galley, theme::TEXT);
        };
        if faces.is_empty() {
            note(if known { "No faces found in this photo" } else { "Looking for faces…" });
            return;
        }
        let shadow = egui::Stroke::new(3.0_f32, egui::Color32::from_black_alpha(120));
        let mut open = None;
        let mut commit = None;
        let mut unname = None;
        let mut see_group = None;
        // Tags already placed: a tag that would cover one moves down below it.
        let mut placed: Vec<egui::Rect> = Vec::new();
        for (n, area, person, name) in &faces {
            let [x, y, w, h] = *area;
            let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|c| map.to_screen(self.upright_to_stored(c)));
            let bounds = egui::Rect::from_points(&corners);
            if !bounds.intersects(rect) {
                continue;
            }
            let naming = self.face_naming.as_ref().is_some_and(|(m, ..)| m == n);
            let id = ui.id().with(("face", *n));
            let hit = ui.interact(bounds.expand(4.0), id, egui::Sense::click());
            let colour = if naming || hit.hovered() { theme::ACCENT } else if name.is_some() { egui::Color32::WHITE } else { egui::Color32::from_white_alpha(170) };
            painter.add(egui::Shape::closed_line(corners.to_vec(), shadow));
            painter.add(egui::Shape::closed_line(corners.to_vec(), egui::Stroke::new(1.5_f32, colour)));
            // The name (or a prompt) under the face.
            let label = name.clone().unwrap_or_else(|| "Who is this?".to_owned());
            let galley = painter.layout_no_wrap(label, if name.is_some() { theme::bold(11.5) } else { theme::font(11.5) }, if name.is_some() { theme::TEXT_BRIGHT } else { theme::TEXT });
            let mut tag = egui::Rect::from_min_size(egui::pos2(bounds.center().x - galley.size().x * 0.5 - 6.0, bounds.bottom() + 4.0), galley.size() + egui::vec2(12.0, 6.0));
            while let Some(other) = placed.iter().find(|o| o.expand(1.0).intersects(tag)) {
                tag = tag.translate(egui::vec2(0.0, other.bottom() + 2.0 - tag.top()));
            }
            placed.push(tag);
            let tag_hit = ui.interact(tag, id.with("tag"), egui::Sense::click());
            painter.rect_filled(tag, 4.0, if name.is_some() { egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xE0) } else { egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xB0) });
            painter.galley(tag.min + egui::vec2(6.0, 3.0), galley, theme::TEXT_BRIGHT);
            let hint = match name {
                Some(n) => format!("{n}. Click to correct the name"),
                None => "Click to name this face".to_owned(),
            };
            if (hit.on_hover_text(&hint).clicked() || tag_hit.on_hover_text(&hint).clicked()) && !naming {
                open = Some((*n, String::new(), true));
            }
            if naming {
                // The naming box under the tag: type a name and press Enter (Tab takes the
                // first suggestion), Esc closes.
                let group = freeze::lock(&self.library.people, "the people data").map(|p| p.face_count(*person)).unwrap_or(1);
                let Some((_, text, first)) = self.face_naming.as_mut() else { continue };
                egui::Area::new(id.with("naming")).order(egui::Order::Foreground).fixed_pos(egui::pos2(tag.left(), tag.bottom() + 4.0)).show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_width(220.0);
                        let edit = ui.add(egui::TextEdit::singleline(text).hint_text(name.as_deref().unwrap_or("Name")).desired_width(f32::INFINITY));
                        if std::mem::take(first) {
                            edit.request_focus();
                        }
                        let typed = text.trim().to_lowercase();
                        let matches: Vec<&String> = names.iter().filter(|m| !typed.is_empty() && m.to_lowercase().contains(&typed) && Some(*m) != name.as_ref()).take(6).collect();
                        let (enter, tab, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Tab), i.key_pressed(egui::Key::Escape)));
                        if tab {
                            if let Some(m) = matches.first() {
                                *text = (*m).clone();
                            }
                        }
                        for m in &matches {
                            if ui.selectable_label(false, m.as_str()).clicked() {
                                commit = Some((*n, (*m).clone()));
                            }
                        }
                        if enter && !text.trim().is_empty() {
                            commit = Some((*n, text.trim().to_owned()));
                        }
                        let what = match name {
                            None => "Names this face".to_owned(),
                            Some(_) => "Moves only this face to that name".to_owned(),
                        };
                        ui.label(ui::dim(what, 11.0));
                        if name.is_none() && group > 1 {
                            let label = if group == 2 { "See the other one like it".to_owned() } else { format!("See the {} others like it", group - 1) };
                            if ui.small_button(label).on_hover_text("Opens the faces grouped with this one, to check them and name them all together").clicked() {
                                see_group = Some(*person);
                            }
                        }
                        if let Some(current) = name {
                            if ui.small_button(format!("Not {current}")).on_hover_text("This face is someone else: take it out of their photos").clicked() {
                                unname = Some(*n);
                            }
                        }
                        if esc {
                            open = Some((u8::MAX, String::new(), false));
                        }
                    });
                });
            }
        }
        let busy = commit.is_some() || unname.is_some() || see_group.is_some();
        if let Some(id) = see_group {
            self.open_person(id);
        }
        if let Some((n, name)) = commit {
            let touched = freeze::lock(&self.library.people, "the people data").map(|mut p| {
                let t = p.name_face(&key, n, &name);
                p.save();
                t
            });
            self.refresh_names(touched.unwrap_or_default());
        }
        if let Some(n) = unname {
            let touched = freeze::lock(&self.library.people, "the people data").map(|mut p| {
                let t = p.unname_face(&key, n);
                p.save();
                t
            });
            self.refresh_names(touched.unwrap_or_default());
        }
        if busy {
            self.face_naming = None;
        } else if let Some(o) = open {
            self.face_naming = (o.0 != u8::MAX).then_some(o);
        }
        if self.face_naming.is_none() {
            let named = faces.iter().filter(|f| f.3.is_some()).count();
            note(&format!("{} face{}, {named} named  ·  Click a face to name it  ·  F hides", faces.len(), if faces.len() == 1 { "" } else { "s" }));
        }
    }

    /// Switch the mask brush on or off (the spot tool, the eyedropper and crop mode go off).
    fn set_mask_tool(&mut self, on: bool) {
        if on {
            self.wb_pick = false;
            self.spot_tool = false;
            self.spot_drag = None;
            self.spot_paint = None;
            self.spot_selected = None;
            self.crop_mode = false;
            self.mask_reveal = true;
            ui::set_section_open("Whole photo", false);
            ui::set_section_open("Masks", true);
            if self.mask_selected.filter(|&i| i < self.masks.len()).is_none() {
                self.mask_selected = self.masks.len().checked_sub(1);
                self.mask_chosen();
            }
        }
        if !on {
            self.finish_mask_stroke();
            self.mask_areas = Default::default();
        }
        self.mask_tool = on;
    }

    /// Add an empty mask and select it.
    fn new_mask(&mut self) {
        new_mask(&mut self.masks, &mut self.mask_selected);
        self.mask_chosen();
    }

    /// Whether the selected mask is shown in red: Dodge and Burn have a switch of their own.
    fn overlay_on(&mut self) -> &mut bool {
        if self.mask_brush_usual.is_some() {
            &mut self.mask_overlay_gentle
        } else {
            &mut self.mask_overlay
        }
    }

    /// Another mask is selected: no area of it yet, and the brush the way that mask is painted.
    fn mask_chosen(&mut self) {
        self.mask_areas.reset();
        self.mask_areas.into = Default::default();
        let gentle = self.mask_selected.and_then(|i| self.masks.get(i)).is_some_and(|m| m.is_gentle());
        if gentle && self.mask_brush_usual.is_none() {
            let usual = self.mask_brush.clone();
            self.mask_brush = usual.clone().gentle();
            self.mask_brush_usual = Some(usual);
        } else if !gentle {
            if let Some(usual) = self.mask_brush_usual.take() {
                self.mask_brush = masks::Stroke { radius: self.mask_brush.radius, ..usual };
            }
        }
    }

    /// Dodge (or Burn): a ready-made mask, and a gentle brush to paint it with.
    fn new_dodge(&mut self, up: bool) {
        if self.masks.len() < masks::MAX_MASKS {
            self.masks.push(masks::Mask::dodge(up, &self.masks));
            self.mask_selected = Some(self.masks.len() - 1);
            self.mask_chosen();
            self.set_mask_tool(true);
            self.mask_areas.tool = Tool::Brush;
        }
    }

    /// The next drag on the photo draws a gradient or a round area.
    fn draw_area(&mut self, round: bool) {
        self.set_mask_tool(true);
        self.finish_mask_stroke();
        self.mask_areas.selected = None;
        self.mask_areas.tool = if round { Tool::Round } else { Tool::Gradient };
    }

    /// The stroke being painted is done: it goes onto the selected mask.
    fn finish_mask_stroke(&mut self) {
        finish_mask_stroke(&mut self.masks, self.mask_selected, &mut self.mask_paint, &self.mask_state, &self.spot_preview);
    }

    /// [ / ] (smaller / bigger) and Shift+[ / Shift+] (harder / softer edge): the mask brush.
    fn mask_keys(&mut self, up: bool, shift: bool) {
        if self.mask_areas.tool != Tool::Brush {
            if let Some(s) = self.mask_areas.area(&mut self.masks, self.mask_selected).filter(|_| shift) {
                s.feather = ((s.feather + if up { 0.1 } else { -0.1 }) * 10.0).round().clamp(0.0, 10.0) / 10.0;
            }
            return;
        }
        let b = &mut self.mask_brush;
        if shift {
            b.feather = ((b.feather + if up { 0.1 } else { -0.1 }) * 10.0).round().clamp(0.0, 10.0) / 10.0;
        } else {
            b.radius = (if up { b.radius * 1.15 } else { b.radius / 1.15 }).clamp(MASK_MIN, MASK_MAX);
        }
    }

    /// The brush under the pointer and a hint, over the picture.
    fn mask_overlay_ui(&self, ui: &egui::Ui, response: &egui::Response, map: &spots::ScreenMap, rect: egui::Rect) {
        let painter = ui.painter().with_clip_rect(rect);
        let shadow = egui::Stroke::new(3.0_f32, egui::Color32::from_black_alpha(110));
        let space = ui.input(|i| i.key_down(egui::Key::Space));
        let alt = ui.input(|i| i.modifiers.alt);
        if self.mask_areas.tool != Tool::Brush {
            self.mask_areas.draw(&self.masks, self.mask_selected, ui, response, map, &painter, space);
            let name = self.mask_selected.and_then(|i| self.masks.get(i)).map_or("New mask", |m| m.name.as_str());
            // Where the next one goes is easy to miss in the panel, or scrolled out of sight there.
            let to = match masks::goes(&self.masks, self.mask_selected, self.mask_areas.into) {
                masks::Where::NewMask => "New mask".to_owned(),
                masks::Where::Add => format!("Adds to {name}"),
                masks::Where::Erase => format!("Erases from {name}"),
            };
            let hint = match self.mask_areas.tool {
                Tool::Gradient => format!("{to}  ·  Drag from where it should be strongest to where it should end  ·  Shift keeps it straight  ·  Space+drag pans  ·  Esc done"),
                Tool::Round => format!("{to}  ·  Drag from the middle outwards  ·  Shift makes a circle  ·  Space+drag pans  ·  Esc done"),
                _ => format!("{name}  ·  Drag an area or its dots to change it  ·  Delete removes it  ·  Shift+[ ] feather  ·  O overlay  ·  Esc done"),
            };
            Self::hint_over(&painter, rect, hint);
            return;
        }
        let erase = match &self.mask_paint {
            Some(s) => s.erase,
            None => self.mask_brush.erase ^ alt,
        };
        if space {
            ui.ctx().set_cursor_icon(if response.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        } else if let Some(p) = response.hover_pos().or(response.interact_pointer_pos()) {
            let t = map.to_texture(p);
            let r = self.mask_brush.radius * map.points_per_height(t);
            painter.circle_stroke(p, r, shadow);
            painter.circle_stroke(p, r, egui::Stroke::new(1.25_f32, egui::Color32::WHITE));
            if self.mask_brush.feather > 0.0 && self.mask_brush.feather < 1.0 {
                painter.circle_stroke(p, r * (1.0 - self.mask_brush.feather), egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(110)));
            }
            // + paints in, - erases.
            let arm = (r * 0.25).clamp(3.0, 7.0);
            for s in [shadow, egui::Stroke::new(1.5_f32, egui::Color32::WHITE)] {
                painter.line_segment([p - egui::vec2(arm, 0.0), p + egui::vec2(arm, 0.0)], s);
                if !erase {
                    painter.line_segment([p - egui::vec2(0.0, arm), p + egui::vec2(0.0, arm)], s);
                }
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
        let name = self.mask_selected.and_then(|i| self.masks.get(i)).map_or("New mask", |m| m.name.as_str());
        let hint = format!(
            "{name}  ·  {}  ·  Paint where the sliders should apply  ·  Alt {}  ·  Space+drag pans  ·  [ ] size  ·  Shift+[ ] feather  ·  O overlay  ·  Esc done",
            if erase { "Erase" } else { "Add" },
            if self.mask_brush.erase { "adds" } else { "erases" },
        );
        Self::hint_over(&painter, rect, hint);
    }

    /// A line of help at the top of the picture.
    fn hint_over(painter: &egui::Painter, rect: egui::Rect, hint: String) {
        let galley = painter.layout_no_wrap(hint, theme::font(11.5), theme::TEXT);
        let back = egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 10.0 + galley.size().y * 0.5 + 4.0), galley.size() + egui::vec2(16.0, 8.0));
        painter.rect_filled(back, 5.0, egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xD8));
        painter.galley(back.min + egui::vec2(8.0, 4.0), galley, theme::TEXT);
    }

    /// The "Masks" section: the brush, the list of masks, the brush settings, and the
    /// selected mask's sliders.
    fn mask_panel(&mut self, ui: &mut egui::Ui) {
        let amber = theme::ACCENT;
        ui.add_enabled_ui(self.loaded.is_some(), |ui| {
            let room = self.masks.len() < masks::MAX_MASKS;
            let width = (ui.available_width() - 12.0) / 3.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let tool = self.mask_tool.then_some(self.mask_areas.tool);
                for (which, text, hint) in [
                    (Tool::Brush, "Brush", "K. Paint on the photo where the sliders below should apply. Alt paints with the other mode (erases while adding). Click again when you are done."),
                    (Tool::Gradient, "Gradient", "Drag across the photo: strongest where you start, fading to nothing where you let go. For a sky or a foreground."),
                    (Tool::Round, "Round", "Drag on the photo from the middle outwards. For a face, or to darken everything around it."),
                ] {
                    let on = tool == Some(which);
                    let look = if on { ui::Look::teal() } else { ui::Look::raised() };
                    if ui::button(ui, text, egui::vec2(width, 28.0), look, theme::font(12.5), None).on_hover_text(hint).clicked() {
                        match which {
                            _ if on => self.set_mask_tool(false),
                            Tool::Brush => {
                                self.set_mask_tool(true);
                                self.mask_areas.reset();
                                self.mask_areas.tool = Tool::Brush;
                            }
                            _ => self.draw_area(which == Tool::Round),
                        }
                    }
                }
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_enabled_ui(room, |ui| {
                    for (text, hint) in [
                        ("Dodge", "A ready-made mask for making parts lighter: one stop brighter, painted in softly. Go over a place again to make it stronger."),
                        ("Burn", "A ready-made mask for making parts darker: one stop darker, painted in softly. Go over a place again to make it stronger."),
                        ("+ New", "Start a new mask, with its own sliders"),
                    ] {
                        if ui::button(ui, text, egui::vec2(width, 26.0), ui::Look::secondary(), theme::font(12.0), None).on_hover_text(hint).clicked() {
                            if text == "+ New" {
                                self.new_mask();
                                self.set_mask_tool(true);
                                self.mask_areas.tool = Tool::Brush;
                            } else {
                                self.new_dodge(text == "Dodge");
                            }
                        }
                    }
                });
            });
            ui.add_space(6.0);
            let mut select = None;
            let mut remove = None;
            let (mut choose_area, mut remove_area) = (None, None);
            for i in 0..self.masks.len() {
                let selected = self.mask_selected == Some(i);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.checkbox(&mut self.masks[i].on, "").on_hover_text("Apply this mask (uncheck to see the photo without it)");
                    let m = &self.masks[i];
                    let text = if m.strokes.is_empty() { format!("{}  (empty)", m.name) } else { m.name.clone() };
                    if ui.selectable_label(selected, text).clicked() {
                        select = Some(i);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").on_hover_text("Delete this mask").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                // The selected mask's areas, to select one or take it out again.
                for (j, area) in self.masks[i].strokes.iter().enumerate().filter(|(_, s)| selected && s.shape != masks::Shape::Brush) {
                    ui.horizontal(|ui| {
                        ui.add_space(34.0);
                        if ui.selectable_label(self.mask_tool && self.mask_areas.selected == Some(j), area.title()).on_hover_text("Show this area's handles on the photo").clicked() {
                            choose_area = Some(j);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").on_hover_text("Delete this area").clicked() {
                                remove_area = Some((i, j));
                            }
                        });
                    });
                }
            }
            if let Some(i) = select.filter(|&i| self.mask_selected != Some(i)) {
                self.finish_mask_stroke();
                self.mask_selected = Some(i);
                self.mask_chosen();
                // Made of areas only: ready to change them. Otherwise ready to paint.
                let strokes = &self.masks[i].strokes;
                let areas = !strokes.is_empty() && strokes.iter().all(|s| s.shape != masks::Shape::Brush);
                self.mask_areas.selected = strokes.len().checked_sub(1).filter(|_| areas);
                self.mask_areas.tool = if areas { Tool::Areas } else { Tool::Brush };
            }
            if let Some(j) = choose_area {
                self.set_mask_tool(true);
                self.finish_mask_stroke();
                self.mask_areas.selected = Some(j);
                self.mask_areas.tool = Tool::Areas;
            }
            if let Some((i, j)) = remove_area {
                self.mask_areas.reset();
                self.masks[i].strokes.remove(j);
            }
            if let Some(i) = remove {
                self.mask_paint = None;
                self.mask_areas.reset();
                self.masks.remove(i);
                self.mask_selected = match self.mask_selected {
                    Some(s) if s == i => None,
                    Some(s) if s > i => Some(s - 1),
                    other => other,
                };
            }
            if self.masks.is_empty() {
                ui.label(ui::dim("No masks yet. Press Brush and paint on the photo, or draw a Gradient or Round area.", 11.5));
            }
            let selected = self.mask_selected.filter(|&i| i < self.masks.len());
            if let Some(i) = selected {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Name").color(theme::TEXT));
                    ui.add(egui::TextEdit::singleline(&mut self.masks[i].name).desired_width(f32::INFINITY).char_limit(40));
                });
            }

            ui.add_space(8.0);
            if self.mask_tool && self.mask_areas.tool != Tool::Brush {
                self.area_panel(ui, selected);
            } else {
                ui.label(egui::RichText::new("Brush").font(theme::font(12.0)).color(theme::TEXT_HEADER));
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Mode").color(theme::TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.selectable_value(&mut self.mask_brush.erase, true, "Erase").on_hover_text("Take parts out of the mask");
                        ui.selectable_value(&mut self.mask_brush.erase, false, "Add").on_hover_text("Paint parts into the mask");
                    });
                });
                let b = &mut self.mask_brush;
                let mut size = b.radius * 1000.0;
                if ui::pro_slider_with(ui, "Size", &mut size, MASK_MIN * 1000.0..=MASK_MAX * 1000.0, 50.0, "", amber, 0, 1.0, true) {
                    b.radius = (size / 1000.0).clamp(MASK_MIN, MASK_MAX);
                }
                let mut feather = b.feather * 100.0;
                if ui::pro_slider_with(ui, "Feather", &mut feather, 0.0..=100.0, 60.0, "", amber, 0, 1.0, true) {
                    b.feather = (feather / 100.0).clamp(0.0, 1.0);
                }
                let mut flow = b.flow * 100.0;
                if ui::pro_slider_with(ui, "Flow", &mut flow, 1.0..=100.0, 100.0, "", amber, 0, 1.0, true) {
                    b.flow = (flow / 100.0).clamp(0.01, 1.0);
                }
                ui.add_space(2.0);
                ui::toggle(ui, &mut self.mask_brush.auto, "Auto Mask").on_hover_text("Keep the brush to areas that look like the one under its center, so it stops at edges (a sky against trees, a face against its background)");
            }
            ui::toggle(ui, self.overlay_on(), "Show Overlay  (O)").on_hover_text("Show the selected mask in red while the brush is on. Off to begin with for Dodge and Burn, so the photo's own tones can be judged");

            ui.add_space(8.0);
            match selected {
                Some(i) => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("{} sliders", self.masks[i].name)).font(theme::font(12.0)).color(theme::TEXT_HEADER));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Reset").on_hover_text("Set this mask's sliders back to 0").clicked() {
                                self.masks[i].values = [0.0; masks::LOCAL];
                            }
                        });
                    });
                    let mono = self.mono;
                    for (k, (name, lo, hi, unit)) in masks::SLIDERS.iter().enumerate() {
                        if matches!(k, 2 | 4 | 8 | 11) {
                            ui.add_space(4.0);
                        }
                        // No colour to change in black & white.
                        let colour = matches!(k, 0 | 1 | 11);
                        ui.add_enabled_ui(!(mono && colour), |ui| {
                            ui::pro_slider(ui, name, &mut self.masks[i].values[k], *lo..=*hi, 0.0, unit, amber);
                        });
                    }
                }
                None if !self.masks.is_empty() => {
                    ui.label(ui::dim("Select a mask to set its sliders.", 11.5));
                }
                None => {}
            }
            ui.add_space(4.0);
            ui.label(ui::dim("K brush  ·  Alt erases  ·  [ ] size  ·  Shift+[ ] feather  ·  O overlay", 11.5));
        });
    }

    /// In place of the brush settings while areas are drawn or changed: where the next one goes, or
    /// the selected one's settings.
    fn area_panel(&mut self, ui: &mut egui::Ui, mask: Option<usize>) {
        let heading = |ui: &mut egui::Ui, text: &str| ui.label(egui::RichText::new(text).font(theme::font(12.0)).color(theme::TEXT_HEADER));
        if self.mask_areas.tool != Tool::Areas {
            let round = self.mask_areas.tool == Tool::Round;
            heading(ui, if round { "New round area" } else { "New gradient" });
            // An empty mask takes the area anyway.
            if mask.is_some_and(|i| !self.masks[i].strokes.is_empty()) {
                let room = self.masks.len() < masks::MAX_MASKS;
                if !room && self.mask_areas.into == masks::Where::NewMask {
                    self.mask_areas.into = masks::Where::Add;
                }
                let into = &mut self.mask_areas.into;
                ui.add_enabled_ui(room, |ui| ui.radio_value(into, masks::Where::NewMask, "As its own new mask").on_hover_text("With its own sliders"));
                ui.radio_value(into, masks::Where::Add, "Add to this mask").on_hover_text("It gets the sliders of the selected mask");
                ui.radio_value(into, masks::Where::Erase, "Erase from this mask").on_hover_text("Takes the area out of the selected mask, for example a mountain out of a sky");
            }
            ui.label(ui::dim(if round { "Drag on the photo, from the middle outwards." } else { "Drag on the photo, from where it should be strongest to where it should end." }, 11.5));
            return;
        }
        let Some(area) = self.mask_areas.area(&mut self.masks, mask) else {
            let empty = mask.is_some_and(|i| self.masks[i].strokes.is_empty());
            ui.label(ui::dim(if empty { "This mask is empty. Paint with Brush, or draw a Gradient or Round area." } else { "Click an area on the photo or in the list to change it." }, 11.5));
            return;
        };
        heading(ui, area.title());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Mode").color(theme::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.selectable_value(&mut area.erase, true, "Erase").on_hover_text("Take this area out of the mask");
                ui.selectable_value(&mut area.erase, false, "Add").on_hover_text("Put this area into the mask");
            });
        });
        match &mut area.shape {
            masks::Shape::Round { outside, .. } => {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Applies").color(theme::TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.selectable_value(outside, true, "Outside").on_hover_text("Everything around the area, for example to darken the edges");
                        ui.selectable_value(outside, false, "Inside");
                    });
                });
                let mut feather = area.feather * 100.0;
                if ui::pro_slider_with(ui, "Feather", &mut feather, 0.0..=100.0, 60.0, "", theme::ACCENT, 0, 1.0, true) {
                    area.feather = (feather / 100.0).clamp(0.0, 1.0);
                }
            }
            masks::Shape::Gradient { from, to } => {
                if ui.small_button("Swap ends").on_hover_text("Strongest at the other end").clicked() {
                    std::mem::swap(from, to);
                }
            }
            masks::Shape::Brush => {}
        }
    }

    /// Switch the white balance eyedropper on or off (the spot tool and crop mode go off).
    fn set_wb_pick(&mut self, on: bool) {
        self.wb_pick = on;
        if on {
            self.set_spot_tool(false);
            self.set_mask_tool(false);
            self.crop_mode = false;
        }
    }

    fn set_spot_tool(&mut self, on: bool) {
        if on {
            self.wb_pick = false;
            self.set_mask_tool(false);
        }
        self.spot_tool = on;
        self.spot_drag = None;
        self.spot_paint = None;
        if on {
            self.crop_mode = false;
            self.spot_hide = false;
            self.spot_reveal = true;
        } else {
            self.spot_selected = None;
        }
    }

    /// Where the picture lies on screen in the viewport, for the spot tool.
    fn spot_map(&self, loaded: &Loaded, rect: egui::Rect, scale: egui::Vec2, cropped: [f32; 4]) -> spots::ScreenMap {
        let view = [scale.x * cropped[2], scale.y * cropped[3], cropped[0] + self.center.x * cropped[2], cropped[1] + self.center.y * cropped[3]];
        let u = self.uniforms_with(loaded, view, true, &self.adjust, self.tint, self.sharpen, self.presence, &self.lens);
        spots::ScreenMap::new(&u, rect, loaded.width / loaded.height.max(1.0))
    }

    /// The spot the panel acts on: the selected one, else the brush for new spots.
    fn spot_target(&mut self) -> &mut spots::Spot {
        match self.spot_selected.filter(|&i| i < self.spots.len()) {
            Some(i) => &mut self.spots[i],
            None => &mut self.spot_brush,
        }
    }

    /// [ / ] (smaller / bigger) and Shift+[ / Shift+] (harder / softer edge): the brush, and
    /// the selected spot if there is one.
    fn spot_keys(&mut self, up: bool, shift: bool) {
        let size = |r: f32| (if up { r * 1.15 } else { r / 1.15 }).clamp(spots::MIN_RADIUS, spots::MAX_RADIUS);
        let soft = |f: f32| ((f + if up { 0.1 } else { -0.1 }) * 10.0).round().clamp(0.0, 10.0) / 10.0;
        let selected = self.spot_selected.filter(|&i| i < self.spots.len());
        for spot in std::iter::once(&mut self.spot_brush).chain(selected.map(|i| &mut self.spots[i])) {
            if shift {
                spot.feather = soft(spot.feather);
            } else {
                spot.radius = size(spot.radius);
            }
        }
    }

    fn spot_hit(&self, map: &spots::ScreenMap, t: [f32; 2]) -> Option<(usize, bool)> {
        spots::hit(&self.spots, self.spot_selected, t, map.aspect())
    }

    /// The spots' outlines, the brush under the pointer (or the stroke being painted), and a
    /// hint, over the picture.
    fn spot_overlay(&self, ui: &egui::Ui, response: &egui::Response, map: &spots::ScreenMap, rect: egui::Rect) {
        let painter = ui.painter().with_clip_rect(rect);
        let shadow = egui::Stroke::new(3.0_f32, egui::Color32::from_black_alpha(110));
        let ring = |edges: Vec<[egui::Pos2; 2]>, stroke: egui::Stroke| {
            for e in &edges {
                painter.line_segment(*e, shadow);
            }
            for e in edges {
                painter.line_segment(e, stroke);
            }
        };
        let hovered = response.hover_pos().map(|p| map.to_texture(p));
        let hit = hovered.and_then(|t| self.spot_hit(map, t));
        if !self.spot_hide {
            for (i, s) in self.spots.iter().enumerate() {
                let points: Vec<[f32; 2]> = s.points().collect();
                if self.spot_selected == Some(i) {
                    let (a, b) = (map.to_screen([s.x, s.y]), map.to_screen([s.sx, s.sy]));
                    let dir = (a - b).normalized();
                    let r_a = s.radius * map.points_per_height([s.x, s.y]);
                    let r_b = s.radius * map.points_per_height([s.sx, s.sy]);
                    // A line from the source's edge to the target's (at their first points),
                    // then both outlines.
                    if (a - b).length() > r_a + r_b {
                        painter.line_segment([b + dir * r_b, a - dir * r_a], egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(170)));
                    }
                    ring(self.spot_edges(map, &points, s.offset(), s.radius), egui::Stroke::new(1.25_f32, egui::Color32::from_white_alpha(170)));
                    ring(self.spot_edges(map, &points, [0.0, 0.0], s.radius), egui::Stroke::new(2.0_f32, theme::ACCENT));
                    // The feather's inner edge, on circles (on a stroke it only adds clutter).
                    if s.feather > 0.0 && s.feather < 1.0 && s.path.is_empty() {
                        for e in self.spot_edges(map, &points, [0.0, 0.0], s.radius * (1.0 - s.feather)) {
                            painter.line_segment(e, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(90)));
                        }
                    }
                } else {
                    let color = if hit.map(|h| h.0) == Some(i) { egui::Color32::WHITE } else { egui::Color32::from_white_alpha(150) };
                    ring(self.spot_edges(map, &points, [0.0, 0.0], s.radius), egui::Stroke::new(1.25_f32, color));
                }
            }
        }
        // The stroke being painted, or the brush where a click or stroke would start.
        if let Some(path) = &self.spot_paint {
            let fill = self.spot_edges(map, path, [0.0, 0.0], self.spot_brush.radius);
            ring(fill, egui::Stroke::new(1.5_f32, egui::Color32::WHITE));
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        } else {
            let space = ui.input(|i| i.key_down(egui::Key::Space));
            match (response.hover_pos(), hovered) {
                _ if space => ui.ctx().set_cursor_icon(if response.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab }),
                (Some(p), Some(t)) if hit.is_none() && self.spot_drag.is_none() => {
                    let r = self.spot_brush.radius * map.points_per_height(t);
                    painter.circle_stroke(p, r, shadow);
                    painter.circle_stroke(p, r, egui::Stroke::new(1.25_f32, egui::Color32::WHITE));
                    if self.spot_brush.feather > 0.0 && self.spot_brush.feather < 1.0 {
                        painter.circle_stroke(p, r * (1.0 - self.spot_brush.feather), egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(110)));
                    }
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                }
                _ if self.spot_drag.is_some() => ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing),
                _ if hit.is_some() => ui.ctx().set_cursor_icon(egui::CursorIcon::Grab),
                _ => {}
            }
        }
        let hint = format!(
            "{}  ·  Click or paint over a spot  ·  Drag an outline to move it  ·  Space+drag pans  ·  [ ] size  ·  Shift+[ ] feather  ·  H hide  ·  Esc done",
            if self.spot_target_ref().clone { "Clone" } else { "Heal" }
        );
        let galley = painter.layout_no_wrap(hint, theme::font(11.5), theme::TEXT);
        let back = egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 10.0 + galley.size().y * 0.5 + 4.0), galley.size() + egui::vec2(16.0, 8.0));
        painter.rect_filled(back, 5.0, egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xD8));
        painter.galley(back.min + egui::vec2(8.0, 4.0), galley, theme::TEXT);
    }

    /// A spot's outline on screen as line pieces: a circle, or the edge of a painted stroke
    /// as one merged shape (traced once per stroke and size, then kept). `offset` shifts it
    /// to the source.
    fn spot_edges(&self, map: &spots::ScreenMap, points: &[[f32; 2]], offset: [f32; 2], radius: f32) -> Vec<[egui::Pos2; 2]> {
        let shift = |p: [f32; 2]| map.to_screen([p[0] + offset[0], p[1] + offset[1]]);
        if points.len() < 2 {
            let p = points.first().copied().unwrap_or([0.0, 0.0]);
            let ring = map.outline(p[0] + offset[0], p[1] + offset[1], radius);
            return (0..ring.len()).map(|i| [ring[i], ring[(i + 1) % ring.len()]]).collect();
        }
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for p in points {
            (p[0].to_bits(), p[1].to_bits()).hash(&mut hasher);
        }
        (radius.to_bits(), map.aspect().to_bits()).hash(&mut hasher);
        let key = hasher.finish();
        let mut cache = self.spot_outlines.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        let edges = cache.entry(key).or_insert_with(|| std::rc::Rc::new(spots::outline_segments(points, radius, map.aspect()))).clone();
        drop(cache);
        edges.iter().map(|e| [shift(e[0]), shift(e[1])]).collect()
    }

    fn spot_target_ref(&self) -> &spots::Spot {
        self.spot_selected.and_then(|i| self.spots.get(i)).unwrap_or(&self.spot_brush)
    }

    /// The "Heal" section: the tool, Heal or Clone, and the size, feather and opacity
    /// of the selected spot (or of new spots when none is selected).
    fn spot_panel(&mut self, ui: &mut egui::Ui) {
        let amber = theme::ACCENT;
        ui.add_enabled_ui(self.loaded.is_some(), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let clear_width = 58.0;
                let (text, look) = if self.spot_tool { ("Done", ui::Look::teal()) } else { ("Heal Spots", ui::Look::raised()) };
                let width = ui.available_width() - clear_width - 6.0;
                let hint = "Q. Click a spot, or paint over a longer one, to remove it; Develop picks a nearby area to copy from. Drag either outline to move it. Later spots see earlier Clone spots, so you can clone an edge first and heal over it.";
                if ui::button(ui, text, egui::vec2(width, 28.0), look, theme::font(12.5), None).on_hover_text(hint).clicked() {
                    self.set_spot_tool(!self.spot_tool);
                }
                if ui
                    .add_enabled_ui(!self.spots.is_empty(), |ui| ui::button(ui, "Clear", egui::vec2(clear_width, 28.0), ui::Look::secondary(), theme::font(12.0), None))
                    .inner
                    .on_hover_text("Remove all spots")
                    .clicked()
                {
                    self.spots.clear();
                    self.spot_selected = None;
                }
            });
            ui.add_space(6.0);
            let selected = self.spot_selected.filter(|&i| i < self.spots.len());
            let mut clone = self.spot_target().clone;
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Mode").color(theme::TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.selectable_value(&mut clone, true, "Clone").on_hover_text("Copy the source exactly");
                    ui.selectable_value(&mut clone, false, "Heal").on_hover_text("Copy the source's texture and blend it into the surroundings");
                });
            });
            self.spot_target().clone = clone;
            let target = self.spot_target().clone();
            let (mut size, mut feather, mut opacity) = (target.radius * 1000.0, target.feather * 100.0, target.opacity * 100.0);
            if ui::pro_slider_with(ui, "Size", &mut size, spots::MIN_RADIUS * 1000.0..=spots::MAX_RADIUS * 1000.0, 12.0, "", amber, 0, 1.0, true) {
                self.spot_target().radius = (size / 1000.0).clamp(spots::MIN_RADIUS, spots::MAX_RADIUS);
            }
            if ui::pro_slider_with(ui, "Feather", &mut feather, 0.0..=100.0, 50.0, "", amber, 0, 1.0, true) {
                self.spot_target().feather = (feather / 100.0).clamp(0.0, 1.0);
            }
            if ui::pro_slider_with(ui, "Opacity", &mut opacity, 0.0..=100.0, 100.0, "", amber, 0, 1.0, true) {
                self.spot_target().opacity = (opacity / 100.0).clamp(0.0, 1.0);
            }
            let status = match (self.spots.len(), selected) {
                (0, _) => "No spots".to_owned(),
                (n, Some(i)) => format!("Spot {} of {n} selected · Delete removes it", i + 1),
                (n, None) => format!("{n} spot{}  ·  the sliders set new spots", if n == 1 { "" } else { "s" }),
            };
            ui.add_space(4.0);
            ui.label(ui::dim(&status, 11.5));
            if let Some(line) = spots::full_line(&self.spots, true) {
                ui.label(ui::dim(&line, 11.5));
            }
            ui.label(ui::dim("Click or paint  ·  Space+drag pans  ·  [ ] size  ·  Shift+[ ] feather  ·  H hide", 11.5));
        });
    }

    /// The "Tone Curve" section: the point curve graph and the four region sliders.
    fn curve_panel(&mut self, ui: &mut egui::Ui) {
        let amber = theme::ACCENT;
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, width), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let to_screen = |p: [f32; 2]| egui::pos2(rect.left() + p[0] * rect.width(), rect.bottom() - p[1] * rect.height());
        let from_screen = |p: egui::Pos2| [((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0), ((rect.bottom() - p.y) / rect.height()).clamp(0.0, 1.0)];
        // Background, quarter grid, the straight line, and the region boundaries.
        painter.rect_filled(rect, 3.0, egui::Color32::from_rgb(0x15, 0x17, 0x1A));
        let grid = egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(18));
        for k in 1..4 {
            let t = k as f32 / 4.0;
            painter.line_segment([to_screen([t, 0.0]), to_screen([t, 1.0])], grid);
            painter.line_segment([to_screen([0.0, t]), to_screen([1.0, t])], grid);
        }
        painter.line_segment([to_screen([0.0, 0.0]), to_screen([1.0, 1.0])], egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(30)));
        // The whole curve (regions and points), then the points.
        let lut = tone::lut(&self.curve, &self.regions);
        let line: Vec<egui::Pos2> = lut.iter().enumerate().step_by(2).chain(std::iter::once((tone::LUT_SIZE - 1, &lut[tone::LUT_SIZE - 1]))).map(|(i, &y)| to_screen([i as f32 / (tone::LUT_SIZE - 1) as f32, y])).collect();
        painter.add(egui::Shape::line(line, egui::Stroke::new(1.75_f32, egui::Color32::from_gray(230))));
        let pointer = response.hover_pos().or(response.interact_pointer_pos());
        let near = |p: egui::Pos2, points: &[[f32; 2]]| points.iter().position(|q| (to_screen(*q) - p).length() < 9.0);
        let hovered = pointer.and_then(|p| near(p, &self.curve));
        for (i, q) in self.curve.iter().enumerate() {
            let active = self.curve_drag == Some(i) || hovered == Some(i);
            painter.circle(to_screen(*q), if active { 5.0 } else { 4.0 }, egui::Color32::from_rgb(0x15, 0x17, 0x1A), egui::Stroke::new(1.5_f32, if active { amber } else { egui::Color32::from_gray(230) }));
        }
        // Click on the curve to add a point, drag a point to move it, double-click to remove.
        let spline = tone::Spline::new(&self.curve);
        if response.drag_started() {
            if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
                self.curve_drag = near(origin, &self.curve).or_else(|| {
                    let x = from_screen(origin)[0];
                    (self.curve.len() < 16).then(|| {
                        let at = self.curve.partition_point(|q| q[0] < x);
                        self.curve.insert(at, [x, spline.eval(x)]);
                        at
                    })
                });
            }
        }
        if let (Some(i), Some(p)) = (self.curve_drag, response.interact_pointer_pos()) {
            if response.dragged() && i < self.curve.len() {
                let [x, y] = from_screen(p);
                let lo = if i == 0 { 0.0 } else { self.curve[i - 1][0] + 0.01 };
                let hi = if i + 1 == self.curve.len() { 1.0 } else { self.curve[i + 1][0] - 0.01 };
                self.curve[i] = [x.clamp(lo, hi.max(lo)), y];
            }
        }
        if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
            self.curve_drag = None;
        }
        if response.double_clicked() {
            if let Some(i) = pointer.and_then(|p| near(p, &self.curve)) {
                if i > 0 && i + 1 < self.curve.len() {
                    self.curve.remove(i);
                }
            }
        } else if response.clicked() && hovered.is_none() && self.curve.len() < 16 {
            if let Some(p) = response.interact_pointer_pos() {
                let x = from_screen(p)[0];
                let at = self.curve.partition_point(|q| q[0] < x);
                self.curve.insert(at, [x, spline.eval(x)]);
            }
        }
        // What the pointer is over, on a 0-255 scale.
        let readout = match (self.curve_drag.or(hovered), pointer) {
            (Some(i), _) if i < self.curve.len() => {
                let q = self.curve[i];
                format!("Input {:.0}  ·  Output {:.0}", q[0] * 255.0, q[1] * 255.0)
            }
            (_, Some(p)) if rect.contains(p) => {
                let x = from_screen(p)[0];
                format!("Input {:.0}  ·  Output {:.0}", x * 255.0, lut[((x * 255.0).round() as usize).min(255)] * 255.0)
            }
            _ => String::new(),
        };
        ui.horizontal(|ui| {
            ui.label(ui::dim(&readout, 11.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let changed = !tone::curve_is_identity(&self.curve, &self.regions);
                if ui.add_enabled_ui(changed, |ui| ui::button(ui, "Reset", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(11.5), None)).inner.on_hover_text("Straight curve, regions at 0").clicked() {
                    self.curve = tone::identity_curve();
                    self.regions = [0.0; 4];
                }
            });
        });
        ui.add_space(4.0);
        for (i, name) in ["Highlights", "Lights", "Darks", "Shadows"].iter().enumerate() {
            ui::pro_slider_with(ui, name, &mut self.regions[i], -100.0..=100.0, 0.0, "", amber, 0, 1.0, false);
        }
    }

    /// The "Color Mixer" section: Hue, Saturation or Luminance for the eight colours.
    fn mixer_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (i, name) in ["Hue", "Saturation", "Luminance"].iter().enumerate() {
                ui.selectable_value(&mut self.hsl_tab, i, *name);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let row = &mut self.hsl[self.hsl_tab];
                let changed = row.iter().any(|v| v.abs() > 1e-3);
                if ui.add_enabled_ui(changed, |ui| ui::button(ui, "Reset", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(11.5), None)).inner.on_hover_text("This tab's sliders back to 0").clicked() {
                    *row = [0.0; 8];
                }
            });
        });
        ui.add_space(4.0);
        let tab = self.hsl_tab;
        for (i, (name, _, rgb)) in tone::COLOURS.iter().enumerate() {
            let colour = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            ui::pro_slider_with(ui, name, &mut self.hsl[tab][i], -100.0..=100.0, 0.0, "", colour, 0, 1.0, false);
        }
    }

    /// The "B&W Mix" section (black & white): how bright each colour becomes.
    fn mono_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(ui::dim("Brighten or darken each color's gray", 11.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let changed = self.mono_mix.iter().any(|v| v.abs() > 1e-3);
                if ui.add_enabled_ui(changed, |ui| ui::button(ui, "Reset", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(11.5), None)).inner.clicked() {
                    self.mono_mix = [0.0; 8];
                }
            });
        });
        ui.add_space(4.0);
        for (i, (name, _, rgb)) in tone::COLOURS.iter().enumerate() {
            let colour = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            ui::pro_slider_with(ui, name, &mut self.mono_mix[i], -100.0..=100.0, 0.0, "", colour, 0, 1.0, false);
        }
    }

    /// A photo's settings with nothing changed, for a photo that has never been edited (the
    /// camera's white balance and rotation, Develop's defaults otherwise).
    fn blank_saved(&self) -> settings::Saved {
        settings::Saved {
            values: Adjust { kelvin: 0.0, ..Adjust::default() }.to_array(),
            quarter_turns: 255,
            profile: settings::DEFAULT_PROFILE.to_owned(),
            denoise: false,
            crop: crop::FULL,
            angle: 0.0,
            sharpen: settings::SHARPEN_DEFAULT,
            tint: 0.0,
            presence: [0.0; 3],
            shadow_fade: settings::SHADOW_FADE_DEFAULT,
            denoise_amount: settings::DENOISE_AMOUNT_DEFAULT,
            lens: lens::LensSettings::default(),
            spots: Vec::new(),
            curve: tone::identity_curve(),
            regions: [0.0; 4],
            hsl: [[0.0; 8]; 3],
            mono: false,
            mono_mix: [0.0; 8],
            masks: Vec::new(),
            transform: transform::DEFAULT,
            removals: Vec::new(),
        }
    }

    /// Apply a develop preset to `targets` (the open photo and/or others).
    fn apply_preset(&mut self, name: &str, targets: &[PathBuf]) {
        let Some(preset) = self.develop_presets.get(name).cloned() else { return };
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        for target in targets {
            if open.as_ref() == Some(target) {
                let current = self.storable(self.snapshot());
                self.apply_saved(&preset.apply_to(&current));
            } else {
                let base = self.store.get(target).cloned().unwrap_or_else(|| self.blank_saved());
                self.store.put(target, preset.apply_to(&base));
                if let Some(file) = settings::thumb_file(target) {
                    let _ = std::fs::remove_file(file);
                }
                self.filmstrip.reload(target);
            }
        }
    }

    /// The "Presets" section.
    fn presets_panel(&mut self, ui: &mut egui::Ui) {
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        let targets = self.filmstrip.targets(open.as_deref());
        let mut apply = None;
        let mut remove = None;
        if self.develop_presets.list.is_empty() {
            ui.label(ui::dim("No presets yet. Save the current look below.", 11.5));
        }
        let hint = if targets.len() > 1 { format!("Apply to the {} selected photos", targets.len()) } else { "Apply to this photo".to_owned() };
        for preset in &self.develop_presets.list {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Delete this preset").clicked() {
                        remove = Some(preset.name.clone());
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let label = if preset.white_balance { format!("{}  ·  WB", preset.name) } else { preset.name.clone() };
                        let row = ui.add_enabled(!targets.is_empty(), egui::Label::new(egui::RichText::new(label).color(theme::TEXT)).sense(egui::Sense::click()).truncate(true));
                        if row.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if row.on_hover_text(&hint).clicked() {
                            apply = Some(preset.name.clone());
                        }
                    });
                });
            });
        }
        if let Some(name) = apply {
            self.apply_preset(&name, &targets);
        }
        if let Some(name) = remove {
            self.develop_presets.remove(&name);
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let name = settings::clean_name(&self.develop_preset_name);
                if ui.add_enabled_ui(!name.is_empty() && self.loaded.is_some(), |ui| ui::button(ui, "Save", egui::vec2(52.0, 22.0), ui::Look::bordered(), theme::font(11.5), None)).inner.on_hover_text("Save the current tone, presence, color, curve, mixer, detail and profile settings (a preset with the same name is replaced)").clicked() {
                    let saved = self.storable(self.snapshot());
                    self.develop_presets.add(settings::Preset { name, white_balance: self.preset_wb, saved });
                    self.develop_preset_name.clear();
                }
                ui.add(egui::TextEdit::singleline(&mut self.develop_preset_name).hint_text("New preset name").desired_width(ui.available_width()));
            });
        });
        ui.checkbox(&mut self.preset_wb, "Include white balance");
    }

    /// The "Versions" section.
    /// Edit version `n` of the open photo: its settings go on the sliders, and changes save to
    /// it. Undo starts afresh, so it never brings back the other edit's settings.
    fn edit_version(&mut self, path: &Path, n: usize) {
        let Some(v) = self.store.versions(path).get(n).cloned() else { return };
        self.history.remove(path);
        self.restore_snapshot(&v.saved);
        self.editing_version = Some((path.to_path_buf(), v.name));
    }

    /// Back to the open photo's main edit from a version.
    fn edit_main(&mut self) {
        let Some((path, _)) = self.editing_version.take() else { return };
        self.history.remove(&path);
        let main = self.store.get(&path).cloned().or_else(|| self.defaults.clone().map(|d| self.storable(d)));
        if let Some(main) = main {
            self.restore_snapshot(&main);
        }
    }

    /// Save the sliders to the version being edited once a change is finished (not while a
    /// slider is held). Its thumbnail is drawn again with the new edit.
    fn save_edited_version(&mut self, ctx: &egui::Context) {
        let Some((path, name)) = self.editing_version.clone() else { return };
        if self.loaded.as_ref().map(|l| &l.path) != Some(&path) || self.loading.is_some() {
            return;
        }
        let mut versions = self.store.versions(&path).to_vec();
        let Some(i) = versions.iter().position(|v| v.name == name) else {
            // Deleted meanwhile (here or elsewhere): back to the main edit.
            self.edit_main();
            return;
        };
        let current = self.storable(self.snapshot());
        if self.storable(versions[i].saved.clone()) == current || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        if let Some(file) = settings::version_thumb_file(&settings::version_key(&path, &versions[i])) {
            let _ = std::fs::remove_file(file);
        }
        versions[i].saved = current;
        versions[i].time = settings::now_seconds();
        self.store.set_versions(&path, versions);
    }

    fn versions_panel(&mut self, ui: &mut egui::Ui) {
        let Some(path) = self.loaded.as_ref().map(|l| l.path.clone()) else {
            ui.label(ui::dim("Open a photo to save versions of its edit.", 11.5));
            return;
        };
        if let Some((phone, at)) = self.store.edited_on_phone(&path) {
            ui.label(egui::RichText::new(format!("Edited on {phone}, {}", develop_engine::files::date_text(*at as i64).get(..10).unwrap_or("").replace(':', "-"))).font(theme::font(11.5)).color(theme::TEAL))
                .on_hover_text("This edit was made in Develop mobile and saved to your Develop server. Each device's edit is kept below as a version named after it.");
            ui.add_space(4.0);
        }
        let mut versions = self.store.versions(&path).to_vec();
        let editing = self.editing_version.as_ref().filter(|(p, _)| *p == path).map(|(_, n)| n.clone());
        let mut changed = false;
        let mut pick: Option<Option<usize>> = None; // Some(None): the main edit
        let mut remove = None;
        // One row: a teal frame on the edit the sliders change now; click a row to edit it.
        let row = |ui: &mut egui::Ui, name: &str, when_text: &str, on: bool| -> egui::Response {
            let (rect, response) = ui.allocate_exact_size(egui::vec2((ui.available_width() - 40.0).max(60.0), 30.0), egui::Sense::click());
            let painter = ui.painter();
            if on {
                painter.rect(rect, 5.0, theme::SELECTED, egui::Stroke::new(1.0_f32, theme::TEAL));
            } else if response.hovered() {
                painter.rect_filled(rect, 5.0, theme::ELEVATED);
            }
            let color = if on { theme::TEXT_BRIGHT } else { theme::TEXT };
            let mut job = egui::text::LayoutJob::single_section(name.to_owned(), egui::TextFormat { font_id: theme::font(12.0), color, ..Default::default() });
            job.wrap = egui::text::TextWrapping { max_width: rect.width() - 90.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let galley = ui.fonts(|f| f.layout_job(job));
            painter.galley(egui::pos2(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5), galley, color);
            painter.text(egui::pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, when_text, theme::font(10.5), if on { theme::TEXT } else { theme::FADED });
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            response
        };
        ui.horizontal(|ui| {
            if row(ui, "Main edit", "", editing.is_none()).on_hover_text("The photo's own edit: what the library and Develop (export) use").clicked() {
                pick = Some(None);
            }
        });
        for (i, v) in versions.iter().enumerate() {
            ui.horizontal(|ui| {
                let on = editing.as_deref() == Some(v.name.as_str());
                if row(ui, &v.name, &when(v.time), on).on_hover_text("Edit this version: the sliders change it, saved as you go").clicked() {
                    pick = Some(Some(i));
                }
                if ui.small_button("×").on_hover_text("Delete this version").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            if let Some(file) = settings::version_thumb_file(&settings::version_key(&path, &versions[i])) {
                let _ = std::fs::remove_file(file);
            }
            if editing.as_deref() == Some(versions[i].name.as_str()) {
                self.edit_main();
            }
            versions.remove(i);
            changed = true;
        }
        ui.add_space(6.0);
        let mut new_at = None;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let default_name = format!("Version {}", versions.len() + 1);
                if ui::button(ui, "+ New", egui::vec2(60.0, 22.0), ui::Look::teal(), theme::font(11.5), None).on_hover_text("Copy the current edit as a new version, and edit it").clicked() {
                    let mut name = settings::clean_name(&self.version_name);
                    if name.is_empty() {
                        name = default_name.clone();
                    }
                    // Names tell versions apart.
                    let base = name.clone();
                    let mut k = 2;
                    while versions.iter().any(|v| v.name == name) {
                        name = format!("{base} ({k})");
                        k += 1;
                    }
                    versions.push(settings::Version { name, time: settings::now_seconds(), saved: self.snapshot() });
                    new_at = Some(versions.len() - 1);
                    self.version_name.clear();
                    changed = true;
                }
                ui.add(egui::TextEdit::singleline(&mut self.version_name).hint_text(default_name).desired_width((ui.available_width() - 12.0).max(40.0)));
            });
        });
        if changed {
            self.store.set_versions(&path, versions);
        }
        match (new_at, pick) {
            (Some(n), _) | (None, Some(Some(n))) => self.edit_version(&path, n),
            (None, Some(None)) => self.edit_main(),
            _ => {}
        }
    }

    fn reset_all(&mut self) {
        // White balance goes back to what the camera recorded for this file (5500 K with no file).
        let kelvin = self.loaded.as_ref().map_or(KELVIN_DEFAULT, |l| l.color.as_shot_kelvin);
        self.adjust = Adjust { kelvin, ..Adjust::default() };
        self.profile = self.default_profile;
        self.sharpen = settings::SHARPEN_DEFAULT;
        self.tint = 0.0;
        self.presence = [0.0; 3];
        self.shadow_fade = settings::SHADOW_FADE_DEFAULT;
        self.denoise_amount = settings::DENOISE_AMOUNT_DEFAULT;
        self.look = None;
        self.curve = tone::identity_curve();
        self.regions = [0.0; 4];
        self.hsl = [[0.0; 8]; 3];
        self.mono = false;
        self.mono_mix = [0.0; 8];
        self.spots.clear();
        self.spot_selected = None;
        self.remove.clear();
        self.masks.clear();
        self.mask_selected = None;
        self.mask_paint = None;
        self.mask_areas.reset();
        self.transform = transform::DEFAULT;
        self.guides.clear();
        self.upright_note = None;
        self.lens = lens::LensSettings::default();
        self.reset_crop();
    }

    /// The bar across the top of the window: panel toggle, app name, what is open, and
    /// which graphics backend is in use.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        freeze::step("top bar");
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some(icon) = &self.icon {
                ui.add(egui::Image::new(icon).fit_to_exact_size(egui::vec2(18.0, 18.0)));
            }
            ui.label(egui::RichText::new("Develop").font(theme::bold(13.5)).color(theme::TEXT_BRIGHT));

            // Telemetry pill: the open file in one line (Settings, Show photo info; key I).
            let info = prefs::flag("photo_info", true);
            if let Some(loaded) = self.loaded.as_ref().filter(|_| info) {
                let megapixels = loaded.full_size.0 as f32 * loaded.full_size.1 as f32 / 1.0e6;
                let kind = match self.input_mode {
                    0 => format!("{}-bit RAW", loaded.bits),
                    1 => format!("{}-bit Linear RAW", loaded.bits),
                    _ => format!("{}-bit {}", loaded.bits, loaded.ext.to_uppercase()),
                };
                let summary = format!(
                    "{} • {} • {megapixels:.1} MP ({}×{}) • {kind} • Decode {:.2}s",
                    loaded.name, loaded.camera, loaded.full_size.0, loaded.full_size.1, loaded.seconds
                );
                ui::pill(ui, theme::WELL, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(18)), 999.0, egui::Margin::symmetric(10.0, 3.0), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        let (dot, _) = ui.allocate_exact_size(egui::vec2(6.0, 14.0), egui::Sense::hover());
                        ui::dot(ui.painter(), dot.center(), theme::TEAL);
                        ui.label(egui::RichText::new(summary).font(theme::mono(11.5)).color(theme::TEXT));
                    });
                });
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Settings (Ctrl+, or Cmd+,).
                let shortcut = if cfg!(target_os = "macos") { "Cmd+," } else { "Ctrl+," };
                if ui::icon_button(ui, ui::Icon::Gear, 24.0, ui::Look::ghost()).on_hover_text(format!("Settings ({shortcut})")).clicked() {
                    self.toggle_settings();
                }
                // Which graphics API the picture is being drawn with.
                let backend = match self.render_state.adapter.get_info().backend {
                    wgpu::Backend::Metal => "Metal",
                    wgpu::Backend::Dx12 => "DX12",
                    wgpu::Backend::Vulkan => "Vulkan",
                    wgpu::Backend::Gl => "OpenGL",
                    wgpu::Backend::BrowserWebGpu => "WebGPU",
                    _ => "GPU",
                };
                if info {
                    ui::pill(ui, theme::SELECTED, egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.45)), 5.0, egui::Margin::symmetric(8.0, 2.0), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let (dot, _) = ui.allocate_exact_size(egui::vec2(6.0, 14.0), egui::Sense::hover());
                            ui::dot(ui.painter(), dot.center(), theme::TEAL);
                            ui.label(egui::RichText::new(format!("{backend} Active")).font(theme::mono(11.5)).color(theme::TEAL));
                        });
                    });
                }
                // Sharing in the background: click for the details.
                if let Some((text, _)) = self.sharing_text() {
                    let color = theme::TEAL;
                    let mut open = false;
                    ui::pill(ui, theme::tint(color, 0.10), egui::Stroke::new(1.0_f32, theme::tint(color, 0.45)), 5.0, egui::Margin::symmetric(8.0, 2.0), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add(egui::Spinner::new().size(11.0).color(color));
                            ui.label(egui::RichText::new(text).font(theme::mono(11.5)).color(color));
                            if ui.add(egui::Button::new(egui::RichText::new("Details").font(theme::bold(11.5)).color(color)).frame(false)).on_hover_text("What sharing does, and how far it has got").clicked() {
                                open = true;
                            }
                        });
                    });
                    if open {
                        self.sharing_open = true;
                    }
                }
                // Quick rating folded into the top bar while it looks: click to see it again.
                if let Some((text, finished)) = self.quick.as_ref().and_then(|q| q.top_bar()) {
                    let color = if finished { theme::ACCENT } else { theme::TEAL };
                    let mut open = false;
                    ui::pill(ui, theme::tint(color, 0.10), egui::Stroke::new(1.0_f32, theme::tint(color, 0.45)), 5.0, egui::Margin::symmetric(8.0, 2.0), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if !finished {
                                ui.add(egui::Spinner::new().size(11.0).color(color));
                            }
                            ui.label(egui::RichText::new(text).font(theme::mono(11.5)).color(color));
                            let word = if finished { "Show" } else { "Open" };
                            if ui.add(egui::Button::new(egui::RichText::new(word).font(theme::bold(11.5)).color(color)).frame(false)).on_hover_text("Show the Quick rating window: the checks, the counts, Add the stars or Cancel").clicked() {
                                open = true;
                            }
                        });
                    });
                    if open {
                        if let Some(q) = &mut self.quick {
                            q.folded = false;
                        }
                    }
                }
                // Faces being read in the background: visible from any tab; click to see them.
                if let Some((read, total, _)) = self.library.reading() {
                    let moving = library::PAUSED.load(std::sync::atomic::Ordering::Relaxed);
                    let paused = library::user_paused();
                    let text = if paused {
                        format!("Finding faces paused  {read} of {total}")
                    } else if moving {
                        format!("Finding faces paused while moving  {read} of {total}")
                    } else {
                        format!("Finding faces  {read} of {total}")
                    };
                    let mut toggle = false;
                    ui::pill(ui, theme::tint(theme::ACCENT, 0.10), egui::Stroke::new(1.0_f32, theme::tint(theme::ACCENT, 0.45)), 5.0, egui::Margin::symmetric(8.0, 2.0), |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if !paused && !moving {
                                ui.add(egui::Spinner::new().size(11.0).color(theme::ACCENT));
                            }
                            ui.label(egui::RichText::new(text).font(theme::mono(11.5)).color(theme::ACCENT));
                            let (word, tip) = if paused {
                                ("Resume", "Carry on finding faces and reading what is in the photos")
                            } else {
                                ("Pause", "Stop finding faces for now; what is done is kept. Stays paused until you resume it, also after closing Develop.")
                            };
                            if ui.add(egui::Button::new(egui::RichText::new(word).font(theme::bold(11.5)).color(theme::ACCENT)).frame(false)).on_hover_text(tip).clicked() {
                                toggle = true;
                            }
                        });
                    });
                    if toggle {
                        library::set_user_paused(!paused);
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                } else if info && prefs::hint_wanted() && ui.available_width() > 330.0 {
                    ui.label(ui::dim("Double-click label to reset • Drag canvas to pan", 11.5));
                }
            });
        });
    }

    /// Right pane, pinned at the top: what is open, Reset All, then View and the scopes.
    fn pane_top(&mut self, ui: &mut egui::Ui) {
        freeze::step("pane top");
        ui.spacing_mut().item_spacing.y = 3.0;
        let fold = self.pane.fold;
        // In a very short window the lines about the photo make room for the sliders.
        let info = fold < pane::Fold::Moved;
        // The file name, with the whole width of the pane.
        ui.horizontal(|ui| {
            ui.set_height(24.0);
            if let Some((name, _)) = &self.loading {
                ui.spinner();
                let text = match denoise::progress() {
                    Some((done, total)) => format!("Denoising {name}… {done} of {total}"),
                    None => format!("Opening {name}…"),
                };
                ui.add(egui::Label::new(egui::RichText::new(text).color(theme::TEXT)).truncate(true));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            } else if let Some(loaded) = &self.loaded {
                let room = (ui.available_width() - 44.0).max(40.0);
                ui.allocate_ui_with_layout(egui::vec2(room, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&loaded.name).font(theme::bold(14.0)).color(theme::TEXT_BRIGHT)).truncate(true))
                        .on_hover_text(loaded.path.display().to_string());
                });
                ui::badge(ui, &loaded.ext, theme::ACCENT);
            } else {
                ui.label(egui::RichText::new("No file open").color(theme::FADED));
            }
        });
        if self.loading.is_none() && info {
            if let Some(loaded) = &self.loaded {
                if let Some(taken) = &loaded.taken {
                    ui.add(egui::Label::new(egui::RichText::new(format!("Taken {taken}")).font(theme::font(12.0)).color(theme::TEXT)).truncate(true))
                        .on_hover_text("When the photo was taken, from the camera");
                }
                // The camera's temperature only when the file states it.
                let kelvin = if loaded.color.kelvin_stated { format!(" • {:.0} K", loaded.color.as_shot_kelvin) } else { String::new() };
                let line = format!("{} • {}×{}{kelvin}", loaded.camera, loaded.full_size.0, loaded.full_size.1);
                ui.add(egui::Label::new(egui::RichText::new(line).font(theme::font(11.5)).color(theme::TEXT_HEADER)).truncate(true))
                    .on_hover_text(&loaded.info);
            }
        }
        // Undo and Redo on the left, Reset All on the right.
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.set_height(24.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            let (redo_key, undo_key) = if cfg!(target_os = "macos") { ("Shift+Cmd+Z", "Cmd+Z") } else { ("Ctrl+Shift+Z or Ctrl+Y", "Ctrl+Z") };
            let can_undo = self.can_undo();
            if ui.add_enabled_ui(can_undo, |ui| ui::button(ui, "Undo", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(12.0), None)).inner
                .on_hover_text(format!("Undo the last change on this photo ({undo_key})"))
                .clicked()
            {
                self.step_history(true);
            }
            let can_redo = self.can_redo();
            if ui.add_enabled_ui(can_redo, |ui| ui::button(ui, "Redo", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(12.0), None)).inner
                .on_hover_text(format!("Redo the last change undone on this photo ({redo_key})"))
                .clicked()
            {
                self.step_history(false);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::button(ui, "Reset All", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(12.0), None)
                    .on_hover_text("All sliders, crop and sharpening back to their defaults")
                    .clicked()
                {
                    self.reset_all();
                }
            });
        });
        if let (Some((photo, at)), Some(loaded)) = (&self.outside_note, &self.loaded) {
            if *photo == loaded.path && at.elapsed() < OUTSIDE_NOTE_TIME {
                ui.add(egui::Label::new(egui::RichText::new("Edited by another program. Undo reverts.").font(theme::font(11.5)).color(theme::TEAL)).truncate(true))
                    .on_hover_text("Another program saved new settings for this photo: an AI assistant using Develop's tools, or another copy of Develop.");
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.add_space(5.0);
        ui::hairline(ui);

        // In a short window the vectorscope folds first, then View; in a very short one both
        // are at the end of the scrolling part instead (see pane.rs).
        if fold < pane::Fold::Moved {
            self.view_section(ui, fold >= pane::Fold::View);
        }
        let height = self.pane.histogram;
        ui::section(ui, "Histogram", true, "Red, green and blue; white where all three overlap, the mixed color where two do", |ui| {
            self.scope(ui, scopes::Kind::Histogram, height);
        });
        if fold < pane::Fold::Moved {
            self.vectorscope_section(ui, fold >= pane::Fold::Vectorscope);
        }
    }

    /// The "View" section: zoom and rotation. With `folded`, closed for want of height until
    /// it is clicked, which changes nothing in what is remembered.
    fn view_section(&mut self, ui: &mut egui::Ui, folded: bool) {
        let open = if folded { self.pane.opened[0] } else { ui::section_open("View") };
        if ui::section_header(ui, "View", open, "Scroll to zoom, drag to pan, double-click for 100% / fit", |ui| self.view_buttons(ui)) {
            if folded {
                self.pane.opened[0] = !open;
            } else {
                ui::set_section_open("View", !open);
            }
        }
    }

    /// The "Vectorscope" section, folded as in `view_section`.
    fn vectorscope_section(&mut self, ui: &mut egui::Ui, folded: bool) {
        let open = if folded { self.pane.opened[1] } else { ui::section_open("Vectorscope") };
        let hint = "Color by hue (angle) and strength (distance from the center); the amber line is skin tone";
        if ui::section_header(ui, "Vectorscope", open, hint, |ui| self.scope(ui, scopes::Kind::Vectorscope, 116.0)) {
            if folded {
                self.pane.opened[1] = !open;
            } else {
                ui::set_section_open("Vectorscope", !open);
            }
        }
    }

    fn view_buttons(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            for (label, mode) in [("Fit", None), ("100%", Some(1.0_f32)), ("200%", Some(2.0_f32))] {
                let active = match (self.zoom, mode) {
                    (None, None) => true,
                    (Some(zoom), Some(mode)) => (zoom - mode).abs() < 0.005,
                    _ => false,
                };
                let look = if active { ui::Look::teal() } else { ui::Look::bordered() };
                if ui::button(ui, label, egui::vec2(50.0, 26.0), look, theme::font(12.0), None).clicked() {
                    self.zoom = mode;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::icon_button(ui, ui::Icon::RotateCw, 26.0, ui::Look::bordered()).on_hover_text("Rotate right").clicked() {
                    self.quarter_turns = (self.quarter_turns + 1) % 4;
                    self.zoom = None;
                }
                if ui::icon_button(ui, ui::Icon::RotateCcw, 26.0, ui::Look::bordered()).on_hover_text("Rotate left").clicked() {
                    self.quarter_turns = (self.quarter_turns + 3) % 4;
                    self.zoom = None;
                }
            });
        });
    }

    /// One of the scopes: a dark well drawn into by the GPU from the counted bins.
    fn scope(&mut self, ui: &mut egui::Ui, kind: scopes::Kind, height: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
        ui.painter().rect_filled(rect, 4.0, theme::WELL);
        if self.loaded.is_none() {
            return;
        }
        let inner = rect.shrink(1.0);
        let renderer = self.render_state.renderer.read();
        if let Some(scopes) = renderer.callback_resources.get::<scopes::Scopes>() {
            scopes.set_shape(&self.render_state.queue, kind, inner.width() / inner.height().max(1.0));
        }
        drop(renderer);
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(inner, scopes::ScopeCallback(kind)));
        if kind == scopes::Kind::Vectorscope {
            // Names of the colour targets, beside the ticks the shader draws.
            let half = inner.height() * 0.5;
            for (name, cb, cr) in scopes::TARGETS {
                let p = egui::vec2(cb, -cr) * (scopes::RING / scopes::RING_CHROMA);
                let at = inner.center() + p * half * 1.22;
                ui.painter().text(at, egui::Align2::CENTER_CENTER, name, theme::font(8.5), theme::FADED);
            }
        }
    }

    /// Give the scopes the open picture as it currently looks (whole crop, display-encoded)
    /// and ask for a recount. Called every frame the picture is drawn.
    fn feed_scopes(&self) {
        freeze::step("feed scopes");
        let Some(loaded) = &self.loaded else { return };
        let c = self.crop_region();
        self.sync_heal();
        let uniforms = self.uniforms(loaded, [c[2], c[3], c[0] + 0.5 * c[2], c[1] + 0.5 * c[3]], true);
        let renderer = self.render_state.renderer.read();
        if let (Some(image), Some(scopes)) = (renderer.callback_resources.get::<ImageRenderer>(), renderer.callback_resources.get::<scopes::Scopes>()) {
            image.write_scope_uniforms(&self.render_state.queue, &uniforms);
            scopes.request();
        }
    }

    /// Right pane, scrolling middle: the editing sections.
    /// The Library list under the folder tree: folders searched by the filmstrip's Library
    /// scope. Returns a folder clicked to open.
    fn library_panel(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        freeze::step("library panel");
        let mut open = None;
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.set_height(24.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::icon_button(ui, ui::Icon::Refresh, 22.0, ui::Look::ghost()).on_hover_text("Index the library again").clicked() {
                    self.library.reindex(&ctx);
                }
                if ui::button(ui, "+ Add", egui::vec2(0.0, 22.0), ui::Look::ghost(), theme::font(11.5), None).on_hover_text("Add a folder (and its subfolders) to the library").clicked() {
                    if let Some(folder) = rfd::FileDialog::new().set_title("Add a folder to the library").pick_folder() {
                        self.library.add_folder(folder, &ctx);
                    }
                }
            });
        });
        let mut remove = None;
        if self.library.folders().is_empty() {
            ui.label(ui::dim("Add folders to search them all at once.", 11.5));
        }
        for f in self.library.folders().to_vec() {
            let name = f.file_name().map_or_else(|| f.display().to_string(), |n| n.to_string_lossy().into_owned());
            let shared = self.library.is_shared(&f);
            let stopped_here = self.library.stopped_here(&f);
            let mut share_clicked = false;
            let row = egui::Frame::none()
                .fill(theme::WELL)
                .stroke(theme::hairline())
                .rounding(6.0)
                .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                .show(ui, |ui| {
                    let row = ui
                        .horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if shared {
                                    ui::button(ui, "Shared \u{2713}", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(11.0), None)
                                        .on_hover_text("Shared with the other computers that have this folder in their library. Right-click the name to stop sharing.");
                                } else if !stopped_here {
                                    share_clicked = ui::button(ui, "Share", egui::vec2(0.0, 22.0), ui::Look::teal(), theme::font(11.0), None)
                                        .on_hover_text("Use the same people, names, keywords and search on your other computers")
                                        .clicked();
                                }
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.add(egui::Label::new(egui::RichText::new(name).font(theme::bold(12.0)).color(theme::TEXT_BRIGHT)).sense(egui::Sense::click()).truncate(true))
                                })
                                .inner
                            })
                            .inner
                        })
                        .inner;
                    let status = if shared {
                        egui::RichText::new("Shared with your other computers").color(theme::TEAL)
                    } else if stopped_here {
                        egui::RichText::new("Not shared on this computer").color(theme::TEXT_HEADER)
                    } else {
                        egui::RichText::new("Not shared").color(theme::TEXT_HEADER)
                    };
                    ui.label(status.font(theme::font(10.5)));
                    row
                })
                .inner
                .on_hover_text(f.display().to_string());
            ui.add_space(4.0);
            if share_clicked {
                self.share_ask = Some(f.clone());
            }
            if row.clicked() {
                open = Some(f.clone());
            }
            row.context_menu(|ui| {
                if stopped_here {
                    if ui.button("Use the shared library again").on_hover_text("Go back to the people, names and search shared by the other computers").clicked() {
                        let all = self.library.shared_with(&f, true);
                        self.library.share_again(&all);
                        ui.close_menu();
                    }
                } else if !shared && ui.button("Share this library…").on_hover_text("Use the same people, names and search on other computers (another PC, a Mac) that add this folder to their library").clicked() {
                    self.share_ask = Some(f.clone());
                    ui.close_menu();
                }
                if shared && ui.button("Stop sharing…").clicked() {
                    self.unshare_ask = Some(f.clone());
                    ui.close_menu();
                }
                if ui.button("Remove from Library").clicked() {
                    remove = Some(f.clone());
                    ui.close_menu();
                }
            });
        }
        if let Some(f) = remove {
            self.library.remove_folder(&f, &ctx);
        }
        let (indexing, seen, found, count) = self.library.status();
        if indexing {
            let text = match self.library.reading() {
                Some(_) => "Reading new photos (progress above)".to_owned(),
                None => format!("Checking the library… {seen} of {found}"),
            };
            ui.label(ui::dim(&text, 11.0));
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        } else if !self.library.folders().is_empty() {
            ui.label(ui::dim(&format!("{count} photo{} indexed", if count == 1 { "" } else { "s" }), 11.0));
        }
        ui.add_space(4.0);
        self.uploads_panel(ui);
        open
    }

    /// Uploads to Develop server, under the library: how a send is doing, the filing, and
    /// connecting this computer to a server.
    fn uploads_panel(&mut self, ui: &mut egui::Ui) {
        let p = uploads::progress();
        let joined = uploads::joined_server();
        let paired = uploads::paired();
        if joined.is_none() && paired.is_none() {
            ui.horizontal(|ui| {
                ui.label(ui::dim("Develop server: not connected", 11.0));
                if ui::button(ui, "Connect…", egui::vec2(0.0, 20.0), ui::Look::ghost(), theme::font(11.0), None)
                    .on_hover_text("Send photos to Develop server on your file server: type a code from the server's page")
                    .clicked()
                {
                    self.connect_ask = Some((String::new(), String::new(), String::new()));
                }
            });
            return;
        }
        ui.label(egui::RichText::new("Uploads to the server").font(theme::font(11.5)).color(theme::TEXT));
        ui.horizontal(|ui| {
            {
                if ui::button(ui, "Connect…", egui::vec2(0.0, 20.0), ui::Look::ghost(), theme::font(11.0), None).on_hover_text("Connect with a code from the server's page, and set its address for away from home").clicked() {
                    let (server, away) = paired.clone().unwrap_or_else(|| (joined.clone().unwrap_or_default(), String::new()));
                    self.connect_ask = Some((server, String::new(), away));
                }
                if ui::button(ui, "Filing…", egui::vec2(0.0, 20.0), ui::Look::ghost(), theme::font(11.0), None).on_hover_text("How photos sent to the server are filed into folders").clicked() {
                    uploads::refresh_rules();
                    self.filing_wait = true;
                }
            }
        });
        if p.running {
            ui.add(egui::ProgressBar::new(p.done as f32 / p.total.max(1) as f32).desired_height(6.0).fill(theme::TEAL));
            ui.label(ui::dim(&format!("Sending {} of {}", (p.done + 1).min(p.total), p.total), 11.0));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        } else if p.total > 0 {
            let mut parts = vec![format!("{} sent", p.saved)];
            if p.already > 0 {
                parts.push(format!("{} there already", p.already));
            }
            if p.skipped > 0 {
                parts.push(format!("{} skipped (no date)", p.skipped));
            }
            if p.failed > 0 {
                parts.push(format!("{} not sent", p.failed));
            }
            ui.label(ui::dim(&parts.join("  •  "), 11.0));
        }
        if let Some(problem) = p.problem.or_else(uploads::note) {
            ui.label(egui::RichText::new(problem).font(theme::font(11.0)).color(theme::ACCENT));
        }
    }

    /// Quick rating's window, and the bar with Undo after stars were added.
    fn toggle_settings(&mut self) {
        self.settings_win = match self.settings_win {
            Some(_) => None,
            None => Some(settings_window::Window::new()),
        };
    }

    fn quick_windows(&mut self, ctx: &egui::Context) {
        quick::remote_frame(&mut self.store, ctx);
        if background::changed_without_window() {
            self.outside.extend(background::changed_photos());
            self.filmstrip.refresh();
        }
        if let Some(window) = &mut self.quick {
            match window.show(ctx, &mut self.quick_choices, &self.store) {
                Some(quick::Asked::Close) => self.quick = None,
                Some(quick::Asked::Add(add)) => {
                    let run: Vec<(PathBuf, Vec<String>, u8)> = add
                        .into_iter()
                        .map(|(photo, checks)| {
                            let added = self.store.add_quick_star(&photo, &checks);
                            (photo, checks, added)
                        })
                        .collect();
                    self.quick = None;
                    self.quick_undo = Some((run, std::time::Instant::now()));
                }
                None => {}
            }
        }
        if let Some((run, when)) = &self.quick_undo {
            const SHOWN: std::time::Duration = std::time::Duration::from_secs(20);
            if when.elapsed() > SHOWN {
                self.quick_undo = None;
                return;
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
            let stars: usize = run.iter().map(|r| r.2 as usize).sum();
            let text = match stars {
                1 => "Quick rating added 1 star".to_owned(),
                n => format!("Quick rating added {n} stars"),
            };
            let (mut undo, mut close) = (false, false);
            egui::Area::new(egui::Id::new("quick-undo")).anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -24.0)).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("★").color(theme::TEAL));
                        ui.label(text);
                        undo = ui::button(ui, "Undo", egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(12.0), None).clicked();
                        close = ui::button(ui, "×", egui::vec2(22.0, 22.0), ui::Look::ghost(), theme::font(12.0), None).clicked();
                    });
                });
            });
            if undo {
                if let Some((run, _)) = self.quick_undo.take() {
                    for (photo, checks, added) in run {
                        self.store.undo_quick_star(&photo, &checks, added);
                    }
                }
            } else if close {
                self.quick_undo = None;
            }
        }
    }

    /// The dialogs for uploads: send, connect, and filing.
    fn upload_windows(&mut self, ctx: &egui::Context) {
        if let Some((photos, mut name)) = self.send_ask.clone() {
            let rules = uploads::rules();
            let (mut send, mut cancel) = (false, false);
            let title = if photos.len() == 1 { "Send to the server".to_owned() } else { format!("Send {} photos to the server", photos.len()) };
            egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_max_width(460.0);
                match &rules {
                    None => {
                        ui.label(uploads::note().unwrap_or_else(|| "Asking the server…".to_owned()));
                        ctx.request_repaint_after(std::time::Duration::from_millis(300));
                    }
                    Some(r) if r.folder.is_none() => {
                        ui.label("The server has no upload folder yet. Choose one on the server's page, under Uploads, then try again.");
                    }
                    Some(r) if !r.writable => {
                        ui.label("The server can't write to its upload folder. Its page, under Uploads, says how to let it add photos there.");
                    }
                    Some(r) => {
                        let on_server = photos.iter().filter(|p| uploads::on_server(p)).count();
                        if on_server == photos.len() {
                            ui.label("These photos are on the server already: their folder is in the library there.");
                        } else {
                            ui.label("Copies go to the server. Your photos here stay as they are, and nothing on the server is replaced.");
                            if on_server > 0 {
                                ui.label(ui::dim(&format!("{on_server} of them are on the server already and are left out."), 11.5));
                            }
                            if r.pattern.as_deref().is_some_and(|p| p.contains("{name}")) {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label("Name for this batch");
                                    ui.add(egui::TextEdit::singleline(&mut name).hint_text("for example Beach trip").desired_width(200.0));
                                });
                            }
                            if let Some(first) = photos.iter().find(|p| !uploads::on_server(p)) {
                                ui.add_space(6.0);
                                let shown = match uploads::preview(&name, first) {
                                    Some(path) => path,
                                    None => {
                                        uploads::ask_preview(&name, first);
                                        ctx.request_repaint_after(std::time::Duration::from_millis(300));
                                        "…".to_owned()
                                    }
                                };
                                ui.label(ui::dim(&format!("For example: {shown}"), 11.5));
                            }
                        }
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let ready = rules.as_ref().is_some_and(|r| r.folder.is_some() && r.writable) && photos.iter().any(|p| !uploads::on_server(p));
                    if ready {
                        send = ui::button(ui, "Send", egui::vec2(90.0, 28.0), ui::Look::primary(), theme::font(12.5), None).clicked();
                    }
                    cancel = ui::button(ui, if ready { "Cancel" } else { "Close" }, egui::vec2(90.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked();
                });
            });
            if send {
                uploads::send(photos.into_iter().filter(|p| !uploads::on_server(p)).collect(), name);
                self.send_ask = None;
            } else if cancel {
                self.send_ask = None;
            } else if let Some(ask) = &mut self.send_ask {
                ask.1 = name;
            }
        }
        if let Some((mut server, mut code, mut away)) = self.connect_ask.clone() {
            let (mut connect, mut close, mut forget) = (false, false, false);
            egui::Window::new("Connect to Develop server").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_max_width(470.0);
                ui.label("On the server's page (open its address in a browser), press \u{201c}Make a code\u{201d} under Phones and type the code here.");
                ui.add_space(8.0);
                egui::Grid::new("connect").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("Server address");
                    ui.add(egui::TextEdit::singleline(&mut server).hint_text("the address you open its page at").desired_width(240.0));
                    ui.end_row();
                    ui.label("Code");
                    ui.add(egui::TextEdit::singleline(&mut code).desired_width(120.0));
                    ui.end_row();
                    ui.label("Away from home");
                    ui.add(egui::TextEdit::singleline(&mut away).hint_text("optional").desired_width(240.0));
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.label(ui::dim("With a VPN into your home network (the one in your router, for example), leave \u{201c}Away from home\u{201d} empty: the server address above works through it. No VPN? The easiest free way is Tailscale: turn it on on the server's page, install it on this computer with the same account, then type the address shown there.", 11.0));
                if let Some(note) = uploads::note() {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(note).font(theme::font(11.0)).color(theme::ACCENT));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    connect = ui::button(ui, "Connect", egui::vec2(90.0, 28.0), ui::Look::primary(), theme::font(12.5), None).clicked();
                    close = ui::button(ui, "Close", egui::vec2(90.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked();
                    if uploads::paired().is_some() {
                        forget = ui::button(ui, "Disconnect", egui::vec2(0.0, 28.0), ui::Look::ghost(), theme::font(12.0), None).on_hover_text("Forget the code-based connection on this computer").clicked();
                    }
                });
            });
            if connect && !server.trim().is_empty() && !code.trim().is_empty() {
                uploads::pair(&uploads::address(&server), &code, &uploads::address(&away));
                self.connect_ask = None;
            } else if close {
                self.connect_ask = None;
            } else if forget {
                uploads::unpair();
                self.connect_ask = None;
            } else if let Some(ask) = &mut self.connect_ask {
                *ask = (server, code, away);
            }
        }
        if self.filing_wait {
            if let Some(r) = uploads::rules() {
                self.filing_wait = false;
                self.filing_ask = Some((r.pattern.unwrap_or_default(), r.no_date_folder, r.own));
            } else {
                egui::Window::new("Filing photos sent to the server").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                    ui.set_max_width(470.0);
                    ui.label(uploads::note().unwrap_or_else(|| "Asking the server…".to_owned()));
                    ui.add_space(10.0);
                    if ui::button(ui, "Close", egui::vec2(90.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked() {
                        self.filing_wait = false;
                    }
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(300));
            }
        }
        if let Some((mut pattern, mut no_date, mut own)) = self.filing_ask.clone() {
            let (mut save, mut close) = (false, false);
            egui::Window::new("Filing photos sent to the server").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_max_width(470.0);
                let folder = uploads::rules().and_then(|r| r.folder).unwrap_or_else(|| "the upload folder (choose it on the server's page)".to_owned());
                let library = uploads::rules().is_some_and(|r| r.library);
                let (into, same) = (if library { format!("your library, {folder}") } else { folder }, if own.is_some() { "" } else { " Your phone uses the same filing." });
                ui.label(format!("Photos go into {into}, in folders made from each photo's capture date.{same}"));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    for (label, value) in [("No folders", ""), ("Year", "{year}"), ("Year / month", "{year}/{month}"), ("Year / month / day", "{year}/{month}/{day}"), ("Year / month / name", "{year}/{month}/{name}")] {
                        if ui.selectable_label(pattern == value, label).clicked() {
                            pattern = value.to_owned();
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Folders");
                    ui.add(egui::TextEdit::singleline(&mut pattern).hint_text("straight into that folder").desired_width(260.0));
                });
                ui.label(ui::dim("Use {year}, {month}, {day} and {name} (the name you give each batch), with your own folder names between slashes.", 11.0));
                if let Some(own) = &mut own {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label("This filing is for");
                        ui.radio_value(own, false, "Everyone").on_hover_text("Every phone and computer that has no filing of its own");
                        ui.radio_value(own, true, "Only this computer");
                    });
                }
                ui.add_space(8.0);
                let mut into = no_date.is_some();
                ui.horizontal(|ui| {
                    ui.label("Photos with no date");
                    ui.radio_value(&mut into, false, "Don't send them");
                    ui.radio_value(&mut into, true, "Put them in");
                    if into {
                        let mut f = no_date.clone().unwrap_or_else(|| "No date".to_owned());
                        ui.add(egui::TextEdit::singleline(&mut f).desired_width(110.0));
                        no_date = Some(f);
                    } else {
                        no_date = None;
                    }
                });
                if let Some(note) = uploads::note() {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(note).font(theme::font(11.0)).color(theme::ACCENT));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    save = ui::button(ui, "Save", egui::vec2(90.0, 28.0), ui::Look::primary(), theme::font(12.5), None).clicked();
                    close = ui::button(ui, "Cancel", egui::vec2(90.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked();
                });
            });
            if save {
                let pattern = Some(pattern.trim().to_owned()).filter(|p| !p.is_empty());
                uploads::save_rules(pattern, no_date.map(|f| f.trim().to_owned()).filter(|f| !f.is_empty()), own);
                self.filing_ask = None;
            } else if close {
                self.filing_ask = None;
            } else {
                self.filing_ask = Some((pattern, no_date, own));
            }
        }
    }

    /// The Faces & Metadata panel: the open photo's keywords, people and suggestions; the people
    /// found across the library; the library's folders. Returns a library folder clicked.
    fn faces_metadata_panel(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        freeze::step("faces metadata panel");
        if self.sharing.is_some() {
            ui.add_space(12.0);
            ui.label(egui::RichText::new("Sharing the library").font(theme::bold(13.0)).color(theme::TEXT_BRIGHT));
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Keywords, people and faces come back here when sharing is done. You can keep editing photos meanwhile.").font(theme::font(12.0)).color(theme::TEXT));
            if let Some((text, Some(f))) = self.sharing_text() {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(text).font(theme::mono(11.5)).color(theme::TEAL));
                ui.add(egui::ProgressBar::new(f));
            }
            return None;
        }
        let open = None;
        egui::ScrollArea::vertical().id_source("faces_metadata").auto_shrink([false, false]).show(ui, |ui| {
            // Which photo the EXIF and Keywords below are for.
            let targets = self.keyword_targets();
            if !targets.is_empty() {
                let which = match targets.len() {
                    1 => targets[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    n => format!("{n} photos picked"),
                };
                ui.label(egui::RichText::new(which).font(theme::bold(12.5)).color(theme::ACCENT));
                ui.add_space(6.0);
            }
            // Each part collapses and expands by clicking its title, as in the Inspector.
            ui::section(ui, "EXIF", true, "How the photo was taken, as the camera recorded it", |ui| self.exif_panel(ui));
            ui::section(ui, "Keywords", true, "Words to find photos by: type and press Enter to add (commas for several), click × to remove one. With several photos selected, changes apply to all of them.", |ui| self.keywords_panel(ui));
            ui.add_space(6.0);
            if let Some((read, total, left)) = self.library.reading() {
                let paused = library::user_paused();
                ui.horizontal(|ui| {
                    let title = if paused { "Finding faces: paused" } else { "Finding faces and reading content" };
                    ui.label(egui::RichText::new(title).font(theme::font(12.0)).color(theme::TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let word = if paused { "Resume" } else { "Pause" };
                        if ui::button(ui, word, egui::vec2(64.0, 20.0), ui::Look::bordered(), theme::font(11.5), None)
                            .on_hover_text("Finding faces can take a long time on a big library. Paused, it stays paused (also after closing Develop) until you resume it; what is done is kept.")
                            .clicked()
                        {
                            library::set_user_paused(!paused);
                        }
                    });
                });
                ui.add_space(3.0);
                ui.add(egui::ProgressBar::new(read as f32 / total.max(1) as f32).desired_height(8.0).fill(if paused { theme::FADED } else { theme::TEAL }));
                ui.add_space(2.0);
                let note = if paused { format!("{read} of {total} new photos  •  paused") } else { format!("{read} of {total} new photos  •  {} left", time_left(left)) };
                ui.label(ui::dim(&note, 11.0));
                ui.add_space(8.0);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            }
            if let Some((made, edits, problem)) = self.phone_helper.as_ref().and_then(|h| h.status.lock().ok().filter(|st| st.server).map(|st| (st.made, st.phone_edits, st.problem.clone()))) {
                let paused = phone_helper::user_paused();
                ui.horizontal(|ui| {
                    let title = if paused { "Phone copies: paused" } else { "Helping make phone copies" };
                    ui.label(egui::RichText::new(title).font(theme::font(12.0)).color(theme::TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let word = if paused { "Resume" } else { "Pause" };
                        if ui::button(ui, word, egui::vec2(64.0, 20.0), ui::Look::bordered(), theme::font(11.5), None)
                            .on_hover_text("Your file server runs Develop server, which makes copies of your raws for Develop on your phone. While you are not busy in Develop, this computer helps it, which is much faster. Paused, it stays paused (also after closing Develop) until you resume it.")
                            .clicked()
                        {
                            phone_helper::set_user_paused(!paused);
                        }
                    });
                });
                ui.add_space(2.0);
                let edits = if edits > 0 { format!("  •  {edits} phone edits received") } else { String::new() };
                let note = match problem {
                    Some(p) if !paused => format!("{made} made this session{edits}  •  {p}"),
                    _ => format!("{made} made this session{edits}"),
                };
                ui.label(ui::dim(&note, 11.0));
                ui.add_space(8.0);
            }
            ui::section(ui, "People", true, "Faces found across the library, grouped into people: click one to see and name them", |ui| {
                if freeze::lock(&self.library.people, "the people data").map(|p| p.list_is_empty()).unwrap_or(true) {
                    ui.label(ui::dim("Faces found in the library's photos are grouped here, for you to name.", 11.5));
                } else {
                    self.people_list(ui);
                }
            });
        });
        open
    }

    /// The EXIF section: the camera's record of how the photo was taken, for the photo the
    /// Keywords section is showing.
    fn exif_panel(&mut self, ui: &mut egui::Ui) {
        let targets = self.keyword_targets();
        let photo = match targets.as_slice() {
            [one] => one.clone(),
            [] => {
                ui.label(ui::dim("Open or select a photo to see how it was taken.", 11.5));
                return;
            }
            _ => {
                ui.label(ui::dim("Pick one photo to see how it was taken.", 11.5));
                return;
            }
        };
        if self.exif_shown.as_ref().map(|(p, _)| p) != Some(&photo) {
            // The open photo's are read already; others are read from their metadata.
            let meta = match &self.loaded {
                Some(l) if l.path == photo && !l.photo.make.is_empty() => l.photo.clone(),
                _ => raw::photo_meta(&photo),
            };
            self.exif_shown = Some((photo.clone(), meta));
        }
        let Some((_, m)) = &self.exif_shown else { return };
        let ratio = |r: (u32, u32)| if r.1 > 0 { r.0 as f64 / r.1 as f64 } else { 0.0 };
        let trim = |v: f64, places: usize| {
            let s = format!("{v:.places$}");
            if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
        };
        let mut rows: Vec<(&str, String)> = Vec::new();
        if let Some(d) = &m.date_time_original {
            let pretty = filmstrip::taken_text_of(d).unwrap_or_else(|| d.clone());
            rows.push(("Taken", pretty));
        }
        let camera = if m.model.to_lowercase().starts_with(&m.make.to_lowercase()) { m.model.clone() } else { format!("{} {}", m.make, m.model).trim().to_owned() };
        if !camera.is_empty() {
            rows.push(("Camera", camera));
        }
        if let Some(lens) = m.lens_model.as_ref().filter(|l| !l.trim().is_empty()) {
            rows.push(("Lens", lens.trim().to_owned()));
        }
        if let Some(f) = m.focal_length.map(ratio).filter(|v| *v > 0.0) {
            rows.push(("Focal length", format!("{} mm", trim(f, 1))));
        }
        let mut exposure = Vec::new();
        if let Some(t) = m.exposure_time.filter(|t| t.0 > 0 && t.1 > 0) {
            let s = ratio(t);
            exposure.push(if s >= 0.3 { format!("{} s", trim(s, 1)) } else { format!("1/{} s", (1.0 / s).round()) });
        }
        if let Some(f) = m.fnumber.map(ratio).filter(|v| *v > 0.0) {
            exposure.push(format!("f/{}", trim(f, 1)));
        }
        if let Some(iso) = m.iso.filter(|i| *i > 0) {
            exposure.push(format!("ISO {iso}"));
        }
        if !exposure.is_empty() {
            rows.push(("Exposure", exposure.join("  ·  ")));
        }
        if let Some(b) = m.exposure_bias.filter(|b| b.1 != 0 && b.0 != 0) {
            rows.push(("Compensation", format!("{:+} EV", trim(b.0 as f64 / b.1 as f64, 1))));
        }
        if let Some(l) = self.loaded.as_ref().filter(|l| l.path == photo) {
            rows.push(("Size", format!("{} × {} ({:.1} MP)", l.full_size.0, l.full_size.1, l.full_size.0 as f32 * l.full_size.1 as f32 / 1.0e6)));
        }
        if let Ok(md) = std::fs::metadata(&photo) {
            rows.push(("File size", format!("{:.1} MB", md.len() as f64 / 1.0e6)));
        }
        if let Some(a) = m.artist.as_ref().filter(|a| !a.trim().is_empty()) {
            rows.push(("Artist", a.trim().to_owned()));
        }
        if let Some(c) = m.copyright.as_ref().filter(|c| !c.trim().is_empty()) {
            rows.push(("Copyright", c.trim().to_owned()));
        }
        let gps = m.gps.as_ref().map(|g| {
            let deg = |v: &[(u32, u32); 3]| ratio(v[0]) + ratio(v[1]) / 60.0 + ratio(v[2]) / 3600.0;
            let (lat, lon) = (deg(&g.latitude), deg(&g.longitude));
            let mut text = format!("{lat:.5}° {}, {lon:.5}° {}", g.latitude_ref, g.longitude_ref);
            if let Some((below, alt)) = g.altitude {
                text.push_str(&format!("  ·  {}{:.0} m", if below == 1 { "-" } else { "" }, ratio(alt)));
            }
            let signed = (if g.latitude_ref == "S" { -lat } else { lat }, if g.longitude_ref == "W" { -lon } else { lon });
            (text, signed)
        });
        if let Some((text, _)) = &gps {
            rows.push(("Location", text.clone()));
        }
        if rows.is_empty() {
            ui.label(ui::dim("This file has no camera details.", 11.5));
            return;
        }
        egui::Grid::new("exif_rows").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
            for (label, value) in &rows {
                ui.label(egui::RichText::new(*label).font(theme::font(11.5)).color(theme::FADED));
                ui.add(egui::Label::new(egui::RichText::new(value).font(theme::font(11.5)).color(theme::TEXT)).wrap(true)).on_hover_text(value);
                ui.end_row();
            }
        });
        if let Some((_, (lat, lon))) = gps {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui::button(ui, "Copy location", egui::vec2(0.0, 20.0), ui::Look::ghost(), theme::font(11.0), None).on_hover_text("Copy the coordinates, to paste into a map").clicked() {
                    ui.output_mut(|o| o.copied_text = format!("{lat:.6}, {lon:.6}"));
                }
            });
        }
    }

    /// The bar above the panels: Folders and Faces & Metadata choose the left panel (clicking
    /// the one showing hides it), Inspector shows or hides the right panel.
    fn view_bar(&mut self, ui: &mut egui::Ui) {
        freeze::step("view bar");
        // The whole bar, margins included, for the line along its bottom.
        let bar = ui.max_rect().expand2(egui::vec2(8.0, 0.0));
        // Where the active tabs are: the line breaks under them, so each joins the panel below.
        let gaps = std::cell::RefCell::new(Vec::<egui::Rangef>::new());
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let tab = |ui: &mut egui::Ui, text: &str, on: bool, tip: &str| -> bool {
                let font = if on { theme::bold(12.5) } else { theme::font(12.5) };
                let galley = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), theme::TEXT);
                // Full height of the bar, so the tab sits on the panels below it.
                let height = ui.available_height();
                let (rect, response) = ui.allocate_exact_size(egui::vec2(galley.size().x + 32.0, height), egui::Sense::click());
                let tab = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.top() + 4.0), rect.max);
                let top_only = egui::Rounding { nw: 6.0, ne: 6.0, sw: 0.0, se: 0.0 };
                let painter = ui.painter();
                let hovered = response.hovered();
                if on {
                    painter.rect_filled(tab, top_only, theme::PANEL);
                    gaps.borrow_mut().push(tab.x_range());
                } else if hovered {
                    painter.rect_filled(tab, top_only, egui::Color32::from_rgb(0x13, 0x15, 0x18));
                }
                let color = if on { theme::TEXT_BRIGHT } else if hovered { theme::TEXT } else { theme::TEXT_HEADER };
                painter.text(tab.center(), egui::Align2::CENTER_CENTER, text, font, color);
                response.on_hover_text(tip).clicked()
            };
            let folders = self.show_left && self.left_tab == LeftTab::Folders;
            let faces = self.show_left && self.left_tab == LeftTab::FacesMetadata;
            if tab(ui, "Folders", folders, "The folders on this computer  [") {
                self.show_left = !folders;
                self.left_tab = LeftTab::Folders;
            }
            if tab(ui, "Faces & Metadata", faces, "Keywords, people and the library, for culling and finding photos") {
                self.show_left = !faces;
                self.left_tab = LeftTab::FacesMetadata;
            }
            // A photo opened from a person's page: the way back to it (where it was scrolled to).
            if self.person_view.is_some() || self.person_return.as_ref().is_some_and(|(.., serial)| *serial != self.filmstrip.results_serial()) {
                self.person_return = None;
            }
            if let Some((id, name, _)) = self.person_return.clone() {
                ui.add_space(12.0);
                let first = name.split_whitespace().next().unwrap_or("them").to_owned();
                let back = ui::button(ui, &format!("\u{2190} Back to {first}'s photos"), egui::vec2(0.0, 22.0), ui::Look::teal(), theme::font(12.0), None).on_hover_text(format!("Back to {name}'s page, where you were")).clicked();
                if back {
                    self.person_view = Some(id);
                    self.person_return = None;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let inspector = self.show_right;
                if tab(ui, "Inspector", inspector, "The editing controls  ]") {
                    self.show_right = !inspector;
                }
            });
        });
        let mut gaps = gaps.into_inner();
        gaps.sort_by(|a, b| a.min.total_cmp(&b.min));
        // Lighter than the other dividers: the bar is already the dark tone, so a dark line
        // would vanish.
        let (y, stroke) = (bar.bottom() - 0.5, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(30)));
        let mut x = bar.left();
        for g in gaps {
            if g.min > x {
                ui.painter().hline(x..=g.min, y, stroke);
            }
            x = x.max(g.max);
        }
        if bar.right() > x {
            ui.painter().hline(x..=bar.right(), y, stroke);
        }
    }

    /// Share this library…: what it means, then do it.
    fn share_windows(&mut self, ctx: &egui::Context) {
        freeze::step("share windows");
        if let Some(folder) = self.share_ask.clone() {
            // The folder it is in, when that holds more of the library (Photos, with a folder per
            // year): sharing them together is offered first. Asked on that folder itself (in the
            // folder tree), only that.
            let in_library = self.library.folders().iter().any(|f| store::same_folder(f, &folder));
            let top = if in_library { folder.parent().map(Path::to_path_buf) } else { Some(folder.clone()) };
            let together = top.as_ref().map(|t| self.library.to_share(t)).unwrap_or_default();
            let top = top.filter(|_| !in_library || together.len() > 1);
            let (mut all, mut one, mut cancel) = (false, false, false);
            let name = store::folder_name(&folder);
            let top_name = top.as_deref().map(store::folder_name).unwrap_or_default();
            if !in_library && together.is_empty() {
                self.share_ask = None;
                self.share_result = Some((format!("The library folders in {top_name} are shared already. On the other computer, add {top_name} to the library."), true));
                return;
            }
            egui::Window::new(format!("Share \u{201c}{}\u{201d}", if top.is_some() { &top_name } else { &name })).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_max_width(480.0);
                if top.is_some() {
                    let names: Vec<String> = together.iter().map(|f| store::folder_name(f)).collect();
                    ui.label(format!("{} library folder{} in {top_name} can be shared: {}.", together.len(), if together.len() == 1 { "" } else { "s" }, names.join(", ")));
                    ui.add_space(6.0);
                    ui.label(format!("On the other computer (another PC, or a Mac, where it appears under /Volumes), add {top_name} to the library: every shared folder in it comes along, with the same people, names, keywords and search. Folders of {top_name} you add to the library later are shared too."));
                } else {
                    ui.label(format!("Other computers that add {} to their library (another PC, or a Mac, where it appears under /Volumes) will see the same people, names, keywords and search as this one.", folder.display()));
                }
                ui.add_space(6.0);
                ui.label("Changes made on one computer show on the others within seconds. Your photos and their edits don't change.");
                ui.add_space(6.0);
                ui.label(ui::dim("With a big library, getting it ready can take several minutes.", 11.5));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if top.is_some() {
                        let label = if together.len() == 1 { "Share it".to_owned() } else { format!("Share all {}", together.len()) };
                        all = ui::button(ui, &label, egui::vec2(0.0, 28.0), ui::Look::primary(), theme::font(12.5), None).clicked();
                    }
                    if in_library {
                        let (label, look) = if top.is_some() { (format!("Only {name}"), ui::Look::bordered()) } else { ("Share".to_owned(), ui::Look::primary()) };
                        one = ui::button(ui, &label, egui::vec2(0.0, 28.0), look, theme::font(12.5), None).clicked();
                    }
                    if ui::button(ui, "Cancel", egui::vec2(90.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked() {
                        cancel = true;
                    }
                });
            });
            all |= top.is_some() && std::env::var_os("DEVELOP_SHARE_NOW").is_some();
            if cancel || all || one {
                self.share_ask = None;
            }
            if all {
                self.library.share(together, top);
            } else if one {
                self.library.share(vec![folder], None);
            }
        }
        if let Some(folder) = self.unshare_ask.clone() {
            let (mut here, mut everyone, mut cancel) = (false, false, false);
            let with = self.library.shared_with(&folder, false);
            let name = if with.len() > 1 { format!("{} folders", with.len()) } else { store::folder_name(&folder) };
            egui::Window::new(format!("Stop sharing \u{201c}{name}\u{201d}")).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_max_width(470.0);
                if with.len() > 1 {
                    let names: Vec<String> = with.iter().map(|f| store::folder_name(f)).collect();
                    ui.label(format!("These are shared together, and stop together: {}.", names.join(", ")));
                    ui.add_space(6.0);
                }
                ui.label("Either way, this computer keeps a full copy of the library's people, names and search data, and continues as a library of its own. Your photos and their .dvlp files don't change.");
                ui.add_space(8.0);
                ui.label(egui::RichText::new("Stop on this computer").font(theme::bold(12.5)).color(theme::TEXT_BRIGHT));
                ui.label(ui::dim("The other computers keep sharing it. You can come back later (right-click the folder: Use the shared library again).", 11.5));
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Stop for everyone").font(theme::bold(12.5)).color(theme::TEXT_BRIGHT));
                ui.label(ui::dim("No computer uses the shared data any more. It isn't deleted: the hidden .develop folder is renamed .develop-stopped-<date>, as a backup. The other computers go back to their own copies; names given only on another computer, and faces only it has read, would need doing again there.", 11.5));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui::button(ui, "Stop on this computer", egui::vec2(0.0, 28.0), ui::Look::primary(), theme::font(12.5), None).clicked() {
                        here = true;
                    }
                    if ui::button(ui, "Stop for everyone", egui::vec2(0.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked() {
                        everyone = true;
                    }
                    if ui::button(ui, "Cancel", egui::vec2(80.0, 28.0), ui::Look::ghost(), theme::font(12.5), None).clicked() {
                        cancel = true;
                    }
                });
            });
            if cancel {
                self.unshare_ask = None;
            }
            if here || everyone {
                self.unshare_ask = None;
                self.share_result = Some(match self.library.stop_sharing(&with, everyone, ctx) {
                    Ok(text) => (text, true),
                    Err(e) => (e, false),
                });
            }
        }
        if let Some((text, ok)) = self.share_result.clone() {
            let mut close = false;
            egui::Window::new(if ok { "Library" } else { "Could not change sharing" }).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(text);
                ui.add_space(8.0);
                if ui::button(ui, "OK", egui::vec2(80.0, 26.0), ui::Look::primary(), theme::font(12.5), None).clicked() {
                    close = true;
                }
            });
            if close {
                self.share_result = None;
            }
        }
    }

    /// Move to…: ask where, then show what the move involves.
    fn ask_move(&mut self, folder: PathBuf) {
        if self.move_job.is_some() {
            self.move_result = Some(("A move is already under way; wait for it to finish.".to_owned(), false));
            return;
        }
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Some(into) = rfd::FileDialog::new().set_title(format!("Move \u{201c}{name}\u{201d} into…")).pick_folder() else { return };
        // Save edits not written yet first (this can also remove a .dvlp left with nothing in
        // it), so the list of files to move is right.
        self.store.flush(true);
        match mover::plan(&folder, &into) {
            Ok(plan) => self.move_plan = Some(plan),
            Err(e) => self.move_result = Some((e, false)),
        }
    }

    /// The move's windows: the summary to confirm, progress, and how it ended.
    fn move_windows(&mut self, ctx: &egui::Context) {
        freeze::step("move windows");
        let size = |b: u64| if b >= 1 << 30 { format!("{:.1} GB", b as f64 / (1u64 << 30) as f64) } else { format!("{:.0} MB", b as f64 / (1u64 << 20) as f64) };
        // The summary.
        if let Some(plan) = self.move_plan.clone() {
            let (mut go, mut cancel) = (false, false);
            let in_library = self.library.folders().iter().any(|f| mover::relocated(&plan.from, f, f).is_some());
            let dest_in_library = self.library.folders().iter().any(|f| mover::relocated(&plan.to, f, f).is_some());
            let short = plan.free.is_some_and(|free| free < plan.bytes);
            let mut keep_both = plan.keep_both;
            egui::Window::new("Move folder").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_max_width(460.0);
                egui::Grid::new("move_summary").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label(ui::dim("From", 12.0));
                    ui.label(plan.from.display().to_string());
                    ui.end_row();
                    ui.label(ui::dim("To", 12.0));
                    ui.label(egui::RichText::new(plan.to.display().to_string()).color(theme::TEXT_BRIGHT));
                    ui.end_row();
                    ui.label(ui::dim("Contents", 12.0));
                    ui.label(format!("{} photos, {} files in all, {}", plan.photos, plan.files.len(), size(plan.bytes)));
                    ui.end_row();
                    if let Some(free) = plan.free {
                        ui.label(ui::dim("Free there", 12.0));
                        let text = egui::RichText::new(size(free));
                        ui.label(if short { text.color(ui.visuals().error_fg_color) } else { text });
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
                ui.label(ui::dim("Every file is copied, read back and checked before the original is removed. If the move stops part-way, nothing is lost: run it again and it continues. On the same drive the folder is simply renamed.", 11.5));
                if plan.already > 0 {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(format!("{} files are already there from an earlier move: they will be checked and skipped.", plan.already)).font(theme::font(11.5)).color(theme::TEAL));
                }
                if in_library {
                    ui.add_space(4.0);
                    let text = if dest_in_library { "The library follows the folder: faces, names and search stay as they are." } else { "The library follows the folder, and its new place is added to the library." };
                    ui.label(egui::RichText::new(text).font(theme::font(11.5)).color(theme::TEAL));
                }
                if !plan.clashes.is_empty() {
                    ui.add_space(6.0);
                    let color = if keep_both { theme::TEXT } else { ui.visuals().error_fg_color };
                    ui.label(egui::RichText::new(format!("{} files with the same names but different content are already at the destination:", plan.clashes.len())).color(color));
                    for c in plan.clashes.iter().take(8) {
                        ui.label(ui::dim(&format!("  {}", c.display()), 11.5));
                    }
                    ui.add_space(4.0);
                    ui.checkbox(&mut keep_both, "Keep both: give the moved files a number (DSC01234-2.ARW)")
                        .on_hover_text("Nothing at the destination is replaced. A photo's .dvlp, JPEG and .xmp get the same number, so its edits stay with it. Renamed photos are read again for faces and content.");
                }
                if short {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("There isn't enough free space at the destination.").color(ui.visuals().error_fg_color));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let ok = (plan.clashes.is_empty() || keep_both) && !short;
                    if ui.add_enabled_ui(ok, |ui| ui::button(ui, "Move", egui::vec2(90.0, 28.0), ui::Look::primary(), theme::font(12.5), None)).inner.clicked() {
                        go = true;
                    }
                    if ui::button(ui, "Cancel", egui::vec2(90.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked() {
                        cancel = true;
                    }
                });
            });
            if let Some(p) = self.move_plan.as_mut() {
                p.keep_both = keep_both;
            }
            let mut plan = plan;
            plan.keep_both = keep_both;
            if cancel {
                self.move_plan = None;
            }
            // DEVELOP_MOVE_NOW: go straight into the move (screenshots of its progress).
            go |= std::env::var_os("DEVELOP_MOVE_NOW").is_some();
            if go {
                self.move_plan = None;
                // Save any edit not written yet, and let go of the folder (its change watcher, the
                // filmstrip) so it can be renamed.
                self.store.flush(true);
                if self.filmstrip.dir().is_some_and(|d| mover::relocated(d, &plan.from, &plan.from).is_some()) {
                    self.filmstrip.set_folder(plan.from.parent());
                }
                self.folder_watch = None;
                self.move_progress = (0, plan.bytes, String::new());
                self.move_check = Some((0, plan.files.len()));
                // Finding faces waits while a move runs: both read the same photos, and the move
                // goes faster alone.
                library::PAUSED.store(true, std::sync::atomic::Ordering::Relaxed);
                self.move_job = Some(mover::start(plan, ctx));
            }
        }
        // Progress, and the end.
        let mut finished = None;
        if let Some(job) = &self.move_job {
            while let Ok(p) = job.rx.try_recv() {
                match p {
                    mover::Progress::Checking(n, all) => self.move_check = Some((n, all)),
                    mover::Progress::Copying(done, all, file) => {
                        self.move_check = None;
                        self.move_progress = (done, all, file);
                    }
                    mover::Progress::Removing => self.move_progress.2 = "Removing the originals…".to_owned(),
                    other => finished = Some(other),
                }
            }
            let mut stop = false;
            let (done, all, file) = &self.move_progress;
            let check = self.move_check;
            let title = format!("Moving \u{201c}{}\u{201d}", job.plan.from.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
            egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(format!("To {}", job.plan.to.display()));
                ui.add_space(6.0);
                // The numbers sit beside the bar, not inside it: a thin bar has no room for text.
                let (fraction, numbers) = match check {
                    // First, what is already there (a folder of that name may exist).
                    Some((n, files)) => (n as f32 / files.max(1) as f32, format!("Checking what is already there: {n} of {files} files")),
                    None => (*done as f32 / (*all).max(1) as f32, format!("{} of {}", size(*done), size(*all))),
                };
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(numbers).font(theme::font(12.5)).color(theme::TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(format!("{:.0}%", fraction * 100.0)).font(theme::bold(12.5)).color(theme::TEXT));
                    });
                });
                ui.add_space(3.0);
                ui.add(egui::ProgressBar::new(fraction).desired_height(8.0).fill(theme::TEAL));
                ui.add_space(4.0);
                ui.add(egui::Label::new(ui::dim(file, 11.5)).truncate(true));
                ui.add_space(8.0);
                if ui::button(ui, "Cancel", egui::vec2(90.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Stop after this file. Nothing is removed; run the move again to continue.").clicked() {
                    stop = true;
                }
            });
            if stop {
                job.cancel();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        if let Some(end) = finished {
            library::PAUSED.store(false, std::sync::atomic::Ordering::Relaxed);
            let job = self.move_job.take();
            let plan = job.map(|j| j.plan);
            match (end, plan) {
                (mover::Progress::Done(report), Some(plan)) => {
                    let added = self.library.relocate(&plan.from, &plan.to, ctx);
                    if let Some(parent) = plan.from.parent() {
                        self.explorer.refresh(parent);
                    }
                    if let Some(parent) = plan.to.parent() {
                        self.explorer.refresh(parent);
                    }
                    self.filmstrip.set_folder(Some(&plan.to));
                    if let Some(open) = self.loaded.as_ref().map(|l| l.path.clone()) {
                        if let Some(new) = mover::relocated(&open, &plan.from, &plan.to) {
                            self.start_loading(new, ctx);
                        }
                    }
                    let mut text = if report.renamed {
                        format!("Moved to {} (renamed on the same drive).", plan.to.display())
                    } else if report.moved == report.copied {
                        format!("Moved to {}: {} files moved on the same drive{}.", plan.to.display(), report.moved, if report.skipped > 0 { format!(", {} already there", report.skipped) } else { String::new() })
                    } else {
                        format!("Moved to {}: {} files copied and checked{}.", plan.to.display(), report.copied, if report.skipped > 0 { format!(", {} already there", report.skipped) } else { String::new() })
                    };
                    if report.numbered > 0 {
                        text.push_str(&format!(" {} files were given a number because their names were taken there.", report.numbered));
                    }
                    if added {
                        text.push_str(" Its new place was added to the library.");
                    }
                    if report.recopied > 0 {
                        text.push_str(&format!(" {} files changed during the move and were copied again, so the newest arrived.", report.recopied));
                    }
                    if !report.vanished.is_empty() {
                        text.push_str(&format!(" {} files were deleted by something else before they could be moved.", report.vanished.len()));
                    }
                    if !report.left.is_empty() {
                        text.push_str(&format!(" {} files that appeared during the move were left in the old folder.", report.left.len()));
                    }
                    self.move_result = Some((text, true));
                }
                (mover::Progress::Failed(e), _) => self.move_result = Some((format!("{e} Nothing was removed from the original folder."), false)),
                _ => {}
            }
        }
        if let Some((text, ok)) = self.move_result.clone() {
            let mut close = false;
            egui::Window::new(if ok { "Folder moved" } else { "Move stopped" }).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(text);
                ui.add_space(8.0);
                if ui::button(ui, "OK", egui::vec2(80.0, 26.0), ui::Look::primary(), theme::font(12.5), None).clicked() {
                    close = true;
                }
            });
            if close {
                self.move_result = None;
            }
        }
    }

    /// Closing the window while faces are still being read asks first. Quitting keeps what is
    /// done; the rest is read the next time Develop opens.
    fn quit_guard(&mut self, ctx: &egui::Context) {
        freeze::step("quit guard");
        // Asked to stay when closed (Settings > Phones): only the window goes. What it did for
        // phones is done without it from now on.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit_ok && self.remember && background::hides() {
            background::start();
            self.library.save_progress();
            self.store.flush(true);
            self.phone_helper = None;
            self.phone_here = None;
            background::finish_first();
            if self.standby.hide(ctx) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                return;
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit_ok && self.library.reading().is_some() && !library::user_paused() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_asked = true;
        }
        if !self.quit_asked {
            return;
        }
        let Some((read, total, left)) = self.library.reading() else {
            // Finished while the question was up: nothing left to ask, so close as asked.
            self.quit_asked = false;
            self.quit_ok = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        let (mut keep, mut quit) = (false, false);
        egui::Window::new("Still finding faces")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.label(format!("Develop is still finding faces and reading what is in your library's new photos: {read} of {total} done, {} left.", time_left(left)));
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(read as f32 / total.max(1) as f32).desired_height(8.0).fill(theme::TEAL));
                ui.add_space(6.0);
                ui.label(ui::dim("If you quit now, what is done is kept and the rest is read the next time you open Develop.", 12.0));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui::button(ui, "Keep running", egui::vec2(0.0, 28.0), ui::Look::primary(), theme::font(12.5), None).clicked() {
                        keep = true;
                    }
                    if ui::button(ui, "Quit now", egui::vec2(0.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked() {
                        quit = true;
                    }
                });
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        if keep {
            self.quit_asked = false;
        }
        if quit {
            self.library.save_progress();
            self.store.flush(true);
            self.quit_ok = true;
            self.quit_asked = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Read the `.dvlp` files of the folders the showing search results are in (their ratings,
    /// keywords and edits), a few folders at a time in the background: a search can span
    /// hundreds of folders on a network drive, which took a minute and more when read here.
    /// A photo opened or tagged meanwhile has its folder read at once, as before.
    fn read_result_folders(&mut self, ctx: &egui::Context) {
        let serial = self.filmstrip.results_serial();
        let mut dirs: Vec<PathBuf> = std::mem::take(&mut self.folders_wanted);
        if serial != self.result_dirs_serial {
            self.result_dirs_serial = serial;
            dirs.extend(self.filmstrip.result_dirs());
        }
        dirs.sort();
        dirs.dedup();
        dirs.retain(|d| !self.store.has_folder(d) && !self.folders_asked.contains(d));
        {
            if !dirs.is_empty() {
                let (tx, _) = self.folder_reader.get_or_insert_with(|| {
                    let (job_tx, job_rx) = mpsc::channel::<PathBuf>();
                    let (done_tx, done_rx) = mpsc::channel();
                    let job_rx = std::sync::Arc::new(std::sync::Mutex::new(job_rx));
                    // A few at once hides the network's delay without flooding it.
                    for _ in 0..4 {
                        let (job_rx, done_tx, ctx) = (job_rx.clone(), done_tx.clone(), ctx.clone());
                        std::thread::spawn(move || loop {
                            let job = job_rx.lock().map(|rx| rx.recv());
                            let Ok(Ok(dir)) = job else { return };
                            // Parts first, so stars and marks show while the rest is read.
                            let read = settings::read_folder_in_parts(&dir, |part| {
                                let _ = done_tx.send(FolderPart::Early(dir.clone(), part));
                                ctx.request_repaint();
                            });
                            if done_tx.send(FolderPart::Done(read)).is_err() {
                                return;
                            }
                            ctx.request_repaint();
                        });
                    }
                    (job_tx, done_rx)
                });
                for d in dirs {
                    if tx.send(d.clone()).is_ok() {
                        self.folders_asked.insert(d);
                    }
                }
            }
        }
        if let Some((_, rx)) = &self.folder_reader {
            let arrived: Vec<FolderPart> = rx.try_iter().collect();
            for part in arrived {
                match part {
                    FolderPart::Early(dir, sidecars) => self.store.take_early(&dir, sidecars),
                    FolderPart::Done(read) => {
                        self.folders_asked.remove(&read.dir);
                        self.store.take_folder(read);
                    }
                }
            }
        }
    }

    /// What the filmstrip says is going on in the background.
    fn filmstrip_busy(&self) -> Option<String> {
        if self.search_job.is_some() {
            let query = self.filmstrip.search_text();
            return Some(format!("Searching the library for \u{201c}{query}\u{201d}\u{2026}"));
        }
        match self.folders_asked.len() {
            0 => None,
            1 => Some("Reading the edits of 1 folder\u{2026}".to_owned()),
            n => Some(format!("Reading the edits of {n} folders\u{2026}")),
        }
    }

    /// Write the people's names Develop knows for `photo` into its `.dvlp`.
    fn apply_names(&mut self, photo: &Path, names: Vec<String>) {
        if let Some(dir) = photo.parent() {
            self.store.load_folder(dir);
        }
        self.store.set_people(photo, names);
        self.library.note(photo, self.store.rating(photo), self.store.keywords(photo), self.store.people(photo));
    }

    /// Bring the `.dvlp` names of these photos up to date with the people store.
    fn refresh_names(&mut self, photos: Vec<PathBuf>) {
        freeze::step("refresh names");
        let names = freeze::lock(&self.library.people, "the people data").map(|p| p.names_for(&photos)).unwrap_or_default();
        self.apply_names_many(names);
    }

    /// Put people's names in many photos at once (naming someone in thousands of photos):
    /// photos in folders already open are updated here; for the rest only their `people`
    /// line is rewritten, in the background, so the window never waits on the disk or network.
    fn apply_names_many(&mut self, names: Vec<(PathBuf, Vec<String>)>) {
        freeze::step("apply names many");
        let mut later = Vec::new();
        for (photo, names) in names {
            if photo.parent().is_some_and(|d| self.store.has_folder(d)) {
                self.store.set_people(&photo, names);
                self.library.note(&photo, self.store.rating(&photo), self.store.keywords(&photo), self.store.people(&photo));
            } else {
                self.library.note_people(&photo, &names);
                later.push((photo, names));
            }
        }
        if later.is_empty() {
            return;
        }
        // One writer, in order: naming twice quickly ends with the second name.
        let tx = self.names_writer.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<(PathBuf, Vec<String>)>();
            std::thread::spawn(move || {
                for (photo, names) in rx {
                    settings::write_people_line(&photo, &names);
                }
            });
            tx
        });
        for job in later {
            let _ = tx.send(job);
        }
    }

    /// The face picture of a People list entry (a small saved crop).
    /// (A few new ones per frame at most, `face_loads_left`: the rest follow in the next frames,
    /// so showing thousands of people never holds the window up.)
    fn face_texture(&mut self, ctx: &egui::Context, face: Option<&(String, u8)>) -> Option<egui::TextureHandle> {
        freeze::step("face texture");
        let file = face.and_then(|(k, n)| people::face_thumb(k, *n))?;
        if let Some(t) = self.face_textures.get(&file) {
            return t.clone();
        }
        if self.face_loads_left == 0 {
            ctx.request_repaint();
            return None;
        }
        self.face_loads_left -= 1;
        // Saved before keys held the modified time (0.5.3 and earlier): under the old key.
        let from = match face {
            Some((k, n)) if !file.is_file() => people::face_thumb(people::base(k), *n).unwrap_or_else(|| file.clone()),
            _ => file.clone(),
        };
        let t = image::open(&from).ok().map(|i| {
            let rgb = i.to_rgb8();
            ctx.load_texture(file.display().to_string(), egui::ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw()), egui::TextureOptions::LINEAR)
        });
        self.face_textures.insert(file, t.clone());
        t
    }

    /// The People list: a grid of faces, named people first, then unnamed groups, largest first.
    /// Click one to see and name them in the main pane; drop a photo from the People view on one
    /// to move it to them. Long lists show their first rows until "Show all".
    fn people_list(&mut self, ui: &mut egui::Ui) {
        freeze::step("people list");
        self.people_pictures.poll(ui.ctx());
        let list = freeze::lock(&self.library.people, "the people data").map(|p| p.list_shared()).unwrap_or_default();
        if list.is_empty() {
            return;
        }
        let named = list.iter().filter(|(_, n, ..)| n.is_some()).count();
        let mut undo = false;
        ui.horizontal(|ui| {
            ui.label(ui::dim(&format!("{named} named, {} to name", list.len() - named), 11.0));
            if self.regroup_undo {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::button(ui, "Undo", egui::vec2(0.0, 20.0), ui::Look::ghost(), theme::font(11.5), None).on_hover_text("Put the faces last added with Find more back where they were").clicked() {
                        undo = true;
                    }
                });
            }
        });
        if let Some((note, at)) = &self.regroup_note {
            if at.elapsed() < std::time::Duration::from_secs(30) {
                ui.label(egui::RichText::new(note).font(theme::font(11.5)).color(theme::TEAL));
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
        }
        ui.add_space(4.0);
        ui.add(egui::TextEdit::singleline(&mut self.people_filter).id_source("people_filter").hint_text("Find a person").desired_width(f32::INFINITY));
        ui.add_space(6.0);
        let filter = self.people_filter.trim().to_lowercase();
        let shown: Vec<_> = list
            .iter()
            .filter(|(_, name, ..)| filter.is_empty() || name.as_ref().is_some_and(|n| n.to_lowercase().contains(&filter)))
            .cloned()
            .collect();
        if shown.is_empty() {
            ui.label(ui::dim("No one by that name.", 11.5));
            return;
        }
        const CELL: f32 = 62.0;
        const FACE: f32 = 50.0;
        let columns = ((ui.available_width() + 4.0) / (CELL + 4.0)).floor().max(1.0) as usize;
        let limit = if self.people_show_all || !filter.is_empty() { shown.len() } else { (columns * 3).min(shown.len()) };
        let dragging = egui::DragAndDrop::has_payload_of_type::<DragFace>(ui.ctx());
        // Where the pointer is, tested directly: while dragging, egui's hover is off for everything.
        let pointer = ui.ctx().pointer_latest_pos().filter(|p| ui.clip_rect().contains(*p));
        let released = ui.input(|i| i.pointer.any_released());
        self.drop_hint = None;
        let mut open = None;
        let mut show_photos = None;
        let mut remove_name: Option<(u32, String)> = None;
        let mut dropped = None;
        self.face_loads_left = 24;
        // The grid's space is taken in one go; only the people on screen are made and drawn
        // (with "Show all", thousands are not on screen).
        {
            let cell = egui::vec2(CELL, FACE + 30.0);
            let (gap_x, gap_y) = (4.0, 6.0);
            let rows = shown.len().min(limit).div_ceil(columns);
            let height = (rows as f32 * (cell.y + gap_y) - gap_y).max(0.0);
            let (grid, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
            let clip = ui.clip_rect();
            for (i, (id, name, count, face)) in shown.iter().take(limit).enumerate() {
                let rect = egui::Rect::from_min_size(grid.min + egui::vec2((i % columns) as f32 * (cell.x + gap_x), (i / columns) as f32 * (cell.y + gap_y)), cell);
                if !rect.intersects(clip) {
                    continue;
                }
                let response = ui.interact(rect, ui.id().with(("people-cell", *id)), egui::Sense::click());
                let circle = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + FACE / 2.0 + 2.0), egui::Vec2::splat(FACE));
                let visible = ui.is_rect_visible(rect);
                // The small face picture this computer made when it read the photo; in a shared
                // library read by another computer there is none here: cut it from the photo.
                // Only for faces on screen (with "Show all", thousands are not).
                let texture = if visible {
                    self.face_texture(ui.ctx(), face.as_ref()).or_else(|| {
                        let best = freeze::lock(&self.library.people, "the people data").ok().and_then(|p| p.best_face(*id));
                        best.and_then(|f| self.people_pictures.face(&f.photo, f.area))
                    })
                } else {
                    None
                };
                let drop_here = dragging && pointer.is_some_and(|p| rect.contains(p));
                if drop_here {
                    self.drop_hint = Some(name.clone().unwrap_or_else(|| "this person".to_owned()));
                    if released {
                        if let Some(drag) = egui::DragAndDrop::take_payload::<DragFace>(ui.ctx()) {
                            dropped = Some((drag.items.clone(), *id));
                        }
                    }
                }
                let selected = self.person_view == Some(*id);
                if visible {
                    let painter = ui.painter();
                    match texture {
                        Some(t) => {
                            egui::Image::new(&t).rounding(FACE / 2.0).paint_at(ui, circle);
                        }
                        None => {
                            painter.circle_filled(circle.center(), FACE / 2.0, theme::WELL);
                        }
                    }
                    let ring = if drop_here {
                        Some(egui::Stroke::new(3.0_f32, theme::TEAL))
                    } else if selected {
                        Some(egui::Stroke::new(2.5_f32, theme::ACCENT))
                    } else if response.hovered() {
                        Some(egui::Stroke::new(1.5_f32, egui::Color32::from_white_alpha(90)))
                    } else {
                        None
                    };
                    if let Some(ring) = ring {
                        painter.circle_stroke(circle.center(), FACE / 2.0 + 1.5, ring);
                    }
                    let (label, color) = match name {
                        Some(n) => (n.clone(), if selected { theme::ACCENT } else { theme::TEXT }),
                        None => ("Unnamed".to_owned(), theme::FADED),
                    };
                    let mut job = egui::text::LayoutJob::single_section(label, egui::TextFormat { font_id: theme::font(11.0), color, ..Default::default() });
                    job.wrap = egui::text::TextWrapping { max_width: CELL, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                    let galley = ui.fonts(|f| f.layout_job(job));
                    painter.galley(egui::pos2(rect.center().x - galley.size().x / 2.0, circle.bottom() + 3.0), galley, color);
                    let n = painter.layout_no_wrap(format!("{count}"), theme::font(10.0), theme::FADED);
                    painter.galley(egui::pos2(rect.center().x - n.size().x / 2.0, circle.bottom() + 16.0), n, theme::FADED);
                }
                if response.clicked() {
                    open = Some(*id);
                }
                // The tip only for the one under the pointer (making thousands each frame adds up).
                let response = if response.hovered() {
                    let tip = match name {
                        Some(n) => format!("{n}: {count} photos. Click to see them; drop a photo here to move it to {n}"),
                        None => format!("Someone in {count} photos. Click to see them and name them"),
                    };
                    response.on_hover_text(tip)
                } else {
                    response
                };
                response.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        open = Some(*id);
                        ui.close_menu();
                    }
                    if ui.button("Show their photos in the filmstrip").clicked() {
                        show_photos = Some((*id, name.clone().unwrap_or_else(|| "Unnamed".to_owned())));
                        ui.close_menu();
                    }
                    if let (Some(n), 0) = (name, *count) {
                        if ui.button(format!("Remove {n}")).on_hover_text("No photos are left under this name").clicked() {
                            remove_name = Some((*id, n.clone()));
                            ui.close_menu();
                        }
                    }
                });
            }
        }
        if shown.len() > columns * 3 && filter.is_empty() {
            let text = if self.people_show_all { "Show fewer".to_owned() } else { format!("Show all {}", shown.len()) };
            if ui::button(ui, &text, egui::vec2(0.0, 22.0), ui::Look::ghost(), theme::font(11.5), None).clicked() {
                self.people_show_all = !self.people_show_all;
            }
        }
        if let Some((id, name)) = remove_name {
            let gone = freeze::lock(&self.library.people, "the people data").is_ok_and(|mut p| {
                let gone = p.remove_empty(id);
                p.save();
                gone
            });
            if gone {
                if self.person_view == Some(id) {
                    self.person_view = None;
                }
                self.regroup_note = Some((format!("Removed {name} from People."), std::time::Instant::now()));
            }
        }
        if let Some(id) = open {
            self.open_person(id);
        }
        if undo {
            let result = freeze::lock(&self.library.people, "the people data").map(|mut p| {
                freeze::step("undoing Regroup");
                let r = p.undo_last_regroup();
                p.save();
                r
            });
            let (back, touched) = result.unwrap_or_default();
            self.regroup_undo = false;
            self.refresh_names(touched);
            self.regroup_note = Some((format!("Put {back} face{} back where they were.", if back == 1 { "" } else { "s" }), std::time::Instant::now()));
        }
        if let Some((items, to)) = dropped {
            let touched = freeze::lock(&self.library.people, "the people data").map(|mut p| {
                freeze::step(format!("moving {} photos to a person", items.len()));
                let t = p.move_photos(&items, to);
                p.save();
                t
            });
            self.refresh_names(touched.unwrap_or_default());
            self.person_selected.clear();
            self.maybe_selected.clear();
        }
        if let Some((id, label)) = show_photos {
            let photos = self.library.photos_of(id);
            self.filmstrip.show_results(photos, format!("People: {label}"));
        }
    }

    /// Show a person in the main pane.
    fn open_person(&mut self, id: u32) {
        freeze::step("open person");
        if self.person_view != Some(id) {
            self.person_selected.clear();
            self.person_anchor = None;
            self.maybe_selected.clear();
            self.maybe_anchor = None;
        }
        self.person_view = Some(id);
        self.person_rename = None;
    }

    /// The People view: a big close-up of the person's face with their name, then every photo
    /// they are in. × takes a photo out of the set; a photo dragged onto a face in the People
    /// list moves to that person; double-click opens a photo.
    fn person_view_ui(&mut self, ui: &mut egui::Ui) {
        freeze::step("person view ui");
        self.people_pictures.poll(ui.ctx());
        let Some(id) = self.person_view else { return };
        let Some(data) = freeze::lock(&self.library.people, "the people data").ok().map(|p| {
            let generation = p.shown_generation();
            match &self.person_view_data {
                Some((g, i, data)) if *g == generation && *i == id => data.clone(),
                _ => {
                    // Only named people who look somewhat like them.
                    let others = p.similar_named(id);
                    // Every other name, for completing what is typed.
                    let all: Vec<String> = p.list().into_iter().filter(|(i, ..)| *i != id).filter_map(|(_, n, ..)| n).collect();
                    let faces = p.faces_of(id);
                    let likeness = p.likeness(id, &faces);
                    let data = std::rc::Rc::new((faces, p.best_face(id), p.name_of(id), others, p.maybe(id), all, likeness));
                    self.person_view_data = Some((generation, id, data.clone()));
                    data
                }
            }
        }) else {
            return;
        };
        // Borrowed, not copied: a set can hold thousands of photos.
        let (faces, best, name, others, maybe, all_names, likeness) = &*data;
        if faces.is_empty() {
            self.person_view = None;
            return;
        }
        // Recheck their faces in the background (seconds for a set of thousands), again each
        // time the people change; the last answer stays shown meanwhile.
        let generation = self.person_view_data.as_ref().map_or(0, |(g, ..)| *g);
        if name.is_some() && self.person_check.as_ref().map_or(true, |c| c.id != id || c.generation != generation) {
            let input = freeze::lock(&self.library.people, "the people data").ok().and_then(|p| p.recheck_input(id));
            let job = input.map(|input| {
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let started = std::time::Instant::now();
                    let doubts = people::recheck(input);
                    timing(&format!("recheck: {} doubtful", doubts.len()), started);
                    let _ = tx.send(doubts);
                    ctx.request_repaint();
                });
                rx
            });
            let doubts = self.person_check.take().filter(|c| c.id == id).map(|c| c.doubts).unwrap_or_default();
            self.person_check = Some(PersonCheck { id, generation, doubts, job });
        }
        if let Some(check) = self.person_check.as_mut() {
            match check.job.as_ref().map(|j| j.try_recv()) {
                Some(Ok(doubts)) => {
                    check.doubts = doubts;
                    check.job = None;
                }
                Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => check.job = None,
                _ => {}
            }
        }
        // The set's photos, for looking up (checking each against the whole set took a quarter
        // of a second per frame for a set of 15,000 with 700 to check).
        let in_set: std::collections::HashSet<&Path> = if self.person_check.as_ref().is_some_and(|c| !c.doubts.is_empty()) || !self.person_selected.is_empty() {
            faces.iter().map(|f| f.photo.as_path()).collect()
        } else {
            Default::default()
        };
        let (doubts, checking): (Vec<people::Doubt>, bool) = match self.person_check.as_ref().filter(|c| c.id == id) {
            Some(c) => (c.doubts.iter().filter(|d| in_set.contains(d.photo.as_path())).cloned().collect(), c.job.is_some()),
            None => (Vec::new(), false),
        };
        if doubts.is_empty() && !checking && self.person_show == PersonShow::Check {
            self.person_show = PersonShow::All;
        }
        if self.person_find.as_ref().is_some_and(|f| f.id != id) {
            self.person_find = None;
        }
        if let Some(find) = self.person_find.as_mut() {
            match find.job.as_ref().map(|j| j.try_recv()) {
                Some(Ok(found)) => {
                    find.found = found;
                    find.job = None;
                }
                Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => find.job = None,
                _ => {}
            }
        }
        let reviewing = self.person_find.is_some();
        // DEVELOP_PERSON_FIND (=taken): Find more pressed at once (and Show … taken out before),
        // with `--person` (tests and screenshots).
        let test = std::env::var("DEVELOP_PERSON_FIND").ok();
        let mut find = test.is_some() && self.person_find.is_none();
        if let Some(f) = self.person_find.as_mut().filter(|_| test.as_deref() == Some("taken")) {
            f.taken_out = true;
        }
        if self.person_rename.as_ref().map(|(i, _)| *i) != Some(id) {
            self.person_rename = Some((id, name.clone().unwrap_or_default()));
            self.rename_focus = name.is_none();
        }
        let ctx = ui.ctx().clone();
        let (mut back, mut rename, mut remove, mut open): (bool, Option<String>, Vec<PathBuf>, Option<PathBuf>) = (false, None, Vec::new(), None);
        // Only photos still in the set stay picked.
        self.person_selected.retain(|p| in_set.contains(p.as_path()));
        self.maybe_selected.retain(|p| maybe.iter().any(|(f, _)| &f.photo == p));
        let mut click: Option<(usize, egui::Modifiers)> = None;
        let mut drag_start: Option<usize> = None;
        let mut maybe_click: Option<(usize, egui::Modifiers)> = None;
        let mut maybe_drag: Option<usize> = None;
        // Possible matches to add to this person: (from person, photo).
        let mut confirm: Vec<(u32, PathBuf)> = Vec::new();
        // Photos to export, from the right-click menu.
        let mut export: Option<Vec<PathBuf>> = None;
        let can_export = self.batch.is_none() && self.export_job.is_none() && self.dng_job.is_none();
        let who = name.clone().unwrap_or_else(|| "this person".to_owned());
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui::button(ui, "Back to the photo", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Esc").clicked() {
                back = true;
            }
            ui.add_space(6.0);
            let title = name.clone().unwrap_or_else(|| "Who is this?".to_owned());
            ui.label(egui::RichText::new(title).font(theme::bold(16.0)).color(theme::TEXT_BRIGHT));
            ui.label(ui::dim(&format!("{} photo{}", faces.len(), if faces.len() == 1 { "" } else { "s" }), 12.0));
            if name.is_some() && !reviewing {
                ui.add_space(10.0);
                let first = who.split_whitespace().next().unwrap_or("them").to_owned();
                let picked = self.person_selected.len();
                let (label, tip) = if picked > 0 {
                    (format!("Find more like the {picked} picked"), format!("Look through the faces not named yet for ones like the photos you picked (one age of {first}, say). You check what is found before it is added."))
                } else {
                    (format!("Find more of {first}"), format!("Look through the faces not named yet for clear matches to {first}. You check what is found, and drop the wrong ones, before it is added. Pick some photos first to look for faces like those only."))
                };
                if ui::button(ui, &label, egui::vec2(0.0, 24.0), ui::Look::teal(), theme::font(12.0), None).on_hover_text(tip).clicked() {
                    find = true;
                }
            }
            // Named on another computer (a shared library): say where.
            if let Some((computer, _)) = freeze::lock(&self.library.people, "the people data").ok().and_then(|p| p.named_on(id)).filter(|(c, _)| *c != crate::store::computer()) {
                ui.label(egui::RichText::new(format!("named on {computer}")).font(theme::font(11.5)).color(theme::TEAL));
            }
            let picked = self.person_selected.len();
            if picked > 1 {
                ui.add_space(10.0);
                ui.label(egui::RichText::new(format!("{picked} selected")).font(theme::font(12.0)).color(theme::ACCENT));
                if ui::button(ui, &format!("Take {picked} out of this set"), egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Not this person (Delete)").clicked() {
                    remove = self.person_selected.iter().cloned().collect();
                }
                if ui::button(ui, "Clear selection", egui::vec2(0.0, 24.0), ui::Look::ghost(), theme::font(12.0), None).clicked() {
                    self.person_selected.clear();
                }
            }
            let maybe_picked = self.maybe_selected.len();
            if maybe_picked > 1 {
                ui.add_space(10.0);
                if ui::button(ui, &format!("Add {maybe_picked} possible matches to {who}"), egui::vec2(0.0, 24.0), ui::Look::teal(), theme::font(12.0), None).clicked() {
                    confirm = maybe.iter().filter(|(f, _)| self.maybe_selected.contains(&f.photo)).map(|(f, _)| (f.person, f.photo.clone())).collect();
                }
            }
        });
        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            // The close-up.
            const SIDE: f32 = 220.0;
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(SIDE), egui::Sense::hover());
            ui.painter().rect_filled(rect, 10.0, theme::WELL);
            match best.as_ref().and_then(|f| self.people_pictures.face(&f.photo, f.area)) {
                Some(t) => {
                    egui::Image::new(&t).rounding(10.0).paint_at(ui, rect);
                }
                None => {
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "Loading…", theme::font(12.0), theme::FADED);
                }
            }
            ui.add_space(18.0);
            ui.vertical(|ui| {
                ui.set_max_width(420.0);
                ui.label(egui::RichText::new("Name").font(theme::bold(11.5)).color(theme::TEXT_HEADER));
                ui.add_space(4.0);
                if let Some((_, text)) = self.person_rename.as_mut() {
                    // Names already given that fit what is typed: those starting with it first,
                    // then those with a word starting with it, then any containing it.
                    let typed = text.trim().to_lowercase();
                    let mut fits: Vec<(u8, &String)> = all_names
                        .iter()
                        .filter(|n| !typed.is_empty() && n.to_lowercase() != typed)
                        .filter_map(|n| {
                            let low = n.to_lowercase();
                            if low.starts_with(&typed) {
                                Some((0, n))
                            } else if low.split_whitespace().any(|w| w.starts_with(&typed)) {
                                Some((1, n))
                            } else if low.contains(&typed) {
                                Some((2, n))
                            } else {
                                None
                            }
                        })
                        .collect();
                    fits.sort();
                    fits.truncate(6);
                    // Tab takes the first one (before the box sees the key).
                    let field_id = egui::Id::new("person-name-box");
                    let focused = ui.memory(|m| m.has_focus(field_id));
                    if focused && !fits.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
                        *text = fits[0].1.clone();
                        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field_id) {
                            let end = egui::text::CCursor::new(text.chars().count());
                            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                            state.store(ui.ctx(), field_id);
                        }
                        fits.clear();
                    }
                    let field = ui.add(egui::TextEdit::singleline(text).id(field_id).hint_text("Type their name, then Enter").font(theme::font(16.0)).desired_width(300.0));
                    if std::mem::take(&mut self.rename_focus) {
                        field.request_focus();
                    }
                    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        rename = Some(text.trim().to_owned());
                    }
                    if !fits.is_empty() {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                            ui.label(ui::dim("Tab or click:", 11.5));
                            for (i, (_, n)) in fits.iter().enumerate() {
                                let look = if i == 0 { ui::Look::teal() } else { ui::Look::bordered() };
                                if ui::button(ui, n, egui::vec2(0.0, 22.0), look, theme::font(12.0), None).on_hover_text(format!("These photos are {n}: put them with {n}'s")).clicked() {
                                    rename = Some((*n).clone());
                                }
                            }
                        });
                    }
                }
                if !others.is_empty() {
                    ui.add_space(10.0);
                    ui.label(ui::dim("Could this be one of them? (They look alike.) Click to put these photos with theirs.", 11.5));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                        for other in others.iter().take(16) {
                            if ui::button(ui, other, egui::vec2(0.0, 22.0), ui::Look::bordered(), theme::font(12.0), None).clicked() {
                                rename = Some(other.clone());
                            }
                        }
                    });
                }
                ui.add_space(10.0);
                ui.label(ui::dim("Click a photo to pick it; Ctrl-click or Shift-click to pick several. Drag them onto a face under People to move them to that person. × takes a photo out of this set. Double-click to open a photo.", 11.5));
            });
        });
        ui.add_space(14.0);
        ui::hairline(ui);
        ui.add_space(10.0);
        // Photos being dragged (onto a person in the People list, or up into this set).
        let dragged = egui::DragAndDrop::payload::<DragFace>(ui.ctx());
        let pointer = ui.ctx().pointer_latest_pos();
        let released = ui.input(|i| i.pointer.any_released());
        let mut set_rect = egui::Rect::NOTHING;
        // All, least alike first, or only the unlike ones.
        let unlike = likeness.iter().filter(|&&s| s < UNLIKE).count();
        if unlike == 0 && self.person_show == PersonShow::Unlike {
            self.person_show = PersonShow::All;
        }
        let mut confirm_sure: Option<std::collections::HashSet<PathBuf>> = None;
        let mut select_all = ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A)) && ui.ctx().memory(|m| m.focused().is_none());
        if find {
            let picked: std::collections::HashSet<PathBuf> = self.person_selected.iter().cloned().collect();
            let what = if picked.is_empty() { who.split_whitespace().next().unwrap_or("them").to_owned() } else { format!("the {} picked", picked.len()) };
            let input = freeze::lock(&self.library.people, "the people data").ok().and_then(|p| p.find_input(id, &picked));
            let outside = faces.iter().filter_map(|f| f.photo.parent()).find(|d| !self.library.folders().iter().any(|l| d.starts_with(l))).map(Path::to_path_buf);
            let job = input.map(|input| {
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let started = std::time::Instant::now();
                    let found = people::find_like(input);
                    timing(&format!("find more: {} found", found.len()), started);
                    let _ = tx.send(found);
                    ctx.request_repaint();
                });
                rx
            });
            self.person_find = Some(PersonFind { id, what, job, found: Vec::new(), dropped: Default::default(), picked: Default::default(), taken_out: false, outside });
        }
        if self.person_find.is_some() {
            self.find_review_ui(ui, id, &who);
        } else if faces.len() > 1 {
            ui.horizontal(|ui| {
                ui.label(ui::dim("Show", 11.5));
                ui.add_space(4.0);
                let first = name.clone().map(|n| n.split_whitespace().next().unwrap_or("").to_owned()).unwrap_or_else(|| "them".to_owned());
                let choices = [
                    (PersonShow::All, format!("All {}", faces.len()), "Every photo in this set".to_owned()),
                    (PersonShow::LeastAlike, "Least alike first".to_owned(), format!("The faces least like {first}'s usual face first: other people and things that aren't faces come up early. Pick them and take them out.")),
                    (PersonShow::Unlike, format!("Least like {first} ({unlike})"), format!("Only the faces well below the rest in likeness to {first}. Usually other people, things that aren't faces, or {first} as a small child: check before taking them out.")),
                    (
                        PersonShow::Check,
                        if doubts.is_empty() { "Checking faces…".to_owned() } else { format!("To check ({})", doubts.len()) },
                        format!("Each face checked against {first}'s photos from other days and everyone else you named: those that look about as much like someone else (a brother or sister, a cousin), or not much like {first} at all. Most doubtful first. Pick the wrong ones (Select all, then Ctrl-click the right ones) and take them out, or drag them onto the right person."),
                    ),
                ];
                for (show, label, tip) in choices {
                    if show == PersonShow::Unlike && unlike == 0 {
                        continue;
                    }
                    if show == PersonShow::Check && doubts.is_empty() {
                        if checking {
                            ui.label(ui::dim(&label, 11.5));
                            ui.add(egui::Spinner::new().size(11.0).color(theme::ACCENT));
                        }
                        continue;
                    }
                    let look = if self.person_show == show { ui::Look::teal() } else { ui::Look::bordered() };
                    if ui::button(ui, &label, egui::vec2(0.0, 22.0), look, theme::font(11.5), None).on_hover_text(tip).clicked() {
                        self.person_show = show;
                        self.person_selected.clear();
                    }
                }
                ui.add_space(8.0);
                if ui::button(ui, "Select all", egui::vec2(0.0, 22.0), ui::Look::ghost(), theme::font(11.5), None).on_hover_text("Pick every photo shown (Ctrl+A); Ctrl-click to leave some out").clicked() {
                    select_all = true;
                }
                // Checking: say the faces left (or the ones picked) are right, so they leave the
                // check for good.
                if self.person_show == PersonShow::Check && !doubts.is_empty() {
                    ui.add_space(8.0);
                    let shown: std::collections::HashSet<PathBuf> = doubts.iter().map(|d| d.photo.clone()).collect();
                    let picked: std::collections::HashSet<PathBuf> = self.person_selected.iter().filter(|p| shown.contains(*p)).cloned().collect();
                    let (label, tip, which) = if picked.is_empty() {
                        (format!("\u{2713} The rest are {first}"), format!("All {} faces left here are {first}: they won't come up to check again. (Take the wrong ones out with \u{d7} first.)", shown.len()), shown)
                    } else {
                        (format!("\u{2713} These {} are {first}", picked.len()), format!("The picked faces are {first}: they won't come up to check again"), picked)
                    };
                    if ui::button(ui, &label, egui::vec2(0.0, 22.0), ui::Look::teal(), theme::font(11.5), None).on_hover_text(tip).clicked() {
                        confirm_sure = Some(which);
                    }
                }
                // Each card: the whole photo, or the face up close.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (face, label, tip) in [(true, "Face", "Each card shows the face up close: easier to tell who it is"), (false, "Photo", "Each card shows the whole photo, the face outlined")] {
                        let look = if self.person_cards_face == face { ui::Look::teal() } else { ui::Look::bordered() };
                        if ui::button(ui, label, egui::vec2(56.0, 22.0), look, theme::font(11.5), None).on_hover_text(tip).clicked() {
                            self.person_cards_face = face;
                        }
                    }
                    ui.label(ui::dim("Cards", 11.5));
                });
            });
            ui.add_space(8.0);
        }
        let faces: Vec<&people::Face> = if self.person_show == PersonShow::All {
            faces.iter().collect()
        } else if self.person_show == PersonShow::Check {
            let by_photo: std::collections::HashMap<&Path, &people::Face> = faces.iter().map(|f| (f.photo.as_path(), f)).collect();
            doubts.iter().filter_map(|d| by_photo.get(d.photo.as_path()).copied()).collect()
        } else {
            let mut order: Vec<(f32, &people::Face)> = likeness.iter().copied().zip(faces.iter()).filter(|(s, _)| self.person_show == PersonShow::LeastAlike || *s < UNLIKE).collect();
            order.sort_by(|a, b| a.0.total_cmp(&b.0));
            order.into_iter().map(|(_, f)| f).collect()
        };
        if select_all {
            self.person_selected = faces.iter().map(|f| f.photo.clone()).collect();
        }
        // In the check, each card says who else it looks like.
        let doubt_of: std::collections::HashMap<&Path, &people::Doubt> = if self.person_show == PersonShow::Check { doubts.iter().map(|d| (d.photo.as_path(), d)).collect() } else { Default::default() };
        if !reviewing && self.person_find.is_none() {
        egui::ScrollArea::vertical().id_source("person_photos").auto_shrink([false, false]).show(ui, |ui| {
            const GAP: f32 = 10.0;
            // Their photos: rows filling the width, the face outlined.
            let card = justified(ui.available_width(), faces.len(), 170.0, GAP);
            let top = ui.cursor().min;
            // The grid's space in one go; only the cards on screen are made and drawn (a set
            // can hold thousands).
            let columns = (((ui.available_width() + GAP) / (card + GAP)).floor() as usize).max(1);
            let pitch = egui::vec2(card + GAP, card + 18.0 + 12.0);
            let rows = faces.len().div_ceil(columns);
            let (grid, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), (rows as f32 * pitch.y - 12.0).max(0.0)), egui::Sense::hover());
            let clip = ui.clip_rect();
            {
                for (index, face) in faces.iter().enumerate() {
                    let cell = egui::Rect::from_min_size(grid.min + egui::vec2((index % columns) as f32 * pitch.x, (index / columns) as f32 * pitch.y), egui::vec2(card, card + 18.0));
                    if !cell.intersects(clip) {
                        continue;
                    }
                    let card_id = egui::Id::new(("person-photo", id, face.photo.clone()));
                    let pictures = &mut self.people_pictures;
                    let dimmed = dragged.as_ref().is_some_and(|d| d.items.iter().any(|(_, p)| p == &face.photo));
                    let picked = self.person_selected.contains(&face.photo);
                    let mut caption = face.photo.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    if let Some(d) = doubt_of.get(face.photo.as_path()) {
                        caption = match &d.like {
                            Some((other, _)) => format!("{other}?"),
                            None => "unlike".to_owned(),
                        };
                    }
                    ui.allocate_ui_at_rect(cell, |ui| {
                        let (response, corner) = person_card(ui, pictures, &face.photo, face.area, card, picked, dimmed, CardButton::Remove, &caption, card_id, self.person_cards_face);
                        if response.drag_started() {
                            drag_start = Some(index);
                        }
                        if corner {
                            remove = vec![face.photo.clone()];
                        } else if response.double_clicked() {
                            open = Some(face.photo.clone());
                        } else if response.clicked() {
                            click = Some((index, ui.input(|i| i.modifiers)));
                        }
                        response
                            .on_hover_text(format!("{}\nClick to pick, Ctrl or Shift for several; drag onto a person under People to move; double-click to open", face.photo.display()))
                            .context_menu(|ui| {
                                if ui.button(filmstrip::REVEAL).clicked() {
                                    reveal_in_folder(&face.photo);
                                    ui.close_menu();
                                }
                                ui.separator();
                                // A picked photo: all the picked ones; another photo goes alone.
                                let many = if picked { self.person_selected.len() } else { 1 };
                                let label = if many > 1 { format!("Export {many} photos…") } else { "Export…".to_owned() };
                                if ui.add_enabled(can_export, egui::Button::new(label)).clicked() {
                                    export = Some(if picked { self.person_selected.iter().cloned().collect() } else { vec![face.photo.clone()] });
                                    ui.close_menu();
                                }
                            });
                    });
                }
            }
            set_rect = egui::Rect::from_min_max(top, egui::pos2(top.x + ui.available_width(), ui.cursor().min.y));
            if maybe.is_empty() {
                return;
            }
            // The possible matches, under a thin divider.
            ui.add_space(18.0);
            ui::hairline(ui);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("POSSIBLE MATCHES").font(theme::bold(11.5)).color(theme::TEXT_HEADER));
                ui.label(ui::dim(&format!("Is this {who}? Click the check mark on the right ones, or pick several and drag them up above the line."), 11.5));
            });
            ui.add_space(8.0);
            let card = justified(ui.available_width(), maybe.len(), 150.0, GAP);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(GAP, 12.0);
                for (index, (face, alike)) in maybe.iter().enumerate() {
                    let card_id = egui::Id::new(("maybe-photo", id, face.photo.clone()));
                    let pictures = &mut self.people_pictures;
                    let dimmed = dragged.as_ref().is_some_and(|d| d.items.iter().any(|(_, p)| p == &face.photo));
                    let picked = self.maybe_selected.contains(&face.photo);
                    // Most alike first; the scores alone can't tell a likely match from a wrong one.
                    let _ = alike;
                    let caption = face.photo.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.allocate_ui_with_layout(egui::vec2(card, card + 18.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                        let (response, corner) = person_card(ui, pictures, &face.photo, face.area, card, picked, dimmed, CardButton::Confirm, &caption, card_id, self.person_cards_face);
                        if response.drag_started() {
                            maybe_drag = Some(index);
                        }
                        if corner {
                            confirm = vec![(face.person, face.photo.clone())];
                        } else if response.double_clicked() {
                            open = Some(face.photo.clone());
                        } else if response.clicked() {
                            maybe_click = Some((index, ui.input(|i| i.modifiers)));
                        }
                        response
                            .on_hover_text(format!("{}\nClick the check mark if this is them. Click to pick, Ctrl or Shift for several, then drag up above the line", face.photo.display()))
                            .context_menu(|ui| {
                                if ui.button(filmstrip::REVEAL).clicked() {
                                    reveal_in_folder(&face.photo);
                                    ui.close_menu();
                                }
                                ui.separator();
                                // A picked photo: all the picked ones; another photo goes alone.
                                let many = if picked { self.maybe_selected.len() } else { 1 };
                                let label = if many > 1 { format!("Export {many} photos…") } else { "Export…".to_owned() };
                                if ui.add_enabled(can_export, egui::Button::new(label)).clicked() {
                                    export = Some(if picked { self.maybe_selected.iter().cloned().collect() } else { vec![face.photo.clone()] });
                                    ui.close_menu();
                                }
                            });
                    });
                }
            });
        });
        }
        // The photos in order, for picking and dragging (only made when needed).
        let photos: Vec<PathBuf> = if click.is_some() || drag_start.is_some() { faces.iter().map(|f| f.photo.clone()).collect() } else { Vec::new() };
        let maybe_photos: Vec<PathBuf> = if maybe_click.is_some() || maybe_drag.is_some() { maybe.iter().map(|(f, _)| f.photo.clone()).collect() } else { Vec::new() };
        // Picking: click picks one, Ctrl-click adds or removes, Shift-click picks a run.
        if let Some((index, m)) = click {
            pick(&mut self.person_selected, &mut self.person_anchor, &photos, index, m);
            self.maybe_selected.clear();
        }
        if let Some((index, m)) = maybe_click {
            pick(&mut self.maybe_selected, &mut self.maybe_anchor, &maybe_photos, index, m);
            self.person_selected.clear();
        }
        // Dragging a picked photo takes all the picked ones; another photo goes alone.
        if let Some(index) = drag_start {
            if !self.person_selected.contains(&photos[index]) {
                pick(&mut self.person_selected, &mut self.person_anchor, &photos, index, egui::Modifiers::NONE);
            }
            let items = photos.iter().filter(|p| self.person_selected.contains(*p)).map(|p| (id, p.clone())).collect();
            egui::DragAndDrop::set_payload(ui.ctx(), DragFace { items });
        }
        if let Some(index) = maybe_drag {
            if !self.maybe_selected.contains(&maybe_photos[index]) {
                pick(&mut self.maybe_selected, &mut self.maybe_anchor, &maybe_photos, index, egui::Modifiers::NONE);
            }
            let items = maybe.iter().filter(|(f, _)| self.maybe_selected.contains(&f.photo)).map(|(f, _)| (f.person, f.photo.clone())).collect();
            egui::DragAndDrop::set_payload(ui.ctx(), DragFace { items });
        }
        // Possible matches dropped above the line join this person.
        let incoming = dragged.as_ref().is_some_and(|d| d.items.iter().any(|(from, _)| *from != id));
        let over_set = incoming && pointer.is_some_and(|p| set_rect.contains(p) && ui.clip_rect().contains(p));
        if over_set {
            ui.painter().rect_stroke(set_rect.expand(4.0), 8.0, egui::Stroke::new(2.0_f32, theme::TEAL));
            self.drop_hint = Some(who.clone());
            if released {
                if let Some(drag) = egui::DragAndDrop::take_payload::<DragFace>(ui.ctx()) {
                    confirm = drag.items.iter().filter(|(from, _)| *from != id).cloned().collect();
                }
            }
        }
        if !ui.ctx().wants_keyboard_input() && !self.export_open && !self.person_selected.is_empty() && ui.input(|i| i.key_pressed(egui::Key::Delete)) {
            remove = self.person_selected.iter().cloned().collect();
        }
        // While dragging: a small copy of the photo beside the pointer (not under it, so the
        // pointer stays visible), saying where it will go.
        if let (Some(drag), Some(pos)) = (&dragged, pointer) {
            let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("person-drag"));
            let painter = ui.ctx().layer_painter(layer);
            let corner = pos + egui::vec2(18.0, 14.0);
            let mut size = egui::vec2(72.0, 72.0);
            let first = drag.items.first().map(|(_, p)| p.clone()).unwrap_or_default();
            if let Some(t) = self.people_pictures.thumb(&first) {
                let s = t.size_vec2();
                size = s * (72.0 / s.x.max(s.y));
                let pic = egui::Rect::from_min_size(corner, size);
                painter.rect_filled(pic.expand(3.0), 5.0, theme::ELEVATED);
                painter.image(t.id(), pic, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::from_white_alpha(230));
            }
            let what = if drag.items.len() == 1 { String::new() } else { format!("{} photos  ·  ", drag.items.len()) };
            let text = match &self.drop_hint {
                Some(name) => format!("{what}Move to {name}"),
                None if incoming => format!("{what}Drop above the line, or on a face under People"),
                None => format!("{what}Drop on a face under People"),
            };
            let galley = painter.layout_no_wrap(text, theme::font(12.0), theme::TEXT_BRIGHT);
            let label = egui::Rect::from_min_size(corner + egui::vec2(0.0, size.y + 6.0), galley.size() + egui::vec2(12.0, 6.0));
            painter.rect_filled(label, 4.0, if self.drop_hint.is_some() { theme::tint(theme::TEAL, 0.85) } else { theme::ELEVATED });
            painter.galley(label.min + egui::vec2(6.0, 3.0), galley, theme::TEXT_BRIGHT);
        }
        if !confirm.is_empty() {
            let touched = freeze::lock(&self.library.people, "the people data").map(|mut p| {
                let t = p.move_photos(&confirm, id);
                p.save();
                t
            });
            self.refresh_names(touched.unwrap_or_default());
            self.maybe_selected.clear();
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !ui.ctx().wants_keyboard_input() && !self.export_open {
            back = true;
        }
        if let Some(new_name) = rename.filter(|n| !n.is_empty()) {
            let (touched, now) = self
                .library
                .people
                .lock()
                .map(|mut p| {
                    let t = p.rename(id, &new_name);
                    p.save();
                    // Naming them as someone else merged them into that person: follow along.
                    let now = p.list().into_iter().find(|(_, n, ..)| n.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&crate::settings::clean_name(&new_name)))).map(|(i, ..)| i);
                    (t, now)
                })
                .unwrap_or_default();
            self.refresh_names(touched);
            if let Some(now) = now {
                self.person_view = Some(now);
            }
            self.person_rename = None;
        }
        if let Some(sure) = confirm_sure {
            let count = freeze::lock(&self.library.people, "the people data").map(|mut p| {
                let n = p.confirm(id, &sure);
                p.save();
                n
            });
            // Out of the check now (the recheck leaves them out from now on).
            if let Some(check) = self.person_check.as_mut().filter(|c| c.id == id) {
                check.doubts.retain(|d| !sure.contains(&d.photo));
            }
            self.person_selected.clear();
            let n = count.unwrap_or(0);
            self.regroup_note = Some((format!("{n} face{} confirmed as {who}.", if n == 1 { "" } else { "s" }), std::time::Instant::now()));
        }
        if !remove.is_empty() {
            let touched = freeze::lock(&self.library.people, "the people data").map(|mut p| {
                let t = p.not_this_person_many(id, &remove.iter().cloned().collect());
                p.save();
                t
            });
            self.refresh_names(touched.unwrap_or_default());
            self.person_selected.clear();
        }
        // The hint is set by the People list each frame while something is dragged over it.
        self.drop_hint = None;
        if back {
            self.person_view = None;
        }
        if let Some(targets) = export {
            self.apply_action(filmstrip::Action::Export(targets), &ctx);
        }
        if let Some(photo) = open {
            // The filmstrip shows this person's photos, with the one opened.
            let photos = self.library.photos_of(id);
            let label = name.clone().unwrap_or_else(|| "Unnamed".to_owned());
            self.filmstrip.show_results(photos, format!("People: {label}"));
            self.person_return = Some((id, label, self.filmstrip.results_serial()));
            self.person_view = None;
            self.start_loading(photo, &ctx);
        }
    }

    /// "Find more": the faces found for person `id`, least sure first, for the user to drop the
    /// wrong ones (× on a card, or pick several) before adding the rest. Dropped faces are noted
    /// as not them, so they are not found again; Undo (under People) takes back what was added.
    fn find_review_ui(&mut self, ui: &mut egui::Ui, id: u32, who: &str) {
        let first = who.split_whitespace().next().unwrap_or("them").to_owned();
        let Some(find) = self.person_find.as_mut() else { return };
        let searching = find.job.is_some();
        // Those once taken out of their photos are kept apart: shown only when asked for.
        let taken_out = find.taken_out;
        let others = find.found.iter().filter(|f| f.rejected != taken_out).count();
        let none = find.found.len() == others;
        let shown: Vec<&people::Found> = find.found.iter().filter(|f| f.rejected == taken_out && !find.dropped.contains(&(f.key.clone(), f.n))).collect();
        let (mut add, mut cancel, mut drop_picked, mut switch) = (false, false, false, false);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if searching {
                ui.add(egui::Spinner::new().size(14.0).color(theme::ACCENT));
                ui.label(egui::RichText::new(format!("Looking through the faces not named yet for {}…", find.what)).font(theme::font(12.5)).color(theme::TEXT_BRIGHT));
            } else if none {
                ui.label(egui::RichText::new(format!("No new clear matches to {} among the faces not named yet.", find.what)).font(theme::font(12.5)).color(theme::TEXT_BRIGHT));
            } else {
                let title = match (taken_out, shown.len()) {
                    (false, 1) => format!("Found 1 face like {}", find.what),
                    (false, n) => format!("Found {n} faces like {}", find.what),
                    (true, 1) => format!("1 face like {}, taken out of their photos before", find.what),
                    (true, n) => format!("{n} faces like {}, taken out of their photos before", find.what),
                };
                ui.label(egui::RichText::new(title).font(theme::bold(13.0)).color(theme::TEXT_BRIGHT));
                if !find.dropped.is_empty() {
                    ui.label(ui::dim(&format!("({} dropped)", find.dropped.len()), 12.0));
                }
                if !shown.is_empty() && ui::button(ui, &format!("Add {} to {first}", shown.len()), egui::vec2(0.0, 24.0), ui::Look::teal(), theme::font(12.0), None).on_hover_text(format!("Put these faces with {first}'s (Undo under People takes them back)")).clicked() {
                    add = true;
                }
                let picked = find.picked.len();
                if picked > 0 && ui::button(ui, &format!("Not {first}: drop {picked}"), egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(format!("Leave the picked faces out; they won't come up as new ones for {first} again (Delete)")).clicked() {
                    drop_picked = true;
                }
            }
            if !searching && !taken_out && others > 0 {
                let label = if others == 1 { "Show 1 taken out before".to_owned() } else { format!("Show {others} taken out before") };
                if ui::button(ui, &label, egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(format!("{others} more look like {first}, but were once taken out of {first}'s photos, or of a group later named {first}. See them, and add the ones that are {first} after all.")).clicked() {
                    switch = true;
                }
            }
            if taken_out && ui::button(ui, "New ones", egui::vec2(0.0, 24.0), ui::Look::ghost(), theme::font(12.0), None).on_hover_text("Back to the faces found that were never taken out").clicked() {
                switch = true;
            }
            if ui::button(ui, if none && !searching { "Back" } else { "Cancel" }, egui::vec2(0.0, 24.0), ui::Look::ghost(), theme::font(12.0), None).on_hover_text("Add nothing; back to their photos").clicked() {
                cancel = true;
            }
        });
        if let Some(folder) = find.outside.as_ref().filter(|_| !searching) {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(format!("{} is not in your library, so most of its photos have not been looked at for faces. Add it under LIBRARY to find {first} there too.", folder.display())).font(theme::font(11.5)).color(theme::ACCENT));
        }
        if !shown.is_empty() {
            ui.add_space(4.0);
            ui.label(ui::dim(&format!("Least sure first. Click × on a face that isn't {first}, or click several and drop them together. The rest are added when you click Add."), 11.5));
        }
        ui.add_space(10.0);
        let mut toggle: Option<(String, u8)> = None;
        let mut drop_one: Option<(String, u8)> = None;
        let pictures = &mut self.people_pictures;
        let face_only = self.person_cards_face;
        egui::ScrollArea::vertical().id_source("person_find").auto_shrink([false, false]).show(ui, |ui| {
            const GAP: f32 = 10.0;
            let card = justified(ui.available_width(), shown.len(), 150.0, GAP);
            let columns = (((ui.available_width() + GAP) / (card + GAP)).floor() as usize).max(1);
            let pitch = egui::vec2(card + GAP, card + 18.0 + 12.0);
            let rows = shown.len().div_ceil(columns);
            let (grid, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), (rows as f32 * pitch.y - 12.0).max(0.0)), egui::Sense::hover());
            let clip = ui.clip_rect();
            for (index, f) in shown.iter().enumerate() {
                let cell = egui::Rect::from_min_size(grid.min + egui::vec2((index % columns) as f32 * pitch.x, (index / columns) as f32 * pitch.y), egui::vec2(card, card + 18.0));
                if !cell.intersects(clip) {
                    continue;
                }
                let face = (f.key.clone(), f.n);
                let picked = find.picked.contains(&face);
                let caption = format!("{:.0}% alike", f.score * 100.0);
                ui.allocate_ui_at_rect(cell, |ui| {
                    let (response, corner) = person_card(ui, pictures, &f.photo, f.area, card, picked, false, CardButton::Remove, &caption, egui::Id::new(("find-face", id, &f.key, f.n)), face_only);
                    if corner {
                        drop_one = Some(face.clone());
                    } else if response.clicked() {
                        toggle = Some(face.clone());
                    }
                    response.on_hover_text(format!("{}\nClick to pick; × if it isn't {first}", f.photo.display()));
                });
            }
        });
        if ui.input(|i| i.key_pressed(egui::Key::Delete)) && !find.picked.is_empty() {
            drop_picked = true;
        }
        if let Some(face) = toggle {
            if !find.picked.remove(&face) {
                find.picked.insert(face);
            }
        }
        if let Some(face) = drop_one {
            find.picked.remove(&face);
            find.dropped.insert(face);
        }
        if drop_picked {
            let picked = std::mem::take(&mut find.picked);
            find.dropped.extend(picked);
        }
        if switch {
            find.taken_out = !find.taken_out;
            find.picked.clear();
        }
        if cancel {
            self.person_find = None;
            return;
        }
        if add {
            let find = self.person_find.take().expect("shown above");
            let (dropped, keep): (Vec<people::Found>, Vec<people::Found>) = find.found.into_iter().filter(|f| f.rejected == taken_out).partition(|f| find.dropped.contains(&(f.key.clone(), f.n)));
            let result = freeze::lock(&self.library.people, "the people data").map(|mut p| {
                freeze::step(format!("adding {} found faces", keep.len()));
                let r = p.add_found(id, &keep, &dropped);
                p.save();
                r
            });
            let (moved, touched, record) = result.unwrap_or_default();
            if moved > 0 {
                people::People::save_regroup_undo(&record);
                self.regroup_undo = true;
            }
            self.refresh_names(touched);
            self.regroup_note = Some((format!("Added {moved} face{} to {first}. Undo puts them back.", if moved == 1 { "" } else { "s" }), std::time::Instant::now()));
        }
    }

    /// Who is in the open photo, by name; × takes a person off it (a wrong match).
    fn photo_people(&mut self, ui: &mut egui::Ui, photo: &Path) {
        let photo = photo.to_path_buf();
        let names = self.store.people(&photo).to_vec();
        if names.is_empty() {
            return;
        }
        ui.add_space(4.0);
        ui.label(ui::dim("People", 11.5));
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for n in &names {
                if ui::button(ui, &format!("{n}  ×"), egui::vec2(0.0, 20.0), ui::Look::bordered(), theme::font(11.5), None).on_hover_text("Not this person: take them off this photo").clicked() {
                    remove = Some(n.clone());
                }
            }
        });
        if let Some(name) = remove {
            let touched = freeze::lock(&self.library.people, "the people data").map(|mut p| {
                let ids: Vec<u32> = p.list().into_iter().filter(|(_, n, _, _)| n.as_deref() == Some(name.as_str())).map(|(id, ..)| id).collect();
                let mut t = Vec::new();
                for id in ids {
                    t.extend(p.not_this_person(id, &photo));
                }
                p.save();
                t
            });
            let touched: Vec<PathBuf> = touched.unwrap_or_default();
            match touched {
                t if !t.is_empty() => self.refresh_names(t),
                // A name typed by hand (not from faces): just take it off.
                _ => {
                    let kept: Vec<String> = names.iter().filter(|n| **n != name).cloned().collect();
                    self.apply_names(&photo, kept);
                }
            }
        }
    }

    /// Keywords of the open photo, or of every selected photo: add words, remove them.
    fn keywords_panel(&mut self, ui: &mut egui::Ui) {
        freeze::step("keywords panel");
        let targets = self.keyword_targets();
        if targets.is_empty() {
            ui.label(ui::dim("Open or select a photo to add keywords.", 12.0));
            return;
        }
        // Their keywords show (and can be changed) once their folders' edits are read.
        let mut unread: Vec<&Path> = targets.iter().filter_map(|t| t.parent()).filter(|d| !self.store.has_folder(d)).collect();
        unread.sort();
        unread.dedup();
        if !unread.is_empty() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(11.0).color(theme::ACCENT));
                ui.label(ui::dim(&format!("Reading the keywords of {} folder{}\u{2026}", unread.len(), if unread.len() == 1 { "" } else { "s" }), 11.5));
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }

        // Every keyword among the targets, with how many of them have it.
        let mut words: Vec<(String, usize)> = Vec::new();
        for t in &targets {
            for w in self.store.keywords(t) {
                match words.iter_mut().find(|(x, _)| x.eq_ignore_ascii_case(w)) {
                    Some((_, n)) => *n += 1,
                    None => words.push((w.clone(), 1)),
                }
            }
        }
        let mut remove = None;
        if words.is_empty() {
            ui.label(ui::dim("No keywords yet.", 12.0));
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for (w, n) in &words {
                    let text = if targets.len() > 1 && *n < targets.len() { format!("{w} ({n} of {})  ×", targets.len()) } else { format!("{w}  ×") };
                    if ui::button(ui, &text, egui::vec2(0.0, 20.0), ui::Look::bordered(), theme::font(11.5), None).on_hover_text("Remove this keyword").clicked() {
                        remove = Some(w.clone());
                    }
                }
            });
        }
        let mut mine = None;
        let mut refuse = None;
        self.automatic_keywords(ui, &targets, &mut mine, &mut refuse);
        if let Some(w) = mine {
            for t in &targets {
                if self.library.automatic(t).iter().any(|a| a.word == w) {
                    let mut all = self.store.keywords(t).to_vec();
                    all.push(w.clone());
                    self.store.set_keywords(t, all);
                    self.library.note(t, self.store.rating(t), self.store.keywords(t), self.store.people(t));
                }
            }
        }
        // (A keyword taken off doesn't come back as an automatic one.)
        if let Some(w) = remove.as_ref().or(refuse.as_ref()) {
            self.library.refuse(&targets, w);
        }
        if let Some(w) = remove {
            for t in &targets {
                let kept: Vec<String> = self.store.keywords(t).iter().filter(|x| !x.eq_ignore_ascii_case(&w)).cloned().collect();
                self.store.set_keywords(t, kept);
                self.library.note(t, self.store.rating(t), self.store.keywords(t), self.store.people(t));
            }
        }
        ui.add_space(4.0);
        let hint = if targets.len() > 1 { format!("Add to the {} selected photos", targets.len()) } else { "Add a keyword".to_owned() };
        let add_people = targets.len() == 1;
        let response = ui.add(egui::TextEdit::singleline(&mut self.keyword_draft).id_source("keyword_draft").hint_text(hint).desired_width(f32::INFINITY));
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let new = develop_engine::keywords::typed_keywords(&self.keyword_draft);
            if !new.is_empty() {
                for t in &targets {
                    let mut all = self.store.keywords(t).to_vec();
                    all.extend(new.iter().cloned());
                    self.store.set_keywords(t, all);
                    self.library.note(t, self.store.rating(t), self.store.keywords(t), self.store.people(t));
                }
            }
            self.keyword_draft.clear();
            response.request_focus();
        }
        if add_people {
            self.keyword_suggestions(ui, &targets[0]);
            self.photo_people(ui, &targets[0]);
        }
    }

    /// The keywords Develop server's looking found for these photos, which aren't theirs: a click
    /// on one makes it a keyword (`mine`), × takes it off for good (`refuse`).
    fn automatic_keywords(&mut self, ui: &mut egui::Ui, targets: &[PathBuf], mine: &mut Option<String>, refuse: &mut Option<String>) {
        let revision = self.library.revision();
        if self.automatic.0 != revision || self.automatic.1 != targets {
            let mut all: Vec<(develop_engine::library::Automatic, usize)> = Vec::new();
            for a in self.library.automatic_of(targets).into_iter().flatten() {
                match all.iter_mut().find(|(x, _)| x.word == a.word) {
                    // (As sure as the least sure of them.)
                    Some((x, n)) => (x.sure, *n) = (x.sure.min(a.sure), *n + 1),
                    None => all.push((a, 1)),
                }
            }
            all.sort_by(|a, b| b.1.cmp(&a.1));
            all.truncate(30);
            self.automatic = (revision, targets.to_vec(), all);
        }
        if self.automatic.2.is_empty() {
            return;
        }
        ui.add_space(4.0);
        ui.label(ui::dim("Automatic", 11.5)).on_hover_text("Found by looking at the photo. Searches find them like your own keywords, but they aren't in your edit files.");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 4.0);
            for (a, n) in &self.automatic.2 {
                let some = if targets.len() > 1 && *n < targets.len() { format!(" ({n} of {})", targets.len()) } else { String::new() };
                let sure = if a.sure >= develop_engine::library::VERY_LIKELY { "" } else { "?" };
                let hover = format!("{} right. Click to make it {} own keyword.", a.how_sure(), if targets.len() > 1 { "these photos'" } else { "the photo's" });
                let text = format!("{}{sure}{some}", a.word);
                // (The × stays beside its word.)
                let wide = ui.painter().layout_no_wrap(text.clone(), theme::font(11.5), egui::Color32::WHITE).size().x + 40.0;
                if wide > ui.available_size_before_wrap().x {
                    ui.end_row();
                }
                if ui::button(ui, &text, egui::vec2(0.0, 20.0), ui::Look::secondary(), theme::font(11.5), None).on_hover_text(hover).clicked() {
                    *mine = Some(a.word.clone());
                }
                if ui::button(ui, "×", egui::vec2(20.0, 20.0), ui::Look::ghost(), theme::font(11.5), None).on_hover_text("Not right: take it off, and keep it off").clicked() {
                    *refuse = Some(a.word.clone());
                }
                ui.add_space(4.0);
            }
        });
    }

    /// The photos the Keywords section works on: those picked in the People view while it is
    /// open, otherwise the filmstrip's selection or the open photo.
    fn keyword_targets(&mut self) -> Vec<PathBuf> {
        if self.person_view.is_some() && !self.person_selected.is_empty() {
            let picked: Vec<PathBuf> = self.person_selected.iter().cloned().collect();
            // Their folders' settings (keywords, people) may not be read yet: read in the
            // background (after Select all, hundreds of folders on a network drive held the
            // window for minutes when read here).
            for dir in picked.iter().filter_map(|p| p.parent()) {
                if !self.store.has_folder(dir) && !self.folders_asked.contains(dir) && !self.folders_wanted.iter().any(|d| d == dir) {
                    self.folders_wanted.push(dir.to_path_buf());
                }
            }
            return picked;
        }
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        self.filmstrip.targets(open.as_deref())
    }

    /// Keywords Develop suggests from the photo's content (CLIP): click one to add it.
    fn keyword_suggestions(&mut self, ui: &mut egui::Ui, photo: &Path) {
        if !clip::available() {
            return;
        }
        // Start working them out for this photo if not done yet.
        if let Some((p, rx)) = &self.suggest_job {
            if let Ok(found) = rx.try_recv() {
                self.suggestions = Some((p.clone(), found));
                self.suggest_job = None;
            }
        }
        let have_for_photo = self.suggestions.as_ref().is_some_and(|(p, _)| p == photo);
        let running_for_photo = self.suggest_job.as_ref().is_some_and(|(p, _)| p == photo);
        if !have_for_photo && !running_for_photo {
            let (tx, rx) = mpsc::channel();
            let (photo_owned, have, ctx) = (photo.to_path_buf(), self.store.keywords(photo).to_vec(), ui.ctx().clone());
            let pictures = self.library.pictures.clone();
            std::thread::spawn(move || {
                let k = people::key(&photo_owned);
                let cached = pictures.lock().ok().and_then(|p| p.get(&k).cloned());
                let found = cached
                    .or_else(|| clip::embed_photo(&photo_owned).ok())
                    .map(|e| clip::suggest(&e).unwrap_or_default())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|(w, _)| !have.iter().any(|h| h.eq_ignore_ascii_case(w)))
                    .collect();
                let _ = tx.send(found);
                ctx.request_repaint();
            });
            self.suggest_job = Some((photo.to_path_buf(), rx));
        }
        let mut have = self.store.keywords(photo).to_vec();
        // (Those found automatically are above already.)
        have.extend(self.automatic.2.iter().map(|(a, _)| a.word.clone()));
        let list: Vec<(String, f32)> = match &self.suggestions {
            Some((p, s)) if p == photo => s.iter().filter(|(w, _)| !have.iter().any(|h| h.eq_ignore_ascii_case(w))).cloned().collect(),
            _ => Vec::new(),
        };
        if running_for_photo {
            ui.label(ui::dim("Looking at the photo for suggestions…", 11.0));
            return;
        }
        if list.is_empty() {
            return;
        }
        ui.add_space(4.0);
        ui.label(ui::dim("Suggested (click to add)", 11.5));
        let mut add = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for (w, _) in &list {
                if ui::button(ui, &format!("+ {w}"), egui::vec2(0.0, 20.0), ui::Look::ghost(), theme::font(11.5), None).on_hover_text("Add this keyword").clicked() {
                    add = Some(w.clone());
                }
            }
        });
        if let Some(w) = add {
            let mut all = self.store.keywords(photo).to_vec();
            all.push(w);
            self.store.set_keywords(photo, all);
            self.library.note(photo, self.store.rating(photo), self.store.keywords(photo), self.store.people(photo));
        }
    }

    /// Which of the panel's groups (Light, Colour, Detail, Effects, Optics) differ from the
    /// photo's defaults, for the dots on their headers.
    fn group_edits(&self) -> [bool; 5] {
        let Some(d) = &self.defaults else { return [false; 5] };
        let now = self.snapshot();
        let v = |i: usize| (now.values[i] - d.values[i]).abs() > 1e-4;
        [
            v(0) || v(1) || v(2) || (5..9).any(v) || now.tint != d.tint || now.curve != d.curve || now.regions != d.regions,
            v(3) || v(4) || now.profile != d.profile || now.mono != d.mono || now.hsl != d.hsl || now.mono_mix != d.mono_mix || now.shadow_fade != d.shadow_fade,
            now.sharpen != d.sharpen || now.denoise != d.denoise,
            now.presence != d.presence,
            now.lens != d.lens || now.transform != d.transform,
        ]
    }

    fn pane_middle(&mut self, ui: &mut egui::Ui) {
        freeze::step("pane middle");
        // Teal while a version is edited, so it is clear which edit the sliders change.
        let amber = if self.editing_version.is_some() { theme::TEAL } else { theme::ACCENT };
        // In the order most photos are worked on: profile, crop, white balance, tone, presence,
        // detail, lens. Retouching comes last, after the darkroom adjustments.
        if std::mem::take(&mut self.sections_reveal) {
            ui::set_section_open("Presets", true);
            ui::set_section_open("Versions", true);
        }
        // Editing a version: say so at the top, with the way back to the photo's main edit.
        if let Some((_, name)) = self.editing_version.clone() {
            let mut back = false;
            egui::Frame::none()
                .fill(theme::SELECTED)
                .stroke(egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.55)))
                .rounding(6.0)
                .inner_margin(egui::Margin::symmetric(10.0, 7.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(format!("Editing {name}")).font(theme::bold(12.0)).color(theme::TEAL));
                            ui.label(egui::RichText::new("Changes save to this version").font(theme::font(11.0)).color(theme::TEXT));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            back = ui::button(ui, "Main edit", egui::vec2(78.0, 24.0), ui::Look::bordered(), theme::font(11.5), None)
                                .on_hover_text("Back to the photo's own edit (or click the photo's card in the filmstrip)")
                                .clicked();
                        });
                    });
                });
            if back {
                self.edit_main();
            }
            ui.add_space(6.0);
        }
        // Selection mode: while a mask is being painted, its name and Done at the top, its
        // sliders next, and the adjustments for the whole photo folded underneath.
        let selected = self.mask_selected.filter(|&i| self.mask_tool && i < self.masks.len());
        if selected.is_some() && !self.mask_panel_on {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        self.mask_panel_on = selected.is_some();
        if let Some(i) = selected {
            let name = self.masks[i].name.clone();
            let mut done = false;
            ui::pill(ui, theme::SELECTED, egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.45)), 6.0, egui::Margin::symmetric(10.0, 6.0), |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("Editing: {name}")).font(theme::bold(13.0)).color(theme::TEAL));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui::button(ui, "Done", egui::vec2(64.0, 24.0), ui::Look::teal(), theme::font(12.0), None).on_hover_text("K. Back to editing the whole photo").clicked() {
                            done = true;
                        }
                    });
                });
            });
            ui.add_space(6.0);
            if done {
                self.set_mask_tool(false);
            }
            ui::section(ui, "Masks", false, "Sliders that change only the parts of the photo you paint or draw  (K)", |ui| self.mask_panel(ui));
            ui::section(ui, "Whole photo", false, "The adjustments that change the whole photo, folded while you work on a mask", |ui| self.pane_adjustments(ui, amber, true));
        } else {
            self.pane_adjustments(ui, amber, false);
        }
    }

    /// The edit panel's adjustments for the whole photo (see pane_middle). With `selection`,
    /// a mask is being worked on and its section is shown above instead.
    fn pane_adjustments(&mut self, ui: &mut egui::Ui, amber: egui::Color32, selection: bool) {
        ui::section(ui, "Versions", false, "Versions of this photo's edit: click one to edit it, saved as you go", |ui| self.versions_panel(ui));
        ui::section(ui, "Presets", false, "Save the current look as a preset, and apply presets to the open or selected photos", |ui| self.presets_panel(ui));
        ui::section(ui, "Auto", true, "One-click looks, worked out for each photo", |ui| self.auto_panel(ui));
        // The adjustments, in five groups in the order most photos are worked on; one open
        // at a time, a dot on each group with edits.
        let edited = self.group_edits();
        if self.curve_reveal || self.transform_reveal {
            ui::open_group(if self.curve_reveal { "Light" } else { "Optics" });
        }
        ui::group(ui, "Light", edited[0], |ui| {
            Self::sub_heading(ui, "White balance");
            let as_shot = self.loaded.as_ref().map(|l| l.color.as_shot_kelvin);
            // Kelvin only when the file states its white balance (raws); for a JPEG, HEIC, PNG or
            // TIFF the Temperature is shown as warmer (+) or cooler (-) than the picture is.
            // Kelvin is what the edit stores either way.
            let stated = self.loaded.as_ref().is_none_or(|l| l.color.kelvin_stated);
            let a = &mut self.adjust;
            if stated {
                ui::pro_slider_with(ui, "Temp", &mut a.kelvin, KELVIN_MIN..=KELVIN_MAX, as_shot.unwrap_or(KELVIN_DEFAULT), " K", amber, 0, 10.0, false);
            } else {
                let shot = as_shot.unwrap_or(KELVIN_DEFAULT);
                let mut relative = color::relative_from_kelvin(a.kelvin, shot).round().clamp(-100.0, 100.0);
                let before = relative;
                ui::pro_slider_with(ui, "Temp", &mut relative, -100.0..=100.0, 0.0, "", amber, 0, 1.0, false);
                if relative != before {
                    a.kelvin = color::kelvin_from_relative(relative, shot);
                }
            }
            let mut pick = None;
            ui.columns(3, |columns| {
                let width = columns[0].available_width();
                let look = if self.wb_pick { ui::Look::teal() } else { ui::Look::bordered() };
                if columns[0]
                    .add_enabled_ui(self.loaded.is_some(), |ui| ui::button(ui, "Pick", egui::vec2(width, 24.0), look, theme::font(12.0), None))
                    .inner
                    .on_hover_text("W. Click something on the picture that should be neutral gray or white")
                    .clicked()
                {
                    pick = Some(!self.wb_pick);
                }
                let width = columns[1].available_width();
                if columns[1].add_enabled_ui(as_shot.is_some(), |ui| ui::button(ui, "As Shot", egui::vec2(width, 24.0), ui::Look::bordered(), theme::font(12.0), None)).inner.clicked() {
                    a.kelvin = as_shot.unwrap_or(KELVIN_DEFAULT);
                    self.tint = 0.0;
                }
                // Daylight in Kelvin means nothing for a picture that states no white balance.
                let width = columns[2].available_width();
                if stated && ui::button(&mut columns[2], "5500 K", egui::vec2(width, 24.0), ui::Look::bordered(), theme::font(12.0), None).clicked() {
                    a.kelvin = KELVIN_DEFAULT;
                }
            });
            if let Some(on) = pick {
                self.set_wb_pick(on);
            }
            ui.add_space(4.0);
            let ready = self.loaded.is_some() && self.loading.is_none();
            let mut run = None;
            ui.columns(2, |columns| {
                let width = columns[0].available_width();
                if columns[0]
                    .add_enabled_ui(ready, |ui| ui::button(ui, "Auto", egui::vec2(width, 24.0), ui::Look::bordered(), theme::font(12.0), None))
                    .inner
                    .on_hover_text("Set the white balance from the gray and white parts of the picture, or, when there is almost nothing gray (firelight, tungsten), from people's skin. Exposure is not changed; Undo goes back.")
                    .clicked()
                {
                    run = Some(false);
                }
                let width = columns[1].available_width();
                if columns[1]
                    .add_enabled_ui(ready, |ui| ui::button(ui, "Skin", egui::vec2(width, 24.0), ui::Look::bordered(), theme::font(12.0), None))
                    .inner
                    .on_hover_text("Set the white balance so the people's skin looks natural, whatever the rest of the picture shows: temperature for how strongly colored the skin is, tint for its hue. Needs a face. Exposure is not changed; Undo goes back.")
                    .clicked()
                {
                    run = Some(true);
                }
            });
            if let Some(skin_only) = run {
                self.auto_white_balance(skin_only);
            }
            if let Some(note) = &self.auto_wb_note {
                ui.add(egui::Label::new(egui::RichText::new(note).font(theme::font(11.0)).color(theme::TEXT_HEADER)).wrap(true));
            }
            ui.add_space(8.0);
            ui::pro_slider(ui, "Tint", &mut self.tint, -150.0..=150.0, 0.0, "", amber);
            Self::sub_heading(ui, "Tone");
            let a = &mut self.adjust;
            ui::pro_slider(ui, "Exposure", &mut a.exposure, -5.0..=5.0, 0.0, " EV", amber);
            // Shown on a -100..100 scale; stored as a factor (+-100 is 2^(+-0.5)).
            let mut contrast = (CONTRAST_UNITS * a.contrast.max(0.01).log2()).clamp(-100.0, 100.0);
            if ui::pro_slider(ui, "Contrast", &mut contrast, -100.0..=100.0, 0.0, "", amber) {
                a.contrast = (contrast / CONTRAST_UNITS).exp2();
            }
            ui::pro_slider(ui, "Highlights", &mut a.highlights, -100.0..=100.0, 0.0, "", amber);
            ui::pro_slider(ui, "Shadows", &mut a.shadows, -100.0..=100.0, 0.0, "", amber);
            ui::pro_slider(ui, "Whites", &mut a.whites, -100.0..=100.0, 0.0, "", amber);
            ui::pro_slider(ui, "Blacks", &mut a.blacks, -100.0..=100.0, 0.0, "", amber);
            if std::mem::take(&mut self.curve_reveal) {
                ui.scroll_to_cursor(Some(egui::Align::Min));
            }
            ui::section(ui, "Tone Curve", true, "Click the curve to add a point, drag points, double-click a point to remove it", |ui| self.curve_panel(ui));
        });
        ui::group(ui, "Color", edited[1], |ui| {
            // Colour or black & white treatment.
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Treatment").color(theme::TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.selectable_value(&mut self.mono, true, "Black & White").on_hover_text("Black and white, with a B&W mix that sets how bright each color becomes");
                    ui.selectable_value(&mut self.mono, false, "Color");
                });
            });
            ui.add_space(2.0);
            let is_raw = self.input_mode != 2;
            ui.add_enabled_ui(is_raw, |ui| {
                ui.horizontal(|ui| {
                    let selected = match self.profile {
                        _ if !is_raw => "Picture (sRGB)".to_owned(),
                        Profile::Linear => "Linear".to_owned(),
                        Profile::Standard => "Standard (built-in)".to_owned(),
                        Profile::Develop => "Develop".to_owned(),
                        Profile::Dcp(i) => self.dcps.get(i).map_or_else(|| "Standard (built-in)".to_owned(), |(l, _, _)| edit::profile_title(l).to_owned()),
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().interact_size.y = 24.0;
                        egui::ComboBox::from_id_source("profile").selected_text(selected).width(ui.available_width()).show_ui(ui, |ui| {
                            let hint = match &self.own_profile {
                                Some(own) if !own.is_general() => "Develop's own color, from measurements of this camera or a close relative. Natural contrast, with highlights that blend into white",
                                _ => "Develop's own color, with a general correction for cameras that have not been measured. Natural contrast, with highlights that blend into white",
                            };
                            ui.selectable_value(&mut self.profile, Profile::Develop, "Develop").on_hover_text(hint);
                            ui.separator();
                            for (i, (label, _, _)) in self.dcps.iter().enumerate() {
                                ui.selectable_value(&mut self.profile, Profile::Dcp(i), edit::profile_title(label))
                                    .on_hover_text("Camera profile installed on this computer");
                            }
                            if !self.dcps.is_empty() {
                                ui.separator();
                            }
                            ui.selectable_value(&mut self.profile, Profile::Standard, "Standard (built-in)")
                                .on_hover_text("Built-in base tone curve, no camera color tables");
                            ui.selectable_value(&mut self.profile, Profile::Linear, "Linear")
                                .on_hover_text("No base curve: flat, dark, exactly what the sensor recorded");
                        });
                    });
                });
            });
            if is_raw && self.profile == Profile::Develop {
                ui.add_space(4.0);
                ui::pro_slider(ui, "Shadow Fade", &mut self.shadow_fade, 0.0..=100.0, settings::SHADOW_FADE_DEFAULT, "", theme::ACCENT);
            }
            ui.add_space(6.0);
            let a = &mut self.adjust;
            // No colour to adjust in black & white.
            ui.add_enabled_ui(!self.mono, |ui| {
                ui::pro_slider(ui, "Vibrance", &mut a.vibrance, -100.0..=100.0, 0.0, "", amber);
                ui::pro_slider(ui, "Saturation", &mut a.saturation, -100.0..=100.0, 0.0, "", amber);
            });
            if self.mono {
                ui::section(ui, "B&W Mix", true, "How bright each color becomes in black and white", |ui| self.mono_panel(ui));
            } else {
                ui::section(ui, "Color Mixer", true, "Hue, saturation and luminance of eight colors", |ui| self.mixer_panel(ui));
            }
        });
        ui::group(ui, "Detail", edited[2], |ui| {
            let has_model = denoise::model_path(denoise::Model::Bayer).is_some() || denoise::model_path(denoise::Model::Linear).is_some();
            let mut on = self.denoise;
            let can_switch = self.loaded.is_some() && self.loading.is_none() && self.batch.is_none() && self.can_denoise;
            let hint = "Cleans noise from the sensor data with the RawNIND model. Takes a moment each time the photo is opened; the sliders stay live afterward.";
            let flipped = ui
                .add_enabled_ui(can_switch, |ui| ui::toggle(ui, &mut on, "AI Denoise"))
                .inner
                .on_hover_text(hint)
                .on_disabled_hover_text("Works on raw photos when the model files are installed")
                .changed();
            if flipped {
                self.denoise_override = Some(on);
                self.reload = true;
            }
            if self.denoise {
                // How much of AI Denoise's result to keep: less leaves some of the grain. The
                // photo is opened again once the slider is let go.
                ui.add_enabled_ui(can_switch, |ui| {
                    ui::pro_slider(ui, "Amount", &mut self.denoise_amount, 0.0..=100.0, settings::DENOISE_AMOUNT_DEFAULT, "", amber);
                });
                let held = ui.input(|i| i.pointer.any_down());
                if !held && can_switch && (self.denoise_amount - self.denoise_amount_used).abs() >= 0.5 {
                    self.denoise_override = Some(true);
                    self.reload = true;
                }
            }
            if !has_model {
                ui.label(ui::dim("Model files not found (models/rawnind_bayer.onnx, rawnind_linear.onnx).", 11.5));
            }
            ui.add_space(8.0);
            let [amount, radius, detail, masking, luminance, colour, lum_detail, lum_contrast, colour_detail, smoothness] = &mut self.sharpen;
            let defaults = settings::SHARPEN_DEFAULT;
            ui::pro_slider(ui, "Sharpening", amount, 0.0..=150.0, defaults[0], "", amber);
            ui::pro_slider_with(ui, "Radius", radius, 0.5..=3.0, defaults[1], " px", amber, 1, 0.1, true);
            ui::pro_slider(ui, "Detail", detail, 0.0..=100.0, defaults[2], "", amber);
            ui::pro_slider(ui, "Masking", masking, 0.0..=100.0, defaults[3], "", amber);
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Noise Reduction").font(theme::font(12.0)).color(theme::TEXT_HEADER))
                .on_hover_text("Works on every photo, JPEGs and other pictures included (AI Denoise is for raw files).");
            ui::pro_slider(ui, "Luminance", luminance, 0.0..=100.0, defaults[4], "", amber);
            // Each slider's Detail / Contrast / Smoothness only acts (and is only
            // enabled) once its amount is above 0.
            let lum_on = *luminance > 0.0;
            ui.add_enabled_ui(lum_on, |ui| {
                ui::pro_slider(ui, "Detail", lum_detail, 0.0..=100.0, defaults[6], "", amber);
                ui::pro_slider(ui, "Contrast", lum_contrast, 0.0..=100.0, defaults[7], "", amber);
            });
            ui.add_space(4.0);
            ui::pro_slider(ui, "Color", colour, 0.0..=100.0, defaults[5], "", amber);
            let colour_on = *colour > 0.0;
            ui.add_enabled_ui(colour_on, |ui| {
                ui::pro_slider(ui, "Detail", colour_detail, 0.0..=100.0, defaults[8], "", amber);
                ui::pro_slider(ui, "Smoothness", smoothness, 0.0..=100.0, defaults[9], "", amber);
            });
        });
        ui::group(ui, "Effects", edited[3], |ui| {
            let [texture, clarity, dehaze] = &mut self.presence;
            ui::pro_slider_with(ui, "Texture", texture, -100.0..=100.0, 0.0, "", amber, 0, 1.0, false);
            ui::pro_slider_with(ui, "Clarity", clarity, -100.0..=100.0, 0.0, "", amber, 0, 1.0, false);
            ui::pro_slider_with(ui, "Dehaze", dehaze, -100.0..=100.0, 0.0, "", amber, 0, 1.0, false);
        });
        let reveal = std::mem::take(&mut self.transform_reveal);
        if reveal {
            ui::set_section_open("Transform", true);
        }
        ui::group(ui, "Optics", edited[4], |ui| {
            ui::section(ui, "Lens Correction", false, "Lens profiles (Lensfun XML or the camera's own data) and manual distortion, fringe and vignette", |ui| self.lens_panel(ui));
            ui::section(ui, "Transform", false, "Perspective correction: Upright, Guided lines, and the Vertical, Horizontal, Aspect, Scale and offset sliders", |ui| self.transform_panel(ui));
            if reveal {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
        });
        ui::section(ui, "Crop", false, "Crop, straighten and aspect ratio  (R)", |ui| self.crop_panel(ui));

        // Switching the brush on opens this section and scrolls it into view.
        let reveal = std::mem::take(&mut self.mask_reveal);
        if reveal {
            ui::set_section_open("Masks", true);
        }
        if !selection {
            ui::section(ui, "Masks", false, "Sliders that change only the parts of the photo you paint or draw  (K)", |ui| self.mask_panel(ui));
            if reveal {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
        }

        // Switching the spot tool on opens this section and scrolls it into view.
        let reveal = std::mem::take(&mut self.spot_reveal);
        if reveal {
            ui::set_section_open("Heal", true);
        }
        ui::section(ui, "Heal", false, "Remove dust spots and blemishes by healing or cloning  (Q)", |ui| self.spot_panel(ui));
        if reveal {
            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
        }
        if !selection {
            let reveal = std::mem::take(&mut self.remove.reveal);
            if reveal {
                ui::set_section_open("Remove", true);
            }
            ui::section(ui, "Remove", false, "Paint over something to take it out of the photo; the place is filled in", |ui| self.remove_panel(ui));
            if reveal {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
        }
    }

    /// True when this lens's distortion is corrected even with profile corrections
    /// off: Nikon Z, Panasonic, Olympus / OM System and Fujifilm cameras carry the correction
    /// in the raw file. The Lensfun profile stands in for that data
    /// (distortion only, no vignetting).
    fn builtin_distortion(&self, loaded: &Loaded) -> bool {
        self.edit_frame(loaded).builtin_distortion()
    }

    /// Which lens correction applies to the open photo with these settings.
    fn lens_active(&self, settings: &lens::LensSettings, loaded: &Loaded) -> lens::Active {
        self.edit_frame(loaded).lens_active(settings)
    }

    /// Read the Lensfun folders again and match the open photo.
    fn reload_lenses(&mut self) {
        self.lens_db = lens::Database::load();
        self.lens_auto = self.loaded.as_ref().and_then(|l| self.lens_db.auto_match(&l.exif));
    }

    /// A small uppercase label inside a section.
    fn sub_heading(ui: &mut egui::Ui, text: &str) {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(text.to_uppercase()).font(theme::bold(10.5)).color(theme::FADED));
        ui.add_space(2.0);
    }

    /// The "Lens Correction" section.
    fn lens_panel(&mut self, ui: &mut egui::Ui) {
        let amber = theme::ACCENT;
        let loaded_exif = self.loaded.as_ref().map(|l| l.exif.clone());
        let has_embedded = self.loaded.as_ref().is_some_and(|l| l.embedded.is_some());

        let mut enabled = self.lens.enabled;
        if ui::toggle(ui, &mut enabled, "Enable Profile Corrections").changed() {
            self.lens.enabled = enabled;
        }
        ui.add_space(4.0);
        ui.add_enabled_ui(self.lens.enabled, |ui| {
            let row = |ui: &mut egui::Ui, label: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(label).color(theme::TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().interact_size.y = 24.0;
                        add(ui);
                    });
                });
            };
            row(ui, "Source", &mut |ui| {
                egui::ComboBox::from_id_source("lens_source").selected_text(self.lens.source.label()).width(176.0).show_ui(ui, |ui| {
                    for source in lens::Source::ALL {
                        ui.selectable_value(&mut self.lens.source, source, source.label());
                    }
                });
            });

            // Make, Model, Profile: the Lensfun entry in use (automatic unless one is chosen).
            let current = if self.lens.profile.is_empty() { self.lens_auto } else { self.lens_db.find_key(&self.lens.profile) };
            let current_lens = current.map(|i| self.lens_db.lenses[i].clone());
            let make = self.lens_make_pick.clone().or_else(|| current_lens.as_ref().map(|l| l.maker.clone()));
            let auto = self.lens.profile.is_empty();
            let mut choose: Option<String> = None; // Some("") = automatic
            let makers = self.lens_db.makers();
            row(ui, "Make", &mut |ui| {
                let shown = match (&make, auto) {
                    (Some(m), true) => format!("{m} (auto)"),
                    (Some(m), false) => m.clone(),
                    (None, _) => "Auto".to_owned(),
                };
                egui::ComboBox::from_id_source("lens_make").selected_text(shown).width(176.0).show_ui(ui, |ui| {
                    if ui.selectable_label(auto, "Auto").clicked() {
                        choose = Some(String::new());
                    }
                    for m in &makers {
                        if ui.selectable_label(make.as_deref() == Some(m.as_str()), m).clicked() {
                            self.lens_make_pick = Some(m.clone());
                        }
                    }
                });
            });
            let models: Vec<(String, String)> = match &make {
                Some(m) => {
                    let mut list: Vec<(String, String)> = self.lens_db.lenses.iter().filter(|l| &l.maker == m).map(|l| (l.model.clone(), l.key())).collect();
                    list.dedup_by(|a, b| a.0 == b.0);
                    list
                }
                None => Vec::new(),
            };
            row(ui, "Model", &mut |ui| {
                let shown = current_lens.as_ref().filter(|l| Some(&l.maker) == make.as_ref()).map_or_else(|| "—".to_owned(), |l| l.model.clone());
                egui::ComboBox::from_id_source("lens_model").selected_text(shown).width(176.0).show_ui(ui, |ui| {
                    if models.is_empty() {
                        ui.label(ui::dim("No lenses", 12.0));
                    }
                    for (model, key) in &models {
                        let selected = current_lens.as_ref().is_some_and(|l| &l.model == model);
                        if ui.selectable_label(selected, model).clicked() {
                            choose = Some(key.clone());
                        }
                    }
                });
            });
            let variants: Vec<lens::Lens> = match &current_lens {
                Some(c) => self.lens_db.lenses.iter().filter(|l| l.maker == c.maker && l.model == c.model).cloned().collect(),
                None => Vec::new(),
            };
            row(ui, "Profile", &mut |ui| {
                let label = |l: &lens::Lens| format!("{} — {}", l.file.trim_end_matches(".xml"), l.mounts.first().cloned().unwrap_or_default());
                let shown = current_lens.as_ref().map_or_else(|| "None".to_owned(), label);
                egui::ComboBox::from_id_source("lens_profile").selected_text(shown).width(176.0).show_ui(ui, |ui| {
                    for v in &variants {
                        let selected = current_lens.as_ref().is_some_and(|c| c.key() == v.key());
                        if ui.selectable_label(selected, label(v)).on_hover_text(v.contents()).clicked() {
                            choose = Some(v.key());
                        }
                    }
                });
            });
            if let Some(key) = choose {
                if key.is_empty() {
                    self.lens_make_pick = None;
                }
                self.lens.profile = key;
            }

            // What is being applied, and where the profiles come from.
            let status = match self.loaded.as_ref().map(|l| self.lens_active(&self.lens, l)) {
                Some(lens::Active::Lensfun(i)) => {
                    let l = &self.lens_db.lenses[i];
                    let at = loaded_exif.as_ref().map_or(String::new(), |e| if e.focal > 0.0 { format!(" at {:.0} mm", e.focal) } else { String::new() });
                    (format!("Lensfun: {} {}{at}", l.maker, l.model), theme::TEAL, l.contents())
                }
                Some(lens::Active::Embedded) => ("Camera embedded corrections".to_owned(), theme::TEAL, "distortion, chromatic aberration, vignetting".to_owned()),
                _ => {
                    let lens_name = loaded_exif.as_ref().map(|e| e.lens_model.clone()).filter(|m| !m.is_empty()).unwrap_or_else(|| "this lens".to_owned());
                    (format!("No profile for {lens_name}"), theme::FADED, if has_embedded { "The camera's embedded corrections are available".to_owned() } else { String::new() })
                }
            };
            ui.add(egui::Label::new(egui::RichText::new(status.0).font(theme::font(11.5)).color(status.1)).truncate(true)).on_hover_text(status.2);
        });

        ui.horizontal(|ui| {
            let files = self.lens_db.files;
            let text = format!("{files} Lensfun file{} • {} lenses", if files == 1 { "" } else { "s" }, self.lens_db.lenses.len());
            ui.label(ui::dim(text, 11.5)).on_hover_text(self.lens_db.folders.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\n"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::icon_button(ui, ui::Icon::Folder, 22.0, ui::Look::ghost()).on_hover_text("Open the Lensfun folder: drop Lensfun .xml files there, then reload").clicked() {
                    if let Some(dir) = self.lens_db.folder_to_open() {
                        let _ = std::fs::create_dir_all(&dir);
                        let opener = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
                        let _ = std::process::Command::new(opener).arg(&dir).spawn();
                    }
                }
                if ui::icon_button(ui, ui::Icon::Refresh, 22.0, ui::Look::ghost()).on_hover_text("Reload the Lensfun files").clicked() {
                    self.reload_lenses();
                }
            });
        });
        if !self.lens_db.problems.is_empty() {
            ui.label(egui::RichText::new(format!("{} file(s) could not be read", self.lens_db.problems.len())).font(theme::font(11.5)).color(ui.visuals().error_fg_color))
                .on_hover_text(self.lens_db.problems.join("\n"));
        }

        if !self.lens.enabled && self.loaded.as_ref().is_some_and(|l| self.builtin_distortion(l)) {
            ui.label(egui::RichText::new("Built-in distortion correction is applied automatically for this camera").font(theme::font(11.5)).color(theme::FADED));
        }
        let active = self.loaded.as_ref().map(|l| self.lens_active(&self.lens, l));
        if !matches!(active, None | Some(lens::Active::None)) {
            ui.add_space(6.0);
            ui::pro_slider(ui, "Profile Distortion", &mut self.lens.profile_distortion, 0.0..=200.0, 100.0, "%", amber);
            ui::pro_slider(ui, "Profile Vignetting", &mut self.lens.profile_vignetting, 0.0..=200.0, 100.0, "%", amber);
        }

        Self::sub_heading(ui, "Distortion");
        ui::pro_slider(ui, "Distortion", &mut self.lens.distortion, -100.0..=100.0, 0.0, "", amber);
        let mut constrain = self.lens.constrain;
        if ui::toggle(ui, &mut constrain, "Constrain Crop").on_hover_text("Enlarge just enough that corrections never show empty borders").changed() {
            self.lens.constrain = constrain;
        }
        ui.add_space(6.0);

        Self::sub_heading(ui, "Defringe");
        ui::pro_slider_with(ui, "Red / Cyan", &mut self.lens.red_cyan, -100.0..=100.0, 0.0, "", amber, 0, 1.0, false);
        ui::pro_slider_with(ui, "Blue / Yellow", &mut self.lens.blue_yellow, -100.0..=100.0, 0.0, "", amber, 0, 1.0, false);
        ui::pro_slider_with(ui, "Purple Amount", &mut self.lens.purple_amount, 0.0..=100.0, 0.0, "", amber, 0, 1.0, true);
        ui::pro_slider_with(ui, "Purple Hue", &mut self.lens.purple_hue, 0.0..=100.0, 50.0, "", amber, 0, 1.0, true);
        ui::pro_slider_with(ui, "Green Amount", &mut self.lens.green_amount, 0.0..=100.0, 0.0, "", amber, 0, 1.0, true);
        ui::pro_slider_with(ui, "Green Hue", &mut self.lens.green_hue, 0.0..=100.0, 50.0, "", amber, 0, 1.0, true);

        Self::sub_heading(ui, "Vignette");
        ui::pro_slider_with(ui, "Amount", &mut self.lens.vignette, -100.0..=100.0, 0.0, "", amber, 0, 1.0, false);
        ui::pro_slider_with(ui, "Midpoint", &mut self.lens.midpoint, 0.0..=100.0, 50.0, "", amber, 0, 1.0, true);
    }



    /// Right pane, pinned at the bottom: Export.
    fn pane_bottom(&mut self, ui: &mut egui::Ui) {
        freeze::step("pane bottom");
        let count = self.export_targets().len();
        let label = if count > 1 { format!("Export {count} photos…") } else { "Export…".to_owned() };
        let width = ui.available_width();
        let clicked = ui
            .add_enabled_ui(self.loaded.is_some(), |ui| ui::button(ui, &label, egui::vec2(width, 32.0), ui::Look::primary(), theme::bold(13.5), None))
            .inner
            .on_hover_text("Ctrl+E")
            .clicked();
        if clicked {
            self.export_open = true;
        }
    }

    /// The floating strip at the bottom-left of the canvas: zoom, before/after, clipping.
    fn canvas_hud(&mut self, ui: &mut egui::Ui, outer: egui::Rect, zoom: f32) {
        freeze::step("canvas hud");
        let at = egui::Rect::from_min_size(outer.left_bottom() + egui::vec2(16.0, -46.0), egui::vec2(430.0, 30.0));
        let fill = egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xE6);
        let border = egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(20));
        ui.allocate_ui_at_rect(at, |ui| {
            ui::pill(ui, fill, border, 6.0, egui::Margin::symmetric(4.0, 3.0), |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let label = if self.zoom.is_none() { format!("Fit ({:.0}%)", zoom * 100.0) } else { format!("{:.0}%", zoom * 100.0) };
                    if ui::hud_item(ui, &label, theme::mono(11.5), theme::TEAL, false, None).on_hover_text("Switch between fit and 100%").clicked() {
                        self.zoom = if self.zoom.is_some() { None } else { Some(1.0) };
                    }
                    ui::vdivider(ui);
                    if ui::hud_item(ui, "A/B Split", theme::font(12.0), theme::TEXT, self.ab_split, None)
                        .on_hover_text("Before on the left, after on the right; drag the divider")
                        .clicked()
                    {
                        self.ab_split = !self.ab_split;
                    }
                    ui::vdivider(ui);
                    if ui::hud_item(ui, "Clipping", theme::font(12.0), theme::TEXT, self.clipping, Some(theme::ACCENT))
                        .on_hover_text("Mark blown highlights in red (all channels) or amber (some), and crushed blacks in blue")
                        .clicked()
                    {
                        self.clipping = !self.clipping;
                    }
                    ui::vdivider(ui);
                    if ui::hud_item(ui, "Faces", theme::font(12.0), theme::TEXT, self.show_faces, Some(theme::TEAL))
                        .on_hover_text("F. Show the faces found in this photo; click a face to name it")
                        .clicked()
                    {
                        self.show_faces = !self.show_faces;
                        self.face_naming = None;
                    }
                });
            });
        });
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        freeze::step("viewport");
        let (outer, response) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        // The photo keeps a margin from the panel edges; nothing is drawn around it.
        let rect = outer.shrink(16.0);
        // Right-click: copy / paste settings and rating, as in the filmstrip.
        if let Some(path) = self.loaded.as_ref().map(|l| l.path.clone()) {
            let targets = self.filmstrip.targets_for(&path);
            let can_paste = self.clipboard.is_some();
            response.context_menu(|ui| {
                if let Some(action) = filmstrip::edit_menu(ui, &path, &targets, true, can_paste, targets.iter().any(|t| self.store.checks(t).stars > 0)) {
                    self.menu_action = Some(action);
                }
            });
        }
        let overlay = *self.overlay_on();
        let Some(loaded) = &self.loaded else {
            let text = if self.loading.is_some() { "Opening…" } else { "Choose a folder on the left, or drop a photo here" };
            ui.painter().text(outer.center(), egui::Align2::CENTER_CENTER, text, theme::font(15.0), theme::FADED);
            return;
        };
        if rect.width() < 2.0 || rect.height() < 2.0 {
            return;
        }
        if self.crop_mode {
            self.spot_tool = false;
            self.spot_paint = None;
            self.mask_tool = false;
            self.mask_paint = None;
            self.mask_areas.reset();
            self.guide_tool = false;
            self.crop_viewport(ui, rect, &response);
            return;
        }

        let ppp = ui.ctx().pixels_per_point();
        let view_px = rect.size() * ppp;
        // What is shown is the cropped picture; zoom and pan work within it.
        let cropped = self.crop_region();
        let dims = if self.quarter_turns % 2 == 1 {
            egui::vec2(loaded.height * cropped[2], loaded.width * cropped[3])
        } else {
            egui::vec2(loaded.width * cropped[2], loaded.height * cropped[3])
        };
        let fit = (view_px.x / dims.x).min(view_px.y / dims.y);
        let max_zoom = fit.max(16.0);
        let mut zoom = self.zoom.unwrap_or(fit).clamp(fit, max_zoom);
        let half = egui::vec2(0.5, 0.5);
        // White balance eyedropper: a click sets the white balance that makes that spot neutral.
        if self.wb_pick {
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            if response.clicked() {
                if let Some(p) = response.interact_pointer_pos() {
                    let t = self.spot_map(loaded, rect, view_px / (dims * zoom), cropped).to_texture(p);
                    if (0.0..=1.0).contains(&t[0]) && (0.0..=1.0).contains(&t[1]) {
                        let sample = self.spot_preview.average(t[0], t[1], 2);
                        match loaded.color.neutral_for(sample) {
                            Some((kelvin, tint)) => {
                                self.adjust.kelvin = kelvin;
                                self.tint = tint;
                                self.wb_pick = false;
                            }
                            None => self.error = Some("That spot is too dark or too bright to set the white balance from; pick a mid gray or a light area that isn't blown out.".to_owned()),
                        }
                    }
                }
            }
        }
        // Spot tool: clicks add and select spots, drags move them (before panning sees them).
        if self.spot_tool {
            let map = self.spot_map(loaded, rect, view_px / (dims * zoom), cropped);
            // Space held (or the middle button) pans instead of painting.
            let pan = ui.input(|i| i.key_down(egui::Key::Space));
            let mut io = SpotInput { spots: &mut self.spots, selected: &mut self.spot_selected, drag: &mut self.spot_drag, paint: &mut self.spot_paint, grids: &self.heal_grids };
            io.handle(&self.spot_brush, &self.spot_preview, ui, &response, &map, pan);
        }
        if self.remove.on {
            let map = self.spot_map(loaded, rect, view_px / (dims * zoom), cropped);
            let pan = ui.input(|i| i.key_down(egui::Key::Space));
            self.remove.input(ui, &response, &map, pan);
        }
        // Guided Upright: drags draw guide lines.
        if self.guide_tool {
            let map = self.spot_map(loaded, rect, view_px / (dims * zoom), cropped);
            let pan = ui.input(|i| i.key_down(egui::Key::Space));
            Self::guide_input(&mut self.guides, &mut self.guide_drag, &mut self.upright_wanted, ui, &response, &map, pan);
        }
        // Mask brush: drags paint, clicks dab (before panning sees them).
        if self.mask_tool {
            let map = self.spot_map(loaded, rect, view_px / (dims * zoom), cropped);
            let pan = ui.input(|i| i.key_down(egui::Key::Space));
            if self.mask_areas.tool != Tool::Brush {
                let feather = masks::Stroke::brush().feather;
                self.mask_areas.handle(&mut self.masks, &mut self.mask_selected, feather, ui, &response, &map, pan);
            } else {
                let mut io = MaskInput {
                    masks: &mut self.masks,
                    selected: &mut self.mask_selected,
                    paint: &mut self.mask_paint,
                    state: &self.mask_state,
                    preview: &self.spot_preview,
                };
                io.handle(&self.mask_brush, ui, &response, &map, pan);
            }
        }
        // Offset of the pointer from the viewport centre, in viewport fractions.
        let pointer = response.hover_pos().map_or(egui::Vec2::ZERO, |p| (p - rect.min) / rect.size() - half);

        // Zoom about the pointer.
        let mut factor = 1.0;
        if response.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            factor = (scroll * 0.0025).exp() * pinch;
        }
        let mut target = None;
        if factor != 1.0 {
            target = Some(zoom * factor);
        }
        if response.double_clicked() && !self.remove.on && !self.spot_tool && !self.mask_tool && !self.guide_tool && !self.wb_pick {
            target = Some(if self.zoom.is_some() { fit } else { 1.0_f32.max(fit * 2.0) });
        }
        if let Some(target) = target {
            let new_zoom = target.clamp(fit, max_zoom);
            let old_scale = view_px / (dims * zoom);
            let new_scale = view_px / (dims * new_zoom);
            self.center += pointer * old_scale - pointer * new_scale;
            zoom = new_zoom;
        }
        let space = ui.input(|i| i.key_down(egui::Key::Space));
        let spot_busy = (self.remove.on && (!space || self.remove.painting()))
            || (self.spot_tool && (!space || self.spot_drag.is_some() || self.spot_paint.is_some()))
            || (self.mask_tool && ((!space && self.mask_areas.tool != Tool::Areas) || self.mask_paint.is_some() || self.mask_areas.dragging()))
            || (self.guide_tool && (!space || self.guide_drag.is_some()));
        if (response.dragged_by(egui::PointerButton::Primary) && !spot_busy) || response.dragged_by(egui::PointerButton::Middle) {
            self.center -= response.drag_delta() * ppp / (dims * zoom);
        }
        if response.drag_stopped() && self.zoom.is_some() {
            prefs::used("pan");
        }
        self.zoom = if zoom <= fit * 1.0001 { None } else { Some(zoom) };

        // Keep the picture on screen: centre it on any axis where it is smaller than the view.
        let scale = view_px / (dims * zoom);
        let clamp_axis = |c: f32, s: f32| if s >= 1.0 { 0.5 } else { c.clamp(0.5 * s, 1.0 - 0.5 * s) };
        self.center = egui::vec2(clamp_axis(self.center.x, scale.x), clamp_axis(self.center.y, scale.y));

        // A spot dragged or painted just now is healed in this very frame.
        self.sync_heal();
        // Stage 2 input: a handful of floats. This is all a slider movement costs.
        let renderer = self.render_state.renderer.read();
        if let Some(res) = renderer.callback_resources.get::<ImageRenderer>() {
            let view = [
                scale.x * cropped[2],
                scale.y * cropped[3],
                cropped[0] + self.center.x * cropped[2],
                cropped[1] + self.center.y * cropped[3],
            ];
            let mut uniforms = self.uniforms(loaded, view, res.shader_encodes_srgb);
            if self.clipping {
                uniforms.input[1] = 1.0;
            }
            // The selected mask in red while the brush is on (on screen only).
            if self.mask_tool && overlay && self.mask_state.borrow().gpu_size.0 > 0 {
                if let Some(i) = self.mask_selected.filter(|&i| i < self.masks.len()) {
                    uniforms.mask_info[1] = (i + 1) as f32;
                }
            }
            res.write_uniforms(&self.render_state.queue, &uniforms);
            if self.ab_split {
                res.write_before_uniforms(&self.render_state.queue, &self.uniforms_before(loaded, view, res.shader_encodes_srgb));
            }
        }
        drop(renderer);

        if self.ab_split {
            // Before (the photo's defaults) left of the divider, after (the edit) right of it.
            let x = rect.left() + rect.width() * self.ab_pos;
            let (left, right) = (egui::Rect::from_min_max(rect.min, egui::pos2(x, rect.bottom())), egui::Rect::from_min_max(egui::pos2(x, rect.top()), rect.max));
            ui.painter().with_clip_rect(left).add(egui_wgpu::Callback::new_paint_callback(rect, ImageCallback { before: true, draft: None }));
            ui.painter().with_clip_rect(right).add(egui_wgpu::Callback::new_paint_callback(rect, ImageCallback { before: false, draft: None }));
            let handle = ui.interact(egui::Rect::from_center_size(egui::pos2(x, rect.center().y), egui::vec2(16.0, rect.height())), ui.id().with("ab_divider"), egui::Sense::drag());
            if handle.hovered() || handle.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if handle.dragged() {
                if let Some(p) = handle.interact_pointer_pos() {
                    self.ab_pos = ((p.x - rect.left()) / rect.width()).clamp(0.02, 0.98);
                }
            }
            let painter = ui.painter();
            painter.vline(x, rect.y_range(), egui::Stroke::new(1.5_f32, egui::Color32::from_white_alpha(220)));
            painter.circle(egui::pos2(x, rect.center().y), 7.0, theme::PANEL, egui::Stroke::new(1.5_f32, egui::Color32::from_white_alpha(220)));
            let tag = |text: &str, at: egui::Pos2, align: egui::Align2| {
                let galley = painter.layout_no_wrap(text.to_owned(), theme::bold(10.5), theme::TEXT);
                let size = galley.size() + egui::vec2(12.0, 6.0);
                let min = if align == egui::Align2::RIGHT_TOP { at - egui::vec2(size.x, 0.0) } else { at };
                let back = egui::Rect::from_min_size(min, size);
                painter.rect_filled(back, 4.0, egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xD8));
                painter.galley(back.min + egui::vec2(6.0, 3.0), galley, theme::TEXT);
            };
            tag("BEFORE", egui::pos2(x - 8.0, rect.top() + 8.0), egui::Align2::RIGHT_TOP);
            tag("AFTER", egui::pos2(x + 8.0, rect.top() + 8.0), egui::Align2::LEFT_TOP);
        } else {
            let draft = draft_size(ui.ctx(), rect);
            library::DRAGGING.store(draft.is_some(), std::sync::atomic::Ordering::Relaxed);
            ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, ImageCallback { before: false, draft }));
            // A photo last edited on a phone says so on the canvas.
            if let Some((phone, _)) = self.loaded.as_ref().and_then(|l| self.store.edited_on_phone(&l.path)) {
                let painter = ui.painter().with_clip_rect(rect);
                let galley = painter.layout_no_wrap(format!("Edited on {phone}"), theme::font(11.0), theme::TEAL);
                let back = egui::Rect::from_min_size(rect.left_top() + egui::vec2(8.0, 8.0), galley.size() + egui::vec2(12.0, 6.0));
                painter.rect_filled(back, 4.0, egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xD8));
                painter.galley(back.min + egui::vec2(6.0, 3.0), galley, theme::TEAL);
            }
        }
        if self.preparing_spots() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            // Below the retouch tool's own hint.
            let painter = ui.painter().with_clip_rect(rect);
            let galley = painter.layout_no_wrap("Preparing retouching…".to_owned(), theme::font(11.5), theme::TEXT);
            let back = egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 48.0 + galley.size().y * 0.5), galley.size() + egui::vec2(16.0, 8.0));
            painter.rect_filled(back, 5.0, egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xD8));
            painter.galley(back.min + egui::vec2(8.0, 4.0), galley, theme::TEXT);
        }
        if self.wb_pick {
            let painter = ui.painter().with_clip_rect(rect);
            let galley = painter.layout_no_wrap("White balance  ·  Click something that should be neutral gray or white  ·  Esc cancels".to_owned(), theme::font(11.5), theme::TEXT);
            let back = egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 10.0 + galley.size().y * 0.5 + 4.0), galley.size() + egui::vec2(16.0, 8.0));
            painter.rect_filled(back, 5.0, egui::Color32::from_rgba_unmultiplied(0x18, 0x1A, 0x1E, 0xD8));
            painter.galley(back.min + egui::vec2(8.0, 4.0), galley, theme::TEXT);
        }
        if self.spot_tool {
            // Circles drawn where the picture is now (after this frame's zoom and pan).
            let map = self.spot_map(loaded, rect, scale, cropped);
            self.spot_overlay(ui, &response, &map, rect);
        }
        let map = self.spot_map(loaded, rect, scale, cropped);
        self.remove.overlay(ui, &response, &map, rect);
        if self.mask_tool {
            let map = self.spot_map(loaded, rect, scale, cropped);
            self.mask_overlay_ui(ui, &response, &map, rect);
        }
        if self.transform_grid || self.guide_tool {
            // The photo's area on screen: the cropped picture, centred, at this zoom.
            let shown = egui::vec2(rect.width().min(rect.width() / scale.x), rect.height().min(rect.height() / scale.y));
            let centre = rect.center() + egui::vec2((0.5 - self.center.x) / scale.x * rect.width(), (0.5 - self.center.y) / scale.y * rect.height());
            self.grid_overlay(ui, rect, egui::Rect::from_center_size(centre, shown));
        }
        if self.guide_tool {
            let map = self.spot_map(loaded, rect, scale, cropped);
            self.guide_overlay(ui, &response, &map, rect);
        }
        // Faces can't be named while sharing writes the library.
        if self.show_faces && self.sharing.is_none() && !self.remove.on && !self.spot_tool && !self.mask_tool && !self.ab_split {
            let map = self.spot_map(loaded, rect, scale, cropped);
            self.face_overlay(ui, &map, rect);
        }
        self.canvas_hud(ui, outer, zoom);
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        people::People::save_before_quitting(&self.library.people);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // DEVELOP_FRAMES=<file>: note every frame, how long it took (for measuring stutter).
        let start = std::time::Instant::now();
        freeze::start();
        freeze::frame_begin();
        // Set again by the photo canvas while something is dragged (it may not be showing).
        library::DRAGGING.store(false, std::sync::atomic::Ordering::Relaxed);
        if self.remember {
            self.standby.here();
            match self.standby.back(ctx) {
                Some(background::Back::Shown(photo)) => {
                    // Quick ratings phones asked for meanwhile are read from the photos' files.
                    self.outside.extend(background::changed_photos());
                    self.filmstrip.refresh();
                    if let Some(photo) = photo {
                        self.start_loading(photo, ctx);
                    }
                }
                Some(background::Back::Quit) => {
                    self.library.save_progress();
                    self.store.flush(true);
                    self.quit_ok = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                None => {}
            }
        }
        if self.starting.is_some() {
            freeze::step("start-up box");
            self.starting_frame(ctx);
        } else {
            self.frame(ctx);
            freeze::step("library work");
            self.library_work(ctx);
            freeze::step("phone helper");
            self.phone_helper_work(ctx);
        }
        freeze::frame_end();
        if let Some(file) = std::env::var_os("DEVELOP_FRAMES") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
                let _ = writeln!(f, "{:.1}\t{:.1}", start.elapsed().as_secs_f64() * 1000.0, started().elapsed().as_secs_f64());
            }
        }
    }
}

impl App {
    /// Start helping the file server once the library is in; tell the helper when the user is
    /// busy (moving a slider or anything else, loading, exporting, moving photos), so it takes
    /// no new job until they are done.
    fn phone_helper_work(&mut self, ctx: &egui::Context) {
        if !self.remember || self.standby.is_hidden() {
            return;
        }
        let all = phone_helper::Duties { copies: true, quick: true, rest: true };
        if self.phone_helper.is_none() && !self.library.folders().is_empty() {
            self.phone_helper = Some(phone_helper::PhoneHelper::start(self.library.folders().to_vec(), phone_helper::To::Others, all));
            // (The library is in: what runs without the window starts too, if it was turned on.)
            background::start();
            fills::clear_now_and_then();
        }
        // The server on this computer makes its own copies.
        let here = prefs::flag(background::SERVER, false) && !self.library.folders().is_empty();
        if here != self.phone_here.is_some() {
            self.phone_here = here.then(|| phone_helper::PhoneHelper::start(self.library.folders().to_vec(), phone_helper::To::Here, phone_helper::Duties { copies: false, ..all }));
        }
        for h in self.phone_helper.iter().chain(&self.phone_here) {
            h.set_folders(self.library.folders());
            let busy = self.loading.is_some() || self.batch.is_some() || self.export_job.is_some() || self.dng_job.is_some() || self.move_job.is_some() || ctx.input(|i| i.pointer.any_down()) || ctx.dragged_id().is_some();
            h.set_busy(busy);
        }
    }

    /// Share library folders, or take in ones another computer shared: with the library put away
    /// and the start-up box showing, when nothing else is under way.
    fn library_work(&mut self, ctx: &egui::Context) {
        if !self.remember {
            return;
        }
        let busy = self.loading.is_some() || self.batch.is_some() || self.export_job.is_some() || self.dng_job.is_some() || self.move_job.is_some() || ctx.input(|i| i.pointer.any_down());
        library::USER_BUSY.store(self.loading.is_some() || self.batch.is_some() || self.export_job.is_some() || self.dng_job.is_some() || self.move_job.is_some(), std::sync::atomic::Ordering::Relaxed);
        if self.sharing.is_some() {
            self.sharing_step(ctx);
            return;
        }
        self.library.look_for_shared(ctx);
        if busy {
            return;
        }
        if let Some(work) = self.library.take_work() {
            self.store.flush(true);
            if work.make.is_empty() {
                self.starting = Some(Starting::begin(ctx, work));
            } else {
                // Sharing writes all the library's data, which takes a while in a big library:
                // in the background, with the window carrying on. The library here is not saved
                // meanwhile, and is read again afterwards.
                library::SHARE_PLANNED.store(0, std::sync::atomic::Ordering::Relaxed);
                library::SHARING.store(true, std::sync::atomic::Ordering::Relaxed);
                self.sharing = Some(Starting::begin(ctx, work));
            }
            // People are numbered afresh when read again.
            self.person_view = None;
            self.person_view_data = None;
            self.person_check = None;
            self.person_find = None;
            self.person_return = None;
            self.person_selected.clear();
            self.maybe_selected.clear();
            ctx.request_repaint();
        }
    }

    /// The library read again (at start, after other work, or after sharing) goes in.
    fn take_library(&mut self, library: library::Library, told: Option<(String, bool)>, ctx: &egui::Context) {
        self.library = library;
        self.library.follow_server();
        // The window never waits on saving faces and names (hundreds of photos dragged onto a face).
        people::People::start_saver(&self.library.people);
        let sorted = std::mem::take(&mut self.library.sorted);
        if sorted > 0 {
            self.regroup_note = Some((format!("Sorted {sorted} unnamed groups that held different people into smaller ones."), std::time::Instant::now()));
        }
        if told.is_some() {
            self.share_result = told;
        }
        self.starting = None;
        if let Some(n) = self.person_at_start.take() {
            let id = freeze::lock(&self.library.people, "the people data").ok().and_then(|p| p.list().get(n).map(|e| e.0));
            if let Some(id) = id {
                self.open_person(id);
            }
        }
        ctx.request_repaint();
    }

    /// Sharing in the background: how far along, and the library read again once done.
    fn sharing_step(&mut self, ctx: &egui::Context) {
        let Some(s) = self.sharing.as_mut() else { return };
        let mut done = None;
        while let Ok(msg) = s.rx.try_recv() {
            match msg {
                StartMsg::Progress(f, step) => {
                    s.target = f;
                    s.step = step;
                }
                StartMsg::Done(library, told) => done = Some((library, told)),
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        let Some((library, told)) = done else { return };
        self.sharing = None;
        self.sharing_open = false;
        // People are numbered afresh when read again.
        self.person_view = None;
        self.person_view_data = None;
        self.person_check = None;
        self.person_find = None;
        self.person_return = None;
        self.person_selected.clear();
        self.maybe_selected.clear();
        self.take_library(library, told, ctx);
        library::SHARING.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// What the top bar says about sharing in the background: the text, and how far (0..1, or
    /// None before the number of files is known).
    fn sharing_text(&self) -> Option<(String, Option<f32>)> {
        let s = self.sharing.as_ref()?;
        let planned = library::SHARE_PLANNED.load(std::sync::atomic::Ordering::Relaxed);
        let written = store::WRITTEN.load(std::sync::atomic::Ordering::Relaxed).saturating_sub(s.written).min(planned);
        Some(match s.step.as_str() {
            "people and faces" if planned > 0 => (format!("Sharing library  {written} of {planned}"), Some(written as f32 / planned as f32)),
            "people and faces" | "making a backup first" | "the photo index" => ("Sharing library: getting ready".to_owned(), None),
            _ => ("Sharing library: finishing".to_owned(), Some(1.0)),
        })
    }

    /// Asked before photos go to the Recycle Bin or Trash; then they go, with their edits.
    fn delete_window(&mut self, ctx: &egui::Context) {
        if let Some(note) = self.delete_note.clone() {
            let mut close = false;
            egui::Window::new("Delete").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(note);
                ui.add_space(8.0);
                close = ui::button(ui, "OK", egui::vec2(72.0, 28.0), ui::Look::primary(), theme::bold(13.0), None).clicked();
            });
            if close {
                self.delete_note = None;
            }
        }
        let Some(photos) = self.delete_ask.clone() else { return };
        let (mut yes, mut no) = (false, false);
        let what = if photos.len() == 1 { photos[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { format!("{} photos", photos.len()) };
        egui::Window::new("Delete").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(format!("Move {what} to the {}?", trash::BIN));
            let note = if photos.len() == 1 { "Its edits go with it. You can put it back from the" } else { "Their edits go with them. You can put them back from the" };
            ui.label(ui::dim(&format!("{note} {}.", trash::BIN), 11.5));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                yes = ui::button(ui, &format!("Move to {}", trash::BIN), egui::vec2(0.0, 28.0), ui::Look::primary(), theme::font(12.5), None).clicked();
                no = ui::button(ui, "Cancel", egui::vec2(90.0, 28.0), ui::Look::bordered(), theme::font(12.5), None).clicked();
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                no = true;
            }
        });
        if std::mem::take(&mut self.delete_test_yes) {
            yes = true;
        }
        if no {
            self.delete_ask = None;
            return;
        }
        if !yes {
            return;
        }
        self.delete_ask = None;
        // Anything waiting to be saved is saved first, so nothing is written back afterwards.
        self.store.flush(true);
        let open = self.loaded.as_ref().map(|l| l.path.clone());
        let open_goes = open.as_ref().is_some_and(|o| photos.contains(o));
        // The photo to open instead: the next one that stays (else the one before).
        let next = open_goes.then(|| {
            let mut at = open.clone();
            for step in [1isize, -1] {
                at = open.clone();
                for _ in 0..photos.len() + 1 {
                    at = self.filmstrip.neighbour(at.as_deref(), step, &self.store);
                    match &at {
                        Some(p) if photos.contains(p) => continue,
                        _ => break,
                    }
                }
                if at.is_some() {
                    break;
                }
            }
            at
        }).flatten();
        let files: Vec<PathBuf> = photos.iter().flat_map(|p| trash::files_of(p)).collect();
        if let Err(e) = trash::to_trash(&files) {
            self.delete_note = Some(e);
        }
        // What is gone: its saved thumbnail too.
        for p in photos.iter().filter(|p| !p.exists()) {
            if let Some(file) = settings::thumb_file(p) {
                let _ = std::fs::remove_file(file);
            }
        }
        self.filmstrip.refresh();
        if open_goes && open.as_ref().is_some_and(|o| !o.exists()) {
            if let Some(next) = next {
                self.start_loading(next, ctx);
            }
        }
        ctx.request_repaint();
    }

    /// The sharing details window, opened from the top bar.
    fn sharing_window(&mut self, ctx: &egui::Context) {
        if !self.sharing_open {
            return;
        }
        let Some((text, how_far)) = self.sharing_text() else {
            self.sharing_open = false;
            return;
        };
        let mut open = true;
        egui::Window::new("Sharing the library").open(&mut open).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(text);
            if let Some(f) = how_far {
                ui.add(egui::ProgressBar::new(f).desired_width(400.0));
            } else {
                ui.add(egui::Spinner::new());
            }
            ui.add_space(6.0);
            ui.label("Develop is moving the people, faces and search data of the shared folders into those folders, so other computers can use them. A backup was made first.");
            ui.add_space(4.0);
            ui.label("You can keep editing meanwhile. Faces & Metadata waits until it is done. Sharing slows down while you drag a slider, load or export.");
            ui.add_space(4.0);
            ui.label("If you close Develop, sharing continues next time from where it got to.");
        });
        if !open {
            self.sharing_open = false;
        }
    }

    /// One frame of the app: in a window, or run without one for exports (headless.rs).
    /// While the library is read: only the start-up box (nothing else runs, so nothing can be
    /// saved over the library before it is in). Then the library goes in, and the window
    /// carries on as usual.
    fn starting_frame(&mut self, ctx: &egui::Context) {
        let Some(s) = self.starting.as_mut() else { return };
        let mut done = None;
        while let Ok(msg) = s.rx.try_recv() {
            match msg {
                StartMsg::Progress(f, step) => {
                    s.target = f;
                    s.step = step;
                }
                StartMsg::Done(library, told) => done = Some((library, told)),
            }
        }
        if s.sharing {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            if done.is_none() && ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        if let Some((library, told)) = done {
            self.take_library(library, told, ctx);
            return;
        }
        // The bar moves smoothly toward how far along it is.
        s.shown += (s.target - s.shown) * 0.12;
        if (s.target - s.shown).abs() > 0.002 {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        let logo = s
            .logo
            .get_or_insert_with(|| {
                let rgba = image::load_from_memory(include_bytes!("../assets/icon-256.png")).map(|i| i.to_rgba8()).unwrap_or_default();
                ctx.load_texture("start-logo", egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()), egui::TextureOptions::LINEAR)
            })
            .clone();
        let (shown, step, sharing) = (s.shown, s.step.clone(), s.sharing && s.target == 0.0);
        let written = store::WRITTEN.load(std::sync::atomic::Ordering::Relaxed) - s.written;
        egui::CentralPanel::default().frame(egui::Frame::none().fill(theme::CANVAS)).show(ctx, |ui| {
            let size = egui::vec2(560.0, 300.0);
            let rect = egui::Rect::from_center_size(ui.max_rect().center(), size);
            let p = ui.painter();
            p.rect(rect, 12.0, theme::PANEL, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0x2A, 0x2D, 0x34)));
            let left = rect.left() + 32.0;
            let right = rect.right() - 32.0;
            // Logo, name, version, what it is.
            let logo_rect = egui::Rect::from_min_size(egui::pos2(left, rect.top() + 34.0), egui::Vec2::splat(88.0));
            egui::Image::new(&logo).paint_at(ui, logo_rect);
            let x = rect.left() + 140.0;
            p.text(egui::pos2(x, rect.top() + 30.0), egui::Align2::LEFT_TOP, "Develop", theme::bold(30.0), theme::TEXT_BRIGHT);
            p.text(egui::pos2(x, rect.top() + 72.0), egui::Align2::LEFT_TOP, format!("Version {}", env!("CARGO_PKG_VERSION")), theme::font(13.0), theme::TEXT_HEADER);
            p.text(egui::pos2(x, rect.top() + 98.0), egui::Align2::LEFT_TOP, "A fast raw photo editor. Every adjustment runs", theme::font(13.0), theme::TEXT);
            p.text(egui::pos2(x, rect.top() + 117.0), egui::Align2::LEFT_TOP, "on the GPU, so sliders respond instantly.", theme::font(13.0), theme::TEXT);
            // Who made it.
            p.line_segment([egui::pos2(left, rect.top() + 160.0), egui::pos2(right, rect.top() + 160.0)], egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0x2A, 0x2D, 0x34)));
            let author = env!("CARGO_PKG_AUTHORS").split(':').next().unwrap_or("");
            p.text(egui::pos2(left, rect.top() + 172.0), egui::Align2::LEFT_TOP, format!("By {author}"), theme::font(12.0), theme::TEXT);
            p.text(egui::pos2(left, rect.top() + 192.0), egui::Align2::LEFT_TOP, format!("\u{a9} {COPYRIGHT_YEAR} {author}. Free software under the GNU GPL 3.0 or later license."), theme::font(11.0), theme::FADED);
            // What is being read, and how far along.
            let what = if step == "done" {
                "Opening\u{2026}".to_owned()
            } else if sharing {
                format!("Sharing: {step}\u{2026} {written} files written. Please keep Develop open.")
            } else { format!("Reading the library: {step}\u{2026}") };
            p.text(egui::pos2(left, rect.top() + 232.0), egui::Align2::LEFT_TOP, what, theme::font(12.0), theme::TEXT);
            p.text(egui::pos2(right, rect.top() + 232.0), egui::Align2::RIGHT_TOP, format!("{:.0}%", shown * 100.0), theme::bold(12.0), theme::TEXT);
            let bar = egui::Rect::from_min_max(egui::pos2(left, rect.top() + 256.0), egui::pos2(right, rect.top() + 262.0));
            p.rect_filled(bar, 3.0, theme::TRACK);
            let filled = egui::Rect::from_min_max(bar.min, egui::pos2(bar.left() + bar.width() * shown.clamp(0.0, 1.0), bar.bottom()));
            p.rect_filled(filled, 3.0, theme::TEAL);
        });
    }

    fn frame(&mut self, ctx: &egui::Context) {
        freeze::step("frame");
        // DEVELOP_TEST_FREEZE=<seconds>: freeze one frame that long, five seconds in, holding the
        // people data (for testing the freeze log).
        if let Some(secs) = std::env::var("DEVELOP_TEST_FREEZE").ok().and_then(|v| v.parse::<u64>().ok()) {
            static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if started().elapsed().as_secs() >= 5 && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
                let people = self.library.people.clone();
                std::thread::spawn(move || {
                    let _held = people.lock();
                    std::thread::sleep(std::time::Duration::from_secs(secs));
                });
                std::thread::sleep(std::time::Duration::from_millis(100));
                freeze::step("test freeze");
                drop(freeze::lock(&self.library.people, "the people data"));
            }
        }
        self.quit_guard(ctx);
        self.poll_loader();
        if self.remove.window.is_none() {
            self.remove.window = Some(ctx.clone());
        }
        self.poll_removal();
        self.remove_gives_way();
        self.sync_removals();
        if !self.stand_in && !self.removals_waiting() {
            if let Some(path) = self.export_after_full.take() {
                self.start_export(path, ctx);
            }
        }
        if self.loaded.is_some() && self.loading.is_none() {
            if let Some(mode) = self.upright_wanted.take() {
                self.upright(mode);
            }
            self.fit_crop_to_geometry();
        }
        self.sync_removals();
        self.sync_heal();
        self.sync_masks();
        self.update_dialog(ctx);
        self.export_windows(ctx);
        // Record finished edits in the open photo's undo history.
        self.track_history(ctx);
        // A version clicked in the filmstrip, once its photo is open and its history has
        // started (so Undo goes back to the edit it had).
        if let Some((path, n)) = self.pending_version.clone() {
            if self.loading.is_none() && self.loaded.as_ref().map(|l| &l.path) == Some(&path) {
                self.pending_version = None;
                self.edit_version(&path, n);
                // "Export this version" from a version's menu.
                if std::mem::take(&mut self.pending_version_export) {
                    self.export_dialog_for(vec![path], ctx);
                }
            } else if self.loading.is_none() && self.loading_path.is_none() && self.loaded.as_ref().map(|l| &l.path) != Some(&path) {
                // Opening it failed or another photo was opened meanwhile.
                self.pending_version = None;
                self.pending_version_export = false;
            }
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        if let Some(path) = dropped {
            self.start_loading(path, ctx);
        }
        let open = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::O);
        if ctx.input_mut(|i| i.consume_shortcut(&open)) && self.loading.is_none() {
            self.open_dialog(ctx);
        }
        // Undo / redo on the open photo (text fields keep their own while typing).
        if !ctx.wants_keyboard_input() && self.loading.is_none() {
            let redo_shift = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z);
            let redo_y = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Y);
            let undo = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z);
            if ctx.input_mut(|i| i.consume_shortcut(&redo_shift) || i.consume_shortcut(&redo_y)) {
                self.step_history(false);
            } else if ctx.input_mut(|i| i.consume_shortcut(&undo)) {
                self.step_history(true);
            }
        }

        // Filmstrip: the open file's folder. Click a thumbnail, or use the left / right arrow
        // keys (when no slider or text box has the keyboard), to open another photo.
        // Open the photo again when its AI denoise switch changed. The store is brought up
        // to date first so the sliders come back exactly as they are.
        if self.reload && self.loading.is_none() {
            self.reload = false;
            if let Some(path) = self.loaded.as_ref().map(|l| l.path.clone()) {
                self.look_kept = self.look.map(|look| (path.clone(), look, self.snapshot()));
                if self.remember {
                    if let Some(defaults) = &self.defaults {
                        let current = self.storable(self.snapshot());
                        let defaults = self.storable(defaults.clone());
                        self.store.update(&path, &current, &defaults);
                    }
                }
                let (zoom, center) = (self.zoom, self.center);
                self.start_loading(path, ctx);
                self.keep_view = Some((zoom, center));
            }
        }
        // Library: keep the index fresh, and search it when the filmstrip asks.
        if self.remember {
            self.library.tick(ctx);
            let indexing = self.library.status().0;
            if self.library_was_indexing && !indexing || self.library.take_late() {
                self.filmstrip.requery();
            }
            self.library_was_indexing = indexing;
            let due = self.library.take_names_due();
            if !due.is_empty() {
                self.apply_names_many(due);
            }
            // The search runs in the background (seconds on a big library); only the latest
            // one asked for is shown.
            if let Some(query) = self.filmstrip.library_query() {
                self.search_job = Some(self.library.search_later(query, self.filmstrip.min_stars(), ctx));
            }
            let found = self.search_job.as_ref().and_then(|rx| rx.try_recv().ok());
            if let Some(found) = found {
                self.search_job = None;
                if found.min_stars != self.filmstrip.min_stars() {
                    // The star filter changed while it ran: search again with the new one.
                    self.filmstrip.requery();
                } else if self.filmstrip.wants_results_for(&found.query) {
                    let by_content = found.photos.len() - found.by_words;
                    let how = match (found.by_words, by_content) {
                        (_, 0) => String::new(),
                        (0, n) => format!(" ({n} by content)"),
                        (w, n) => format!(" ({w} by keyword, {n} by content)"),
                    };
                    // The same photos again (the index was checked again and nothing changed):
                    // the thumbnails already made are kept.
                    if !self.filmstrip.shows_exactly(&found.photos) {
                        self.filmstrip.show_results(found.photos, format!("Library: \u{201c}{}\u{201d}{how}", found.query));
                        self.filmstrip.know_dates(&found.dates);
                    }
                }
            }
        }
        // Read the settings saved beside the photos of the folder on show (once per folder),
        // then watch it for changes made by another program.
        if self.remember {
            if let Some(dir) = self.filmstrip.dir().map(Path::to_path_buf) {
                // In the background, like search results' folders: a big folder on a network
                // drive took a minute and more to read here. Any change to one of its photos
                // reads it at once first (see `Store::read_folder_of`).
                if !self.store.has_folder(&dir) && !self.folders_asked.contains(&dir) && !self.folders_wanted.contains(&dir) {
                    self.folders_wanted.push(dir.clone());
                }
                self.read_result_folders(ctx);
                self.filmstrip.busy = self.filmstrip_busy();
                if self.folder_watch.as_ref().map(|w| w.dir()) != Some(dir.as_path()) {
                    let t = std::time::Instant::now();
                    self.folder_watch = watch::FolderWatch::new(&dir, ctx);
                    timing("change watcher started", t);
                    self.outside.clear();
                }
            }
            self.take_outside_changes(ctx);
        }
        // A library folder's capture dates are in the library's index already: no need to read
        // them from the photos (slow over the network). Asked once per folder.
        if self.filmstrip.missing_dates() {
            if let Some(dir) = self.filmstrip.dir().map(Path::to_path_buf) {
                if self.dates_asked.as_deref() != Some(dir.as_path()) && self.library.contains(&dir.join("x")) {
                    self.dates_asked = Some(dir.clone());
                    let known = self.library.dates_in(&dir);
                    if !known.is_empty() {
                        self.filmstrip.know_dates(&known);
                    }
                }
            }
        }
        self.filmstrip.poll(ctx);
        let current = self.loading_path.clone().or_else(|| self.loaded.as_ref().map(|l| l.path.clone()));
        let mut pick = self.menu_action.take();
        let can_paste = self.clipboard.is_some();
        // Command-line test runs (`app file.ARW --highlights -100 ...`) show the picture and
        // sliders only, so their captures keep the same layout.
        let browsing = self.remember;
        // [ and ] show or hide the side panels; with the spot tool on they size the brush
        // (and the selected spot), and with Shift change its feather.
        if !ctx.wants_keyboard_input() {
            let (left, right, shift) = ctx.input(|i| (i.key_pressed(egui::Key::OpenBracket), i.key_pressed(egui::Key::CloseBracket), i.modifiers.shift));
            if self.spot_tool && self.loaded.is_some() {
                if left || right {
                    self.spot_keys(right, shift);
                }
            } else if self.remove.on && self.loaded.is_some() {
                if left || right {
                    self.remove_keys(right);
                }
            } else if self.mask_tool && self.loaded.is_some() {
                if left || right {
                    self.mask_keys(right, shift);
                }
            } else {
                self.show_left ^= left;
                self.show_right ^= right;
            }
        }
        egui::TopBottomPanel::top("top_bar")
            .exact_height(34.0)
            .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(10.0, 0.0)))
            .show(ctx, |ui| self.top_bar(ui));
        if browsing {
            egui::TopBottomPanel::top("view_bar")
                .exact_height(32.0)
                .show_separator_line(false)
                .frame(egui::Frame::none().fill(theme::CANVAS).inner_margin(egui::Margin::symmetric(8.0, 0.0)))
                .show(ctx, |ui| self.view_bar(ui));
        }
        let people_view = browsing && self.person_view.is_some();
        let grid = browsing && (self.filmstrip.grid() || people_view);
        let strip_height = if self.layout.strip_height > 0.0 { self.layout.strip_height } else { filmstrip::PANEL_HEIGHT };
        // Names and keywords for what is being typed in the search box.
        let typing = self.filmstrip.search_typing().map(str::to_owned);
        self.filmstrip.suggestions = typing.map(|q| self.library.suggest(&q, ctx)).unwrap_or_default();
        freeze::step("filmstrip");
        let strip = egui::TopBottomPanel::bottom("filmstrip")
            .resizable(true)
            .default_height(strip_height.clamp(filmstrip::MIN_HEIGHT, filmstrip::MAX_HEIGHT))
            .height_range(filmstrip::MIN_HEIGHT..=filmstrip::MAX_HEIGHT)
            .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(10.0, 0.0)))
            .show_animated(ctx, browsing && !grid, |ui| {
            if let Some(action) = self.filmstrip.show(ui, current.as_deref(), &self.store, can_paste) {
                pick = Some(action);
            }
        });
        // Remember the sizes the user dragged the panels to (not while they slide in or out).
        let settled = |id: &str, shown: bool| ctx.animate_bool(egui::Id::new(id).with("animation"), shown) >= 1.0;
        if let Some(r) = strip.filter(|_| browsing && settled("filmstrip", browsing && !grid)) {
            self.layout.strip_height = r.response.rect.height().round();
        }
        if pick.is_none() && self.loading.is_none() && !self.export_open && ctx.memory(|m| m.focused().is_none()) {
            let step = ctx.input(|i| i.key_pressed(egui::Key::ArrowRight) as isize - i.key_pressed(egui::Key::ArrowLeft) as isize);
            if step != 0 {
                pick = self.filmstrip.neighbour(current.as_deref(), step, &self.store).map(filmstrip::Action::Open);
            }
        }
        // Keys, when no text box is being typed in: 1-5 rate the selected photos (or the open
        // one), 0 removes the rating; Ctrl+C / Ctrl+V copy and paste settings.
        if pick.is_none() && !ctx.wants_keyboard_input() {
            let open = self.loaded.as_ref().map(|l| l.path.clone());
            let targets = self.filmstrip.targets(open.as_deref());
            // Delete is for the heal spot or the mask area selected, when there is one.
            let selected_on_photo = (self.spot_tool && self.spot_selected.is_some()) || (self.mask_tool && self.mask_areas.selected.is_some()) || self.remove.on;
            pick = ctx.input(|i| {
                let digits = [egui::Key::Num0, egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5];
                if !i.modifiers.any() {
                    if let Some(stars) = digits.iter().position(|&key| i.key_pressed(key)) {
                        return Some(filmstrip::Action::Rate(targets.clone(), stars as u8));
                    }
                    if i.key_pressed(egui::Key::Delete) && !targets.is_empty() && !selected_on_photo {
                        return Some(filmstrip::Action::Delete(targets.clone()));
                    }
                }
                let copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
                let paste = i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)));
                match (&open, copy, paste) {
                    (Some(path), true, _) => Some(filmstrip::Action::Copy(path.clone())),
                    (Some(_), _, true) => Some(filmstrip::Action::Paste(targets.clone())),
                    _ => None,
                }
            });
        }
        if self.batch.is_some() {
            pick = None; // a batch export is switching photos by itself
        }
        if let Some(action) = pick {
            self.apply_action(action, ctx);
        }

        // Folder tree: clicking a folder shows its photos in the filmstrip.
        if browsing {
            let mut folder = None;
            let mut library_open = None;
            let left = egui::SidePanel::left("explorer")
                .resizable(true)
                .default_width(self.layout.left_width.clamp(180.0, 560.0))
                .width_range(180.0..=560.0)
                .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(8.0, 6.0)))
                .show_animated(ctx, self.show_left, |ui| match self.left_tab {
                    LeftTab::Folders => {
                        // The library first, where photos are browsed: its folders, each with
                        // its sharing.
                        ui::section(ui, "Library", true, "The folders searched together, whose faces Develop recognizes", |ui| library_open = self.library_panel(ui));
                        ui.add_space(4.0);
                        self.explorer.library = self.library.folders().to_vec();
                        folder = self.explorer.show(ui, self.filmstrip.dir());
                        if let Some(folder) = self.explorer.move_request.take() {
                            self.ask_move(folder);
                        }
                        if let Some(top) = self.explorer.share_request.take() {
                            self.share_ask = Some(top);
                        }
                        if let Some(dir) = self.explorer.quick_request.take() {
                            let mut photos: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && develop_engine::files::is_supported(p)).collect();
                            photos.sort();
                            if photos.is_empty() {
                                self.share_result = Some(("There are no photos in that folder (its subfolders are rated one at a time).".to_owned(), false));
                            } else if self.quick.is_none() {
                                self.quick = Some(quick::Window::open(photos, ui.ctx()));
                            }
                        }
                        if let Some(dir) = self.explorer.send_request.take() {
                            let mut photos: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && develop_engine::files::is_supported(p)).collect();
                            photos.sort();
                            if photos.is_empty() {
                                self.share_result = Some(("There are no photos in that folder (its subfolders are sent one at a time).".to_owned(), false));
                            } else {
                                uploads::refresh_rules();
                                self.send_ask = Some((photos, String::new()));
                            }
                        }
                        if let Some((f, add)) = self.explorer.library_change.take() {
                            if add {
                                self.library.add_folder(f, ui.ctx());
                            } else {
                                self.library.remove_folder(&f, ui.ctx());
                            }
                        }
                    }
                    LeftTab::FacesMetadata => library_open = self.faces_metadata_panel(ui),
                });
            if let Some(r) = left.filter(|_| settled("explorer", self.show_left)) {
                self.layout.left_width = r.response.rect.width().round();
            }
            if library_open.is_some() {
                folder = library_open;
            }
            if let Some(folder) = folder {
                self.filmstrip.set_folder(Some(&folder));
                self.person_view = None;
            }
            self.session.remember(self.filmstrip.dir(), self.loaded.as_ref().map(|l| l.path.as_path()));
        }

        // Right pane: View and the scopes pinned at the top, Export pinned at the bottom,
        // the editing sections scrolling between them.
        let right = egui::SidePanel::right("controls")
            .resizable(true)
            .default_width(if browsing { self.layout.right_width.clamp(260.0, 600.0) } else { 300.0 })
            .width_range(260.0..=600.0)
            .frame(egui::Frame::none().fill(theme::PANEL))
            .show_animated(ctx, self.show_right, |ui| {
            let side = egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin { left: 12.0, right: 12.0, top: 8.0, bottom: 0.0 });
            let footer = egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::same(12.0));
            // The fixed part (name, View, scopes) ends in a dark band right across the pane, so
            // it is clear where the scrolling sections start.
            const BAND: f32 = 7.0;
            let top_frame = side.inner_margin(egui::Margin { left: 12.0, right: 12.0, top: 8.0, bottom: BAND + 2.0 });
            let most = self.pane.settle(ui.available_height(), ui::section_open("View"), ui::section_open("Histogram"), ui::section_open("Vectorscope"));
            let panel = egui::TopBottomPanel::top("pane_top").frame(top_frame).show_separator_line(false);
            // Never higher than leaves room for the sliders and Export: what doesn't fit scrolls.
            let top = if self.pane.top > most {
                panel.exact_height(most).show_inside(ui, |ui| {
                    let out = egui::ScrollArea::vertical().id_source("pane_top_scroll").auto_shrink([false, false]).show(ui, |ui| self.pane_top(ui));
                    self.pane.top = out.content_size.y + pane::EDGES;
                })
            } else {
                panel.show_inside(ui, |ui| {
                    self.pane_top(ui);
                    self.pane.top = ui.min_rect().height() + pane::EDGES;
                })
            };
            let r = top.response.rect;
            let band = egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - BAND), r.right_bottom());
            egui::TopBottomPanel::bottom("pane_bottom").frame(footer).show_inside(ui, |ui| self.pane_bottom(ui));
            egui::CentralPanel::default().frame(side.inner_margin(egui::Margin { left: 12.0, right: 12.0, top: 0.0, bottom: 0.0 })).show_inside(ui, |ui| {
                // The sections stay inside the scrolling area, never drawn over the band.
                ui.visuals_mut().clip_rect_margin = 0.0;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    self.pane_middle(ui);
                    if self.pane.fold == pane::Fold::Moved {
                        self.view_section(ui, false);
                        self.vectorscope_section(ui, false);
                    }
                });
            });
            // Painted last, so nothing scrolling can cover it: one thick line in the main pane's
            // dark tone.
            ui.painter().with_clip_rect(band).rect_filled(band, 0.0, theme::CANVAS);
        });
        if let Some(r) = right.filter(|_| browsing && settled("controls", self.show_right)) {
            self.layout.right_width = r.response.rect.width().round();
        }
        self.sync_profile();
        self.feed_scopes();
        if people_view {
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(theme::CANVAS).inner_margin(egui::Margin::symmetric(16.0, 0.0)))
                .show(ctx, |ui| self.person_view_ui(ui));
        } else if grid {
            // Grid view: the thumbnails take the main window.
            let mut grid_pick = None;
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(theme::CANVAS).inner_margin(egui::Margin::symmetric(12.0, 0.0)))
                .show(ctx, |ui| grid_pick = self.filmstrip.show(ui, current.as_deref(), &self.store, can_paste));
            if let Some(action) = grid_pick {
                self.apply_action(action, ctx);
            }
        } else {
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(theme::CANVAS))
                .show(ctx, |ui| self.viewport(ui));
        }
        if browsing {
            self.layout.left_tab = self.left_tab as u8;
            self.layout.grid = self.filmstrip.grid();
            self.layout.grid_card = self.filmstrip.grid_card.round();
            if !ctx.input(|i| i.pointer.any_down()) {
                self.layout.save_if_changed();
            }
        }

        // Ctrl+, (Cmd+, on a Mac) opens and closes Settings; I shows and hides the photo info.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) {
            self.toggle_settings();
        }
        if !ctx.wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::I) && !i.modifiers.any()) {
            prefs::set_flag("photo_info", !prefs::flag("photo_info", true));
        }
        if let Some(mut win) = self.settings_win.take() {
            let backend = match self.render_state.adapter.get_info().backend {
                wgpu::Backend::Metal => "Metal",
                wgpu::Backend::Dx12 => "DirectX 12",
                wgpu::Backend::Vulkan => "Vulkan",
                wgpu::Backend::Gl => "OpenGL",
                _ => "the graphics card",
            };
            if win.show(ctx, &mut self.ui_size, backend) {
                self.settings_win = Some(win);
            }
        }
        // R switches crop mode on and off.
        if self.loaded.is_some() && !ctx.wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::R) && !i.modifiers.any()) {
            self.crop_mode = !self.crop_mode;
            self.crop_wish = self.crop;
            self.zoom = None;
        }
        // Spot removal: Q switches the tool on and off, Esc deselects then leaves it, Delete
        // removes the selected spot, H hides the circles.
        if self.loaded.is_some() && !ctx.wants_keyboard_input() {
            let (q, esc, delete, h) = ctx.input(|i| {
                let plain = !i.modifiers.any();
                (
                    plain && i.key_pressed(egui::Key::Q),
                    i.key_pressed(egui::Key::Escape),
                    i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                    plain && i.key_pressed(egui::Key::H),
                )
            });
            if q {
                self.set_spot_tool(!self.spot_tool);
            }
            // W: white balance eyedropper; Esc cancels it.
            let w = ctx.input(|i| !i.modifiers.any() && i.key_pressed(egui::Key::W));
            if w {
                self.set_wb_pick(!self.wb_pick);
            } else if esc && self.wb_pick {
                self.wb_pick = false;
            }
            if self.guide_tool && esc {
                self.guide_tool = false;
                self.guide_drag = None;
            }
            // F shows the faces on the photo.
            if ctx.input(|i| !i.modifiers.any() && i.key_pressed(egui::Key::F)) {
                self.show_faces = !self.show_faces;
                self.face_naming = None;
            }
            // Masks: K switches the brush on and off, O shows the overlay, Esc leaves.
            let (k, o) = ctx.input(|i| (!i.modifiers.any() && i.key_pressed(egui::Key::K), !i.modifiers.any() && i.key_pressed(egui::Key::O)));
            if k {
                self.set_mask_tool(!self.mask_tool);
            } else if self.mask_tool {
                if esc {
                    self.set_mask_tool(false);
                }
                if o {
                    let on = self.overlay_on();
                    *on = !*on;
                }
                if delete && self.mask_areas.tool == Tool::Areas && !self.mask_areas.dragging() && self.mask_areas.area(&mut self.masks, self.mask_selected).is_some() {
                    if let (Some(i), Some(j)) = (self.mask_selected, self.mask_areas.selected.take()) {
                        self.masks[i].strokes.remove(j);
                    }
                }
            }
            if self.remove.on {
                self.remove_tool_keys(ctx, esc, delete);
            }
            if self.spot_tool {
                if esc {
                    if self.spot_selected.is_some() {
                        self.spot_selected = None;
                    } else {
                        self.set_spot_tool(false);
                    }
                }
                if delete {
                    if let Some(i) = self.spot_selected.take().filter(|&i| i < self.spots.len()) {
                        self.spots.remove(i);
                    }
                }
                if h {
                    self.spot_hide = !self.spot_hide;
                }
            }
        }
        let export_key = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::E);
        if ctx.input_mut(|i| i.consume_shortcut(&export_key)) && self.loaded.is_some() {
            self.export_open = true;
        }
        self.export_window(ctx);
        self.move_windows(ctx);
        self.share_windows(ctx);
        self.upload_windows(ctx);
        if let (Some(show), Some(path)) = (self.screenshot_show.clone(), self.loaded.as_ref().map(|l| l.path.clone())) {
            self.screenshot_show = None;
            if show.contains("settings") {
                self.settings_win = Some(if show.contains("phones") { settings_window::Window::phones() } else if show.contains("about") { settings_window::Window::about() } else { settings_window::Window::new() });
            }
            if show.contains("quick") {
                let ext = path.extension().map(|e| e.to_ascii_lowercase());
                let mut photos: Vec<PathBuf> = path.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().map(|e| e.to_ascii_lowercase()) == ext).collect();
                photos.sort();
                let mut q = quick::Window::open(photos, ctx);
                q.folded = show.contains("quickfold");
                self.quick = Some(q);
            }
            if show.contains("mask") {
                self.new_mask();
                self.set_mask_tool(true);
            }
            // "lookask": Auto > Neutral on every photo of the folder.
            if show.contains("lookask") {
                let mut photos: Vec<PathBuf> = path.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| develop_engine::files::is_supported(p)).collect();
                photos.sort();
                self.ask_look_batch(looks::LOOKS[0].0, photos);
            }
            // "delete": the Delete question for the open photo; "deleteyes" answers it, for tests.
            if show.contains("delete") {
                self.delete_ask = Some(vec![path.clone()]);
                self.delete_test_yes = show.contains("deleteyes");
            }
        }
        self.quick_windows(ctx);
        self.sharing_window(ctx);
        self.delete_window(ctx);
        self.look_ask_window(ctx);
        self.poll_export(ctx);
        self.advance_batch(ctx);
        if (ctx.zoom_factor() - self.ui_size).abs() > 0.001 && std::env::var_os("DEVELOP_ZOOM").is_none() {
            self.ui_size = ctx.zoom_factor();
            if let Some(file) = ui_size_file() {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(file, format!("{}\n", self.ui_size));
            }
        }
        if self.remember && !ctx.input(|i| i.pointer.any_down()) {
            self.presets.save_if_changed(&self.export);
        }

        // Remember this photo's settings; the file is written shortly after the last change.
        if self.remember {
            self.filmstrip.editing = self.editing_version.clone();
            if self.editing_version.is_some() {
                self.save_edited_version(ctx);
            } else if let (Some(loaded), Some(defaults)) = (&self.loaded, &self.defaults) {
                let current = self.storable(self.snapshot());
                let defaults = self.storable(defaults.clone());
                self.store.update(&loaded.path, &current, &defaults);
            }
            if self.editing_version.is_none() {
                self.update_thumbnail(ctx);
            }
            self.update_version_thumbs(ctx);
            self.store.flush(false);
            if let Some(kept) = self.store.take_kept_aside().last() {
                self.error = Some(format!("This photo had an edit file Develop can't read (damaged, or from a newer version). It is kept as {}, and your edit is saved in a new one.", kept.file_name().unwrap_or_default().to_string_lossy()));
            }
            if self.store.pending() {
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            }
        }
        // `--look <n>`: once the picture is ready, put the Auto look on it.
        if self.loaded.is_some() && self.render.is_some() && self.loading.is_none() {
            if let Some((n, strength)) = self.pending_look.take() {
                if let Some((look, _, _)) = n.checked_sub(1).and_then(|i| looks::LOOKS.get(i)) {
                    self.apply_look(*look, strength);
                    if self.pending_export.is_some() {
                        eprintln!("look {look:?} {:?}", auto::sliders(self));
                    }
                }
            }
        }
        // `--auto-wb <file>`: once the picture is ready, find the white balance, write it, quit.
        if self.loaded.is_some() && self.render.is_some() && self.loading.is_none() {
            if let Some(path) = self.pending_auto_wb.take() {
                let skin_only = self.auto_wb_skin;
                let result = self.auto_white_balance(skin_only).map_or_else(|| serde_json::json!({"error": "the photo could not be measured"}), |o| o.to_json());
                let _ = std::fs::write(&path, result.to_string());
                if self.pending_export.is_none() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        // `--export <file>`: once the picture and its profile are ready, export and quit.
        if self.loaded.is_some() && self.render.is_some() && self.export_job.is_none() && !self.reload && self.loading.is_none() {
            if let Some(path) = self.pending_export.take() {
                if let Some(format) = path.extension().and_then(|e| e.to_str()).and_then(export::Format::from_extension) {
                    self.export.format = format;
                }
                self.quit_after_export = true;
                self.start_export(path, ctx);
                if self.export_job.is_none() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}

/// Where the chosen UI size is kept.
fn ui_size_file() -> Option<PathBuf> {
    settings::settings_dir().map(|d| d.join("ui-size.txt"))
}

/// Add an empty mask and select it.
fn new_mask(list: &mut Vec<masks::Mask>, selected: &mut Option<usize>) {
    if list.len() >= masks::MAX_MASKS {
        return;
    }
    list.push(masks::Mask::new(masks::next_name(list)));
    *selected = Some(list.len() - 1);
}

/// The stroke being painted is done: it goes onto the selected mask.
fn finish_mask_stroke(list: &mut [masks::Mask], selected: Option<usize>, paint: &mut Option<masks::Stroke>, state: &std::cell::RefCell<masks::Drawn>, preview: &spots::Preview) {
    let Some(stroke) = paint.take() else { return };
    let Some(i) = selected.filter(|&i| i < list.len()) else { return };
    state.borrow_mut().finish(i, &list[i].strokes, &stroke, preview);
    list[i].strokes.push(stroke);
}

/// What the mask brush changes as the pointer clicks and paints.
struct MaskInput<'a> {
    masks: &'a mut Vec<masks::Mask>,
    selected: &'a mut Option<usize>,
    paint: &'a mut Option<masks::Stroke>,
    state: &'a std::cell::RefCell<masks::Drawn>,
    preview: &'a spots::Preview,
}

impl MaskInput<'_> {
    /// A drag paints a stroke, a click a single dab, onto the selected mask (a new one when
    /// none is). Alt paints with the other mode (Add or Erase). Nothing starts while `pan`
    /// (Space) is held.
    fn handle(&mut self, brush: &masks::Stroke, ui: &egui::Ui, response: &egui::Response, map: &spots::ScreenMap, pan: bool) {
        let aspect = map.aspect();
        let inside = |t: [f32; 2]| (0.0..=1.0).contains(&t[0]) && (0.0..=1.0).contains(&t[1]);
        let alt = ui.input(|i| i.modifiers.alt);
        if response.drag_started_by(egui::PointerButton::Primary) && !pan {
            if let Some(t) = ui.input(|i| i.pointer.press_origin()).map(|o| map.to_texture(o)).filter(|&t| inside(t)) {
                self.start(brush, t, alt);
            }
        }
        let released = !ui.input(|i| i.pointer.primary_down());
        if let Some(stroke) = self.paint.as_mut() {
            if let Some(p) = response.interact_pointer_pos() {
                masks::paint_on(stroke, map.to_texture(p), aspect);
            }
            if released {
                self.finish();
            }
        }
        if response.clicked() && self.paint.is_none() && !pan {
            if let Some(t) = response.interact_pointer_pos().map(|p| map.to_texture(p)).filter(|&t| inside(t)) {
                self.start(brush, t, alt);
                self.finish();
            }
        }
    }

    fn start(&mut self, brush: &masks::Stroke, t: [f32; 2], alt: bool) {
        if self.selected.filter(|&i| i < self.masks.len()).is_none() {
            new_mask(self.masks, self.selected);
        }
        if self.selected.is_some() {
            *self.paint = Some(masks::Stroke { points: vec![t], erase: brush.erase ^ alt, ..brush.clone() });
        }
    }

    fn finish(&mut self) {
        finish_mask_stroke(self.masks, *self.selected, self.paint, self.state, self.preview);
    }
}

/// What the spot tool changes as the pointer clicks, drags and paints.
struct SpotInput<'a> {
    spots: &'a mut Vec<spots::Spot>,
    selected: &'a mut Option<usize>,
    /// The outline being dragged: spot, source rather than target, grab offset.
    drag: &'a mut Option<(usize, bool, [f32; 2])>,
    paint: &'a mut Option<Vec<[f32; 2]>>,
    /// The healing of the spots there already, for choosing a new one's source.
    grids: &'a std::cell::RefCell<Vec<Option<spots::HealGrid>>>,
}

impl SpotInput<'_> {
    /// Clicks add a circle (or select the spot clicked); drags on an outline move it; drags
    /// elsewhere paint a stroke, which becomes a spot when the button is let go. Nothing
    /// starts while `pan` (Space) is held.
    fn handle(&mut self, brush: &spots::Spot, preview: &spots::Preview, ui: &egui::Ui, response: &egui::Response, map: &spots::ScreenMap, pan: bool) {
        let aspect = map.aspect();
        let inside = |t: [f32; 2]| (0.0..=1.0).contains(&t[0]) && (0.0..=1.0).contains(&t[1]);
        if response.drag_started_by(egui::PointerButton::Primary) && !pan {
            if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
                let t = map.to_texture(origin);
                match spots::hit(self.spots, *self.selected, t, aspect) {
                    Some((i, source)) => {
                        let s = &self.spots[i];
                        let anchor = if source { [s.sx, s.sy] } else { [s.x, s.y] };
                        *self.drag = Some((i, source, [anchor[0] - t[0], anchor[1] - t[1]]));
                        *self.selected = Some(i);
                    }
                    None if inside(t) && self.spots.len() < spots::MAX_SPOTS => *self.paint = Some(vec![t]),
                    None => {}
                }
            }
        }
        let released = !ui.input(|i| i.pointer.primary_down());
        if let Some((i, source, offset)) = *self.drag {
            if let (Some(p), Some(s)) = (response.interact_pointer_pos(), self.spots.get_mut(i)) {
                let t = map.to_texture(p);
                let at = [t[0] + offset[0], t[1] + offset[1]];
                if source {
                    (s.sx, s.sy) = (at[0], at[1]);
                } else {
                    s.move_target(at[0], at[1]);
                }
            }
            if released {
                *self.drag = None;
            }
        }
        if let Some(path) = self.paint.as_mut() {
            if let Some(p) = response.interact_pointer_pos() {
                spots::paint_on(path, map.to_texture(p), brush.radius, aspect);
            }
            if released {
                let path = self.paint.take().unwrap_or_default();
                self.add(path, brush, preview, aspect);
            }
        }
        if response.clicked() && self.paint.is_none() {
            let Some(p) = response.interact_pointer_pos() else { return };
            let t = map.to_texture(p);
            if !inside(t) {
                return;
            }
            match spots::hit(self.spots, *self.selected, t, aspect) {
                Some((i, _)) => *self.selected = Some(i),
                None => self.add(vec![t], brush, preview, aspect),
            }
        }
    }

    fn add(&mut self, path: Vec<[f32; 2]>, brush: &spots::Spot, preview: &spots::Preview, aspect: f32) {
        if let Some(i) = spots::add(self.spots, &path, brush, preview, &self.grids.borrow(), aspect) {
            *self.selected = Some(i);
        }
    }
}

/// When a version was saved, briefly: "14:32" today, "12 Nov" this year, else "12 Nov 2025".
fn when(seconds: u64) -> String {
    let now = settings::now_seconds();
    // Local time is not needed to the minute here; UTC offset from the system is enough.
    let days = |s: u64| s / 86_400;
    let (y, m, d) = civil(days(seconds) as i64);
    let (ny, _, _) = civil(days(now) as i64);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if days(seconds) == days(now) {
        let t = seconds % 86_400;
        format!("today {:02}:{:02} UTC", t / 3600, t / 60 % 60)
    } else if y == ny {
        format!("{d} {}", MONTHS[(m - 1) as usize])
    } else {
        format!("{d} {} {y}", MONTHS[(m - 1) as usize])
    }
}

/// Year, month, day from days since 1970 (Howard Hinnant's civil-from-days).
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}
