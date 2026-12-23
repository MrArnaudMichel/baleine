//! Containers list: resource usage cards, compose grouping, bulk actions.

use super::{Ctx, dialogs, widgets};
use crate::api::{self, Container, ContainerAction, Stats};
use crate::format;
use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use widgets::sort_button;

pub struct ContainersPage {
    pub page: adw::NavigationPage,
    pub search_bar: gtk::SearchBar,
    search: gtk::SearchEntry,
    ctx: Rc<Ctx>,
    stack: gtk::Stack,
    list: gtk::ListBox,
    summary: gtk::Label,
    only_running: gtk::Switch,
    cards: gtk::Box,
    cpu_value: gtk::Label,
    cpu_sub: gtk::Label,
    mem_value: gtk::Label,
    mem_sub: gtk::Label,
    items: RefCell<Vec<Container>>,
    stats: RefCell<HashMap<String, Stats>>,
    cpu_labels: RefCell<HashMap<String, gtk::Label>>,
    expanded: RefCell<HashSet<String>>,
    selecting: Cell<bool>,
    selected: RefCell<HashSet<String>>,
    select_toggle: gtk::ToggleButton,
    action_bar: gtk::ActionBar,
    selected_label: gtk::Label,
    stats_in_flight: Cell<bool>,
    loaded: Cell<bool>,
    /// What the list shows, to skip rebuilding it when nothing changed.
    rendered: RefCell<String>,
    /// Podman pods (empty with Docker).
    pods: RefCell<Vec<api::Pod>>,
}

impl ContainersPage {
    pub fn new(ctx: Rc<Ctx>) -> Rc<Self> {
        let (page, toolbar, header) = widgets::nav_page(&gettext("Containers"), "containers");

        let run = widgets::labeled_button("media-playback-start-symbolic", &gettext("_Run"));
        run.set_tooltip_text(Some(&gettext("Run a new container (Ctrl+N)")));
        run.set_action_name(Some("win.run"));
        header.pack_start(&run);
        let (search_bar, search) =
            widgets::search_bar(&header, &toolbar, &gettext("Search containers"));
        let select_toggle = gtk::ToggleButton::builder()
            .icon_name("selection-mode-symbolic")
            .tooltip_text(gettext("Select"))
            .build();
        widgets::a11y_from_tooltip(&select_toggle);
        header.pack_end(&select_toggle);
        let sort = sort_button(
            &[
                (gettext("Newest First"), "created"),
                (gettext("Name"), "name"),
                (gettext("Status"), "status"),
                (gettext("CPU Usage"), "cpu"),
            ],
            "containers.sort",
        );
        header.pack_end(&sort);

        // Usage cards
        let cards = widgets::hbox(12);
        cards.set_homogeneous(true);
        let (cpu_card, cpu_value) = widgets::stat_card(&gettext("Container CPU usage"));
        let cpu_sub = widgets::dim_label("");
        cpu_sub.set_xalign(0.0);
        cpu_card.append(&cpu_sub);
        let (mem_card, mem_value) = widgets::stat_card(&gettext("Container memory usage"));
        let mem_sub = widgets::dim_label("");
        mem_sub.set_xalign(0.0);
        mem_card.append(&mem_sub);
        cards.append(&cpu_card);
        cards.append(&mem_card);
        cards.set_visible(crate::config::get().show_charts);

        // Filter row
        let filter = widgets::hbox(12);
        let summary = gtk::Label::new(None);
        summary.set_xalign(0.0);
        summary.set_hexpand(true);
        summary.add_css_class("dim-label");
        let only_label = gtk::Label::new(Some(&gettext("Only show running containers")));
        let only_running = gtk::Switch::builder()
            .active(crate::config::get().only_running)
            .valign(gtk::Align::Center)
            .build();
        only_label.set_mnemonic_widget(Some(&only_running));
        filter.append(&summary);
        filter.append(&only_label);
        filter.append(&only_running);

        let list = widgets::boxed_list();
        let body = widgets::vbox(18);
        body.append(&cards);
        body.append(&filter);
        body.append(&list);
        let scroller = widgets::page_body(&body);

        let empty = widgets::status_page(
            "container-symbolic",
            &gettext("No Containers"),
            &gettext(
                "Containers are isolated, running instances of images. Run one from an image or from Docker Hub.",
            ),
        );
        let empty_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        empty_box.set_halign(gtk::Align::Center);
        let b1 = widgets::pill_button(&gettext("Run a Container"), true);
        b1.set_action_name(Some("win.run"));
        let b2 = widgets::pill_button(&gettext("Search Docker Hub"), false);
        b2.set_action_name(Some("win.section"));
        b2.set_action_target_value(Some(&5i32.to_variant()));
        empty_box.append(&b1);
        empty_box.append(&b2);
        empty.set_child(Some(&empty_box));
        widgets::stack_on_narrow(&ctx, &empty_box);

        let stack = gtk::Stack::new();
        stack.add_named(&widgets::spinner_page(), Some("loading"));
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&scroller, Some("list"));
        toolbar.set_content(Some(&stack));

