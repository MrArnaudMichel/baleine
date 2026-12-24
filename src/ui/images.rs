//! Local images: filters, run, pull, push, tag, save/load, clean up.

use super::{Ctx, dialogs, widgets};
use crate::api::{self, Image};
use crate::format;
use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

pub struct ImagesPage {
    pub page: adw::NavigationPage,
    pub search_bar: gtk::SearchBar,
    search: gtk::SearchEntry,
    ctx: Rc<Ctx>,
    stack: gtk::Stack,
    list: gtk::ListBox,
    filter: adw::ToggleGroup,
    size_value: gtk::Label,
    count_value: gtk::Label,
    unused_value: gtk::Label,
    items: RefCell<Vec<Image>>,
    loaded: Cell<bool>,
    rendered: RefCell<String>,
    /// Image reference → a newer version exists in its registry.
    updates: RefCell<std::collections::HashMap<String, bool>>,
    updates_checked: Cell<Option<std::time::Instant>>,
    checking: Cell<bool>,
    selection: Rc<super::selection::Selection>,
}

impl ImagesPage {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let (page, toolbar, header) = widgets::nav_page(&gettext("Images"), "images");
        let pull = widgets::labeled_button("folder-download-symbolic", &gettext("_Pull"));
        pull.set_tooltip_text(Some(&gettext("Pull an image (Ctrl+P)")));
        pull.set_action_name(Some("win.pull"));
        header.pack_start(&pull);

