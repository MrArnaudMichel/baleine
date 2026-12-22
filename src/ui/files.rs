//! Container file browser: navigate, preview, download, upload, delete.

use super::{Ctx, dialogs, widgets};
use crate::api::{self, FileEntry};
use crate::format;
use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

pub struct FilesView {
    pub widget: gtk::Box,
    ctx: Rc<Ctx>,
    id: String,
    path: RefCell<String>,
    path_entry: gtk::Entry,
    list: gtk::ListBox,
    stack: gtk::Stack,
    error: adw::StatusPage,
    loaded: std::cell::Cell<bool>,
    /// Folder of the "home" button.
    root: RefCell<String>,
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn parent(path: &str) -> String {
    let p = path.trim_end_matches('/');
    match p.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => p[..i].to_string(),
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl FilesView {
    pub fn new(ctx: Rc<Ctx>, id: &str) -> Rc<Self> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 8);
        widget.set_margin_start(12);
        widget.set_margin_end(12);
        widget.set_margin_top(6);

        let bar = widgets::hbox(6);
        let up = widgets::icon_button("go-up-symbolic", &gettext("Parent folder"));
        let home = widgets::icon_button("go-home-symbolic", &gettext("Top folder"));
        let path_entry = gtk::Entry::builder().text("/").hexpand(true).build();
        path_entry.add_css_class("monospace");
        let refresh = widgets::icon_button("view-refresh-symbolic", &gettext("Reload"));
        let mkdir = widgets::icon_button("folder-new-symbolic", &gettext("New folder…"));
        let upload_menu = gio::Menu::new();
        upload_menu.append(Some(&gettext("Upload Files…")), Some("fb.upload-files"));
        upload_menu.append(Some(&gettext("Upload a Folder…")), Some("fb.upload-folder"));
        let upload = gtk::MenuButton::builder()
            .icon_name("document-send-symbolic")
            .menu_model(&upload_menu)
            .tooltip_text(gettext("Upload here (or drop files on the list)"))
            .css_classes(["flat"])
            .build();
        widgets::a11y_from_tooltip(&upload);
        bar.append(&up);
        bar.append(&home);
        bar.append(&path_entry);
        bar.append(&refresh);
        bar.append(&mkdir);
        bar.append(&upload);

        let list = widgets::boxed_list();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.set_margin_bottom(12);
        body.append(&list);
        let scroller = gtk::ScrolledWindow::builder()
            .child(&body)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let error = widgets::status_page(
            "dialog-warning-symbolic",
            &gettext("Cannot Read Folder"),
            "",
        );
        let retry = widgets::pill_button(&gettext("Try Again"), false);
        retry.set_halign(gtk::Align::Center);
        error.set_child(Some(&retry));
        let stack = gtk::Stack::new();
        stack.add_named(&scroller, Some("list"));
        let drop_target = gtk::DropTarget::new(
            gtk::gdk::FileList::static_type(),
            gtk::gdk::DragAction::COPY,
        );
        scroller.add_controller(drop_target.clone());
        stack.add_named(&widgets::spinner_page(), Some("loading"));
        stack.add_named(&error, Some("error"));
        widget.append(&bar);
        widget.append(&stack);

        let this = Rc::new(Self {
            widget,
            ctx,
            id: id.to_string(),
            path: RefCell::new("/".into()),
            path_entry,
            list,
            stack,
            error,
            loaded: std::cell::Cell::new(false),
            root: RefCell::new("/".into()),
        });
        let w = Rc::downgrade(&this);
        up.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let p = parent(&w.path.borrow());
                w.navigate(p);
            }
        });
        let w = Rc::downgrade(&this);
        home.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let root = w.root.borrow().clone();
                w.navigate(root);
            }
        });
        let w = Rc::downgrade(&this);
        this.path_entry.connect_activate(move |e| {
            if let Some(w) = w.upgrade() {
                w.navigate(e.text().to_string());
            }
        });
        let w = Rc::downgrade(&this);
        refresh.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.reload();
            }
        });
        let w = Rc::downgrade(&this);
        mkdir.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.mkdir();
            }
        });
        let group = gio::SimpleActionGroup::new();
        let w = Rc::downgrade(&this);
        widgets::add_action(&group, "upload-files", move || {
            if let Some(w) = w.upgrade() {
                w.pick_upload(false);
            }
        });
        let w = Rc::downgrade(&this);
        widgets::add_action(&group, "upload-folder", move || {
            if let Some(w) = w.upgrade() {
                w.pick_upload(true);
            }
        });
        this.widget.insert_action_group("fb", Some(&group));
        let w = Rc::downgrade(&this);
        drop_target.connect_drop(move |_, value, _, _| {
            let (Some(w), Ok(files)) = (w.upgrade(), value.get::<gtk::gdk::FileList>()) else {
                return false;
            };
            let paths: Vec<_> = files.files().iter().filter_map(|f| f.path()).collect();
            if paths.is_empty() {
                return false;
            }
            w.upload(paths);
            true
        });
        let w = Rc::downgrade(&this);
        retry.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.reload();
            }
        });
        this
    }

    /// Start in `root`, and go back to it with the "home" button.
    pub fn set_root(self: &Rc<Self>, root: &str) {
        *self.root.borrow_mut() = root.to_string();
        self.navigate(root.to_string());
    }

    pub fn ensure(self: &Rc<Self>) {
        if !self.loaded.get() {
            self.reload();
        }
    }

    pub fn navigate(self: &Rc<Self>, path: String) {
        let path = if path.is_empty() {
            "/".to_string()
        } else {
            path
        };
        *self.path.borrow_mut() = path;
        self.reload();
    }

    pub fn reload(self: &Rc<Self>) {
        self.loaded.set(true);
        let path = self.path.borrow().clone();
        self.path_entry.set_text(&path);
        self.stack.set_visible_child_name("loading");
        let w = Rc::downgrade(self);
        let id = self.id.clone();
        glib::spawn_future_local(async move {
            let r = crate::runtime::run(api::list_dir(id, path)).await;
            let Some(w) = w.upgrade() else { return };
            match r {
                Ok(entries) => w.show(entries),
                Err(e) => {
                    w.error.set_description(Some(&format::esc(&format!(
                        "{e:#}\n\n{}",
                        gettext("The container must be running and provide the “ls” command.")
                    ))));
                    w.stack.set_visible_child_name("error");
                }
            }
        });
    }

    fn show(self: &Rc<Self>, entries: Vec<FileEntry>) {
        widgets::clear_list(&self.list);
        self.stack.set_visible_child_name("list");
        if entries.is_empty() {
            self.list
                .append(&widgets::placeholder_row(&gettext("Empty folder")));
            return;
        }
        let dir = self.path.borrow().clone();
        for e in entries {
            let full = join(&dir, &e.name);
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(&e.name)
                .subtitle(format!(
                    "{}  ·  {}{}",
                    e.mode,
                    e.modified,
                    if e.is_dir {
                        String::new()
                    } else {
                        format!("  ·  {}", format::bytes(e.size))
                    }
                ))
                .build();
            let icon = if e.is_dir {
                "folder-symbolic"
            } else if e.is_link {
                "insert-link-symbolic"
            } else {
                "text-x-generic-symbolic"
            };
            row.add_prefix(&gtk::Image::from_icon_name(icon));

            let group = gio::SimpleActionGroup::new();
            let menu = gio::Menu::new();
            if !e.is_dir {
                menu.append(Some(&gettext("Open")), Some("f.view"));
                menu.append(Some(&gettext("Edit")), Some("f.edit"));
                let w = Rc::downgrade(self);
                let p = full.clone();
                widgets::add_action(&group, "view", move || {
                    if let Some(w) = w.upgrade() {
                        w.preview(p.clone());
                    }
                });
                let w = Rc::downgrade(self);
                let p = full.clone();
                widgets::add_action(&group, "edit", move || {
                    if let Some(w) = w.upgrade() {
                        w.edit(p.clone());
                    }
                });
            } else {
                menu.append(Some(&gettext("Download Folder…")), Some("f.download"));
                let w = Rc::downgrade(self);
                let p = full.clone();
                widgets::add_action(&group, "download", move || {
                    if let Some(w) = w.upgrade() {
                        w.download_folder(p.clone());
                    }
                });
            }
            menu.append(
                Some(&if e.is_dir {
                    gettext("Save as Archive…")
                } else {
                    gettext("Save As…")
                }),
                Some("f.save"),
            );
            menu.append(Some(&gettext("Copy Path")), Some("f.copy"));
            menu.append(Some(&gettext("Delete")), Some("f.delete"));
            let w = Rc::downgrade(self);
            let p = full.clone();
            let is_dir = e.is_dir;
            widgets::add_action(&group, "save", move || {
                if let Some(w) = w.upgrade() {
                    w.save(p.clone(), is_dir);
                }
            });
            let ctx = self.ctx.clone();
            let p = full.clone();
            widgets::add_action(&group, "copy", move || ctx.copy(&p));
            let w = Rc::downgrade(self);
            let p = full.clone();
            widgets::add_action(&group, "delete", move || {
                if let Some(w) = w.upgrade() {
                    w.delete(p.clone());
                }
            });
            row.insert_action_group("f", Some(&group));
            row.add_suffix(&widgets::menu_button(&menu, &gettext("File actions")));

            if e.is_dir || e.is_link {
                row.set_activatable(true);
                if e.is_dir {
                    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                }
                let w = Rc::downgrade(self);
                let p = full.clone();
                let is_link = e.is_link;
                row.connect_activated(move |_| {
                    if let Some(w) = w.upgrade() {
                        if is_link {
                            // Links may point to folders or files: try as a folder.
                            w.navigate(p.clone());
                        } else {
                            w.navigate(p.clone());
                        }
                    }
                });
            } else {
                row.set_activatable(true);
                let w = Rc::downgrade(self);
                let p = full.clone();
                row.connect_activated(move |_| {
                    if let Some(w) = w.upgrade() {
                        w.preview(p.clone());
                    }
                });
            }
            self.list.append(&row);
        }
    }

    fn preview(self: &Rc<Self>, path: String) {
        let ctx = self.ctx.clone();
        let id = self.id.clone();
        let p2 = path.clone();
        self.ctx.spawn(
            gettext("Cannot open file"),
            async move {
                let tar = api::download_path(id, p2).await?;
                api::first_file_from_tar(&tar)
            },
            move |data: Vec<u8>| {
                const LIMIT: usize = 2 * 1024 * 1024;
                if data.len() > LIMIT {
                    ctx.toast(&gettext("File too large to preview; use “Save As…”"));
                    return;
                }
                if data.iter().take(8000).any(|b| *b == 0) {
                    ctx.toast(&gettext("Binary file; use “Save As…”"));
                    return;
                }
                dialogs::show_text(&ctx, &path, &String::from_utf8_lossy(&data));
            },
        );
    }

    fn save(self: &Rc<Self>, path: String, is_dir: bool) {
        let name = path.rsplit('/').next().unwrap_or("file").to_string();
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Save From Container"))
            .initial_name(if is_dir { format!("{name}.tar") } else { name })
            .build();
        let ctx = self.ctx.clone();
        let id = self.id.clone();
        glib::spawn_future_local(async move {
            let Ok(file) = dialog.save_future(Some(&ctx.window)).await else {
                return;
            };
            let Some(dest) = file.path() else { return };
            let ctx2 = ctx.clone();
            ctx.spawn(
                gettext("Cannot save file"),
                async move {
                    let tar = api::download_path(id, path).await?;
                    let data = if is_dir {
                        tar
                    } else {
                        api::first_file_from_tar(&tar)?
                    };
                    std::fs::write(&dest, data)?;
                    Ok(())
                },
                move |_| ctx2.toast(&gettext("Saved")),
            );
        });
    }

    fn delete(self: &Rc<Self>, path: String) {
        let w = Rc::downgrade(self);
        let ctx = self.ctx.clone();
        let id = self.id.clone();
        glib::spawn_future_local(async move {
            if !ctx
                .confirm(
                    &gettext("Delete From Container?"),
                    &gettext("“{}” will be permanently deleted inside the container.")
                        .replace("{}", &path),
                    &gettext("Delete"),
                    true,
                )
                .await
            {
                return;
            }
            ctx.spawn(
                gettext("Cannot delete"),
                async move {
                    let (_, err) =
                        api::exec_capture(id, vec!["rm".into(), "-rf".into(), "--".into(), path])
                            .await?;
                    if !err.trim().is_empty() {
                        anyhow::bail!(err.trim().to_string());
                    }
                    Ok(())
                },
                move |_| {
                    if let Some(w) = w.upgrade() {
                        w.reload();
                    }
                },
            );
        });
    }

    fn mkdir(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        let ctx = self.ctx.clone();
        let id = self.id.clone();
        let dir = self.path.borrow().clone();
        glib::spawn_future_local(async move {
            let Some(name) =
                dialogs::prompt(&ctx, &gettext("New Folder"), &dir, "", &gettext("Create")).await
            else {
                return;
            };
            let path = join(&dir, &name);
            ctx.spawn(
                gettext("Cannot create folder"),
                async move {
                    let (_, err) = api::exec_capture(
                        id,
                        vec![
                            "sh".into(),
                            "-c".into(),
                            format!("mkdir -p -- {}", shell_quote(&path)),
                        ],
                    )
                    .await?;
                    if !err.trim().is_empty() {
                        anyhow::bail!(err.trim().to_string());
                    }
                    Ok(())
                },
                move |_| {
                    if let Some(w) = w.upgrade() {
                        w.reload();
                    }
                },
            );
        });
    }

    fn pick_upload(self: &Rc<Self>, folder: bool) {
        let dialog = gtk::FileDialog::builder()
            .title(if folder {
                gettext("Upload a Folder to the Container")
            } else {
                gettext("Upload Files to the Container")
            })
            .build();
        let w = Rc::downgrade(self);
        let window = self.ctx.window.clone();
        glib::spawn_future_local(async move {
            let paths: Vec<std::path::PathBuf> = if folder {
                match dialog.select_folder_future(Some(&window)).await {
                    Ok(f) => f.path().into_iter().collect(),
                    Err(_) => return,
                }
            } else {
                match dialog.open_multiple_future(Some(&window)).await {
                    Ok(list) => (0..list.n_items())
                        .filter_map(|i| list.item(i).and_downcast::<gio::File>())
                        .filter_map(|f| f.path())
                        .collect(),
                    Err(_) => return,
                }
            };
            if let Some(w) = w.upgrade()
                && !paths.is_empty()
            {
                w.upload(paths);
            }
        });
    }

    /// Copy local files and folders into the current folder.
    fn upload(self: &Rc<Self>, paths: Vec<std::path::PathBuf>) {
        let w = Rc::downgrade(self);
        let ctx2 = self.ctx.clone();
        let dir = self.path.borrow().clone();
        let title = gettext("Uploading to {}").replace("{}", &dir);
        self.ctx.spawn_task(
            gettext("Cannot upload"),
            &title,
            api::upload_paths(self.id.clone(), dir, paths),
            move |n| {
                ctx2.toast(&if n == 1 {
                    gettext("Uploaded")
                } else {
                    ngettext("{} item uploaded", "{} items uploaded", n as u32).replace("{}", &n.to_string())
                });
                if let Some(w) = w.upgrade() {
                    w.reload();
                }
            },
        );
    }

    fn download_folder(self: &Rc<Self>, path: String) {
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Download Into…"))
            .build();
        let ctx = self.ctx.clone();
        let id = self.id.clone();
        glib::spawn_future_local(async move {
            let Ok(folder) = dialog.select_folder_future(Some(&ctx.window)).await else {
                return;
            };
            let Some(dest) = folder.path() else { return };
            let ctx2 = ctx.clone();
            let title = gettext("Downloading {}").replace("{}", &path);
            let shown = dest.display().to_string();
            ctx.spawn_task(
                gettext("Cannot download"),
                &title,
                api::download_to(id, path, dest),
                move |_| ctx2.toast(&gettext("Downloaded into {}").replace("{}", &shown)),
            );
        });
    }

    /// Edit a text file in place; its owner and permissions are kept.
    fn edit(self: &Rc<Self>, path: String) {
        let ctx = self.ctx.clone();
        let id = self.id.clone();
        self.ctx.spawn(
            gettext("Cannot open file"),
            api::read_file(id.clone(), path.clone()),
            move |(data, meta)| {
                const LIMIT: usize = 2 * 1024 * 1024;
                if data.len() > LIMIT || data.iter().take(8000).any(|b| *b == 0) {
                    ctx.toast(&gettext("Only text files under 2 MB can be edited"));
                    return;
                }
                let Ok(text) = String::from_utf8(data) else {
                    ctx.toast(&gettext("Only UTF-8 text files can be edited"));
                    return;
                };
                edit_dialog(&ctx, id, path, text, meta);
            },
        );
    }
}