        // Selection action bar
        let action_bar = gtk::ActionBar::new();
        action_bar.set_revealed(false);
        let selected_label = gtk::Label::new(None);
        let bulk_start =
            widgets::labeled_button("media-playback-start-symbolic", &gettext("Start"));
        let bulk_stop = widgets::labeled_button("media-playback-stop-symbolic", &gettext("Stop"));
        let bulk_delete = widgets::labeled_button("user-trash-symbolic", &gettext("Delete"));
        bulk_delete.add_css_class("destructive-action");
        action_bar.pack_start(&selected_label);
        action_bar.pack_end(&bulk_delete);
        action_bar.pack_end(&bulk_stop);
        action_bar.pack_end(&bulk_start);
        {
            let buttons = [bulk_start.downgrade(), bulk_stop.downgrade(), bulk_delete.downgrade()];
            ctx.on_layout(move |l| {
                let mut alive = false;
                for b in buttons.iter().filter_map(|b| b.upgrade()) {
                    widgets::compact(&b, l >= super::Layout::Narrow);
                    alive = true;
                }
                alive
            });
        }
        toolbar.add_bottom_bar(&action_bar);

        widgets::narrow_header(&ctx, &header, &[sort.clone().upcast()]);
        let this = Rc::new(Self {
            page,
            search_bar,
            search,
            ctx: ctx.clone(),
            stack,
            list,
            summary,
            only_running,
            cards,
            cpu_value,
            cpu_sub,
            mem_value,
            mem_sub,
            items: RefCell::new(Vec::new()),
            stats: RefCell::new(HashMap::new()),
            cpu_labels: RefCell::new(HashMap::new()),
            expanded: RefCell::new(HashSet::new()),
            selecting: Cell::new(false),
            selected: RefCell::new(HashSet::new()),
            select_toggle,
            action_bar,
            selected_label,
            stats_in_flight: Cell::new(false),
            loaded: Cell::new(false),
            rendered: RefCell::new(String::new()),
            pods: RefCell::new(Vec::new()),
        });
        this.page
            .insert_action_group("containers", Some(&this.sort_actions()));

        // Phones: no summary cards nor counts, and an icon-only Run button.
        {
            let w = Rc::downgrade(&this);
            let (run, summary, only_label) = (run.clone(), this.summary.clone(), only_label.clone());
            ctx.on_layout(move |l| {
                let Some(w) = w.upgrade() else { return false };
                let narrow = l >= super::Layout::Narrow;
                widgets::compact(&run, narrow);
                summary.set_visible(!narrow);
                only_label.set_label(&if narrow {
                    gettext("Running only")
                } else {
                    gettext("Only show running containers")
                });
                w.cards.set_visible(!narrow && crate::config::get().show_charts);
                // Before the first load, the list shows its spinner.
                if w.loaded.get() {
                    w.rebuild();
                }
                true
            });
        }
        let w = Rc::downgrade(&this);
        this.search.connect_search_changed(move |_| {
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
        let w = Rc::downgrade(&this);
        this.only_running.connect_active_notify(move |s| {
            crate::config::update(|c| c.only_running = s.is_active());
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
        let w = Rc::downgrade(&this);
        this.select_toggle.connect_toggled(move |t| {
            if let Some(w) = w.upgrade() {
                w.selecting.set(t.is_active());
                w.selected.borrow_mut().clear();
                w.action_bar.set_revealed(t.is_active());
                w.update_selection_label();
                w.rebuild();
            }
        });
        for (button, action) in [
            (&bulk_start, ContainerAction::Start),
            (&bulk_stop, ContainerAction::Stop),
            (&bulk_delete, ContainerAction::Remove),
        ] {
            let w = Rc::downgrade(&this);
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.bulk(action);
                }
            });
        }

        let w = Rc::downgrade(&this);
        ctx.add_refresher(&this.page, move || {
            if let Some(w) = w.upgrade() {
                w.refresh();
            }
        });
        let w = Rc::downgrade(&this);
        this.page.connect_shown(move |_| {
            if let Some(w) = w.upgrade() {
                w.refresh();
            }
        });

        // Poll resource usage while the page is visible.
        let w = Rc::downgrade(&this);
        glib::timeout_add_local(std::time::Duration::from_secs(4), move || {
            let Some(w) = w.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if w.ctx.engine.borrow().is_some() {
                w.poll_stats();
            }
            glib::ControlFlow::Continue
        });
        this
    }

    pub fn refresh(self: &Rc<Self>) {
        if self.ctx.engine.borrow().is_none() {
            return;
        }
        if !self.loaded.get() {
            self.stack.set_visible_child_name("loading");
        }
        let podman = self
            .ctx
            .engine
            .borrow()
            .as_ref()
            .is_some_and(|e| e.is_podman());
        let w = Rc::downgrade(self);
        self.ctx.spawn(
            gettext("Cannot list containers"),
            async move {
                let items = api::list_containers().await?;
                // Pods are a bonus: their absence must not hide the list.
                let pods = if podman {
                    api::list_pods().await.unwrap_or_default()
                } else {
                    Vec::new()
                };
                Ok((items, pods))
            },
            move |(items, pods)| {
                if let Some(w) = w.upgrade() {
                    w.loaded.set(true);
                    *w.pods.borrow_mut() = pods;
                    // Drop selections of containers that disappeared.
                    let ids: HashSet<String> = items.iter().map(|c| c.id.clone()).collect();
                    w.selected.borrow_mut().retain(|id| ids.contains(id));
                    *w.items.borrow_mut() = items;
                    w.rebuild();
                    w.poll_stats();
                }
            },
        );
    }

