mod api;
mod application;
mod config;
mod debug;
mod engine;
mod format;
mod runtime;
mod ui;

pub const APP_ID: &str = "fr.arnaudmichel.baleine";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const GETTEXT_PACKAGE: &str = "baleine";

fn locale_dir() -> std::path::PathBuf {
    // Explicit override, e.g. to test a translation.
    if let Some(dir) = std::env::var_os("BALEINE_LOCALEDIR") {
        return dir.into();
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let target = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/target"));
    if exe.starts_with(target) {
        // `cargo run`: catalogs compiled by build.rs.
        return target.join("locale");
    }
    // Installed layout: <prefix>/bin/baleine → <prefix>/share/locale (/app/share/locale in Flatpak).
    exe.parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("share/locale"))
        .unwrap_or_else(|| "/usr/share/locale".into())
}

fn main() -> gtk::glib::ExitCode {
    use gettextrs::*;
    let exe = std::env::current_exe().unwrap_or_default();
    let target = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/target"));
    if exe.starts_with(target) && std::env::var_os("GSETTINGS_SCHEMA_DIR").is_none() {
        // `cargo run`: the schema compiled by build.rs.
        // SAFETY: before any other thread exists (first statements of main).
        unsafe { std::env::set_var("GSETTINGS_SCHEMA_DIR", target.join("schemas")) };
    }
    // SAFETY: first statement of main, before GTK, GLib or the Tokio runtime
    // start any thread, so nothing reads the environment concurrently.
    unsafe {
        setlocale(LocaleCategory::LcAll, "");
    }
    let _ = bindtextdomain(GETTEXT_PACKAGE, locale_dir());
    let _ = bind_textdomain_codeset(GETTEXT_PACKAGE, "UTF-8");
    let _ = textdomain(GETTEXT_PACKAGE);

    gtk::gio::resources_register_include!("baleine.gresource")
        .expect("failed to register resources");
    gtk::glib::set_application_name("Baleine");
    application::run()
}
