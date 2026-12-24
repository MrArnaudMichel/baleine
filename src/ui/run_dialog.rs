//! "Run a new container" dialog.

use super::{Ctx, widgets};
use crate::api::{self, RunOptions};
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;

const RESTART: [&str; 4] = ["no", "always", "unless-stopped", "on-failure"];

struct PortRow {
    row: gtk::ListBoxRow,
    host: gtk::Entry,
    container: gtk::Entry,
    proto: gtk::DropDown,
}

struct VolumeRow {
    row: gtk::ListBoxRow,
    host: gtk::Entry,
    container: gtk::Entry,
    ro: gtk::CheckButton,
}

struct EnvRow {
    row: gtk::ListBoxRow,
    key: gtk::Entry,
    value: gtk::Entry,
}

struct RunDialog {
    ctx: Rc<Ctx>,
    dialog: adw::Dialog,
    image: adw::EntryRow,
    name: adw::EntryRow,
    command: adw::EntryRow,
    restart: adw::ComboRow,
    network: adw::ComboRow,
    networks: RefCell<Vec<String>>,
    /// Network to select once the list is loaded (when editing).
    pending_network: RefCell<Option<String>>,
    auto_remove: adw::SwitchRow,
    tty: adw::SwitchRow,
    privileged: adw::SwitchRow,
    memory: adw::SpinRow,
    cpus: adw::SpinRow,
    hostname: adw::EntryRow,
    user: adw::EntryRow,
    workdir: adw::EntryRow,
    cap_add: adw::EntryRow,
    cap_drop: adw::EntryRow,
    health_cmd: adw::EntryRow,
    health_interval: adw::SpinRow,
    ports_list: gtk::ListBox,
    volumes_list: gtk::ListBox,
    env_list: gtk::ListBox,
    labels_list: gtk::ListBox,
    ports: RefCell<Vec<PortRow>>,
    volumes: RefCell<Vec<VolumeRow>>,
    env: RefCell<Vec<EnvRow>>,
    labels: RefCell<Vec<EnvRow>>,
    run_button: gtk::Button,
    /// The container replaced on "Recreate", when editing one.
    recreate: RefCell<Option<String>>,
}

/// Which key/value list a row belongs to.
#[derive(Clone, Copy)]
enum Pairs {
    Env,
    Labels,
}

fn entry(placeholder: &str, text: &str, width: i32) -> gtk::Entry {
    let e = gtk::Entry::builder()
        .placeholder_text(placeholder)
        .text(text)
        .build();
    if width > 0 {
        e.set_width_chars(width);
    } else {
        e.set_hexpand(true);
    }
    e
}

fn editable_list() -> gtk::ListBox {
    let l = widgets::boxed_list();
    l.set_valign(gtk::Align::Start);
    // An empty boxed list still draws its frame, a thin line under the
    // group header: show it only once it has rows.
    l.set_visible(false);
    l
}

fn sync_visible(list: &gtk::ListBox) {
    list.set_visible(list.row_at_index(0).is_some());
}

