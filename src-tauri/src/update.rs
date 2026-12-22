//! Updates from GitHub Releases. The app asks GitHub for the latest release's `latest.json`, and
//! when it names a newer version, offers it. The installer is downloaded only when the person
//! says so, and runs only if its signature matches the public key in tauri.conf.json.
use crate::engine::{push, st};
use serde_json::Value;
use std::time::Duration;
use tauri::AppHandle;
use tauri_plugin_updater::{Update, UpdaterExt};

/// The first look waits until the office is up; after that, a few times a day.
const FIRST_CHECK: Duration = Duration::from_secs(30);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

async fn newer(app: &AppHandle) -> Result<Option<Update>, String> {
    app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())
}

fn set_found(app: &AppHandle, version: Option<String>) {
    let changed = {
        let mut g = st(app).lock();
        let changed = g.update != version;
        g.update = version;
        changed
    };
    if changed {
        push(app);
    }
}

/// Looks for a newer version in the background. A failed look (offline, no release for this
/// kind of computer) says nothing and is tried again later.
pub fn start(app: AppHandle) {
    // A development build has no installer to replace.
    if cfg!(debug_assertions) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            let wanted = st(&app).lock().settings.updates;
            if !wanted {
                set_found(&app, None);
            } else if let Ok(found) = newer(&app).await {
                set_found(&app, found.map(|u| u.version));
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}

/// Looks for a newer version now, when the person asks in Settings. Gives the version found, or
/// null when this one is the latest.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Value, String> {
    let found = newer(&app).await?.map(|u| u.version);
    set_found(&app, found.clone());
    Ok(serde_json::json!({ "version": found }))
}

/// Downloads the newer version, installs it and starts Crewroom again.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<Value, String> {
    let Some(update) = newer(&app).await? else {
        set_found(&app, None);
        return Ok(Value::Null);
    };
    update.download_and_install(|_, _| {}, || {}).await.map_err(|e| e.to_string())?;
    app.restart()
}
