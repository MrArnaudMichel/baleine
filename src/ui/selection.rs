//! Selection mode of a list page: a toggle in the header, a check box on
//! each row, and an action bar to act on the selected items.

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

pub struct Selection {
    pub toggle: gtk::ToggleButton,
    pub bar: gtk::ActionBar,
    pub delete: gtk::Button,
    label: gtk::Label,
    selected: RefCell<HashSet<String>>,
    /// Items that can be selected in the current view, for "Select All".
    shown: RefCell<Vec<String>>,
    on_change: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Selection {
    pub fn new(
        ctx: &super::Ctx,
        header: &adw::HeaderBar,
        toolbar: &adw::ToolbarView,
    ) -> Rc<Self> {
        let toggle = gtk::ToggleButton::builder()
            .icon_name("selection-mode-symbolic")
            .tooltip_text(gettext("Select"))
            .build();
        super::widgets::a11y_from_tooltip(&toggle);
        header.pack_end(&toggle);
        let bar = gtk::ActionBar::new();
        bar.set_revealed(false);
        let label = gtk::Label::new(None);
        let all = super::widgets::labeled_button("edit-select-all-symbolic", &gettext("Select All"));
        all.set_tooltip_text(Some(&gettext("Select All")));
        let delete = super::widgets::labeled_button("user-trash-symbolic", &gettext("Delete"));
        delete.add_css_class("destructive-action");
        delete.set_tooltip_text(Some(&gettext("Delete the selected items")));
        bar.pack_start(&label);
        bar.pack_end(&delete);
        bar.pack_end(&all);
        toolbar.add_bottom_bar(&bar);
        // While selecting: Ctrl+A, Escape and Ctrl+Delete.
        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Local);
        let (a, t) = (all.clone(), toggle.clone());
        super::widgets::shortcut(&keys, "<Control>a", move || {
            if t.is_active() {
                a.emit_clicked();
            } else {
                t.set_active(true);
            }
        });
        let t = toggle.clone();
        super::widgets::shortcut(&keys, "Escape", move || t.set_active(false));
        let (d, t) = (delete.clone(), toggle.clone());
        super::widgets::shortcut(&keys, "<Control>Delete", move || {
            if t.is_active() && d.is_sensitive() {
                d.emit_clicked();
            }
        });
        toolbar.add_controller(keys);
        // Phones: icon-only buttons (even hidden, the bar takes their width).
        let buttons = [all.downgrade(), delete.downgrade()];
        ctx.on_layout(move |l| {
            let mut alive = false;
            for b in buttons.iter().filter_map(|b| b.upgrade()) {
                super::widgets::compact(&b, l >= super::Layout::Narrow);
                alive = true;
            }
            alive
        });
        let this = Rc::new(Self {
            toggle,
            bar,
            delete,
            label,
            selected: Default::default(),
            shown: Default::default(),
            on_change: Default::default(),
        });
        let w = Rc::downgrade(&this);
        this.toggle.connect_toggled(move |t| {
            if let Some(w) = w.upgrade() {
                w.selected.borrow_mut().clear();
                w.bar.set_revealed(t.is_active());
                w.update();
                w.changed();
            }
        });
        let w = Rc::downgrade(&this);
        all.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let shown = w.shown.borrow().clone();
                w.selected.borrow_mut().extend(shown);
                w.update();
                w.changed();
            }
        });
        this
    }

    /// Called to redraw the list when the mode or the selection changes.
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        *self.on_change.borrow_mut() = Some(Rc::new(f));
    }

    fn changed(&self) {
        let f = self.on_change.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }

    pub fn active(&self) -> bool {
        self.toggle.is_active()
    }

    /// State for list fingerprints: redraw when it changes.
    pub fn state(&self) -> String {
        let mut ids: Vec<String> = self.selected.borrow().iter().cloned().collect();
        ids.sort();
        format!("{}:{}", self.active(), ids.join(","))
    }

    /// Start a new view: rows add themselves with [`Self::check`].
    pub fn begin(&self) {
        self.shown.borrow_mut().clear();
    }

    /// A check box for the row of `id`, to add as a prefix.
    pub fn check(self: &Rc<Self>, id: &str) -> gtk::CheckButton {
        self.shown.borrow_mut().push(id.to_string());
        let check = gtk::CheckButton::builder()
            .active(self.selected.borrow().contains(id))
            .valign(gtk::Align::Center)
            .build();
        check.add_css_class("selection-mode");
        let w = Rc::downgrade(self);
        let id = id.to_string();
        check.connect_toggled(move |cb| {
            if let Some(w) = w.upgrade() {
                if cb.is_active() {
                    w.selected.borrow_mut().insert(id.clone());
                } else {
                    w.selected.borrow_mut().remove(&id);
                }
                w.update();
            }
        });
        check
    }

    /// Forget items that no longer exist.
    pub fn retain(&self, exists: impl Fn(&str) -> bool) {
        self.selected.borrow_mut().retain(|id| exists(id));
        self.update();
    }

    pub fn ids(&self) -> Vec<String> {
        self.selected.borrow().iter().cloned().collect()
    }

    /// Leave selection mode.
    pub fn finish(&self) {
        self.toggle.set_active(false);
    }

    fn update(&self) {
        let n = self.selected.borrow().len();
        self.label.set_text(
            &ngettext("{} selected", "{} selected", n as u32).replace("{}", &n.to_string()),
        );
        self.delete.set_sensitive(n > 0);
    }
}
