//! Persistent user settings, stored as JSON in the user config directory
//! (`~/.var/app/<app-id>/config/baleine/settings.json` inside the Flatpak).

use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildRecord {
    pub tag: String,
    pub context: String,
    pub dockerfile: String,
    pub timestamp: i64,
    pub success: bool,
    pub duration_secs: u64,
}

impl Default for BuildRecord {
    fn default() -> Self {
        Self {
            tag: String::new(),
            context: String::new(),
            dockerfile: "Dockerfile".into(),
            timestamp: 0,
            success: false,
            duration_secs: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// "system", "light" or "dark".
    pub color_scheme: String,
    /// "auto", "context" or "host".
    pub connection: String,
    /// Docker CLI context name, used when `connection == "context"`.
    pub context: String,
    /// Custom engine URL (unix://, tcp://, http://), used when `connection == "host"`.
    pub host: String,
    pub notifications: bool,
    pub confirm_delete: bool,
    pub only_running: bool,
    pub group_compose: bool,
    pub show_charts: bool,
    pub log_tail: u32,
    pub log_timestamps: bool,
    pub log_wrap: bool,
    /// Shell started by the Exec tab.
    pub shell: String,
    /// Commands run on the host to start/stop the engine (empty = auto-detect).
    pub start_command: String,
    pub stop_command: String,
    pub window_width: i32,
    pub window_height: i32,
    pub window_maximized: bool,
    pub build_history: Vec<BuildRecord>,
    pub recent_searches: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            color_scheme: "system".into(),
            connection: "auto".into(),
            context: String::new(),
            host: String::new(),
            notifications: true,
            confirm_delete: true,
            only_running: false,
            group_compose: true,
            show_charts: true,
            log_tail: 1000,
            log_timestamps: false,
            log_wrap: true,
            shell: "/bin/sh".into(),
            start_command: String::new(),
            stop_command: String::new(),
            window_width: 1180,
            window_height: 760,
            window_maximized: false,
            build_history: Vec::new(),
            recent_searches: Vec::new(),
        }
    }
}

thread_local! {
    static SETTINGS: RefCell<Settings> = RefCell::new(load());
}

fn path() -> PathBuf {
    gtk::glib::user_config_dir()
        .join("baleine")
        .join("settings.json")
}

fn load() -> Settings {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save(settings: &Settings) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_string_pretty(settings) {
        Ok(json) => {
            if let Err(e) = std::fs::write(&p, json) {
                eprintln!("baleine: cannot save settings: {e}");
            }
        }
        Err(e) => eprintln!("baleine: cannot serialize settings: {e}"),
    }
}

/// A snapshot of the current settings.
pub fn get() -> Settings {
    SETTINGS.with(|s| s.borrow().clone())
}

/// Mutate the settings and persist them immediately.
pub fn update(f: impl FnOnce(&mut Settings)) {
    SETTINGS.with(|s| {
        let mut s = s.borrow_mut();
        f(&mut s);
        save(&s);
    });
}
