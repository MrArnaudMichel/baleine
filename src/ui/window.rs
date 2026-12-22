//! Main window: sidebar navigation, engine status, content navigation stack.

use super::{Ctx, widgets};
use crate::engine;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Containers,
    Images,
    Volumes,
    Networks,
    Builds,
    Hub,
    Engine,
}

impl Section {
    pub const ALL: [Section; 7] = [
        Section::Containers,
        Section::Images,
        Section::Volumes,
        Section::Networks,
        Section::Builds,
        Section::Hub,
        Section::Engine,
    ];

    pub fn title(self) -> String {
        match self {
            Section::Containers => gettext("Containers"),
            Section::Images => gettext("Images"),
            Section::Volumes => gettext("Volumes"),
            Section::Networks => gettext("Networks"),
            Section::Builds => gettext("Builds"),
            Section::Hub => gettext("Docker Hub"),
            Section::Engine => gettext("Engine"),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Section::Containers => "container-symbolic",
            Section::Images => "image-layers-symbolic",
            Section::Volumes => "volume-symbolic",
            Section::Networks => "network-symbolic",
            Section::Builds => "build-symbolic",
            Section::Hub => "hub-symbolic",
            Section::Engine => "engine-symbolic",
        }
    }

    fn index(self) -> usize {
        Section::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

struct Pages {
    containers: Rc<super::containers::ContainersPage>,
    images: Rc<super::images::ImagesPage>,
    volumes: Rc<super::volumes::VolumesPage>,
    networks: Rc<super::networks::NetworksPage>,
    builds: Rc<super::builds::BuildsPage>,
    hub: Rc<super::hub::HubPage>,
    engine: Rc<super::engine_page::EnginePage>,
}

impl Pages {
    fn page(&self, s: Section) -> adw::NavigationPage {
        match s {
            Section::Containers => self.containers.page.clone(),
            Section::Images => self.images.page.clone(),
            Section::Volumes => self.volumes.page.clone(),
            Section::Networks => self.networks.page.clone(),
            Section::Builds => self.builds.page.clone(),
            Section::Hub => self.hub.page.clone(),
            Section::Engine => self.engine.page.clone(),
        }
    }

    fn search_bar(&self, s: Section) -> Option<gtk::SearchBar> {
        match s {
            Section::Containers => Some(self.containers.search_bar.clone()),
            Section::Images => Some(self.images.search_bar.clone()),
            Section::Volumes => Some(self.volumes.search_bar.clone()),
            Section::Networks => Some(self.networks.search_bar.clone()),
            Section::Hub => {
                self.hub.focus();
                None
            }
            _ => None,
        }
    }
}

/// How to let the current user talk to a root Docker daemon.
const DOCKER_GROUP_COMMAND: &str = "sudo usermod -aG docker $USER";

pub struct Window {
    pub window: adw::ApplicationWindow,
    ctx: Rc<Ctx>,
    pages: Pages,
    split: adw::NavigationSplitView,
    sidebar_list: gtk::ListBox,
    content_stack: gtk::Stack,
    down_page: adw::StatusPage,
    down_start: gtk::Button,
    /// Shown instead of "Start Engine" when the socket exists but is not ours.
    perm_box: gtk::Box,
    denied_socket: RefCell<Option<String>>,
    podman_btn: gtk::Button,
    footer_dot: gtk::Image,
    footer_title: gtk::Label,
    footer_sub: gtk::Label,
    footer_button: gtk::Button,
    current: Cell<Section>,
    connected: Cell<bool>,
    connecting: Cell<bool>,
    events_task: RefCell<Option<glib::JoinHandle<()>>>,
    retry_source: RefCell<Option<glib::SourceId>>,
}

impl Window {
    pub fn new(app: &adw::Application) -> Rc<Self> {
        let settings = crate::config::get();
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Baleine")
            .default_width(settings.window_width)
            .default_height(settings.window_height)
            .maximized(settings.window_maximized)
            .width_request(360)
            .height_request(400)
            .build();

        let toasts = adw::ToastOverlay::new();
        let nav = adw::NavigationView::new();
        let ctx = Ctx::new(window.clone(), toasts.clone(), nav.clone());

        // ── Sidebar ──
        let sidebar_list = gtk::ListBox::new();
        sidebar_list.add_css_class("navigation-sidebar");
        for s in Section::ALL {
            let b = widgets::hbox(12);
            b.set_margin_top(2);
            b.set_margin_bottom(2);
            b.append(&gtk::Image::from_icon_name(s.icon()));
            let l = gtk::Label::new(Some(&s.title()));
            l.set_xalign(0.0);
            b.append(&l);
            let row = gtk::ListBoxRow::builder().child(&b).build();
            row.update_property(&[gtk::accessible::Property::Label(&s.title())]);
            sidebar_list.append(&row);
        }
        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&sidebar_list)
            .build();

        // Engine footer
        let footer = gtk::Box::new(gtk::Orientation::Vertical, 4);
        footer.add_css_class("engine-footer");
        let footer_row = widgets::hbox(8);
        let footer_dot = widgets::status_dot("status-exited");
        let footer_texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
        footer_texts.set_hexpand(true);
        let footer_title = gtk::Label::new(Some(&gettext("Connecting…")));
        footer_title.set_xalign(0.0);
        footer_title.add_css_class("heading");
        let footer_sub = widgets::ellipsized("");
        footer_sub.add_css_class("dim-label");
        footer_sub.add_css_class("caption");
        footer_texts.append(&footer_title);
        footer_texts.append(&footer_sub);
        let footer_button =
            widgets::icon_button("media-playback-start-symbolic", &gettext("Start Engine"));
        footer_button.set_visible(false);
        footer_row.append(&footer_dot);
        footer_row.append(&footer_texts);
        footer_row.append(&footer_button);
        footer_row.append(&engine_switcher());
        footer.append(&footer_row);
        ctx.usage_label.set_xalign(0.0);
        ctx.usage_label.add_css_class("caption");
        ctx.usage_label.add_css_class("stat-mini");
        ctx.usage_label.set_visible(false);
        let usage_button = gtk::Button::builder()
            .child(&ctx.usage_label)
            .action_name("win.usage")
            .tooltip_text(gettext("Resource Usage"))
            .css_classes(["flat", "usage-button"])
            .build();
        ctx.usage_label
            .bind_property("visible", &usage_button, "visible")
            .sync_create()
            .build();
        footer.append(&usage_button);

        let sidebar_header = adw::HeaderBar::new();
        sidebar_header.set_title_widget(Some(&adw::WindowTitle::new("Baleine", "")));
        let menu = gio::Menu::new();
        let section1 = gio::Menu::new();
        section1.append(Some(&gettext("Pull Image…")), Some("win.pull"));
        section1.append(Some(&gettext("Run Container…")), Some("win.run"));
        section1.append(Some(&gettext("Open Compose File…")), Some("win.compose"));
        section1.append(Some(&gettext("Resource Usage")), Some("win.usage"));
        section1.append(Some(&gettext("Refresh")), Some("win.refresh"));
        menu.append_section(None, &section1);
        let section2 = gio::Menu::new();
        section2.append(Some(&gettext("_Preferences")), Some("app.preferences"));
        section2.append(Some(&gettext("_Keyboard Shortcuts")), Some("app.shortcuts"));
        section2.append(Some(&gettext("_Help")), Some("app.help"));
        section2.append(Some(&gettext("_About Baleine")), Some("app.about"));
        menu.append_section(None, &section2);
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .primary(true)
            .tooltip_text(gettext("Main Menu"))
            .build();
        widgets::a11y_from_tooltip(&menu_button);
        sidebar_header.pack_end(&menu_button);
        sidebar_header.pack_end(&ctx.tasks.button);

        let sidebar_toolbar = adw::ToolbarView::new();
        sidebar_toolbar.add_top_bar(&sidebar_header);
        sidebar_toolbar.set_content(Some(&sidebar_scroll));
        sidebar_toolbar.add_bottom_bar(&footer);
        let sidebar_page = adw::NavigationPage::builder()
            .title("Baleine")
            .tag("sidebar")
            .child(&sidebar_toolbar)
            .build();

        // ── Content ──
        let down_page = widgets::status_page(
            "engine-symbolic",
            &gettext("Container Engine Not Running"),
            &gettext("Baleine could not reach Docker or Podman."),
        );
        let down_buttons = gtk::Box::new(gtk::Orientation::Vertical, 12);
        down_buttons.set_halign(gtk::Align::Center);
        let start_btn = widgets::pill_button(&gettext("Start Engine"), true);
        // Secondary actions, shown as discreet links in both states.
        let links = widgets::hbox(6);
        links.set_halign(gtk::Align::Center);
        links.set_margin_top(6);
        let retry_btn = gtk::Button::with_label(&gettext("Retry"));
        retry_btn.add_css_class("flat");
        let prefs_btn = gtk::Button::with_label(&gettext("Connection Settings"));
        prefs_btn.add_css_class("flat");
        prefs_btn.set_action_name(Some("app.preferences"));
        links.append(&retry_btn);
        links.append(&prefs_btn);

        // Permission problem: one click to fix it, Podman as an alternative,
        // the manual way folded away.
        let perm_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
        perm_box.set_visible(false);
        perm_box.set_halign(gtk::Align::Center);
        let grant_btn = widgets::pill_button(&gettext("Allow Access"), true);
        grant_btn.set_halign(gtk::Align::Center);
        let grant_note = widgets::dim_label(&gettext("Your password will be asked once."));
        grant_note.add_css_class("caption");
        grant_note.set_margin_bottom(6);
        let podman_btn = widgets::pill_button(&gettext("Use Podman Instead"), false);
        podman_btn.set_halign(gtk::Align::Center);
        podman_btn.set_visible(false);
        podman_btn.set_tooltip_text(Some(&gettext(
            "Enable Podman’s rootless socket (podman.socket) and connect to it",
        )));

        let manual = gtk::Box::new(gtk::Orientation::Vertical, 8);
        manual.set_margin_top(8);
        let manual_text = widgets::dim_label(&gettext(
            "Run this command in a terminal, then log out and back in:",
        ));
        manual_text.set_wrap(true);
        let cmd_row = widgets::hbox(6);
        cmd_row.add_css_class("card");
        cmd_row.set_halign(gtk::Align::Center);
        let cmd_label = gtk::Label::new(Some(DOCKER_GROUP_COMMAND));
        cmd_label.add_css_class("monospace");
        cmd_label.set_selectable(true);
        cmd_label.set_margin_start(12);
        cmd_label.set_margin_top(8);
        cmd_label.set_margin_bottom(8);
        let copy_btn = widgets::icon_button("edit-copy-symbolic", &gettext("Copy"));
        copy_btn.add_css_class("flat");
        copy_btn.set_valign(gtk::Align::Center);
        copy_btn.set_margin_end(6);
        cmd_row.append(&cmd_label);
        cmd_row.append(&copy_btn);
        let warn = widgets::dim_label(&gettext(
            "Members of the “docker” group have root-equivalent rights. Rootless Docker or Podman avoid this.",
        ));
        warn.add_css_class("caption");
        warn.set_wrap(true);
        warn.set_max_width_chars(60);
        warn.set_justify(gtk::Justification::Center);
        manual.append(&manual_text);
        manual.append(&cmd_row);
        manual.append(&warn);
        let expander = gtk::Expander::new(Some(&gettext("Do It Manually")));
        expander.set_halign(gtk::Align::Center);
        expander.set_child(Some(&manual));

        perm_box.append(&grant_btn);
        perm_box.append(&grant_note);
        perm_box.append(&podman_btn);
        perm_box.append(&expander);
        down_buttons.append(&perm_box);
        down_buttons.append(&start_btn);
        down_buttons.append(&links);
        down_page.set_child(Some(&down_buttons));
        let (down_nav, down_toolbar, _h) = widgets::nav_page(&gettext("Engine"), "down");
        down_toolbar.set_content(Some(&down_page));
        let down_view = adw::NavigationView::new();
        down_view.add(&down_nav);

        let connecting_page = widgets::spinner_page();
        let (conn_nav, conn_toolbar, _h) = widgets::nav_page(&gettext("Connecting"), "connecting");
        conn_toolbar.set_content(Some(&connecting_page));
        let conn_view = adw::NavigationView::new();
        conn_view.add(&conn_nav);

        let content_stack = gtk::Stack::new();
        content_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        content_stack.add_named(&conn_view, Some("connecting"));
        content_stack.add_named(&nav, Some("main"));
        content_stack.add_named(&down_view, Some("down"));
        content_stack.set_visible_child_name("connecting");

        let content_page = adw::NavigationPage::builder()
            .title(gettext("Containers"))
            .tag("content")
            .child(&content_stack)
            .build();

        let split = adw::NavigationSplitView::builder()
            .sidebar(&sidebar_page)
            .content(&content_page)
            .min_sidebar_width(210.0)
            .max_sidebar_width(270.0)
            .build();
        toasts.set_child(Some(&split));
        window.set_content(Some(&toasts));

        // Only one breakpoint applies at a time (the last added that
        // matches): each sets the whole layout, and pages follow it through
        // Ctx::on_layout instead of adding breakpoints of their own.
        for (width, layout) in [
            (720.0, super::Layout::Medium),
            (640.0, super::Layout::Compact),
            (500.0, super::Layout::Narrow),
        ] {
            let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                width,
                adw::LengthUnit::Sp,
            ));
            if layout >= super::Layout::Compact {
                bp.add_setter(&split, "collapsed", Some(&true.to_value()));
            }
            let c = ctx.clone();
            bp.connect_apply(move |_| c.set_layout(layout));
            let c = ctx.clone();
            bp.connect_unapply(move |_| {
                if c.layout() == layout {
                    c.set_layout(super::Layout::Wide);
                }
            });
            window.add_breakpoint(bp);
        }