    fn matches(&self, c: &Container) -> bool {
        if self.only_running.is_active() && !c.is_running() && !c.is_paused() {
            return false;
        }
        let q = self.search.text().to_lowercase();
        if q.is_empty() {
            return true;
        }
        c.name.to_lowercase().contains(&q)
            || c.image.to_lowercase().contains(&q)
            || c.id.starts_with(&q)
            || c.project
                .as_deref()
                .map(|p| p.to_lowercase().contains(&q))
                .unwrap_or(false)
            || c.ports.iter().any(|p| p.label().contains(&q))
    }

    fn sort_actions(self: &Rc<Self>) -> gio::SimpleActionGroup {
        let group = gio::SimpleActionGroup::new();
        let action = gio::SimpleAction::new_stateful(
            "sort",
            Some(glib::VariantTy::STRING),
            &crate::config::get().container_sort.to_variant(),
        );
        let w = Rc::downgrade(self);
        action.connect_activate(move |a, v| {
            let Some(v) = v.and_then(|v| v.get::<String>()) else {
                return;
            };
            a.set_state(&v.to_variant());
            crate::config::update(|s| s.container_sort = v);
            if let Some(w) = w.upgrade() {
                w.rebuild();
            }
        });
        group.add_action(&action);
        group
    }

    /// Visible containers in display order.
    fn sorted_visible(&self, items: &[Container]) -> Vec<Container> {
        let mut visible: Vec<Container> =
            items.iter().filter(|c| self.matches(c)).cloned().collect();
        let stats = self.stats.borrow();
        match crate::config::get().container_sort.as_str() {
            "name" => visible.sort_by_key(|c| c.name.to_lowercase()),
            "status" => {
                visible.sort_by_key(|c| (!c.is_running(), !c.is_paused(), c.name.to_lowercase()))
            }
            "cpu" => visible.sort_by(|a, b| {
                let cpu = |c: &Container| stats.get(&c.id).map(|s| s.cpu_percent).unwrap_or(-1.0);
                cpu(b).total_cmp(&cpu(a))
            }),
            // The engine lists the newest first.
            _ => visible.sort_by_key(|c| std::cmp::Reverse(c.created)),
        }
        visible
    }

    /// Everything the rows show, apart from the CPU labels updated in place.
    fn fingerprint(&self, visible: &[Container], total: usize) -> String {
        use std::fmt::Write;
        let mut f = format!(
            "{total}|{:?}|{:?}|{}|{}|{:?}|",
            self.ctx.layout() >= super::Layout::Narrow,
            self.pods
                .borrow()
                .iter()
                .map(|p| (&p.id, &p.name, &p.status, &p.containers))
                .collect::<Vec<_>>(),
            self.selecting.get(),
            crate::config::get().group_compose,
            self.expanded
                .borrow()
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
        );
        for c in visible {
            let _ = write!(
                f,
                "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{:?}\u{1f}{:?}\u{1f}{:?}\u{1e}",
                c.id,
                c.name,
                c.image,
                c.state,
                c.status,
                c.health,
                c.project,
                c.ports.iter().map(|p| p.label()).collect::<Vec<_>>()
            );
        }
        f
    }

    fn narrow(&self) -> bool {
        self.ctx.layout() >= super::Layout::Narrow
    }

    fn rebuild(self: &Rc<Self>) {
        let items = self.items.borrow().clone();
        let visible = self.sorted_visible(&items);
        let fingerprint = self.fingerprint(&visible, items.len());
        if *self.rendered.borrow() == fingerprint && self.list.first_child().is_some() {
            return;
        }
        *self.rendered.borrow_mut() = fingerprint;
        widgets::clear_list(&self.list);
        self.cpu_labels.borrow_mut().clear();

        let running = items.iter().filter(|c| c.is_running()).count();
        self.summary.set_text(
            &ngettext("{total} container · {running} running", "{total} containers · {running} running", items.len() as u32)
                .replace("{total}", &items.len().to_string())
                .replace("{running}", &running.to_string()),
        );
        if items.is_empty() {
            self.stack.set_visible_child_name("empty");
            return;
        }
        self.stack.set_visible_child_name("list");

        let visible: Vec<&Container> = visible.iter().collect();
        if visible.is_empty() {
            let w = Rc::downgrade(self);
            self.list.append(&widgets::no_match_row(
                &gettext("No containers match the current filters"),
                move || {
                    if let Some(w) = w.upgrade() {
                        w.search.set_text("");
                        w.search_bar.set_search_mode(false);
                        w.only_running.set_active(false);
                    }
                },
            ));
            return;
        }
        let group = crate::config::get().group_compose;
        let pods = self.pods.borrow().clone();
        let pod_of = |c: &Container| pods.iter().position(|p| p.containers.contains(&c.id));
        // Keep the sort order, grouping pods and compose projects at the
        // position of their first container.
        enum Entry<'a> {
            One(&'a Container),
            Project(String),
            Pod(usize),
        }
        let mut projects: BTreeMap<String, Vec<&Container>> = BTreeMap::new();
        let mut pod_members: BTreeMap<usize, Vec<&Container>> = BTreeMap::new();
        let mut order: Vec<Entry> = Vec::new();
        for c in &visible {
            if let (Some(i), true) = (pod_of(c), group) {
                if !pod_members.contains_key(&i) {
                    order.push(Entry::Pod(i));
                }
                pod_members.entry(i).or_default().push(c);
                continue;
            }
            match (&c.project, group) {
                (Some(p), true) => {
                    if !projects.contains_key(p) {
                        order.push(Entry::Project(p.clone()));
                    }
                    projects.entry(p.clone()).or_default().push(c);
                }
                _ => order.push(Entry::One(c)),
            }
        }
        for entry in order {
            match entry {
                Entry::One(c) => {
                    let row = self.container_row(c, false);
                    self.list.append(&row);
                }
                Entry::Project(project) => {
                    let members = &projects[&project];
                    self.list.append(&self.project_row(&project, members));
                }
                Entry::Pod(i) => {
                    self.list.append(&self.pod_row(&pods[i], &pod_members[&i]));
                }
            }
        }
    }

