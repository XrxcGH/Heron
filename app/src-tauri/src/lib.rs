mod accounts;
mod attachments;
mod attempts;
mod frame;
mod mail;
mod startup;
mod storage;
mod sync;
mod tray;
mod updates;
// It calls WebView2, which has no safe way in.
#[cfg(windows)]
#[allow(unsafe_code)]
mod webview;

use frame::Frames;
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent},
    Emitter, Manager, RunEvent, WebviewWindowBuilder,
};
use tauri_plugin_window_state::WindowExt;

/// Tauri's own settings for WebView2, which these replace, and two more: no address outside the app can be reached, also not for calls. Pictures come
/// through Heron. The content policy alone is not enough, because WebView2 can open a connection for a tag that the policy blocks.
const BROWSER: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required --webrtc-ip-handling-policy=disable_non_proxied_udp --host-resolver-rules=\"MAP * ~NOTFOUND\"";
/// While Heron is developed, the page comes from a server on this computer.
const BROWSER_DEV: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required --webrtc-ip-handling-policy=disable_non_proxied_udp --host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE localhost\"";

/// Opens the main window and runs until the person quits.
pub fn run() {
    tauri::Builder::default()
        // First, so a second start does nothing except open the window of the first.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !startup::asks_hidden(args) {
                tray::show(app);
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        // The size and place of the window. Not whether it shows, because a hidden start must stay hidden.
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(tray::PLACE)
                .with_filename(storage::window_file())
                // `setup` restores it, also whether it was maximized.
                .skip_initial_state("main")
                .build(),
        )
        .manage(updates::Updates::default())
        .manage(tray::Tray::default())
        .manage(accounts::SigningIn::default())
        .manage(mail::Syncing::default())
        .manage(sync::Tasks::default())
        .manage(Frames::new().expect("Heron could not prepare its picture downloads"))
        .register_uri_scheme_protocol("mail", |app, request| {
            app.app_handle().state::<Frames>().document(request.uri().path())
        })
        .register_asynchronous_uri_scheme_protocol("pic", |app, request, answer| {
            let app = app.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let picture = app.state::<Frames>().picture(request.uri().path()).await;
                answer.respond(picture);
            });
        })
        .invoke_handler(tauri::generate_handler![
            frame::show_message,
            frame::hide_message,
            frame::open_link,
            attachments::open_attachment,
            attachments::save_attachment,
            attachments::message_source,
            tray::explain_tray,
            tray::tray_explained,
            tray::close_window,
            tray::quit,
            tray::set_unread,
            updates::choose_updates,
            updates::check_for_updates,
            updates::download_update,
            updates::restart_to_update,
            storage::open_mail,
            storage::start_again,
            storage::show_aside,
            storage::aside_told,
            startup::starts_with_windows,
            startup::set_start_with_windows,
            accounts::list_accounts,
            accounts::account_details,
            accounts::find_servers,
            accounts::check_sign_in,
            accounts::has_google_client,
            accounts::read_google_client,
            accounts::google_sign_in,
            accounts::stop_google_sign_in,
            accounts::add_account,
            accounts::edit_account,
            accounts::remove_account,
            mail::mail_accounts,
            mail::mail_unread,
            mail::list_mail,
            mail::read_conversation,
            sync::check_mail
        ])
        .setup(|app| {
            let window = app.config().app.windows[0].clone();
            let handle = app.handle().clone();
            let data = app.path().app_local_data_dir()?;
            app.state::<updates::Updates>().keep_in(storage::updates_folder(&data));
            // What was opened last time goes now.
            let temp = storage::opened_folder(&data);
            attachments::clean(&temp);
            app.manage(attachments::Temp(temp));
            app.manage(storage::for_app(data, handle.clone()));
            let hidden = startup::starts_hidden();
            let main = WebviewWindowBuilder::from_config(app, &window)?
                .visible(!hidden)
                .additional_browser_args(if tauri::is_dev() { BROWSER_DEV } else { BROWSER })
                // Keys of a browser, such as Ctrl+P, do nothing here. The page still gets them, so F5 can check for mail.
                .browser_accelerator_keys(tauri::is_dev())
                // The window shows Heron's own page and nothing else.
                .on_navigation(|url| {
                    let host = url.host_str().unwrap_or_default();
                    host == "tauri.localhost"
                        || (url.scheme() == "tauri" && host == "localhost")
                        || (tauri::is_dev() && host == "localhost")
                })
                // After a reload, for example.
                .on_page_load(|window, load| {
                    if load.event() == PageLoadEvent::Started {
                        window.state::<Frames>().clear();
                    }
                })
                // Every link in a message asks for a new window. None ever opens in Heron.
                .on_new_window(move |url, _| {
                    if let Some(question) = handle.state::<Frames>().click(&url) {
                        let _ = handle.emit_to("main", "link", question);
                    }
                    NewWindowResponse::Deny
                })
                .build()?;
            // A window that cannot be put back where it was starts where Windows puts it.
            let _ = main.restore_state(tray::KEPT);
            startup::follow_this_copy();
            #[cfg(windows)]
            webview::watch(&main)?;
            tray::add(app.handle())?;
            if hidden {
                tray::start_hidden(app.handle());
            }
            Ok(())
        })
        .on_window_event(tray::on_window_event)
        .on_menu_event(tray::on_menu_event)
        .build(tauri::generate_context!())
        .expect("Heron could not start")
        // Every way out comes by here, also a restart. Only the installer of an update ends Heron without it.
        .run(|app, event| {
            if let RunEvent::Exit = event {
                if let Some(temp) = app.try_state::<attachments::Temp>() {
                    attachments::clean(&temp.0);
                }
                storage::close(app);
            }
        });
}
