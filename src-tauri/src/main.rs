// Release builds on Windows are GUI apps (no console window).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod connect;
mod away;
mod engine;
mod offices;
mod naming;
mod previews;
mod talks;
mod remote;
mod state;
mod term;
mod update;

use state::{load_settings, AppState, Inner, Settings};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// Brings the main window to the front (second launch, notification click).
pub fn focus_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_minimized().unwrap_or(false) {
            let _ = w.unminimize();
        }
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Whether a window may go to this address: only the app's own pages, never out to the web.
pub fn app_page(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "tauri" | "ipc" | "about" | "asset") || url.host_str() == Some("tauri.localhost") || url.host_str() == Some("ipc.localhost") || url.host_str() == Some("localhost")
}

fn build_state(app: &tauri::AppHandle) -> AppState {
    let dir = commands::data_dir();
    let home = crewroom_core::paths::home_dir();
    let settings_file = dir.join("settings.json");
    let first_run = !settings_file.exists() && !dir.join("archive").exists();
    let mut settings: Settings = load_settings(&settings_file);
    // A new install keeps its notes where the person can find them. Existing installs stay where they are.
    if first_run && std::env::var_os("CREWROOM_HOME").is_none() && settings.vault_path.is_empty() {
        if let Some(docs) = dirs::document_dir() {
            settings.vault_path = docs.join("Crewroom").to_string_lossy().into_owned();
            let _ = state::save_settings(&dir, &settings_file, &settings);
        }
    }
    // A move between offices that stopped halfway is finished before anyone is read.
    if let Err(e) = crewroom_core::offices::finish_moves(&dir) {
        eprintln!("Could not finish a move between offices: {e}");
    }
    // The office that was open last; its crew is the one worked on.
    let office = crewroom_core::offices::load_offices(&dir).current;
    let office_dir = crewroom_core::offices::office_dir(&dir, &office);
    // A crew file this version cannot fully read is copied aside before anything can save over it.
    let mut crew_skipped = 0;
    let mut crew_error = None;
    let mut crew = match crewroom_core::store::load_crew_checked(&office_dir) {
        Ok((c, skipped)) => {
            if skipped > 0 {
                crewroom_core::store::keep_newer_copy(&office_dir);
                crew_skipped = skipped;
            }
            c
        }
        Err(e) => {
            eprintln!("{e}");
            crewroom_core::store::keep_newer_copy(&office_dir);
            crew_error = Some(e.to_string());
            crewroom_core::staff::crew::empty_crew(None)
        }
    };
    let had_opened = settings.room_access_opened;
    let rooms_safe = crew_error.is_none() && state::lock_old_rooms(&office_dir, &mut crew, &mut settings);
    if settings.room_access_opened != had_opened {
        let _ = state::save_settings(&dir, &settings_file, &settings);
    }
    // A connected install keeps the copy of the MCP server in the data folder as new as the app,
    // so a tool never keeps running an old one after an update.
    if settings.connected {
        if let Some(src) = connect::find_mcp_binary().filter(|_| rooms_safe) {
            let _ = connect::install_mcp_binary(&dir, &src);
        }
        // Installs that connected before the helper was allowed to run without asking get that too.
        // The same goes for the instructions, which are also refreshed when their wording changes in an update.
        let helper = connect::installed_mcp_path(&dir);
        std::thread::spawn(move || {
            connect::set_auto_allow(true);
            connect::set_guidance(true);
            connect::set_hook(true, &helper);
        });
    }
    // An existing crew from an earlier version counts as onboarded.
    if !crew.members.is_empty() && !settings.onboarded {
        settings.onboarded = true;
    }
    AppState {
        inner: Mutex::new(Inner {
            settings,
            crew,
            last: None,
            office,
            scanned: None,
            tools: vec![],
            runner_names: vec![],
            busy: None,
            last_error: None,
            global_agents: BTreeMap::new(),
            launches: vec![],
            last_presence: HashMap::new(),
            limited: HashSet::new(),
            last_ai_run: 0,
            last_archive: 0,
            archiving: false,
            crew_skipped,
            crew_error,
            mcp_check: None,
            tool_issues: vec![],
            tool_peak: HashMap::new(),
            tool_files: HashMap::new(),
            update: None,
        }),
        cache: Mutex::new(Default::default()),
        dir,
        home,
        version: app.package_info().version.to_string(),
        locale: sys_locale::get_locale(),
    }
}

