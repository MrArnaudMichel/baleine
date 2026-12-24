//! Long-running operations (pull, push, build, save, load, backups…) shown in
//! one place: a header bar button with a spinner and the number of running
//! tasks, opening a popover with the progress of each and a Cancel button.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub struct TaskList {
    /// Placed in the sidebar header by the window; hidden when idle.
    pub button: gtk::MenuButton,
    list: gtk::ListBox,
    count: gtk::Label,
    running: Cell<usize>,
}

impl TaskList {
    pub fn new() -> Rc<Self> {
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");
        let heading = gtk::Label::new(Some(&gettext("Operations")));
        heading.add_css_class("heading");
        heading.set_xalign(0.0);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);
        content.set_width_request(340);
        content.append(&heading);
        content.append(&list);
        let popover = gtk::Popover::new();
        popover.set_child(Some(&content));

        let spinner = adw::Spinner::new();
        let count = gtk::Label::new(None);
        count.add_css_class("numeric");
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        inner.append(&spinner);
        inner.append(&count);
        let button = gtk::MenuButton::builder()
            .child(&inner)
            .popover(&popover)
            .visible(false)
            .build();
        Rc::new(Self {
            button,
            list,
            count,
            running: Cell::new(0),
        })
    }

    fn update(&self) {
        let n = self.running.get();
        self.button.set_visible(n > 0);
        self.count.set_text(&n.to_string());
        let tip = ngettext("{} operation in progress", "{} operations in progress", n as u32).replace("{}", &n.to_string());
        self.button.set_tooltip_text(Some(&tip));
        self.button
            .update_property(&[gtk::accessible::Property::Label(&tip)]);
        if n == 0 {
            self.button.popdown();
        }
    }

    /// Show a new task. `on_cancel`, if given, adds a Cancel button.
    pub fn start(self: &Rc<Self>, title: &str, on_cancel: Option<Box<dyn Fn()>>) -> Rc<Task> {
        let row = adw::ActionRow::builder()
            .title(title)
            .use_markup(false)
            .subtitle_lines(2)
            .build();
        let bar = gtk::ProgressBar::new();
        bar.set_valign(gtk::Align::Center);
        bar.set_width_request(70);
        row.add_suffix(&bar);
        let task = Rc::new(Task {
            row: row.clone(),
            bar,
            list: Rc::downgrade(self),
            done: Cell::new(false),
            on_cancel: RefCell::new(on_cancel),
        });
        if task.on_cancel.borrow().is_some() {
            let cancel = gtk::Button::from_icon_name("process-stop-symbolic");
            cancel.set_valign(gtk::Align::Center);
            cancel.add_css_class("flat");
            cancel.set_tooltip_text(Some(&gettext("Cancel")));
            let t = Rc::downgrade(&task);
            cancel.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.cancel();
                }
            });
            row.add_suffix(&cancel);
        }
        self.list.append(&row);
        self.running.set(self.running.get() + 1);
        self.update();
        task
    }
}

pub struct Task {
    row: adw::ActionRow,
    bar: gtk::ProgressBar,
    list: Weak<TaskList>,
    done: Cell<bool>,
    on_cancel: RefCell<Option<Box<dyn Fn()>>>,
}

impl Task {
    pub fn set_status(&self, status: &str) {
        self.row.set_subtitle(&crate::format::esc(status));
    }

    /// Progress between 0 and 1, or None for an operation of unknown length.
    pub fn set_fraction(&self, fraction: Option<f64>) {
        match fraction {
            Some(f) => self.bar.set_fraction(f.clamp(0.0, 1.0)),
            None => self.bar.pulse(),
        }
    }

    pub fn cancel(&self) {
        if let Some(f) = self.on_cancel.borrow_mut().take() {
            f();
        }
        self.finish();
    }

    /// Remove the task from the list. Safe to call more than once.
    pub fn finish(&self) {
        if self.done.replace(true) {
            return;
        }
        if let Some(list) = self.list.upgrade() {
            list.list.remove(&self.row);
            list.running.set(list.running.get().saturating_sub(1));
            list.update();
        }
    }

    pub fn is_done(&self) -> bool {
        self.done.get()
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.finish();
    }
}
