//! Interactive shell inside a container ("Exec" tab).
//!
//! The process is started through the engine API (`exec` with a TTY), so no
//! docker CLI is needed on the host. With the `terminal` feature the output is
//! rendered by a real VTE terminal; otherwise by a simple line console.

use super::{Ctx, widgets};
use crate::api::{self, ExecInput, OutputChunk};
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;

pub struct TerminalView {
    pub widget: gtk::Box,
    ctx: Rc<Ctx>,
    id: String,
    stack: gtk::Stack,
    shell: gtk::DropDown,
    status: gtk::Label,
    input: RefCell<Option<async_channel::Sender<ExecInput>>>,
    task: RefCell<Option<glib::JoinHandle<()>>>,
    backend: Backend,
}

const SHELLS: [&str; 4] = ["/bin/sh", "/bin/bash", "/bin/ash", "/bin/zsh"];

impl TerminalView {
    pub fn new(ctx: Rc<Ctx>, id: &str) -> Rc<Self> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 8);
        widget.set_margin_start(12);
        widget.set_margin_end(12);
        widget.set_margin_bottom(12);
        widget.set_margin_top(6);

        let bar = widgets::hbox(8);
        let status = widgets::dim_label(&gettext("Not connected"));
        status.set_hexpand(true);
        status.set_xalign(0.0);
        let shell = gtk::DropDown::from_strings(&SHELLS);
        let preferred = crate::config::get().shell;
        if let Some(i) = SHELLS.iter().position(|s| *s == preferred) {
            shell.set_selected(i as u32);
        }
        shell.set_tooltip_text(Some(&gettext("Shell")));
        let reconnect = widgets::labeled_button("view-refresh-symbolic", &gettext("Reconnect"));
        reconnect.add_css_class("flat");
        bar.append(&status);
        bar.append(&shell);
        bar.append(&reconnect);

        let backend = Backend::new();
        let stack = gtk::Stack::new();
        let not_running = widgets::status_page(
            "utilities-terminal-symbolic",
            &gettext("Container Not Running"),
            &gettext("Start the container to open a terminal in it."),
        );
        let start = widgets::pill_button(&gettext("Start Container"), true);
        start.set_halign(gtk::Align::Center);
        not_running.set_child(Some(&start));
        stack.add_named(&backend.widget(), Some("term"));
        stack.add_named(&not_running, Some("stopped"));
        stack.set_vexpand(true);
        widget.append(&bar);
        widget.append(&stack);

        let this = Rc::new(Self {
            widget,
            ctx,
            id: id.to_string(),
            stack,
            shell,
            status,
            input: RefCell::new(None),
            task: RefCell::new(None),
            backend,
        });

        let w = Rc::downgrade(&this);
        reconnect.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.connect();
            }
        });
        let w = Rc::downgrade(&this);
        this.shell.connect_selected_notify(move |d| {
            let sh = SHELLS[(d.selected() as usize).min(SHELLS.len() - 1)];
            crate::config::update(|c| c.shell = sh.to_string());
            if let Some(w) = w.upgrade()
                && w.task.borrow().is_some()
            {
                w.connect();
            }
        });
        let w = Rc::downgrade(&this);
        this.backend.on_input(Box::new(move |data| {
            if let Some(w) = w.upgrade()
                && let Some(tx) = w.input.borrow().as_ref()
            {
                let _ = tx.try_send(ExecInput::Data(data));
            }
        }));
        let w = Rc::downgrade(&this);
        this.backend.on_resize(Box::new(move |cols, rows| {
            if let Some(w) = w.upgrade()
                && let Some(tx) = w.input.borrow().as_ref()
            {
                let _ = tx.try_send(ExecInput::Resize(cols, rows));
            }
        }));
        // The page follows the container's state: once started, it shows
        // the terminal through set_running.
        let (c, id) = (this.ctx.clone(), this.id.clone());
        start.connect_clicked(move |b| {
            b.set_sensitive(false);
            let b = b.downgrade();
            let (c, id) = (c.clone(), id.clone());
            glib::spawn_future_local(async move {
                let r = crate::runtime::run(api::container_action(
                    id,
                    api::ContainerAction::Start,
                ))
                .await;
                if let Some(b) = b.upgrade() {
                    b.set_sensitive(true);
                }
                if let Err(e) = r {
                    c.error(&gettext("Cannot start container"), &e);
                }
            });
        });
        this
    }

    pub fn set_running(self: &Rc<Self>, running: bool) {
        self.stack
            .set_visible_child_name(if running { "term" } else { "stopped" });
        if !running {
            self.disconnect();
        }
    }

    /// Connect if not already connected.
    pub fn ensure(self: &Rc<Self>) {
        if self.task.borrow().is_none()
            && self.stack.visible_child_name().as_deref() == Some("term")
        {
            self.connect();
        }
    }

    pub fn connect(self: &Rc<Self>) {
        self.disconnect();
        self.backend.reset();
        let shell = SHELLS[(self.shell.selected() as usize).min(SHELLS.len() - 1)].to_string();
        let (cols, rows) = self.backend.size();
        // Fall back to /bin/sh if the chosen shell does not exist.
        let cmd = vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            format!("if [ -x {shell} ]; then exec {shell}; else exec /bin/sh; fi"),
        ];
        let session = api::exec_session(self.id.clone(), cmd, true, cols, rows);
        *self.input.borrow_mut() = Some(session.input);
        self.status
            .set_text(&gettext("Connected — {}").replace("{}", &shell));
        let rx = session.output;
        let w = Rc::downgrade(self);
        let handle = glib::spawn_future_local(async move {
            while let Ok(chunk) = rx.recv().await {
                let Some(w) = w.upgrade() else { return };
                match chunk {
                    OutputChunk::Stdout(b) | OutputChunk::Stderr(b) => w.backend.feed(&b),
                    OutputChunk::Error(e) => {
                        w.backend.feed(format!("\r\n{e}\r\n").as_bytes());
                        w.ctx
                            .toast(&gettext("Terminal error: {}").replace("{}", &e));
                    }
                    OutputChunk::End => {
                        w.backend
                            .feed(format!("\r\n[{}]\r\n", gettext("process exited")).as_bytes());
                        w.status.set_text(&gettext("Disconnected"));
                        w.input.borrow_mut().take();
                        w.task.borrow_mut().take();
                        return;
                    }
                }
            }
        });
        *self.task.borrow_mut() = Some(handle);
        self.backend.grab_focus();
    }

    pub fn disconnect(&self) {
        if let Some(t) = self.task.borrow_mut().take() {
            t.abort();
        }
        self.input.borrow_mut().take();
        self.status.set_text(&gettext("Not connected"));
    }
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        self.disconnect();
    }
}

