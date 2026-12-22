//! Compose project page: start, stop, update a project from its compose file,
//! with the output of the Compose command line and the file itself.

use super::{Ctx, widgets};
use crate::api::{self, compose::ComposeProject};
use crate::engine::HostOutput;
use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct ComposePage {
    page: adw::NavigationPage,
    ctx: Rc<Ctx>,
    project: ComposeProject,
    services: gtk::ListBox,
    output: gtk::TextView,
    busy: Cell<bool>,
    buttons: RefCell<Vec<gtk::Widget>>,
    /// (id, service) of the project's containers.
    members: RefCell<Vec<(String, String)>>,
}

/// Ask for a compose file and open its project.
pub fn open_file(ctx: &Rc<Ctx>) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&gettext("Compose files")));
    for p in ["*.yaml", "*.yml"] {
        filter.add_pattern(p);
    }
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder()
        .title(gettext("Open a Compose File"))
        .filters(&filters)
        .build();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let Ok(file) = dialog.open_future(Some(&ctx.window)).await else {
            return;
        };
        if let Some(path) = file.path() {
            open(&ctx, ComposeProject::from_file(&path));
        }
    });
}

pub fn open(ctx: &Rc<Ctx>, project: ComposeProject) {
    let p = ComposePage::new(ctx.clone(), project);
    ctx.push_owned(&p.page.clone(), p);
}

impl ComposePage {
    fn new(ctx: Rc<Ctx>, project: ComposeProject) -> Rc<Self> {
        let file = project
            .main_file()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| project.working_dir.clone());
        let (page, toolbar, header) =
            widgets::nav_page(&project.name, &format!("compose-{}", project.name));
        header.set_title_widget(Some(&adw::WindowTitle::new(&project.name, &file)));

        let up = widgets::labeled_button("media-playback-start-symbolic", &gettext("_Up"));
        up.add_css_class("suggested-action");
        up.set_tooltip_text(Some(&gettext("Create and start the services (compose up)")));
        header.pack_start(&up);
        let down = widgets::labeled_button("media-playback-stop-symbolic", &gettext("_Down"));
        down.set_tooltip_text(Some(&gettext(
            "Stop and remove the containers and networks (compose down)",
        )));
        header.pack_start(&down);

        let menu = gio::Menu::new();
        let s1 = gio::Menu::new();
        s1.append(Some(&gettext("Pull Images")), Some("compose.pull"));
        s1.append(Some(&gettext("Pull and Recreate")), Some("compose.update"));
        s1.append(Some(&gettext("Build and Start")), Some("compose.build"));
        menu.append_section(None, &s1);
        let s2 = gio::Menu::new();
        s2.append(Some(&gettext("Restart")), Some("compose.restart"));
        s2.append(Some(&gettext("Stop")), Some("compose.stop"));
        menu.append_section(None, &s2);
        let s3 = gio::Menu::new();
        s3.append(
            Some(&gettext("Down and Delete Volumes")),
            Some("compose.down-volumes"),
        );
        menu.append_section(None, &s3);
        let more = widgets::menu_button(&menu, &gettext("More actions"));
        header.pack_end(&more);
        let logs =
            widgets::icon_button("text-x-generic-symbolic", &gettext("Logs of all services"));
        logs.set_action_name(Some("compose.logs"));
        header.pack_end(&logs);

        // Services
        let services = widgets::boxed_list();
        let services_group = adw::PreferencesGroup::builder()
            .title(gettext("Services"))
            .build();
        services_group.add(&services);

        // Output
        let (out_sw, output) = widgets::console();
        out_sw.set_min_content_height(200);
        let out_group = adw::PreferencesGroup::builder()
            .title(gettext("Output"))
            .build();
        out_group.add(&out_sw);

        // File
        let (file_sw, file_view) = widgets::console();
        file_view.set_wrap_mode(gtk::WrapMode::None);
        file_sw.set_min_content_height(240);
        let file_group = adw::PreferencesGroup::builder()
            .title(gettext("Compose File"))
            .description(&file)
            .build();
        let open_file = widgets::icon_button("document-open-symbolic", &gettext("Open in Editor"));
        open_file.add_css_class("flat");
        file_group.set_header_suffix(Some(&open_file));
        file_group.add(&file_sw);

        let body = widgets::vbox(24);
        body.append(&services_group);
        body.append(&out_group);
        body.append(&file_group);
        toolbar.set_content(Some(&widgets::page_body(&body)));

        let this = Rc::new(Self {
            page,
            ctx: ctx.clone(),
            project,
            services,
            output,
            busy: Cell::new(false),
            members: RefCell::new(Vec::new()),
            buttons: RefCell::new(vec![
                up.clone().upcast(),
                down.clone().upcast(),
                more.upcast(),
            ]),
        });

