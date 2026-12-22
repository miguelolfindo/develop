//! Packs the Lensfun lens profiles (../lensfun) into one compressed file for the library: a phone
//! app has no folder of them to read. For each file: the lengths of its name and text (u32,
//! little-endian), the name, the text.

use std::io::Write;
use std::path::{Path, PathBuf};

fn main() {
    let folder = Path::new("../lensfun");
    println!("cargo:rerun-if-changed=../lensfun");
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml"))).collect();
    files.sort();
    if files.is_empty() {
        println!("cargo:warning=No lens profiles in the lensfun folder: photos will be drawn without lens corrections from profiles");
    }
    let mut pack = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    for file in files {
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let text = std::fs::read(&file).expect("a lens profile file could not be read");
        for len in [name.len(), text.len()] {
            pack.write_all(&(len as u32).to_le_bytes()).unwrap();
        }
        pack.write_all(name.as_bytes()).unwrap();
        pack.write_all(&text).unwrap();
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("lensfun.pack");
    std::fs::write(out, pack.finish().unwrap()).unwrap();
}