// ───────────────────────── VTE backend ─────────────────────────

#[cfg(feature = "terminal")]
struct Backend {
    term: vte4::Terminal,
    scroller: gtk::ScrolledWindow,
    last_size: std::cell::Cell<(u16, u16)>,
}

#[cfg(feature = "terminal")]
impl Backend {
    fn new() -> Self {
        use vte4::prelude::*;
        let term = vte4::Terminal::new();
        term.set_vexpand(true);
        term.set_hexpand(true);
        term.set_scrollback_lines(10000);
        term.set_font(Some(&gtk::pango::FontDescription::from_string(
            "Monospace 11",
        )));
        term.set_cursor_blink_mode(vte4::CursorBlinkMode::On);
        apply_colors(&term);
        let t = term.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| apply_colors(&t));
        let scroller = gtk::ScrolledWindow::builder()
            .child(&term)
            .vexpand(true)
            .build();
        scroller.add_css_class("card");
        scroller.add_css_class("console-frame");
        scroller.set_overflow(gtk::Overflow::Hidden);
        Self {
            term,
            scroller,
            last_size: std::cell::Cell::new((0, 0)),
        }
    }
    fn widget(&self) -> gtk::Widget {
        self.scroller.clone().upcast()
    }
    fn feed(&self, data: &[u8]) {
        use vte4::prelude::*;
        self.term.feed(data);
    }
    fn reset(&self) {
        use vte4::prelude::*;
        self.term.reset(true, true);
    }
    fn size(&self) -> (u16, u16) {
        use vte4::prelude::*;
        let c = self.term.column_count().max(20) as u16;
        let r = self.term.row_count().max(5) as u16;
        (c, r)
    }
    fn grab_focus(&self) {
        self.term.grab_focus();
    }
    fn on_input(&self, f: Box<dyn Fn(Vec<u8>)>) {
        use vte4::prelude::*;
        self.term
            .connect_commit(move |_, text, _| f(text.as_bytes().to_vec()));
    }
    fn on_resize(&self, f: Box<dyn Fn(u16, u16)>) {
        use vte4::prelude::*;
        // VTE has no column-change signal in GTK 4: poll cheaply.
        let term = self.term.clone();
        let last = std::rc::Rc::new(std::cell::Cell::new(self.last_size.get()));
        glib::timeout_add_local(std::time::Duration::from_millis(400), move || {
            if term.root().is_none() && !term.is_mapped() && term.parent().is_none() {
                return glib::ControlFlow::Break;
            }
            let size = (term.column_count() as u16, term.row_count() as u16);
            if term.is_mapped() && size != last.get() && size.0 > 0 {
                last.set(size);
                f(size.0, size.1);
            }
            glib::ControlFlow::Continue
        });
    }
}

