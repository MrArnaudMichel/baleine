//! Image details: metadata, layers (history), containers using it.

use super::{Ctx, widgets};
use crate::api;
use crate::format;
use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;
use std::rc::Rc;

pub fn open(ctx: &Rc<Ctx>, reference: String) {
    let (page, toolbar, header) = widgets::nav_page(&reference, &format!("image-{reference}"));
    let run = widgets::labeled_button("media-playback-start-symbolic", &gettext("Run"));
    run.add_css_class("suggested-action");
    header.pack_start(&run);
    let delete = widgets::icon_button("user-trash-symbolic", &gettext("Delete"));
    header.pack_end(&delete);

    let stack = gtk::Stack::new();
    stack.add_named(&widgets::spinner_page(), Some("loading"));
    let prefs = adw::PreferencesPage::new();
    stack.add_named(&prefs, Some("content"));
    let err = widgets::status_page("dialog-warning-symbolic", &gettext("Image Not Found"), "");
    stack.add_named(&err, Some("error"));
    toolbar.set_content(Some(&stack));

    {
        let ctx = ctx.clone();
        let r = reference.clone();
        run.connect_clicked(move |_| super::run_dialog::open(&ctx, Some(r.clone())));
    }

    let r = reference.clone();
    let ctx2 = ctx.clone();
    let fetch = async move {
        let inspect = api::inspect_image(r.clone()).await?;
        let history = api::image_history(r.clone()).await.unwrap_or_default();
        let id = inspect.id.clone().unwrap_or_default();
        let containers: Vec<api::Container> = api::list_containers()
            .await?
            .into_iter()
            .filter(|c| c.image_id == id || c.image == r)
            .collect();
        Ok::<_, anyhow::Error>((inspect, history, containers))
    };
    let page2 = page.clone();
    glib::spawn_future_local(async move {
        let ctx = ctx2;
        match crate::runtime::run(fetch).await {
            Err(e) => {
                err.set_description(Some(&format::esc(&format!("{e:#}"))));
                stack.set_visible_child_name("error");
            }
            Ok::<_, anyhow::Error>((inspect, history, containers)) => {
                let cfg = inspect.config.clone().unwrap_or_default();
                let general = adw::PreferencesGroup::builder()
                    .title(gettext("General"))
                    .build();
                let add = |t: &str, v: &str| {
                    let row = widgets::plain_row(t, if v.is_empty() { "—" } else { v });
                    row.add_css_class("property");
                    row.set_subtitle_selectable(true);
                    general.add(&row);
                    row
                };
                let id = inspect.id.clone().unwrap_or_default();
                add(&gettext("ID"), &id)
                    .add_suffix(&widgets::copy_button(&ctx, &id, &gettext("Copy ID")));
                if let Some(digest) = inspect
                    .repo_digests
                    .as_ref()
                    .and_then(|d| d.first())
                    .and_then(|d| d.split_once('@'))
                    .map(|(_, d)| d.to_string())
                {
                    add(&gettext("Digest"), &digest).add_suffix(&widgets::copy_button(
                        &ctx,
                        &digest,
                        &gettext("Copy Digest"),
                    ));
                }
                add(
                    &gettext("Tags"),
                    &inspect.repo_tags.clone().unwrap_or_default().join(", "),
                );
                add(
                    &gettext("Created"),
                    &format::datetime(
                        inspect
                            .created
                            .as_deref()
                            .map(format::parse_date)
                            .unwrap_or(0),
                    ),
                );
                add(&gettext("Size"), &format::bytes(inspect.size.unwrap_or(0)));
                add(
                    &gettext("Platform"),
                    &format!(
                        "{}/{}",
                        inspect.os.clone().unwrap_or_default(),
                        inspect.architecture.clone().unwrap_or_default()
                    ),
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
                add(&gettext("Command"), &cmd);
                if let Some(ports) = cfg.exposed_ports.clone().filter(|p| !p.is_empty()) {
                    add(&gettext("Exposed ports"), &ports.join(", "));
                }
                if let Some(wd) = cfg.working_dir.clone().filter(|s| !s.is_empty()) {
                    add(&gettext("Working directory"), &wd);
                }
                if let Some(u) = cfg.user.clone().filter(|s| !s.is_empty()) {
                    add(&gettext("User"), &u);
                }
                prefs.add(&general);

                // Containers using this image
                let used = adw::PreferencesGroup::builder()
                    .title(gettext("Containers"))
                    .description(if containers.is_empty() {
                        gettext("No container uses this image.")
                    } else {
                        String::new()
                    })
                    .build();
                for c in &containers {
                    let row = widgets::plain_row(&c.name, &c.status);
                    row.add_prefix(&widgets::status_dot(c.status_class()));
                    row.set_activatable(true);
                    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                    let ctx = ctx.clone();
                    let cc = c.clone();
                    row.connect_activated(move |_| super::container_details::open(&ctx, &cc, None));
                    used.add(&row);
                }
                prefs.add(&used);

                // Layers
                let layers = adw::PreferencesGroup::builder()
                    .title(gettext("Layers"))
                    .description(
                        ngettext("{} layer, newest first", "{} layers, newest first", history.len() as u32)
                            .replace("{}", &history.len().to_string()),
                    )
                    .build();
                for h in &history {
                    let by = h
                        .created_by
                        .trim_start_matches("/bin/sh -c ")
                        .trim_start_matches("#(nop) ")
                        .trim()
                        .to_string();
                    let row = widgets::plain_row(
                        &by,
                        &format!("{}  ·  {}", format::bytes(h.size), format::ago(h.created)),
                    );
                    row.set_title_lines(2);
                    row.add_css_class("monospace");
                    row.set_tooltip_text(Some(&h.created_by));
                    layers.add(&row);
                }
                prefs.add(&layers);

                // Labels
                if let Some(labels) = cfg.labels.clone().filter(|l| !l.is_empty()) {
                    let g = adw::PreferencesGroup::builder()
                        .title(gettext("Labels"))
                        .build();
                    let mut l: Vec<_> = labels.into_iter().collect();
                    l.sort();
                    for (k, v) in l {
                        let row = widgets::plain_row(&k, &v);
                        row.add_css_class("property");
                        row.set_subtitle_selectable(true);
                        g.add(&row);
                    }
                    prefs.add(&g);
                }
                stack.set_visible_child_name("content");

                let img = api::Image {
                    id: id.clone(),
                    repo: String::new(),
                    tag: String::new(),
                    all_tags: inspect.repo_tags.clone().unwrap_or_default(),
                    created: 0,
                    size: 0,
                    containers: containers.len() as i64,
                    in_use: !containers.is_empty(),
                    dangling: false,
                    digests: inspect.repo_digests.clone().unwrap_or_default(),
                };
                let ctx3 = ctx.clone();
                let reference = page2.title().to_string();
                delete.connect_clicked(move |_| {
                    let mut img = img.clone();
                    let (repo, tag) = reference.rsplit_once(':').unwrap_or((&reference, "latest"));
                    img.repo = repo.to_string();
                    img.tag = tag.to_string();
                    let c4 = ctx3.clone();
                    super::images::delete_image(
                        &ctx3,
                        &img,
                        Some(Box::new(move || {
                            c4.nav.pop();
                        })),
                    );
                });
            }
        }
    });
    ctx.push(&page);
}
