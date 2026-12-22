//! Docker Hub search (through the engine's registry search API).

use super::{Ctx, dialogs, widgets};
use crate::api;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::cell::Cell;
use std::rc::Rc;

const POPULAR: [&str; 12] = [
    "nginx", "postgres", "redis", "node", "python", "ubuntu", "alpine", "mysql", "mongo", "httpd",
    "rust", "traefik",
];

pub struct HubPage {
    pub page: adw::NavigationPage,
    ctx: Rc<Ctx>,
    entry: gtk::SearchEntry,
    stack: gtk::Stack,
    list: gtk::ListBox,
    error: adw::StatusPage,
    generation: Cell<u32>,
}

impl HubPage {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let (page, toolbar, _header) = widgets::nav_page(&gettext("Docker Hub"), "hub");
        let entry = gtk::SearchEntry::builder()
            .placeholder_text(gettext("Search images on Docker Hub"))
            .hexpand(true)
            .search_delay(450)
            .build();
        let clamp = adw::Clamp::builder()
            .maximum_size(640)
            .child(&entry)
            .build();
        clamp.set_margin_top(12);
        clamp.set_margin_start(18);
        clamp.set_margin_end(18);

        // Landing page with popular images
        let landing = widgets::status_page(
            "hub-symbolic",
            &gettext("Discover Images"),
            &gettext("Search the Docker Hub registry, then pull or run an image in one click."),
        );
        let flow = adw::WrapBox::builder()
            .child_spacing(8)
            .line_spacing(8)
            .justify(adw::JustifyMode::None)
            .halign(gtk::Align::Center)
            .build();
        let lbl = widgets::dim_label(&gettext("Popular:"));
        flow.append(&lbl);
        landing.set_child(Some(&flow));

        let list = widgets::boxed_list();
        let body = widgets::vbox(12);
        body.append(&list);
        let error = widgets::status_page("network-offline-symbolic", &gettext("Search Failed"), "");
        let retry = widgets::pill_button(&gettext("Try Again"), true);
        retry.set_halign(gtk::Align::Center);
        error.set_child(Some(&retry));
        let none = widgets::status_page(
            "system-search-symbolic",
            &gettext("No Results"),
            &gettext("Try a different search."),
        );
        let stack = gtk::Stack::new();
        stack.add_named(&landing, Some("landing"));
        stack.add_named(&widgets::spinner_page(), Some("loading"));
        stack.add_named(&widgets::page_body(&body), Some("results"));
        stack.add_named(&error, Some("error"));
        stack.add_named(&none, Some("none"));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&clamp);
        content.append(&stack);
        toolbar.set_content(Some(&content));

        let this = Rc::new(Self {
            page,
            ctx,
            entry,
            stack,
            list,
            error,
            generation: Cell::new(0),
        });
        for p in POPULAR {
            let b = gtk::Button::with_label(p);
            b.add_css_class("chip");
            let e = this.entry.clone();
            b.connect_clicked(move |_| e.set_text(p));
            flow.append(&b);
        }
        let w = Rc::downgrade(&this);
        this.entry.connect_search_changed(move |e| {
            if let Some(w) = w.upgrade() {
                w.search(e.text().trim().to_string());
            }
        });
        let w = Rc::downgrade(&this);
        this.page.connect_shown(move |_| {
            if let Some(w) = w.upgrade() {
                w.entry.grab_focus();
            }
        });
        let w = Rc::downgrade(&this);
        retry.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.search(w.entry.text().trim().to_string());
            }
        });
        this
    }

    pub fn focus(&self) {
        self.entry.grab_focus();
    }

    fn search(self: &Rc<Self>, term: String) {
        let generation_id = self.generation.get() + 1;
        self.generation.set(generation_id);
        if term.is_empty() {
            self.stack.set_visible_child_name("landing");
            return;
        }
        self.stack.set_visible_child_name("loading");
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let r = crate::runtime::run(api::search_images(term)).await;
            let Some(w) = w.upgrade() else { return };
            if w.generation.get() != generation_id {
                return; // a newer search is running
            }
            match r {
                Err(e) => {
                    w.error
                        .set_description(Some(&crate::format::esc(&format!("{e:#}"))));
                    w.stack.set_visible_child_name("error");
                }
                Ok(results) if results.is_empty() => w.stack.set_visible_child_name("none"),
                Ok(results) => {
                    widgets::clear_list(&w.list);
                    for r in results {
                        w.list.append(&w.result_row(&r));
                    }
                    w.stack.set_visible_child_name("results");
                }
            }
        });
    }

    fn result_row(self: &Rc<Self>, r: &api::SearchResult) -> adw::ActionRow {
        let name = r
            .name
            .trim_start_matches("docker.io/")
            .trim_start_matches("library/")
            .to_string();
        let row = widgets::plain_row(&name, &r.description);
        row.set_subtitle_lines(2);
        row.add_prefix(&gtk::Image::from_icon_name("image-layers-symbolic"));
        if r.official {
            row.add_suffix(&widgets::chip(&gettext("Official"), Some("chip-success")));
        }
        let stars = widgets::dim_label(&format!("★ {}", compact(r.stars)));
        stars.add_css_class("numeric");
        row.add_suffix(&stars);
        let pull = widgets::icon_button("folder-download-symbolic", &gettext("Pull"));
        let ctx = self.ctx.clone();
        let n = name.clone();
        pull.connect_clicked(move |_| {
            let ctx = ctx.clone();
            let n = n.clone();
            glib::spawn_future_local(async move {
                if let Some(reference) = dialogs::prompt(
                    &ctx,
                    &gettext("Pull Image"),
                    &gettext("Choose the tag to pull."),
                    &format!("{n}:latest"),
                    &gettext("Pull"),
                )
                .await
                {
                    dialogs::pull(&ctx, reference, None);
                }
            });
        });
        row.add_suffix(&pull);
        let run = widgets::icon_button("media-playback-start-symbolic", &gettext("Run"));
        let ctx = self.ctx.clone();
        run.connect_clicked(move |_| super::run_dialog::open(&ctx, Some(format!("{name}:latest"))));
        row.add_suffix(&run);
        row
    }
}

fn compact(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}
