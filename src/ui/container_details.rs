//! Container details: logs, inspect, terminal, files and stats tabs.

use super::files::FilesView;
use super::logs::LogsView;
use super::stats::StatsView;
use super::terminal::TerminalView;
use super::{Ctx, dialogs, widgets};
use crate::api::{self, Container, ContainerAction};
use crate::format;
use adw::prelude::*;
use bollard::models::ContainerInspectResponse;
use gettextrs::{gettext, ngettext};
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct ContainerDetails {
    page: adw::NavigationPage,
    ctx: Rc<Ctx>,
    id: String,
    name: RefCell<String>,
    title: adw::WindowTitle,
    dot: RefCell<gtk::Image>,
    dot_box: gtk::Box,
    status_label: gtk::Label,
    image_button: gtk::Button,
    ports_box: gtk::Box,
    toggle: gtk::Button,
    pause: gtk::Button,
    restart: gtk::Button,
    stack: adw::ViewStack,
    logs: Rc<LogsView>,
    stats: Rc<StatsView>,
    terminal: Rc<TerminalView>,
    files: Rc<FilesView>,
    overview: adw::PreferencesPage,
    running: Cell<bool>,
    paused: Cell<bool>,
    image_ref: RefCell<String>,
    inspect: RefCell<Option<ContainerInspectResponse>>,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
}

pub fn open(ctx: &Rc<Ctx>, c: &Container, tab: Option<&str>) {
    let d = ContainerDetails::new(ctx.clone(), c);
    if let Some(tab) = tab {
        d.stack.set_visible_child_name(tab);
    }
    ctx.push_owned(&d.page.clone(), d);
}

/// Open a container known only by its ID (or name), as from a notification.
pub fn open_id(ctx: &Rc<Ctx>, id: String, tab: Option<&'static str>) {
    let c = ctx.clone();
    ctx.spawn(
        gettext("Cannot open the container"),
        api::list_containers(),
        move |list| {
            match list.iter().find(|x| x.id == id || x.name == id) {
                Some(x) => open(&c, x, tab),
                None => c.toast(&gettext("The container no longer exists")),
            }
        },
    );
}

