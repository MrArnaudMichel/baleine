//! Small reusable widget builders.

use adw::prelude::*;
use gettextrs::gettext;
use std::rc::Rc;
use gtk::gio;

pub fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tooltip));
    b.add_css_class("flat");
    b.set_valign(gtk::Align::Center);
    b.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    b
}

/// Give an icon-only button its tooltip as accessible name: GTK uses a
/// tooltip only as the description, and screen readers would announce
/// "button" alone.
pub fn a11y_from_tooltip(w: &(impl IsA<gtk::Widget> + IsA<gtk::Accessible>)) {
    if let Some(t) = w.tooltip_text() {
        w.update_property(&[gtk::accessible::Property::Label(&t)]);
    }
}

pub fn pill_button(label: &str, suggested: bool) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    b.add_css_class("pill");
    if suggested {
        b.add_css_class("suggested-action");
    }
    b.set_halign(gtk::Align::Center);
    b
}

/// Button with an icon and a label, for header bars.
pub fn labeled_button(icon: &str, label: &str) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(
        &adw::ButtonContent::builder()
            .icon_name(icon)
            .label(label)
            .use_underline(true)
            .build(),
    ));
    b
}

pub fn status_dot(class: &str) -> gtk::Image {
    let i = gtk::Image::from_icon_name("bulb-symbolic");
    i.add_css_class("status-dot");
    i.add_css_class(class);
    i.set_valign(gtk::Align::Center);
    // The color alone carries the state: say it in words too.
    let state = match class {
        "status-running" => gettext("Running"),
        "status-paused" => gettext("Paused"),
        "status-restarting" => gettext("Restarting"),
        "status-created" => gettext("Created"),
        "status-unhealthy" => gettext("Unhealthy"),
        "status-dead" => gettext("Dead"),
        _ => gettext("Stopped"),
    };
    i.set_tooltip_text(Some(&state));
    i.update_property(&[gtk::accessible::Property::Label(&state)]);
    i
}

pub fn chip(text: &str, extra_class: Option<&str>) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("chip");
    if let Some(c) = extra_class {
        l.add_css_class(c);
    }
    l.set_valign(gtk::Align::Center);
    l
}

pub fn dim_label(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("dim-label");
    l.add_css_class("caption");
    l.set_valign(gtk::Align::Center);
    l
}

pub fn boxed_list() -> gtk::ListBox {
    let l = gtk::ListBox::new();
    l.add_css_class("boxed-list");
    l.set_selection_mode(gtk::SelectionMode::None);
    l.set_valign(gtk::Align::Start);
    l
}

/// Scrollable, width-clamped page body.
pub fn page_body(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder()
        .maximum_size(1400)
        .tightening_threshold(1000)
        .child(child)
        .build();
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build()
}

pub fn vbox(spacing: i32) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, spacing);
    b.set_margin_top(18);
    b.set_margin_bottom(24);
    b.set_margin_start(18);
    b.set_margin_end(18);
    b
}

pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

pub fn heading(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("heading");
    l.set_xalign(0.0);
    l
}

pub fn status_page(icon: &str, title: &str, description: &str) -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name(icon)
        .title(title)
        .description(description)
        .vexpand(true)
        .build()
}

/// A monospace, read-only text view in a scrolled frame.
pub fn console() -> (gtk::ScrolledWindow, gtk::TextView) {
    let tv = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .build();
    tv.add_css_class("console");
    let sw = gtk::ScrolledWindow::builder()
        .child(&tv)
        .vexpand(true)
        .hexpand(true)
        .build();
    sw.add_css_class("console-frame");
    sw.add_css_class("card");
    (sw, tv)
}

/// A header bar page: NavigationPage > ToolbarView(HeaderBar, content).
pub fn nav_page(title: &str, tag: &str) -> (adw::NavigationPage, adw::ToolbarView, adw::HeaderBar) {
    let header = adw::HeaderBar::new();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    let page = adw::NavigationPage::builder()
        .title(title)
        .tag(tag)
        .child(&toolbar)
        .build();
    (page, toolbar, header)
}

