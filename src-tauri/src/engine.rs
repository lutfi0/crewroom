//! The background behaviours: scan loop, notifications, auto placement, archive, agent sync.
use crate::state::*;
use crewroom_core::archive::{archive, ArchiveOptions};
use crewroom_core::launch::{installed_launchers, is_installed};
use crewroom_core::staff::crew::{now_iso, Crew};
use crewroom_core::staff::global_agents::{install_global_agent, sync_global_agents, GlobalAgentState};
use crewroom_core::staff::manage::mark_placed;
use crewroom_core::staff::native::{claim_agent_sessions, save_agent_files};
use crewroom_core::staff::placement::{pending_sessions, quick_place};
use crewroom_core::staff::project_rules::write_project_rules;
use crewroom_core::staff::runner::{available_runners, default_work_dir, FallbackRunner, LlmRunner};
use crewroom_core::staff::crew::PlacedBy;
use crewroom_core::staff::staffing::{staff, StaffMode, StaffOptions};
use crewroom_core::staff::start::{claim_launches, fill_missing_tools};
use crewroom_core::{scan, ScanOptions, Session};
use crewroom_core::launch::AgentRun;
use crewroom_core::staff::crew::CrewMember;
use crewroom_core::store::save_crew;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Theme};
use tauri_plugin_notification::NotificationExt;

pub fn st(app: &AppHandle) -> &AppState {
    app.state::<AppState>().inner()
}

pub fn view_now(app: &AppHandle) -> Value {
    let s = st(app);
    let g = s.lock();
    let mut v = build_view(&g, &s.version, &s.home.to_string_lossy(), s.locale.as_deref(), now_ms());
    // Trips into closed rooms, as the AI tools' own Crewroom connection wrote them down.
    v["visits"] = serde_json::json!(crewroom_core::rooms::recent_visits(&s.dir, 40));
    // The manager's jobs, newest last.
    let jobs = crewroom_core::jobs::all_jobs(&s.dir);
    v["jobs"] = serde_json::json!(jobs[jobs.len().saturating_sub(30)..]);
    v
}

/// Whether a View is worth sending: it differs from the one sent last, or that was a while ago. Every
/// View sent is drawn again in the window and, with hundreds of conversations, is not small.
fn worth_sending(text: &str) -> bool {
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::sync::{Mutex, OnceLock};
    static LAST: OnceLock<Mutex<Option<(u64, std::time::Instant)>>> = OnceLock::new();
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    let hash = h.finish();
    let mut last = LAST.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|(was, at)| was == hash && at.elapsed() < RESEND_EVERY) {
        return false;
    }
    *last = Some((hash, std::time::Instant::now()));
    true
}

/// An unchanged View is sent again after this long all the same.
const RESEND_EVERY: Duration = Duration::from_secs(60);

/// Sends the current View to the window when it changed (and to CREWROOM_DEBUG_VIEW, a test aid).
pub fn push(app: &AppHandle) {
    let v = view_now(app);
    if !worth_sending(&v.to_string()) {
        return;
    }
    let _ = app.emit("office:update", &v);
    if let Some(p) = std::env::var_os("CREWROOM_DEBUG_VIEW").filter(|p| !p.is_empty()) {
        let _ = std::fs::write(p, serde_json::to_string_pretty(&v).unwrap_or_default());
    }
}

pub fn save_settings_now(app: &AppHandle) {
    let s = st(app);
    let g = s.lock();
    if let Err(e) = save_settings(&s.dir, &s.settings_file(), &g.settings) {
        eprintln!("Could not save settings: {e}");
    }
}

/// `setCrew`: replace the crew, save it, tell the window.
pub fn set_crew(app: &AppHandle, next: Crew) -> Result<(), String> {
    {
        let s = st(app);
        let mut g = s.lock();
        g.crew = next;
        // Whatever built it, a conversation is listed once, and a deleted one nowhere else.
        crewroom_core::staff::manage::dedupe(&mut g.crew);
        save_crew(&s.dir, &g.crew).map_err(|e| e.to_string())?;
    }
    push(app);
    Ok(())
}

