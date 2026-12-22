//! Vulnerability scan results and SBOM export of an image (with Trivy).

use super::{Ctx, widgets};
use crate::api::{self, ScanReport, Severity};
use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use std::rc::Rc;

fn severity_label(s: Severity) -> String {
    match s {
        Severity::Critical => gettext("Critical"),
        Severity::High => gettext("High"),
        Severity::Medium => gettext("Medium"),
        Severity::Low => gettext("Low"),
        Severity::Unknown => gettext("Unknown"),
    }
}

fn severity_class(s: Severity) -> &'static str {
    match s {
        Severity::Critical | Severity::High => "chip-error",
        Severity::Medium => "chip-warning",
        _ => "chip-neutral",
    }
}

fn note() -> String {
    gettext(
        "Scanned with Trivy, run in a container (its image and vulnerability database are downloaded on first use).",
    )
}

/// Scan `reference`, then show the report.
pub fn scan(ctx: &Rc<Ctx>, reference: String) {
    let c2 = ctx.clone();
    let r2 = reference.clone();
    ctx.spawn_task(
        gettext("Cannot scan the image"),
        &gettext("Scanning {}").replace("{}", &reference),
        api::scan_image(reference),
        move |report| show(&c2, &r2, report),
    );
}

fn show(ctx: &Rc<Ctx>, reference: &str, report: ScanReport) {
    let body = widgets::vbox(18);
    let summary = widgets::hbox(6);
    summary.set_halign(gtk::Align::Start);
    let severities = [
        Severity::Critical,
        Severity::High,
        Severity::Medium,
        Severity::Low,
        Severity::Unknown,
    ];
    for s in severities {
        let n = report.count(s);
        if n > 0 {
            summary.append(&widgets::chip(
                &format!("{} {}", n, severity_label(s)),
                Some(severity_class(s)),
            ));
        }
    }
    let total = report.vulnerabilities.len();
    if total == 0 {
        body.append(&widgets::status_page(
            "security-high-symbolic",
            &gettext("No Known Vulnerabilities"),
            &note(),
        ));
    } else {
        let intro = widgets::dim_label(
            &gettext("{n} known vulnerabilities in {os}. {note}")
                .replace("{n}", &total.to_string())
                .replace(
                    "{os}",
                    if report.os.is_empty() {
                        reference
                    } else {
                        &report.os
                    },
                )
                .replace("{note}", &note()),
        );
        intro.set_wrap(true);
        intro.set_xalign(0.0);
        body.append(&summary);
        body.append(&intro);
        for s in severities {
            let items: Vec<_> = report
                .vulnerabilities
                .iter()
                .filter(|v| v.severity == s)
                .collect();
            if items.is_empty() {
                continue;
            }
            let group = adw::PreferencesGroup::builder()
                .title(severity_label(s))
                .build();
            let list = widgets::boxed_list();
            // Long lists stay usable: the worst ones first, the rest folded.
            for v in items.iter().take(200) {
                let fix = if v.fixed.is_empty() {
                    gettext("no fix yet")
                } else {
                    gettext("fixed in {}").replace("{}", &v.fixed)
                };
                let row = adw::ActionRow::builder()
                    .use_markup(false)
                    .title(format!("{} · {} {}", v.id, v.package, v.installed))
                    .subtitle(if v.title.is_empty() {
                        fix.clone()
                    } else {
                        format!("{fix} · {}", v.title)
                    })
                    .subtitle_lines(2)
                    .tooltip_text(&v.target)
                    .build();
                if !v.url.is_empty() {
                    row.set_activatable(true);
                    row.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
                    let ctx = ctx.clone();
                    let url = v.url.clone();
                    row.connect_activated(move |_| ctx.open_uri(&url));
                }
                list.append(&row);
            }
            if items.len() > 200 {
                list.append(&widgets::placeholder_row(
                    &gettext("{} more not shown").replace("{}", &(items.len() - 200).to_string()),
                ));
            }
            group.add(&list);
            body.append(&group);
        }
    }
    let header = adw::HeaderBar::new();
    let sbom = widgets::icon_button(
        "document-save-symbolic",
        &gettext("Export Software Bill of Materials…"),
    );
    let c = ctx.clone();
    let r = reference.to_string();
    sbom.connect_clicked(move |_| self::sbom(&c, r.clone()));
    header.pack_start(&sbom);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&widgets::page_body(&body)));
    let dialog = adw::Dialog::builder()
        .title(gettext("Vulnerabilities of {}").replace("{}", reference))
        .content_width(820)
        .content_height(700)
        .child(&toolbar)
        .build();
    dialog.present(Some(&ctx.window));
}

/// Save the list of the packages of an image, in CycloneDX or SPDX.
pub fn sbom(ctx: &Rc<Ctx>, reference: String) {
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    for (name, pattern) in [
        ("CycloneDX (JSON)", "*.cdx.json"),
        ("SPDX (JSON)", "*.spdx.json"),
    ] {
        let f = gtk::FileFilter::new();
        f.set_name(Some(name));
        f.add_pattern(pattern);
        filters.append(&f);
    }
    let base = reference
        .rsplit('/')
        .next()
        .unwrap_or("image")
        .replace(':', "-");
    let dialog = gtk::FileDialog::builder()
        .title(gettext("Export Software Bill of Materials"))
        .initial_name(format!("{base}.cdx.json"))
        .filters(&filters)
        .build();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let Ok(file) = dialog.save_future(Some(&ctx.window)).await else {
            return;
        };
        let Some(dest) = file.path() else { return };
        // The format follows the name: "….spdx.json" or anything else.
        let format = if dest.to_string_lossy().ends_with(".spdx.json") {
            "spdx-json"
        } else {
            "cyclonedx"
        };
        let c2 = ctx.clone();
        ctx.spawn_task(
            gettext("Cannot export the bill of materials"),
            &gettext("Listing the packages of {}").replace("{}", &reference),
            api::export_sbom(reference.clone(), format.into(), dest),
            move |_| c2.toast(&gettext("Bill of materials saved")),
        );
    });
}
