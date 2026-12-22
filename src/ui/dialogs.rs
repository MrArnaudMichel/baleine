//! Reusable dialogs: JSON viewer, text prompt, pull/push progress.

use super::Ctx;
use super::widgets;
use crate::api::{self, Progress};
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Show read-only text (inspect output) with a copy button.
pub fn show_text(ctx: &Rc<Ctx>, title: &str, text: &str) {
    let (sw, tv) = widgets::console();
    tv.set_wrap_mode(gtk::WrapMode::None);
    widgets::set_text(&tv, text);
    sw.set_margin_start(12);
    sw.set_margin_end(12);
    sw.set_margin_bottom(12);
    let header = adw::HeaderBar::new();
    let copy = widgets::icon_button("edit-copy-symbolic", &gettext("Copy"));
    header.pack_start(&copy);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&sw));
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(760)
        .content_height(620)
        .child(&toolbar)
        .build();
    let c = ctx.clone();
    let t = text.to_string();
    copy.connect_clicked(move |_| c.copy(&t));
    dialog.present(Some(&ctx.window));
}

/// Fetch inspect JSON and show it.
pub fn show_inspect<F>(ctx: &Rc<Ctx>, title: String, fut: F)
where
    F: std::future::Future<Output = anyhow::Result<String>> + Send + 'static,
{
    let c = ctx.clone();
    ctx.spawn(gettext("Cannot inspect"), fut, move |json| {
        show_text(&c, &title, &json)
    });
}

/// Ask for a single line of text. Returns None if cancelled.
pub async fn prompt(
    ctx: &Rc<Ctx>,
    heading: &str,
    body: &str,
    initial: &str,
    action: &str,
) -> Option<String> {
    let d = adw::AlertDialog::new(
        Some(heading),
        if body.is_empty() { None } else { Some(body) },
    );
    let entry = gtk::Entry::builder()
        .text(initial)
        .activates_default(true)
        .build();
    d.set_extra_child(Some(&entry));
    d.add_responses(&[("cancel", &gettext("Cancel")), ("ok", action)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    let e2 = entry.clone();
    d.connect_map(move |_| {
        e2.grab_focus();
    });
    let r = d.choose_future(Some(&ctx.window)).await;
    let text = entry.text().trim().to_string();
    (r == "ok" && !text.is_empty()).then_some(text)
}

/// Dialog showing aggregated layer progress for a pull or push.
pub struct ProgressDialog {
    pub dialog: adw::Dialog,
    bar: gtk::ProgressBar,
    status: gtk::Label,
    details: gtk::TextView,
    layers: std::cell::RefCell<BTreeMap<String, (i64, i64, String)>>,
    close: gtk::Button,
    header: adw::HeaderBar,
}

impl ProgressDialog {
    pub fn new(title: &str, subtitle: &str) -> Rc<Self> {
        let header = adw::HeaderBar::builder()
            .show_end_title_buttons(false)
            .build();
        let wt = adw::WindowTitle::new(title, subtitle);
        header.set_title_widget(Some(&wt));
        let close = gtk::Button::with_label(&gettext("Hide"));
        header.pack_end(&close);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_start(18);
        content.set_margin_end(18);
        content.set_margin_bottom(18);
        content.set_margin_top(6);
        let status = gtk::Label::new(Some(&gettext("Starting…")));
        status.set_xalign(0.0);
        status.set_wrap(true);
        let bar = gtk::ProgressBar::new();
        bar.set_show_text(true);
        let (sw, details) = widgets::console();
        sw.set_min_content_height(220);
        content.append(&status);
        content.append(&bar);
        content.append(&sw);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&content));
        let dialog = adw::Dialog::builder()
            .content_width(560)
            .child(&toolbar)
            .build();
        let d = dialog.clone();
        close.connect_clicked(move |_| {
            d.close();
        });
        Rc::new(Self {
            dialog,
            bar,
            status,
            details,
            layers: Default::default(),
            close,
            header,
        })
    }

    pub fn update(&self, p: &Progress) {
        match p {
            Progress::Status {
                id,
                status,
                current,
                total,
            } => {
                if let Some(id) = id.as_ref().filter(|i| i.len() >= 10 && !i.contains(':')) {
                    let mut layers = self.layers.borrow_mut();
                    let e = layers.entry(id.clone()).or_insert((0, 0, String::new()));
                    if *total > 0 {
                        e.0 = *current;
                        e.1 = *total;
                    }
                    if status.contains("complete")
                        || status.contains("Already exists")
                        || status == "Pushed"
                    {
                        e.0 = e.1.max(1);
                        e.1 = e.1.max(1);
                    }
                    e.2 = status.clone();
                    let (cur, tot): (i64, i64) =
                        layers.values().fold((0, 0), |a, v| (a.0 + v.0, a.1 + v.1));
                    let done = layers.values().filter(|v| v.1 > 0 && v.0 >= v.1).count();
                    if tot > 0 {
                        self.bar
                            .set_fraction((cur as f64 / tot as f64).clamp(0.0, 1.0));
                        self.bar.set_text(Some(&format!(
                            "{} / {} — {}/{} {}",
                            crate::format::bytes(cur),
                            crate::format::bytes(tot),
                            done,
                            layers.len(),
                            gettext("layers")
                        )));
                    }
                    self.status
                        .set_text(&format!("{}: {}", crate::format::short_id(id), status));
                } else {
                    self.status.set_text(status);
                    if *total > 0 {
                        self.bar
                            .set_fraction((*current as f64 / *total as f64).clamp(0.0, 1.0));
                    } else {
                        self.bar.pulse();
                    }
                    widgets::append_text(&self.details, &format!("{status}\n"));
                }
            }
            Progress::Error(e) => {
                self.status.set_text(&format!("{}: {e}", gettext("Error")));
                self.status.add_css_class("error");
                widgets::append_text(&self.details, &format!("ERROR: {e}\n"));
                self.close.set_label(&gettext("Close"));
            }
            Progress::Done => {
                self.bar.set_fraction(1.0);
                self.status.set_text(&gettext("Completed"));
                self.status.add_css_class("success");
                self.close.set_label(&gettext("Close"));
            }
        }
    }
}