/// Edit a copy of the crew, then `set_crew` it.
pub fn update_crew<R>(app: &AppHandle, f: impl FnOnce(&mut Crew) -> Result<R, String>) -> Result<R, String> {
    let mut next = st(app).lock().crew.clone();
    let r = f(&mut next)?;
    set_crew(app, next)?;
    Ok(r)
}

pub fn last_of(app: &AppHandle) -> Option<Arc<Last>> {
    st(app).lock().last.clone()
}

pub fn lang_of(app: &AppHandle) -> &'static str {
    let s = st(app);
    let g = s.lock();
    s.lang(&g)
}

/// Every installed AI tool, tried in turn (the chosen one first), so one that is out of quota does not block the job.
pub fn make_runner(app: &AppHandle) -> Option<FallbackRunner> {
    let s = st(app);
    let (source, tool) = {
        let g = s.lock();
        (g.settings.ai_source.clone(), g.settings.ai_tool.clone())
    };
    if source == "none" {
        return None;
    }
    let mut list = available_runners(&|c| is_installed(c), &default_work_dir(&s.dir));
    if list.is_empty() {
        return None;
    }
    list.sort_by_key(|r| r.name() != tool);
    Some(FallbackRunner::new(list))
}

pub fn as_dyn(r: &Option<FallbackRunner>) -> Option<&dyn LlmRunner> {
    r.as_ref().map(|r| r as &dyn LlmRunner)
}

/// `task(label, fn)`: one long action at a time, shown as "busy" in the window.
pub fn task<T>(app: &AppHandle, label: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    {
        let mut g = st(app).lock();
        if g.busy.is_some() {
            return Err("busy".into());
        }
        g.busy = Some(label.to_string());
        g.last_error = None;
    }
    push(app);
    let r = f();
    {
        let mut g = st(app).lock();
        if let Err(e) = &r {
            g.last_error = Some(e.clone());
        }
        g.busy = None;
    }
    push(app);
    r
}

/// Installs every agent into the AI it is bound to and takes Crewroom's agents out of the rest.
pub fn sync_agents(app: &AppHandle) {
    // Test runs (they use a throw-away data folder) must not touch the real tools' agents folders.
    if std::env::var_os("CREWROOM_SCRIPT").is_some() || std::env::var_os("CREWROOM_DEBUG_VIEW").is_some() {
        return;
    }
    let s = st(app);
    let members = s.lock().crew.members.clone();
    let result = std::panic::catch_unwind(|| sync_global_agents(&s.home, &members));
    match result {
        Ok(map) => s.lock().global_agents = map,
        Err(_) => eprintln!("Could not install the agents in their tools."),
    }
}

/// The member's agent files, installed in its own tool, as the terminal command needs them.
pub fn agent_run(app: &AppHandle, m: &CrewMember) -> Result<Option<AgentRun>, String> {
    let s = st(app);
    let Some(mut a) = save_agent_files(&s.dir, m).map_err(|e| e.to_string())? else { return Ok(None) };
    let g = install_global_agent(&s.home, m);
    let installed = g.as_ref().map_or(false, |g| g.state == GlobalAgentState::Installed);
    if let Some(g) = g {
        s.lock().global_agents.insert(m.id.clone(), g);
    }
    a.installed = Some(installed);
    Ok(Some(a))
}