impl ContainerDetails {
    fn new(ctx: Rc<Ctx>, c: &Container) -> Rc<Self> {
        let (page, toolbar, header) = widgets::nav_page(&c.name, &format!("container-{}", c.id));
        let title = adw::WindowTitle::new(&c.name, &c.image);
        let stack = adw::ViewStack::new();
        let switcher = adw::ViewSwitcher::builder()
            .stack(&stack)
            .policy(adw::ViewSwitcherPolicy::Wide)
            .build();
        header.set_title_widget(Some(&switcher));

        // Info strip with actions
        let strip = widgets::hbox(10);
        strip.set_margin_start(18);
        strip.set_margin_end(18);
        strip.set_margin_top(6);
        strip.set_margin_bottom(6);
        let dot_box = widgets::hbox(0);
        let dot = widgets::status_dot(c.status_class());
        dot_box.append(&dot);
        let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let name_label = gtk::Label::new(Some(&c.name));
        name_label.add_css_class("title-4");
        name_label.set_xalign(0.0);
        name_label.set_selectable(true);
        name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let status_label = widgets::dim_label(&c.status);
        status_label.set_xalign(0.0);
        status_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        // Long names and statuses shrink instead of widening the window.
        names.set_hexpand(false);
        names.set_width_request(80);
        names.append(&name_label);
        names.append(&status_label);
        let image_button = gtk::Button::with_label(&c.image);
        image_button.add_css_class("flat");
        image_button.set_tooltip_text(Some(&gettext("Show image")));
        image_button.set_valign(gtk::Align::Center);
        if let Some(label) = image_button.child().and_downcast::<gtk::Label>() {
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            label.set_max_width_chars(32);
        }
        let ports_box = widgets::hbox(4);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let toggle = widgets::labeled_button("media-playback-stop-symbolic", &gettext("Stop"));
        let pause = widgets::icon_button("media-playback-pause-symbolic", &gettext("Pause"));
        let restart = widgets::icon_button("view-refresh-symbolic", &gettext("Restart"));
        let delete = widgets::icon_button("user-trash-symbolic", &gettext("Delete"));
        delete.add_css_class("error");
        strip.append(&dot_box);
        strip.append(&names);
        strip.append(&image_button);
        strip.append(&ports_box);
        strip.append(&spacer);
        strip.append(&toggle);
        strip.append(&pause);
        strip.append(&restart);
        strip.append(&delete);
        toolbar.add_top_bar(&strip);
        let _ = title;

        let logs = LogsView::new(ctx.clone(), &c.id, &c.name);
        let stats = StatsView::new(&ctx, &c.id);
        let terminal = TerminalView::new(ctx.clone(), &c.id);
        let files = FilesView::new(ctx.clone(), &c.id);
        let overview = adw::PreferencesPage::new();

        stack.add_titled_with_icon(
            &logs.widget,
            Some("logs"),
            &gettext("Logs"),
            "text-x-generic-symbolic",
        );
        stack.add_titled_with_icon(
            &overview,
            Some("inspect"),
            &gettext("Inspect"),
            "dialog-information-symbolic",
        );
        stack.add_titled_with_icon(
            &terminal.widget,
            Some("exec"),
            &gettext("Exec"),
            "utilities-terminal-symbolic",
        );
        stack.add_titled_with_icon(
            &files.widget,
            Some("files"),
            &gettext("Files"),
            "folder-symbolic",
        );
        stack.add_titled_with_icon(
            &stats.widget,
            Some("stats"),
            &gettext("Stats"),
            "chart-symbolic",
        );
        toolbar.set_content(Some(&stack));

        // Shortcuts of this page: tabs and actions.
        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Global);
        for (i, tab) in ["logs", "inspect", "exec", "files", "stats"]
            .iter()
            .enumerate()
        {
            let (stack, page) = (stack.clone(), page.clone());
            widgets::shortcut(&keys, &format!("<Control>{}", i + 1), move || {
                if page.is_mapped() {
                    stack.set_visible_child_name(tab);
                }
            });
        }
        for (accel, button) in [
            ("<Control><Shift>s", toggle.clone().upcast::<gtk::Button>()),
            ("<Control><Shift>p", pause.clone()),
            ("<Control><Shift>r", restart.clone()),
            ("<Control>Delete", delete.clone()),
        ] {
            let page = page.clone();
            widgets::shortcut(&keys, accel, move || {
                if page.is_mapped() && button.is_sensitive() && button.is_visible() {
                    button.emit_clicked();
                }
            });
        }
        page.add_controller(keys);

        // Narrow windows: move the switcher to the bottom.
        let bottom = adw::ViewSwitcherBar::builder().stack(&stack).build();
        toolbar.add_bottom_bar(&bottom);
        {
            let switcher = switcher.downgrade();
            let bottom = bottom.downgrade();
            let image_button = image_button.downgrade();
            let ports_box = ports_box.downgrade();
            let pause = pause.downgrade();
            let toggle = toggle.downgrade();
            ctx.on_layout(move |l| {
                let (Some(switcher), Some(bottom), Some(image_button), Some(ports_box), Some(pause), Some(toggle)) = (
                    switcher.upgrade(),
                    bottom.upgrade(),
                    image_button.upgrade(),
                    ports_box.upgrade(),
                    pause.upgrade(),
                    toggle.upgrade(),
                ) else {
                    return false;
                };
                let medium = l >= super::Layout::Medium;
                switcher.set_visible(!medium);
                bottom.set_reveal(medium);
                image_button.set_visible(!medium);
                ports_box.set_visible(!medium);
                // Phones: fewer buttons in the strip (Pause stays in the
                // shortcuts), and Start/Stop without its label.
                pause.set_visible(l < super::Layout::Narrow);
                widgets::compact(&toggle, l >= super::Layout::Narrow);
                true
            });
        }

        let this = Rc::new(Self {
            page,
            ctx: ctx.clone(),
            id: c.id.clone(),
            name: RefCell::new(c.name.clone()),
            title: adw::WindowTitle::new("", ""),
            dot: RefCell::new(dot),
            dot_box,
            status_label,
            image_button,
            ports_box,
            toggle,
            pause,
            restart,
            stack,
            logs,
            stats,
            terminal,
            files,
            overview,
            running: Cell::new(c.is_running()),
            paused: Cell::new(c.is_paused()),
            image_ref: RefCell::new(c.image.clone()),
            inspect: RefCell::new(None),
            groups: RefCell::new(Vec::new()),
        });
        this.apply_state(c.is_running(), c.is_paused(), c.status_class(), &c.status);
        this.set_ports(c);