    fn pod_row(self: &Rc<Self>, pod: &api::Pod, members: &[&Container]) -> adw::ExpanderRow {
        let row = adw::ExpanderRow::builder()
            .use_markup(false)
            .title(&pod.name)
            .subtitle(
                ngettext("Pod · {status} · {n} container", "Pod · {status} · {n} containers", pod.containers.len() as u32)
                    .replace("{status}", &pod.status)
                    .replace("{n}", &pod.containers.len().to_string()),
            )
            .expanded(self.expanded.borrow().contains(&format!("pod:{}", pod.id)))
            .build();
        row.add_prefix(&widgets::status_dot(pod.status_class()));
        row.add_prefix(&gtk::Image::from_icon_name("view-grid-symbolic"));
        let running = pod.is_running();
        let mut buttons = vec![(
            if running {
                "media-playback-stop-symbolic"
            } else {
                "media-playback-start-symbolic"
            },
            if running {
                gettext("Stop pod")
            } else {
                gettext("Start pod")
            },
            if running {
                api::PodAction::Stop
            } else {
                api::PodAction::Start
            },
        )];
        // Phones: only Start/Stop, the rest is on the details of members.
        if !self.narrow() {
            buttons.push((
                "view-refresh-symbolic",
                gettext("Restart pod"),
                api::PodAction::Restart,
            ));
            buttons.push((
                "user-trash-symbolic",
                gettext("Delete pod"),
                api::PodAction::Remove,
            ));
        }
        // ExpanderRow packs suffixes from the end: add them in reverse.
        for (icon, tip, action) in buttons.into_iter().rev() {
            let b = widgets::icon_button(icon, &tip);
            let ctx = self.ctx.clone();
            let id = pod.id.clone();
            let name = pod.name.clone();
            b.connect_clicked(move |_| {
                let ctx = ctx.clone();
                let id = id.clone();
                let name = name.clone();
                glib::spawn_future_local(async move {
                    if action == api::PodAction::Remove
                        && !ctx
                            .confirm(
                                &gettext("Delete Pod?"),
                                &gettext(
                                    "“{}” and all its containers will be stopped and deleted.",
                                )
                                .replace("{}", &name),
                                &gettext("Delete"),
                                true,
                            )
                            .await
                    {
                        return;
                    }
                    ctx.act(
                        gettext("Cannot change the pod"),
                        api::pod_action(id, action),
                        None,
                    );
                });
            });
            row.add_suffix(&b);
        }
        for c in members {
            let r = self.container_row(c, true);
            if c.id == pod.infra_id {
                r.set_subtitle(&gettext(
                    "Infrastructure container (holds the pod namespaces)",
                ));
            }
            row.add_row(&r);
        }
        let w = Rc::downgrade(self);
        let key = format!("pod:{}", pod.id);
        row.connect_expanded_notify(move |r| {
            if let Some(w) = w.upgrade() {
                if r.is_expanded() {
                    w.expanded.borrow_mut().insert(key.clone());
                } else {
                    w.expanded.borrow_mut().remove(&key);
                }
            }
        });
        row
    }