        let menu = gio::Menu::new();
        menu.append(Some(&gettext("Load Image from File…")), Some("img.load"));
        menu.append(
            Some(&gettext("Remove Dangling Images")),
            Some("img.prune-dangling"),
        );
        menu.append(
            Some(&gettext("Remove All Unused Images")),
            Some("img.prune-all"),
        );
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&menu)
            .tooltip_text(gettext("More actions"))
            .build();
        widgets::a11y_from_tooltip(&more);
        header.pack_end(&more);
        let selection = super::selection::Selection::new(&ctx, &header, &toolbar);
        let sort = widgets::sort_button(
            &[
                (gettext("Newest First"), "created"),
                (gettext("Name"), "name"),
                (gettext("Size"), "size"),
            ],
            "img.sort",
        );
        header.pack_end(&sort);
        let (search_bar, search) =
            widgets::search_bar(&header, &toolbar, &gettext("Search images"));

        let cards = widgets::hbox(12);
        cards.set_homogeneous(true);
        let (c1, size_value) = widgets::stat_card(&gettext("Total size"));
        let (c2, count_value) = widgets::stat_card(&gettext("Images"));
        let (c3, unused_value) = widgets::stat_card(&gettext("Reclaimable (unused)"));
        cards.append(&c1);
        cards.append(&c2);
        cards.append(&c3);

        let filter = adw::ToggleGroup::new();
        for (name, label) in [
            ("all", gettext("All")),
            ("used", gettext("In use")),
            ("unused", gettext("Unused")),
            ("dangling", gettext("Dangling")),
        ] {
            filter.add(adw::Toggle::builder().name(name).label(label).build());
        }
        filter.set_active_name(Some("all"));
        filter.set_halign(gtk::Align::Start);

        let list = widgets::boxed_list();
        let body = widgets::vbox(18);
        body.append(&cards);
        body.append(&filter);
        body.append(&list);

        let empty = widgets::status_page(
            "image-layers-symbolic",
            &gettext("No Images"),
            &gettext(
                "Images are templates for containers. Pull one from a registry or build your own.",
            ),
        );
        let eb = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        eb.set_halign(gtk::Align::Center);
        let b1 = widgets::pill_button(&gettext("Pull an Image"), true);
        b1.set_action_name(Some("win.pull"));
        let b2 = widgets::pill_button(&gettext("Search Docker Hub"), false);
        b2.set_action_name(Some("win.section"));
        b2.set_action_target_value(Some(&5i32.to_variant()));
        eb.append(&b1);
        eb.append(&b2);
        empty.set_child(Some(&eb));
        widgets::stack_on_narrow(&ctx, &eb);

        let stack = gtk::Stack::new();
        stack.add_named(&widgets::spinner_page(), Some("loading"));
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&widgets::page_body(&body), Some("list"));
        toolbar.set_content(Some(&stack));

        widgets::narrow_header(&ctx, &header, &[sort.clone().upcast()]);
        let this = Rc::new(Self {
            page,
            search_bar,
            search,
            ctx: ctx.clone(),
            stack,
            list,
            filter,
            size_value,
            count_value,
            unused_value,
            items: RefCell::new(Vec::new()),
            loaded: Cell::new(false),
            rendered: RefCell::new(String::new()),
            selection,
            updates: RefCell::new(Default::default()),
            updates_checked: Cell::new(None),
            checking: Cell::new(false),
        });

        let group = gio::SimpleActionGroup::new();
        let sort = gio::SimpleAction::new_stateful(
            "sort",
            Some(glib::VariantTy::STRING),
            &crate::config::get().image_sort.to_variant(),
        );
        {
            let w = Rc::downgrade(&this);
            let (pull, cards) = (pull.clone(), cards.clone());
            ctx.on_layout(move |l| {
                let Some(w) = w.upgrade() else { return false };
                let narrow = l >= super::Layout::Narrow;
                widgets::compact(&pull, narrow);
                cards.set_visible(!narrow);
                // Before the first load, the list shows its spinner.
                if w.loaded.get() {
                    w.rebuild();
                }
                true
            });
        }
        let w = Rc::downgrade(&this);
        this.selection.connect_changed(move || {
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
        let w = Rc::downgrade(&this);
        this.selection.delete.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.delete_selected();
            }
        });
        let w = Rc::downgrade(&this);
        sort.connect_activate(move |a, v| {
            let Some(v) = v.and_then(|v| v.get::<String>()) else {
                return;
            };
            a.set_state(&v.to_variant());
            crate::config::update(|s| s.image_sort = v);
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
        group.add_action(&sort);
        let w = Rc::downgrade(&this);
        widgets::add_action(&group, "load", move || {
            if let Some(w) = w.upgrade() {
                w.load();
            }
        });
        for (name, all) in [("prune-dangling", false), ("prune-all", true)] {
            let w = Rc::downgrade(&this);
            widgets::add_action(&group, name, move || {
                if let Some(w) = w.upgrade() {
                    w.prune(all);
                }
            });
        }
        this.page.insert_action_group("img", Some(&group));

        let w = Rc::downgrade(&this);
        this.search.connect_search_changed(move |_| {
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
        let w = Rc::downgrade(&this);
        this.filter.connect_active_name_notify(move |_| {
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
        let w = Rc::downgrade(&this);
        ctx.add_refresher(&this.page, move || {
            if let Some(w) = w.upgrade() {
                w.refresh();
            }
        });
        let w = Rc::downgrade(&this);
        this.page.connect_shown(move |_| {
            if let Some(w) = w.upgrade() {
                w.refresh();
            }
        });
        this
    }

    pub fn refresh(self: &Rc<Self>) {
        if self.ctx.engine.borrow().is_none() {
            return;
        }
        if !self.loaded.get() {
            self.stack.set_visible_child_name("loading");
        }
        let w = Rc::downgrade(self);
        self.ctx.spawn(
            gettext("Cannot list images"),
            api::list_images(),
            move |items| {
                if let Some(w) = w.upgrade() {
                    w.loaded.set(true);
                    let refs: HashSet<String> = items.iter().map(|i| i.reference()).collect();
                    w.selection.retain(|r| refs.contains(r));
                    *w.items.borrow_mut() = items;
                    w.rebuild();
                    w.check_updates();
                }
            },
        );
    }

    /// Ask the registries whether newer versions of the images exist: for
    /// new images, and for all of them every six hours.
    fn check_updates(self: &Rc<Self>) {
        const EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 3600);
        if !crate::config::get().check_image_updates || self.checking.get() {
            return;
        }
        let stale = self
            .updates_checked
            .get()
            .is_none_or(|t| t.elapsed() > EVERY);
        let known = self.updates.borrow().clone();
        let todo: Vec<(String, Vec<String>)> = self
            .items
            .borrow()
            .iter()
            .filter(|i| !i.dangling && !i.digests.is_empty())
            .filter(|i| stale || !known.contains_key(&i.reference()))
            .map(|i| (i.reference(), i.digests.clone()))
            .collect();
        if todo.is_empty() {
            return;
        }
        self.checking.set(true);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let r = crate::runtime::run(api::updates_available(todo)).await;
            let Some(w) = w.upgrade() else { return };
            w.checking.set(false);
            if let Ok(found) = r {
                if w.updates_checked.get().is_none_or(|t| t.elapsed() > EVERY) {
                    w.updates_checked.set(Some(std::time::Instant::now()));
                }
                w.updates.borrow_mut().extend(found);
                w.rebuild();
            }
        });
    }

    fn rebuild(self: &Rc<Self>) {
        let mut items = self.items.borrow().clone();
        match crate::config::get().image_sort.as_str() {
            "name" => items.sort_by_key(|i| (i.repo.to_lowercase(), i.tag.clone())),
            "size" => items.sort_by_key(|i| std::cmp::Reverse(i.size)),
            _ => items.sort_by_key(|i| std::cmp::Reverse(i.created)),
        }
        let fingerprint = format!(
            "{}|{}|{:?}|{}|{}|{:?}|{:?}",
            self.narrow(),
            self.selection.state(),
            self.updates
                .borrow()
                .iter()
                .filter(|(_, u)| **u)
                .collect::<std::collections::BTreeMap<_, _>>(),
            self.search.text(),
            self.filter.active_name().unwrap_or_default(),
            crate::config::get().image_sort,
            items
                .iter()
                .map(|i| (&i.id, &i.repo, &i.tag, i.in_use, i.size, i.created))
                .collect::<Vec<_>>()
        );
        if *self.rendered.borrow() == fingerprint && self.list.first_child().is_some() {
            return;
        }
        *self.rendered.borrow_mut() = fingerprint;
        widgets::clear_list(&self.list);
        // Summary (count each image id once)
        let mut seen = HashSet::new();
        let (mut total, mut unused, mut n) = (0i64, 0i64, 0);
        for i in &items {
            if seen.insert(i.id.clone()) {
                n += 1;
                total += i.size;
                if !i.in_use {
                    unused += i.size;
                }
            }
        }
        self.size_value.set_text(&format::bytes(total));
        self.count_value.set_text(&n.to_string());
        self.unused_value.set_text(&format::bytes(unused));
        if items.is_empty() {
            self.stack.set_visible_child_name("empty");
            return;
        }
        self.stack.set_visible_child_name("list");
        let q = self.search.text().to_lowercase();
        let f = self
            .filter
            .active_name()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let mut count = 0;
        self.selection.begin();
        for img in items.iter().filter(|i| match f.as_str() {
            "used" => i.in_use,
            "unused" => !i.in_use,
            "dangling" => i.dangling,
            _ => true,
        }) {
            if !q.is_empty()
                && !img.repo.to_lowercase().contains(&q)
                && !img.tag.to_lowercase().contains(&q)
                && !img.id.contains(&q)
            {
                continue;
            }
            self.list.append(&self.image_row(img));
            count += 1;
        }
        if count == 0 {
            let w = Rc::downgrade(self);
            self.list.append(&widgets::no_match_row(
                &gettext("No images match the current filters"),
                move || {
                    if let Some(w) = w.upgrade() {
                        w.search.set_text("");
                        w.filter.set_active_name(Some("all"));
                    }
                },
            ));
        }
    }

    fn narrow(&self) -> bool {
        self.ctx.layout() >= super::Layout::Narrow
    }

    fn image_row(self: &Rc<Self>, img: &Image) -> adw::ActionRow {
        let narrow = self.narrow();
        let row = widgets::plain_row(
            // Phones: the tag joins the name instead of a chip.
            &if narrow && !img.dangling {
                img.reference()
            } else {
                img.repo.clone()
            },
            &format!(
                "{}  ·  {}  ·  {}",
                format::short_id(&img.id),
                format::ago(img.created),
                format::bytes(img.size)
            ),
        );
        row.set_activatable(true);
        row.add_prefix(&gtk::Image::from_icon_name("image-layers-symbolic"));
        let selecting = self.selection.active();
        if selecting {
            let check = self.selection.check(&img.reference());
            row.add_prefix(&check);
            row.set_activatable_widget(Some(&check));
        }
        if !narrow {
            row.add_suffix(&widgets::chip(
                &img.tag,
                Some(if img.dangling {
                    "chip-warning"
                } else {
                    "chip-neutral"
                }),
            ));
        }
        if img.in_use && !narrow {
            row.add_suffix(&widgets::chip(&gettext("In use"), Some("chip-success")));
        }
        if self.updates.borrow().get(&img.reference()) == Some(&true) {
            let update = gtk::Button::with_label(&gettext("Update"));
            update.add_css_class("chip");
            update.set_valign(gtk::Align::Center);
            update.set_tooltip_text(Some(&gettext(
                "A newer version is available in the registry: pull it",
            )));
            let ctx = self.ctx.clone();
            let r = img.reference();
            let w = Rc::downgrade(self);
            update.connect_clicked(move |_| {
                let w = w.clone();
                let r2 = r.clone();
                dialogs::pull(
                    &ctx,
                    r.clone(),
                    Some(Box::new(move || {
                        if let Some(w) = w.upgrade() {
                            w.updates.borrow_mut().insert(r2.clone(), false);
                        }
                    })),
                );
            });
            row.add_suffix(&update);
        }
        let run = widgets::icon_button("media-playback-start-symbolic", &gettext("Run"));
        let ctx = self.ctx.clone();
        let r = img.reference();
        run.connect_clicked(move |_| super::run_dialog::open(&ctx, Some(r.clone())));
        if !narrow {
            row.add_suffix(&run);
        }

        let (menu, group) = image_menu(&self.ctx, img);
        if narrow {
            // The buttons of the row move to its menu on phones.
            let s = gio::Menu::new();
            s.append(Some(&gettext("Run…")), Some("i.run"));
            s.append(Some(&gettext("Delete")), Some("i.delete"));
            menu.prepend_section(None, &s);
            let (ctx, r) = (self.ctx.clone(), img.reference());
            widgets::add_action(&group, "run", move || {
                super::run_dialog::open(&ctx, Some(r.clone()))
            });
            let (ctx, im) = (self.ctx.clone(), img.clone());
            widgets::add_action(&group, "delete", move || delete_image(&ctx, &im, None));
        }
        row.insert_action_group("i", Some(&group));
        row.add_suffix(&widgets::menu_button(&menu, &gettext("More actions")));

        if !narrow {
            let delete = widgets::icon_button("user-trash-symbolic", &gettext("Delete"));
            let ctx = self.ctx.clone();
            let im = img.clone();
            delete.connect_clicked(move |_| delete_image(&ctx, &im, None));
            row.add_suffix(&delete);
        }

        if !selecting {
            let ctx = self.ctx.clone();
            let r = img.reference();
            row.connect_activated(move |_| super::image_details::open(&ctx, r.clone()));
        }
        row
    }

    /// Delete the selected images.
    fn delete_selected(self: &Rc<Self>) {
        let ids = self.selection.ids();
        let images: Vec<Image> = self
            .items
            .borrow()
            .iter()
            .filter(|i| ids.contains(&i.reference()))
            .cloned()
            .collect();
        if images.is_empty() {
            return;
        }
        let w = Rc::downgrade(self);
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            let n = images.len();
            let in_use = images.iter().filter(|i| i.in_use).count();
            let mut body = ngettext(
                "{} image will be deleted from this machine.",
                "{} images will be deleted from this machine.",
                n as u32,
            )
            .replace("{}", &n.to_string());
            if in_use > 0 {
                body.push(' ');
                body.push_str(
                    &ngettext(
                        "{} of them is used by containers and will be kept.",
                        "{} of them are used by containers and will be kept.",
                        in_use as u32,
                    )
                    .replace("{}", &in_use.to_string()),
                );
            }
            if !ctx
                .confirm(&gettext("Delete Images?"), &body, &gettext("Delete"), true)
                .await
            {
                return;
            }
            // Images used by containers are not forced: removing them would
            // need the containers removed first.
            let todo: Vec<(String, bool)> = images
                .into_iter()
                .filter(|i| !i.in_use)
                .map(|i| (i.reference(), i.all_tags.len() > 1))
                .collect();
            let done = todo.len();
            ctx.act(
                gettext("Cannot delete some images"),
                async move {
                    let results = futures_util::future::join_all(
                        todo.into_iter()
                            .map(|(r, force)| api::remove_image(r, force)),
                    )
                    .await;
                    results.into_iter().collect::<anyhow::Result<Vec<_>>>()?;
                    Ok(())
                },
                Some(
                    ngettext("{} image deleted", "{} images deleted", done as u32)
                        .replace("{}", &done.to_string()),
                ),
            );
            if let Some(w) = w.upgrade() {
                w.selection.finish();
            }
        });
    }

    fn prune(self: &Rc<Self>, all: bool) {
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            let (heading, body) = if all {
                (
                    gettext("Remove All Unused Images?"),
                    gettext(
                        "Every image not used by a container will be deleted. They can be pulled again later.",
                    ),
                )
            } else {
                (
                    gettext("Remove Dangling Images?"),
                    gettext("Untagged images not referenced by any other image will be deleted."),
                )
            };
            if !ctx.confirm(&heading, &body, &gettext("Remove"), true).await {
                return;
            }
            let c2 = ctx.clone();
            ctx.spawn(
                gettext("Cannot clean up images"),
                api::prune_images(all),
                move |(n, space)| {
                    c2.toast(
                        &ngettext("{n} image removed, {size} reclaimed", "{n} images removed, {size} reclaimed", n as u32)
                            .replace("{n}", &n.to_string())
                            .replace("{size}", &format::bytes(space)),
                    );
                    c2.schedule_refresh();
                },
            );
        });
    }

    fn load(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(&gettext("Image archives")));
        filter.add_pattern("*.tar");
        filter.add_pattern("*.tar.gz");
        filter.add_pattern("*.tgz");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Load Image"))
            .filters(&filters)
            .build();
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            let Ok(file) = dialog.open_future(Some(&ctx.window)).await else {
                return;
            };
            let Some(path) = file.path() else { return };
            let c2 = ctx.clone();
            let title = gettext("Loading {}").replace(
                "{}",
                &path.file_name().unwrap_or_default().to_string_lossy(),
            );
            ctx.spawn_task(
                gettext("Cannot load image"),
                &title,
                api::load_image(path),
                move |msg| {
                    c2.toast(
                        if msg.is_empty() {
                            gettext("Image loaded")
                        } else {
                            msg
                        }
                        .as_str(),
                    );
                    c2.schedule_refresh();
                },
            );
        });
    }
}