        // ── Pages ──
        let pages = Pages {
            containers: super::containers::ContainersPage::new(ctx.clone()),
            images: super::images::ImagesPage::new(ctx.clone()),
            volumes: super::volumes::VolumesPage::new(ctx.clone()),
            networks: super::networks::NetworksPage::new(ctx.clone()),
            builds: super::builds::BuildsPage::new(ctx.clone()),
            hub: super::hub::HubPage::new(ctx.clone()),
            engine: super::engine_page::EnginePage::new(ctx.clone()),
        };

        let this = Rc::new(Self {
            window: window.clone(),
            ctx: ctx.clone(),
            pages,
            split,
            sidebar_list: sidebar_list.clone(),
            content_stack,
            down_page,
            down_start: start_btn.clone(),
            perm_box,
            denied_socket: RefCell::new(None),
            podman_btn: podman_btn.clone(),
            footer_dot,
            footer_title,
            footer_sub,
            footer_button: footer_button.clone(),
            current: Cell::new(Section::Containers),
            connected: Cell::new(false),
            connecting: Cell::new(false),
            events_task: RefCell::new(None),
            retry_source: RefCell::new(None),
        });

        let w = Rc::downgrade(&this);
        sidebar_list.connect_row_activated(move |_, row| {
            if let Some(w) = w.upgrade() {
                let idx = row.index().max(0) as usize;
                w.show_section(Section::ALL[idx.min(Section::ALL.len() - 1)]);
                w.split.set_show_content(true);
            }
        });