fn split_list(text: &str) -> Vec<String> {
    text.split([',', ' '])
        .map(|s| s.trim().to_uppercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn list_row(content: &gtk::Box) -> gtk::ListBoxRow {
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(10);
    content.set_margin_end(6);
    gtk::ListBoxRow::builder()
        .child(content)
        .activatable(false)
        .selectable(false)
        .build()
}

/// Open the dialog filled with the settings of container `id`, to change
/// them and recreate it.
pub fn edit(ctx: &Rc<Ctx>, id: String) {
    let ctx2 = ctx.clone();
    ctx.spawn(
        gettext("Cannot read the container settings"),
        api::options_from_container(id.clone()),
        move |opts| {
            let d = RunDialog::new(ctx2.clone(), String::new());
            d.fill(&opts);
            *d.recreate.borrow_mut() = Some(id);
            d.dialog.set_title(&gettext("Edit Container"));
            d.run_button.set_label(&gettext("Recreate"));
            d.run_button.set_tooltip_text(Some(&gettext(
                "Replace the container by a new one with these settings. Data outside volumes is lost.",
            )));
            d.dialog.present(Some(&ctx2.window));
        },
    );
}

pub fn open(ctx: &Rc<Ctx>, image: Option<String>) {
    let d = RunDialog::new(ctx.clone(), image.unwrap_or_default());
    d.dialog.present(Some(&ctx.window));
    if d.image.text().is_empty() {
        d.image.grab_focus();
    } else {
        d.name.grab_focus();
    }
}

impl RunDialog {
    fn new(ctx: Rc<Ctx>, image: String) -> Rc<Self> {
        let page = adw::PreferencesPage::new();

        let general = adw::PreferencesGroup::new();
        let image_row = adw::EntryRow::builder()
            .title(gettext("Image"))
            .text(&image)
            .build();
        let name = adw::EntryRow::builder()
            .title(gettext("Container name (optional)"))
            .build();
        general.add(&image_row);
        general.add(&name);
        // Engines reject names with spaces or accents: say so while typing.
        name.connect_changed(|row| {
            let t = row.text();
            let t = t.trim();
            if t.is_empty() || api::valid_name(t) {
                row.remove_css_class("error");
                row.set_tooltip_text(None);
            } else {
                row.add_css_class("error");
                row.set_tooltip_text(Some(&name_rule()));
            }
        });
        page.add(&general);

        let ports_group = adw::PreferencesGroup::builder()
            .title(gettext("Ports"))
            .description(gettext("Publish container ports on the host. Leave the host port empty to pick a random one."))
            .build();
        let ports_list = editable_list();
        ports_group.add(&ports_list);
        let add_port = widgets::icon_button("list-add-symbolic", &gettext("Add port"));
        ports_group.set_header_suffix(Some(&add_port));
        page.add(&ports_group);

        let vol_group = adw::PreferencesGroup::builder()
            .title(gettext("Volumes"))
            .description(gettext(
                "Mount a host folder or a named volume into the container.",
            ))
            .build();
        let volumes_list = editable_list();
        vol_group.add(&volumes_list);
        let add_vol = widgets::icon_button("list-add-symbolic", &gettext("Add volume"));
        vol_group.set_header_suffix(Some(&add_vol));
        page.add(&vol_group);

        let env_group = adw::PreferencesGroup::builder()
            .title(gettext("Environment variables"))
            .build();
        let env_list = editable_list();
        env_group.add(&env_list);
        let add_env = widgets::icon_button("list-add-symbolic", &gettext("Add variable"));
        env_group.set_header_suffix(Some(&add_env));
        page.add(&env_group);

        let labels_group = adw::PreferencesGroup::builder()
            .title(gettext("Labels"))
            .build();
        let labels_list = editable_list();
        labels_group.add(&labels_list);
        let add_label = widgets::icon_button("list-add-symbolic", &gettext("Add label"));
        labels_group.set_header_suffix(Some(&add_label));
        page.add(&labels_group);

        let adv = adw::PreferencesGroup::builder()
            .title(gettext("Advanced"))
            .build();
        let command = adw::EntryRow::builder()
            .title(gettext("Command (overrides the image default)"))
            .build();
        let restart = adw::ComboRow::builder()
            .title(gettext("Restart policy"))
            .model(&gtk::StringList::new(&[
                &gettext("Never"),
                &gettext("Always"),
                &gettext("Unless stopped"),
                &gettext("On failure"),
            ]))
            .build();
        let network = adw::ComboRow::builder()
            .title(gettext("Network"))
            .model(&gtk::StringList::new(&[&gettext("Default")]))
            .build();
        let memory = adw::SpinRow::builder()
            .title(gettext("Memory limit (MiB)"))
            .subtitle(gettext("0 means unlimited"))
            .adjustment(&gtk::Adjustment::new(
                0.0,
                0.0,
                1_048_576.0,
                64.0,
                512.0,
                0.0,
            ))
            .build();
        let cpus = adw::SpinRow::builder()
            .title(gettext("CPU limit"))
            .subtitle(gettext("Number of CPUs, 0 means unlimited"))
            .digits(1)
            .adjustment(&gtk::Adjustment::new(0.0, 0.0, 512.0, 0.5, 1.0, 0.0))
            .build();
        let auto_remove = adw::SwitchRow::builder()
            .title(gettext("Remove when stopped"))
            .subtitle(gettext("Like “docker run --rm”"))
            .build();
        let tty = adw::SwitchRow::builder()
            .title(gettext("Interactive terminal"))
            .subtitle(gettext("Keep STDIN open and allocate a TTY (-it)"))
            .build();
        let privileged = adw::SwitchRow::builder()
            .title(gettext("Privileged"))
            .subtitle(gettext("Give extended privileges to the container"))
            .build();
        let hostname = adw::EntryRow::builder().title(gettext("Host name")).build();
        let user = adw::EntryRow::builder()
            .title(gettext("User (name or uid[:gid])"))
            .build();
        let workdir = adw::EntryRow::builder()
            .title(gettext("Working directory"))
            .build();
        for w in [
            command.upcast_ref::<gtk::Widget>(),
            restart.upcast_ref(),
            network.upcast_ref(),
            hostname.upcast_ref(),
            user.upcast_ref(),
            workdir.upcast_ref(),
            memory.upcast_ref(),
            cpus.upcast_ref(),
            auto_remove.upcast_ref(),
            tty.upcast_ref(),
        ] {
            adv.add(w);
        }
        page.add(&adv);

        let health = adw::PreferencesGroup::builder()
            .title(gettext("Health Check"))
            .description(gettext("A shell command whose success means the service works. Empty: the image’s own check, if any."))
            .build();
        let health_cmd = adw::EntryRow::builder()
            .title(gettext("Command (e.g. curl -f http://localhost/)"))
            .build();
        let health_interval = adw::SpinRow::builder()
            .title(gettext("Interval (seconds)"))
            .subtitle(gettext("0 means the engine default (30 s)"))
            .adjustment(&gtk::Adjustment::new(0.0, 0.0, 86400.0, 5.0, 30.0, 0.0))
            .build();
        health.add(&health_cmd);
        health.add(&health_interval);
        page.add(&health);

        let security = adw::PreferencesGroup::builder()
            .title(gettext("Security"))
            .build();
        let cap_add = adw::EntryRow::builder()
            .title(gettext(
                "Add capabilities (comma separated, e.g. NET_ADMIN)",
            ))
            .build();
        let cap_drop = adw::EntryRow::builder()
            .title(gettext("Drop capabilities (comma separated, e.g. ALL)"))
            .build();
        security.add(&cap_add);
        security.add(&cap_drop);
        security.add(&privileged);
        page.add(&security);

        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        let cancel = gtk::Button::with_label(&gettext("Cancel"));
        let run_button = gtk::Button::with_label(&gettext("Run"));
        run_button.add_css_class("suggested-action");
        header.pack_start(&cancel);
        header.pack_end(&run_button);
        let export_menu = gtk::gio::Menu::new();
        export_menu.append(
            Some(&gettext("Copy as “docker run” Command")),
            Some("run.copy-command"),
        );
        export_menu.append(
            Some(&gettext("Copy as Compose File")),
            Some("run.copy-compose"),
        );
        header.pack_end(&widgets::menu_button(&export_menu, &gettext("Export")));
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&page));
        let dialog = adw::Dialog::builder()
            .title(gettext("Run a New Container"))
            .content_width(640)
            .content_height(720)
            .child(&toolbar)
            .build();
        dialog.set_default_widget(Some(&run_button));

        let this = Rc::new(Self {
            ctx,
            dialog,
            image: image_row,
            name,
            command,
            restart,
            network,
            networks: RefCell::new(Vec::new()),
            pending_network: RefCell::new(None),
            auto_remove,
            tty,
            privileged,
            memory,
            cpus,
            hostname,
            user,
            workdir,
            cap_add,
            cap_drop,
            health_cmd,
            health_interval,
            ports_list,
            volumes_list,
            env_list,
            labels_list,
            ports: RefCell::new(Vec::new()),
            volumes: RefCell::new(Vec::new()),
            env: RefCell::new(Vec::new()),
            labels: RefCell::new(Vec::new()),
            run_button: run_button.clone(),
            recreate: RefCell::new(None),
        });
        let group = gtk::gio::SimpleActionGroup::new();
        let w = Rc::downgrade(&this);
        widgets::add_action(&group, "copy-command", move || {
            if let Some(w) = w.upgrade() {
                w.ctx.copy(&api::to_run_command(&w.options()));
            }
        });
        let w = Rc::downgrade(&this);
        widgets::add_action(&group, "copy-compose", move || {
            if let Some(w) = w.upgrade() {
                w.ctx.copy(&api::to_compose(&w.options()));
            }
        });
        this.dialog.insert_action_group("run", Some(&group));

        let d = this.dialog.clone();
        cancel.connect_clicked(move |_| {
            d.close();
        });
        let w = Rc::downgrade(&this);
        run_button.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.run();
            }
        });
        let w = Rc::downgrade(&this);
        add_port.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.add_port("", "", "tcp");
            }
        });
        let w = Rc::downgrade(&this);
        add_vol.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.add_volume("", "", false);
            }
        });
        let w = Rc::downgrade(&this);
        add_env.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.add_pair(Pairs::Env, "", "");
            }
        });
        let w = Rc::downgrade(&this);
        add_label.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.add_pair(Pairs::Labels, "", "");
            }
        });
        let w = Rc::downgrade(&this);
        this.image.connect_apply(move |_| {
            if let Some(w) = w.upgrade() {
                w.load_image_ports();
            }
        });
        this.image.set_show_apply_button(true);
        this.load_image_ports();
        this.load_networks();
        // The dialog owns `this` through the closure until it is closed.
        let keep = RefCell::new(Some(this.clone()));
        this.dialog.connect_closed(move |_| {
            keep.borrow_mut().take();
        });
        this
    }

    fn add_port(self: &Rc<Self>, host: &str, container: &str, proto: &str) {
        let b = widgets::hbox(6);
        let host_e = entry(&gettext("Host port"), host, 10);
        let arrow = gtk::Label::new(Some("→"));
        let cont_e = entry(&gettext("Container port"), container, 0);
        let proto_d = gtk::DropDown::from_strings(&["tcp", "udp"]);
        proto_d.set_selected(if proto == "udp" { 1 } else { 0 });
        let remove = widgets::icon_button("list-remove-symbolic", &gettext("Remove"));
        b.append(&host_e);
        b.append(&arrow);
        b.append(&cont_e);
        b.append(&proto_d);
        b.append(&remove);
        let row = list_row(&b);
        self.ports_list.append(&row);
        sync_visible(&self.ports_list);
        let r2 = row.clone();
        let w = Rc::downgrade(self);
        remove.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.ports_list.remove(&r2);
                sync_visible(&w.ports_list);
                w.ports.borrow_mut().retain(|p| p.row != r2);
            }
        });
        self.ports.borrow_mut().push(PortRow {
            row,
            host: host_e,
            container: cont_e,
            proto: proto_d,
        });
    }

    fn add_volume(self: &Rc<Self>, host: &str, container: &str, read_only: bool) {
        let b = widgets::hbox(6);
        let host_e = entry(&gettext("Host path or volume name"), host, 0);
        let browse = widgets::icon_button("folder-open-symbolic", &gettext("Choose a folder"));
        let arrow = gtk::Label::new(Some("→"));
        let cont_e = entry(&gettext("Container path"), container, 0);
        let ro = gtk::CheckButton::with_label("ro");
        ro.set_active(read_only);
        ro.set_tooltip_text(Some(&gettext("Read-only")));
        let remove = widgets::icon_button("list-remove-symbolic", &gettext("Remove"));
        b.append(&host_e);
        b.append(&browse);
        b.append(&arrow);
        b.append(&cont_e);
        b.append(&ro);
        b.append(&remove);
        let row = list_row(&b);
        self.volumes_list.append(&row);
        sync_visible(&self.volumes_list);
        let r2 = row.clone();
        let w = Rc::downgrade(self);
        remove.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.volumes_list.remove(&r2);
                sync_visible(&w.volumes_list);
                w.volumes.borrow_mut().retain(|v| v.row != r2);
            }
        });
        let he = host_e.clone();
        let window = self.ctx.window.clone();
        browse.connect_clicked(move |_| {
            let he = he.clone();
            let window = window.clone();
            glib::spawn_future_local(async move {
                let dialog = gtk::FileDialog::builder()
                    .title(gettext("Choose a Folder to Mount"))
                    .build();
                if let Ok(f) = dialog.select_folder_future(Some(&window)).await
                    && let Some(p) = f.path()
                {
                    he.set_text(&p.to_string_lossy());
                }
            });
        });
        self.volumes.borrow_mut().push(VolumeRow {
            row,
            host: host_e,
            container: cont_e,
            ro,
        });
    }

    fn add_pair(self: &Rc<Self>, which: Pairs, key: &str, value: &str) {
        let (list, store) = match which {
            Pairs::Env => (&self.env_list, &self.env),
            Pairs::Labels => (&self.labels_list, &self.labels),
        };
        let b = widgets::hbox(6);
        let k = entry(&gettext("Name"), key, 14);
        let eq = gtk::Label::new(Some("="));
        let v = entry(&gettext("Value"), value, 0);
        let remove = widgets::icon_button("list-remove-symbolic", &gettext("Remove"));
        b.append(&k);
        b.append(&eq);
        b.append(&v);
        b.append(&remove);
        let row = list_row(&b);
        list.append(&row);
        sync_visible(list);
        let r2 = row.clone();
        let w = Rc::downgrade(self);
        remove.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let (list, store) = match which {
                    Pairs::Env => (&w.env_list, &w.env),
                    Pairs::Labels => (&w.labels_list, &w.labels),
                };
                list.remove(&r2);
                sync_visible(list);
                store.borrow_mut().retain(|e| e.row != r2);
            }
        });
        if key.is_empty() {
            k.grab_focus();
        }
        store.borrow_mut().push(EnvRow {
            row,
            key: k,
            value: v,
        });
    }

    /// Pre-fill port rows from the image's EXPOSE instructions.
    fn load_image_ports(self: &Rc<Self>) {
        let image = self.image.text().trim().to_string();
        if image.is_empty() {
            return;
        }
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(ports) = crate::runtime::run(api::image_exposed_ports(image)).await else {
                return;
            };
            let Some(w) = w.upgrade() else { return };
            let existing: Vec<String> = w
                .ports
                .borrow()
                .iter()
                .map(|p| p.container.text().to_string())
                .collect();
            for p in ports {
                let (port, proto) = p.split_once('/').unwrap_or((&p, "tcp"));
                if !existing.iter().any(|e| e == port) {
                    w.add_port("", port, proto);
                }
            }
        });
    }

    fn load_networks(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(nets) = crate::runtime::run(api::list_networks()).await else {
                return;
            };
            let Some(w) = w.upgrade() else { return };
            let names: Vec<String> = nets.into_iter().map(|n| n.name).collect();
            let mut labels = vec![gettext("Default")];
            labels.extend(names.iter().cloned());
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            w.network.set_model(Some(&gtk::StringList::new(&refs)));
            *w.networks.borrow_mut() = names;
            w.select_network();
        });
    }

    fn options(&self) -> RunOptions {
        let net_idx = self.network.selected() as usize;
        RunOptions {
            image: self.image.text().trim().to_string(),
            name: self.name.text().trim().to_string(),
            ports: self
                .ports
                .borrow()
                .iter()
                .map(|p| {
                    (
                        p.host.text().to_string(),
                        p.container.text().to_string(),
                        if p.proto.selected() == 1 {
                            "udp".into()
                        } else {
                            "tcp".into()
                        },
                    )
                })
                .collect(),
            volumes: self
                .volumes
                .borrow()
                .iter()
                .map(|v| {
                    (
                        v.host.text().to_string(),
                        v.container.text().to_string(),
                        v.ro.is_active(),
                    )
                })
                .collect(),
            env: self
                .env
                .borrow()
                .iter()
                .map(|e| (e.key.text().to_string(), e.value.text().to_string()))
                .collect(),
            command: self.command.text().to_string(),
            restart: RESTART[(self.restart.selected() as usize).min(3)].to_string(),
            auto_remove: self.auto_remove.is_active(),
            tty: self.tty.is_active(),
            network: if net_idx == 0 {
                String::new()
            } else {
                self.networks
                    .borrow()
                    .get(net_idx - 1)
                    .cloned()
                    .unwrap_or_default()
            },
            memory_mb: self.memory.value() as i64,
            cpus: self.cpus.value(),
            privileged: self.privileged.is_active(),
            hostname: self.hostname.text().trim().to_string(),
            user: self.user.text().trim().to_string(),
            workdir: self.workdir.text().trim().to_string(),
            labels: self
                .labels
                .borrow()
                .iter()
                .map(|e| (e.key.text().to_string(), e.value.text().to_string()))
                .filter(|(k, _)| !k.trim().is_empty())
                .collect(),
            cap_add: split_list(&self.cap_add.text()),
            cap_drop: split_list(&self.cap_drop.text()),
            health_cmd: self.health_cmd.text().trim().to_string(),
            health_interval: self.health_interval.value() as u64,
        }
    }

    /// Show `o` in the dialog (to edit a container).
    fn fill(self: &Rc<Self>, o: &RunOptions) {
        self.image.set_text(&o.image);
        self.name.set_text(&o.name);
        self.command.set_text(&o.command);
        self.restart
            .set_selected(RESTART.iter().position(|r| *r == o.restart).unwrap_or(0) as u32);
        self.auto_remove.set_active(o.auto_remove);
        self.tty.set_active(o.tty);
        self.privileged.set_active(o.privileged);
        self.memory.set_value(o.memory_mb as f64);
        self.cpus.set_value(o.cpus);
        self.hostname.set_text(&o.hostname);
        self.user.set_text(&o.user);
        self.workdir.set_text(&o.workdir);
        self.cap_add.set_text(&o.cap_add.join(", "));
        self.cap_drop.set_text(&o.cap_drop.join(", "));
        self.health_cmd.set_text(&o.health_cmd);
        self.health_interval.set_value(o.health_interval as f64);
        // The image ports were added when the dialog opened: use the
        // container's instead.
        for p in self.ports.take() {
            self.ports_list.remove(&p.row);
        }
        for (h, c, p) in &o.ports {
            self.add_port(h, c, p);
        }
        sync_visible(&self.ports_list);
        for (h, c, ro) in &o.volumes {
            self.add_volume(h, c, *ro);
        }
        for (k, v) in &o.env {
            self.add_pair(Pairs::Env, k, v);
        }
        for (k, v) in &o.labels {
            self.add_pair(Pairs::Labels, k, v);
        }
        *self.pending_network.borrow_mut() = Some(o.network.clone());
        self.select_network();
    }

    fn select_network(&self) {
        let Some(name) = self.pending_network.borrow().clone() else {
            return;
        };
        if let Some(i) = self.networks.borrow().iter().position(|n| *n == name) {
            self.network.set_selected(i as u32 + 1);
        }
    }

    fn run(self: &Rc<Self>) {
        let opts = self.options();
        if opts.image.is_empty() {
            self.image.add_css_class("error");
            self.image.grab_focus();
            return;
        }
        let name = opts.name.trim();
        if !name.is_empty() && !api::valid_name(name) {
            self.name.add_css_class("error");
            self.name.grab_focus();
            self.ctx.toast(&name_rule());
            return;
        }
        self.run_button.set_sensitive(false);
        let spinner = adw::Spinner::new();
        self.run_button.set_child(Some(&spinner));
        let w = Rc::downgrade(self);
        let ctx = self.ctx.clone();
        let image = opts.image.clone();
        glib::spawn_future_local(async move {
            ctx.toast(&gettext("Starting a container from {}…").replace("{}", &image));
            let recreate = w.upgrade().and_then(|w| w.recreate.borrow().clone());
            let r = crate::runtime::run(async move {
                let id = match recreate {
                    Some(old) => api::recreate_container(old, opts).await?,
                    None => api::run_container(opts).await?,
                };
                let c = api::list_containers()
                    .await?
                    .into_iter()
                    .find(|c| c.id == id);
                Ok::<_, anyhow::Error>(c)
            })
            .await;
            match r {
                Ok(c) => {
                    if let Some(w) = w.upgrade() {
                        w.dialog.close();
                    }
                    ctx.toast(&gettext("Container started"));
                    ctx.go(super::window::Section::Containers);
                    if let Some(c) = c {
                        super::container_details::open(&ctx, &c, Some("logs"));
                    }
                    ctx.schedule_refresh();
                }
                Err(e) => {
                    ctx.error(&gettext("Cannot run container"), &e);
                    if let Some(w) = w.upgrade() {
                        w.run_button.set_sensitive(true);
                        w.run_button.set_label(&gettext("Run"));
                    }
                }
            }
        });
    }
}

/// What the engines accept as a container name.
pub fn name_rule() -> String {
    gettext("Names start with a letter or digit and contain only letters, digits, “_”, “.” and “-”, without spaces")
}
