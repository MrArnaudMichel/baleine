//! `cargo xtask cargo-sources`: the crates of Cargo.lock as flatpak-builder
//! sources. flatpak-builder downloads every crate from static.crates.io and
//! vendors it into $CARGO_HOME, so the Flatpak build runs without network
//! access, as Flathub requires. Only crates.io dependencies are supported,
//! which is all Baleine uses.

use crate::{fail, read, root, write};
use serde_json::{Value, json};

const VENDOR: &str = "cargo/vendor";
const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

pub fn run(args: &[String]) {
    let root = root();
    let out = args
        .first()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join("build-aux/cargo-sources.json"));
    let (text, crates) = generate();
    write(&out, &text);
    println!("{crates} crates written to {}", out.display());
}

/// The JSON text of the sources, and the number of crates.
pub fn generate() -> (String, usize) {
    let lock: toml::Table = read(&root().join("Cargo.lock"))
        .parse()
        .unwrap_or_else(|e| fail(&format!("Cargo.lock: {e}")));
    let packages = lock
        .get("package")
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    let mut sources = Vec::new();
    for pkg in &packages {
        let field = |k: &str| pkg.get(k).and_then(|v| v.as_str()).unwrap_or_default();
        let (name, version, source) = (field("name"), field("version"), field("source"));
        if source.is_empty() {
            continue; // the local crate itself
        }
        if !source.starts_with(CRATES_IO) {
            fail(&format!("unsupported source for {name}: {source}"));
        }
        let checksum = field("checksum");
        let dest = format!("{VENDOR}/{name}-{version}");
        sources.push(json!({
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": format!("https://static.crates.io/crates/{name}/{name}-{version}.crate"),
            "sha256": checksum,
            "dest": dest,
        }));
        sources.push(json!({
            "type": "inline",
            // Written as Python's json.dumps did, so the file stays the same.
            "contents": format!("{{\"package\": \"{checksum}\", \"files\": {{}}}}"),
            "dest": dest,
            "dest-filename": ".cargo-checksum.json",
        }));
    }
    let crates = sources.len() / 2;
    sources.push(json!({
        "type": "inline",
        "contents": format!(
            "[source.vendored-sources]\ndirectory = \"{VENDOR}\"\n\n[source.crates-io]\nreplace-with = \"vendored-sources\"\n"
        ),
        "dest": "cargo",
        "dest-filename": "config.toml",
    }));
    let text = serde_json::to_string_pretty(&Value::Array(sources)).expect("JSON") + "\n";
    (text, crates)
}