fn edit_dialog(ctx: &Rc<Ctx>, id: String, path: String, text: String, meta: api::FileMeta) {
    let buffer = gtk::TextBuffer::new(None);
    buffer.set_text(&text);
    let view = gtk::TextView::builder()
        .buffer(&buffer)
        .monospace(true)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .build();
    view.add_css_class("console");
    let sw = gtk::ScrolledWindow::builder()
        .child(&view)
        .vexpand(true)
        .build();
    let cancel = gtk::Button::with_label(&gettext("Cancel"));
    let save = gtk::Button::with_label(&gettext("Save"));
    save.add_css_class("suggested-action");
    save.set_sensitive(false);
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&save);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&sw));
    let dialog = adw::Dialog::builder()
        .title(&path)
        .content_width(820)
        .content_height(640)
        .child(&toolbar)
        .build();
    let s = save.clone();
    buffer.connect_changed(move |_| s.set_sensitive(true));
    let d = dialog.clone();
    cancel.connect_clicked(move |_| {
        d.close();
    });
    let ctx2 = ctx.clone();
    let d = dialog.clone();
    save.connect_clicked(move |b| {
        let (start, end) = buffer.bounds();
        let data = buffer.text(&start, &end, false).to_string().into_bytes();
        b.set_sensitive(false);
        let d = d.clone();
        let ctx3 = ctx2.clone();
        let b = b.clone();
        ctx2.spawn(
            gettext("Cannot save file"),
            api::write_file(id.clone(), path.clone(), data, meta),
            move |_| {
                ctx3.toast(&gettext("Saved"));
                d.close();
                let _ = &b;
            },
        );
    });
    dialog.present(Some(&ctx.window));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(parent("/etc/nginx"), "/etc");
        assert_eq!(parent("/etc"), "/");
        assert_eq!(parent("/"), "/");
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/etc", "x"), "/etc/x");
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    }
}