        // Actions
        let w = Rc::downgrade(&this);
        this.toggle.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let action = if w.running.get() || w.paused.get() {
                    ContainerAction::Stop
                } else {
                    ContainerAction::Start
                };
                w.toggle.set_sensitive(false);
                w.ctx.act(
                    gettext("Cannot change container state"),
                    api::container_action(w.id.clone(), action),
                    None,
                );
            }
        });
        let w = Rc::downgrade(&this);
        this.pause.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let action = if w.paused.get() {
                    ContainerAction::Unpause
                } else {
                    ContainerAction::Pause
                };
                w.ctx.act(
                    gettext("Cannot pause container"),
                    api::container_action(w.id.clone(), action),
                    None,
                );
            }
        });
        let w = Rc::downgrade(&this);
        this.restart.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.ctx.act(
                    gettext("Cannot restart container"),
                    api::container_action(w.id.clone(), ContainerAction::Restart),
                    Some(gettext("Container restarted")),
                );
            }
        });
        let w = Rc::downgrade(&this);
        delete.connect_clicked(move |_| {
            let Some(w) = w.upgrade() else { return };
            glib::spawn_future_local(async move {
                let name = w.name.borrow().clone();
                if w.ctx
                    .confirm(
                        &gettext("Delete Container?"),
                        &gettext("“{}” will be stopped and permanently deleted.")
                            .replace("{}", &name),
                        &gettext("Delete"),
                        true,
                    )
                    .await
                {
                    let ctx = w.ctx.clone();
                    let page = w.page.clone();
                    ctx.clone().spawn(
                        gettext("Cannot delete container"),
                        api::container_action(w.id.clone(), ContainerAction::Remove),
                        move |_| {
                            ctx.toast(&gettext("Container {} deleted").replace("{}", &name));
                            if ctx.nav.visible_page().as_ref() == Some(&page) {
                                ctx.nav.pop();
                            }
                            ctx.schedule_refresh();
                        },
                    );
                }
            });
        });
        let w = Rc::downgrade(&this);
        this.image_button.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let r = w.image_ref.borrow().clone();
                super::image_details::open(&w.ctx, r);
            }
        });

        // Lazy tab activation
        let w = Rc::downgrade(&this);
        this.stack.connect_visible_child_name_notify(move |_| {
            if let Some(w) = w.upgrade() {
                w.on_tab();
            }
        });
        let w = Rc::downgrade(&this);
        this.page.connect_shown(move |_| {
            if let Some(w) = w.upgrade() {
                w.logs.start();
                w.reload();
                w.on_tab();
            }
        });
        let w = Rc::downgrade(&this);
        this.page.connect_hidden(move |_| {
            if let Some(w) = w.upgrade() {
                w.logs.stop();
                w.stats.stop();
            }
        });
        let w = Rc::downgrade(&this);
        ctx.add_refresher(&this.page, move || {
            if let Some(w) = w.upgrade() {
                w.reload();
            }
        });
        this
    }

    fn add_group(&self, g: &adw::PreferencesGroup) {
        self.overview.add(g);
        self.groups.borrow_mut().push(g.clone());
    }

    fn on_tab(self: &Rc<Self>) {
        match self.stack.visible_child_name().as_deref() {
            Some("stats") if self.running.get() => self.stats.start(),
            Some("exec") => self.terminal.ensure(),
            Some("files") => self.files.ensure(),
            _ => {}
        }
        if self.stack.visible_child_name().as_deref() != Some("stats") {
            self.stats.stop();
        }
    }

    fn apply_state(&self, running: bool, paused: bool, class: &str, status: &str) {
        let was_running = self.running.replace(running);
        self.paused.set(paused);
        let new_dot = widgets::status_dot(class);
        self.dot_box.remove(&*self.dot.borrow());
        self.dot_box.append(&new_dot);
        *self.dot.borrow_mut() = new_dot;
        self.status_label.set_text(status);
        self.toggle.set_sensitive(true);
        let active = running || paused;
        self.toggle.set_child(Some(
            &adw::ButtonContent::builder()
                .icon_name(if active {
                    "media-playback-stop-symbolic"
                } else {
                    "media-playback-start-symbolic"
                })
                .label(if active {
                    gettext("Stop")
                } else {
                    gettext("Start")
                })
                .build(),
        ));
        // The new content brings its label back: hide it again on phones.
        widgets::compact(&self.toggle, self.ctx.layout() >= super::Layout::Narrow);
        if active {
            self.toggle.remove_css_class("suggested-action");
        } else {
            self.toggle.add_css_class("suggested-action");
        }
        self.pause.set_visible(active);
        self.pause.set_icon_name(if paused {
            "media-playback-start-symbolic"
        } else {
            "media-playback-pause-symbolic"
        });
        self.pause.set_tooltip_text(Some(&if paused {
            gettext("Resume")
        } else {
            gettext("Pause")
        }));
        self.restart.set_sensitive(active);
        let _ = was_running;
    }

    fn set_ports(&self, c: &Container) {
        widgets::clear_box(&self.ports_box);
        for p in c.ports.iter().filter(|p| p.public.is_some()) {
            let b = gtk::Button::with_label(&p.label());
            b.add_css_class("chip");
            b.add_css_class("flat");
            b.set_valign(gtk::Align::Center);
            if let Some(url) = p.url() {
                b.set_tooltip_text(Some(&url));
                let ctx = self.ctx.clone();
                b.connect_clicked(move |_| ctx.open_uri(&url));
            }
            self.ports_box.append(&b);
        }
    }

    /// Re-inspect the container after engine events.
    fn reload(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        let id = self.id.clone();
        glib::spawn_future_local(async move {
            let r = crate::runtime::run(api::inspect_container(id)).await;
            let Some(w) = w.upgrade() else { return };
            match r {
                Ok(info) => w.show_inspect(info),
                Err(_) => {
                    // The container is gone.
                    if w.ctx.nav.visible_page().as_ref() == Some(&w.page) {
                        w.ctx.nav.pop();
                    }
                }
            }
        });
    }

    fn show_inspect(self: &Rc<Self>, info: ContainerInspectResponse) {
        let state = info.state.clone().unwrap_or_default();
        let running = state.running.unwrap_or(false) && !state.paused.unwrap_or(false);
        let paused = state.paused.unwrap_or(false);
        let status = state
            .status
            .map(|s| s.to_string().to_lowercase())
            .unwrap_or_default();
        let health = state
            .health
            .as_ref()
            .and_then(|h| h.status.map(|s| s.to_string().to_lowercase()));
        let class = if health.as_deref() == Some("unhealthy") {
            "status-unhealthy"
        } else {
            match status.as_str() {
                "running" => "status-running",
                "paused" => "status-paused",
                "restarting" => "status-restarting",
                _ => "status-exited",
            }
        };
        let since = if running {
            state
                .started_at
                .as_deref()
                .map(format::parse_date)
                .unwrap_or(0)
        } else {
            state
                .finished_at
                .as_deref()
                .map(format::parse_date)
                .unwrap_or(0)
        };
        let status_text = if running {
            gettext("Running since {}").replace("{}", &format::ago(since))
        } else if paused {
            gettext("Paused")
        } else if status == "created" {
            gettext("Created, never started")
        } else {
            gettext("Exited ({code}) {ago}")
                .replace("{code}", &state.exit_code.unwrap_or(0).to_string())
                .replace("{ago}", &format::ago(since))
        };
        let changed = running != self.running.get();
        self.apply_state(running, paused, class, &status_text);
        if let Some(name) = info.name.as_deref() {
            let name = name.trim_start_matches('/').to_string();
            self.page.set_title(&name);
            *self.name.borrow_mut() = name;
        }
        if let Some(img) = info.config.as_ref().and_then(|c| c.image.clone()) {
            self.image_button.set_label(&img);
            *self.image_ref.borrow_mut() = img;
        }
        self.terminal.set_running(running);
        if changed && running {
            // Container (re)started: follow the new log stream.
            self.logs.start();
        }
        if !running {
            self.stats.stop();
        }
        self.build_overview(&info);
        *self.inspect.borrow_mut() = Some(info);
        let _ = &self.title;
    }

    fn build_overview(self: &Rc<Self>, info: &ContainerInspectResponse) {
        for g in self.groups.borrow_mut().drain(..) {
            self.overview.remove(&g);
        }
        let cfg = info.config.clone().unwrap_or_default();
        let host = info.host_config.clone().unwrap_or_default();

        let general = adw::PreferencesGroup::builder()
            .title(gettext("General"))
            .build();
        let json_btn = widgets::labeled_button("text-x-generic-symbolic", &gettext("View JSON"));
        json_btn.add_css_class("flat");
        let ctx = self.ctx.clone();
        let id = self.id.clone();
        let name = self.name.borrow().clone();
        json_btn.connect_clicked(move |_| {
            dialogs::show_inspect(&ctx, name.clone(), api::inspect_container_json(id.clone()))
        });
        general.set_header_suffix(Some(&json_btn));
        let ctx = &self.ctx;
        add_info(ctx, &general, &gettext("ID"), &self.id, true);
        add_info(
            ctx,
            &general,
            &gettext("Image"),
            cfg.image.as_deref().unwrap_or_default(),
            true,
        );
        add_info(
            ctx,
            &general,
            &gettext("Created"),
            &format::datetime(info.created.as_deref().map(format::parse_date).unwrap_or(0)),
            false,
        );
        let cmd = [
            cfg.entrypoint.clone().unwrap_or_default().join(" "),
            cfg.cmd.clone().unwrap_or_default().join(" "),
        ]
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
        add_info(ctx, &general, &gettext("Command"), &cmd, true);
        if let Some(wd) = cfg.working_dir.as_deref().filter(|s| !s.is_empty()) {
            add_info(ctx, &general, &gettext("Working directory"), wd, false);
        }
        let restart = host
            .restart_policy
            .as_ref()
            .and_then(|r| r.name.map(|n| n.to_string()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "no".into());
        add_info(ctx, &general, &gettext("Restart policy"), &restart, false);
        if let Some(p) = info.platform.as_deref().filter(|s| !s.is_empty()) {
            add_info(ctx, &general, &gettext("Platform"), p, false);
        }
        if let Some(mem) = host.memory.filter(|m| *m > 0) {
            add_info(
                ctx,
                &general,
                &gettext("Memory limit"),
                &format::bytes_bin(mem as u64),
                false,
            );
        }
        if let Some(n) = host.nano_cpus.filter(|n| *n > 0) {
            add_info(
                ctx,
                &general,
                &gettext("CPU limit"),
                &format!("{:.2}", n as f64 / 1e9),
                false,
            );
        }
        if self.running.get() {
            let row = adw::ButtonRow::builder()
                .title(gettext("Show Processes"))
                .start_icon_name("chart-symbolic")
                .build();
            let ctx = self.ctx.clone();
            let id = self.id.clone();
            row.connect_activated(move |_| {
                let ctx2 = ctx.clone();
                ctx.spawn(
                    gettext("Cannot list processes"),
                    api::top_processes(id.clone()),
                    move |(titles, procs)| {
                        let mut text = titles.join("\t") + "\n";
                        for p in procs {
                            text.push_str(&p.join("\t"));
                            text.push('\n');
                        }
                        dialogs::show_text(&ctx2, &gettext("Processes"), &text);
                    },
                );
            });
            general.add(&row);
        }
        self.add_group(&general);

        // Ports
        let ports = info
            .network_settings
            .as_ref()
            .and_then(|n| n.ports.clone())
            .unwrap_or_default();
        if !ports.is_empty() {
            let g = adw::PreferencesGroup::builder()
                .title(gettext("Ports"))
                .build();
            let mut keys: Vec<_> = ports.keys().cloned().collect();
            keys.sort();
            for k in keys {
                let bindings = ports.get(&k).cloned().flatten().unwrap_or_default();
                if bindings.is_empty() {
                    let row = adw::ActionRow::builder()
                        .use_markup(false)
                        .title(&k)
                        .subtitle(gettext("Not published"))
                        .build();
                    g.add(&row);
                }
                let mut seen = std::collections::HashSet::new();
                for b in bindings {
                    let hp = b.host_port.unwrap_or_default();
                    if !seen.insert(hp.clone()) {
                        continue;
                    }
                    let row = adw::ActionRow::builder()
                        .use_markup(false)
                        .title(format!("{hp} → {k}"))
                        .subtitle(
                            b.host_ip
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| "0.0.0.0".into()),
                        )
                        .build();
                    if k.ends_with("/tcp") {
                        let url = format!("http://localhost:{hp}");
                        let open = widgets::icon_button(
                            "adw-external-link-symbolic",
                            &gettext("Open in Browser"),
                        );
                        let ctx = self.ctx.clone();
                        open.connect_clicked(move |_| ctx.open_uri(&url));
                        row.add_suffix(&open);
                    }
                    row.add_suffix(&widgets::copy_button(
                        &self.ctx,
                        &format!("localhost:{hp}"),
                        &gettext("Copy Address"),
                    ));
                    g.add(&row);
                }
            }
            self.add_group(&g);
        }

        // Mounts
        let mounts = info.mounts.clone().unwrap_or_default();
        if !mounts.is_empty() {
            let g = adw::PreferencesGroup::builder()
                .title(gettext("Mounts"))
                .build();
            for m in mounts {
                let kind = m.typ.map(|t| t.to_string()).unwrap_or_default();
                let src = m.name.clone().or(m.source.clone()).unwrap_or_default();
                let row = adw::ActionRow::builder()
                    .use_markup(false)
                    .title(m.destination.clone().unwrap_or_default())
                    .subtitle(format!(
                        "{kind} · {src} · {}",
                        if m.rw.unwrap_or(true) { "rw" } else { "ro" }
                    ))
                    .subtitle_selectable(true)
                    .build();
                row.add_prefix(&gtk::Image::from_icon_name(if kind == "volume" {
                    "volume-symbolic"
                } else {
                    "folder-symbolic"
                }));
                g.add(&row);
            }
            self.add_group(&g);
        }

        // Networks
        if let Some(nets) = info
            .network_settings
            .as_ref()
            .and_then(|n| n.networks.clone())
            && !nets.is_empty()
        {
            let g = adw::PreferencesGroup::builder()
                .title(gettext("Networks"))
                .build();
            for (name, ep) in nets {
                let ip = ep.ip_address.unwrap_or_default();
                let gw = ep.gateway.unwrap_or_default();
                let mac = ep.mac_address.unwrap_or_default();
                let row = adw::ActionRow::builder()
                    .use_markup(false)
                    .title(&name)
                    .subtitle(format!("IP {ip} · {} {gw} · MAC {mac}", gettext("Gateway")))
                    .subtitle_selectable(true)
                    .build();
                row.add_prefix(&gtk::Image::from_icon_name("network-symbolic"));
                if !ip.is_empty() {
                    row.add_suffix(&widgets::copy_button(
                        &self.ctx,
                        &ip,
                        &gettext("Copy IP Address"),
                    ));
                }
                g.add(&row);
            }
            self.add_group(&g);
        }

        // Environment
        let env = cfg.env.clone().unwrap_or_default();
        if !env.is_empty() {
            let g = adw::PreferencesGroup::builder()
                .title(gettext("Environment"))
                .build();
            let exp = adw::ExpanderRow::builder()
                .use_markup(false)
                .title(ngettext("{} variable", "{} variables", env.len() as u32).replace("{}", &env.len().to_string()))
                .build();
            for e in env {
                let (k, v) = e.split_once('=').unwrap_or((&e, ""));
                exp.add_row(&info_row(&self.ctx, k, v, true));
            }
            g.add(&exp);
            self.add_group(&g);
        }

        // Labels
        let labels = cfg.labels.clone().unwrap_or_default();
        if !labels.is_empty() {
            let g = adw::PreferencesGroup::builder()
                .title(gettext("Labels"))
                .build();
            let exp = adw::ExpanderRow::builder()
                .use_markup(false)
                .title(ngettext("{} label", "{} labels", labels.len() as u32).replace("{}", &labels.len().to_string()))
                .build();
            let mut l: Vec<_> = labels.into_iter().collect();
            l.sort();
            for (k, v) in l {
                exp.add_row(&info_row(&self.ctx, &k, &v, true));
            }
            g.add(&exp);
            self.add_group(&g);
        }
    }
}

fn info_row(ctx: &Rc<Ctx>, title: &str, value: &str, copy: bool) -> adw::ActionRow {
    let row = widgets::plain_row(title, if value.is_empty() { "—" } else { value });
    row.set_subtitle_selectable(true);
    row.add_css_class("property");
    if copy && !value.is_empty() {
        let b = widgets::icon_button("edit-copy-symbolic", &gettext("Copy"));
        let ctx = ctx.clone();
        let v = value.to_string();
        b.connect_clicked(move |_| ctx.copy(&v));
        row.add_suffix(&b);
    }
    row
}

fn add_info(ctx: &Rc<Ctx>, g: &adw::PreferencesGroup, title: &str, value: &str, copy: bool) {
    g.add(&info_row(ctx, title, value, copy));
}