/// Actions shared by the list rows and the details page.
pub fn image_menu(ctx: &Rc<Ctx>, img: &Image) -> (gio::Menu, gio::SimpleActionGroup) {
    let menu = gio::Menu::new();
    let group = gio::SimpleActionGroup::new();
    let r = img.reference();
    let s1 = gio::Menu::new();
    if !img.dangling {
        s1.append(Some(&gettext("Pull Latest Version")), Some("i.pull"));
        s1.append(Some(&gettext("Push to Registry")), Some("i.push"));
    }
    s1.append(Some(&gettext("Add Tag…")), Some("i.tag"));
    menu.append_section(None, &s1);
    let s2 = gio::Menu::new();
    s2.append(Some(&gettext("Save to File…")), Some("i.save"));
    s2.append(Some(&gettext("Inspect")), Some("i.inspect"));
    s2.append(Some(&gettext("Copy ID")), Some("i.copy"));
    menu.append_section(None, &s2);
    if !img.dangling {
        let s3 = gio::Menu::new();
        s3.append(Some(&gettext("Scan for Vulnerabilities")), Some("i.scan"));
        s3.append(
            Some(&gettext("Export Software Bill of Materials…")),
            Some("i.sbom"),
        );
        menu.append_section(None, &s3);
    }
    {
        let ctx = ctx.clone();
        let r = r.clone();
        widgets::add_action(&group, "scan", move || super::scan::scan(&ctx, r.clone()));
    }
    {
        let ctx = ctx.clone();
        let r = r.clone();
        widgets::add_action(&group, "sbom", move || super::scan::sbom(&ctx, r.clone()));
    }

    {
        let ctx = ctx.clone();
        let r = r.clone();
        widgets::add_action(&group, "pull", move || dialogs::pull(&ctx, r.clone(), None));
    }
    {
        let ctx = ctx.clone();
        let r = r.clone();
        widgets::add_action(&group, "push", move || dialogs::push(&ctx, r.clone()));
    }
    {
        let ctx = ctx.clone();
        let r = r.clone();
        let repo = img.repo.clone();
        widgets::add_action(&group, "tag", move || {
            let ctx = ctx.clone();
            let r = r.clone();
            let repo = repo.clone();
            glib::spawn_future_local(async move {
                let Some(new) = dialogs::prompt(
                    &ctx,
                    &gettext("Add Tag"),
                    &gettext("New reference for {}, for example “registry.example.com/app:v2”.")
                        .replace("{}", &r),
                    &format!("{repo}:"),
                    &gettext("Tag"),
                )
                .await
                else {
                    return;
                };
                let (nrepo, ntag) = match new.rsplit_once(':') {
                    Some((a, b)) if !b.contains('/') && !b.is_empty() => {
                        (a.to_string(), b.to_string())
                    }
                    _ => (new.trim_end_matches(':').to_string(), "latest".to_string()),
                };
                ctx.act(
                    gettext("Cannot tag image"),
                    api::tag_image(r, nrepo, ntag),
                    Some(gettext("Tag added")),
                );
            });
        });
    }
    {
        let ctx = ctx.clone();
        let r = r.clone();
        widgets::add_action(&group, "save", move || {
            let name = r.replace(['/', ':'], "_");
            let dialog = gtk::FileDialog::builder()
                .title(gettext("Save Image"))
                .initial_name(format!("{name}.tar"))
                .build();
            let ctx = ctx.clone();
            let r = r.clone();
            glib::spawn_future_local(async move {
                let Ok(file) = dialog.save_future(Some(&ctx.window)).await else {
                    return;
                };
                let Some(path) = file.path() else { return };
                let c2 = ctx.clone();
                let title = gettext("Saving {}").replace("{}", &r);
                ctx.spawn_task(
                    gettext("Cannot save image"),
                    &title,
                    api::save_image(r, path),
                    move |n| {
                        c2.toast(
                            &gettext("Image saved ({})").replace("{}", &format::bytes(n as i64)),
                        );
                    },
                );
            });
        });
    }
    {
        let ctx = ctx.clone();
        let r = r.clone();
        widgets::add_action(&group, "inspect", move || {
            let r2 = r.clone();
            dialogs::show_inspect(&ctx, r.clone(), async move {
                let i = api::inspect_image(r2).await?;
                Ok(serde_json::to_string_pretty(&i)?)
            })
        });
    }
    {
        let ctx = ctx.clone();
        let id = img.id.clone();
        widgets::add_action(&group, "copy", move || ctx.copy(&id));
    }
    (menu, group)
}

/// Delete an image (asking for force if it is used by containers).
pub fn delete_image(ctx: &Rc<Ctx>, img: &Image, after: Option<Box<dyn Fn()>>) {
    let ctx = ctx.clone();
    let img = img.clone();
    glib::spawn_future_local(async move {
        let reference = img.reference();
        let body = if img.in_use {
            gettext("“{}” is used by containers. Deleting it also requires removing those containers first, or forcing the removal of the tag.")
        } else {
            gettext("“{}” will be deleted from this machine.")
        }
        .replace("{}", &reference);
        if !ctx
            .confirm(&gettext("Delete Image?"), &body, &gettext("Delete"), true)
            .await
        {
            return;
        }
        // Deleting by tag only untags if other tags remain; by id for dangling ones.
        let force = img.all_tags.len() > 1 || img.in_use;
        let c2 = ctx.clone();
        let r2 = reference.clone();
        ctx.spawn(
            gettext("Cannot delete image"),
            api::remove_image(reference, force),
            move |_| {
                c2.toast(&gettext("Image {} deleted").replace("{}", &r2));
                c2.schedule_refresh();
                if let Some(f) = after {
                    f();
                }
            },
        );
    });
}
