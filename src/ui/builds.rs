//! Builds: build images from a folder, live output, history, build cache.

use super::{Ctx, widgets};
use crate::api::{self, BuildEvent};
use crate::config::BuildRecord;
use crate::format;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

pub struct BuildsPage {
    pub page: adw::NavigationPage,
    ctx: Rc<Ctx>,
    list: gtk::ListBox,
    stack: gtk::Stack,
}

fn log_dir() -> PathBuf {
    glib::user_cache_dir().join("baleine").join("builds")
}

fn log_path(ts: i64) -> PathBuf {
    log_dir().join(format!("{ts}.log"))
}

impl BuildsPage {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let (page, toolbar, header) = widgets::nav_page(&gettext("Builds"), "builds");
        let build = widgets::labeled_button("build-symbolic", &gettext("_Build"));
        build.add_css_class("suggested-action");
        header.pack_start(&build);
        let clean = widgets::icon_button("edit-clear-all-symbolic", &gettext("Clean build cache"));
        header.pack_end(&clean);
        let clear_hist =
            widgets::icon_button("document-revert-symbolic", &gettext("Clear history"));
        header.pack_end(&clear_hist);

        let list = widgets::boxed_list();
        let body = widgets::vbox(12);
        let h = widgets::heading(&gettext("Build history"));
        body.append(&h);
        body.append(&list);