fn main() {
    // On macOS and Linux a desktop launch has a bare PATH; add the one the person's shell has so their AI tools are found.
    crewroom_core::launch::fix_path_for_gui();
    // Test runs (CREWROOM_SCRIPT / CREWROOM_SNAPSHOT) may run next to a normal copy.
    let test_run = std::env::var_os("CREWROOM_SCRIPT").is_some() || std::env::var_os("CREWROOM_SNAPSHOT").is_some() || std::env::var_os("CREWROOM_DEBUG_VIEW").is_some();
    let mut builder = tauri::Builder::default();
    if !test_run {
        // One Crewroom at a time: opening it again brings the existing window forward.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            focus_main_window(app);
        }));
    }
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            let handle = app.handle().clone();
            app.manage(build_state(&handle));
            // The window is created here (not from tauri.conf.json alone) so navigation can be locked:
            // no leaving the app page, no popups. There is no application menu.
            let cfg = app.config().app.windows.first().cloned().ok_or("no window configured")?;
            let w = WebviewWindowBuilder::from_config(app.handle(), &cfg)?
                .on_navigation(|url| app_page(url))
                .build()?;
            let h = handle.clone();
            w.on_window_event(move |e| match e {
                WindowEvent::ThemeChanged(_) => engine::apply_appearance(&h),
                // Terminals in windows of their own go when the app's window goes.
                WindowEvent::Destroyed => {
                    for (label, other) in h.webview_windows() {
                        if label.starts_with("term-") {
                            let _ = other.close();
                        }
                    }
                }
                _ => {}
            });
            engine::apply_appearance(&handle);
            let _ = WebviewUrl::default();
            if !test_run {
                update::start(handle.clone());
            }
            app.manage(remote::Remote::new(&handle.state::<state::AppState>().dir));
            // Test runs leave phone access alone: the person's own Crewroom may be holding it.
            if !test_run {
                handle.state::<remote::Remote>().apply(&handle);
            }
            engine::start_background(handle);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::office_get,
            commands::member_add,
            commands::member_move,
            offices::office_add,
            offices::office_build_preview,
            offices::office_build,
            offices::office_switch,
            offices::office_rename,
            offices::office_open,
            offices::office_remove,
            commands::onboard_build,
            commands::onboard_finish,
            commands::office_sort,
            commands::member_update,
            commands::member_merge,
            commands::member_remove,
            commands::session_move,
            commands::member_open,
            commands::member_current,
            commands::session_peek,
            commands::session_open,
            commands::desk_list,
            commands::desk_read,
            commands::desk_rename,
            commands::desk_picture,
            commands::desk_reveal,
            commands::term_open,
            commands::term_new,
            commands::term_write,
            commands::term_resize,
            commands::term_close,
            commands::term_popout,
            commands::term_popin,
            commands::term_popped,
            commands::member_ack,
            commands::desk_ack,
            commands::session_hide,
            commands::connect_set,
            commands::connect_test,
            commands::member_start,
            commands::member_handoff,
            commands::handoff_start,
            commands::member_rules_draft,
            commands::member_suggest_tool,
            commands::member_set_tool,
            commands::member_folders,
            commands::member_set_folders,
            commands::member_work_folders,
            commands::member_set_work_folders,
            commands::room_add,
            commands::room_rename,
            commands::room_remove,
            commands::room_lock,
            commands::member_seat,
            commands::floor_save,
            commands::room_notes,
            commands::member_set_persona,
            commands::member_rules_save,
            commands::member_rules_remove,
            commands::settings_set,
            commands::crew_reset,
            commands::open_data,
            commands::open_site,
            commands::open_link,
            commands::lead_add,
            commands::job_start,
            commands::job_refuse,
            commands::job_stop,
            commands::open_archive,
            commands::open_obsidian,
            commands::debug_log,
            commands::remote_get,
            commands::remote_set,
            commands::remote_pair,
            commands::remote_revoke,
            commands::remote_open,
            commands::remote_set_pin,
            update::update_install,
            update::update_check,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Crewroom");
}
