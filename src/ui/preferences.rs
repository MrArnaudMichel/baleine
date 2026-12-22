//! Preferences dialog.

use super::{Ctx, widgets};
use crate::{config, engine};
use adw::prelude::*;
use gettextrs::gettext;
use std::rc::Rc;

pub fn open(ctx: &Rc<Ctx>) {
    let s = config::get();
    let dialog = adw::PreferencesDialog::new();
    dialog.set_search_enabled(true);

    // ── General ──
    let general = adw::PreferencesPage::builder()
        .title(gettext("General"))
        .icon_name("preferences-system-symbolic")
        .build();

    let appearance = adw::PreferencesGroup::builder()
        .title(gettext("Appearance"))
        .build();
    let scheme = adw::ComboRow::builder()
        .title(gettext("Style"))
        .model(&gtk::StringList::new(&[
            &gettext("Follow System"),
            &gettext("Light"),
            &gettext("Dark"),
        ]))
        .selected(match s.color_scheme.as_str() {
            "light" => 1,
            "dark" => 2,
            _ => 0,
        })
        .build();
    scheme.connect_selected_notify(|r| {
        let v = ["system", "light", "dark"][r.selected().min(2) as usize];
        config::update(|s| s.color_scheme = v.into());
        crate::application::apply_color_scheme(v);
    });
    appearance.add(&scheme);
    let charts = adw::SwitchRow::builder()
        .title(gettext("Show resource usage"))
        .subtitle(gettext("CPU and memory cards above the container list"))
        .active(s.show_charts)
        .build();
    charts.connect_active_notify(|r| {
        config::update(|s| s.show_charts = r.is_active());
        if let Some(w) = crate::application::window() {
            w.set_charts_visible(r.is_active());
        }
    });
    appearance.add(&charts);
    let group = adw::SwitchRow::builder()
        .title(gettext("Group Compose projects"))
        .subtitle(gettext(
            "Show containers of the same Compose project together",
        ))
        .active(s.group_compose)
        .build();
    let c = ctx.clone();
    group.connect_active_notify(move |r| {
        config::update(|s| s.group_compose = r.is_active());
        c.refresh_all();
    });
    appearance.add(&group);
    general.add(&appearance);

    let behaviour = adw::PreferencesGroup::builder()
        .title(gettext("Behavior"))
        .build();
    let confirm = adw::SwitchRow::builder()
        .title(gettext("Confirm before deleting"))
        .active(s.confirm_delete)
        .build();
    confirm.connect_active_notify(|r| config::update(|s| s.confirm_delete = r.is_active()));
    behaviour.add(&confirm);
    let notif = adw::SwitchRow::builder()
        .title(gettext("Notifications"))
        .subtitle(gettext(
            "Notify when a container crashes, runs out of memory or becomes unhealthy",
        ))
        .active(s.notifications)
        .build();
    notif.connect_active_notify(|r| config::update(|s| s.notifications = r.is_active()));
    behaviour.add(&notif);
    let updates = adw::SwitchRow::builder()
        .title(gettext("Check for image updates"))
        .subtitle(gettext(
            "Compare local images with their registry every six hours",
        ))
        .active(s.check_image_updates)
        .build();
    updates.connect_active_notify(|r| {
        let v = r.is_active();
        config::update(|s| s.check_image_updates = v);
    });
    behaviour.add(&updates);
    general.add(&behaviour);

    let logs = adw::PreferencesGroup::builder()
        .title(gettext("Logs"))
        .build();
    let tail = adw::SpinRow::builder()
        .title(gettext("Lines to load"))
        .subtitle(gettext(
            "Number of past log lines shown when opening a container (0 = all)",
        ))
        .adjustment(&gtk::Adjustment::new(
            s.log_tail as f64,
            0.0,
            100_000.0,
            100.0,
            1000.0,
            0.0,
        ))
        .build();
    tail.connect_value_notify(|r| config::update(|s| s.log_tail = r.value() as u32));
    logs.add(&tail);
    general.add(&logs);
    dialog.add(&general);

    // ── Engine ──
    let eng = adw::PreferencesPage::builder()
        .title(gettext("Engine"))
        .name("engine")
        .icon_name("engine-symbolic")
        .build();
    let conn = adw::PreferencesGroup::builder()
        .title(gettext("Connection"))
        .description(gettext("Baleine talks to Docker or Podman through their API socket. Changes apply immediately."))
        .build();
    let mode = adw::ComboRow::builder()
        .title(gettext("Connect to"))
        .model(&gtk::StringList::new(&[
            &gettext("Automatic"),
            &gettext("Docker context"),
            &gettext("Custom address"),
        ]))
        .selected(match s.connection.as_str() {
            "context" => 1,
            "host" => 2,
            _ => 0,
        })
        .build();
    conn.add(&mode);
    let contexts: Vec<String> = engine::list_contexts()
        .into_iter()
        .map(|c| c.name)
        .collect();
    let ctx_refs: Vec<&str> = contexts.iter().map(String::as_str).collect();
    let context_row = adw::ComboRow::builder()
        .title(gettext("Context"))
        .model(&gtk::StringList::new(&ctx_refs))
        .selected(contexts.iter().position(|c| *c == s.context).unwrap_or(0) as u32)
        .build();
    conn.add(&context_row);
    let host = adw::EntryRow::builder()
        .title(gettext(
            "Address (unix://, tcp://host:2376, https:// or ssh://user@host)",
        ))
        .text(&s.host)
        .show_apply_button(true)
        .build();
    conn.add(&host);
    let tls = adw::SwitchRow::builder()
        .title(gettext("Use TLS for tcp:// addresses"))
        .subtitle(gettext("With the certificates of the directory below"))
        .active(s.tls_verify)
        .build();
    conn.add(&tls);
    let cert_dir = adw::EntryRow::builder()
        .title(gettext("Certificate directory (ca.pem, cert.pem, key.pem)"))
        .text(&s.tls_cert_dir)
        .show_apply_button(true)
        .build();
    conn.add(&cert_dir);
    let c = ctx.clone();
    tls.connect_active_notify(move |r| {
        let v = r.is_active();
        config::update(|s| s.tls_verify = v);
        c.reconnect();
    });
    let c = ctx.clone();
    cert_dir.connect_apply(move |e| {
        let v = e.text().trim().to_string();
        config::update(|s| s.tls_cert_dir = v);
        c.reconnect();
    });
    let update_visibility = {
        let context_row = context_row.clone();
        let host = host.clone();
        let tls = tls.clone();
        let cert_dir = cert_dir.clone();
        move |m: u32| {
            context_row.set_visible(m == 1);
            host.set_visible(m == 2);
            tls.set_visible(m == 2);
            cert_dir.set_visible(m == 2);
        }
    };
    update_visibility(mode.selected());
    let c = ctx.clone();
    let ctxs = contexts.clone();
    let cr = context_row.clone();
    mode.connect_selected_notify(move |r| {
        update_visibility(r.selected());
        let m = ["auto", "context", "host"][r.selected().min(2) as usize];
        let ctx_name = ctxs
            .get(cr.selected() as usize)
            .cloned()
            .unwrap_or_default();
        config::update(|s| {
            s.connection = m.into();
            if m == "context" {
                s.context = ctx_name;
            }
        });
        if m != "host" {
            c.reconnect();
        }
    });
    let c = ctx.clone();
    context_row.connect_selected_notify(move |r| {
        if let Some(name) = contexts.get(r.selected() as usize) {
            let name = name.clone();
            config::update(|s| s.context = name);
            c.reconnect();
        }
    });
    let c = ctx.clone();
    host.connect_apply(move |e| {
        let v = e.text().trim().to_string();
        config::update(|s| s.host = v);
        c.reconnect();
    });
    eng.add(&conn);

    let detected = adw::PreferencesGroup::builder()
        .title(gettext("Detected Sockets"))
        .description(gettext(
            "Sockets found on this system, in the order tried by automatic mode.",
        ))
        .build();
    let found = engine::existing_sockets();
    if found.is_empty() {
        detected.add(&widgets::plain_row(
            &gettext("No socket found"),
            &gettext("Is Docker or Podman installed and started?"),
        ));
    }
    for (name, path) in found {
        let r = widgets::plain_row(&name, &path.to_string_lossy());
        let use_it = gtk::Button::with_label(&gettext("Use"));
        use_it.set_valign(gtk::Align::Center);
        let c = ctx.clone();
        let p = format!("unix://{}", path.display());
        let mode2 = mode.clone();
        let host2 = host.clone();
        use_it.connect_clicked(move |_| {
            config::update(|s| {
                s.connection = "host".into();
                s.host = p.clone();
            });
            host2.set_text(&p);
            mode2.set_selected(2);
            c.reconnect();
        });
        r.add_suffix(&use_it);
        detected.add(&r);
    }
    eng.add(&detected);

    let control = adw::PreferencesGroup::builder()
        .title(gettext("Engine Control"))
        .description(gettext(
            "Commands run on the host to start or stop the engine. Leave empty to detect Docker (system or rootless) or Podman automatically.",
        ))
        .build();
    let start = adw::EntryRow::builder()
        .title(gettext("Start command"))
        .text(&s.start_command)
        .show_apply_button(true)
        .build();
    start.connect_apply(|e| {
        let v = e.text().to_string();
        config::update(|s| s.start_command = v);
    });
    let stop = adw::EntryRow::builder()
        .title(gettext("Stop command"))
        .text(&s.stop_command)
        .show_apply_button(true)
        .build();
    stop.connect_apply(|e| {
        let v = e.text().to_string();
        config::update(|s| s.stop_command = v);
    });
    control.add(&start);
    control.add(&stop);
    eng.add(&control);

    let resources = adw::PreferencesGroup::builder()
        .title(gettext("Resources"))
        .description(gettext(
            "On Linux, containers run directly on your kernel instead of a virtual machine: there is no VM memory or CPU allocation to configure. Limit resources per container when running it.",
        ))
        .build();
    eng.add(&resources);
    dialog.add(&eng);
    dialog.add(&super::registries::page(ctx));

    dialog.present(Some(&ctx.window));
}