    fn project_row(self: &Rc<Self>, project: &str, members: &[&Container]) -> adw::ExpanderRow {
        let running = members.iter().filter(|c| c.is_running()).count();
        let row = adw::ExpanderRow::builder()
            .use_markup(false)
            .title(project)
            .subtitle(
                gettext("Compose project · {running}/{total} running")
                    .replace("{running}", &running.to_string())
                    .replace("{total}", &members.len().to_string()),
            )
            .expanded(self.expanded.borrow().contains(project))
            .build();
        let class = if running == members.len() {
            "status-running"
        } else if running > 0 {
            "status-paused"
        } else {
            "status-exited"
        };
        row.add_prefix(&widgets::status_dot(class));
        row.add_prefix(&gtk::Image::from_icon_name("image-layers-symbolic"));

        let ids: Vec<String> = members.iter().map(|c| c.id.clone()).collect();
        let any_running = running > 0;
        let toggle = widgets::icon_button(
            if any_running {
                "media-playback-stop-symbolic"
            } else {
                "media-playback-start-symbolic"
            },
            &if any_running {
                gettext("Stop project")
            } else {
                gettext("Start project")
            },
        );
        let ctx = self.ctx.clone();
        let ids2 = ids.clone();
        toggle.connect_clicked(move |_| {
            let action = if any_running {
                ContainerAction::Stop
            } else {
                ContainerAction::Start
            };
            let ids = ids2.clone();
            ctx.act(
                gettext("Cannot change project state"),
                async move {
                    for id in ids {
                        api::container_action(id, action).await?;
                    }
                    Ok(())
                },
                None,
            );
        });
        let restart = widgets::icon_button("view-refresh-symbolic", &gettext("Restart project"));
        let ctx = self.ctx.clone();
        let ids2 = ids.clone();
        restart.connect_clicked(move |_| {
            let ids = ids2.clone();
            ctx.act(
                gettext("Cannot restart project"),
                async move {
                    for id in ids {
                        api::container_action(id, ContainerAction::Restart).await?;
                    }
                    Ok(())
                },
                Some(gettext("Project restarted")),
            );
        });
        let delete =
            widgets::icon_button("user-trash-symbolic", &gettext("Delete project containers"));
        let ctx = self.ctx.clone();
        let name = project.to_string();
        delete.connect_clicked(move |_| {
            let ctx = ctx.clone();
            let ids = ids.clone();
            let name = name.clone();
            glib::spawn_future_local(async move {
                let ok = ctx
                    .confirm(
                        &gettext("Delete Project Containers?"),
                        &ngettext("The container of “{p}” will be stopped and deleted. Volumes are kept.", "All {n} containers of “{p}” will be stopped and deleted. Volumes are kept.", ids.len() as u32)
                            .replace("{n}", &ids.len().to_string())
                            .replace("{p}", &name),
                        &gettext("Delete"),
                        true,
                    )
                    .await;
                if ok {
                    ctx.act(
                        gettext("Cannot delete project"),
                        async move {
                            for id in ids {
                                api::container_action(id, ContainerAction::Remove).await?;
                            }
                            Ok(())
                        },
                        Some(gettext("Project deleted")),
                    );
                }
            });
        });
        // ExpanderRow packs suffixes from the end: add them in reverse.
        if let Some(project) = members
            .iter()
            .find_map(|c| api::compose::ComposeProject::from_labels(&c.labels))
        {
            let open = widgets::icon_button("go-next-symbolic", &gettext("Open Compose Project"));
            let ctx = self.ctx.clone();
            open.connect_clicked(move |_| super::compose::open(&ctx, project.clone()));
            row.add_suffix(&open);
        }
        if !self.narrow() {
            row.add_suffix(&delete);
            row.add_suffix(&restart);
        }
        row.add_suffix(&toggle);

        for c in members {
            row.add_row(&self.container_row(c, true));
        }
        let w = Rc::downgrade(self);
        let p = project.to_string();
        row.connect_expanded_notify(move |r| {
            if let Some(w) = w.upgrade() {
                if r.is_expanded() {
                    w.expanded.borrow_mut().insert(p.clone());
                } else {
                    w.expanded.borrow_mut().remove(&p);
                }
            }
        });
        row
    }

    fn container_row(self: &Rc<Self>, c: &Container, in_group: bool) -> adw::ActionRow {
        let title = match (&c.service, in_group) {
            (Some(s), true) => format!("{s}  ·  {}", c.name),
            _ => c.name.clone(),
        };
        let narrow = self.narrow();
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&title)
            // Phones have no room for the status column: it goes below.
            .subtitle(if narrow {
                c.status.clone()
            } else {
                format!("{}  ·  {}", c.image, format::short_id(&c.id))
            })
            .activatable(true)
            .subtitle_lines(1)
            .title_lines(1)
            .build();
        row.set_tooltip_text(Some(&format!("{}\n{}\n{}", c.name, c.status, c.command)));

        if self.selecting.get() {
            let check = gtk::CheckButton::builder()
                .active(self.selected.borrow().contains(&c.id))
                .valign(gtk::Align::Center)
                .build();
            check.add_css_class("selection-mode");
            let w = Rc::downgrade(self);
            let id = c.id.clone();
            check.connect_toggled(move |cb| {
                if let Some(w) = w.upgrade() {
                    if cb.is_active() {
                        w.selected.borrow_mut().insert(id.clone());
                    } else {
                        w.selected.borrow_mut().remove(&id);
                    }
                    w.update_selection_label();
                }
            });
            row.add_prefix(&check);
            row.set_activatable_widget(Some(&check));
        }
        row.add_prefix(&widgets::status_dot(c.status_class()));

        // Ports (first two as clickable chips)
        let ports_box = widgets::hbox(4);
        for p in c.ports.iter().filter(|p| p.public.is_some()).take(2) {
            let b = gtk::Button::with_label(&p.label());
            b.add_css_class("chip");
            b.add_css_class("flat");
            b.set_valign(gtk::Align::Center);
            if let Some(url) = p.url() {
                b.set_tooltip_text(Some(&gettext("Open {} in the browser").replace("{}", &url)));
                let ctx = self.ctx.clone();
                b.connect_clicked(move |_| ctx.open_uri(&url));
            }
            ports_box.append(&b);
        }
        let extra = c
            .ports
            .iter()
            .filter(|p| p.public.is_some())
            .count()
            .saturating_sub(2);
        if extra > 0 {
            ports_box.append(&widgets::chip(&format!("+{extra}"), Some("chip-neutral")));
        }
        if !narrow {
            row.add_suffix(&ports_box);
        }