/// After an agent's rules, character or tool change: note when, and refresh the project folders that carry it.
pub fn profile_changed(app: &AppHandle, id: &str, edit: impl FnOnce(&mut CrewMember) -> Result<(), String>) -> Result<(), String> {
    let m = update_crew(app, |crew| {
        let m = crew.members.iter_mut().find(|x| x.id == id).ok_or("Unknown crew member.")?;
        edit(m)?;
        let Some(p) = m.profile.as_mut() else { return Ok(None) };
        let now = now_iso();
        p.changed_at = Some(now.clone());
        m.updated_at = now;
        Ok(Some(m.clone()))
    })?;
    let Some(m) = m else { return Ok(()) };
    let s = st(app);
    if let Err(e) = save_agent_files(&s.dir, &m) {
        eprintln!("Could not save the agent files: {e}");
    }
    sync_agents(app);
    push(app);
    for dir in m.profile.as_ref().and_then(|p| p.folders.clone()).unwrap_or_default() {
        if let Err(e) = write_project_rules(std::path::Path::new(&dir), &m) {
            eprintln!("Could not update {dir}: {e}");
        }
    }
    Ok(())
}

// ---------- background: scan, notify, sort, archive ----------

/// Start-up work that needs the machine (which tools are installed) and the loop itself.
pub fn start_background(app: AppHandle) {
    std::thread::spawn(move || {
        init(&app);
        let mut script = std::env::var_os("CREWROOM_SCRIPT").map(std::path::PathBuf::from);
        loop {
            refresh(&app);
            // Development aid: CREWROOM_SCRIPT=<file.js> is run in the window once the first scan is in.
            if let Some(f) = script.take() {
                std::thread::sleep(Duration::from_millis(1500));
                if let (Ok(js), Some(w)) = (std::fs::read_to_string(f), app.get_webview_window("main")) {
                    let _ = w.eval(&js);
                }
            }
            std::thread::sleep(Duration::from_millis(REFRESH_MS));
        }
    });
}

fn init(app: &AppHandle) {
    let s = st(app);
    // Pictures written out of histories for the desk are made again when needed.
    crate::remote::pictures::sweep(&crate::commands::picture_cache(app));
    let tools = installed_launchers();
    let ids: Vec<String> = tools.iter().map(|t| t.id.to_string()).collect();
    let names: Vec<String> = available_runners(&|c| is_installed(c), &default_work_dir(&s.dir)).iter().map(|r| r.name().to_string()).collect();
    let crew = {
        let mut g = s.lock();
        g.tools = tools;
        g.runner_names = names;
        g.crew.clone()
    };
    // Agents hired before "Works in" existed get their most-used tool, once.
    let filled = fill_missing_tools(&crew, &ids);
    if !filled.changed.is_empty() {
        let mut g = s.lock();
        g.crew = filled.crew;
        let _ = save_crew(&s.dir, &g.crew);
    }
    // Conversations deleted with an earlier version: forget what was still kept of them.
    {
        let mut g = s.lock();
        let twice = crewroom_core::staff::manage::dedupe(&mut g.crew);
        let renamed = crewroom_core::staff::manage::fix_renamed(&mut g.crew);
        if crewroom_core::staff::manage::strip_hidden(&mut g.crew) || twice || renamed {
            let _ = save_crew(&s.dir, &g.crew);
        }
        let crew = g.crew.clone();
        drop(g);
        let _ = crewroom_core::archive::forget_hidden(&crew, &s.dir);
    }
    // Keep every agent's definition and project-folder block in step with this version.
    let members = s.lock().crew.members.clone();
    for m in members.iter().filter(|x| x.profile.is_some()) {
        let _ = save_agent_files(&s.dir, m);
        for dir in m.profile.as_ref().and_then(|p| p.folders.clone()).unwrap_or_default() {
            let _ = write_project_rules(std::path::Path::new(&dir), m);
        }
    }
    sync_agents(app);
    push(app);
}

/// The scan loop body; a panic in one pass must not stop the loop.
pub fn refresh(app: &AppHandle) {
    crate::talks::tidy();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| refresh_inner(app)));
    if r.is_err() {
        st(app).lock().last_error = Some("The scan failed unexpectedly.".into());
        push(app);
    }
}

