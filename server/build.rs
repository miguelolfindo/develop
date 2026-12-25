//! On Windows: the icon and name the system shows for the server, for one when it asks whether
//! it may use the network.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../assets/app.rc");
        println!("cargo:rerun-if-changed=../assets/icon.ico");
        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
        let mut parts: Vec<&str> = version.split(['.', '-']).take(3).collect();
        parts.resize(3, "0");
        let icon = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default()).join("../assets/icon.ico").display().to_string().replace('\\', "\\\\");
        let rc = std::fs::read_to_string("../assets/app.rc").expect("assets/app.rc");
        let rc = rc.replace("@ICON@", &icon).replace("@COMMAS@", &format!("{},0", parts.join(","))).replace("@VERSION@", &version);
        let rc = rc.replace("\"FileDescription\", \"Develop\"", "\"FileDescription\", \"Develop server\"").replace("develop.exe", "develop-server.exe");
        let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("app.rc");
        std::fs::write(&out, rc).expect("write app.rc");
        if let Err(e) = embed_resource::compile(&out, embed_resource::NONE).manifest_optional() {
            panic!("{e}");
        }
    }
}
