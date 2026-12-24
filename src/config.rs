//! Persistent user settings.
//!
//! Preferences live in GSettings (schema `data/fr.arnaudmichel.baleine.gschema.xml`,
//! so `gsettings` and dconf can read and change them). When the schema is not
//! installed, they fall back to a JSON file in the user config directory, as
//! before. Application state that is not a preference (build history, recent
//! searches) is kept in `state.json` next to it
//! (`~/.var/app/<app-id>/config/baleine/` inside the Flatpak).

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
    /// Custom engine URL (unix://, tcp://, http(s)://, ssh://), used when `connection == "host"`.
    pub host: String,
    pub tls_verify: bool,
    /// Directory holding ca.pem, cert.pem and key.pem (empty: DOCKER_CERT_PATH, ~/.docker).
    pub tls_cert_dir: String,
    pub notifications: bool,
    pub confirm_delete: bool,
    pub only_running: bool,
    pub group_compose: bool,
    pub show_charts: bool,
    pub container_sort: String,
    pub image_sort: String,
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
    pub check_image_updates: bool,
    pub onboarding_done: bool,
    /// State, not preferences: stored in state.json.
    pub build_history: Vec<BuildRecord>,
    pub recent_searches: Vec<String>,
}

/// Fields of [`Settings`] stored in state.json rather than GSettings.
const STATE_KEYS: [&str; 2] = ["build_history", "recent_searches"];

impl Default for Settings {
    fn default() -> Self {
        Self {
            color_scheme: "system".into(),
            connection: "auto".into(),
            context: String::new(),
            host: String::new(),
            tls_verify: true,
            tls_cert_dir: String::new(),
            notifications: true,
            confirm_delete: true,
            only_running: false,
            group_compose: true,
            show_charts: true,
            container_sort: "created".into(),
            image_sort: "created".into(),
            log_tail: 1000,
            log_timestamps: false,
            log_wrap: true,
            shell: "/bin/sh".into(),
            start_command: String::new(),
            stop_command: String::new(),
            window_width: 1180,
            window_height: 760,
            window_maximized: false,
            check_image_updates: true,
            onboarding_done: false,
            build_history: Vec::new(),
            recent_searches: Vec::new(),
        }
    }
}

use gtk::gio;
use gtk::gio::prelude::*;
use gtk::glib;
use serde_json::{Map, Value};

thread_local! {
    static GSETTINGS: Option<gio::Settings> = open_gsettings();
    static SETTINGS: RefCell<Settings> = RefCell::new(load());
}

/// The GSettings object, if the schema is installed.
fn open_gsettings() -> Option<gio::Settings> {
    let source = gio::SettingsSchemaSource::default()?;
    source.lookup(crate::APP_ID, true)?;
    Some(gio::Settings::new(crate::APP_ID))
}

fn dir() -> PathBuf {
    glib::user_config_dir().join("baleine")
}

fn legacy_path() -> PathBuf {
    dir().join("settings.json")
}

fn state_path() -> PathBuf {
    dir().join("state.json")
}

fn gkey(field: &str) -> String {
    field.replace('_', "-")
}

fn read_json(path: &std::path::Path) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Value>(&text).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

fn write_json(path: &std::path::Path, value: &Value) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let result = serde_json::to_string_pretty(value)
        .map_err(anyhow::Error::from)
        .and_then(|json| {
            // Write then rename, so a crash never leaves a truncated file.
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, json)?;
            std::fs::rename(&tmp, path)?;
            Ok(())
        });
    if let Err(e) = result {
        eprintln!("baleine: cannot save {}: {e:#}", path.display());
    }
}

fn to_variant(value: &Value, ty: &glib::VariantTy) -> Option<glib::Variant> {
    Some(match ty.as_str() {
        "b" => value.as_bool()?.to_variant(),
        "s" => value.as_str()?.to_variant(),
        "i" => i32::try_from(value.as_i64()?).ok()?.to_variant(),
        "u" => u32::try_from(value.as_u64()?).ok()?.to_variant(),
        "d" => value.as_f64()?.to_variant(),
        _ => return None,
    })
}

fn from_variant(v: &glib::Variant) -> Option<Value> {
    Some(match v.type_().as_str() {
        "b" => Value::from(v.get::<bool>()?),
        "s" => Value::from(v.get::<String>()?),
        "i" => Value::from(v.get::<i32>()?),
        "u" => Value::from(v.get::<u32>()?),
        "d" => Value::from(v.get::<f64>()?),
        _ => return None,
    })
}

/// Write the preference fields of `fields` that GSettings knows and that
/// differ from what it holds.
fn store_gsettings(g: &gio::Settings, fields: &Map<String, Value>) {
    let Some(schema) = g.settings_schema() else {
        return;
    };
    for (field, value) in fields {
        let key = gkey(field);
        if STATE_KEYS.contains(&field.as_str()) || !schema.has_key(&key) {
            continue;
        }
        let current = g.value(&key);
        if from_variant(&current).as_ref() == Some(value) {
            continue;
        }
        match to_variant(value, current.type_()) {
            Some(v) => {
                if let Err(e) = g.set_value(&key, &v) {
                    eprintln!("baleine: cannot set {key}: {e}");
                }
            }
            None => eprintln!("baleine: invalid value for {key}: {value}"),
        }
    }
}

fn load() -> Settings {
    let defaults = serde_json::to_value(Settings::default()).unwrap_or_default();
    let mut fields = match defaults {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let legacy = read_json(&legacy_path());
    let state = read_json(&state_path());

    GSETTINGS.with(|g| match g {
        Some(g) => {
            // First start with GSettings: import the former JSON file once.
            if let Some(old) = &legacy
                && !g.boolean("migrated-json")
            {
                store_gsettings(g, old);
                let _ = g.set_boolean("migrated-json", true);
            }
            for field in fields.clone().keys() {
                let key = gkey(field);
                if g.settings_schema().is_some_and(|s| s.has_key(&key))
                    && let Some(v) = from_variant(&g.value(&key))
                {
                    fields.insert(field.clone(), v);
                }
            }
        }
        None => {
            if let Some(old) = &legacy {
                fields.extend(old.clone());
            }
        }
    });
    // State: state.json, or the former settings.json for its first start.
    let migrate_state = state.is_none() && legacy.is_some();
    let state_source = state.or(legacy).unwrap_or_default();
    let mut state = Map::new();
    for key in STATE_KEYS {
        if let Some(v) = state_source.get(key) {
            fields.insert(key.to_string(), v.clone());
            state.insert(key.to_string(), v.clone());
        }
    }
    if migrate_state {
        write_json(&state_path(), &Value::Object(state));
    }
    serde_json::from_value(Value::Object(fields)).unwrap_or_default()
}

fn save(settings: &Settings) {
    let Ok(Value::Object(fields)) = serde_json::to_value(settings) else {
        return;
    };
    let (state, prefs): (Map<String, Value>, Map<String, Value>) = fields
        .into_iter()
        .partition(|(k, _)| STATE_KEYS.contains(&k.as_str()));
    write_json(&state_path(), &Value::Object(state));
    GSETTINGS.with(|g| match g {
        Some(g) => store_gsettings(g, &prefs),
        None => write_json(&legacy_path(), &Value::Object(prefs)),
    });
}

/// Whether preferences are stored in GSettings (schema installed).
#[allow(dead_code)]
pub fn uses_gsettings() -> bool {
    GSETTINGS.with(|g| g.is_some())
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