fn refresh_inner(app: &AppHandle) {
    let s = st(app);
    let opts = ScanOptions { home: None, ignore_cwds: vec![default_work_dir(&s.dir).to_string_lossy().into_owned()] };
    let r = {
        let mut cache = s.cache.lock().unwrap_or_else(|e| e.into_inner());
        scan(&opts, &mut cache)
    };
    {
        let mut g = s.lock();
        let g = &mut *g;
        g.tool_issues = tool_issues(&r.sessions, &r.warnings, &mut g.tool_peak, &mut g.tool_files, &|p: &str| std::path::Path::new(p).exists());
        g.last = Some(Arc::new(Last { sessions: r.sessions, live: r.live }));
    }
    notify_changes(app);
    crate::commands::sync_jobs(app);
    crate::away::tick(app);
    push(app);
    crate::commands::adopt_new_terms(app);
    claim_launches_now(app);
    claim_by_mark(app);
    auto_place(app);
    archive_soon(app);
}

fn claim_by_mark(app: &AppHandle) {
    let next = {
        let g = st(app).lock();
        let Some(last) = &g.last else { return };
        let by_mark = claim_agent_sessions(&g.crew, &last.sessions);
        if by_mark == g.crew {
            return;
        }
        by_mark
    };
    let _ = set_crew(app, next);
}

fn claim_launches_now(app: &AppHandle) {
    let next = {
        let mut g = st(app).lock();
        let Some(last) = g.last.clone() else { return };
        if g.launches.is_empty() {
            return;
        }
        let Ok(r) = claim_launches(&g.crew, &last.sessions, &g.launches, now_ms()) else { return };
        g.launches = r.launches;
        if r.crew == g.crew {
            return;
        }
        r.crew
    };
    let _ = set_crew(app, next);
}

/// Windows notifications when someone finishes and waits for you, or hits a usage limit.
fn notify_changes(app: &AppHandle) {
    let s = st(app);
    let (notices, on) = {
        let mut g = s.lock();
        let Some(last) = g.last.clone() else { return };
        if !g.settings.onboarded {
            return;
        }
        let state = office(&g, &last, now_ms());
        let lang = s.lang(&g);
        let g = &mut *g;
        (notice_events(&mut g.last_presence, &mut g.limited, &state.members, lang), g.settings.notify)
    };
    if !on || notices.is_empty() {
        return;
    }
    let focused = app.get_webview_window("main").and_then(|w| w.is_focused().ok()).unwrap_or(false);
    if focused {
        return;
    }
    for n in notices {
        let _ = app.notification().builder().title(n.title).body(n.body).show();
    }
}

/// Keeps the crew current without a click .
fn auto_place(app: &AppHandle) {
    let s = st(app);
    let (last, crew) = {
        let g = s.lock();
        let Some(last) = g.last.clone() else { return };
        if g.busy.is_some() || !g.settings.onboarded || !g.settings.auto_place || g.crew.members.is_empty() {
            return;
        }
        (last, g.crew.clone())
    };
    let q = quick_place(&crew, &last.sessions, None);
    let crew = if q.assigned > 0 {
        let next = mark_placed(&crew, &q.crew, PlacedBy::Folder, None);
        if set_crew(app, next.clone()).is_err() {
            return;
        }
        next
    } else {
        crew
    };
    let now = now_ms();
    let quiet = move |x: &Session| quiet_since(x, now);
    let due = {
        let g = s.lock();
        pending_sessions(&crew, &last.sessions).iter().any(|x| quiet(x)) && now - g.last_ai_run >= AI_EVERY_MS
    };
    if !due {
        return;
    }
    s.lock().last_ai_run = now;
    let app = app.clone();
    std::thread::spawn(move || {
        let _ = task(&app, "sorting", || {
            let runner = make_runner(&app);
            let lang = ai_language(lang_of(&app));
            let before = st(&app).lock().crew.clone();
            let r = staff(&before, &last.sessions, &StaffOptions { runner: as_dyn(&runner), language: Some(lang), only: Some(&quiet), ..Default::default() });
            set_crew(&app, mark_placed(&before, &r.crew, if r.mode == StaffMode::Ai { PlacedBy::Ai } else { PlacedBy::Folder }, None))
        });
    });
}

