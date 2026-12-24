//! User interface. Pages are plain Rust structs composed of GTK/libadwaita
//! widgets; they share a [`Ctx`] giving access to the window, toasts and the
//! content navigation stack.

pub mod builds;
pub mod compose;
pub mod container_details;
pub mod containers;
pub mod dialogs;
pub mod engine_page;
pub mod files;
pub mod history;
pub mod hub;
pub mod image_details;
pub mod images;
pub mod logs;
pub mod networks;
pub mod palette;
pub mod preferences;
pub mod registries;
pub mod run_dialog;
pub mod scan;
pub mod secrets;
pub mod selection;
pub mod stats;
pub mod tasks;
pub mod terminal;
pub mod volumes;
pub mod welcome;
pub mod widgets;
pub mod window;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

/// Shared window context handed to every page.
#[allow(clippy::type_complexity)]
pub struct Ctx {
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
    pub nav: adw::NavigationView,
    refreshers: RefCell<Vec<(gtk::Widget, Rc<dyn Fn()>)>>,
    refresh_pending: Cell<bool>,
    pub engine: RefCell<Option<crate::engine::EngineInfo>>,
    /// Called to jump to another section (set by the window).
    pub navigate: RefCell<Option<Rc<dyn Fn(window::Section)>>>,
    /// Called to show a section with a search (set by the window).
    pub search_in: RefCell<Option<Rc<dyn Fn(window::Section, String)>>>,
    /// Called when the connection is lost or must be re-established.
    pub reconnect: RefCell<Option<Rc<dyn Fn()>>>,
    /// Aggregated container resource usage shown in the sidebar footer.
    pub usage_label: gtk::Label,
    /// Start (true) or stop (false) the engine through host commands.
    pub engine_control: RefCell<Option<Rc<dyn Fn(bool)>>>,
    /// Long-running operations, shown in the sidebar header.
    pub tasks: Rc<tasks::TaskList>,
    /// Resource usage of the containers over the last hour.
    pub history: Rc<history::UsageHistory>,
    /// Window width class, see [`Layout`].
    layout: Cell<Layout>,
    layout_listeners: RefCell<Vec<Box<dyn Fn(Layout) -> bool>>>,
    /// Detail pages pushed on the navigation stack, kept alive while present.
    alive: RefCell<Vec<(adw::NavigationPage, Rc<dyn std::any::Any>)>>,
}

/// How much room the window has, from its breakpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layout {
    Wide,
    /// At most 720 sp: tabs move to the bottom.
    Medium,
    /// At most 640 sp: the sidebar folds.
    Compact,
    /// At most 500 sp (phones): secondary content hides, buttons lose
    /// their labels.
    Narrow,
}

impl Ctx {
    pub fn layout(&self) -> Layout {
        self.layout.get()
    }

    /// Call `f` with the layout now and whenever it changes, while it
    /// returns true (return false once its widgets are gone).
    pub fn on_layout(&self, f: impl Fn(Layout) -> bool + 'static) {
        if f(self.layout.get()) {
            self.layout_listeners.borrow_mut().push(Box::new(f));
        }
    }

    pub fn set_layout(&self, l: Layout) {
        if self.layout.replace(l) != l {
            // Listeners may add listeners: call them outside the borrow.
            let listeners = std::mem::take(&mut *self.layout_listeners.borrow_mut());
            let kept: Vec<_> = listeners.into_iter().filter(|f| f(l)).collect();
            let mut current = self.layout_listeners.borrow_mut();
            let added = std::mem::take(&mut *current);
            *current = kept;
            current.extend(added);
        }
    }

    pub fn new(
        window: adw::ApplicationWindow,
        toasts: adw::ToastOverlay,
        nav: adw::NavigationView,
    ) -> Rc<Self> {
        let ctx = Rc::new(Self {
            window,
            toasts,
            nav,
            refreshers: RefCell::new(Vec::new()),
            refresh_pending: Cell::new(false),
            engine: RefCell::new(None),
            navigate: RefCell::new(None),
            search_in: RefCell::new(None),
            reconnect: RefCell::new(None),
            usage_label: gtk::Label::new(None),
            engine_control: RefCell::new(None),
            tasks: tasks::TaskList::new(),
            history: Default::default(),
            layout: Cell::new(Layout::Wide),
            layout_listeners: RefCell::new(Vec::new()),
            alive: RefCell::new(Vec::new()),
        });
        let weak = Rc::downgrade(&ctx);
        let prune = move |nav: &adw::NavigationView| {
            if let Some(ctx) = weak.upgrade() {
                let stack = nav.navigation_stack();
                let n = stack.n_items();
                let present: Vec<adw::NavigationPage> = (0..n)
                    .filter_map(|i| stack.item(i).and_downcast::<adw::NavigationPage>())
                    .collect();
                ctx.alive.borrow_mut().retain(|(p, _)| present.contains(p));
            }
        };
        let p2 = prune.clone();
        ctx.nav.connect_popped(move |nav, _| p2(nav));
        ctx.nav.connect_replaced(move |nav| prune(nav));
        ctx
    }

