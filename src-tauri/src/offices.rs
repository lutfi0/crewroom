//! The person's offices in the window: the tabs' data and what can be done with an office.
use crate::commands::{es, run, CmdResult};
use crate::connect;
use crate::engine::*;
use crate::state::*;
use crewroom_core::offices::{self, MAIN};
use crewroom_core::office::{office_state, Presence};
use crewroom_core::staff::crew::{empty_crew, session_key};
use crewroom_core::staff::placement::folder_staff;
use crewroom_core::staff::staffing::{staff, StaffOptions};
use serde_json::{json, Value};
use tauri::AppHandle;

/// Each office's tab, or nothing with only one office. `waiting` and `working` count its people.
pub fn tabs(app: &AppHandle) -> Vec<Value> {
    let all = offices_now(app);
    if all.len() < 2 {
        return vec![];
    }
    let (current, scanned, seen) = {
        let g = st(app).lock();
        (g.office.clone(), g.scanned.clone(), g.settings.seen.clone().into_iter().collect::<std::collections::HashMap<_, _>>())
    };
    all.iter()
        .map(|o| {
            let members = match (&o.crew, &scanned) {
                (Some(crew), Some(last)) => {
                    let last = office_last(&all, &o.office.id, last);
                    office_state(crew, &last.sessions, &last.live, Some(now_ms()), None, Some(&seen)).members
                }
                _ => vec![],
            };
            let count = |p: Presence| members.iter().filter(|m| m.activity.presence == p).count();
            json!({ "id": o.office.id, "name": o.office.name, "open": o.office.open, "current": o.office.id == current, "waiting": count(Presence::Waiting), "working": count(Presence::Working) })
        })
        .collect()
}

/// A change made straight to the offices' files: nothing else reads or saves a crew until the open one
/// is read again, so a stale copy never brings anyone back.
pub fn change_on_disk(app: &AppHandle, f: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let s = st(app);
    {
        let _disk = DISK.lock().unwrap_or_else(|e| e.into_inner());
        let mut g = s.lock();
        let done = f();
        // Read even after a failure: it may have stopped halfway.
        // A crew that cannot be read again is marked so, and nothing stale is ever saved over it.
        match crewroom_core::store::load_crew(&offices::office_dir(&s.dir, &g.office)) {
            Ok(crew) => (g.crew, g.crew_error) = (crew, None),
            Err(e) => (g.crew, g.crew_error) = (empty_crew(None), Some(e.to_string())),
        }
        done?;
    }
    push(app);
    Ok(())
}

/// What building this office from those folders would take, from whom.
#[tauri::command]
pub async fn office_build_preview(app: AppHandle, folders: Vec<String>) -> CmdResult {
    run(app, move |app| {
        let scanned = st(app).lock().scanned.clone().ok_or("still-reading")?;
        let preview = offices::build_preview(&offices_now(app), &current_office(app), &folders, &scanned.sessions);
        Ok(json!(preview))
    })
    .await
}

/// Sorts the conversations of those folders into the open office; they leave the others only once sorted.
#[tauri::command]
pub async fn office_build(app: AppHandle, folders: Vec<String>) -> CmdResult {
    run(app, move |app| {
        task(app, "building", || {
            let scanned = st(app).lock().scanned.clone().ok_or("still-reading")?;
            let office = current_office(app);
            let all = offices_now(app);
            let keys = offices::build_preview(&all, &office, &folders, &scanned.sessions).sessions;
            let taken: Vec<_> = scanned.sessions.iter().filter(|s| keys.contains(&session_key(s))).cloned().collect();
            let before = all.into_iter().find(|o| o.office.id == office).and_then(|o| o.crew).ok_or("unknown-office")?;
            let lang = ai_language(lang_of(app));
            let runner = make_runner(app);
            // What a reset left listed here is free to be sorted again.
            let mut start = before.clone();
            start.unplaced.retain(|u| !keys.contains(&crewroom_core::staff::crew::ref_key(&u.session)));
            let built = match &runner {
                Some(_) => staff(&start, &taken, &StaffOptions { runner: as_dyn(&runner), language: Some(lang), ..Default::default() }).crew,
                None => folder_staff(&start, &taken, None, Some(lang)).crew,
            };
            let held = |c: &crewroom_core::staff::crew::Crew| c.members.iter().map(|m| m.sessions.len()).sum::<usize>();
            if held(&built) <= held(&before) {
                return Err("nothing-built".into());
            }
            let root = st(app).dir.clone();
            change_on_disk(app, || offices::settle(&root, &office, &before, &built).map_err(es))?;
            Ok(Value::Null)
        })
    })
    .await
}

/// Puts an office on screen: its crew, and the scan as it sees it.
fn show(app: &AppHandle, id: &str) -> Result<(), String> {
    let s = st(app);
    let dir = offices::office_dir(&s.dir, id);
    {
        // Read and stored under one lock: a crew read before a move would bring back who left.
        let mut g = s.lock();
        offices::set_current(&s.dir, id).map_err(es)?;
        let all = offices::load_all(&s.dir);
        let loaded = crewroom_core::store::load_crew_checked(&dir);
        g.office = id.to_string();
        // A crew file that cannot be read is kept aside, as at start-up, and said on screen.
        (g.crew, g.crew_skipped, g.crew_error) = match loaded {
            Ok((crew, skipped)) => {
                if skipped > 0 {
                    crewroom_core::store::keep_newer_copy(&dir);
                }
                (crew, skipped, None)
            }
            Err(e) => {
                crewroom_core::store::keep_newer_copy(&dir);
                (empty_crew(None), 0, Some(e.to_string()))
            }
        };
        g.last = g.scanned.as_ref().map(|last| office_last(&all, id, last));
    }
    push(app);
    Ok(())
}

#[tauri::command]
pub async fn office_add(app: AppHandle, name: String) -> CmdResult {
    run(app, move |app| {
        let s = st(app);
        // An AI tool keeps running the helper it has: only the new one keeps offices apart.
        if s.lock().settings.connected {
            let new = connect::find_mcp_binary().is_some_and(|src| std::fs::read(connect::install_mcp_binary(&s.dir, &src)).ok() == std::fs::read(&src).ok());
            if !new {
                return Err("office-helper".into());
            }
        }
        let id = offices::create_office(&s.dir, &name).map_err(es)?;
        show(app, &id)?;
        Ok(json!({ "officeId": id }))
    })
    .await
}

#[tauri::command]
pub async fn office_switch(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| show(app, &id).map(|_| Value::Null)).await
}

#[tauri::command]
pub async fn office_rename(app: AppHandle, id: String, name: String) -> CmdResult {
    run(app, move |app| {
        let dir = st(app).dir.clone();
        change_on_disk(app, || offices::rename_office(&dir, &id, &name).map_err(es))?;
        Ok(Value::Null)
    })
    .await
}

#[tauri::command]
pub async fn office_open(app: AppHandle, id: String, open: bool) -> CmdResult {
    run(app, move |app| {
        let dir = st(app).dir.clone();
        change_on_disk(app, || offices::set_open(&dir, &id, open).map_err(es))?;
        Ok(Value::Null)
    })
    .await
}

#[tauri::command]
pub async fn office_remove(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let dir = st(app).dir.clone();
        if offices::load_all(&dir).iter().any(|o| o.office.id == id && o.crew.as_ref().map_or(true, |c| !c.members.is_empty())) {
            return Err("office-occupied".into());
        }
        if current_office(app) == id {
            show(app, MAIN)?;
        }
        change_on_disk(app, || offices::delete_office(&dir, &id).map_err(es))?;
        Ok(Value::Null)
    })
    .await
}