/// Search entry inside a search bar, toggled by a header button.
pub fn search_bar(
    header: &adw::HeaderBar,
    toolbar: &adw::ToolbarView,
    placeholder: &str,
) -> (gtk::SearchBar, gtk::SearchEntry) {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text(placeholder)
        .hexpand(true)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(500)
        .child(&entry)
        .build();
    let bar = gtk::SearchBar::builder().child(&clamp).build();
    bar.connect_entry(&entry);
    let toggle = gtk::ToggleButton::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text(gettext("Search"))
        .build();
    a11y_from_tooltip(&toggle);
    toggle
        .bind_property("active", &bar, "search-mode-enabled")
        .bidirectional()
        .build();
    header.pack_end(&toggle);
    toolbar.add_top_bar(&bar);
    (bar, entry)
}

/// A "Loading…" spinner placeholder.
pub fn spinner_page() -> gtk::Widget {
    let s = adw::Spinner::builder()
        .width_request(32)
        .height_request(32)
        .build();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.set_valign(gtk::Align::Center);
    b.set_halign(gtk::Align::Center);
    b.set_vexpand(true);
    b.append(&s);
    b.upcast()
}

/// A summary card ("12.3 GB" / "Disk usage").
pub fn stat_card(label: &str) -> (gtk::Box, gtk::Label) {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    b.add_css_class("card");
    b.add_css_class("stat-card");
    b.set_hexpand(true);
    let value = gtk::Label::new(Some("—"));
    value.add_css_class("stat-value");
    value.set_xalign(0.0);
    let l = gtk::Label::new(Some(label));
    l.add_css_class("stat-label");
    l.set_xalign(0.0);
    b.append(&value);
    b.append(&l);
    (b, value)
}

pub fn clear_list(list: &gtk::ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

pub fn clear_box(b: &gtk::Box) {
    while let Some(child) = b.first_child() {
        b.remove(&child);
    }
}

/// A menu button with a gio menu model.
pub fn menu_button(menu: &gio::Menu, tooltip: &str) -> gtk::MenuButton {
    let b = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .menu_model(menu)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .build();
    b.add_css_class("flat");
    a11y_from_tooltip(&b);
    b
}

pub fn add_action(
    group: &gio::SimpleActionGroup,
    name: &str,
    f: impl Fn() + 'static,
) -> gio::SimpleAction {
    let a = gio::SimpleAction::new(name, None);
    a.connect_activate(move |_, _| f());
    group.add_action(&a);
    a
}

/// Placeholder row for an empty filtered list.
pub fn placeholder_row(text: &str) -> gtk::ListBoxRow {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("dim-label");
    l.set_margin_top(18);
    l.set_margin_bottom(18);

    gtk::ListBoxRow::builder()
        .child(&l)
        .activatable(false)
        .selectable(false)
        .build()
}

/// A flat "Copy" button for the suffix of a row.
pub fn copy_button(ctx: &Rc<super::Ctx>, value: &str, tooltip: &str) -> gtk::Button {
    let b = icon_button("edit-copy-symbolic", tooltip);
    let ctx = ctx.clone();
    let v = value.to_string();
    b.connect_clicked(move |_| ctx.copy(&v));
    b
}

/// A list row saying that the filters hide everything, with a button that
/// clears them.
pub fn no_match_row(text: &str, clear: impl Fn() + 'static) -> gtk::ListBoxRow {
    let b = vbox(12);
    b.set_margin_top(18);
    b.set_margin_bottom(18);
    let l = gtk::Label::new(Some(text));
    l.add_css_class("dim-label");
    l.set_wrap(true);
    l.set_justify(gtk::Justification::Center);
    let button = gtk::Button::with_mnemonic(&gettext("_Clear Filters"));
    button.add_css_class("pill");
    button.set_halign(gtk::Align::Center);
    button.connect_clicked(move |_| clear());
    b.append(&l);
    b.append(&button);
    gtk::ListBoxRow::builder()
        .child(&b)
        .activatable(false)
        .selectable(false)
        .build()
}

/// Append text to a text view and keep it scrolled to the bottom if it was.
pub fn append_text(tv: &gtk::TextView, text: &str) {
    let buffer = tv.buffer();
    let mut end = buffer.end_iter();
    buffer.insert(&mut end, text);
    let mark = buffer.create_mark(None, &buffer.end_iter(), false);
    tv.scroll_mark_onscreen(&mark);
    buffer.delete_mark(&mark);
}

pub fn set_text(tv: &gtk::TextView, text: &str) {
    tv.buffer().set_text(text);
}

/// Truncating label used in rows.
pub fn ellipsized(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_xalign(0.0);
    l
}

/// An action row whose title and subtitle are plain text (never markup).
pub fn plain_row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row
}