        let empty = widgets::status_page(
            "build-symbolic",
            &gettext("No Builds Yet"),
            &gettext(
                "Build an image from a folder containing a Dockerfile. Builds started here appear in this history.",
            ),
        );
        let b = widgets::pill_button(&gettext("Build an Image"), true);
        empty.set_child(Some(&b));
        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&widgets::page_body(&body), Some("list"));
        toolbar.set_content(Some(&stack));

        widgets::narrow_header(&ctx, &header, &[]);
        let this = Rc::new(Self {
            page,
            ctx: ctx.clone(),
            list,
            stack,
        });
        for btn in [&build, &b] {
            let w = Rc::downgrade(&this);
            btn.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.open_dialog(None);
                }
            });
        }
        let c = ctx.clone();
        clean.connect_clicked(move |_| {
            let ctx = c.clone();
            glib::spawn_future_local(async move {
                if ctx
                    .confirm(
                        &gettext("Clean Build Cache?"),
                        &gettext(
                            "Cached build layers will be deleted. The next builds will be slower.",
                        ),
                        &gettext("Clean"),
                        true,
                    )
                    .await
                {
                    let c2 = ctx.clone();
                    ctx.spawn(
                        gettext("Cannot clean build cache"),
                        api::prune_build_cache(),
                        move |n| {
                            c2.toast(&gettext("{} reclaimed").replace("{}", &format::bytes(n)));
                        },
                    );
                }
            });
        });
        let w = Rc::downgrade(&this);
        clear_hist.connect_clicked(move |_| {
            crate::config::update(|s| s.build_history.clear());
            let _ = std::fs::remove_dir_all(log_dir());
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
        let w = Rc::downgrade(&this);
        this.page.connect_shown(move |_| {
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
        this
    }

    fn rebuild(self: &Rc<Self>) {
        widgets::clear_list(&self.list);
        let history = crate::config::get().build_history;
        if history.is_empty() {
            self.stack.set_visible_child_name("empty");
            return;
        }
        self.stack.set_visible_child_name("list");
        for rec in history.iter().rev() {
            let title = if rec.tag.is_empty() {
                gettext("(untagged)")
            } else {
                rec.tag.clone()
            };
            let row = widgets::plain_row(
                &title,
                &format!(
                    "{}  ·  {}  ·  {}",
                    rec.context,
                    format::ago(rec.timestamp),
                    format::duration(rec.duration_secs)
                ),
            );
            row.add_prefix(&gtk::Image::from_icon_name(if rec.success {
                "object-select-symbolic"
            } else {
                "dialog-error-symbolic"
            }));
            row.add_suffix(&widgets::chip(
                &if rec.success {
                    gettext("Completed")
                } else {
                    gettext("Failed")
                },
                Some(if rec.success {
                    "chip-success"
                } else {
                    "chip-warning"
                }),
            ));
            let again = widgets::icon_button("view-refresh-symbolic", &gettext("Build again"));
            let w = Rc::downgrade(self);
            let r = rec.clone();
            again.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.open_dialog(Some(r.clone()));
                }
            });
            row.add_suffix(&again);
            if log_path(rec.timestamp).exists() {
                row.set_activatable(true);
                row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                let ctx = self.ctx.clone();
                let r = rec.clone();
                row.connect_activated(move |_| {
                    let text = std::fs::read_to_string(log_path(r.timestamp)).unwrap_or_default();
                    super::dialogs::show_text(
                        &ctx,
                        &gettext("Build log — {}").replace("{}", &r.tag),
                        &text,
                    );
                });
            }
            self.list.append(&row);
        }
    }

    fn open_dialog(self: &Rc<Self>, prefill: Option<BuildRecord>) {
        let prefill = prefill.unwrap_or_default();
        let page = adw::PreferencesPage::new();
        let g = adw::PreferencesGroup::builder()
            .description(gettext("The folder is sent to the engine as the build context. Files listed in .dockerignore are skipped."))
            .build();
        let context_row = adw::ActionRow::builder()
            .title(gettext("Build context"))
            .subtitle(if prefill.context.is_empty() {
                gettext("No folder selected")
            } else {
                prefill.context.clone()
            })
            .build();
        context_row.set_use_markup(false);
        let choose = gtk::Button::with_label(&gettext("Choose…"));
        choose.set_valign(gtk::Align::Center);
        context_row.add_suffix(&choose);
        let dockerfile = adw::EntryRow::builder()
            .title(gettext("Dockerfile"))
            .text(&prefill.dockerfile)
            .build();
        let tag = adw::EntryRow::builder()
            .title(gettext("Image tag (e.g. myapp:latest)"))
            .text(&prefill.tag)
            .build();
        let args = adw::EntryRow::builder()
            .title(gettext("Build arguments (KEY=value, comma separated)"))
            .build();
        let no_cache = adw::SwitchRow::builder()
            .title(gettext("Do not use cache"))
            .build();
        let pull = adw::SwitchRow::builder()
            .title(gettext("Always pull base images"))
            .build();
        for w in [
            context_row.upcast_ref::<gtk::Widget>(),
            dockerfile.upcast_ref(),
            tag.upcast_ref(),
            args.upcast_ref(),
            no_cache.upcast_ref(),
            pull.upcast_ref(),
        ] {
            g.add(w);
        }
        page.add(&g);
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        let cancel = gtk::Button::with_label(&gettext("Cancel"));
        let ok = gtk::Button::with_label(&gettext("Build"));
        ok.add_css_class("suggested-action");
        ok.set_sensitive(!prefill.context.is_empty());
        header.pack_start(&cancel);
        header.pack_end(&ok);
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);
        tv.set_content(Some(&page));
        let dialog = adw::Dialog::builder()
            .title(gettext("Build an Image"))
            .content_width(560)
            .content_height(520)
            .child(&tv)
            .build();
        let context = Rc::new(std::cell::RefCell::new(prefill.context.clone()));

        let d = dialog.clone();
        cancel.connect_clicked(move |_| {
            d.close();
        });
        let window = self.ctx.window.clone();
        let c2 = context.clone();
        let row2 = context_row.clone();
        let ok2 = ok.clone();
        let tag2 = tag.clone();
        choose.connect_clicked(move |_| {
            let window = window.clone();
            let c2 = c2.clone();
            let row2 = row2.clone();
            let ok2 = ok2.clone();
            let tag2 = tag2.clone();
            glib::spawn_future_local(async move {
                let fd = gtk::FileDialog::builder()
                    .title(gettext("Choose the Build Context"))
                    .build();
                if let Ok(f) = fd.select_folder_future(Some(&window)).await
                    && let Some(p) = f.path()
                {
                    let s = p.to_string_lossy().to_string();
                    row2.set_subtitle(&s);
                    if tag2.text().is_empty()
                        && let Some(name) = p.file_name()
                    {
                        let n: String = name
                            .to_string_lossy()
                            .to_lowercase()
                            .chars()
                            .map(|c| {
                                if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                                    c
                                } else {
                                    '-'
                                }
                            })
                            .collect();
                        tag2.set_text(&format!("{n}:latest"));
                    }
                    *c2.borrow_mut() = s;
                    ok2.set_sensitive(true);
                }
            });
        });
        let w = Rc::downgrade(self);
        let d = dialog.clone();
        ok.connect_clicked(move |_| {
            let Some(w) = w.upgrade() else { return };
            let mut build_args = HashMap::new();
            for pair in args.text().split(',') {
                if let Some((k, v)) = pair.split_once('=')
                    && !k.trim().is_empty()
                {
                    build_args.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            let df = dockerfile.text().trim().to_string();
            w.start_build(
                context.borrow().clone(),
                if df.is_empty() {
                    "Dockerfile".into()
                } else {
                    df
                },
                tag.text().trim().to_string(),
                build_args,
                no_cache.is_active(),
                pull.is_active(),
            );
            d.close();
        });
        dialog.present(Some(&self.ctx.window));
    }

    fn start_build(
        self: &Rc<Self>,
        context: String,
        dockerfile: String,
        tag: String,
        args: HashMap<String, String>,
        no_cache: bool,
        pull: bool,
    ) {
        let (page, toolbar, header) =
            widgets::nav_page(&gettext("Build — {}").replace("{}", &tag), "build-run");
        let wt = adw::WindowTitle::new(&gettext("Building…"), &tag);
        header.set_title_widget(Some(&wt));
        let spinner = adw::Spinner::new();
        header.pack_end(&spinner);
        let (sw, tv) = widgets::console();
        sw.set_margin_start(12);
        sw.set_margin_end(12);
        sw.set_margin_bottom(12);
        sw.set_margin_top(6);
        toolbar.set_content(Some(&sw));
        let banner = adw::Banner::new("");
        toolbar.add_top_bar(&banner);
        self.ctx.push(&page);

        let started = std::time::Instant::now();
        let ts = crate::format::now();
        let rx = api::build_image(
            PathBuf::from(&context),
            dockerfile.clone(),
            tag.clone(),
            args,
            no_cache,
            pull,
        );
        let cancelled = Rc::new(std::cell::Cell::new(false));
        let task = {
            let rx = rx.clone();
            let cancelled = cancelled.clone();
            self.ctx.tasks.start(
                &gettext("Building {}").replace("{}", &tag),
                Some(Box::new(move || {
                    // Closing the stream closes the request: the engine stops the build.
                    cancelled.set(true);
                    rx.close();
                })),
            )
        };
        let stop = widgets::labeled_button("process-stop-symbolic", &gettext("Cancel"));
        header.pack_start(&stop);
        let t = Rc::downgrade(&task);
        stop.connect_clicked(move |_| {
            if let Some(t) = t.upgrade() {
                t.cancel();
            }
        });
        let ctx = self.ctx.clone();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut log = String::new();
            let mut success = false;
            while let Ok(ev) = rx.recv().await {
                match ev {
                    BuildEvent::Line(l) => {
                        let clean = format::ansi::strip(&l);
                        if let Some(step) = clean.lines().rev().find(|l| {
                            l.trim_start().starts_with("STEP")
                                || l.trim_start().starts_with("Step")
                                || l.trim_start().starts_with('#')
                        }) {
                            task.set_status(step.trim());
                        }
                        task.set_fraction(None);
                        log.push_str(&clean);
                        widgets::append_text(&tv, &clean);
                    }
                    BuildEvent::Error(e) => {
                        let msg = format!("\nERROR: {e}\n");
                        log.push_str(&msg);
                        widgets::append_text(&tv, &msg);
                        banner.set_title(&gettext("Build failed: {}").replace("{}", &e));
                        banner.set_revealed(true);
                        wt.set_title(&gettext("Build Failed"));
                        break;
                    }
                    BuildEvent::Done(id) => {
                        success = true;
                        let msg = format!(
                            "\n{}\n",
                            gettext("Successfully built {}")
                                .replace("{}", &id.unwrap_or_else(|| tag.clone()))
                        );
                        log.push_str(&msg);
                        widgets::append_text(&tv, &msg);
                        wt.set_title(&gettext("Build Completed"));
                        break;
                    }
                }
            }
            task.finish();
            stop.set_visible(false);
            if cancelled.get() {
                let msg = format!("\n{}\n", gettext("Build cancelled"));
                log.push_str(&msg);
                widgets::append_text(&tv, &msg);
                wt.set_title(&gettext("Build Cancelled"));
            }
            spinner.set_visible(false);
            let duration = started.elapsed().as_secs();
            let _ = std::fs::create_dir_all(log_dir());
            let _ = std::fs::write(log_path(ts), &log);
            crate::config::update(|s| {
                s.build_history.push(BuildRecord {
                    tag: tag.clone(),
                    context: context.clone(),
                    dockerfile: dockerfile.clone(),
                    timestamp: ts,
                    success,
                    duration_secs: duration,
                });
                let n = s.build_history.len();
                if n > 50 {
                    s.build_history.drain(..n - 50);
                }
            });
            if success {
                ctx.toast(&gettext("Image {} built").replace("{}", &tag));
            }
            ctx.schedule_refresh();
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
    }
}
