//! Search everything (Ctrl+K): containers, images, volumes, networks,
//! sections and commands, from one entry.

use super::window::Section;
use super::{Ctx, widgets};
use crate::api::{self, Container};
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;

/// What a result opens.
#[derive(Clone)]
enum Target {
    Container(Box<Container>),
    Image(String),
    Volume(String),
    Network(String),
    Section(Section),
    Action(&'static str),
}

#[derive(Clone)]
struct Entry {
    title: String,
    subtitle: String,
    icon: &'static str,
    /// Lower-case text searched.
    haystack: String,
    target: Target,
}

impl Entry {
    fn new(title: String, subtitle: String, icon: &'static str, target: Target) -> Self {
        let haystack = format!("{title} {subtitle}").to_lowercase();
        Self {
            title,
            subtitle,
            icon,
            haystack,
            target,
        }
    }
}

/// How well `e` matches the terms: None if one term is missing; lower is
/// better (names starting with the query first).
pub fn score(title: &str, haystack: &str, query: &str) -> Option<u32> {
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.iter().any(|t| !haystack.contains(t)) {
        return None;
    }
    let title = title.to_lowercase();
    let first = terms.first().copied().unwrap_or("");
    Some(if title.starts_with(first) {
        0
    } else if title.contains(first) {
        1
    } else {
        2
    })
}

fn static_entries() -> Vec<Entry> {
    let mut v: Vec<Entry> = Section::ALL
        .iter()
        .map(|s| {
            Entry::new(
                s.title(),
                gettext("Go to section"),
                s.icon(),
                Target::Section(*s),
            )
        })
        .collect();
    for (title, icon, action) in [
        (
            gettext("Run Container…"),
            "media-playback-start-symbolic",
            "win.run",
        ),
        (
            gettext("Pull Image…"),
            "folder-download-symbolic",
            "win.pull",
        ),
        (
            gettext("Open Compose File…"),
            "document-open-symbolic",
            "win.compose",
        ),
        (gettext("Resource Usage"), "chart-symbolic", "win.usage"),
        (
            gettext("Preferences"),
            "preferences-system-symbolic",
            "app.preferences",
        ),
        (
            gettext("Keyboard Shortcuts"),
            "preferences-desktop-keyboard-shortcuts-symbolic",
            "app.shortcuts",
        ),
        (gettext("Help"), "help-browser-symbolic", "app.help"),
    ] {
        v.push(Entry::new(
            title,
            gettext("Command"),
            icon,
            Target::Action(action),
        ));
    }
    v
}

pub fn open(ctx: &Rc<Ctx>) {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text(gettext(
            "Search containers, images, volumes, networks and commands",
        ))
        .hexpand(true)
        .build();
    let list = gtk::ListBox::new();
    list.add_css_class("navigation-sidebar");
    list.set_selection_mode(gtk::SelectionMode::Browse);
    let scroller = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let body = widgets::vbox(6);
    body.set_margin_top(12);
    body.set_margin_bottom(6);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.append(&entry);
    body.append(&scroller);
    let dialog = adw::Dialog::builder()
        .title(gettext("Search"))
        .content_width(620)
        .content_height(480)
        .child(&body)
        .build();

    let entries: Rc<RefCell<Vec<Entry>>> = Rc::new(RefCell::new(static_entries()));
    let shown: Rc<RefCell<Vec<Entry>>> = Default::default();

    let render = {
        let (entries, shown, list, entry) =
            (entries.clone(), shown.clone(), list.clone(), entry.clone());
        Rc::new(move || {
            let q = entry.text().to_lowercase();
            let mut found: Vec<(u32, Entry)> = entries
                .borrow()
                .iter()
                .filter_map(|e| {
                    if q.trim().is_empty() {
                        // Without a query: sections and commands only.
                        matches!(e.target, Target::Section(_) | Target::Action(_))
                            .then(|| (0, e.clone()))
                    } else {
                        score(&e.title, &e.haystack, &q).map(|s| (s, e.clone()))
                    }
                })
                .collect();
            found.sort_by_key(|(s, _)| *s);
            found.truncate(50);
            widgets::clear_list(&list);
            for (_, e) in &found {
                let row = adw::ActionRow::builder()
                    .use_markup(false)
                    .title(&e.title)
                    .subtitle(&e.subtitle)
                    .activatable(true)
                    .build();
                row.add_prefix(&gtk::Image::from_icon_name(e.icon));
                list.append(&row);
            }
            if found.is_empty() {
                list.append(&widgets::placeholder_row(&gettext("No results")));
            }
            *shown.borrow_mut() = found.into_iter().map(|(_, e)| e).collect();
            if let Some(first) = list.row_at_index(0) {
                list.select_row(Some(&first));
            }
        })
    };

    let activate = {
        let (ctx, shown, dialog) = (ctx.clone(), shown.clone(), dialog.clone());
        Rc::new(move |index: i32| {
            let Some(e) = shown.borrow().get(index.max(0) as usize).cloned() else {
                return;
            };
            dialog.close();
            go(&ctx, e.target);
        })
    };

    let r = render.clone();
    entry.connect_search_changed(move |_| r());
    let (a, l) = (activate.clone(), list.clone());
    entry.connect_activate(move |_| a(l.selected_row().map_or(0, |r| r.index())));
    let a = activate.clone();
    list.connect_row_activated(move |_, row| a(row.index()));
    // Arrows move in the results while typing.
    let keys = gtk::EventControllerKey::new();
    let l = list.clone();
    let adj = scroller.vadjustment();
    keys.connect_key_pressed(move |_, key, _, _| {
        let step = match key {
            gtk::gdk::Key::Down => 1,
            gtk::gdk::Key::Up => -1,
            _ => return glib::Propagation::Proceed,
        };
        let i = l.selected_row().map_or(0, |r| r.index()) + step;
        if let Some(row) = l.row_at_index(i.max(0)) {
            l.select_row(Some(&row));
            // Keep the focus in the entry, and the row in view.
            if let Some(p) = row.compute_point(&l, &gtk::graphene::Point::new(0.0, 0.0)) {
                let (top, h) = (p.y() as f64, row.height() as f64);
                if top < adj.value() {
                    adj.set_value(top);
                } else if top + h > adj.value() + adj.page_size() {
                    adj.set_value(top + h - adj.page_size());
                }
            }
        }
        glib::Propagation::Stop
    });
    entry.add_controller(keys);
    render();
    dialog.present(Some(&ctx.window));
    entry.grab_focus();

    // Engine objects arrive a moment later.
    if ctx.engine.borrow().is_none() {
        return;
    }
    let (entries2, render2) = (entries.clone(), render.clone());
    ctx.spawn(
        gettext("Cannot search"),
        async {
            let (c, i, v, n) = futures_util::join!(
                api::list_containers(),
                api::list_images(),
                api::list_volumes(),
                api::list_networks(),
            );
            Ok((c?, i?, v.unwrap_or_default(), n.unwrap_or_default()))
        },
        move |(containers, images, volumes, networks)| {
            let mut e = entries2.borrow_mut();
            for c in containers {
                e.push(Entry::new(
                    c.name.clone(),
                    format!("{} · {} · {}", gettext("Container"), c.image, c.status),
                    "container-symbolic",
                    Target::Container(Box::new(c)),
                ));
            }
            for i in images.into_iter().filter(|i| !i.dangling) {
                e.push(Entry::new(
                    i.reference(),
                    format!("{} · {}", gettext("Image"), crate::format::short_id(&i.id)),
                    "image-layers-symbolic",
                    Target::Image(i.reference()),
                ));
            }
            for v in volumes {
                e.push(Entry::new(
                    v.name.clone(),
                    format!("{} · {}", gettext("Volume"), v.driver),
                    "volume-symbolic",
                    Target::Volume(v.name),
                ));
            }
            for n in networks {
                e.push(Entry::new(
                    n.name.clone(),
                    format!("{} · {}", gettext("Network"), n.subnet),
                    "network-symbolic",
                    Target::Network(n.name),
                ));
            }
            drop(e);
            render2();
        },
    );
}

fn go(ctx: &Rc<Ctx>, target: Target) {
    let search = ctx.search_in.borrow().clone();
    match target {
        Target::Container(c) => super::container_details::open(ctx, &c, None),
        Target::Image(r) => super::image_details::open(ctx, r),
        Target::Volume(name) => {
            if let Some(f) = search {
                f(Section::Volumes, name);
            }
        }
        Target::Network(name) => {
            if let Some(f) = search {
                f(Section::Networks, name);
            }
        }
        Target::Section(s) => {
            let nav = ctx.navigate.borrow().clone();
            if let Some(f) = nav {
                f(s);
            }
        }
        Target::Action(name) => {
            let _ = WidgetExt::activate_action(&ctx.window, name, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn scoring() {
        let hay = "web-1 container · nginx · up 2 hours";
        assert_eq!(score("web-1", hay, "web"), Some(0));
        assert_eq!(score("web-1", hay, "nginx"), Some(2));
        assert_eq!(score("web-1", hay, "eb up"), Some(1));
        assert_eq!(score("web-1", hay, "redis"), None);
    }
}
