//! Volumes: list with usage, create, delete, prune, browse through a container.

use super::{Ctx, dialogs, widgets};
use crate::api::{self, VolumeItem};
use crate::format;
use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct VolumesPage {
    pub page: adw::NavigationPage,
    pub search_bar: gtk::SearchBar,
    search: gtk::SearchEntry,
    ctx: Rc<Ctx>,
    stack: gtk::Stack,
    list: gtk::ListBox,
    filter: adw::ToggleGroup,
    summary: gtk::Label,
    items: RefCell<Vec<VolumeItem>>,
    loaded: Cell<bool>,
    selection: Rc<super::selection::Selection>,
}

impl VolumesPage {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let (page, toolbar, header) = widgets::nav_page(&gettext("Volumes"), "volumes");
        let create = widgets::labeled_button("list-add-symbolic", &gettext("_Create"));
        header.pack_start(&create);
        let menu = gio::Menu::new();
        menu.append(Some(&gettext("Remove Unused Volumes")), Some("vol.prune"));
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&menu)
            .tooltip_text(gettext("More actions"))
            .build();
        widgets::a11y_from_tooltip(&more);
        header.pack_end(&more);
        let selection = super::selection::Selection::new(&ctx, &header, &toolbar);
        let (search_bar, search) =
            widgets::search_bar(&header, &toolbar, &gettext("Search volumes"));

        let top = widgets::hbox(12);
        let summary = gtk::Label::new(None);
        summary.add_css_class("dim-label");
        summary.set_hexpand(true);
        summary.set_xalign(0.0);
        let filter = adw::ToggleGroup::new();
        for (name, label) in [
            ("all", gettext("All")),
            ("used", gettext("In use")),
            ("unused", gettext("Unused")),
        ] {
            filter.add(adw::Toggle::builder().name(name).label(label).build());
        }
        filter.set_active_name(Some("all"));
        top.append(&summary);
        top.append(&filter);
        let list = widgets::boxed_list();
        let body = widgets::vbox(18);
        body.append(&top);
        body.append(&list);

        let empty = widgets::status_page(
            "volume-symbolic",
            &gettext("No Volumes"),
            &gettext(
                "Volumes store data that outlives containers. Create one, or mount one when running a container.",
            ),
        );
        let b = widgets::pill_button(&gettext("Create a Volume"), true);
        empty.set_child(Some(&b));

        let stack = gtk::Stack::new();
        stack.add_named(&widgets::spinner_page(), Some("loading"));
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&widgets::page_body(&body), Some("list"));
        toolbar.set_content(Some(&stack));

        widgets::narrow_header(&ctx, &header, &[]);
        let this = Rc::new(Self {
            page,
            search_bar,
            search,
            ctx: ctx.clone(),
            stack,
            list,
            filter,
            summary,
            items: RefCell::new(Vec::new()),
            loaded: Cell::new(false),
            selection,
        });
        for btn in [&create, &b] {
            {
            let w = Rc::downgrade(&this);
            let create = create.clone();
            ctx.on_layout(move |l| {
                let Some(w) = w.upgrade() else { return false };
                let narrow = l >= super::Layout::Narrow;
                widgets::compact(&create, narrow);
                w.summary.set_visible(!narrow);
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
            btn.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.create();
                }
            });
        }
        let group = gio::SimpleActionGroup::new();
        let w = Rc::downgrade(&this);
        widgets::add_action(&group, "prune", move || {
            if let Some(w) = w.upgrade() {
                w.prune();
            }
        });
        this.page.insert_action_group("vol", Some(&group));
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
            gettext("Cannot list volumes"),
            api::list_volumes(),
            move |items| {
                if let Some(w) = w.upgrade() {
                    w.loaded.set(true);
                    w.selection.retain(|n| items.iter().any(|v| v.name == n));
                    *w.items.borrow_mut() = items;
                    w.rebuild();
                }
            },
        );
    }

    fn rebuild(self: &Rc<Self>) {
        let items = self.items.borrow().clone();
        widgets::clear_list(&self.list);
        let total: i64 = items.iter().filter_map(|v| v.size).sum();
        let used = items.iter().filter(|v| !v.used_by.is_empty()).count();
        self.summary.set_text(
            &ngettext("{n} volume · {used} in use · {size}", "{n} volumes · {used} in use · {size}", items.len() as u32)
                .replace("{n}", &items.len().to_string())
                .replace("{used}", &used.to_string())
                .replace("{size}", &format::bytes(total)),
        );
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
        let mut n = 0;
        self.selection.begin();
        for v in items.iter().filter(|v| match f.as_str() {
            "used" => !v.used_by.is_empty(),
            "unused" => v.used_by.is_empty(),
            _ => true,
        }) {
            if !q.is_empty() && !v.name.to_lowercase().contains(&q) {
                continue;
            }
            n += 1;
            let sub = format!(
                "{}  ·  {}  ·  {}",
                v.driver,
                if v.created > 0 {
                    format::ago(v.created)
                } else {
                    "—".into()
                },
                v.size.map(format::bytes).unwrap_or_else(|| "—".into())
            );
            let display = if v.name.len() > 40 && v.name.chars().all(|c| c.is_ascii_hexdigit()) {
                format::short_id(&v.name)
            } else {
                v.name.clone()
            };
            let row = widgets::plain_row(&display, &sub);
            row.set_tooltip_text(Some(&format!("{}\n{}", v.name, v.mountpoint)));
            row.add_prefix(&gtk::Image::from_icon_name("volume-symbolic"));
            if self.selection.active() {
                let check = self.selection.check(&v.name);
                row.add_prefix(&check);
                row.set_activatable_widget(Some(&check));
            }
            let narrow = self.ctx.layout() >= super::Layout::Narrow;
            if narrow {
                // Phones: no chips; whether it is used goes in the subtitle.
                row.set_subtitle(&if v.used_by.is_empty() {
                    gettext("Unused")
                } else {
                    gettext("Used by {}").replace("{}", &v.used_by.join(", "))
                });
            } else if v.used_by.is_empty() {
                row.add_suffix(&widgets::chip(&gettext("Unused"), Some("chip-neutral")));
            } else {
                let c = widgets::chip(&v.used_by.join(", "), Some("chip-success"));
                c.set_ellipsize(gtk::pango::EllipsizeMode::End);
                c.set_max_width_chars(28);
                c.set_tooltip_text(Some(
                    &gettext("Used by {}").replace("{}", &v.used_by.join(", ")),
                ));
                row.add_suffix(&c);
            }
            let menu = gio::Menu::new();
            let data = gio::Menu::new();
            data.append(Some(&gettext("Browse Files")), Some("v.browse"));
            data.append(Some(&gettext("Back Up…")), Some("v.backup"));
            data.append(Some(&gettext("Restore From Backup…")), Some("v.restore"));
            data.append(Some(&gettext("Clone…")), Some("v.clone"));
            menu.append_section(None, &data);
            let info = gio::Menu::new();
            info.append(Some(&gettext("Inspect")), Some("v.inspect"));
            info.append(Some(&gettext("Copy Name")), Some("v.copy"));
            info.append(Some(&gettext("Copy Mount Point")), Some("v.copy-path"));
            menu.append_section(None, &info);
            if narrow {
                let s = gio::Menu::new();
                s.append(Some(&gettext("Delete")), Some("v.delete"));
                menu.append_section(None, &s);
            }
            let group = gio::SimpleActionGroup::new();
            for (action, f) in [
                ("browse", browse as fn(&Rc<Ctx>, String)),
                ("backup", backup),
                ("restore", restore),
                ("clone", clone),
            ] {
                let ctx = self.ctx.clone();
                let n = v.name.clone();
                widgets::add_action(&group, action, move || f(&ctx, n.clone()));
            }
            {
                let ctx = self.ctx.clone();
                let n = v.name.clone();
                widgets::add_action(&group, "inspect", move || {
                    dialogs::show_inspect(&ctx, n.clone(), api::inspect_volume_json(n.clone()))
                });
            }
            {
                let ctx = self.ctx.clone();
                let n = v.name.clone();
                widgets::add_action(&group, "copy", move || ctx.copy(&n));
            }
            {
                let ctx = self.ctx.clone();
                let p = v.mountpoint.clone();
                widgets::add_action(&group, "copy-path", move || ctx.copy(&p));
            }
            row.insert_action_group("v", Some(&group));
            row.add_suffix(&widgets::menu_button(&menu, &gettext("More actions")));
            let delete = widgets::icon_button("user-trash-symbolic", &gettext("Delete"));
            let ctx = self.ctx.clone();
            let vv = v.clone();
            delete.connect_clicked(move |_| {
                let ctx = ctx.clone();
                let v = vv.clone();
                glib::spawn_future_local(async move {
                    let body = if v.used_by.is_empty() {
                        gettext("All data stored in “{}” will be lost.").replace("{}", &v.name)
                    } else {
                        gettext("“{name}” is used by {containers}. Those containers must be removed first. All data will be lost.")
                            .replace("{name}", &v.name)
                            .replace("{containers}", &v.used_by.join(", "))
                    };
                    if ctx.confirm(&gettext("Delete Volume?"), &body, &gettext("Delete"), true).await {
                        ctx.act(gettext("Cannot delete volume"), api::remove_volume(v.name.clone()), Some(gettext("Volume deleted")));
                    }
                });
            });
            if narrow {
                let d = delete.clone();
                widgets::add_action(&group, "delete", move || d.emit_clicked());
            } else {
                row.add_suffix(&delete);
            }
            self.list.append(&row);
        }
        if n == 0 {
            let w = Rc::downgrade(self);
            self.list.append(&widgets::no_match_row(
                &gettext("No volumes match the current filters"),
                move || {
                    if let Some(w) = w.upgrade() {
                        w.search.set_text("");
                        w.filter.set_active_name(Some("all"));
                    }
                },
            ));
        }
    }

    fn delete_selected(self: &Rc<Self>) {
        let selected = self.selection.ids();
        if selected.is_empty() {
            return;
        }
        // Volumes used by containers cannot be deleted: leave them out.
        let names: Vec<String> = self
            .items
            .borrow()
            .iter()
            .filter(|v| v.used_by.is_empty() && selected.contains(&v.name))
            .map(|v| v.name.clone())
            .collect();
        let kept = selected.len() - names.len();
        let w = Rc::downgrade(self);
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            let n = names.len();
            let mut body = ngettext(
                "{} volume and all its data will be deleted.",
                "{} volumes and all their data will be deleted.",
                n as u32,
            )
            .replace("{}", &n.to_string());
            if kept > 0 {
                body.push(' ');
                body.push_str(
                    &ngettext(
                        "{} volume used by containers will be kept.",
                        "{} volumes used by containers will be kept.",
                        kept as u32,
                    )
                    .replace("{}", &kept.to_string()),
                );
            }
            if !ctx
                .confirm(&gettext("Delete Volumes?"), &body, &gettext("Delete"), true)
                .await
            {
                return;
            }
            ctx.act(
                gettext("Cannot delete some volumes"),
                async move {
                    let results =
                        futures_util::future::join_all(names.into_iter().map(api::remove_volume))
                            .await;
                    results.into_iter().collect::<anyhow::Result<Vec<_>>>()?;
                    Ok(())
                },
                Some(
                    ngettext("{} volume deleted", "{} volumes deleted", n as u32)
                        .replace("{}", &n.to_string()),
                ),
            );
            if let Some(w) = w.upgrade() {
                w.selection.finish();
            }
        });
    }

    fn create(self: &Rc<Self>) {
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            if let Some(name) = dialogs::prompt(
                &ctx,
                &gettext("New Volume"),
                &gettext("Name of the volume to create (local driver)."),
                "",
                &gettext("Create"),
            )
            .await
            {
                // Empty: the engine picks a random name.
                let name = name.trim().to_string();
                if !name.is_empty() && !api::valid_name(&name) {
                    ctx.toast(&super::run_dialog::name_rule());
                    return;
                }
                ctx.act(
                    gettext("Cannot create volume"),
                    async move {
                        api::create_volume(name, String::new(), Default::default())
                            .await
                            .map(|_| ())
                    },
                    Some(gettext("Volume created")),
                );
            }
        });
    }

    fn prune(self: &Rc<Self>) {
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            if !ctx
                .confirm(
                    &gettext("Remove Unused Volumes?"),
                    &gettext("Every volume not used by at least one container will be deleted with its data."),
                    &gettext("Remove"),
                    true,
                )
                .await
            {
                return;
            }
            let c2 = ctx.clone();
            ctx.spawn(
                gettext("Cannot remove volumes"),
                api::prune_volumes(),
                move |(n, space)| {
                    c2.toast(
                        &ngettext("{n} volume removed, {size} reclaimed", "{n} volumes removed, {size} reclaimed", n as u32)
                            .replace("{n}", &n.to_string())
                            .replace("{size}", &format::bytes(space)),
                    );
                    c2.schedule_refresh();
                },
            );
        });
    }
}