        let w = Rc::downgrade(&this);
        up.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.run(&["up", "-d"], gettext("Starting {}"));
            }
        });
        let w = Rc::downgrade(&this);
        down.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.run(&["down"], gettext("Stopping {}"));
            }
        });
        let group = gio::SimpleActionGroup::new();
        let w = Rc::downgrade(&this);
        widgets::add_action(&group, "logs", move || {
            if let Some(w) = w.upgrade() {
                w.show_logs();
            }
        });
        for (name, args, title) in [
            ("pull", &["pull"][..], gettext("Pulling {}")),
            (
                "update",
                &["up", "-d", "--pull", "always"][..],
                gettext("Updating {}"),
            ),
            (
                "build",
                &["up", "-d", "--build"][..],
                gettext("Building {}"),
            ),
            ("restart", &["restart"][..], gettext("Restarting {}")),
            ("stop", &["stop"][..], gettext("Stopping {}")),
        ] {
            let w = Rc::downgrade(&this);
            widgets::add_action(&group, name, move || {
                if let Some(w) = w.upgrade() {
                    w.run(args, title.clone());
                }
            });
        }
        let w = Rc::downgrade(&this);
        widgets::add_action(&group, "down-volumes", move || {
            let Some(w) = w.upgrade() else { return };
            glib::spawn_future_local(async move {
                if w.ctx
                    .confirm(
                        &gettext("Delete the Project Volumes?"),
                        &gettext(
                            "The containers, networks and named volumes of “{}” will be deleted, with the data stored in the volumes.",
                        )
                        .replace("{}", &w.project.name),
                        &gettext("Delete"),
                        true,
                    )
                    .await
                {
                    w.run(&["down", "--volumes"], gettext("Stopping {}"));
                }
            });
        });
        this.page.insert_action_group("compose", Some(&group));

        if let Some(path) = this.project.main_file() {
            let tv = file_view.clone();
            ctx.spawn(
                gettext("Cannot read the compose file"),
                api::compose::read_file(path.clone()),
                move |text| widgets::set_text(&tv, &text),
            );
            let ctx2 = ctx.clone();
            open_file.connect_clicked(move |_| {
                let file = gio::File::for_path(&path);
                let launcher = gtk::FileLauncher::new(Some(&file));
                launcher.launch(Some(&ctx2.window), None::<&gio::Cancellable>, |r| {
                    if let Err(e) = r {
                        eprintln!("baleine: cannot open the compose file: {e}");
                    }
                });
            });
        } else {
            open_file.set_visible(false);
            widgets::set_text(&file_view, &gettext("The compose file was not found."));
        }

        let w = Rc::downgrade(&this);
        ctx.add_refresher(&this.page, move || {
            if let Some(w) = w.upgrade() {
                w.refresh();
            }
        });
        this.refresh();
        this
    }

    fn refresh(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        let name = self.project.name.clone();
        self.ctx.spawn(
            gettext("Cannot list containers"),
            api::list_containers(),
            move |items| {
                let Some(w) = w.upgrade() else { return };
                widgets::clear_list(&w.services);
                let mut members: Vec<_> = items
                    .into_iter()
                    .filter(|c| c.project.as_deref() == Some(name.as_str()))
                    .collect();
                members.sort_by(|a, b| a.service.cmp(&b.service));
                *w.members.borrow_mut() = members
                    .iter()
                    .map(|c| {
                        (
                            c.id.clone(),
                            c.service.clone().unwrap_or_else(|| c.name.clone()),
                        )
                    })
                    .collect();
                if members.is_empty() {
                    w.services.append(&widgets::placeholder_row(&gettext(
                        "No containers: start the project with Up",
                    )));
                }
                for c in members {
                    let row = widgets::plain_row(
                        c.service.as_deref().unwrap_or(&c.name),
                        &format!("{}  ·  {}", c.image, c.status),
                    );
                    row.add_prefix(&widgets::status_dot(c.status_class()));
                    row.set_activatable(true);
                    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                    let ctx = w.ctx.clone();
                    row.connect_activated(move |_| {
                        super::container_details::open(&ctx, &c, None);
                    });
                    w.services.append(&row);
                }
            },
        );
    }

    /// The logs of all the services, merged.
    fn show_logs(self: &Rc<Self>) {
        let members = self.members.borrow().clone();
        if members.is_empty() {
            self.ctx
                .toast(&gettext("No containers: start the project with Up"));
            return;
        }
        let view = super::logs::LogsView::multi(self.ctx.clone(), members, &self.project.name);
        view.start();
        let header = adw::HeaderBar::new();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&view.widget));
        let dialog = adw::Dialog::builder()
            .title(gettext("Logs of {}").replace("{}", &self.project.name))
            .content_width(1000)
            .content_height(700)
            .child(&toolbar)
            .build();
        dialog.connect_closed(move |_| view.stop());
        dialog.present(Some(&self.ctx.window));
    }

    /// Run `compose <args>`, show its output, and list it as an operation.
    fn run(self: &Rc<Self>, args: &[&str], title: String) {
        if self.busy.replace(true) {
            return;
        }
        for b in self.buttons.borrow().iter() {
            b.set_sensitive(false);
        }
        let podman = self
            .ctx
            .engine
            .borrow()
            .as_ref()
            .is_some_and(|e| e.is_podman());
        let rx = api::compose::run(&self.project, args, podman);
        let title = title.replace("{}", &self.project.name);
        let task = {
            let rx = rx.clone();
            self.ctx.tasks.start(
                &title,
                Some(Box::new(move || {
                    rx.close();
                })),
            )
        };
        widgets::append_text(&self.output, &format!("$ compose {}\n", args.join(" ")));
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut result = Err(gettext("cancelled"));
            while let Ok(o) = rx.recv().await {
                let Some(w) = w.upgrade() else { return };
                match o {
                    HostOutput::Line(l) => {
                        let clean = crate::format::ansi::strip(&l);
                        task.set_status(&clean);
                        task.set_fraction(None);
                        widgets::append_text(&w.output, &format!("{clean}\n"));
                    }
                    HostOutput::Exit(r) => {
                        result = r;
                        break;
                    }
                }
            }
            task.finish();
            let Some(w) = w.upgrade() else { return };
            w.busy.set(false);
            for b in w.buttons.borrow().iter() {
                b.set_sensitive(true);
            }
            match result {
                Ok(()) => widgets::append_text(&w.output, &format!("{}\n\n", gettext("Done"))),
                Err(e) => {
                    widgets::append_text(&w.output, &format!("{}: {e}\n\n", gettext("Failed")));
                    w.ctx
                        .toast(&gettext("Compose failed: {}").replace("{}", &e));
                }
            }
            w.ctx.schedule_refresh();
        });
    }
}
