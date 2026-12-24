//! Engine dashboard: information, start/stop, disk usage and clean-up,
//! Docker contexts, live events.

use super::{Ctx, widgets};
use crate::{api, engine, format};
use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;

pub struct EnginePage {
    pub page: adw::NavigationPage,
    ctx: Rc<Ctx>,
    info_group: adw::PreferencesGroup,
    info_rows: RefCell<Vec<gtk::Widget>>,
    disk_group: adw::PreferencesGroup,
    disk_rows: RefCell<Vec<gtk::Widget>>,
    contexts_group: adw::PreferencesGroup,
    context_rows: RefCell<Vec<gtk::Widget>>,
    secrets: Rc<super::secrets::SecretsGroup>,
    configs: Rc<super::secrets::SecretsGroup>,
    events_list: gtk::ListBox,
    events_task: RefCell<Option<glib::JoinHandle<()>>>,
}

impl EnginePage {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let (page, toolbar, header) = widgets::nav_page(&gettext("Engine"), "engine");
        let refresh = widgets::icon_button("view-refresh-symbolic", &gettext("Refresh"));
        header.pack_end(&refresh);
        let prefs = adw::PreferencesPage::new();

        let info_group = adw::PreferencesGroup::builder()
            .title(gettext("Container Engine"))
            .build();
        let controls = widgets::hbox(6);
        let start = widgets::labeled_button("media-playback-start-symbolic", &gettext("Start"));
        let stop = widgets::labeled_button("media-playback-stop-symbolic", &gettext("Stop"));
        let reconnect = widgets::labeled_button("view-refresh-symbolic", &gettext("Reconnect"));
        for b in [&start, &stop, &reconnect] {
            b.add_css_class("flat");
            controls.append(b);
        }
        info_group.set_header_suffix(Some(&controls));
        {
            let buttons = [start.downgrade(), stop.downgrade(), reconnect.downgrade()];
            ctx.on_layout(move |l| {
                let mut alive = false;
                for b in buttons.iter().filter_map(|b| b.upgrade()) {
                    widgets::compact(&b, l >= super::Layout::Narrow);
                    alive = true;
                }
                alive
            });
        }
        prefs.add(&info_group);

        let disk_group = adw::PreferencesGroup::builder()
            .title(gettext("Disk Usage"))
            .description(gettext(
                "Space used by the engine, and how much can be reclaimed.",
            ))
            .build();
        let purge =
            widgets::labeled_button("user-trash-full-symbolic", &gettext("Clean / Purge Data…"));
        purge.add_css_class("destructive-action");
        disk_group.set_header_suffix(Some(&purge));
        prefs.add(&disk_group);

        let contexts_group = adw::PreferencesGroup::builder()
            .title(gettext("Docker Contexts"))
            .description(gettext("Contexts created with “docker context create”. Selecting one connects Baleine to it."))
            .build();
        prefs.add(&contexts_group);
        let secrets = super::secrets::SecretsGroup::new(ctx.clone(), api::SecretKind::Secret);
        prefs.add(&secrets.group);
        let configs = super::secrets::SecretsGroup::new(ctx.clone(), api::SecretKind::Config);
        prefs.add(&configs.group);

        let events_group = adw::PreferencesGroup::builder()
            .title(gettext("Recent Events"))
            .description(gettext(
                "Live activity of the engine since this page was opened.",
            ))
            .build();
        let events_list = widgets::boxed_list();
        events_list.append(&widgets::placeholder_row(&gettext("Waiting for events…")));
        events_group.add(&events_list);
        prefs.add(&events_group);
        toolbar.set_content(Some(&prefs));

        widgets::narrow_header(&ctx, &header, &[]);
        let this = Rc::new(Self {
            page,
            ctx: ctx.clone(),
            info_group,
            info_rows: RefCell::new(Vec::new()),
            disk_group,
            disk_rows: RefCell::new(Vec::new()),
            contexts_group,
            context_rows: RefCell::new(Vec::new()),
            secrets,
            configs,
            events_list,
            events_task: RefCell::new(None),
        });

