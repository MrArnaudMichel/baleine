//! Scripted screenshots for development and documentation.
//!
//! Set `BALEINE_SHOTS` to a `;`-separated script and `BALEINE_SHOT_DIR` to an
//! output folder. Commands:
//!   `wait:<ms>`        pause
//!   `section:<n>`      activate `win.section` n
//!   `action:<name>`    activate a window/app action (e.g. `win.run`)
//!   `row[:<title>]`    activate the first activatable row (with that title)
//!   `tab:<name>`       switch the visible page's view stack
//!   `shot:<name>`      save `<dir>/<name>.png`
//!   `back`             pop the navigation stack / close the top dialog
//!   `size:<w>x<h>`     resize the window
//!   `quit`             exit

use adw::prelude::*;
use gtk::glib;

pub fn maybe_run(window: &adw::ApplicationWindow) {
    let Ok(script) = std::env::var("BALEINE_SHOTS") else {
        return;
    };
    let dir = std::env::var("BALEINE_SHOT_DIR").unwrap_or_else(|_| ".".into());
    // Without a browser attached, Broadway's frame clock does not advance, so
    // animations never end: dialogs would stay invisible, at the start of
    // their opening transition. Show every state change at once instead.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_animations(false);
        // GNOME's default window buttons (Broadway shows all three).
        settings.set_gtk_decoration_layout(Some("appmenu:close"));
    }
    let cmds: Vec<String> = script
        .split(';')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let window = window.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(std::time::Duration::from_millis(1500)).await;
        for cmd in cmds {
            let (name, arg) = cmd.split_once(':').unwrap_or((cmd.as_str(), ""));
            match name {
                "wait" => {
                    glib::timeout_future(std::time::Duration::from_millis(
                        arg.parse().unwrap_or(500),
                    ))
                    .await
                }
                "section" => {
                    let _ = WidgetExt::activate_action(
                        &window,
                        "win.section",
                        Some(&arg.parse::<i32>().unwrap_or(0).to_variant()),
                    );
                }
                // actionv:<action>=<string parameter>
                "actionv" => {
                    if let Some((name, value)) = arg.split_once('=')
                        && let Err(e) =
                            WidgetExt::activate_action(&window, name, Some(&value.to_variant()))
                    {
                        eprintln!("baleine: action {name} failed: {e}");
                    }
                }
                "action" => {
                    // Window and application actions, then those of the
                    // visible page (its widgets see the page's action groups).
                    let page = find_last(&window.clone().upcast(), &|w| {
                        w.is::<adw::NavigationPage>() && w.is_mapped()
                    })
                    .and_then(|p| p.first_child());
                    let done = WidgetExt::activate_action(&window, arg, None).is_ok()
                        || page.is_some_and(|p| p.activate_action(arg, None).is_ok());
                    if !done {
                        eprintln!("baleine: action {arg} failed");
                    }
                }
                // expand:<title>: open an expander row.
                "expand" => {
                    if let Some(r) = find(&window.clone().upcast(), &|w| {
                        w.downcast_ref::<adw::ExpanderRow>()
                            .map(|r| r.is_mapped() && r.title() == arg)
                            .unwrap_or(false)
                    }) && let Ok(r) = r.downcast::<adw::ExpanderRow>()
                    {
                        r.set_expanded(true);
                    }
                }
                "row" => {
                    if let Some(row) = find(&window.clone().upcast(), &|w| {
                        w.downcast_ref::<adw::ActionRow>()
                            .map(|r| {
                                r.is_activatable()
                                    && r.is_mapped()
                                    && (arg.is_empty() || r.title() == arg)
                            })
                            .unwrap_or(false)
                    }) && let Ok(row) = row.downcast::<adw::ActionRow>()
                    {
                        ActionRowExt::activate(&row);
                    }
                }
                // rowaction:<row title>|<action>: an action of a row's menu.
                "rowaction" => {
                    if let Some((title, action)) = arg.split_once('|') {
                        let row = find(&window.clone().upcast(), &|w| {
                            w.downcast_ref::<adw::PreferencesRow>()
                                .is_some_and(|r| r.is_mapped() && r.title() == title)
                        });
                        if !row.is_some_and(|r| r.activate_action(action, None).is_ok()) {
                            eprintln!("baleine: row action {arg} failed");
                        }
                    }
                }
                // scroll:<pixels>: scroll the visible page.
                "scroll" => {
                    if let Some(sw) = find_last(&window.clone().upcast(), &|w| {
                        w.downcast_ref::<gtk::ScrolledWindow>().is_some_and(|s| {
                            s.is_mapped() && s.vadjustment().upper() > s.height() as f64
                        })
                    }) && let Ok(sw) = sw.downcast::<gtk::ScrolledWindow>()
                    {
                        let adj = sw.vadjustment();
                        adj.set_value(arg.parse::<f64>().unwrap_or(adj.upper()));
                    }
                }
                // click:<tooltip>: click the visible button with this tooltip.
                "click" => {
                    match find_last(&window.clone().upcast(), &|w| {
                        w.is_mapped()
                            && w.is::<gtk::Button>()
                            && (w.tooltip_text().is_some_and(|t| t == arg)
                                || w.downcast_ref::<gtk::Button>()
                                    .and_then(|b| b.label())
                                    .is_some_and(|l| l.replace('_', "") == arg))
                    }) {
                        Some(b) => {
                            if let Some(t) = b.downcast_ref::<gtk::ToggleButton>() {
                                t.set_active(!t.is_active());
                            } else if let Some(b) = b.downcast_ref::<gtk::Button>() {
                                b.emit_clicked();
                            }
                        }
                        None => eprintln!("baleine: no button “{arg}”"),
                    }
                }
                // measure:<px>: list visible widgets wider than px at minimum.
                "measure" => {
                    let limit: i32 = arg.parse().unwrap_or(360);
                    fn walk(w: &gtk::Widget, limit: i32, depth: usize) {
                        if !w.is_visible() {
                            return;
                        }
                        let (min, _, _, _) = w.measure(gtk::Orientation::Horizontal, -1);
                        if min > limit {
                            eprintln!(
                                "baleine: {}{} {} min={min} width={}",
                                " ".repeat(depth),
                                w.type_().name(),
                                w.css_classes().join("."),
                                w.width()
                            );
                            let mut c = w.first_child();
                            while let Some(x) = c {
                                walk(&x, limit, depth + 1);
                                c = x.next_sibling();
                            }
                        }
                    }
                    walk(window.upcast_ref(), limit, 0);
                }
                "tab" => {
                    if let Some(stack) = find_last(&window.clone().upcast(), &|w| {
                        w.downcast_ref::<adw::ViewStack>()
                            .map(|s| s.is_mapped())
                            .unwrap_or(false)
                    }) && let Ok(stack) = stack.downcast::<adw::ViewStack>()
                    {
                        stack.set_visible_child_name(arg);
                    }
                }
                "back" => {
                    if let Some(d) = window.visible_dialog() {
                        d.force_close();
                    } else if let Some(nav) = find_last(&window.clone().upcast(), &|w| {
                        w.downcast_ref::<adw::NavigationView>()
                            .map(|n| n.is_mapped())
                            .unwrap_or(false)
                    }) && let Ok(nav) = nav.downcast::<adw::NavigationView>()
                    {
                        nav.pop();
                    }
                }
                "size" => {
                    if let Some((w, h)) = arg.split_once('x') {
                        window
                            .set_default_size(w.parse().unwrap_or(1180), h.parse().unwrap_or(760));
                    }
                }
                "type" => {
                    if let Some(e) = find_last(&window.clone().upcast(), &|w| {
                        w.downcast_ref::<gtk::SearchEntry>()
                            .map(|s| s.is_mapped())
                            .unwrap_or(false)
                    }) && let Ok(e) = e.downcast::<gtk::SearchEntry>()
                    {
                        e.set_text(arg);
                    }
                }
                "dialog" => eprintln!(
                    "baleine: visible dialog = {:?}",
                    window.visible_dialog().map(|d| d.title())
                ),
                "shot" => {
                    // The paintable can be empty while a frame is pending: retry.
                    let path = format!("{dir}/{arg}.png");
                    for _ in 0..20 {
                        if save(&window, &path) {
                            break;
                        }
                        glib::timeout_future(std::time::Duration::from_millis(250)).await;
                    }
                }
                "quit" => {
                    if let Some(a) = window.application() {
                        a.quit()
                    }
                }
                _ => eprintln!("baleine: unknown shot command {cmd}"),
            }
            glib::timeout_future(std::time::Duration::from_millis(150)).await;
        }
    });
}

fn find(w: &gtk::Widget, pred: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if pred(w) {
        return Some(w.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(found) = find(&c, pred) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}

fn find_last(w: &gtk::Widget, pred: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    let mut result = None;
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(found) = find_last(&c, pred) {
            result = Some(found);
        }
        child = c.next_sibling();
    }
    result.or_else(|| pred(w).then(|| w.clone()))
}

fn save(window: &adw::ApplicationWindow, path: &str) -> bool {
    let paintable = gtk::WidgetPaintable::new(Some(window));
    let (w, h) = (window.width() as f64, window.height() as f64);
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, w, h);
    let Some(node) = snapshot.to_node() else {
        return false;
    };
    let Some(renderer) = window.native().and_then(|n| n.renderer()) else {
        return false;
    };
    let texture = renderer.render_texture(&node, None);
    match texture.save_to_png(path) {
        Ok(_) => eprintln!("baleine: saved {path}"),
        Err(e) => eprintln!("baleine: cannot save {path}: {e}"),
    }
    true
}
