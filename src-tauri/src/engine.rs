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
use crewroom_core::offices::{apply_placed, listed_elsewhere, load_all, office_dir, owner_of, unclaimed, OfficeData};
use crewroom_core::staff::crew::session_key;
use crewroom_core::{scan, ScanOptions, Session};
use std::path::PathBuf;
use crewroom_core::launch::AgentRun;
use crewroom_core::staff::crew::CrewMember;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Theme};
use tauri_plugin_notification::NotificationExt;

pub fn st(app: &AppHandle) -> &AppState {
    app.state::<AppState>().inner()
}

pub fn view_now(app: &AppHandle) -> Value {
    let tabs = crate::offices::tabs(app);
    let s = st(app);
    let g = s.lock();
    let mut v = build_view(&g, &s.version, &s.home.to_string_lossy(), s.locale.as_deref(), now_ms());
    // Trips into other rooms, as the AI tools' own Crewroom connection wrote them down.
    v["visits"] = serde_json::json!(crewroom_core::rooms::recent_visits(&office_dir(&s.dir, &g.office), 40));
    // The manager's jobs, newest last.
    let jobs = crewroom_core::jobs::all_jobs(&s.dir);
    v["jobs"] = serde_json::json!(jobs[jobs.len().saturating_sub(30)..]);
    if !tabs.is_empty() {
        v["offices"] = Value::Array(tabs);
    }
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
    if crate::state::AGENTS_RENAMED.swap(false, std::sync::atomic::Ordering::SeqCst) {
        sync_agents(app);
    }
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

/// Every office, the open one with its crew as it is in memory.
pub fn offices_now(app: &AppHandle) -> Vec<OfficeData> {
    let s = st(app);
    let mut all = load_all(&s.dir);
    let g = s.lock();
    for o in all.iter_mut().filter(|o| o.office.id == g.office) {
        // The stand-in for a crew file that cannot be read is nobody's crew.
        o.crew = Some(g.crew.clone()).filter(|_| g.crew_error.is_none());
    }
    all
}

pub fn current_office(app: &AppHandle) -> String {
    st(app).lock().office.clone()
}

/// The open office's data folder.
pub fn crew_dir(app: &AppHandle) -> PathBuf {
    office_dir(&st(app).dir, &current_office(app))
}

/// The office a member works in; the open one when nobody has that id.
pub fn office_of_member(app: &AppHandle, id: &str) -> String {
    offices_now(app)
        .into_iter()
        .find(|o| o.crew.as_ref().map_or(false, |c| c.members.iter().any(|m| m.id == id)))
        .map_or_else(|| current_office(app), |o| o.office.id)
}

/// One office's crew with the scan as it sees it, for work that belongs to one of its people.
pub fn snapshot_of(app: &AppHandle, office: &str) -> (Crew, Option<Arc<Last>>, Vec<crewroom_core::launch::Launcher>) {
    let all = offices_now(app);
    let g = st(app).lock();
    let crew = all.iter().find(|o| o.office.id == office).and_then(|o| o.crew.clone()).unwrap_or_else(|| g.crew.clone());
    (crew, g.scanned.as_ref().map(|s| office_last(&all, office, s)), g.tools.clone())
}

/// The data folder of the office a member works in.
pub fn dir_of_member(app: &AppHandle, id: &str) -> PathBuf {
    office_dir(&st(app).dir, &office_of_member(app, id))
}

/// Every name the agents of the other offices go by, so no two agents anywhere share one.
pub fn agent_names_besides(app: &AppHandle, office: &str) -> std::collections::HashSet<String> {
    offices_now(app).into_iter().filter(|o| o.office.id != office).filter_map(|o| o.crew).flat_map(|c| c.members).flat_map(|m| m.agent_names().into_iter().map(str::to_string).collect::<Vec<_>>()).collect()
}

/// Everyone in every office that can be read.
pub fn everyone(app: &AppHandle) -> Vec<CrewMember> {
    offices_now(app).into_iter().filter_map(|o| o.crew).flat_map(|c| c.members).collect()
}

/// `setCrew`: replace one office's crew, save it, tell the window.
pub fn set_office_crew(app: &AppHandle, office: &str, next: Crew) -> Result<(), String> {
    {
        let s = st(app);
        let mut g = s.lock();
        save_office_crew(&s.dir, &mut g, office, next)?;
    }
    push(app);
    Ok(())
}

/// Held over anything that rewrites crews or archives on disk, so an archive pass and a move never cross.
/// Taken before the state lock.
pub static DISK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Adds what a sorting found to the office it started in, as that office is by now.
pub fn save_sorted(app: &AppHandle, office: &str, before: &Crew, built: &Crew) -> Result<(), String> {
    let dir = st(app).dir.clone();
    update_office(app, office, |fresh| {
        apply_placed(fresh, before, built, &listed_elsewhere(&load_all(&dir), office));
        Ok(())
    })
}

/// Read, change and save an office's crew under one lock, so two changes made at once both stay.
/// `f` must not lock the state itself.
pub fn update_office<R>(app: &AppHandle, office: &str, f: impl FnOnce(&mut Crew) -> Result<R, String>) -> Result<R, String> {
    let r = {
        let s = st(app);
        let mut g = s.lock();
        let mut next = if g.office == office { g.crew.clone() } else { crewroom_core::store::load_crew(&office_dir(&s.dir, office)).map_err(|e| e.to_string())? };
        let before = next.clone();
        let r = f(&mut next)?;
        if next != before {
            save_office_crew(&s.dir, &mut g, office, next)?;
        }
        r
    };
    push(app);
    Ok(r)
}

pub fn update_crew<R>(app: &AppHandle, f: impl FnOnce(&mut Crew) -> Result<R, String>) -> Result<R, String> {
    update_office(app, &current_office(app), f)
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
    let Some(members) = all_members(&offices_now(app)) else { return };
    let result = std::panic::catch_unwind(|| sync_global_agents(&s.home, &members));
    match result {
        Ok(map) => s.lock().global_agents = map,
        Err(_) => eprintln!("Could not install the agents in their tools."),
    }
}

/// The member's agent files, installed in its own tool, as the terminal command needs them.
pub fn agent_run(app: &AppHandle, m: &CrewMember) -> Result<Option<AgentRun>, String> {
    let s = st(app);
    let dir = office_dir(&s.dir, &office_of_member(app, &m.id));
    let Some(mut a) = save_agent_files(&dir, m).map_err(|e| e.to_string())? else { return Ok(None) };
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
    if let Err(e) = save_agent_files(&office_dir(&s.dir, &office_of_member(app, &m.id)), &m) {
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
    {
        let mut g = s.lock();
        g.tools = tools;
        g.runner_names = names;
    }
    for o in offices_now(app) {
        let Some(crew) = o.crew else { continue };
        // Agents hired before "Works in" existed get their most-used tool, once.
        let mut next = fill_missing_tools(&crew, &ids).crew;
        // Conversations deleted with an earlier version: forget what was still kept of them.
        crewroom_core::staff::manage::dedupe(&mut next);
        crewroom_core::staff::manage::fix_renamed(&mut next);
        // Each agent goes by its name and role in its AI, and no two agents in any office share a name.
        let taken = agent_names_besides(app, &o.office.id);
        crewroom_core::staff::manage::fix_agent_names_besides(&mut next, &taken);
        crewroom_core::staff::manage::strip_hidden(&mut next);
        if next != crew {
            let mut g = s.lock();
            let _ = save_office_crew(&s.dir, &mut g, &o.office.id, next.clone());
        }
        let _ = crewroom_core::archive::forget_hidden(&next, &o.dir);
        // Keep every agent's definition and project-folder block in step with this version.
        for m in next.members.iter().filter(|x| x.profile.is_some()) {
            let _ = save_agent_files(&o.dir, m);
            for dir in m.profile.as_ref().and_then(|p| p.folders.clone()).unwrap_or_default() {
                let _ = write_project_rules(std::path::Path::new(&dir), m);
            }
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
    let mut r = {
        let mut cache = s.cache.lock().unwrap_or_else(|e| e.into_inner());
        scan(&opts, &mut cache)
    };
    crate::naming::apply(&s.dir, &mut r.sessions);
    {
        let mut g = s.lock();
        let g = &mut *g;
        g.tool_issues = tool_issues(&r.sessions, &r.warnings, &mut g.tool_peak, &mut g.tool_files, &|p: &str| std::path::Path::new(p).exists());
        let scanned = Arc::new(Last { sessions: r.sessions, live: r.live });
        g.last = Some(office_last(&load_all(&s.dir), &g.office, &scanned));
        g.scanned = Some(scanned);
    }
    notify_changes(app);
    crate::naming::tick(app);
    crate::commands::sync_jobs(app);
    crate::away::tick(app);
    push(app);
    crate::commands::adopt_new_terms(app);
    claim_launches_now(app);
    claim_by_mark(app);
    auto_place(app);
    archive_soon(app);
}

fn scanned(app: &AppHandle) -> Option<Arc<Last>> {
    st(app).lock().scanned.clone()
}

// The claims read and change a crew under one lock, so a copy made before a move never brings anyone back.
fn claim_by_mark(app: &AppHandle) {
    let Some(last) = scanned(app) else { return };
    let all = offices_now(app);
    for o in all.iter().filter(|o| o.crew.is_some()) {
        let sessions = unclaimed(&all, &o.office.id, &last.sessions);
        let _ = update_office(app, &o.office.id, |crew| {
            *crew = claim_agent_sessions(crew, &sessions);
            Ok(())
        });
    }
}

fn claim_launches_now(app: &AppHandle) {
    let Some(last) = scanned(app) else { return };
    let all = offices_now(app);
    for o in all.iter().filter(|o| o.crew.is_some()) {
        // Each office claims only for its own people; the other starts stay waiting.
        let (mine, rest): (Vec<_>, Vec<_>) = {
            let g = st(app).lock();
            g.launches.clone().into_iter().partition(|l| o.crew.as_ref().map_or(false, |c| c.members.iter().any(|m| m.id == l.member_id)))
        };
        if mine.is_empty() {
            continue;
        }
        let sessions = unclaimed(&all, &o.office.id, &last.sessions);
        let left = update_office(app, &o.office.id, |crew| {
            let r = claim_launches(crew, &sessions, &mine, now_ms()).map_err(|e| e.to_string())?;
            *crew = r.crew;
            Ok(r.launches)
        });
        if let Ok(left) = left {
            st(app).lock().launches = rest.into_iter().chain(left).collect();
        }
    }
}

/// Windows notifications when someone finishes and waits for you, or hits a usage limit.
fn notify_changes(app: &AppHandle) {
    let s = st(app);
    let Some(last) = scanned(app) else { return };
    let all = offices_now(app);
    let (notices, on) = {
        let mut g = s.lock();
        if !g.settings.onboarded {
            return;
        }
        let seen: std::collections::HashMap<String, String> = g.settings.seen.clone().into_iter().collect();
        let now = now_ms();
        let members: Vec<_> = all
            .iter()
            .filter_map(|o| o.crew.as_ref().map(|c| (c, office_last(&all, &o.office.id, &last))))
            .flat_map(|(c, l)| crewroom_core::office::office_state(c, &l.sessions, &l.live, Some(now), None, Some(&seen)).members)
            .collect();
        let lang = s.lang(&g);
        let g = &mut *g;
        (notice_events(&mut g.last_presence, &mut g.limited, &members, lang), g.settings.notify)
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

/// Keeps every office current without a click .
fn auto_place(app: &AppHandle) {
    let Some(last) = scanned(app) else { return };
    {
        let g = st(app).lock();
        if g.busy.is_some() || !g.settings.onboarded || !g.settings.auto_place {
            return;
        }
    }
    let now = now_ms();
    let quiet = move |x: &Session| quiet_since(x, now);
    let all = offices_now(app);
    for o in &all {
        if o.crew.as_ref().map_or(true, |c| c.members.is_empty()) {
            continue;
        }
        let dir = st(app).dir.clone();
        // Whose each conversation is gets worked out under the lock, so a move just made is seen.
        let placed = update_office(app, &o.office.id, |crew| {
            let last = office_last(&load_all(&dir), &o.office.id, &last);
            let q = quick_place(crew, &last.sessions, None);
            if q.assigned > 0 {
                *crew = mark_placed(crew, &q.crew, PlacedBy::Folder, None);
            }
            Ok((crew.clone(), last))
        });
        let Ok((crew, last)) = placed else { continue };
        let due = pending_sessions(&crew, &last.sessions).iter().any(|x| quiet(x)) && now - st(app).lock().last_ai_run >= AI_EVERY_MS;
        if !due {
            continue;
        }
        st(app).lock().last_ai_run = now;
        let (app, office) = (app.clone(), o.office.id.clone());
        std::thread::spawn(move || {
            let _ = task(&app, "sorting", || {
                let runner = make_runner(&app);
                let lang = ai_language(lang_of(&app));
                // The office it started in, whichever is open when the answer comes.
                let before = offices_now(&app).into_iter().find(|o| o.office.id == office).and_then(|o| o.crew).ok_or("unknown-office")?;
                let r = staff(&before, &last.sessions, &StaffOptions { runner: as_dyn(&runner), language: Some(lang), only: Some(&quiet), ..Default::default() });
                save_sorted(&app, &office, &before, &mark_placed(&before, &r.crew, if r.mode == StaffMode::Ai { PlacedBy::Ai } else { PlacedBy::Folder }, None))
            });
        });
        return;
    }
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

/// What one archive pass works on: each office's folder, conversations and crew.
struct ArchiveJob {
    dir: PathBuf,
    last: Arc<Last>,
    crew: Crew,
    /// Conversations that are another office's, so no copy of theirs stays in this archive.
    gone: Vec<String>,
}

/// Whether a pass is due now; if so it is marked as running.
fn archive_gate(app: &AppHandle, force: bool) -> bool {
    let mut g = st(app).lock();
    if g.scanned.is_none() || g.archiving || !g.settings.archive || !g.settings.onboarded {
        return false;
    }
    if !force && now_ms() - g.last_archive < archive_every(g.settings.connected) {
        return false;
    }
    g.archiving = true;
    g.last_archive = now_ms();
    true
}

fn archive_jobs(app: &AppHandle) -> Option<Vec<ArchiveJob>> {
    let scanned = st(app).lock().scanned.clone()?;
    let all = offices_now(app);
    let jobs = all
        .iter()
        .filter_map(|o| {
            let crew = o.crew.clone()?;
            let gone = if all.len() < 2 {
                vec![]
            } else {
                scanned.sessions.iter().filter(|s| !matches!(owner_of(&all, s), "") && owner_of(&all, s) != o.office.id).map(session_key).collect()
            };
            Some(ArchiveJob { dir: o.dir.clone(), last: office_last(&all, &o.office.id, &scanned), crew, gone })
        })
        .collect();
    Some(jobs)
}

fn archive_run(app: &AppHandle) {
    let s = st(app);
    let mut err = None;
    let held = DISK.lock().unwrap_or_else(|e| e.into_inner());
    // Gathered under the lock, so no move runs between what is read and what is written.
    for j in archive_jobs(app).unwrap_or_default() {
        let opts = ArchiveOptions { gone: j.gone, ..Default::default() };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| archive(&j.last.sessions, &j.crew, &j.dir, &opts)));
        match r {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => err = Some(format!("Archive: {e}")),
            Err(_) => err = Some("Archive: failed unexpectedly".to_string()),
        }
    }
    drop(held);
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
    if archive_gate(app, false) {
        let app = app.clone();
        std::thread::spawn(move || archive_run(&app));
    }
}

/// Forced archive in the background (after connecting).
pub fn archive_forced_soon(app: &AppHandle) {
    if archive_gate(app, true) {
        let app = app.clone();
        std::thread::spawn(move || archive_run(&app));
    }
}

/// Forced archive, waiting for it to finish.
pub fn archive_forced_wait(app: &AppHandle) {
    if archive_gate(app, true) {
        archive_run(app);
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