        let c = ctx.clone();
        start.connect_clicked(move |_| {
            let f = c.engine_control.borrow().clone();
            if let Some(f) = f {
                f(true);
            }
        });
        let c = ctx.clone();
        stop.connect_clicked(move |_| {
            let c = c.clone();
            glib::spawn_future_local(async move {
                if c.confirm(
                    &gettext("Stop the Engine?"),
                    &gettext("All running containers will be stopped."),
                    &gettext("Stop"),
                    true,
                )
                .await
                {
                    let f = c.engine_control.borrow().clone();
                    if let Some(f) = f {
                        f(false);
                    }
                }
            });
        });
        let c = ctx.clone();
        reconnect.connect_clicked(move |_| c.reconnect());
        let w = Rc::downgrade(&this);
        purge.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.purge();
            }
        });
        let w = Rc::downgrade(&this);
        refresh.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.refresh();
            }
        });
        let w = Rc::downgrade(&this);
        this.page.connect_shown(move |_| {
            if let Some(w) = w.upgrade() {
                w.refresh();
                w.start_events();
            }
        });
        let w = Rc::downgrade(&this);
        this.page.connect_hidden(move |_| {
            if let Some(w) = w.upgrade()
                && let Some(t) = w.events_task.borrow_mut().take()
            {
                t.abort();
            }
        });
        let w = Rc::downgrade(&this);
        ctx.add_refresher(&this.page, move || {
            if let Some(w) = w.upgrade() {
                w.refresh();
            }
        });
        this
    }

    fn set_rows(
        group: &adw::PreferencesGroup,
        store: &RefCell<Vec<gtk::Widget>>,
        rows: Vec<gtk::Widget>,
    ) {
        for r in store.borrow_mut().drain(..) {
            group.remove(&r);
        }
        for r in &rows {
            group.add(r);
        }
        *store.borrow_mut() = rows;
    }

    pub fn refresh(self: &Rc<Self>) {
        self.refresh_contexts();
        if self.ctx.engine.borrow().is_none() {
            let row = widgets::plain_row(
                &gettext("Not connected"),
                &gettext("Start the engine or check the connection settings."),
            );
            Self::set_rows(&self.info_group, &self.info_rows, vec![row.upcast()]);
            Self::set_rows(&self.disk_group, &self.disk_rows, vec![]);
            return;
        }
        let w = Rc::downgrade(self);
        let host = self
            .ctx
            .engine
            .borrow()
            .as_ref()
            .map(|e| e.host.clone())
            .unwrap_or_default();
        self.ctx.spawn(
            gettext("Cannot read engine information"),
            async move { engine::fetch_info(&engine::docker()?, &host).await },
            move |info| {
                if let Some(w) = w.upgrade() {
                    w.show_info(info);
                }
            },
        );
        let podman = self
            .ctx
            .engine
            .borrow()
            .as_ref()
            .is_some_and(|e| e.is_podman());
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (secrets, configs) = crate::runtime::run(api::secrets_support(podman))
                .await
                .unwrap_or((false, false));
            if let Some(w) = w.upgrade() {
                w.secrets.refresh(secrets);
                w.configs.refresh(configs);
            }
        });
        let w = Rc::downgrade(self);
        self.ctx.spawn(
            gettext("Cannot compute disk usage"),
            api::disk_usage(),
            move |du| {
                if let Some(w) = w.upgrade() {
                    w.show_disk(du);
                }
            },
        );
    }

    fn show_info(&self, i: engine::EngineInfo) {
        let mut rows: Vec<gtk::Widget> = Vec::new();
        let mut add = |t: &str, v: String| {
            let r = widgets::plain_row(t, if v.is_empty() { "—" } else { &v });
            r.add_css_class("property");
            r.set_subtitle_selectable(true);
            rows.push(r.upcast());
        };
        add(
            &gettext("Product"),
            format!(
                "{} {}",
                i.product,
                if i.rootless {
                    gettext("(rootless)")
                } else {
                    String::new()
                }
            ),
        );
        add(
            &gettext("Version"),
            format!("{}  ·  API {}", i.version, i.api_version),
        );
        add(&gettext("Endpoint"), i.host.clone());
        add(
            &gettext("Host"),
            format!("{}  ·  {}  ·  {}", i.name, i.os, i.arch),
        );
        add(&gettext("Kernel"), i.kernel.clone());
        add(
            &gettext("Resources"),
            gettext("{cpus} CPUs · {mem} memory")
                .replace("{cpus}", &i.ncpu.to_string())
                .replace("{mem}", &format::bytes_bin(i.mem_total.max(0) as u64)),
        );
        add(
            &gettext("Storage"),
            format!("{}  ·  {}", i.storage_driver, i.root_dir),
        );
        add(&gettext("Cgroups"), i.cgroup.clone());
        add(
            &gettext("Containers"),
            gettext("{total} total · {running} running · {paused} paused · {stopped} stopped")
                .replace("{total}", &i.containers.to_string())
                .replace("{running}", &i.running.to_string())
                .replace("{paused}", &i.paused.to_string())
                .replace("{stopped}", &i.stopped.to_string()),
        );
        Self::set_rows(&self.info_group, &self.info_rows, rows);
    }

    fn show_disk(self: &Rc<Self>, du: api::DiskUsage) {
        let mut rows: Vec<gtk::Widget> = Vec::new();
        let total = du.images.1 + du.containers.1 + du.volumes.1 + du.build_cache.1;
        let reclaim = du.images.2 + du.containers.2 + du.volumes.2 + du.build_cache.2;
        let summary = widgets::plain_row(
            &gettext("Total: {}").replace("{}", &format::bytes(total)),
            &gettext("{} reclaimable").replace("{}", &format::bytes(reclaim)),
        );
        let bar = gtk::LevelBar::builder()
            .min_value(0.0)
            .max_value(1.0)
            .value(if total > 0 {
                reclaim as f64 / total as f64
            } else {
                0.0
            })
            .width_request(160)
            .valign(gtk::Align::Center)
            .build();
        summary.add_suffix(&bar);
        rows.push(summary.upcast());
        #[allow(clippy::type_complexity)]
        type Cleaner = fn() -> std::pin::Pin<
            Box<dyn std::future::Future<Output = anyhow::Result<i64>> + Send>,
        >;
        #[allow(clippy::type_complexity)]
        let entries: [(&str, &str, (i64, i64, i64), Cleaner); 4] = [
            ("image-layers-symbolic", "Images", du.images, || {
                Box::pin(async { api::prune_images(true).await.map(|r| r.1) })
            }),
            ("container-symbolic", "Containers", du.containers, || {
                Box::pin(api::prune_containers())
            }),
            ("volume-symbolic", "Volumes", du.volumes, || {
                Box::pin(async { api::prune_volumes().await.map(|r| r.1) })
            }),
            ("build-symbolic", "Build cache", du.build_cache, || {
                Box::pin(api::prune_build_cache())
            }),
        ];
        for (icon, title, (count, size, rec), cleaner) in entries {
            let r = widgets::plain_row(
                &gettext(title),
                &ngettext("{count} item · {size} · {rec} reclaimable", "{count} items · {size} · {rec} reclaimable", count as u32)
                    .replace("{count}", &count.to_string())
                    .replace("{size}", &format::bytes(size))
                    .replace("{rec}", &format::bytes(rec)),
            );
            r.add_prefix(&gtk::Image::from_icon_name(icon));
            let clean = gtk::Button::with_label(&gettext("Clean"));
            clean.set_valign(gtk::Align::Center);
            clean.set_sensitive(rec > 0 || title == "Build cache");
            let ctx = self.ctx.clone();
            let w = Rc::downgrade(self);
            let name = gettext(title);
            clean.connect_clicked(move |_| {
                let ctx = ctx.clone();
                let w = w.clone();
                let name = name.clone();
                glib::spawn_future_local(async move {
                    if !ctx
                        .confirm(
                            &gettext("Clean {}?").replace("{}", &name),
                            &gettext("Unused items will be permanently deleted."),
                            &gettext("Clean"),
                            true,
                        )
                        .await
                    {
                        return;
                    }
                    let c2 = ctx.clone();
                    ctx.spawn(gettext("Clean-up failed"), cleaner(), move |n| {
                        c2.toast(&gettext("{} reclaimed").replace("{}", &format::bytes(n)));
                        c2.schedule_refresh();
                        if let Some(w) = w.upgrade() {
                            w.refresh();
                        }
                    });
                });
            });
            r.add_suffix(&clean);
            rows.push(r.upcast());
        }
        Self::set_rows(&self.disk_group, &self.disk_rows, rows);
    }

    fn refresh_contexts(self: &Rc<Self>) {
        let settings = crate::config::get();
        let contexts = engine::list_contexts();
        let mut rows: Vec<gtk::Widget> = Vec::new();
        let auto = widgets::plain_row(
            &gettext("Automatic"),
            &gettext("Detect Docker or Podman sockets automatically"),
        );
        let first = gtk::CheckButton::new();
        first.set_active(settings.connection == "auto");
        auto.add_prefix(&first);
        auto.set_activatable_widget(Some(&first));
        let ctx = self.ctx.clone();
        first.connect_toggled(move |b| {
            if b.is_active() {
                crate::config::update(|s| s.connection = "auto".into());
                ctx.reconnect();
            }
        });
        rows.push(auto.upcast());
        for c in contexts {
            let r = widgets::plain_row(
                &c.name,
                &if c.description.is_empty() {
                    c.host.clone()
                } else {
                    format!("{} · {}", c.description, c.host)
                },
            );
            let check = gtk::CheckButton::new();
            check.set_group(Some(&first));
            check.set_active(settings.connection == "context" && settings.context == c.name);
            r.add_prefix(&check);
            r.set_activatable_widget(Some(&check));
            if c.current {
                r.add_suffix(&widgets::chip(
                    &gettext("CLI default"),
                    Some("chip-neutral"),
                ));
            }
            let ctx = self.ctx.clone();
            let name = c.name.clone();
            check.connect_toggled(move |b| {
                if b.is_active() {
                    crate::config::update(|s| {
                        s.connection = "context".into();
                        s.context = name.clone();
                    });
                    ctx.reconnect();
                }
            });
            rows.push(r.upcast());
        }
        Self::set_rows(&self.contexts_group, &self.context_rows, rows);
    }

    fn start_events(self: &Rc<Self>) {
        if self.events_task.borrow().is_some() || self.ctx.engine.borrow().is_none() {
            return;
        }
        let rx = api::stream_events();
        let w = Rc::downgrade(self);
        let first = std::cell::Cell::new(true);
        let handle = glib::spawn_future_local(async move {
            while let Ok(Ok(ev)) = rx.recv().await {
                let Some(w) = w.upgrade() else { return };
                if first.replace(false) {
                    widgets::clear_list(&w.events_list);
                }
                let name = if ev.name.is_empty() {
                    format::short_id(&ev.id)
                } else {
                    ev.name.clone()
                };
                let time = format::local_time(ev.time, "%H:%M:%S");
                let row = widgets::plain_row(
                    &format!("{} {}", ev.kind, ev.action),
                    &format!("{time}  ·  {name}"),
                );
                row.add_prefix(&gtk::Image::from_icon_name(match ev.kind.as_str() {
                    "container" => "container-symbolic",
                    "image" => "image-layers-symbolic",
                    "volume" => "volume-symbolic",
                    "network" => "network-symbolic",
                    _ => "dialog-information-symbolic",
                }));
                w.events_list.prepend(&row);
                // Keep the last 50 events.
                let mut i = 0;
                let mut child = w.events_list.first_child();
                while let Some(c) = child {
                    child = c.next_sibling();
                    i += 1;
                    if i > 50 {
                        w.events_list.remove(&c);
                    }
                }
            }
            if let Some(w) = w.upgrade() {
                w.events_task.borrow_mut().take();
            }
        });
        *self.events_task.borrow_mut() = Some(handle);
    }

    fn purge(self: &Rc<Self>) {
        let ctx = self.ctx.clone();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let d = adw::AlertDialog::new(
                Some(&gettext("Clean / Purge Data")),
                Some(&gettext("Choose what to remove. This cannot be undone.")),
            );
            let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
            let all_images =
                gtk::CheckButton::with_label(&gettext("All unused images (not only dangling)"));
            let volumes = gtk::CheckButton::with_label(&gettext("Unused volumes and their data"));
            all_images.set_active(true);
            b.append(&gtk::Label::new(Some(&gettext(
                "Stopped containers, unused networks and build cache are always removed.",
            ))));
            b.append(&all_images);
            b.append(&volumes);
            d.set_extra_child(Some(&b));
            d.add_responses(&[
                ("cancel", &gettext("Cancel")),
                ("purge", &gettext("Delete")),
            ]);
            d.set_response_appearance("purge", adw::ResponseAppearance::Destructive);
            d.set_default_response(Some("cancel"));
            if d.choose_future(Some(&ctx.window)).await != "purge" {
                return;
            }
            ctx.toast(&gettext("Cleaning up…"));
            let c2 = ctx.clone();
            ctx.spawn(
                gettext("Clean-up failed"),
                api::system_prune(all_images.is_active(), volumes.is_active()),
                move |n| {
                    c2.toast(&gettext("{} reclaimed").replace("{}", &format::bytes(n)));
                    c2.schedule_refresh();
                    if let Some(w) = w.upgrade() {
                        w.refresh();
                    }
                },
            );
        });
    }
}