        if let Some(h) = c.health.as_ref().filter(|_| !narrow) {
            let class = match h.as_str() {
                "healthy" => "chip-success",
                "unhealthy" => "chip-warning",
                _ => "chip-neutral",
            };
            row.add_suffix(&widgets::chip(h, Some(class)));
        }

        let status = widgets::dim_label(&c.status);
        status.set_width_chars(14);
        status.set_xalign(1.0);
        status.set_ellipsize(gtk::pango::EllipsizeMode::End);
        status.set_max_width_chars(22);
        if !narrow {
            row.add_suffix(&status);
        }

        let cpu = gtk::Label::new(None);
        cpu.add_css_class("numeric");
        cpu.add_css_class("caption");
        cpu.set_width_chars(7);
        cpu.set_xalign(1.0);
        cpu.set_tooltip_text(Some(&gettext("CPU usage")));
        if c.is_running() {
            if let Some(s) = self.stats.borrow().get(&c.id) {
                cpu.set_text(&format::percent(s.cpu_percent));
            }
            self.cpu_labels
                .borrow_mut()
                .insert(c.id.clone(), cpu.clone());
        }
        if !narrow {
            row.add_suffix(&cpu);
        }

        // Start / stop
        let running = c.is_running() || c.is_paused();
        let toggle = widgets::icon_button(
            if running {
                "media-playback-stop-symbolic"
            } else {
                "media-playback-start-symbolic"
            },
            &if running {
                gettext("Stop")
            } else {
                gettext("Start")
            },
        );
        let ctx = self.ctx.clone();
        let id = c.id.clone();
        toggle.connect_clicked(move |b| {
            b.set_sensitive(false);
            let action = if running {
                ContainerAction::Stop
            } else {
                ContainerAction::Start
            };
            let what = if running {
                gettext("Cannot stop container")
            } else {
                gettext("Cannot start container")
            };
            ctx.act(what, api::container_action(id.clone(), action), None);
        });
        row.add_suffix(&toggle);

        // Menu
        let (menu, group) = self.container_menu(c);
        row.insert_action_group("c", Some(&group));
        row.add_suffix(&widgets::menu_button(&menu, &gettext("More actions")));

