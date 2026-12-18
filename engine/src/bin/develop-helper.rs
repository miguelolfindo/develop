//! A desktop helper without the app, for tests: makes working copies for the Develop server
//! that looks after the library.
//!
//! `develop-helper --library DIR [--server URL] [--name NAME] [--no-gpu]`

use std::path::PathBuf;
use std::time::Duration;

use develop_engine::helper;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let Some(library) = value("--library").map(PathBuf::from) else {
        eprintln!("usage: develop-helper --library DIR [--server URL] [--name NAME]");
        std::process::exit(2);
    };
    let Some(key) = helper::library_key(&library) else {
        eprintln!("no Develop server looks after this library (no key file)");
        std::process::exit(1);
    };
    let Some(server) = value("--server").or_else(|| helper::discover(&key.id, Duration::from_secs(5))) else {
        eprintln!("no server found on the network");
        std::process::exit(1);
    };
    let speed = helper::rate();
    let name = value("--name").unwrap_or_else(|| std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "helper".into()));
    println!("helper {name}: server {server}, speed test {speed:.2} s");
    let maker = develop_engine::workcopy::Maker::new(!args.iter().any(|a| a == "--no-gpu"));
    let settings = helper::Settings { library, server, key: key.key, name, speed, temp: std::env::temp_dir().join("develop-helper"), maker };
    let note = std::sync::atomic::AtomicBool::new(false);
    helper::run(&settings, &helper::Controls::default(), &|m| {
        println!("{m}");
        if !note.swap(true, std::sync::atomic::Ordering::Relaxed) {
            println!("first-photo test: {}", settings.maker.note.lock().unwrap());
        }
    });
}
