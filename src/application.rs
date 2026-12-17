//! Application setup: actions, accelerators, styling, about and shortcuts dialogs.

use crate::ui::window::Window;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static WINDOW: RefCell<Option<Rc<Window>>> = const { RefCell::new(None) };
}

pub fn apply_color_scheme(scheme: &str) {
    let sm = adw::StyleManager::default();
    sm.set_color_scheme(match scheme {
        "light" => adw::ColorScheme::ForceLight,
        "dark" => adw::ColorScheme::ForceDark,
        _ => adw::ColorScheme::Default,
    });
}

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(crate::APP_ID)
        .resource_base_path("/fr/arnaudmichel/baleine")
        .build();

    app.connect_startup(|_| {
        let provider = gtk::CssProvider::new();
        provider.load_from_resource("/fr/arnaudmichel/baleine/style.css");
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            // Icons shipped in the resource bundle.
            gtk::IconTheme::for_display(&display)
                .add_resource_path("/fr/arnaudmichel/baleine/icons");
        }
        apply_color_scheme(&crate::config::get().color_scheme);
    });

    app.connect_activate(|app| {
        let existing = WINDOW.with(|w| w.borrow().as_ref().map(|w| w.window.clone()));
        if let Some(win) = existing {
            win.present();
            return;
        }
        let win = Window::new(app);
        win.window.present();
        crate::debug::maybe_run(&win.window);
        WINDOW.with(|w| *w.borrow_mut() = Some(win));
    });

    setup_actions(&app);
    app.run()
}

fn active_window(app: &adw::Application) -> Option<gtk::Window> {
    app.active_window()
}

fn setup_actions(app: &adw::Application) {
    let quit = gio::SimpleAction::new("quit", None);
    let a = app.clone();
    quit.connect_activate(move |_, _| {
        if let Some(w) = a.active_window() {
            w.close();
        }
        a.quit();
    });
    app.add_action(&quit);
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.set_accels_for_action("window.close", &["<Control>w"]);

    let prefs = gio::SimpleAction::new("preferences", None);
    prefs.connect_activate(|_, _| {
        let ctx = WINDOW.with(|w| w.borrow().as_ref().map(|w| w.ctx()));
        if let Some(ctx) = ctx {
            crate::ui::preferences::open(&ctx);
        }
    });
    app.add_action(&prefs);
    app.set_accels_for_action("app.preferences", &["<Control>comma"]);

    let about = gio::SimpleAction::new("about", None);
    let a = app.clone();
    about.connect_activate(move |_, _| show_about(&a));
    app.add_action(&about);

    let shortcuts = gio::SimpleAction::new("shortcuts", None);
    let a = app.clone();
    shortcuts.connect_activate(move |_, _| show_shortcuts(&a));
    app.add_action(&shortcuts);
    app.set_accels_for_action("app.shortcuts", &["<Control>question"]);
}

fn show_about(app: &adw::Application) {
    let about = adw::AboutDialog::builder()
        .application_name("Baleine")
        .application_icon(crate::APP_ID)
        .developer_name("Arnaud Michel")
        .version(crate::VERSION)
        .comments(gettext(
            "Manage containers, images, volumes and networks of Docker or Podman, with a native GNOME interface.",
        ))
        .license_type(gtk::License::Gpl30)
        .website("https://arnaudmichel.fr/projects/baleine")
        .issue_url("https://github.com/MrArnaudMichel/baleine/issues")
        .build();
    about.add_credit_section(
        Some(&gettext("Built with")),
        &[
            "GTK https://gtk.org",
            "libadwaita https://gnome.pages.gitlab.gnome.org/libadwaita/",
            "gtk-rs https://gtk-rs.org",
            "bollard https://github.com/fussybeaver/bollard",
        ],
    );
    about.add_legal_section(
        "Docker",
        None,
        gtk::License::Custom,
        Some(&gettext(
            "Docker is a trademark of Docker, Inc. Baleine is not affiliated with Docker, Inc.",
        )),
    );
    if let Some(w) = active_window(app) {
        about.present(Some(&w));
    }
}

fn show_shortcuts(app: &adw::Application) {
    let dialog = adw::ShortcutsDialog::new();
    let general = adw::ShortcutsSection::new(Some(&gettext("General")));
    for (title, accel) in [
        (gettext("Preferences"), "<Control>comma"),
        (gettext("Keyboard Shortcuts"), "<Control>question"),
        (gettext("Refresh"), "F5"),
        (gettext("Search"), "<Control>f"),
        (gettext("Close Window"), "<Control>w"),
        (gettext("Quit"), "<Control>q"),
    ] {
        general.add(adw::ShortcutsItem::new(&title, accel));
    }
    dialog.add(general);
    let containers = adw::ShortcutsSection::new(Some(&gettext("Containers & Images")));
    for (title, accel) in [
        (gettext("Run a Container"), "<Control>n"),
        (gettext("Pull an Image"), "<Control>p"),
    ] {
        containers.add(adw::ShortcutsItem::new(&title, accel));
    }
    dialog.add(containers);
    let nav = adw::ShortcutsSection::new(Some(&gettext("Navigation")));
    for (i, title) in [
        gettext("Containers"),
        gettext("Images"),
        gettext("Volumes"),
        gettext("Networks"),
        gettext("Builds"),
        gettext("Docker Hub"),
        gettext("Engine"),
    ]
    .iter()
    .enumerate()
    {
        nav.add(adw::ShortcutsItem::new(title, &format!("<Alt>{}", i + 1)));
    }
    nav.add(adw::ShortcutsItem::new(&gettext("Go Back"), "<Alt>Left"));
    dialog.add(nav);
    if let Some(w) = active_window(app) {
        dialog.present(Some(&w));
    }
}

/// The main window, if any (used by preferences to apply changes live).
pub fn window() -> Option<Rc<Window>> {
    WINDOW.with(|w| w.borrow().clone())
}