        let delete = widgets::icon_button("user-trash-symbolic", &gettext("Delete"));
        let w = Rc::downgrade(self);
        let cc = c.clone();
        delete.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.delete(cc.clone());
            }
        });
        if !narrow {
            row.add_suffix(&delete);
        }

        if !self.selecting.get() {
            let ctx = self.ctx.clone();
            let cc = c.clone();
            row.connect_activated(move |_| {
                super::container_details::open(&ctx, &cc, None);
            });
        }
        row
    }

    fn container_menu(self: &Rc<Self>, c: &Container) -> (gio::Menu, gio::SimpleActionGroup) {
        let menu = gio::Menu::new();
        let group = gio::SimpleActionGroup::new();
        let ctx = &self.ctx;

        let s1 = gio::Menu::new();
        if let Some(url) = c.ports.iter().find_map(|p| p.url()) {
            s1.append(Some(&gettext("Open in Browser")), Some("c.browser"));
            let ctx = ctx.clone();
            widgets::add_action(&group, "browser", move || ctx.open_uri(&url));
        }
        s1.append(Some(&gettext("View Logs")), Some("c.logs"));
        s1.append(Some(&gettext("Open Terminal")), Some("c.terminal"));
        s1.append(Some(&gettext("Browse Files")), Some("c.files"));
        s1.append(Some(&gettext("Show Stats")), Some("c.stats"));
        for (name, tab) in [
            ("logs", "logs"),
            ("terminal", "exec"),
            ("files", "files"),
            ("stats", "stats"),
        ] {
            let ctx = ctx.clone();
            let cc = c.clone();
            widgets::add_action(&group, name, move || {
                super::container_details::open(&ctx, &cc, Some(tab))
            });
        }
        menu.append_section(None, &s1);

        let s2 = gio::Menu::new();
        s2.append(Some(&gettext("Restart")), Some("c.restart"));
        if c.is_paused() {
            s2.append(Some(&gettext("Resume")), Some("c.unpause"));
        } else if c.is_running() {
            s2.append(Some(&gettext("Pause")), Some("c.pause"));
            s2.append(Some(&gettext("Kill")), Some("c.kill"));
        }
        for (name, action, err) in [
            (
                "restart",
                ContainerAction::Restart,
                gettext("Cannot restart container"),
            ),
            (
                "pause",
                ContainerAction::Pause,
                gettext("Cannot pause container"),
            ),
            (
                "unpause",
                ContainerAction::Unpause,
                gettext("Cannot resume container"),
            ),
            (
                "kill",
                ContainerAction::Kill,
                gettext("Cannot kill container"),
            ),
        ] {
            let ctx = ctx.clone();
            let id = c.id.clone();
            widgets::add_action(&group, name, move || {
                ctx.act(err.clone(), api::container_action(id.clone(), action), None)
            });
        }
        menu.append_section(None, &s2);

        let s3 = gio::Menu::new();
        s3.append(Some(&gettext("Inspect")), Some("c.inspect"));
        s3.append(Some(&gettext("Copy ID")), Some("c.copy"));
        s3.append(Some(&gettext("Rename…")), Some("c.rename"));
        s3.append(Some(&gettext("Edit and Recreate…")), Some("c.edit"));
        s3.append(
            Some(&gettext("Create Image from Container…")),
            Some("c.commit"),
        );
        {
            let ctx = ctx.clone();
            let id = c.id.clone();
            let name = c.name.clone();
            widgets::add_action(&group, "inspect", move || {
                dialogs::show_inspect(&ctx, name.clone(), api::inspect_container_json(id.clone()))
            });
        }
        {
            let ctx = ctx.clone();
            let id = c.id.clone();
            widgets::add_action(&group, "copy", move || ctx.copy(&id));
        }
        {
            let ctx = ctx.clone();
            let id = c.id.clone();
            let name = c.name.clone();
            widgets::add_action(&group, "rename", move || {
                let ctx = ctx.clone();
                let id = id.clone();
                let name = name.clone();
                glib::spawn_future_local(async move {
                    if let Some(new) = dialogs::prompt(
                        &ctx,
                        &gettext("Rename Container"),
                        "",
                        &name,
                        &gettext("Rename"),
                    )
                    .await
                    {
                        if !api::valid_name(new.trim()) {
                            ctx.toast(&super::run_dialog::name_rule());
                            return;
                        }
                        let new = new.trim().to_string();
                        ctx.act(
                            gettext("Cannot rename container"),
                            api::rename_container(id, new),
                            None,
                        );
                    }
                });
            });
        }
        {
            let ctx = ctx.clone();
            let id = c.id.clone();
            let name = c.name.clone();
            widgets::add_action(&group, "commit", move || {
                let ctx = ctx.clone();
                let id = id.clone();
                let name = name.clone();
                glib::spawn_future_local(async move {
                    let initial = format!("{name}-snapshot:latest");
                    if let Some(r) = dialogs::prompt(
                        &ctx,
                        &gettext("Create Image from Container"),
                        &gettext("The container’s current file system is saved as a new image."),
                        &initial,
                        &gettext("Create"),
                    )
                    .await
                    {
                        let (repo, tag) = match r.rsplit_once(':') {
                            Some((a, b)) if !b.contains('/') => (a.to_string(), b.to_string()),
                            _ => (r.clone(), "latest".to_string()),
                        };
                        let ctx2 = ctx.clone();
                        ctx.spawn(
                            gettext("Cannot create image"),
                            api::commit_container(id, repo, tag),
                            move |_| {
                                ctx2.toast(&gettext("Image {} created").replace("{}", &r));
                                ctx2.schedule_refresh();
                            },
                        );
                    }
                });
            });
        }
        menu.append_section(None, &s3);

        let s4 = gio::Menu::new();
        s4.append(
            Some(&gettext("Copy “docker run” Command")),
            Some("c.copy-command"),
        );
        s4.append(
            Some(&gettext("Export as Compose File…")),
            Some("c.export-compose"),
        );
        menu.append_section(None, &s4);
        if self.narrow() {
            // The delete button of the row is hidden on phones.
            let s5 = gio::Menu::new();
            s5.append(Some(&gettext("Delete")), Some("c.delete"));
            menu.append_section(None, &s5);
            let w = Rc::downgrade(self);
            let cc = c.clone();
            widgets::add_action(&group, "delete", move || {
                if let Some(w) = w.upgrade() {
                    w.delete(cc.clone());
                }
            });
        }
        {
            let ctx = ctx.clone();
            let id = c.id.clone();
            widgets::add_action(&group, "edit", move || {
                super::run_dialog::edit(&ctx, id.clone())
            });
        }
        {
            let ctx = ctx.clone();
            let id = c.id.clone();
            widgets::add_action(&group, "copy-command", move || {
                let c2 = ctx.clone();
                ctx.spawn(
                    gettext("Cannot read the container settings"),
                    api::options_from_container(id.clone()),
                    move |o| c2.copy(&api::to_run_command(&o)),
                );
            });
        }
        {
            let ctx = ctx.clone();
            let id = c.id.clone();
            widgets::add_action(&group, "export-compose", move || {
                let c2 = ctx.clone();
                ctx.spawn(
                    gettext("Cannot read the container settings"),
                    api::options_from_container(id.clone()),
                    move |o| save_text(&c2, "compose.yaml", api::to_compose(&o)),
                );
            });
        }
        (menu, group)
    }

    fn delete(self: &Rc<Self>, c: Container) {
        let ctx = self.ctx.clone();
        glib::spawn_future_local(async move {
            let body = if c.is_running() {
                gettext("“{}” is running. It will be stopped and permanently deleted.")
            } else {
                gettext("“{}” will be permanently deleted.")
            }
            .replace("{}", &c.name);
            if ctx
                .confirm(
                    &gettext("Delete Container?"),
                    &body,
                    &gettext("Delete"),
                    true,
                )
                .await
            {
                ctx.act(
                    gettext("Cannot delete container"),
                    api::container_action(c.id.clone(), ContainerAction::Remove),
                    Some(gettext("Container {} deleted").replace("{}", &c.name)),
                );
            }
        });
    }

    fn update_selection_label(&self) {
        let n = self.selected.borrow().len();
        self.selected_label
            .set_text(&ngettext("{} selected", "{} selected", n as u32).replace("{}", &n.to_string()));
    }

    fn bulk(self: &Rc<Self>, action: ContainerAction) {
        let ids: Vec<String> = self.selected.borrow().iter().cloned().collect();
        if ids.is_empty() {
            return;
        }
        let ctx = self.ctx.clone();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if action == ContainerAction::Remove {
                let ok = ctx
                    .confirm(
                        &gettext("Delete Containers?"),
                        &ngettext("{} container will be stopped and permanently deleted.", "{} containers will be stopped and permanently deleted.", ids.len() as u32)
                            .replace("{}", &ids.len().to_string()),
                        &gettext("Delete"),
                        true,
                    )
                    .await;
                if !ok {
                    return;
                }
            }
            let n = ids.len();
            ctx.act(
                gettext("Bulk action failed"),
                async move {
                    let results = futures_util::future::join_all(
                        ids.into_iter().map(|id| api::container_action(id, action)),
                    )
                    .await;
                    results.into_iter().collect::<anyhow::Result<Vec<_>>>()?;
                    Ok(())
                },
                Some(ngettext("{} container updated", "{} containers updated", n as u32).replace("{}", &n.to_string())),
            );
            if let Some(w) = w.upgrade() {
                w.select_toggle.set_active(false);
            }
        });
    }

    fn poll_stats(self: &Rc<Self>) {
        // Nothing to show while the window is minimized or hidden.
        if self.stats_in_flight.get()
            || self.ctx.window.is_suspended()
            || !self.ctx.window.is_visible()
            || !self.page.is_mapped() && !self.ctx.usage_label.is_mapped()
        {
            return;
        }
        let ids: Vec<String> = self
            .items
            .borrow()
            .iter()
            .filter(|c| c.is_running())
            .map(|c| c.id.clone())
            .collect();
        let engine = self.ctx.engine.borrow().clone();
        let Some(engine) = engine else { return };
        if ids.is_empty() {
            self.ctx.history.record(&HashMap::new(), &HashMap::new());
            self.stats.borrow_mut().clear();
            self.show_usage(&engine, 0.0, 0);
            return;
        }
        self.stats_in_flight.set(true);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let r = crate::runtime::run(api::stats_snapshot(ids)).await;
            let Some(w) = w.upgrade() else { return };
            w.stats_in_flight.set(false);
            if let Ok(map) = r {
                let cpu: f64 = map.values().map(|s| s.cpu_percent).sum();
                let mem: u64 = map.values().map(|s| s.mem_usage).sum();
                for (id, s) in &map {
                    if let Some(l) = w.cpu_labels.borrow().get(id) {
                        l.set_text(&format::percent(s.cpu_percent));
                    }
                }
                let names: HashMap<String, String> = w
                    .items
                    .borrow()
                    .iter()
                    .map(|c| (c.id.clone(), c.name.clone()))
                    .collect();
                w.ctx.history.record(&map, &names);
                *w.stats.borrow_mut() = map;
                w.show_usage(&engine, cpu, mem);
            }
        });
    }

    fn show_usage(&self, engine: &crate::engine::EngineInfo, cpu: f64, mem: u64) {
        let ncpu = engine.ncpu.max(1);
        self.cpu_value.set_text(&format::percent(cpu));
        self.cpu_sub.set_text(
            &gettext("of {max}% ({n} CPUs available)")
                .replace("{max}", &(ncpu * 100).to_string())
                .replace("{n}", &ncpu.to_string()),
        );
        self.mem_value.set_text(&format::bytes_bin(mem));
        self.mem_sub.set_text(
            &gettext("of {} available")
                .replace("{}", &format::bytes_bin(engine.mem_total.max(0) as u64)),
        );
        self.ctx.usage_label.set_text(&format!(
            "CPU {}  ·  RAM {} / {}",
            format::percent(cpu),
            format::bytes_bin(mem),
            format::bytes_bin(engine.mem_total.max(0) as u64)
        ));
    }

    pub fn set_cards_visible(&self, v: bool) {
        self.cards.set_visible(v);
    }
}

/// Ask where to save `text`, then write it.
pub fn save_text(ctx: &Rc<Ctx>, name: &str, text: String) {
    let dialog = gtk::FileDialog::builder()
        .title(gettext("Save As"))
        .initial_name(name)
        .build();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let Ok(file) = dialog.save_future(Some(&ctx.window)).await else {
            return;
        };
        let Some(path) = file.path() else { return };
        match std::fs::write(&path, text) {
            Ok(()) => ctx.toast(&gettext("Saved {}").replace("{}", &path.display().to_string())),
            Err(e) => ctx.error(&gettext("Cannot save the file"), &e.into()),
        }
    });
}
