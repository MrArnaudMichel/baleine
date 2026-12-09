//! Live container logs with ANSI colours, search, timestamps and export.

use super::{Ctx, widgets};
use crate::api::{self, OutputChunk};
use crate::format::ansi;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const MAX_CHARS: i32 = 4_000_000;

/// GNOME palette approximations for the 16 ANSI colours.
pub const PALETTE: [&str; 16] = [
    "#5e5c64", "#e01b24", "#2ec27e", "#e5a50a", "#3584e4", "#9141ac", "#2190a4", "#c0bfbc",
    "#77767b", "#f66151", "#57e389", "#f8e45c", "#62a0ea", "#c061cb", "#33c7de", "#f6f5f4",
];

pub struct LogsView {
    pub widget: gtk::Box,
    ctx: Rc<Ctx>,
    id: String,
    name: String,
    view: gtk::TextView,
    scroller: gtk::ScrolledWindow,
    search: gtk::SearchEntry,
    match_label: gtk::Label,
    follow: gtk::ToggleButton,
    timestamps: gtk::ToggleButton,
    task: RefCell<Option<glib::JoinHandle<()>>>,
    ansi_state: Cell<ansi::Style>,
    stderr_partial: RefCell<String>,
    matches: RefCell<Vec<(i32, i32)>>,
    current_match: Cell<usize>,
}

impl LogsView {
    pub fn new(ctx: Rc<Ctx>, id: &str, name: &str) -> Rc<Self> {
        let s = crate::config::get();
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 8);
        widget.set_margin_start(12);
        widget.set_margin_end(12);
        widget.set_margin_bottom(12);
        widget.set_margin_top(6);

        let bar = widgets::hbox(6);
        let search = gtk::SearchEntry::builder()
            .placeholder_text(gettext("Search logs"))
            .hexpand(true)
            .build();
        let prev = widgets::icon_button("go-up-symbolic", &gettext("Previous match"));
        let next = widgets::icon_button("go-down-symbolic", &gettext("Next match"));
        let match_label = widgets::dim_label("");
        let follow = gtk::ToggleButton::builder()
            .icon_name("go-bottom-symbolic")
            .tooltip_text(gettext("Follow new output"))
            .active(true)
            .build();
        let timestamps = gtk::ToggleButton::builder()
            .icon_name("preferences-system-time-symbolic")
            .tooltip_text(gettext("Show timestamps"))
            .active(s.log_timestamps)
            .build();
        let wrap = gtk::ToggleButton::builder()
            .icon_name("format-justify-left-symbolic")
            .tooltip_text(gettext("Wrap lines"))
            .active(s.log_wrap)
            .build();
        let copy = widgets::icon_button("edit-copy-symbolic", &gettext("Copy all"));
        let save = widgets::icon_button("document-save-symbolic", &gettext("Save to file…"));
        let clear = widgets::icon_button("edit-clear-all-symbolic", &gettext("Clear view"));
        for b in [&follow, &timestamps, &wrap] {
            b.add_css_class("flat");
        }
        bar.append(&search);
        bar.append(&match_label);
        bar.append(&prev);
        bar.append(&next);
        bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        bar.append(&follow);
        bar.append(&timestamps);
        bar.append(&wrap);
        bar.append(&copy);
        bar.append(&save);
        bar.append(&clear);

        let (scroller, view) = widgets::console();
        view.set_wrap_mode(if s.log_wrap {
            gtk::WrapMode::WordChar
        } else {
            gtk::WrapMode::None
        });
        let buffer = view.buffer();
        let table = buffer.tag_table();
        for (i, c) in PALETTE.iter().enumerate() {
            let tag = gtk::TextTag::builder()
                .name(format!("fg{i}"))
                .foreground(*c)
                .build();
            table.add(&tag);
        }
        table.add(&gtk::TextTag::builder().name("bold").weight(700).build());
        table.add(
            &gtk::TextTag::builder()
                .name("dim")
                .foreground_rgba(&gtk::gdk::RGBA::new(0.5, 0.5, 0.5, 1.0))
                .build(),
        );
        table.add(
            &gtk::TextTag::builder()
                .name("italic")
                .style(gtk::pango::Style::Italic)
                .build(),
        );
        table.add(
            &gtk::TextTag::builder()
                .name("underline")
                .underline(gtk::pango::Underline::Single)
                .build(),
        );
        table.add(
            &gtk::TextTag::builder()
                .name("stderr")
                .foreground("#e66100")
                .build(),
        );
        table.add(
            &gtk::TextTag::builder()
                .name("info")
                .foreground("#9a9996")
                .style(gtk::pango::Style::Italic)
                .build(),
        );
        table.add(
            &gtk::TextTag::builder()
                .name("match")
                .background("#f8e45c")
                .foreground("#000000")
                .build(),
        );
        table.add(
            &gtk::TextTag::builder()
                .name("current")
                .background("#ff7800")
                .foreground("#000000")
                .build(),
        );