    /// Push a page and keep `owner` alive until the page leaves the stack.
    pub fn push_owned(&self, page: &adw::NavigationPage, owner: Rc<dyn std::any::Any>) {
        self.alive.borrow_mut().push((page.clone(), owner));
        self.nav.push(page);
    }

    pub fn toast(&self, msg: &str) {
        let t = adw::Toast::new(msg);
        t.set_timeout(3);
        self.toasts.add_toast(t);
    }

    /// Show an error as a toast with a "Details" button opening the full text.
    pub fn error(&self, context: &str, err: &anyhow::Error) {
        let full = format!("{err:#}");
        eprintln!("baleine: {context}: {full}");
        let first = short_error(full.lines().next().unwrap_or_default());
        let short: String = if first.chars().count() > 90 {
            format!("{}…", first.chars().take(90).collect::<String>())
        } else {
            first.to_string()
        };
        let t = adw::Toast::new(&format!("{context}: {short}"));
        t.set_timeout(6);
        t.set_use_markup(false);
        t.set_button_label(Some(&gettext("Details")));
        let window = self.window.clone();
        let heading = context.to_string();
        t.connect_button_clicked(move |_| {
            let d = adw::AlertDialog::new(Some(&heading), Some(&full));
            d.add_response("close", &gettext("Close"));
            d.present(Some(&window));
        });
        self.toasts.add_toast(t);
    }

    /// Register a refresh function, run when the engine state changes. It only
    /// runs while `widget` is mapped; pages also refresh when they are shown.
    pub fn add_refresher(&self, widget: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
        self.refreshers
            .borrow_mut()
            .push((widget.clone().upcast(), Rc::new(f)));
    }

    /// Refresh every visible page now.
    pub fn refresh_all(&self) {
        let list: Vec<_> = self
            .refreshers
            .borrow()
            .iter()
            .map(|(w, f)| (w.clone(), f.clone()))
            .collect();
        for (w, f) in list {
            if w.is_mapped() {
                f();
            }
        }
    }