        let w = Rc::downgrade(&this);
        *ctx.navigate.borrow_mut() = Some(Rc::new(move |s| {
            if let Some(w) = w.upgrade() {
                w.show_section(s);
            }
        }));
        let w = Rc::downgrade(&this);
        *ctx.search_in.borrow_mut() = Some(Rc::new(move |s, text| {
            let Some(w) = w.upgrade() else { return };
            w.show_section(s);
            if let Some(bar) = w.pages.search_bar(s) {
                bar.set_search_mode(true);
                if let Some(entry) = bar
                    .child()
                    .and_downcast::<adw::Clamp>()
                    .and_then(|c| c.child())
                    .and_downcast::<gtk::SearchEntry>()
                {
                    entry.set_text(&text);
                    entry.set_position(-1);
                }
            }
        }));
        let w = Rc::downgrade(&this);
        *ctx.reconnect.borrow_mut() = Some(Rc::new(move || {
            if let Some(w) = w.upgrade() {
                w.connect();
            }
        }));

        let w = Rc::downgrade(&this);
        *ctx.engine_control.borrow_mut() = Some(Rc::new(move |start| {
            if let Some(w) = w.upgrade() {
                if start {
                    w.start_engine()
                } else {
                    w.stop_engine()
                }
            }
        }));
        let w = Rc::downgrade(&this);
        let start = move || {
            if let Some(w) = w.upgrade() {
                w.start_engine();
            }
        };
        let s2 = start.clone();
        start_btn.connect_clicked(move |_| s2());
        footer_button.connect_clicked(move |_| start());
        let w = Rc::downgrade(&this);
        copy_btn.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.ctx.copy(DOCKER_GROUP_COMMAND);
            }
        });
        let w = Rc::downgrade(&this);
        grant_btn.connect_clicked(move |b| {
            if let Some(w) = w.upgrade() {
                w.grant_access(b.clone());
            }
        });
        let w = Rc::downgrade(&this);
        podman_btn.connect_clicked(move |b| {
            if let Some(w) = w.upgrade() {
                b.set_sensitive(false);
                w.use_podman(b.clone());
            }
        });
        let w = Rc::downgrade(&this);
        retry_btn.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.connect();
            }
        });

        this.setup_actions();
        this.save_size_on_close();
        this.show_section(Section::Containers);
        this.sidebar_list
            .select_row(this.sidebar_list.row_at_index(0).as_ref());
        this.connect();
        this
    }

    fn setup_actions(self: &Rc<Self>) {
        let group = gio::SimpleActionGroup::new();
        let w = Rc::downgrade(self);
        widgets::add_action(&group, "refresh", move || {
            if let Some(w) = w.upgrade() {
                if w.connected.get() {
                    w.ctx.refresh_all();
                } else {
                    w.connect();
                }
            }
        });
        let ctx = self.ctx.clone();
        widgets::add_action(&group, "pull", move || super::dialogs::pull_prompt(&ctx));
        let ctx = self.ctx.clone();
        widgets::add_action(&group, "run", move || super::run_dialog::open(&ctx, None));
        let ctx = self.ctx.clone();
        widgets::add_action(&group, "compose", move || super::compose::open_file(&ctx));
        let ctx = self.ctx.clone();
        widgets::add_action(&group, "palette", move || super::palette::open(&ctx));
        let ctx = self.ctx.clone();
        widgets::add_action(&group, "usage", move || {
            if ctx.engine.borrow().is_some() {
                super::stats::open_overview(&ctx);
            }
        });
        // Open the compose project of a file given as parameter.
        let ctx = self.ctx.clone();
        let open_path = gio::SimpleAction::new("compose-path", Some(glib::VariantTy::STRING));
        open_path.connect_activate(move |_, v| {
            if let Some(path) = v.and_then(|v| v.get::<String>()) {
                super::compose::open(
                    &ctx,
                    crate::api::compose::ComposeProject::from_file(std::path::Path::new(&path)),
                );
            }
        });
        group.add_action(&open_path);
        let w = Rc::downgrade(self);
        widgets::add_action(&group, "search", move || {
            if let Some(w) = w.upgrade()
                && let Some(bar) = w.pages.search_bar(w.current.get())
            {
                bar.set_search_mode(!bar.is_search_mode());
            }
        });
        let w = Rc::downgrade(self);
        let section = gio::SimpleAction::new("section", Some(glib::VariantTy::INT32));
        section.connect_activate(move |_, v| {
            if let (Some(w), Some(i)) = (w.upgrade(), v.and_then(|v| v.get::<i32>()))
                && let Some(s) = Section::ALL.get(i as usize)
            {
                w.show_section(*s);
                w.split.set_show_content(true);
            }
        });
        group.add_action(&section);

        // "auto", "context:<name>" or "host:<address>", from the engine switcher.
        let target = gio::SimpleAction::new_stateful(
            "engine",
            Some(glib::VariantTy::STRING),
            &current_engine_target().to_variant(),
        );
        let w = Rc::downgrade(self);
        target.connect_activate(move |a, v| {
            let (Some(w), Some(v)) = (w.upgrade(), v.and_then(|v| v.get::<String>())) else {
                return;
            };
            a.set_state(&v.to_variant());
            crate::config::update(|s| {
                if let Some(name) = v.strip_prefix("context:") {
                    s.connection = "context".into();
                    s.context = name.into();
                } else if let Some(host) = v.strip_prefix("host:") {
                    s.connection = "host".into();
                    s.host = host.into();
                } else {
                    s.connection = "auto".into();
                }
            });
            w.connect();
        });
        // Keep the radio marks right when the connection changes elsewhere.
        let t = target.clone();
        widgets::add_action(&group, "engine-sync", move || {
            t.set_state(&current_engine_target().to_variant());
        });
        group.add_action(&target);
        self.window.insert_action_group("win", Some(&group));

        if let Some(app) = self.window.application() {
            app.set_accels_for_action("win.refresh", &["F5", "<Control>r"]);
            app.set_accels_for_action("win.pull", &["<Control>p"]);
            app.set_accels_for_action("win.run", &["<Control>n"]);
            app.set_accels_for_action("win.compose", &["<Control>o"]);
            app.set_accels_for_action("win.usage", &["<Control><Shift>u"]);
            app.set_accels_for_action("win.search", &["<Control>f"]);
            app.set_accels_for_action("win.palette", &["<Control>k"]);
            for i in 0..Section::ALL.len() {
                let target = (i as i32).to_variant();
                let detailed = gio::Action::print_detailed_name("win.section", Some(&target));
                app.set_accels_for_action(&detailed, &[&format!("<Alt>{}", i + 1)]);
            }
        }
    }

    fn save_size_on_close(self: &Rc<Self>) {
        self.window.connect_close_request(|w| {
            let (width, height) = w.default_size();
            let maximized = w.is_maximized();
            crate::config::update(|s| {
                if !maximized {
                    s.window_width = width;
                    s.window_height = height;
                }
                s.window_maximized = maximized;
            });
            glib::Propagation::Proceed
        });
    }

    pub fn ctx(&self) -> Rc<Ctx> {
        self.ctx.clone()
    }

    pub fn set_charts_visible(&self, v: bool) {
        self.pages.containers.set_cards_visible(v);
    }

    pub fn show_section(&self, s: Section) {
        self.current.set(s);
        let page = self.pages.page(s);
        self.ctx.nav.replace(&[page]);
        if let Some(row) = self.sidebar_list.row_at_index(s.index() as i32)
            && !row.is_selected()
        {
            self.sidebar_list.select_row(Some(&row));
        }
        if let Some(content) = self.split.content() {
            content.set_title(&s.title());
        }
    }

    fn set_footer(&self, class: &str, title: &str, sub: &str, show_start: bool) {
        for c in [
            "status-running",
            "status-exited",
            "status-paused",
            "status-unhealthy",
            "status-restarting",
        ] {
            self.footer_dot.remove_css_class(c);
        }
        self.footer_dot.add_css_class(class);
        self.footer_title.set_text(title);
        self.footer_sub.set_text(sub);
        self.footer_sub.set_tooltip_text(Some(sub));
        self.footer_button.set_visible(show_start);
    }

    /// (Re)connect to the engine according to the settings.
    pub fn connect(self: &Rc<Self>) {
        self.connect_with(false);
    }

    /// `quiet`: background retry while the "engine down" page is shown; keep
    /// that page and its footer instead of flashing the spinner every 5 s.
    fn connect_with(self: &Rc<Self>, quiet: bool) {
        if self.connecting.replace(true) {
            return;
        }
        if let Some(id) = self.retry_source.borrow_mut().take() {
            id.remove();
        }
        if !quiet {
            if !self.connected.get() {
                self.content_stack.set_visible_child_name("connecting");
            }
            self.set_footer("status-restarting", &gettext("Connecting…"), "", false);
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            let req = engine::ConnectionRequest::from_settings();
            let res = crate::runtime::run(engine::connect(req)).await;
            this.connecting.set(false);
            match res {
                Ok(info) => this.on_connected(info),
                Err(e) => {
                    let denied = e
                        .downcast_ref::<engine::PermissionDenied>()
                        .map(|p| p.socket.clone());
                    this.show_down(&format!("{e:#}"), denied);
                }
            }
        });
    }

    fn on_connected(self: &Rc<Self>, info: engine::EngineInfo) {
        let was_connected = self.connected.replace(true);
        let product = if info.is_podman() { "Podman" } else { "Docker" };
        let title = gettext("{} running").replace("{}", product);
        let sub = format!(
            "v{} · {}",
            info.version,
            info.host.trim_start_matches("unix://")
        );
        self.set_footer("status-running", &title, &sub, false);
        *self.ctx.engine.borrow_mut() = Some(info);
        if !was_connected {
            glib::spawn_future_local(async {
                let _ = crate::runtime::run(crate::api::remove_stale_helpers()).await;
            });
        }
        self.content_stack.set_visible_child_name("main");
        self.ctx.usage_label.set_visible(true);
        self.start_events();
        self.ctx.refresh_all();
        if !was_connected {
            self.start_health_check();
        }
    }

    fn on_disconnected(self: &Rc<Self>, error: &str) {
        self.show_down(error, None);
    }

    /// Ask for the administrator password and give the user access to the
    /// engine socket, then connect.
    fn grant_access(self: &Rc<Self>, button: gtk::Button) {
        let Some(socket) = self.denied_socket.borrow().clone() else {
            return;
        };
        button.set_sensitive(false);
        let this = self.clone();
        glib::spawn_future_local(async move {
            let res =
                crate::runtime::run(async move { engine::grant_socket_access(&socket).await })
                    .await;
            button.set_sensitive(true);
            match res {
                Ok(engine::GrantResult::Cancelled) => {}
                Ok(engine::GrantResult::Granted) => {
                    let req = engine::ConnectionRequest::from_settings();
                    match crate::runtime::run(engine::connect(req)).await {
                        Ok(info) => {
                            this.ctx.toast(&gettext("Access granted"));
                            this.on_connected(info);
                        }
                        Err(_) => this
                            .ctx
                            .toast(&gettext("Access granted. Log out and back in to finish.")),
                    }
                }
                Err(e) => this.ctx.error(&gettext("Cannot grant access"), &e),
            }
        });
    }

    /// Enable Podman's user socket on the host, then reconnect (automatic
    /// mode tries it after the Docker socket).
    fn use_podman(self: &Rc<Self>, button: gtk::Button) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let res = crate::runtime::run(engine::enable_podman_socket()).await;
            button.set_sensitive(true);
            match res {
                Ok(_) => {
                    crate::config::update(|s| s.connection = "auto".into());
                    this.ctx.toast(&gettext("Podman socket enabled"));
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(500),
                        move || this.connect(),
                    );
                }
                Err(e) => this
                    .ctx
                    .error(&gettext("Cannot enable the Podman socket"), &e),
            }
        });
    }

    /// Show the "engine unreachable" page. `denied` is the socket path when
    /// the engine runs but the user is not allowed to talk to it.
    fn show_down(self: &Rc<Self>, error: &str, denied: Option<String>) {
        self.connected.set(false);
        engine::disconnect();
        *self.ctx.engine.borrow_mut() = None;
        if let Some(t) = self.events_task.borrow_mut().take() {
            t.abort();
        }
        self.ctx.usage_label.set_visible(false);
        *self.denied_socket.borrow_mut() = denied.clone();
        if let Some(socket) = &denied {
            self.set_footer(
                "status-unhealthy",
                &gettext("Permission denied"),
                socket,
                false,
            );
            self.down_page.set_title(&gettext("Permission Needed"));
            self.down_page.set_description(Some(&gettext(
                "Docker is running, but your account is not allowed to use it yet.",
            )));
            let this = self.clone();
            glib::spawn_future_local(async move {
                let available = crate::runtime::run(async { Ok(engine::podman_available().await) })
                    .await
                    .unwrap_or(false);
                this.podman_btn.set_visible(available);
            });
        } else {
            self.set_footer("status-exited", &gettext("Engine stopped"), error, true);
            self.down_page
                .set_title(&gettext("Container Engine Not Running"));
            self.down_page.set_description(Some(&format!(
                "{}\n\n<small>{}</small>",
                gettext("Baleine could not reach Docker or Podman. Start the engine, or check the connection settings."),
                crate::format::esc(error)
            )));
        }
        self.perm_box.set_visible(denied.is_some());
        self.down_start.set_visible(denied.is_none());
        self.content_stack.set_visible_child_name("down");
        // Retry quietly every 5 seconds.
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || {
            if let Some(w) = w.upgrade() {
                w.retry_source.borrow_mut().take();
                if !w.connected.get() {
                    w.connect_with(true);
                }
            }
        });
        if let Some(old) = self.retry_source.borrow_mut().replace(id) {
            old.remove();
        }
    }

    /// Ping the engine now and then to notice when it goes away. The event
    /// stream breaking usually tells first; this is only a safety net.
    fn start_health_check(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_secs(30), move || {
            let Some(w) = w.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !w.connected.get() {
                return glib::ControlFlow::Break;
            }
            let w2 = w.clone();
            glib::spawn_future_local(async move {
                let r = crate::runtime::run(async {
                    engine::docker()?.ping().await.map_err(anyhow::Error::from)
                })
                .await;
                if let Err(e) = r
                    && w2.connected.get()
                {
                    w2.on_disconnected(&format!("{e:#}"));
                }
            });
            glib::ControlFlow::Continue
        });
    }

    fn start_events(self: &Rc<Self>) {
        if let Some(t) = self.events_task.borrow_mut().take() {
            t.abort();
        }
        let rx = crate::api::stream_events();
        let w = Rc::downgrade(self);
        let handle = glib::spawn_future_local(async move {
            while let Ok(ev) = rx.recv().await {
                let Some(w) = w.upgrade() else { return };
                match ev {
                    Ok(ev) => {
                        w.ctx.schedule_refresh();
                        w.notify(&ev);
                    }
                    Err(_) => {
                        // The stream broke: check the connection.
                        glib::timeout_add_local_once(
                            std::time::Duration::from_secs(2),
                            move || {
                                if w.connected.get() {
                                    w.connect();
                                }
                            },
                        );
                        return;
                    }
                }
            }
        });
        *self.events_task.borrow_mut() = Some(handle);
    }

    /// Desktop notification for noteworthy container events, when the window
    /// is not focused.
    fn notify(&self, ev: &crate::api::EngineEvent) {
        if ev.kind != "container" || !crate::config::get().notifications || self.window.is_active()
        {
            return;
        }
        let name = if ev.name.is_empty() {
            crate::format::short_id(&ev.id)
        } else {
            ev.name.clone()
        };
        let (title, body) = match ev.action.as_str() {
            "die" => {
                let code = ev.attributes.get("exitCode").cloned().unwrap_or_default();
                if code == "0" || code.is_empty() {
                    return;
                }
                (
                    gettext("Container exited with an error"),
                    gettext("{name} exited with code {code}")
                        .replace("{name}", &name)
                        .replace("{code}", &code),
                )
            }
            "oom" => (
                gettext("Container out of memory"),
                gettext("{} was killed by the OOM killer").replace("{}", &name),
            ),
            a if a.starts_with("health_status: unhealthy")
                || a == "health_status"
                    && ev
                        .attributes
                        .get("health_status")
                        .map(|s| s == "unhealthy")
                        .unwrap_or(false) =>
            {
                (
                    gettext("Container unhealthy"),
                    gettext("{} failed its health check").replace("{}", &name),
                )
            }
            _ => return,
        };
        let n = gio::Notification::new(&title);
        n.set_body(Some(&body));
        n.set_icon(&gio::ThemedIcon::new("fr.arnaudmichel.baleine"));
        let id = ev.id.to_variant();
        n.set_default_action_and_target_value("app.show-container", Some(&id));
        n.add_button_with_target_value(&gettext("Show Logs"), "app.show-container", Some(&id));
        n.add_button_with_target_value(&gettext("Restart"), "app.restart-container", Some(&id));
        if let Some(app) = self.window.application() {
            app.send_notification(Some(&format!("container-{}", ev.id)), &n);
        }
    }

    fn start_engine(self: &Rc<Self>) {
        let cmd = engine::start_command();
        self.set_footer("status-restarting", &gettext("Starting engine…"), "", false);
        let this = self.clone();
        glib::spawn_future_local(async move {
            match crate::runtime::run(engine::host_command(cmd)).await {
                Ok(_) => {
                    this.ctx.toast(&gettext("Engine started"));
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(800),
                        move || this.connect(),
                    );
                }
                Err(e) => {
                    this.ctx.error(&gettext("Cannot start the engine"), &e);
                    this.on_disconnected(&format!("{e:#}"));
                }
            }
        });
    }

    /// Stop the engine (from the Engine page).
    pub fn stop_engine(self: &Rc<Self>) {
        let cmd = engine::stop_command();
        let this = self.clone();
        glib::spawn_future_local(async move {
            match crate::runtime::run(engine::host_command(cmd)).await {
                Ok(_) => {
                    this.ctx.toast(&gettext("Engine stopped"));
                    this.on_disconnected(&gettext("Stopped by the user"));
                }
                Err(e) => this.ctx.error(&gettext("Cannot stop the engine"), &e),
            }
        });
    }
}

