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
    auto_remove: adw::SwitchRow,
    tty: adw::SwitchRow,
    privileged: adw::SwitchRow,
    memory: adw::SpinRow,
    cpus: adw::SpinRow,
    ports_list: gtk::ListBox,
    volumes_list: gtk::ListBox,
    env_list: gtk::ListBox,
    ports: RefCell<Vec<PortRow>>,
    volumes: RefCell<Vec<VolumeRow>>,
    env: RefCell<Vec<EnvRow>>,
    run_button: gtk::Button,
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
        for w in [
            command.upcast_ref::<gtk::Widget>(),
            restart.upcast_ref(),
            network.upcast_ref(),
            memory.upcast_ref(),
            cpus.upcast_ref(),
            auto_remove.upcast_ref(),
            tty.upcast_ref(),
            privileged.upcast_ref(),
        ] {
            adv.add(w);
        }
        page.add(&adv);

        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        let cancel = gtk::Button::with_label(&gettext("Cancel"));
        let run_button = gtk::Button::with_label(&gettext("Run"));
        run_button.add_css_class("suggested-action");
        header.pack_start(&cancel);
        header.pack_end(&run_button);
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
            auto_remove,
            tty,
            privileged,
            memory,
            cpus,
            ports_list,
            volumes_list,
            env_list,
            ports: RefCell::new(Vec::new()),
            volumes: RefCell::new(Vec::new()),
            env: RefCell::new(Vec::new()),
            run_button: run_button.clone(),
        });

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
                w.add_volume();
            }
        });
        let w = Rc::downgrade(&this);
        add_env.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.add_env();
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

    fn add_volume(self: &Rc<Self>) {
        let b = widgets::hbox(6);
        let host_e = entry(&gettext("Host path or volume name"), "", 0);
        let browse = widgets::icon_button("folder-open-symbolic", &gettext("Choose a folder"));
        let arrow = gtk::Label::new(Some("→"));
        let cont_e = entry(&gettext("Container path"), "", 0);
        let ro = gtk::CheckButton::with_label("ro");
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

    fn add_env(self: &Rc<Self>) {
        let b = widgets::hbox(6);
        let k = entry(&gettext("Name"), "", 14);
        let eq = gtk::Label::new(Some("="));
        let v = entry(&gettext("Value"), "", 0);
        let remove = widgets::icon_button("list-remove-symbolic", &gettext("Remove"));
        b.append(&k);
        b.append(&eq);
        b.append(&v);
        b.append(&remove);
        let row = list_row(&b);
        self.env_list.append(&row);
        sync_visible(&self.env_list);
        let r2 = row.clone();
        let w = Rc::downgrade(self);
        remove.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.env_list.remove(&r2);
                sync_visible(&w.env_list);
                w.env.borrow_mut().retain(|e| e.row != r2);
            }
        });
        k.grab_focus();
        self.env.borrow_mut().push(EnvRow {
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
        }
    }

    fn run(self: &Rc<Self>) {
        let opts = self.options();
        if opts.image.is_empty() {
            self.image.add_css_class("error");
            self.image.grab_focus();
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
            let r = crate::runtime::run(async move {
                let id = api::run_container(opts).await?;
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