/// Browse the files of a volume through a helper container, removed when
/// the dialog closes.
fn browse(ctx: &Rc<Ctx>, volume: String) {
    let c2 = ctx.clone();
    let title = volume.clone();
    ctx.spawn(
        gettext("Cannot open the volume"),
        api::volume_helper(volume),
        move |id| {
            let fb = super::files::FilesView::new(c2.clone(), &id);
            fb.set_root(api::HELPER_MOUNT);
            let header = adw::HeaderBar::new();
            let toolbar = adw::ToolbarView::new();
            toolbar.add_top_bar(&header);
            toolbar.set_content(Some(&fb.widget));
            let dialog = adw::Dialog::builder()
                .title(&title)
                .content_width(760)
                .content_height(620)
                .child(&toolbar)
                .build();
            dialog.connect_closed(move |_| {
                let _ = &fb;
                let id = id.clone();
                glib::spawn_future_local(async move {
                    let _ = crate::runtime::run(api::remove_helper(id)).await;
                });
            });
            dialog.present(Some(&c2.window));
        },
    );
}

fn backup(ctx: &Rc<Ctx>, volume: String) {
    let dialog = gtk::FileDialog::builder()
        .title(gettext("Back Up Volume"))
        .initial_name(format!(
            "{volume}-{}.tar",
            format::local_time(format::now(), "%Y%m%d")
        ))
        .build();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let Ok(file) = dialog.save_future(Some(&ctx.window)).await else {
            return;
        };
        let Some(dest) = file.path() else { return };
        let c2 = ctx.clone();
        ctx.spawn_task(
            gettext("Cannot back up the volume"),
            &gettext("Backing up {}").replace("{}", &volume),
            api::backup_volume(volume.clone(), dest),
            move |size| {
                c2.toast(&gettext("Backup saved ({})").replace("{}", &format::bytes(size as i64)))
            },
        );
    });
}

