fn main() {
    glib_build_tools::compile_resources(&["data"], "data/resources.gresource.xml", "baleine.gresource");

    // Compile translations for running from the source tree (`cargo run`).
    // Installed builds (Flatpak) compile them into /app/share/locale.
    println!("cargo::rerun-if-changed=po");
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    if let Ok(entries) = std::fs::read_dir(root.join("po")) {
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("po") {
                continue;
            }
            let lang = path.file_stem().unwrap().to_string_lossy().to_string();
            let dir = root.join("target/locale").join(&lang).join("LC_MESSAGES");
            let _ = std::fs::create_dir_all(&dir);
            let status = std::process::Command::new("msgfmt")
                .arg(&path)
                .arg("-o")
                .arg(dir.join("baleine.mo"))
                .status();
            if !matches!(status, Ok(s) if s.success()) {
                println!("cargo::warning=msgfmt unavailable or failed for {lang}; translations disabled");
            }
        }
    }
}