/// A header bar button with a menu of radio items for the stateful string
/// action `action` (for example "containers.sort").
pub fn sort_button(choices: &[(String, &str)], action: &str) -> gtk::MenuButton {
    let menu = gio::Menu::new();
    for (label, value) in choices {
        let item = gio::MenuItem::new(Some(label), None);
        item.set_action_and_target_value(Some(action), Some(&value.to_variant()));
        menu.append_item(&item);
    }
    let section = gio::Menu::new();
    section.append_section(Some(&gettextrs::gettext("Sort By")), &menu);
    let b = gtk::MenuButton::builder()
        .icon_name("view-sort-descending-symbolic")
        .menu_model(&section)
        .tooltip_text(gettextrs::gettext("Sort"))
        .build();
    a11y_from_tooltip(&b);
    b
}

/// Add a keyboard shortcut (`accel` as in "<Control>k") to `controller`.
pub fn shortcut(controller: &gtk::ShortcutController, accel: &str, f: impl Fn() + 'static) {
    let Some(trigger) = gtk::ShortcutTrigger::parse_string(accel) else {
        eprintln!("baleine: bad accelerator {accel}");
        return;
    };
    let action = gtk::CallbackAction::new(move |_, _| {
        f();
        gtk::glib::Propagation::Stop
    });
    controller.add_shortcut(gtk::Shortcut::new(Some(trigger), Some(action)));
}

/// Show only the icon of a [`labeled_button`] (`compact`), or icon and
/// label. The label is hidden, not removed, so code changing it still works.
pub fn compact(button: &gtk::Button, compact: bool) {
    let Some(content) = button.child().and_downcast::<adw::ButtonContent>() else {
        return;
    };
    fn labels(w: &gtk::Widget, visible: bool) {
        let mut child = w.first_child();
        while let Some(c) = child {
            if c.is::<gtk::Label>() {
                c.set_visible(visible);
            } else {
                labels(&c, visible);
            }
            child = c.next_sibling();
        }
    }
    labels(content.upcast_ref(), !compact);
    let label = content.label().replace('_', "");
    if compact && button.tooltip_text().is_none() {
        button.set_tooltip_text(Some(&label));
    }
    // A hidden label no longer names the button for screen readers.
    button.update_property(&[gtk::accessible::Property::Label(&label)]);
}

/// On phones, hide the page title and less used header buttons, so that the
/// header bar fits in 360 px.
pub fn narrow_header(ctx: &super::Ctx, header: &adw::HeaderBar, hide: &[gtk::Widget]) {
    let header = header.downgrade();
    let hide: Vec<_> = hide.iter().map(|w| w.downgrade()).collect();
    ctx.on_layout(move |l| {
        let Some(header) = header.upgrade() else { return false };
        let narrow = l >= super::Layout::Narrow;
        header.set_show_title(!narrow);
        for w in hide.iter().filter_map(|w| w.upgrade()) {
            w.set_visible(!narrow);
        }
        true
    });
}

/// Lay `b` out vertically on phones (buttons side by side do not fit).
pub fn stack_on_narrow(ctx: &super::Ctx, b: &gtk::Box) {
    let b = b.downgrade();
    ctx.on_layout(move |l| {
        let Some(b) = b.upgrade() else { return false };
        b.set_orientation(if l >= super::Layout::Narrow {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        });
        true
    });
}