/// GNOME palette, transparent background so the libadwaita card shows through.
#[cfg(feature = "terminal")]
fn apply_colors(term: &vte4::Terminal) {
    use vte4::prelude::*;
    let dark = adw::StyleManager::default().is_dark();
    let fg = if dark {
        gtk::gdk::RGBA::WHITE
    } else {
        gtk::gdk::RGBA::new(0.118, 0.118, 0.118, 1.0)
    };
    let bg = gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 0.0);
    let palette: Vec<gtk::gdk::RGBA> = super::logs::PALETTE
        .iter()
        .map(|c| gtk::gdk::RGBA::parse(*c).unwrap_or(gtk::gdk::RGBA::BLACK))
        .collect();
    let refs: Vec<&gtk::gdk::RGBA> = palette.iter().collect();
    term.set_colors(Some(&fg), Some(&bg), &refs);
}

// ───────────────────────── Fallback backend ─────────────────────────

#[cfg(not(feature = "terminal"))]
struct Backend {
    widget: gtk::Box,
    view: gtk::TextView,
    entry: gtk::Entry,
    pending: RefCell<String>,
}

#[cfg(not(feature = "terminal"))]
impl Backend {
    fn new() -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let (scroller, view) = widgets::console();
        let entry = gtk::Entry::builder()
            .placeholder_text(gettext("Type a command and press Enter"))
            .build();
        entry.add_css_class("monospace");
        widget.append(&scroller);
        widget.append(&entry);
        Self {
            widget,
            view,
            entry,
            pending: RefCell::new(String::new()),
        }
    }
    fn widget(&self) -> gtk::Widget {
        self.widget.clone().upcast()
    }
    fn feed(&self, data: &[u8]) {
        let text = crate::format::ansi::strip(&String::from_utf8_lossy(data));
        let mut pending = self.pending.borrow_mut();
        pending.push_str(&text);
        let out = std::mem::take(&mut *pending);
        drop(pending);
        widgets::append_text(&self.view, &out);
    }
    fn reset(&self) {
        self.view.buffer().set_text("");
    }
    fn size(&self) -> (u16, u16) {
        (120, 40)
    }
    fn grab_focus(&self) {
        self.entry.grab_focus();
    }
    fn on_input(&self, f: Box<dyn Fn(Vec<u8>)>) {
        let f = Rc::new(f);
        let f2 = f.clone();
        self.entry.connect_activate(move |e| {
            let mut line = e.text().to_string();
            line.push('\n');
            f2(line.into_bytes());
            e.set_text("");
        });
        // Ctrl+C / Ctrl+D shortcuts.
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, state| {
            if state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                match key {
                    gtk::gdk::Key::c => {
                        f(vec![3]);
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::d => {
                        f(vec![4]);
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }
            glib::Propagation::Proceed
        });
        self.entry.add_controller(keys);
    }
    fn on_resize(&self, _f: Box<dyn Fn(u16, u16)>) {}
}