fn current_engine_target() -> String {
    let s = crate::config::get();
    match s.connection.as_str() {
        "context" => format!("context:{}", s.context),
        "host" => format!("host:{}", s.host),
        _ => "auto".to_string(),
    }
}

/// A footer button listing the engines Baleine can switch to: automatic
/// detection, the Docker contexts and the detected sockets.
fn engine_switcher() -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .icon_name("network-server-symbolic")
        .tooltip_text(gettext("Switch Engine"))
        .valign(gtk::Align::Center)
        .direction(gtk::ArrowType::Up)
        .build();
    widgets::a11y_from_tooltip(&button);
    button.add_css_class("flat");
    button.set_create_popup_func(|b| {
        // The radio marks follow the state of win.engine: bring it up to date.
        let _ = b.activate_action("win.engine-sync", None);
        let item = |label: &str, target: String| {
            let i = gio::MenuItem::new(Some(label), None);
            i.set_action_and_target_value(Some("win.engine"), Some(&target.to_variant()));
            i
        };
        let menu = gio::Menu::new();
        let auto = gio::Menu::new();
        auto.append_item(&item(&gettext("Automatic"), "auto".into()));
        menu.append_section(None, &auto);
        let contexts = gio::Menu::new();
        for c in crate::engine::list_contexts() {
            if c.name != "default" {
                contexts.append_item(&item(&c.name, format!("context:{}", c.name)));
            }
        }
        if contexts.n_items() > 0 {
            menu.append_section(Some(&gettext("Docker Contexts")), &contexts);
        }
        let sockets = gio::Menu::new();
        for (name, path) in crate::engine::existing_sockets() {
            let addr = format!("unix://{}", path.display());
            sockets.append_item(&item(
                &format!("{name} — {}", path.display()),
                format!("host:{addr}"),
            ));
        }
        if sockets.n_items() > 0 {
            menu.append_section(Some(&gettext("Detected Sockets")), &sockets);
        }
        let more = gio::Menu::new();
        more.append(
            Some(&gettext("Connection Settings…")),
            Some("app.preferences"),
        );
        menu.append_section(None, &more);
        b.set_menu_model(Some(&menu));
    });
    button
}
