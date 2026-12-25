//! `develop-server`: on file servers, and beside Develop on a computer. See lib.rs.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match develop_server_lib::Options::from_args(&args) {
        Some(options) => develop_server_lib::run(options),
        None => {
            eprintln!("usage: develop-server {}", develop_server_lib::USAGE);
            std::process::exit(2);
        }
    }
}
