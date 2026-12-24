//! Live container logs with ANSI colours, search, timestamps and export.

use super::{Ctx, widgets};
use crate::api::{self, OutputChunk};
use crate::format::ansi;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// GNOME palette approximations for the 16 ANSI colours.
pub const PALETTE: [&str; 16] = [
    "#5e5c64", "#e01b24", "#2ec27e", "#e5a50a", "#3584e4", "#9141ac", "#2190a4", "#c0bfbc",
    "#77767b", "#f66151", "#57e389", "#f8e45c", "#62a0ea", "#c061cb", "#33c7de", "#f6f5f4",
];

/// Most lines kept in memory (the oldest quarter goes beyond).
const MAX_LINES: usize = 50_000;

/// Colours of the source prefixes when several containers are shown.
const SOURCE_COLOURS: [&str; 6] = [
    "#3584e4", "#2ec27e", "#c061cb", "#e66100", "#2190a4", "#e5a50a",
];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

/// The level of a log line, from the usual keywords ("ERROR", "level=warn",
/// "[E]"…) in its first 120 characters.
pub fn level_of(text: &str) -> Level {
    let head: String = text
        .chars()
        .take(120)
        .collect::<String>()
        .to_ascii_lowercase();
    let words: Vec<&str> = head
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |set: &[&str], short: &str| {
        words.iter().any(|w| set.contains(w))
            // One-letter levels only in brackets ("[E]"), as "I'd" or
            // "e.g." are not levels.
            || head.contains(&format!("[{short}]"))
    };
    if has(
        &[
            "error", "err", "fatal", "crit", "critical", "panic", "emerg",
        ],
        "e",
    ) {
        Level::Error
    } else if has(&["warn", "warning"], "w") {
        Level::Warning
    } else if has(&["debug", "trace", "dbg"], "d") {
        Level::Debug
    } else {
        Level::Info
    }
}

/// Sort key of an RFC 3339 timestamp ("2026-12-22T14:49:15.239930000+08:00"
/// or "…Z"): nanoseconds since 1970 in UTC.
pub fn timestamp_key(ts: &str) -> Option<i128> {
    let b = ts.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[10] != b'T' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| ts.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let mut i = 19;
    let mut nanos: i64 = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let mut digits = 0;
        while let Some(c) = b.get(i).filter(|c| c.is_ascii_digit()) {
            if digits < 9 {
                nanos = nanos * 10 + i64::from(c - b'0');
                digits += 1;
            }
            i += 1;
        }
        nanos *= 10i64.pow(9 - digits);
    }
    let offset = match b.get(i) {
        Some(b'Z') => 0,
        Some(sign @ (b'+' | b'-')) => {
            let o = num(i + 1..i + 3)? * 3600 + num(i + 4..i + 6)? * 60;
            if *sign == b'+' { o } else { -o }
        }
        _ => return None,
    };
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + h * 3600 + mi * 60 + s - offset;
    Some(i128::from(secs) * 1_000_000_000 + i128::from(nanos))
}

struct Line {
    key: i128,
    ts: String,
    source: usize,
    /// With ANSI escapes (stdout) or without (stderr).
    text: String,
    stderr: bool,
    level: Level,
}

pub struct LogsView {
    pub widget: gtk::Box,
    ctx: Rc<Ctx>,
    /// (container id, name) of each source.
    sources: Vec<(String, String)>,
    name: String,
    view: gtk::TextView,
    scroller: gtk::ScrolledWindow,
    search: gtk::SearchEntry,
    match_label: gtk::Label,
    follow: gtk::ToggleButton,
    timestamps: gtk::ToggleButton,
    only_matching: Cell<bool>,
    use_regex: Cell<bool>,
    min_level: Cell<Level>,
    tasks: RefCell<Vec<glib::JoinHandle<()>>>,
    lines: RefCell<std::collections::VecDeque<Line>>,
    /// Incomplete last line of each (source, stderr) stream.
    partial: RefCell<std::collections::HashMap<(usize, bool), String>>,
    rerender_pending: Cell<bool>,
    matches: RefCell<Vec<(i32, i32)>>,
    current_match: Cell<usize>,
}

impl LogsView {
    pub fn new(ctx: Rc<Ctx>, id: &str, name: &str) -> Rc<Self> {
        Self::multi(ctx, vec![(id.to_string(), name.to_string())], name)
    }

