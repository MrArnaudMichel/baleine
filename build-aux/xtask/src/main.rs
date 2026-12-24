//! Maintenance commands of Baleine: `cargo xtask <command>`.

mod po;
mod release;
mod sources;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const HELP: &str = "\
Usage: cargo xtask <command>

Commands:
  po                     extract the strings into po/baleine.pot, merge them
                         into po/<lang>.po and check the translations
  cargo-sources [OUT]    write build-aux/cargo-sources.json (or OUT) from
                         Cargo.lock, for the offline Flatpak build
  release [VERSION] [--push] [--sign]
                         tag a release and write the Flathub files
  release --verify       only check the release metadata
  release --check        build and lint HEAD like Flathub, without tagging
  release --notes        print the CHANGELOG.md notes of the version
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("po") => po::run(),
        Some("cargo-sources") => sources::run(rest),
        Some("release") => release::run(rest),
        Some("help" | "-h" | "--help") | None => print!("{HELP}"),
        Some(other) => fail(&format!("unknown command '{other}'\n\n{HELP}")),
    }
}

/// The repository root.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("build-aux/xtask is two levels down")
        .to_path_buf()
}

pub fn fail(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1)
}

/// Run a command in `cwd`; stop with an error if it fails.
pub fn run(cwd: &Path, program: &str, args: &[&str]) {
    let status = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .status()
        .unwrap_or_else(|e| fail(&format!("cannot run {program}: {e}")));
    if !status.success() {
        fail(&format!("command failed: {program} {}", args.join(" ")));
    }
}

/// Run a command and return its trimmed standard output.
pub fn output(cwd: &Path, program: &str, args: &[&str]) -> String {
    let out = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stderr(Stdio::inherit())
        .output()
        .unwrap_or_else(|e| fail(&format!("cannot run {program}: {e}")));
    if !out.status.success() {
        fail(&format!("command failed: {program} {}", args.join(" ")));
    }
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Whether a command succeeds, its output discarded.
pub fn succeeds(cwd: &Path, program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A fresh empty directory under the system temporary directory.
pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("baleine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| fail(&format!("{}: {e}", dir.display())));
    dir
}

pub fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| fail(&format!("{}: {e}", path.display())))
}

pub fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(path, text).unwrap_or_else(|e| fail(&format!("{}: {e}", path.display())));
}
