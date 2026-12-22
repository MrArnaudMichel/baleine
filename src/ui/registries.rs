//! Registry logins, in the preferences dialog.

use super::{Ctx, widgets};
use crate::api::registry::{self, Login};
use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use std::rc::Rc;

pub fn page(ctx: &Rc<Ctx>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title(gettext("Registries"))
        .name("registries")
        .icon_name("hub-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Logins"))
        .description(gettext(
            "Used to pull private images and to push. Baleine keeps its logins in your keyring; those of the Docker and Podman command lines are used too.",
        ))
        .build();
    let add = widgets::labeled_button("list-add-symbolic", &gettext("_Log In…"));
    add.add_css_class("flat");
    group.set_header_suffix(Some(&add));
    let list = widgets::boxed_list();
    group.add(&list);
    page.add(&group);

    let reload: Rc<dyn Fn()> = {
        let ctx = ctx.clone();
        let list = list.clone();
        Rc::new(move || {
            let list = list.clone();
            let ctx2 = ctx.clone();
            ctx.spawn(
                gettext("Cannot list registry logins"),
                registry::logins(),
                move |logins| {
                    fill(&ctx2, &list, logins);
                },
            );
        })
    };
    reload();
    let ctx = ctx.clone();
    add.connect_clicked(move |b| {
        let reload = reload.clone();
        login_dialog(&ctx, b, "", "", move || reload());
    });
    page
}

fn fill(ctx: &Rc<Ctx>, list: &gtk::ListBox, logins: Vec<Login>) {
    widgets::clear_list(list);
    if logins.is_empty() {
        list.append(&widgets::placeholder_row(&gettext(
            "Not logged in to any registry",
        )));
        return;
    }
    for login in logins {
        let source = match login.source {
            "keyring" => gettext("Baleine"),
            "docker" => gettext("Docker command line"),
            _ => gettext("Podman command line"),
        };
        let row = widgets::plain_row(
            &registry::server_label(&login.server),
            &format!("{} · {}", login.username, source),
        );
        if login.source == "keyring" {
            let out = widgets::icon_button("system-log-out-symbolic", &gettext("Log Out"));
            let ctx2 = ctx.clone();
            let list2 = list.clone();
            let server = login.server.clone();
            out.connect_clicked(move |_| {
                let ctx3 = ctx2.clone();
                let list3 = list2.clone();
                let label = registry::server_label(&server);
                ctx2.spawn(
                    gettext("Cannot log out"),
                    registry::logout(server.clone()),
                    move |_| {
                        ctx3.toast(&gettext("Logged out of {}").replace("{}", &label));
                        let ctx4 = ctx3.clone();
                        ctx3.spawn(
                            gettext("Cannot list registry logins"),
                            registry::logins(),
                            move |l| fill(&ctx4, &list3, l),
                        );
                    },
                );
            });
            row.add_suffix(&out);
        } else {
            row.set_tooltip_text(Some(&gettext(
                "Managed by the command line: log out with “docker logout” or “podman logout”.",
            )));
        }
        list.append(&row);
    }
}

/// Ask for a server, a user name and a password or token, check them with the
/// engine and store them. `parent` is any widget of the window to attach to.
pub fn login_dialog(
    ctx: &Rc<Ctx>,
    parent: &impl IsA<gtk::Widget>,
    server: &str,
    username: &str,
    on_done: impl Fn() + 'static,
) {
    let server_row = adw::EntryRow::builder()
        .title(gettext("Registry"))
        .text(if server.is_empty() {
            "docker.io"
        } else {
            server
        })
        .build();
    let user_row = adw::EntryRow::builder()
        .title(gettext("User Name"))
        .text(username)
        .build();
    let pass_row = adw::PasswordEntryRow::builder()
        .title(gettext("Password or Access Token"))
        .build();
    let list = widgets::boxed_list();
    list.append(&server_row);
    list.append(&user_row);
    list.append(&pass_row);
    let status = gtk::Label::new(None);
    status.set_wrap(true);
    status.add_css_class("error");
    status.set_visible(false);
    let content = widgets::vbox(12);
    content.append(&list);
    content.append(&status);

    content.set_margin_top(6);
    content.set_margin_bottom(24);
    content.set_margin_start(24);
    content.set_margin_end(24);
    let cancel = gtk::Button::with_label(&gettext("Cancel"));
    let login = gtk::Button::with_label(&gettext("Log In"));
    login.add_css_class("suggested-action");
    login.set_sensitive(!username.is_empty());
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&login);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    let dialog = adw::Dialog::builder()
        .title(gettext("Log In to a Registry"))
        .content_width(420)
        .child(&toolbar)
        .default_widget(&login)
        .build();
    pass_row.set_activates_default(true);
    let d = dialog.clone();
    cancel.connect_clicked(move |_| {
        d.close();
    });
    let check = {
        let login = login.clone();
        let user_row = user_row.clone();
        let pass_row = pass_row.clone();
        move || {
            login.set_sensitive(!user_row.text().trim().is_empty() && !pass_row.text().is_empty());
        }
    };
    let c = check.clone();
    user_row.connect_changed(move |_| c());
    pass_row.connect_changed(move |_| check());

    let ctx = ctx.clone();
    let on_done = Rc::new(on_done);
    let d = dialog.clone();
    login.connect_clicked(move |button| {
        let server = server_row.text().to_string();
        let user = user_row.text().trim().to_string();
        let password = pass_row.text().to_string();
        let d = d.clone();
        let ctx = ctx.clone();
        let status = status.clone();
        let on_done = on_done.clone();
        let button = button.clone();
        button.set_sensitive(false);
        glib::spawn_future_local(async move {
            let label = registry::server_label(&registry::normalize_server(&server));
            match crate::runtime::run(registry::login(server, user, password)).await {
                Ok(()) => {
                    ctx.toast(&gettext("Logged in to {}").replace("{}", &label));
                    d.close();
                    on_done();
                }
                Err(e) => {
                    status.set_text(&format!("{e:#}"));
                    status.set_visible(true);
                    button.set_sensitive(true);
                }
            }
        });
    });
    dialog.present(Some(parent));
}
