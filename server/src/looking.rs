//! This machine looks at photos itself for automatic keywords (see auto_words.rs), when no computer
//! does: one photo at a time on one processor thread, at the times it makes phone copies too
//! (not while the page says to leave the work to computers, while paused or while the machine is
//! busy). The picture model is in memory only while there are photos to look at.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use develop_engine::look::{self, Looker};
use develop_engine::{auto_words, files, workcopy};

use crate::{machine, overview, resolve, Server};

/// Photos picked at a time, newest first.
const BATCH: usize = 200;
/// The model leaves the memory when there was nothing to look at for this long.
const KEEP_MODEL: Duration = Duration::from_secs(120);
/// The long side of the preview that is looked at: enough for the model's 224 at the short side.
const PREVIEW: u32 = 640;

pub fn work(s: &Server, idle_below: f32) {
    let words = &s.search.words;
    let mut looker: Option<(Looker, Instant)> = None;
    let mut batch: Vec<String> = Vec::new();
    loop {
        words.looking.store(false, Ordering::Relaxed);
        if looker.as_ref().is_some_and(|l| l.1.elapsed() > KEEP_MODEL) {
            looker = None;
        }
        let own = s.overview.own.load(Ordering::Relaxed);
        let wait = |seconds| std::thread::sleep(Duration::from_secs(seconds));
        // Copies phones wait for come first.
        if !s.queue().jobs.is_empty() {
            wait(2);
            continue;
        }
        if !words.on() || own == overview::OWN_NEVER || s.paused.load(Ordering::Relaxed) || !words.own_turn() || s.search.updating_all() {
            batch.clear();
            wait(2);
            continue;
        }
        let Some((list, looked_for)) = words.words() else {
            *words.problem.lock().unwrap() = Some("Your own words need a computer once: open Develop on one of yours.".into());
            wait(5);
            continue;
        };
        if own == overview::OWN_IDLE && machine::busy().is_some_and(|b| b >= idle_below) {
            wait(5);
            continue;
        }
        if batch.is_empty() {
            batch = s.search.with_photos(|p| words.next(p.iter(), BATCH));
            // (The first of them is the newest: taken from the end.)
            batch.reverse();
        }
        let Some(rel) = batch.pop() else {
            *words.problem.lock().unwrap() = None;
            wait(10);
            continue;
        };
        let model = match &mut looker {
            Some(l) => l,
            None => match open() {
                Ok(l) => looker.insert((l, Instant::now())),
                Err(why) => {
                    *words.problem.lock().unwrap() = Some(why);
                    batch.clear();
                    wait(60);
                    continue;
                }
            },
        };
        model.1 = Instant::now();
        *words.problem.lock().unwrap() = None;
        words.looking.store(true, Ordering::Relaxed);
        let Some(photo) = s.search.photo(&rel) else { continue };
        let found = workcopy::guarded(|| {
            let path = resolve(s, &rel).map_err(|e| e.1)?;
            let picture = s.from_computers.preview(&rel, &path, PREVIEW).ok_or("no preview")?;
            model.0.look(&picture).map(|n| auto_words::find(&n, &looked_for))
        });
        match found {
            Ok(found) => {
                let one = crate::auto_words::FoundThere { path: rel, size: photo.stamp.0, changed: photo.stamp.1 / 1000, words: found };
                s.search.found_words(&list, vec![one], false);
            }
            Err(_) => words.skip(&rel, &photo),
        }
    }
}

fn open() -> Result<Looker, String> {
    let model = files::find_model(auto_words::MODEL).ok_or("The picture model isn't installed with this server, so it leaves the looking to your computers.")?;
    if machine::free_memory().is_some_and(|free| free < look::MEMORY) {
        return Err(format!("This machine has too little free memory to look at photos ({:.1} GB are needed), so it leaves that to your computers.", look::MEMORY as f64 / 1e9));
    }
    Looker::open(&model)
}