        widget.append(&bar);
        widget.append(&scroller);

        let this = Rc::new(Self {
            widget,
            ctx,
            id: id.to_string(),
            name: name.to_string(),
            view,
            scroller,
            search,
            match_label,
            follow,
            timestamps,
            task: RefCell::new(None),
            ansi_state: Cell::new(ansi::Style::default()),
            stderr_partial: RefCell::new(String::new()),
            matches: RefCell::new(Vec::new()),
            current_match: Cell::new(0),
        });

        let w = Rc::downgrade(&this);
        this.search.connect_search_changed(move |_| {
            if let Some(w) = w.upgrade() {
                w.find();
            }
        });
        let w = Rc::downgrade(&this);
        this.search.connect_activate(move |_| {
            if let Some(w) = w.upgrade() {
                w.step(1);
            }
        });
        let w = Rc::downgrade(&this);
        next.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.step(1);
            }
        });
        let w = Rc::downgrade(&this);
        prev.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.step(-1);
            }
        });
        let w = Rc::downgrade(&this);
        this.timestamps.connect_toggled(move |t| {
            crate::config::update(|c| c.log_timestamps = t.is_active());
            if let Some(w) = w.upgrade() {
                w.start();
            }
        });
        let v = this.view.clone();
        wrap.connect_toggled(move |t| {
            crate::config::update(|c| c.log_wrap = t.is_active());
            v.set_wrap_mode(if t.is_active() {
                gtk::WrapMode::WordChar
            } else {
                gtk::WrapMode::None
            });
        });
        let w = Rc::downgrade(&this);
        this.follow.connect_toggled(move |t| {
            if let (Some(w), true) = (w.upgrade(), t.is_active()) {
                w.scroll_to_end();
            }
        });
        let w = Rc::downgrade(&this);
        copy.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let b = w.view.buffer();
                let text = b.text(&b.start_iter(), &b.end_iter(), false);
                w.ctx.copy(&text);
            }
        });
        let w = Rc::downgrade(&this);
        clear.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.view.buffer().set_text("");
                w.matches.borrow_mut().clear();
                w.match_label.set_text("");
            }
        });
        let w = Rc::downgrade(&this);
        save.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.save();
            }
        });
        // Stop following when the user scrolls up (wheel or touchpad), and
        // resume when they come back to the bottom.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let w = Rc::downgrade(&this);
        scroll.connect_scroll(move |_, _, dy| {
            if let Some(w) = w.upgrade()
                && dy < 0.0
                && w.follow.is_active()
            {
                w.follow.set_active(false);
            }
            glib::Propagation::Proceed
        });
        this.view.add_controller(scroll);
        let w = Rc::downgrade(&this);
        this.scroller.connect_edge_reached(move |_, pos| {
            if let (Some(w), gtk::PositionType::Bottom) = (w.upgrade(), pos)
                && !w.follow.is_active()
                && w.matches.borrow().is_empty()
            {
                w.follow.set_active(true);
            }
        });
        this
    }

    /// (Re)start streaming logs from the beginning of the tail.
    pub fn start(self: &Rc<Self>) {
        self.stop();
        self.view.buffer().set_text("");
        self.ansi_state.set(ansi::Style::default());
        let tail = crate::config::get().log_tail;
        let rx = api::stream_logs(self.id.clone(), tail, self.timestamps.is_active(), true);
        let w = Rc::downgrade(self);
        let handle = glib::spawn_future_local(async move {
            while let Ok(chunk) = rx.recv().await {
                let Some(w) = w.upgrade() else { return };
                // Batch whatever is already queued to limit redraws.
                let mut batch = vec![chunk];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                    if batch.len() > 500 {
                        break;
                    }
                }
                for c in batch {
                    w.append(c);
                }
                w.trim();
                if w.follow.is_active() {
                    w.scroll_to_end();
                }
            }
        });
        *self.task.borrow_mut() = Some(handle);
    }

    pub fn stop(&self) {
        if let Some(t) = self.task.borrow_mut().take() {
            t.abort();
        }
    }

    fn append(&self, chunk: OutputChunk) {
        let buffer = self.view.buffer();
        match chunk {
            OutputChunk::Stdout(bytes) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let mut st = self.ansi_state.get();
                for (run, style) in ansi::parse(&text, &mut st) {
                    let mut end = buffer.end_iter();
                    let mut tags: Vec<String> = Vec::new();
                    if let Some(fg) = style.fg {
                        tags.push(format!("fg{fg}"));
                    }
                    if style.bold {
                        tags.push("bold".into());
                    }
                    if style.dim {
                        tags.push("dim".into());
                    }
                    if style.italic {
                        tags.push("italic".into());
                    }
                    if style.underline {
                        tags.push("underline".into());
                    }
                    let refs: Vec<&str> = tags.iter().map(String::as_str).collect();
                    buffer.insert_with_tags_by_name(&mut end, &run, &refs);
                }
                self.ansi_state.set(st);
            }
            OutputChunk::Stderr(bytes) => {
                let text = ansi::strip(&String::from_utf8_lossy(&bytes));
                let mut end = buffer.end_iter();
                buffer.insert_with_tags_by_name(&mut end, &text, &["stderr"]);
                self.stderr_partial.borrow_mut().clear();
            }
            OutputChunk::Error(e) => {
                let mut end = buffer.end_iter();
                buffer.insert_with_tags_by_name(&mut end, &format!("\n{e}\n"), &["stderr"]);
            }
            OutputChunk::End => {
                let mut end = buffer.end_iter();
                buffer.insert_with_tags_by_name(
                    &mut end,
                    &format!("\n— {} —\n", gettext("end of logs (container stopped)")),
                    &["info"],
                );
            }
        }
    }

    /// Keep memory bounded on very chatty containers.
    fn trim(&self) {
        let buffer = self.view.buffer();
        let n = buffer.char_count();
        if n > MAX_CHARS {
            let mut start = buffer.start_iter();
            let mut cut = buffer.iter_at_offset(n - MAX_CHARS * 3 / 4);
            cut.forward_line();
            buffer.delete(&mut start, &mut cut);
        }
    }

    fn scroll_to_end(&self) {
        let buffer = self.view.buffer();
        let mark = buffer.create_mark(None, &buffer.end_iter(), false);
        self.view.scroll_mark_onscreen(&mark);
        buffer.delete_mark(&mark);
    }

    fn find(&self) {
        let buffer = self.view.buffer();
        let (s, e) = buffer.bounds();
        buffer.remove_tag_by_name("match", &s, &e);
        buffer.remove_tag_by_name("current", &s, &e);
        self.matches.borrow_mut().clear();
        let q = self.search.text().to_string();
        if q.is_empty() {
            self.match_label.set_text("");
            return;
        }
        let mut it = buffer.start_iter();
        let mut found = Vec::new();
        while let Some((ms, me)) =
            it.forward_search(&q, gtk::TextSearchFlags::CASE_INSENSITIVE, None)
        {
            buffer.apply_tag_by_name("match", &ms, &me);
            found.push((ms.offset(), me.offset()));
            it = me;
            if found.len() >= 5000 {
                break;
            }
        }
        let n = found.len();
        *self.matches.borrow_mut() = found;
        if n == 0 {
            self.match_label.set_text(&gettext("No matches"));
        } else {
            self.follow.set_active(false);
            self.current_match.set(n - 1);
            self.highlight_current();
        }
    }

    fn step(&self, dir: i32) {
        let n = self.matches.borrow().len();
        if n == 0 {
            return;
        }
        let cur = self.current_match.get() as i32;
        self.current_match
            .set(((cur + dir).rem_euclid(n as i32)) as usize);
        self.highlight_current();
    }

    fn highlight_current(&self) {
        let buffer = self.view.buffer();
        let (s, e) = buffer.bounds();
        buffer.remove_tag_by_name("current", &s, &e);
        let matches = self.matches.borrow();
        let i = self.current_match.get();
        if let Some((a, b)) = matches.get(i) {
            let mut start = buffer.iter_at_offset(*a);
            let end = buffer.iter_at_offset(*b);
            buffer.apply_tag_by_name("current", &start, &end);
            self.view.scroll_to_iter(&mut start, 0.1, true, 0.0, 0.5);
            self.match_label
                .set_text(&format!("{}/{}", i + 1, matches.len()));
        }
    }

    fn save(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Save Logs"))
            .initial_name(format!("{}.log", self.name))
            .build();
        let w = Rc::downgrade(self);
        let window = self.ctx.window.clone();
        glib::spawn_future_local(async move {
            let Ok(file) = dialog.save_future(Some(&window)).await else {
                return;
            };
            let Some(w) = w.upgrade() else { return };
            let b = w.view.buffer();
            let text = b.text(&b.start_iter(), &b.end_iter(), false).to_string();
            let Some(path) = file.path() else { return };
            match std::fs::write(&path, text) {
                Ok(_) => w.ctx.toast(&gettext("Logs saved")),
                Err(e) => w.ctx.error(&gettext("Cannot save logs"), &e.into()),
            }
        });
    }
}

impl Drop for LogsView {
    fn drop(&mut self) {
        self.stop();
    }
}
