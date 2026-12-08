mod api;
mod config;
mod engine;
mod format;
mod runtime;

pub const APP_ID: &str = "fr.arnaudmichel.baleine";
const GETTEXT_PACKAGE: &str = "baleine";

fn main() -> gtk::glib::ExitCode {
    use adw::prelude::*;
    gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "");
    let _ = gettextrs::textdomain(GETTEXT_PACKAGE);
    gtk::gio::resources_register_include!("baleine.gresource")
        .expect("failed to register resources");

    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(|app| {
        let page = adw::StatusPage::builder()
            .title("Baleine")
            .description("Containers, images, volumes and networks for GNOME")
            .build();
        adw::ApplicationWindow::builder()
            .application(app)
            .title("Baleine")
            .default_width(1024)
            .default_height(760)
            .content(&page)
            .build()
            .present();
    });
    app.run()
}
