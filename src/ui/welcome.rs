//! The dialog shown on first launch: what Baleine does, which engine it
//! found, and the few shortcuts worth knowing.

use super::{Ctx, widgets};
use adw::prelude::*;
use gettextrs::gettext;
use std::rc::Rc;

/// Show the dialog once, the first time Baleine starts.
pub fn maybe_open(ctx: &Rc<Ctx>) {
    if !crate::config::get().onboarding_done {
        open(ctx);
    }
}

pub fn open(ctx: &Rc<Ctx>) {
    let carousel = adw::Carousel::builder()
        .allow_scroll_wheel(true)
        .vexpand(true)
        .build();
    carousel.append(&intro_page());
    let (engine_page, refresh_engine) = engine_page(ctx);
    carousel.append(&engine_page);
    carousel.append(&tips_page());
    let dots = adw::CarouselIndicatorDots::builder()
        .carousel(&carousel)
        .build();

    let back = gtk::Button::with_mnemonic(&gettext("_Back"));
    let next = gtk::Button::with_mnemonic(&gettext("_Next"));
    next.add_css_class("suggested-action");
    let header = adw::HeaderBar::builder()
        .show_title(false)
        .show_end_title_buttons(true)
        .build();
    header.pack_start(&back);
    header.pack_end(&next);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    let body = widgets::vbox(12);
    body.set_margin_bottom(18);
    body.append(&carousel);
    body.append(&dots);
    toolbar.set_content(Some(&body));

    let dialog = adw::Dialog::builder()
        .title(gettext("Welcome to Baleine"))
        .content_width(560)
        .content_height(540)
        .child(&toolbar)
        .build();

    // The buttons follow the page: no Back on the first, Get Started on
    // the last.
    let update = {
        let (back, next, carousel) = (back.clone(), next.clone(), carousel.clone());
        move || {
            let page = carousel.position().round() as u32;
            let last = page + 1 >= carousel.n_pages();
            back.set_visible(page > 0);
            next.set_label(&if last {
                gettext("_Get Started")
            } else {
                gettext("_Next")
            });
            next.set_use_underline(true);
            if page == 1 {
                refresh_engine();
            }
        }
    };
    update();
    let u = update.clone();
    carousel.connect_page_changed(move |_, _| u());
    let c = carousel.clone();
    back.connect_clicked(move |_| {
        let page = c.position().round() as u32;
        if page > 0 {
            c.scroll_to(&c.nth_page(page - 1), true);
        }
    });
    let (c, d) = (carousel.clone(), dialog.clone());
    next.connect_clicked(move |_| {
        let page = c.position().round() as u32;
        if page + 1 < c.n_pages() {
            c.scroll_to(&c.nth_page(page + 1), true);
        } else {
            d.close();
        }
    });
    // However it is closed, do not show it again.
    dialog.connect_closed(|_| crate::config::update(|s| s.onboarding_done = true));
    dialog.present(Some(&ctx.window));
}

fn page(icon: &str, title: &str, description: &str) -> adw::StatusPage {
    let p = adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .description(description)
        .hexpand(true)
        .vexpand(true)
        .build();
    p.add_css_class("compact");
    p
}

fn intro_page() -> adw::StatusPage {
    page(
        "fr.arnaudmichel.baleine",
        &gettext("Welcome to Baleine"),
        &gettext(
            "Run and watch containers, manage images, volumes and networks, and follow Compose projects and pods, with Docker or Podman.",
        ),
    )
}

/// The engine page, and a function that updates it from the connection.
fn engine_page(ctx: &Rc<Ctx>) -> (adw::StatusPage, impl Fn() + Clone + 'static) {
    let p = page("engine-symbolic", "", "");
    let prefs = widgets::pill_button(&gettext("Connection Settings"), false);
    prefs.set_halign(gtk::Align::Center);
    prefs.set_action_name(Some("app.preferences"));
    p.set_child(Some(&prefs));
    let refresh = {
        let (p, ctx) = (p.clone(), ctx.clone());
        move || match ctx.engine.borrow().as_ref() {
            Some(info) => {
                let product = if info.is_podman() { "Podman" } else { "Docker" };
                p.set_title(&gettext("Connected to {}").replace("{}", product));
                p.set_description(Some(&crate::format::esc(&format!(
                    "{} {} · {}\n\n{}",
                    product,
                    info.version,
                    info.host.trim_start_matches("unix://"),
                    gettext(
                        "Baleine found this engine by itself. You can pick another one, local or remote over SSH or TLS, in the settings."
                    )
                ))));
            }
            None => {
                p.set_title(&gettext("No Engine Found"));
                p.set_description(Some(&gettext(
                    "Baleine needs Docker or Podman. Install one of them, or start it, and Baleine connects by itself. A remote engine can be set in the settings.",
                )));
            }
        }
    };
    (p, refresh)
}

fn tips_page() -> gtk::Box {
    let b = widgets::vbox(18);
    b.set_valign(gtk::Align::Center);
    b.set_hexpand(true);
    b.set_margin_start(24);
    b.set_margin_end(24);
    let title = gtk::Label::new(Some(&gettext("Good to Know")));
    title.add_css_class("title-1");
    b.append(&title);

    let shortcuts = gtk::ListBox::new();
    shortcuts.add_css_class("boxed-list");
    shortcuts.set_selection_mode(gtk::SelectionMode::None);
    for (accel, what) in [
        ("<Control>k", gettext("Find any container, image or command")),
        ("<Control>n", gettext("Run a new container")),
        ("F1", gettext("Open the user guide")),
        ("<Control>question", gettext("Show all keyboard shortcuts")),
    ] {
        let row = adw::ActionRow::builder().title(what).build();
        // ShortcutLabel is deprecated with the shortcuts window: write the
        // keys as GTK names them for the current keyboard.
        let keys = gtk::accelerator_parse(accel)
            .map(|(k, m)| gtk::accelerator_get_label(k, m).to_string())
            .unwrap_or_else(|| accel.to_string());
        let label = gtk::Label::new(Some(&keys));
        label.add_css_class("dim-label");
        label.add_css_class("numeric");
        label.set_valign(gtk::Align::Center);
        row.add_suffix(&label);
        shortcuts.append(&row);
    }
    b.append(&shortcuts);

    let options = gtk::ListBox::new();
    options.add_css_class("boxed-list");
    options.set_selection_mode(gtk::SelectionMode::None);
    let s = crate::config::get();
    let notify = adw::SwitchRow::builder()
        .title(gettext("Notifications"))
        .subtitle(gettext("When a container fails or a long task ends in the background"))
        .active(s.notifications)
        .build();
    notify.connect_active_notify(|r| {
        let on = r.is_active();
        crate::config::update(|s| s.notifications = on);
    });
    let updates = adw::SwitchRow::builder()
        .title(gettext("Check for Image Updates"))
        .subtitle(gettext("Ask the registries whether newer images exist"))
        .active(s.check_image_updates)
        .build();
    updates.connect_active_notify(|r| {
        let on = r.is_active();
        crate::config::update(|s| s.check_image_updates = on);
    });
    options.append(&notify);
    options.append(&updates);
    b.append(&options);
    b
}