fn restore(ctx: &Rc<Ctx>, volume: String) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&gettext("Tar archives")));
    filter.add_pattern("*.tar");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder()
        .title(gettext("Restore Volume From Backup"))
        .filters(&filters)
        .build();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let Ok(file) = dialog.open_future(Some(&ctx.window)).await else {
            return;
        };
        let Some(src) = file.path() else { return };
        let body = gettext(
            "The files of the archive will be written into “{}”, replacing those with the same name. Other files are kept.",
        )
        .replace("{}", &volume);
        if !ctx
            .confirm(
                &gettext("Restore Backup?"),
                &body,
                &gettext("Restore"),
                true,
            )
            .await
        {
            return;
        }
        let c2 = ctx.clone();
        ctx.spawn_task(
            gettext("Cannot restore the volume"),
            &gettext("Restoring {}").replace("{}", &volume),
            api::restore_volume(volume.clone(), src),
            move |_| c2.toast(&gettext("Backup restored")),
        );
    });
}

fn clone(ctx: &Rc<Ctx>, volume: String) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let Some(target) = dialogs::prompt(
            &ctx,
            &gettext("Clone Volume"),
            &gettext("Name of the new volume, which gets a copy of the files of “{}”.")
                .replace("{}", &volume),
            &format!("{volume}-copy"),
            &gettext("Clone"),
        )
        .await
        else {
            return;
        };
        let target = target.trim().to_string();
        if !api::valid_name(&target) {
            ctx.toast(&super::run_dialog::name_rule());
            return;
        }
        let c2 = ctx.clone();
        ctx.spawn_task(
            gettext("Cannot clone the volume"),
            &gettext("Cloning {}").replace("{}", &volume),
            api::clone_volume(volume.clone(), target),
            move |_| c2.toast(&gettext("Volume cloned")),
        );
    });
}