    /// Refresh soon, coalescing bursts of engine events.
    pub fn schedule_refresh(self: &Rc<Self>) {
        if self.refresh_pending.replace(true) {
            return;
        }
        let ctx = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
            if let Some(ctx) = ctx.upgrade() {
                ctx.refresh_pending.set(false);
                ctx.refresh_all();
            }
        });
    }

    /// Run `fut` on the Tokio runtime, then `on_ok` on the GTK thread. Errors
    /// are shown as toasts prefixed with `what`.
    pub fn spawn<T, F>(
        self: &Rc<Self>,
        what: impl Into<String>,
        fut: F,
        on_ok: impl FnOnce(T) + 'static,
    ) where
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
        T: Send + 'static,
    {
        let what = what.into();
        let ctx = self.clone();
        glib::spawn_future_local(async move {
            match crate::runtime::run(fut).await {
                Ok(v) => on_ok(v),
                Err(e) => ctx.error(&what, &e),
            }
        });
    }

    /// Like [`Ctx::spawn`] for a long operation: it is listed in the
    /// operations popover under `title` and can be cancelled from there.
    /// Nothing is shown when the user cancels it.
    pub fn spawn_task<T, F>(
        self: &Rc<Self>,
        what: impl Into<String>,
        title: &str,
        fut: F,
        on_ok: impl FnOnce(T) + 'static,
    ) where
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
        T: Send + 'static,
    {
        let what = what.into();
        let (fut, abort) = crate::runtime::abortable(fut);
        let task = self
            .tasks
            .start(title, Some(Box::new(move || abort.abort())));
        task.set_status(&gettext("In progress…"));
        // Stops by itself once the task is done.
        {
            let task = Rc::downgrade(&task);
            glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
                match task.upgrade() {
                    Some(t) if !t.is_done() => {
                        t.set_fraction(None);
                        glib::ControlFlow::Continue
                    }
                    _ => glib::ControlFlow::Break,
                }
            });
        }
        let ctx = self.clone();
        let title = title.to_string();
        glib::spawn_future_local(async move {
            let result = fut.await;
            task.finish();
            match result {
                Ok(v) => {
                    ctx.notify_done(&title, None);
                    on_ok(v)
                }
                Err(e) if e.is::<crate::runtime::Cancelled>() => {}
                Err(e) => {
                    ctx.notify_done(&title, Some(&what));
                    ctx.error(&what, &e)
                }
            }
        });
    }

    /// Tell the desktop that a long task ended, if the window is in the
    /// background (a toast would go unseen). `failed` is the error title.
    fn notify_done(&self, title: &str, failed: Option<&str>) {
        if self.window.is_active() || !crate::config::get().notifications {
            return;
        }
        let Some(app) = self.window.application() else {
            return;
        };
        let n = gio::Notification::new(failed.unwrap_or(title));
        n.set_body(Some(&match failed {
            Some(_) => title.to_string(),
            None => gettext("Done"),
        }));
        n.set_icon(&gio::ThemedIcon::new("fr.arnaudmichel.baleine"));
        n.set_default_action("app.present");
        app.send_notification(None, &n);
    }

    /// Run an action that changes engine state; toast `done` on success, then refresh.
    pub fn act<F>(self: &Rc<Self>, what: impl Into<String>, fut: F, done: Option<String>)
    where
        F: Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let ctx = self.clone();
        self.spawn(what, fut, move |_| {
            if let Some(msg) = done {
                ctx.toast(&msg);
            }
            ctx.schedule_refresh();
        });
    }

    /// Ask for confirmation. Destructive confirmations can be disabled in Preferences.
    pub async fn confirm(
        &self,
        heading: &str,
        body: &str,
        action: &str,
        destructive: bool,
    ) -> bool {
        if destructive && !crate::config::get().confirm_delete {
            return true;
        }
        let d = adw::AlertDialog::new(Some(heading), Some(body));
        d.add_responses(&[("cancel", &gettext("Cancel")), ("ok", action)]);
        d.set_response_appearance(
            "ok",
            if destructive {
                adw::ResponseAppearance::Destructive
            } else {
                adw::ResponseAppearance::Suggested
            },
        );
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        d.choose_future(Some(&self.window)).await == "ok"
    }

    pub fn push(&self, page: &adw::NavigationPage) {
        self.nav.push(page);
    }

    pub fn go(&self, section: window::Section) {
        let f = self.navigate.borrow().clone();
        if let Some(f) = f {
            f(section);
        }
    }

    pub fn reconnect(&self) {
        let f = self.reconnect.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }

    pub fn copy(&self, text: &str) {
        self.window.clipboard().set_text(text);
        self.toast(&gettext("Copied to clipboard"));
    }

    pub fn open_uri(&self, uri: &str) {
        let launcher = gtk::UriLauncher::new(uri);
        let ctx_window = self.window.clone();
        launcher.launch(Some(&ctx_window), None::<&gtk::gio::Cancellable>, |r| {
            if let Err(e) = r {
                eprintln!("baleine: cannot open uri: {e}");
            }
        });
    }
}

/// The part of an engine error worth a toast: without bollard's "Docker
/// responded with status code 500:" (said of Podman too) nor the stages
/// Podman prefixes ("container create: running container create option:").
fn short_error(line: &str) -> &str {
    let mut s = line;
    if let Some(rest) = s.strip_prefix("Docker responded with status code ")
        && let Some((_, msg)) = rest.split_once(": ")
    {
        s = msg;
    }
    for prefix in ["container create: ", "running container create option: "] {
        s = s.strip_prefix(prefix).unwrap_or(s);
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_errors() {
        assert_eq!(
            super::short_error(
                "Docker responded with status code 500: container create: running container create option: names must match [a-zA-Z0-9][a-zA-Z0-9_.-]*: invalid argument"
            ),
            "names must match [a-zA-Z0-9][a-zA-Z0-9_.-]*: invalid argument"
        );
        assert_eq!(super::short_error("No such container"), "No such container");
    }
}
