//! A desktop helper without the app, for tests: makes working copies for the Develop server
//! that looks after the library.
//!
//! `develop-helper --library FOLDER [--server URL] [--name NAME] [--no-gpu]`, FOLDER being one
//! of the library's folders as this computer sees it.

use std::path::PathBuf;

use develop_engine::helper;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let Some(library) = value("--library").map(PathBuf::from) else {
        eprintln!("usage: develop-helper --library DIR [--server URL] [--name NAME]");
        std::process::exit(2);
    };
    let name = value("--name").unwrap_or_else(|| std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "helper".into()));
    let folders = vec![library];
    let joined = match value("--server") {
        Some(server) => helper::join(&server, &folders, &name),
        None => helper::find_and_join(&folders, &name),
    };
    let joined = joined.unwrap_or_else(|e| {
        eprintln!("could not join a server: {e}");
        std::process::exit(1);
    });
    let speed = helper::rate();
    println!("helper {name}: server {}, folders {:?}, speed test {speed:.2} s", joined.server, joined.folders);
    let maker = std::sync::Arc::new(develop_engine::workcopy::Maker::new(!args.iter().any(|a| a == "--no-gpu")));
    let settings = helper::Settings { folders: joined.folders, server: joined.server, key: joined.key, name, speed, temp: std::env::temp_dir().join("develop-helper"), maker };
    let note = std::sync::atomic::AtomicBool::new(false);
    helper::run(&settings, &helper::Controls::default(), &|m| {
        println!("{m}");
        if !note.swap(true, std::sync::atomic::Ordering::Relaxed) {
            println!("first-photo test: {}", settings.maker.note.lock().unwrap());
        }
    }, std::time::Duration::MAX);
    println!("the server stopped answering or no longer knows this computer; run again to join it again");
}