    /// Logs of several containers, merged by time, each line prefixed with
    /// its container.
    pub fn multi(ctx: Rc<Ctx>, sources: Vec<(String, String)>, name: &str) -> Rc<Self> {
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
        widgets::a11y_from_tooltip(&follow);
        let timestamps = gtk::ToggleButton::builder()
            .icon_name("preferences-system-time-symbolic")
            .tooltip_text(gettext("Show timestamps"))
            .active(s.log_timestamps)
            .build();
        widgets::a11y_from_tooltip(&timestamps);
        let wrap = gtk::ToggleButton::builder()
            .icon_name("format-justify-left-symbolic")
            .tooltip_text(gettext("Wrap lines"))
            .active(s.log_wrap)
            .build();
        widgets::a11y_from_tooltip(&wrap);
        let filter_menu = gtk::gio::Menu::new();
        let opts = gtk::gio::Menu::new();
        opts.append(
            Some(&gettext("Only Show Matching Lines")),
            Some("logs.only-matching"),
        );
        opts.append(Some(&gettext("Regular Expression")), Some("logs.regex"));
        filter_menu.append_section(None, &opts);
        let levels = gtk::gio::Menu::new();
        for (label, target) in [
            (gettext("All Levels"), "debug"),
            (gettext("Info and Above"), "info"),
            (gettext("Warnings and Errors"), "warning"),
            (gettext("Errors Only"), "error"),
        ] {
            let item = gtk::gio::MenuItem::new(Some(&label), None);
            item.set_action_and_target_value(Some("logs.level"), Some(&target.to_variant()));
            levels.append_item(&item);
        }
        filter_menu.append_section(Some(&gettext("Levels")), &levels);
        let filter_button = gtk::MenuButton::builder()
            .icon_name("view-list-symbolic")
            .menu_model(&filter_menu)
            .tooltip_text(gettext("Filter"))
            .css_classes(["flat"])
            .build();
        widgets::a11y_from_tooltip(&filter_button);
        let copy = widgets::icon_button("edit-copy-symbolic", &gettext("Copy shown lines"));
        let save = widgets::icon_button("document-save-symbolic", &gettext("Save shown lines…"));
        let clear = widgets::icon_button("edit-clear-all-symbolic", &gettext("Clear view"));
        for b in [&follow, &timestamps, &wrap] {
            b.add_css_class("flat");
        }
        bar.append(&search);
        bar.append(&match_label);
        bar.append(&prev);
        bar.append(&next);
        bar.append(&filter_button);
        bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        bar.append(&follow);
        bar.append(&timestamps);
        bar.append(&wrap);
        bar.append(&copy);
        bar.append(&save);
        bar.append(&clear);

        // Phones: the bar keeps search, filter, follow and wrap; the other
        // buttons move to a section of the filter menu.
        {
            let group = gtk::gio::SimpleActionGroup::new();
            for (name, b) in [
                ("prev", &prev),
                ("next", &next),
                ("copy", &copy),
                ("save", &save),
                ("clear", &clear),
            ] {
                let b = b.downgrade();
                widgets::add_action(&group, name, move || {
                    if let Some(b) = b.upgrade() {
                        b.emit_clicked();
                    }
                });
            }
            let t = gtk::gio::SimpleAction::new_stateful(
                "timestamps",
                None,
                &timestamps.is_active().to_variant(),
            );
            let tb = timestamps.downgrade();
            t.connect_change_state(move |_, v| {
                if let (Some(b), Some(on)) = (tb.upgrade(), v.and_then(|v| v.get::<bool>())) {
                    b.set_active(on);
                }
            });
            let ta = t.clone();
            timestamps.connect_toggled(move |b| ta.set_state(&b.is_active().to_variant()));
            group.add_action(&t);
            widget.insert_action_group("logsbar", Some(&group));

            let section = gtk::gio::Menu::new();
            section.append(Some(&gettext("Previous Match")), Some("logsbar.prev"));
            section.append(Some(&gettext("Next Match")), Some("logsbar.next"));
            section.append(Some(&gettext("Show Timestamps")), Some("logsbar.timestamps"));
            section.append(Some(&gettext("Copy Shown Lines")), Some("logsbar.copy"));
            section.append(Some(&gettext("Save Shown Lines…")), Some("logsbar.save"));
            section.append(Some(&gettext("Clear View")), Some("logsbar.clear"));
            let hidden: Vec<gtk::Widget> = vec![
                prev.clone().upcast(),
                next.clone().upcast(),
                timestamps.clone().upcast(),
                copy.clone().upcast(),
                save.clone().upcast(),
                clear.clone().upcast(),
            ];
            let hidden: Vec<_> = hidden.iter().map(|w| w.downgrade()).collect();
            let menu = filter_menu.downgrade();
            let shown = Cell::new(false);
            ctx.on_layout(move |l| {
                let Some(menu) = menu.upgrade() else { return false };
                let narrow = l >= super::Layout::Narrow;
                for w in hidden.iter().filter_map(|w| w.upgrade()) {
                    w.set_visible(!narrow);
                }
                if narrow != shown.get() {
                    if narrow {
                        menu.append_section(Some(&gettext("Actions")), &section);
                    } else {
                        menu.remove(menu.n_items() - 1);
                    }
                    shown.set(narrow);
                }
                true
            });
        }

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
        for (name, colour) in [("lvl-error", "#f66151"), ("lvl-warning", "#f5c211")] {
            table.add(
                &gtk::TextTag::builder()
                    .name(name)
                    .foreground(colour)
                    .build(),
            );
        }
        table.add(
            &gtk::TextTag::builder()
                .name("lvl-debug")
                .foreground_rgba(&gtk::gdk::RGBA::new(0.6, 0.6, 0.6, 1.0))
                .build(),
        );
        table.add(
            &gtk::TextTag::builder()
                .name("timestamp")
                .foreground_rgba(&gtk::gdk::RGBA::new(0.55, 0.55, 0.55, 1.0))
                .build(),
        );
        for (i, c) in SOURCE_COLOURS.iter().enumerate() {
            table.add(
                &gtk::TextTag::builder()
                    .name(format!("src{i}"))
                    .foreground(*c)
                    .weight(700)
                    .build(),
            );
        }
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
            sources,
            name: name.to_string(),
            view,
            scroller,
            search,
            match_label,
            follow,
            timestamps,
            only_matching: Cell::new(false),
            use_regex: Cell::new(false),
            min_level: Cell::new(Level::Debug),
            tasks: RefCell::new(Vec::new()),
            lines: RefCell::new(Default::default()),
            partial: RefCell::new(Default::default()),
            rerender_pending: Cell::new(false),
            matches: RefCell::new(Vec::new()),
            current_match: Cell::new(0),
        });

        let group = gtk::gio::SimpleActionGroup::new();
        let only = gtk::gio::SimpleAction::new_stateful("only-matching", None, &false.to_variant());
        let w = Rc::downgrade(&this);
        only.connect_change_state(move |a, v| {
            let (Some(w), Some(on)) = (w.upgrade(), v.and_then(|v| v.get::<bool>())) else {
                return;
            };
            a.set_state(&on.to_variant());
            w.only_matching.set(on);
            w.rerender();
        });
        group.add_action(&only);
        let regex = gtk::gio::SimpleAction::new_stateful("regex", None, &false.to_variant());
        let w = Rc::downgrade(&this);
        regex.connect_change_state(move |a, v| {
            let (Some(w), Some(on)) = (w.upgrade(), v.and_then(|v| v.get::<bool>())) else {
                return;
            };
            a.set_state(&on.to_variant());
            w.use_regex.set(on);
            w.search_changed();
        });
        group.add_action(&regex);
        let level = gtk::gio::SimpleAction::new_stateful(
            "level",
            Some(glib::VariantTy::STRING),
            &"debug".to_variant(),
        );
        let w = Rc::downgrade(&this);
        level.connect_change_state(move |a, v| {
            let (Some(w), Some(l)) = (w.upgrade(), v.and_then(|v| v.get::<String>())) else {
                return;
            };
            a.set_state(&l.to_variant());
            w.min_level.set(match l.as_str() {
                "info" => Level::Info,
                "warning" => Level::Warning,
                "error" => Level::Error,
                _ => Level::Debug,
            });
            w.rerender();
        });
        group.add_action(&level);
        this.widget.insert_action_group("logs", Some(&group));

        let w = Rc::downgrade(&this);
        this.search.connect_search_changed(move |_| {
            if let Some(w) = w.upgrade() {
                w.search_changed();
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
                w.rerender();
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
                w.lines.borrow_mut().clear();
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
        self.lines.borrow_mut().clear();
        self.partial.borrow_mut().clear();
        self.view.buffer().set_text("");
        let tail = crate::config::get().log_tail;
        for (index, (id, _)) in self.sources.iter().enumerate() {
            // Always with timestamps: they order the lines of several
            // containers, and the button only shows or hides them.
            let rx = api::stream_logs(id.clone(), tail, true, true);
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
                        w.receive(index, c);
                    }
                    w.trim();
                    if w.follow.is_active() {
                        w.scroll_to_end();
                    }
                }
            });
            self.tasks.borrow_mut().push(handle);
        }
    }

    pub fn stop(&self) {
        for t in self.tasks.borrow_mut().drain(..) {
            t.abort();
        }
    }

    fn receive(self: &Rc<Self>, source: usize, chunk: OutputChunk) {
        let (bytes, stderr) = match chunk {
            OutputChunk::Stdout(b) => (b, false),
            OutputChunk::Stderr(b) => (b, true),
            OutputChunk::Error(e) => {
                self.info(&e);
                return;
            }
            OutputChunk::End => {
                let text = if self.sources.len() > 1 {
                    gettext("end of the logs of {} (container stopped)")
                        .replace("{}", &self.sources[source].1)
                } else {
                    gettext("end of logs (container stopped)")
                };
                self.info(&text);
                return;
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let complete: Vec<String> = {
            let mut partial = self.partial.borrow_mut();
            let buf = partial.entry((source, stderr)).or_default();
            buf.push_str(&text);
            match buf.rfind('\n') {
                Some(i) => {
                    let rest = buf.split_off(i + 1);
                    let done = std::mem::replace(buf, rest);
                    done.lines().map(str::to_string).collect()
                }
                None => Vec::new(),
            }
        };
        for raw in complete {
            let raw = raw.strip_suffix('\r').unwrap_or(&raw);
            let (ts, rest) = raw.split_once(' ').unwrap_or((raw, ""));
            let (key, ts, rest) = match timestamp_key(ts) {
                Some(k) => (k, ts.to_string(), rest),
                None => (
                    self.lines.borrow().back().map_or(0, |l| l.key),
                    String::new(),
                    raw,
                ),
            };
            let text = if stderr {
                ansi::strip(rest)
            } else {
                rest.to_string()
            };
            let line = Line {
                key,
                ts,
                source,
                level: level_of(&ansi::strip(&text)),
                text,
                stderr,
            };
            self.push(line);
        }
    }

    /// Add a line in time order; render it now if it goes at the end.
    fn push(self: &Rc<Self>, line: Line) {
        let mut lines = self.lines.borrow_mut();
        if lines.back().is_none_or(|l| l.key <= line.key) {
            if !self.rerender_pending.get() && self.shown(&line) {
                self.render(&line);
            }
            lines.push_back(line);
        } else {
            // The first lines of several containers arrive one container
            // after the other: sort them, and redraw once things settle.
            let at = lines.partition_point(|l| l.key <= line.key);
            lines.insert(at, line);
            drop(lines);
            self.schedule_rerender();
        }
    }

    fn schedule_rerender(self: &Rc<Self>) {
        if self.rerender_pending.replace(true) {
            return;
        }
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            if let Some(w) = w.upgrade() {
                w.rerender();
            }
        });
    }

    fn matcher(&self) -> Option<Result<regex::Regex, regex::Error>> {
        let q = self.search.text();
        if q.is_empty() {
            return None;
        }
        let pattern = if self.use_regex.get() {
            q.to_string()
        } else {
            regex::escape(&q)
        };
        Some(
            regex::RegexBuilder::new(&pattern)
                .case_insensitive(true)
                .size_limit(1 << 20)
                .build(),
        )
    }

    fn shown(&self, line: &Line) -> bool {
        if line.level < self.min_level.get() {
            return false;
        }
        if self.only_matching.get()
            && let Some(Ok(re)) = self.matcher()
        {
            return re.is_match(&ansi::strip(&line.text));
        }
        true
    }

    fn render(&self, line: &Line) {
        let buffer = self.view.buffer();
        let mut end = buffer.end_iter();
        if self.sources.len() > 1 {
            let tag = format!("src{}", line.source % SOURCE_COLOURS.len());
            let name = &self.sources[line.source].1;
            buffer.insert_with_tags_by_name(&mut end, &format!("{name} | "), &[&tag]);
        }
        if self.timestamps.is_active() && !line.ts.is_empty() {
            buffer.insert_with_tags_by_name(&mut end, &format!("{} ", line.ts), &["timestamp"]);
        }
        let start_offset = end.offset();
        let mut coloured = false;
        if line.stderr {
            buffer.insert_with_tags_by_name(&mut end, &line.text, &["stderr"]);
            coloured = true;
        } else {
            let mut st = ansi::Style::default();
            for (run, style) in ansi::parse(&line.text, &mut st) {
                let mut tags: Vec<String> = Vec::new();
                if let Some(fg) = style.fg {
                    tags.push(format!("fg{fg}"));
                    coloured = true;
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
        }
        // Lines the program did not colour itself get their level's colour.
        let level_tag = match line.level {
            Level::Error => Some("lvl-error"),
            Level::Warning => Some("lvl-warning"),
            Level::Debug => Some("lvl-debug"),
            Level::Info => None,
        };
        if let (Some(tag), false) = (level_tag, coloured) {
            let s = buffer.iter_at_offset(start_offset);
            buffer.apply_tag_by_name(tag, &s, &end);
        }
        buffer.insert(&mut end, "\n");
    }

    fn info(&self, text: &str) {
        let buffer = self.view.buffer();
        let mut end = buffer.end_iter();
        buffer.insert_with_tags_by_name(&mut end, &format!("— {text} —\n"), &["info"]);
    }

    /// Redraw every kept line that passes the filters.
    fn rerender(self: &Rc<Self>) {
        self.rerender_pending.set(false);
        self.view.buffer().set_text("");
        for line in self.lines.borrow().iter() {
            if self.shown(line) {
                self.render(line);
            }
        }
        if self.search.text().is_empty() {
            self.match_label.set_text("");
            self.matches.borrow_mut().clear();
        } else {
            self.find();
        }
        if self.follow.is_active() {
            self.scroll_to_end();
        }
    }

    fn search_changed(self: &Rc<Self>) {
        if self.only_matching.get() {
            self.rerender();
        } else {
            self.find();
        }
    }

    /// Keep memory bounded on very chatty containers.
    fn trim(self: &Rc<Self>) {
        let mut lines = self.lines.borrow_mut();
        if lines.len() > MAX_LINES {
            lines.drain(..MAX_LINES / 4);
            drop(lines);
            self.schedule_rerender();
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
        self.match_label.remove_css_class("error");
        let re = match self.matcher() {
            None => {
                self.match_label.set_text("");
                return;
            }
            Some(Err(_)) => {
                self.match_label.set_text(&gettext("Invalid pattern"));
                self.match_label.add_css_class("error");
                return;
            }
            Some(Ok(re)) => re,
        };
        let text = buffer.text(&s, &e, false);
        // Byte offsets of the regex → character offsets of the buffer.
        let mut found = Vec::new();
        let (mut byte, mut chars) = (0usize, 0i32);
        let mut to_chars = |b: usize| {
            chars += text[byte..b].chars().count() as i32;
            byte = b;
            chars
        };
        for m in re.find_iter(&text).filter(|m| !m.is_empty()).take(5000) {
            let a = to_chars(m.start());
            let b = to_chars(m.end());
            found.push((a, b));
        }
        for (a, b) in &found {
            buffer.apply_tag_by_name(
                "match",
                &buffer.iter_at_offset(*a),
                &buffer.iter_at_offset(*b),
            );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        let docker = timestamp_key("2026-12-22T14:49:15.239930000Z").unwrap();
        let podman = timestamp_key("2026-12-22T22:49:15.23993+08:00").unwrap();
        assert_eq!(docker, podman);
        assert_eq!(timestamp_key("1970-01-01T00:00:01Z"), Some(1_000_000_000));
        assert_eq!(
            timestamp_key("2000-03-01T00:00:00Z"),
            Some(951_868_800_000_000_000)
        );
        assert!(timestamp_key("hello world").is_none());
    }

    #[test]
    fn levels() {
        assert_eq!(
            level_of("2026/12/22 14:49:15 [error] 1#1: open() failed"),
            Level::Error
        );
        assert_eq!(level_of("level=warn msg=\"slow\""), Level::Warning);
        assert_eq!(level_of("[D] cache hit"), Level::Debug);
        assert_eq!(level_of("GET /index.html 200"), Level::Info);
        // Words, not substrings.
        assert_eq!(level_of("no errors found, terrific"), Level::Info);
        assert_eq!(level_of("I'd say e.g. this works"), Level::Info);
    }
}