/// QUIET_MS without a change to the history file.
pub fn quiet_since(s: &Session, now: i64) -> bool {
    let at = crewroom_core::office::parse_ms(s.modified_at.as_deref().or(s.ended_at.as_deref()).unwrap_or(""));
    (now as f64) - at >= QUIET_MS
}

// Connected conversations read the archive, so keep it fresher then.
fn archive_every(connected: bool) -> i64 {
    if connected {
        60_000
    } else {
        5 * 60_000
    }
}

fn archive_gate(app: &AppHandle, force: bool) -> Option<(Arc<Last>, Crew)> {
    let mut g = st(app).lock();
    let last = g.last.clone()?;
    if g.archiving || !g.settings.archive || !g.settings.onboarded {
        return None;
    }
    if !force && now_ms() - g.last_archive < archive_every(g.settings.connected) {
        return None;
    }
    g.archiving = true;
    g.last_archive = now_ms();
    Some((last, g.crew.clone()))
}

fn archive_run(app: &AppHandle, last: &Last, crew: &Crew) {
    let s = st(app);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| archive(&last.sessions, crew, &s.dir, &ArchiveOptions::default())));
    let err = match r {
        Ok(Ok(_)) => None,
        Ok(Err(e)) => Some(format!("Archive: {e}")),
        Err(_) => Some("Archive: failed unexpectedly".to_string()),
    };
    {
        let mut g = s.lock();
        g.archiving = false;
        if err.is_some() {
            g.last_error = err.clone();
        }
    }
    if err.is_some() {
        push(app);
    }
}

/// Fire and forget (the scan loop must not wait for it).
pub fn archive_soon(app: &AppHandle) {
    if let Some((last, crew)) = archive_gate(app, false) {
        let app = app.clone();
        std::thread::spawn(move || archive_run(&app, &last, &crew));
    }
}

/// Forced archive in the background (after connecting).
pub fn archive_forced_soon(app: &AppHandle) {
    if let Some((last, crew)) = archive_gate(app, true) {
        let app = app.clone();
        std::thread::spawn(move || archive_run(&app, &last, &crew));
    }
}

/// Forced archive, waiting for it to finish.
pub fn archive_forced_wait(app: &AppHandle) {
    if let Some((last, crew)) = archive_gate(app, true) {
        archive_run(app, &last, &crew);
    }
}

// ---------- window ----------

const LIGHT_BG: tauri::window::Color = tauri::window::Color(0xff, 0xfb, 0xe6, 0xff);
const DARK_BG: tauri::window::Color = tauri::window::Color(0x1c, 0x19, 0x20, 0xff);

/// Follows Windows' light/dark setting unless the person chose one.
pub fn apply_appearance(app: &AppHandle) {
    let appearance = st(app).lock().settings.appearance.clone();
    let Some(w) = app.get_webview_window("main") else { return };
    let theme = match appearance.as_str() {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    };
    let _ = w.set_theme(theme);
    let dark = match theme {
        Some(t) => t == Theme::Dark,
        None => w.theme().map(|t| t == Theme::Dark).unwrap_or(false),
    };
    let _ = w.set_background_color(Some(if dark { DARK_BG } else { LIGHT_BG }));
}

#[cfg(test)]
mod push_tests {
    #[test]
    fn an_unchanged_view_is_not_sent_again_at_once() {
        assert!(super::worth_sending("{\"a\":1}"));
        assert!(!super::worth_sending("{\"a\":1}"));
        assert!(super::worth_sending("{\"a\":2}"));
        assert!(super::worth_sending("{\"a\":1}"), "a change back is a change");
    }
}
