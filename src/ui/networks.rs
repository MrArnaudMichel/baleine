//! Networks: list, create, delete, prune, connect/disconnect containers.

use super::{Ctx, dialogs, widgets};
use crate::api::{self, NetworkItem};
use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct NetworksPage {
    pub page: adw::NavigationPage,
    pub search_bar: gtk::SearchBar,
    search: gtk::SearchEntry,
    ctx: Rc<Ctx>,
    stack: gtk::Stack,
    list: gtk::ListBox,
    items: RefCell<Vec<NetworkItem>>,
    loaded: Cell<bool>,
    selection: Rc<super::selection::Selection>,
}

impl NetworksPage {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let (page, toolbar, header) = widgets::nav_page(&gettext("Networks"), "networks");
        let create = widgets::labeled_button("list-add-symbolic", &gettext("_Create"));
        header.pack_start(&create);
        let menu = gio::Menu::new();
        menu.append(Some(&gettext("Remove Unused Networks")), Some("net.prune"));
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&menu)
            .tooltip_text(gettext("More actions"))
            .build();
        widgets::a11y_from_tooltip(&more);
        header.pack_end(&more);
        let selection = super::selection::Selection::new(&ctx, &header, &toolbar);
        let (search_bar, search) =
            widgets::search_bar(&header, &toolbar, &gettext("Search networks"));

        let list = widgets::boxed_list();
        let body = widgets::vbox(18);
        body.append(&list);
        let stack = gtk::Stack::new();
        stack.add_named(&widgets::spinner_page(), Some("loading"));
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
            items: RefCell::new(Vec::new()),
            loaded: Cell::new(false),
            selection,
        });
        {
            let w = Rc::downgrade(&this);
            let create = create.clone();
            ctx.on_layout(move |l| {
                let Some(w) = w.upgrade() else { return false };
                widgets::compact(&create, l >= super::Layout::Narrow);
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
        create.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.create();
            }
        });
        let group = gio::SimpleActionGroup::new();
        let c = ctx.clone();
        widgets::add_action(&group, "prune", move || {
            let ctx = c.clone();
            glib::spawn_future_local(async move {
                if ctx
                    .confirm(
                        &gettext("Remove Unused Networks?"),
                        &gettext("Custom networks without containers will be deleted."),
                        &gettext("Remove"),
                        true,
                    )
                    .await
                {
                    let c2 = ctx.clone();
                    ctx.spawn(
                        gettext("Cannot remove networks"),
                        api::prune_networks(),
                        move |n| {
                            c2.toast(&ngettext("{} network removed", "{} networks removed", n as u32).replace("{}", &n.to_string()));
                            c2.schedule_refresh();
                        },
                    );
                }
            });
        });
        this.page.insert_action_group("net", Some(&group));
        let w = Rc::downgrade(&this);
        this.search.connect_search_changed(move |_| {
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
            gettext("Cannot list networks"),
            api::list_networks(),
            move |items| {
                if let Some(w) = w.upgrade() {
                    w.loaded.set(true);
                    w.selection.retain(|id| items.iter().any(|n| n.id == id));
                    *w.items.borrow_mut() = items;
                    w.rebuild();
                }
            },
        );
    }

    fn delete_selected(self: &Rc<Self>) {
        let ids: Vec<String> = {
            let selected = self.selection.ids();
            self.items
                .borrow()
                .iter()
                .filter(|n| !n.is_builtin() && selected.contains(&n.id))
                .map(|n| n.id.clone())
                .collect()
        };
        if ids.is_empty() {
            return;
        }
        // Networks with connected containers cannot be deleted.
        let (ids, kept): (Vec<String>, usize) = {
            let items = self.items.borrow();
            let free: Vec<String> = ids
                .iter()
                .filter(|id| {
                    items
                        .iter()
                        .any(|n| &n.id == *id && n.containers.is_empty())
                })
                .cloned()
                .collect();
            let kept = ids.len() - free.len();
            (free, kept)
        };
        let w = Rc::downgrade(self);
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            let n = ids.len();
            let mut body = ngettext(
                "{} network will be deleted.",
                "{} networks will be deleted.",
                n as u32,
            )
            .replace("{}", &n.to_string());
            if kept > 0 {
                body.push(' ');
                body.push_str(
                    &ngettext(
                        "{} network with connected containers will be kept.",
                        "{} networks with connected containers will be kept.",
                        kept as u32,
                    )
                    .replace("{}", &kept.to_string()),
                );
            }
            if !ctx
                .confirm(
                    &gettext("Delete Networks?"),
                    &body,
                    &gettext("Delete"),
                    true,
                )
                .await
            {
                return;
            }
            ctx.act(
                gettext("Cannot delete some networks"),
                async move {
                    let results =
                        futures_util::future::join_all(ids.into_iter().map(api::remove_network))
                            .await;
                    results.into_iter().collect::<anyhow::Result<Vec<_>>>()?;
                    Ok(())
                },
                Some(
                    ngettext("{} network deleted", "{} networks deleted", n as u32)
                        .replace("{}", &n.to_string()),
                ),
            );
            if let Some(w) = w.upgrade() {
                w.selection.finish();
            }
        });
    }

    fn rebuild(self: &Rc<Self>) {
        self.stack.set_visible_child_name("list");
        widgets::clear_list(&self.list);
        let q = self.search.text().to_lowercase();
        self.selection.begin();
        for n in self.items.borrow().iter() {
            if !q.is_empty() && !n.name.to_lowercase().contains(&q) && !n.subnet.contains(&q) {
                continue;
            }
            let mut sub = vec![n.driver.clone()];
            if !n.subnet.is_empty() {
                sub.push(n.subnet.clone());
            }
            if !n.gateway.is_empty() {
                sub.push(format!("gw {}", n.gateway));
            }
            if n.internal {
                sub.push(gettext("internal"));
            }
            let row = adw::ExpanderRow::new();
            row.set_use_markup(false);
            row.set_title(&n.name);
            row.set_subtitle(&sub.join("  ·  "));
            // ExpanderRow adds prefixes after the previous ones (ActionRow
            // before): the check box goes first. Built-in networks cannot
            // be deleted.
            if self.selection.active() && !n.is_builtin() {
                row.add_prefix(&self.selection.check(&n.id));
            }
            row.add_prefix(&gtk::Image::from_icon_name("network-symbolic"));
            let narrow = self.ctx.layout() >= super::Layout::Narrow;
            let count = ngettext("{} container", "{} containers", n.containers.len() as u32)
                .replace("{}", &n.containers.len().to_string());
            if narrow {
                // Phones: the chips move into the subtitle.
                sub.push(count.clone());
                row.set_subtitle(&sub.join("  ·  "));
            } else {
                if n.is_builtin() {
                    row.add_suffix(&widgets::chip(&gettext("System"), Some("chip-neutral")));
                }
                row.add_suffix(&widgets::chip(
                    &count,
                    Some(if n.containers.is_empty() {
                        "chip-neutral"
                    } else {
                        "chip-success"
                    }),
                ));
            }
            let connect =
                widgets::icon_button("list-add-symbolic", &gettext("Connect a container"));
            let w = Rc::downgrade(self);
            let nn = n.clone();
            connect.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.connect_container(nn.clone());
                }
            });
            if n.name != "host" && n.name != "none" {
                row.add_suffix(&connect);
            }
            let inspect = widgets::icon_button("dialog-information-symbolic", &gettext("Inspect"));
            let ctx = self.ctx.clone();
            let (id, name) = (n.id.clone(), n.name.clone());
            inspect.connect_clicked(move |_| {
                dialogs::show_inspect(&ctx, name.clone(), api::inspect_network_json(id.clone()))
            });
            if !narrow {
                row.add_suffix(&inspect);
            }
            if !n.is_builtin() {
                let delete = widgets::icon_button("user-trash-symbolic", &gettext("Delete"));
                let ctx = self.ctx.clone();
                let nn = n.clone();
                delete.connect_clicked(move |_| {
                    let ctx = ctx.clone();
                    let n = nn.clone();
                    glib::spawn_future_local(async move {
                        if ctx
                            .confirm(
                                &gettext("Delete Network?"),
                                &gettext("The network “{}” will be deleted.")
                                    .replace("{}", &n.name),
                                &gettext("Delete"),
                                true,
                            )
                            .await
                        {
                            ctx.act(
                                gettext("Cannot delete network"),
                                api::remove_network(n.id.clone()),
                                Some(gettext("Network deleted")),
                            );
                        }
                    });
                });
                row.add_suffix(&delete);
            }
            if n.containers.is_empty() {
                let r = widgets::plain_row(&gettext("No connected containers"), "");
                r.add_css_class("dim-label");
                row.add_row(&r);
            }
            for c in &n.containers {
                let r = widgets::plain_row(c, "");
                r.add_prefix(&gtk::Image::from_icon_name("container-symbolic"));
                let disc = widgets::icon_button("list-remove-symbolic", &gettext("Disconnect"));
                let ctx = self.ctx.clone();
                let (net, cname) = (n.name.clone(), c.clone());
                disc.connect_clicked(move |_| {
                    ctx.act(
                        gettext("Cannot disconnect container"),
                        api::disconnect_network(net.clone(), cname.clone()),
                        Some(gettext("Container disconnected")),
                    )
                });
                r.add_suffix(&disc);
                row.add_row(&r);
            }
            self.list.append(&row);
        }
        if self.list.first_child().is_none() && !q.is_empty() {
            let w = Rc::downgrade(self);
            self.list.append(&widgets::no_match_row(
                &gettext("No networks match the search"),
                move || {
                    if let Some(w) = w.upgrade() {
                        w.search.set_text("");
                    }
                },
            ));
        }
    }

    fn create(self: &Rc<Self>) {
        let page = adw::PreferencesPage::new();
        let g = adw::PreferencesGroup::new();
        let name = adw::EntryRow::builder().title(gettext("Name")).build();
        let driver = adw::ComboRow::builder()
            .title(gettext("Driver"))
            .model(&gtk::StringList::new(&["bridge", "macvlan", "ipvlan"]))
            .build();
        let subnet = adw::EntryRow::builder()
            .title(gettext("Subnet (optional, e.g. 172.30.0.0/16)"))
            .build();
        let gateway = adw::EntryRow::builder()
            .title(gettext("Gateway (optional)"))
            .build();
        let internal = adw::SwitchRow::builder()
            .title(gettext("Internal"))
            .subtitle(gettext("Restrict external access to the network"))
            .build();
        for w in [
            name.upcast_ref::<gtk::Widget>(),
            driver.upcast_ref(),
            subnet.upcast_ref(),
            gateway.upcast_ref(),
            internal.upcast_ref(),
        ] {
            g.add(w);
        }
        page.add(&g);
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        let cancel = gtk::Button::with_label(&gettext("Cancel"));
        let ok = gtk::Button::with_label(&gettext("Create"));
        ok.add_css_class("suggested-action");
        header.pack_start(&cancel);
        header.pack_end(&ok);
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.set_content(Some(&page));
        let dialog = adw::Dialog::builder()
            .title(gettext("New Network"))
            .content_width(480)
            .content_height(460)
            .child(&tv)
            .build();
        let d = dialog.clone();
        cancel.connect_clicked(move |_| {
            d.close();
        });
        let d = dialog.clone();
        let ctx = self.ctx.clone();
        ok.connect_clicked(move |_| {
            let n = name.text().trim().to_string();
            if n.is_empty() {
                name.add_css_class("error");
                return;
            }
            let drv =
                ["bridge", "macvlan", "ipvlan"][driver.selected().min(2) as usize].to_string();
            ctx.act(
                gettext("Cannot create network"),
                api::create_network(
                    n,
                    drv,
                    subnet.text().trim().to_string(),
                    gateway.text().trim().to_string(),
                    internal.is_active(),
                ),
                Some(gettext("Network created")),
            );
            d.close();
        });
        dialog.present(Some(&self.ctx.window));
    }

    fn connect_container(self: &Rc<Self>, n: NetworkItem) {
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            let Ok(containers) = crate::runtime::run(api::list_containers()).await else {
                return;
            };
            let candidates: Vec<String> = containers
                .into_iter()
                .map(|c| c.name)
                .filter(|c| !n.containers.contains(c))
                .collect();
            if candidates.is_empty() {
                ctx.toast(&gettext("Every container is already connected"));
                return;
            }
            let d = adw::AlertDialog::new(
                Some(&gettext("Connect a Container")),
                Some(&gettext("Choose a container to connect to “{}”.").replace("{}", &n.name)),
            );
            let refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
            let dd = gtk::DropDown::from_strings(&refs);
            d.set_extra_child(Some(&dd));
            d.add_responses(&[("cancel", &gettext("Cancel")), ("ok", &gettext("Connect"))]);
            d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
            if d.choose_future(Some(&ctx.window)).await == "ok" {
                let c = candidates[dd.selected() as usize].clone();
                ctx.act(
                    gettext("Cannot connect container"),
                    api::connect_network(n.name.clone(), c),
                    Some(gettext("Container connected")),
                );
            }
        });
    }
}