/// Follow a pull or push: progress dialog (which can be hidden, the operation
/// goes on in the operations popover) and a task that can be cancelled.
/// Resolves to true on success.
async fn follow(
    ctx: &Rc<Ctx>,
    title: &str,
    reference: &str,
    rx: async_channel::Receiver<Progress>,
) -> bool {
    let pd = ProgressDialog::new(title, reference);
    let cancel = gtk::Button::with_label(&gettext("Cancel"));
    pd.header.pack_start(&cancel);
    pd.dialog.present(Some(&ctx.window));
    let task = {
        let rx = rx.clone();
        let d = pd.dialog.clone();
        ctx.tasks.start(
            &format!("{title}: {reference}"),
            Some(Box::new(move || {
                // Ends recv() below and makes the producer's next send fail,
                // which closes the engine request.
                rx.close();
                d.close();
            })),
        )
    };
    let t = Rc::downgrade(&task);
    cancel.connect_clicked(move |_| {
        if let Some(t) = t.upgrade() {
            t.cancel();
        }
    });
    let mut ok = false;
    while let Ok(p) = rx.recv().await {
        pd.update(&p);
        task.set_status(&pd.status.text());
        task.set_fraction(Some(pd.bar.fraction()));
        match p {
            Progress::Done => {
                ok = true;
                break;
            }
            Progress::Error(_) => break,
            _ => {}
        }
    }
    task.finish();
    cancel.set_visible(false);
    if ok {
        // Close automatically after a success.
        let d = pd.dialog.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || {
            d.close();
        });
    }
    ok
}

/// Pull an image with a progress dialog. `on_done` runs on success.
pub fn pull(ctx: &Rc<Ctx>, reference: String, on_done: Option<Box<dyn Fn()>>) {
    let reference = if reference.contains(':') || reference.contains('@') {
        reference
    } else {
        format!("{reference}:latest")
    };
    let rx = api::pull_image(reference.clone());
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        if follow(&ctx, &gettext("Pulling Image"), &reference, rx).await {
            ctx.toast(&gettext("Pulled {}").replace("{}", &reference));
            ctx.schedule_refresh();
            if let Some(f) = on_done {
                f();
            }
        }
    });
}

pub fn push(ctx: &Rc<Ctx>, reference: String) {
    let rx = api::push_image(reference.clone());
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        if follow(&ctx, &gettext("Pushing Image"), &reference, rx).await {
            ctx.toast(&gettext("Pushed {}").replace("{}", &reference));
        }
    });
}

/// Ask for an image reference and pull it.
pub fn pull_prompt(ctx: &Rc<Ctx>) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        if let Some(r) = prompt(
            &ctx,
            &gettext("Pull an Image"),
            &gettext(
                "Enter an image reference, for example “nginx:latest” or “ghcr.io/owner/app:1.0”.",
            ),
            "",
            &gettext("Pull"),
        )
        .await
        {
            pull(&ctx, r, None);
        }
    });
}
