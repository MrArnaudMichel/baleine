//! Secrets and configs of the engine, on the engine page.

use super::{Ctx, dialogs, widgets};
use crate::api::{self, SecretItem, SecretKind};
use crate::format;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;

pub struct SecretsGroup {
    pub group: adw::PreferencesGroup,
    ctx: Rc<Ctx>,
    kind: SecretKind,
    rows: RefCell<Vec<gtk::Widget>>,
}

impl SecretsGroup {
    pub fn new(ctx: Rc<Ctx>, kind: SecretKind) -> Rc<Self> {
        let group = match kind {
            SecretKind::Secret => adw::PreferencesGroup::builder()
                .title(gettext("Secrets"))
                .description(gettext(
                    "Passwords and keys given to containers as files, without storing them in images. The engine never shows them again.",
                ))
                .build(),
            SecretKind::Config => adw::PreferencesGroup::builder()
                .title(gettext("Configs"))
                .description(gettext("Configuration files shared with Swarm services."))
                .build(),
        };
        let add = widgets::icon_button(
            "list-add-symbolic",
            &match kind {
                SecretKind::Secret => gettext("Add secret"),
                SecretKind::Config => gettext("Add config"),
            },
        );
        group.set_header_suffix(Some(&add));
        group.set_visible(false);
        let this = Rc::new(Self {
            group,
            ctx,
            kind,
            rows: RefCell::new(Vec::new()),
        });
        let w = Rc::downgrade(&this);
        add.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.add();
            }
        });
        this
    }

    /// Show the group if the engine supports it, with its items.
    pub fn refresh(self: &Rc<Self>, supported: bool) {
        self.group.set_visible(supported);
        if !supported {
            return;
        }
        let w = Rc::downgrade(self);
        self.ctx.spawn(
            match self.kind {
                SecretKind::Secret => gettext("Cannot list secrets"),
                SecretKind::Config => gettext("Cannot list configs"),
            },
            api::list_secrets(self.kind),
            move |items| {
                if let Some(w) = w.upgrade() {
                    w.show(items);
                }
            },
        );
    }

    fn show(self: &Rc<Self>, items: Vec<SecretItem>) {
        for r in self.rows.borrow_mut().drain(..) {
            self.group.remove(&r);
        }
        let mut rows: Vec<gtk::Widget> = Vec::new();
        if items.is_empty() {
            let empty = adw::ActionRow::builder()
                .title(match self.kind {
                    SecretKind::Secret => gettext("No secrets"),
                    SecretKind::Config => gettext("No configs"),
                })
                .build();
            empty.add_css_class("dim-label");
            rows.push(empty.upcast());
        }
        for item in items {
            let row = widgets::plain_row(
                &item.name,
                &gettext("Created {}").replace("{}", &format::ago(item.created)),
            );
            row.add_prefix(&gtk::Image::from_icon_name(match item.kind {
                SecretKind::Secret => "dialog-password-symbolic",
                SecretKind::Config => "text-x-generic-symbolic",
            }));
            if item.kind == SecretKind::Config {
                let view = widgets::icon_button("edit-find-symbolic", &gettext("Show content"));
                view.add_css_class("flat");
                let ctx = self.ctx.clone();
                let (id, name) = (item.id.clone(), item.name.clone());
                view.connect_clicked(move |_| {
                    let c2 = ctx.clone();
                    let name = name.clone();
                    ctx.spawn(
                        gettext("Cannot read the config"),
                        api::config_content(id.clone()),
                        move |text| dialogs::show_text(&c2, &name, &text),
                    );
                });
                row.add_suffix(&view);
            }
            let delete = widgets::icon_button("user-trash-symbolic", &gettext("Delete"));
            delete.add_css_class("flat");
            let w = Rc::downgrade(self);
            delete.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.delete(item.clone());
                }
            });
            row.add_suffix(&delete);
            rows.push(row.upcast());
        }
        for r in &rows {
            self.group.add(r);
        }
        *self.rows.borrow_mut() = rows;
    }

    fn delete(self: &Rc<Self>, item: SecretItem) {
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(w) = w.upgrade() else { return };
            let body = gettext("Containers or services using “{}” must be removed first.")
                .replace("{}", &item.name);
            if !w
                .ctx
                .confirm(&gettext("Delete?"), &body, &gettext("Delete"), true)
                .await
            {
                return;
            }
            let w2 = Rc::downgrade(&w);
            w.ctx.spawn(
                gettext("Cannot delete"),
                api::remove_secret(item.kind, item.id.clone()),
                move |_| {
                    if let Some(w) = w2.upgrade() {
                        w.refresh(true);
                    }
                },
            );
        });
    }

    fn add(self: &Rc<Self>) {
        let secret = self.kind == SecretKind::Secret;
        let name = adw::EntryRow::builder().title(gettext("Name")).build();
        let value_row: gtk::Widget;
        let get_value: Rc<dyn Fn() -> String>;
        let list = widgets::boxed_list();
        list.append(&name);
        let body = widgets::vbox(12);
        body.append(&list);
        if secret {
            let value = adw::PasswordEntryRow::builder()
                .title(gettext("Value"))
                .build();
            list.append(&value);
            value_row = value.clone().upcast();
            get_value = Rc::new(move || value.text().to_string());
        } else {
            let (sw, view) = widgets::console();
            view.set_editable(true);
            view.set_cursor_visible(true);
            sw.set_min_content_height(220);
            body.append(&sw);
            value_row = view.clone().upcast();
            get_value = Rc::new(move || {
                let b = view.buffer();
                b.text(&b.start_iter(), &b.end_iter(), false).to_string()
            });
        }
        let from_file = gtk::Button::with_label(&gettext("Load From File…"));
        from_file.set_halign(gtk::Align::Start);
        from_file.add_css_class("flat");
        body.append(&from_file);
        let loaded: Rc<RefCell<Option<Vec<u8>>>> = Default::default();
        let cancel = gtk::Button::with_label(&gettext("Cancel"));
        let create = gtk::Button::with_label(&gettext("Create"));
        create.add_css_class("suggested-action");
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header.pack_start(&cancel);
        header.pack_end(&create);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&widgets::page_body(&body)));
        let dialog = adw::Dialog::builder()
            .title(if secret {
                gettext("New Secret")
            } else {
                gettext("New Config")
            })
            .content_width(520)
            .child(&toolbar)
            .build();
        let d = dialog.clone();
        cancel.connect_clicked(move |_| {
            d.close();
        });
        let (l, n, v, ctx) = (
            loaded.clone(),
            name.clone(),
            value_row.clone(),
            self.ctx.clone(),
        );
        from_file.connect_clicked(move |b| {
            let file_dialog = gtk::FileDialog::new();
            let (l, n, v, b, ctx) = (l.clone(), n.clone(), v.clone(), b.clone(), ctx.clone());
            glib::spawn_future_local(async move {
                let Ok(f) = file_dialog.open_future(Some(&ctx.window)).await else {
                    return;
                };
                let Some(path) = f.path() else { return };
                match std::fs::read(&path) {
                    Ok(data) => {
                        let file_name = path
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if n.text().is_empty() {
                            n.set_text(&file_name);
                        }
                        b.set_label(&gettext("Loaded {}").replace("{}", &file_name));
                        v.set_sensitive(false);
                        *l.borrow_mut() = Some(data);
                    }
                    Err(e) => ctx.error(&gettext("Cannot read the file"), &e.into()),
                }
            });
        });
        let w = Rc::downgrade(self);
        let d = dialog.clone();
        create.connect_clicked(move |_| {
            let Some(w) = w.upgrade() else { return };
            let n = name.text().trim().to_string();
            if n.is_empty() {
                name.add_css_class("error");
                return;
            }
            let data = loaded
                .borrow()
                .clone()
                .unwrap_or_else(|| get_value().into_bytes());
            let w2 = Rc::downgrade(&w);
            let d = d.clone();
            w.ctx.spawn(
                gettext("Cannot create"),
                api::create_secret(w.kind, n, data),
                move |_| {
                    d.close();
                    if let Some(w) = w2.upgrade() {
                        w.refresh(true);
                    }
                },
            );
        });
        dialog.present(Some(&self.ctx.window));
    }
}
