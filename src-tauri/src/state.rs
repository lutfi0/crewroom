//! App state, settings and the pure parts of the View (no Tauri types, so they are unit tested).
use crewroom_core::launch::{Launcher, LauncherKind, LAUNCHERS};
use crewroom_core::office::{office_state, MemberView, OfficeState, Presence};
use crewroom_core::offices::{self, OfficeData};
use crewroom_core::staff::crew::{ref_key, Crew, CrewMember, PlacedBy};
use crewroom_core::staff::digest::staffable;
use crewroom_core::staff::global_agents::{GlobalAgent, GlobalAgentState};
use crewroom_core::staff::native::{bound_tool, AGENT_TOOLS};
use crewroom_core::staff::persona::{MAX_TRAITS, TRAITS};
use crewroom_core::staff::start::Launch;
use crewroom_core::{LiveSession, ScanCache, Session, ToolId};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

pub const REFRESH_MS: u64 = 4000;
pub const QUIET_MS: f64 = 2.0 * 60_000.0;
pub const AI_EVERY_MS: i64 = 10 * 60_000;

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// "auto" | "tr" | "en"
    pub ui_language: String,
    /// "subscription" | "none"
    pub ai_source: String,
    pub ai_tool: String,
    pub auto_place: bool,
    /// The manager's jobs start at once, without a press on Start.
    pub auto_start: bool,
    pub archive: bool,
    pub notify: bool,
    /// Look for a newer Crewroom on GitHub now and then.
    pub updates: bool,
    /// Name conversations again with the person's AI once their talk has gone on a while.
    pub auto_titles: bool,
    /// "system" | "light" | "dark"
    pub appearance: String,
    pub theme: String,
    pub theme_custom: BTreeMap<String, String>,
    pub onboarded: bool,
    pub connected: bool,
    /// Folder of the Markdown notes (the vault). Empty means `<data dir>/archive`.
    pub vault_path: String,
    /// Shown on a sign on the office wall. Empty means no sign.
    pub company_name: String,
    pub seen: BTreeMap<String, String>,
    /// The rooms that existed before unlocked rooms became open to everyone have been locked.
    pub room_access_opened: bool,
    /// The person has not yet been told about that.
    pub rooms_notice: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            ui_language: "auto".into(),
            ai_source: "subscription".into(),
            ai_tool: String::new(),
            auto_place: true,
            auto_start: true,
            archive: true,
            notify: true,
            updates: true,
            auto_titles: true,
            appearance: "system".into(),
            theme: "classic".into(),
            theme_custom: BTreeMap::new(),
            onboarded: false,
            connected: false,
            vault_path: String::new(),
            company_name: String::new(),
            seen: BTreeMap::new(),
            room_access_opened: false,
            rooms_notice: false,
        }
    }
}

/// Unlocked rooms used to be closed to outsiders. Rooms from that time are locked, once. False when
/// that could not be saved: the helper that opens unlocked rooms must then not be installed.
pub fn lock_old_rooms(dir: &Path, crew: &mut Crew, settings: &mut Settings) -> bool {
    if settings.room_access_opened {
        return true;
    }
    let had = crew.rooms.iter().any(|r| !r.locked);
    crew.rooms.iter_mut().for_each(|r| r.locked = true);
    if had && crewroom_core::store::save_crew(dir, crew).is_err() {
        return false;
    }
    settings.room_access_opened = true;
    settings.rooms_notice = had;
    true
}

fn same_kind(a: &Value, b: &Value) -> bool {
    matches!((a, b), (Value::String(_), Value::String(_)) | (Value::Bool(_), Value::Bool(_)) | (Value::Object(_), Value::Object(_)))
}

/// Shallow merge of the file's JSON over the defaults; a field of the wrong type keeps its default.
/// Anything that is not a JSON object (a first run, a broken file) gives the defaults.
pub fn parse_settings(text: &str) -> Settings {
    let defaults = Settings::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(text) else { return defaults };
    let Ok(Value::Object(mut merged)) = serde_json::to_value(&defaults) else { return defaults };
    for (k, v) in saved {
        if merged.get(&k).map_or(false, |d| same_kind(d, &v)) {
            merged.insert(k, v);
        }
    }
    // Object-valued maps must hold strings only.
    for k in ["themeCustom", "seen"] {
        if let Some(Value::Object(o)) = merged.get_mut(k) {
            o.retain(|_, v| v.is_string());
        }
    }
    serde_json::from_value(Value::Object(merged)).unwrap_or(defaults)
}

pub fn load_settings(file: &Path) -> Settings {
    std::fs::read_to_string(file).map(|t| parse_settings(&t)).unwrap_or_default()
}

pub fn save_settings(dir: &Path, file: &Path, s: &Settings) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut text = serde_json::to_string_pretty(s).unwrap_or_default();
    text.push('\n');
    std::fs::write(file, text)
}

/// Control characters go, runs of spaces become one, and the name is cut at 24 characters.
pub fn clean_company_name(v: &str) -> String {
    let flat: String = v.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    flat.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(24).collect::<String>().trim().to_string()
}

fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// The renderer's `settings:set`: anything invalid is ignored. Returns true when `appearance` changed.
pub fn apply_settings_patch(s: &mut Settings, patch: &Value, runner_names: &[String]) -> bool {
    let str_of = |k: &str| patch.get(k).and_then(Value::as_str);
    if let Some(v) = str_of("uiLanguage").filter(|v| matches!(*v, "auto" | "tr" | "en")) {
        s.ui_language = v.into();
    }
    if let Some(v) = str_of("aiSource").filter(|v| matches!(*v, "subscription" | "none")) {
        s.ai_source = v.into();
    }
    if let Some(v) = str_of("aiTool").filter(|v| v.is_empty() || runner_names.iter().any(|r| r == v)) {
        s.ai_tool = v.into();
    }
    for (k, slot) in [("autoPlace", &mut s.auto_place), ("autoStart", &mut s.auto_start), ("archive", &mut s.archive), ("notify", &mut s.notify), ("updates", &mut s.updates), ("autoTitles", &mut s.auto_titles)] {
        if let Some(b) = patch.get(k).and_then(Value::as_bool) {
            *slot = b;
        }
    }
    if let Some(v) = str_of("theme").filter(|v| (2..=20).contains(&v.len()) && v.chars().all(|c| c.is_ascii_lowercase())) {
        s.theme = v.into();
    }
    // An absolute folder, or empty for the default. Anything else is ignored.
    if let Some(v) = str_of("vaultPath").map(str::trim) {
        if v.is_empty() || Path::new(v).is_absolute() {
            s.vault_path = v.into();
        }
    }
    // A short name for the wall sign: one line of plain text, at most 24 characters.
    if let Some(v) = str_of("companyName") {
        s.company_name = clean_company_name(v);
    }
    // Only ever put away from the window.
    if patch.get("roomsNotice") == Some(&Value::Bool(false)) {
        s.rooms_notice = false;
    }
    let mut appearance_changed = false;
    if let Some(v) = str_of("appearance").filter(|v| matches!(*v, "system" | "light" | "dark")) {
        s.appearance = v.into();
        appearance_changed = true;
    }
    if let Some(o) = patch.get("themeCustom").and_then(Value::as_object) {
        let mut clean = BTreeMap::new();
        for k in ["wall", "floor", "furniture", "accent"] {
            if let Some(v) = o.get(k).and_then(Value::as_str).filter(|v| is_hex_color(v)) {
                clean.insert(k.to_string(), v.to_string());
            }
        }
        s.theme_custom = clean;
    }
    appearance_changed
}

/// "tr" when the interface is Turkish (chosen, or the computer's language), else "en".
pub fn ui_lang(s: &Settings, locale: Option<&str>) -> &'static str {
    match s.ui_language.as_str() {
        "tr" => "tr",
        "en" => "en",
        _ => {
            if locale.map_or(false, |l| l.to_lowercase().starts_with("tr")) {
                "tr"
            } else {
                "en"
            }
        }
    }
}

pub fn ai_language(lang: &str) -> &'static str {
    if lang == "tr" {
        "Turkish"
    } else {
        "English"
    }
}

// ---------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------

pub struct Last {
    pub sessions: Vec<Session>,
    pub live: Vec<LiveSession>,
}

pub struct Inner {
    pub settings: Settings,
    /// The crew of the open office.
    pub crew: Crew,
    /// The latest scan as the open office sees it.
    pub last: Option<Arc<Last>>,
    /// The id of the open office.
    pub office: String,
    /// The latest scan with every office's conversations.
    pub scanned: Option<Arc<Last>>,
    pub tools: Vec<Launcher>,
    pub runner_names: Vec<String>,
    pub busy: Option<String>,
    pub last_error: Option<String>,
    pub global_agents: BTreeMap<String, GlobalAgent>,
    pub launches: Vec<Launch>,
    pub last_presence: HashMap<String, Presence>,
    pub limited: HashSet<String>,
    pub last_ai_run: i64,
    pub last_archive: i64,
    pub archiving: bool,
    /// Session pointers in crew.json that this version could not read (a newer version wrote them).
    pub crew_skipped: usize,
    /// Why crew.json could not be read at all (the app started with an empty crew; a copy was kept).
    pub crew_error: Option<String>,
    /// The last "test the connection" result, as shown to the person.
    pub mcp_check: Option<Value>,
    /// Tools that could not be read, or only partly, from the latest scan.
    pub tool_issues: Vec<Value>,
    /// Most conversations each tool has shown this run, to notice one that suddenly shows none.
    pub tool_peak: HashMap<String, usize>,
    /// The files each tool's conversations were last read from, to tell "cannot read it any more" from "it was removed".
    pub tool_files: HashMap<String, Vec<String>>,
    /// The newer version found on GitHub, when there is one.
    pub update: Option<String>,
}

pub struct AppState {
    pub inner: Mutex<Inner>,
    pub cache: Mutex<ScanCache>,
    pub dir: PathBuf,
    pub home: PathBuf,
    pub version: String,
    pub locale: Option<String>,
}

impl AppState {
    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn settings_file(&self) -> PathBuf {
        self.dir.join("settings.json")
    }
    pub fn lang(&self, inner: &Inner) -> &'static str {
        ui_lang(&inner.settings, self.locale.as_deref())
    }
}

pub fn office(inner: &Inner, last: &Last, now: i64) -> OfficeState {
    let seen: HashMap<String, String> = inner.settings.seen.clone().into_iter().collect();
    office_state(&inner.crew, &last.sessions, &last.live, Some(now), None, Some(&seen))
}

// ---------------------------------------------------------------------------------------------
// Offices
// ---------------------------------------------------------------------------------------------

/// The scan as one office sees it.
pub fn office_last(all: &[OfficeData], office: &str, scanned: &Arc<Last>) -> Arc<Last> {
    if all.len() < 2 {
        return scanned.clone();
    }
    let sessions = offices::sessions_for(all, office, &scanned.sessions);
    // What is running follows its conversation; one not read yet shows in the first office.
    let keys = |list: &[Session]| list.iter().map(|s| (s.tool, s.id.clone())).collect::<std::collections::HashSet<_>>();
    let (mine, known) = (keys(&sessions), keys(&scanned.sessions));
    let live = scanned
        .live
        .iter()
        .filter(|l| {
            let key = (l.tool, l.session_id.clone());
            mine.contains(&key) || (office == offices::MAIN && !known.contains(&key))
        })
        .cloned()
        .collect();
    Arc::new(Last { sessions, live })
}

/// Saves an office's crew in that office's own folder, whichever office is open by now.
/// Set when an agent took a new name: its AI's agent folders are brought in step on the next push.
pub static AGENTS_RENAMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn save_office_crew(root: &Path, inner: &mut Inner, office: &str, mut next: Crew) -> Result<(), String> {
    let all = offices::load_all(root);
    let data = all.iter().find(|o| o.office.id == office).ok_or("unknown-office")?;
    // With other offices around, an unreadable one is left as it is: what it holds is not known.
    if data.crew.is_none() && all.len() > 1 {
        return Err("office-unreadable".into());
    }
    let open = inner.office == office;
    // Whatever built it, a conversation is listed once, and a deleted one nowhere else.
    crewroom_core::staff::manage::dedupe(&mut next);
    if let Some(before) = if open { Some(&inner.crew) } else { data.crew.as_ref() } {
        offices::unique_ids(&all, office, before, &mut next);
    }
    // An agent renamed, or with a new role, goes by its new name in its AI (no two agents anywhere alike).
    let taken: HashSet<String> = all.iter().filter(|o| o.office.id != office).filter_map(|o| o.crew.as_ref()).flat_map(|c| c.members.iter()).flat_map(|m| m.agent_names().into_iter().map(str::to_string).collect::<Vec<_>>()).collect();
    let was: HashMap<String, String> = next.members.iter().map(|m| (m.id.clone(), m.agent_name().to_string())).collect();
    if crewroom_core::staff::manage::fix_agent_names_besides(&mut next, &taken) {
        for m in next.members.iter().filter(|m| was.get(&m.id).map(String::as_str) != Some(m.agent_name())) {
            let _ = crewroom_core::staff::native::save_agent_files(&data.dir, m);
        }
        AGENTS_RENAMED.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    crewroom_core::store::save_crew(&data.dir, &next).map_err(|e| e.to_string())?;
    if open {
        inner.crew = next;
    }
    Ok(())
}

/// Everyone in every office, or nothing when an office cannot be read: agent files are only ever removed
/// from a complete list.
pub fn all_members(all: &[OfficeData]) -> Option<Vec<CrewMember>> {
    all.iter().map(|o| o.crew.as_ref().map(|c| c.members.clone())).collect::<Option<Vec<_>>>().map(|v| v.concat())
}

// ---------------------------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------------------------

fn tilde(p: &str, home: &str) -> String {
    if !home.is_empty() && p.to_lowercase().starts_with(&home.to_lowercase()) {
        if let Some(rest) = p.get(home.len()..) {
            return format!("~{rest}");
        }
    }
    p.to_string()
}

fn tool_label(l: &Launcher) -> &str {
    l.label
}

/// What went wrong reading each tool in one scan, for the window to say out loud instead of
/// the tool quietly missing from the list:
/// - `failed`: the reader gave up (a locked database, a changed format); `detail` is why.
/// - `partial`: it read the tool but skipped parts of some conversations.
/// - `vanished`: it showed conversations earlier in this run and now shows none, although the files
///   they were read from are still there. When those files are gone the person removed the tool or
///   its history, which is not a fault: the tool is simply forgotten.
pub fn tool_issues(sessions: &[Session], warnings: &[String], peak: &mut HashMap<String, usize>, files: &mut HashMap<String, Vec<String>>, exists: &dyn Fn(&str) -> bool) -> Vec<Value> {
    use crewroom_core::archive::tool_name;
    let mut out: Vec<Value> = vec![];
    let mut failed: HashSet<String> = HashSet::new();
    for w in warnings {
        let (name, detail) = w.split_once(": ").unwrap_or(("Crewroom", w.as_str()));
        failed.insert(name.to_string());
        out.push(json!({ "tool": name, "kind": "failed", "detail": detail }));
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut partial: BTreeMap<&str, usize> = BTreeMap::new();
    for s in sessions {
        *counts.entry(s.tool.as_str()).or_insert(0) += 1;
        if !s.warnings.is_empty() {
            *partial.entry(s.tool.as_str()).or_insert(0) += 1;
        }
    }
    for (id, n) in &partial {
        out.push(json!({ "tool": tool_name(id), "kind": "partial", "count": n }));
    }
    for (id, n) in &counts {
        let p = peak.entry(id.to_string()).or_insert(0);
        *p = (*p).max(*n);
        // Where this tool's conversations were read from, as of the last scan that showed any.
        let mut seen: Vec<String> = sessions.iter().filter(|s| s.tool.as_str() == *id).map(|s| s.source_file.clone()).collect();
        seen.sort();
        seen.dedup();
        files.insert(id.to_string(), seen);
    }
    let gone: Vec<String> = peak
        .keys()
        .filter(|id| !counts.contains_key(id.as_str()) && !files.get(*id).map_or(false, |f| f.iter().any(|p| exists(p))))
        .cloned()
        .collect();
    for id in gone {
        peak.remove(&id);
        files.remove(&id);
    }
    for (id, p) in peak.iter() {
        let name = tool_name(id);
        let named_in_a_failure = failed.iter().any(|f| {
            let (a, b) = (f.to_lowercase(), name.to_lowercase());
            a.contains(&b) || b.contains(&a)
        });
        if *p > 0 && !counts.contains_key(id.as_str()) && !named_in_a_failure {
            out.push(json!({ "tool": name, "kind": "vanished", "count": p }));
        }
    }
    out
}

/// Conversations found per tool, for the first-run screen.
pub fn found(sessions: &[Session]) -> Vec<Value> {
    let mut order: Vec<ToolId> = vec![];
    let mut by: HashMap<ToolId, Vec<&Session>> = HashMap::new();
    for s in staffable(sessions) {
        if !by.contains_key(&s.tool) {
            order.push(s.tool);
        }
        by.entry(s.tool).or_default().push(s);
    }
    order
        .into_iter()
        .map(|tool| {
            let list = &by[&tool];
            let mut dates: Vec<&str> = list.iter().filter_map(|s| s.started_at.as_deref()).filter(|d| !d.is_empty()).collect();
            dates.sort();
            let mut o = Map::new();
            o.insert("tool".into(), json!(tool.as_str()));
            o.insert("conversations".into(), json!(list.len()));
            if let Some(f) = dates.first() {
                o.insert("first".into(), json!(f));
            }
            if let Some(l) = dates.last() {
                o.insert("last".into(), json!(l));
            }
            Value::Object(o)
        })
        .collect()
}

/// Conversations sorted by themselves in the last two days (newest first, at most 8).
pub fn recent(crew: &Crew, now: i64) -> Vec<Value> {
    let since = (now - 48 * 3_600_000) as f64;
    let mut out: Vec<(String, Value)> = vec![];
    for m in &crew.members {
        for r in &m.sessions {
            let Some(at) = r.placed_at.as_deref().filter(|a| !a.is_empty()) else { continue };
            let by = match r.placed_by {
                Some(PlacedBy::Ai) => "ai",
                Some(PlacedBy::Folder) => "folder",
                _ => continue,
            };
            if crewroom_core::office::parse_ms(at) < since {
                continue;
            }
            out.push((
                at.to_string(),
                json!({
                    "key": ref_key(r),
                    "label": r.label.clone().or_else(|| r.title.clone()).unwrap_or_default(),
                    "tool": r.tool.as_str(),
                    "memberId": m.id,
                    "memberName": m.name,
                    "placedBy": by,
                    "placedAt": at,
                }),
            ));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().take(8).map(|(_, v)| v).collect()
}

/// Popular tools that are not installed; an app counts as present when its terminal twin is.
pub fn missing(installed: &[Launcher]) -> Vec<Value> {
    let strip = |l: &str| l.strip_suffix(" (IDE)").unwrap_or(l).to_string();
    let have: HashSet<String> = installed.iter().map(|t| strip(t.label)).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    LAUNCHERS
        .iter()
        .filter(|l| l.site.is_some() && !installed.iter().any(|t| t.id == l.id) && !have.contains(&strip(l.label)))
        .filter(|l| seen.insert(l.label))
        .map(|l| json!({ "label": l.label, "site": l.site }))
        .collect()
}

fn agent_capable(id: &str) -> bool {
    AGENT_TOOLS.iter().any(|(i, _)| *i == id)
}

pub fn build_view(inner: &Inner, version: &str, home: &str, locale: Option<&str>, now: i64) -> Value {
    let lang = ui_lang(&inner.settings, locale);
    let mut v = Map::new();
    v.insert("version".into(), json!(version));
    v.insert("ready".into(), json!(inner.last.is_some()));
    v.insert("onboarded".into(), json!(inner.settings.onboarded));
    v.insert("lang".into(), json!(lang));
    if let Some(last) = &inner.last {
        if let Ok(o) = serde_json::to_value(office(inner, last, now)) {
            v.insert("office".into(), o);
        }
    }
    let empty: Vec<Session> = vec![];
    let sessions = inner.last.as_ref().map(|l| &l.sessions).unwrap_or(&empty);
    v.insert("found".into(), Value::Array(found(sessions)));
    v.insert("settings".into(), serde_json::to_value(&inner.settings).unwrap_or(Value::Null));
    v.insert(
        "tools".into(),
        Value::Array(
            inner
                .tools
                .iter()
                .map(|t| json!({ "id": t.id, "label": tool_label(t), "canStart": t.start.is_some(), "kind": if t.kind == LauncherKind::App { "app" } else { "cli" } }))
                .collect(),
        ),
    );
    v.insert("missing".into(), Value::Array(missing(&inner.tools)));
    v.insert("toolNames".into(), Value::Object(LAUNCHERS.iter().map(|l| (l.id.to_string(), json!(l.label))).collect()));
    v.insert(
        "traits".into(),
        Value::Array(TRAITS.iter().map(|x| json!({ "id": x.id, "name": x.name, "blurb": x.blurb, "sign": x.sign, "clashes": x.clashes })).collect()),
    );
    v.insert("maxTraits".into(), json!(MAX_TRAITS));
    v.insert("agentTools".into(), json!(inner.tools.iter().filter(|t| agent_capable(t.id)).map(|t| t.id).collect::<Vec<_>>()));
    v.insert("agentCapable".into(), json!(AGENT_TOOLS.iter().map(|(i, _)| *i).collect::<Vec<_>>()));
    v.insert(
        "installed".into(),
        Value::Object(
            inner
                .global_agents
                .iter()
                .map(|(id, g)| {
                    let state = match g.state {
                        GlobalAgentState::Installed => "installed",
                        GlobalAgentState::Taken => "taken",
                        GlobalAgentState::Failed => "failed",
                    };
                    (id.clone(), json!({ "tool": g.tool.as_str(), "file": tilde(&g.file.to_string_lossy(), home), "state": state }))
                })
                .collect(),
        ),
    );
    v.insert("ai".into(), json!(ai_order(&inner.settings, &inner.runner_names)));
    v.insert("aiFound".into(), json!(inner.runner_names));
    v.insert("rooms".into(), json!(inner.crew.rooms));
    if let Some(f) = inner.crew.extra.get("floor") {
        v.insert("floor".into(), f.clone());
    }
    v.insert("leftOut".into(), json!(inner.crew.unplaced.len()));
    v.insert("recent".into(), Value::Array(recent(&inner.crew, now)));
    if let Some(b) = &inner.busy {
        v.insert("busy".into(), json!(b));
    }
    if let Some(e) = &inner.last_error {
        v.insert("error".into(), json!(e));
    }
    if let Some(u) = &inner.update {
        v.insert("update".into(), json!(u));
    }
    // Things that are quietly not working, so they are said out loud.
    v.insert(
        "health".into(),
        json!({ "crewSkipped": inner.crew_skipped, "crewError": inner.crew_error, "tools": inner.tool_issues, "mcp": inner.mcp_check }),
    );
    Value::Object(v)
}

/// AI tools in the order they are tried (empty when the person chose not to use AI).
pub fn ai_order(s: &Settings, names: &[String]) -> Vec<String> {
    if s.ai_source == "none" {
        return vec![];
    }
    names.iter().filter(|n| **n == s.ai_tool).chain(names.iter().filter(|n| **n != s.ai_tool)).cloned().collect()
}

// ---------------------------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub member_id: String,
    pub title: String,
    pub body: String,
}

fn done_t(lang: &str, n: &str) -> (String, &'static str) {
    if lang == "tr" {
        (format!("{n} işini bitirdi"), "Sonuca bakabilirsin.")
    } else {
        (format!("{n} finished"), "You can check the result.")
    }
}
fn waiting_t(lang: &str, n: &str) -> (String, &'static str) {
    if lang == "tr" {
        (format!("{n} seni bekliyor"), "Sana bir şey soruyor.")
    } else {
        (format!("{n} is waiting for you"), "They are asking you something.")
    }
}
fn limit_t(lang: &str, n: &str, agent: bool) -> (String, &'static str) {
    match (lang == "tr", agent) {
        (true, false) => (format!("{n}: kota doldu"), "İşe başka bir araçla devam edebilirsin."),
        (true, true) => (format!("{n}: kota doldu"), "Kota yenilenince kaldığı yerden devam eder."),
        (false, false) => (format!("{n}: usage limit reached"), "You can continue in another tool."),
        (false, true) => (format!("{n}: usage limit reached"), "It carries on once the limit resets."),
    }
}

/// Updates the remembered presence / limit state and returns the notifications that are due
/// (whether or not they will be shown: the caller applies the notify setting and window focus).
pub fn notice_events(last_presence: &mut HashMap<String, Presence>, limited: &mut HashSet<String>, members: &[MemberView], lang: &str) -> Vec<Notice> {
    let mut out = vec![];
    for m in members {
        let id = &m.member.id;
        let name = &m.member.name;
        let before = last_presence.insert(id.clone(), m.activity.presence);
        let mut push = |(title, body): (String, &str)| out.push(Notice { member_id: id.clone(), title, body: body.to_string() });
        if before == Some(Presence::Working) && m.activity.presence == Presence::Waiting {
            push(waiting_t(lang, name));
        }
        if before == Some(Presence::Working) && m.activity.presence == Presence::Done {
            push(done_t(lang, name));
        }
        if m.limit.is_some() && !limited.contains(id) {
            limited.insert(id.clone());
            if before.is_some() {
                push(limit_t(lang, name, bound_tool(&m.member).is_some()));
            }
        }
        if m.limit.is_none() {
            limited.remove(id);
        }
    }
    out
}

#[cfg(test)]
pub fn tests_member(id: &str) -> crewroom_core::staff::crew::CrewMember {
    tests::member(id, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_from_before_are_locked_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut crew, id) = crewroom_core::rooms::add_room(&empty_crew(None), "Studio", None).unwrap();
        let mut s = Settings::default();
        // A crew file that cannot be saved: nothing is marked done.
        let blocked = tmp.path().join("file");
        std::fs::write(&blocked, "x").unwrap();
        assert!(!lock_old_rooms(&blocked, &mut crew.clone(), &mut s));
        assert!(!s.room_access_opened && !s.rooms_notice);
        assert!(lock_old_rooms(tmp.path(), &mut crew, &mut s));
        assert!(crew.rooms[0].locked && s.room_access_opened && s.rooms_notice);
        assert!(crewroom_core::store::load_crew(tmp.path()).unwrap().rooms[0].locked);
        // A room the person opened stays open at the next start.
        let mut crew = crewroom_core::rooms::lock_room(&crew, &id, false, None).unwrap();
        assert!(lock_old_rooms(tmp.path(), &mut crew, &mut s) && !crew.rooms[0].locked);
        // Without rooms there is nothing to tell.
        let mut new = Settings::default();
        assert!(lock_old_rooms(tmp.path(), &mut empty_crew(None), &mut new));
        assert!(new.room_access_opened && !new.rooms_notice);
    }
    use crewroom_core::office::{Activity, MemberLimit};
    use crewroom_core::staff::crew::{empty_crew, Confidence, CrewMember, SessionRef};
    use crewroom_core::staff::crew::MemberProfile;

    pub fn member(id: &str, tool: Option<&str>) -> CrewMember {
        CrewMember {
            id: id.into(),
            name: id.to_uppercase(),
            role: "r".into(),
            summary: "s".into(),
            confidence: Confidence::High,
            reason: "x".into(),
            sessions: vec![],
            created_at: "t".into(),
            updated_at: "t".into(),
            profile: tool.map(|t| MemberProfile { rules: vec![], notes: String::new(), approved_at: "t".into(), tool: Some(t.into()), persona: None, folders: None, changed_at: None, extra: Default::default() }),
            extra: Default::default(),
        }
    }

    fn view(m: CrewMember, presence: Presence, limited: bool) -> MemberView {
        let limit = limited.then(|| MemberLimit { tool: ToolId::ClaudeCode, session_id: "s".into(), at: "t".into(), resets_at: None, text: None });
        MemberView { member: m, activity: Activity { presence, tool: None, origin: None, session_id: None, label: None, last_seen: None, since: None }, limit, helpers: 0, idle_days: None, usage: Default::default() }
    }

    #[test]
    fn settings_merge_over_defaults_and_ignore_bad_types() {
        assert_eq!(parse_settings("not json"), Settings::default());
        assert_eq!(parse_settings("[1]"), Settings::default());
        let s = parse_settings("{\"theme\":\"dusk\",\"notify\":false,\"autoPlace\":\"yes\",\"seen\":{\"a\":\"t\",\"b\":3},\"extra\":1}");
        assert_eq!(s.theme, "dusk");
        assert!(!s.notify);
        assert!(s.auto_place);
        assert_eq!(s.seen.len(), 1);
        assert_eq!(s.ui_language, "auto");
        let s = parse_settings("\u{feff}{\"onboarded\":true}");
        assert!(s.onboarded);
    }

    #[test]
    fn settings_round_trip_has_the_renderers_shape() {
        let v = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(v["uiLanguage"], "auto");
        assert_eq!(v["aiSource"], "subscription");
        assert_eq!(v["autoPlace"], true);
        assert_eq!(v["updates"], true);
        assert_eq!(v["themeCustom"], json!({}));
        assert_eq!(v["seen"], json!({}));
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("n").join("settings.json");
        let mut s = Settings::default();
        s.theme = "dusk".into();
        save_settings(&tmp.path().join("n"), &f, &s).unwrap();
        assert!(std::fs::read_to_string(&f).unwrap().ends_with("}\n"));
        assert_eq!(load_settings(&f), s);
    }

    #[test]
    fn patch_validates_every_field() {
        let mut s = Settings::default();
        let runners = vec!["claude".to_string()];
        let ch = apply_settings_patch(
            &mut s,
            &json!({"uiLanguage":"tr","aiSource":"bogus","aiTool":"codex","autoPlace":false,"archive":"no","notify":false,"theme":"Bad1","appearance":"dark","onboarded":true,"connected":true,"themeCustom":{"wall":"#AABBCC","floor":"red","accent":"#12345","x":"#000000"}}),
            &runners,
        );
        assert!(ch);
        assert_eq!(s.ui_language, "tr");
        assert_eq!(s.ai_source, "subscription");
        assert_eq!(s.ai_tool, "");
        assert!(!s.auto_place && s.archive && !s.notify);
        // The notes folder accepts an absolute path or empty; anything else is ignored.
        let mut v = Settings::default();
        let abs = if cfg!(windows) { "C:\\Notes" } else { "/notes" };
        apply_settings_patch(&mut v, &json!({"vaultPath": abs}), &[]);
        assert_eq!(v.vault_path, abs);
        apply_settings_patch(&mut v, &json!({"vaultPath": "relative/x"}), &[]);
        assert_eq!(v.vault_path, abs);
        apply_settings_patch(&mut v, &json!({"companyName": "  Acme 
  Studio  "}), &[]);
        assert_eq!(v.company_name, "Acme Studio");
        apply_settings_patch(&mut v, &json!({"companyName": "A very long company name that goes on and on"}), &[]);
        assert_eq!(v.company_name.chars().count(), 24);
        apply_settings_patch(&mut v, &json!({"companyName": ""}), &[]);
        assert_eq!(v.company_name, "");
        apply_settings_patch(&mut v, &json!({"vaultPath": "  "}), &[]);
        assert_eq!(v.vault_path, "");
        assert_eq!(s.theme, "classic");
        assert_eq!(s.appearance, "dark");
        assert!(!s.onboarded && !s.connected);
        assert_eq!(s.theme_custom, BTreeMap::from([("wall".to_string(), "#AABBCC".to_string())]));
        assert!(!apply_settings_patch(&mut s, &json!({"aiTool":"claude","theme":"night"}), &runners));
        assert_eq!((s.ai_tool.as_str(), s.theme.as_str()), ("claude", "night"));
        apply_settings_patch(&mut s, &json!({"aiTool":""}), &runners);
        assert_eq!(s.ai_tool, "");
        apply_settings_patch(&mut s, &json!({"themeCustom":{}}), &runners);
        assert!(s.theme_custom.is_empty());
    }

    #[test]
    fn language_follows_the_setting_then_the_computer() {
        let mut s = Settings::default();
        assert_eq!(ui_lang(&s, Some("tr-TR")), "tr");
        assert_eq!(ui_lang(&s, Some("en-US")), "en");
        assert_eq!(ui_lang(&s, None), "en");
        s.ui_language = "en".into();
        assert_eq!(ui_lang(&s, Some("tr-TR")), "en");
        s.ui_language = "tr".into();
        assert_eq!(ui_lang(&s, Some("en-US")), "tr");
        assert_eq!(ai_language("tr"), "Turkish");
        assert_eq!(ai_language("en"), "English");
    }

    #[test]
    fn notifies_when_work_finishes_asks_or_hits_a_limit() {
        let mut lp = HashMap::new();
        let mut lim = HashSet::new();
        let free = member("ada", None);
        // First sight of a member never notifies, except nothing here.
        assert!(notice_events(&mut lp, &mut lim, &[view(free.clone(), Presence::Working, false)], "en").is_empty());
        let n = notice_events(&mut lp, &mut lim, &[view(free.clone(), Presence::Waiting, false)], "en");
        assert_eq!(n, vec![Notice { member_id: "ada".into(), title: "ADA is waiting for you".into(), body: "They are asking you something.".into() }]);
        // Waiting -> done does not notify (only working -> ...).
        assert!(notice_events(&mut lp, &mut lim, &[view(free.clone(), Presence::Done, false)], "en").is_empty());
        notice_events(&mut lp, &mut lim, &[view(free.clone(), Presence::Working, false)], "en");
        let n = notice_events(&mut lp, &mut lim, &[view(free.clone(), Presence::Done, false)], "tr");
        assert_eq!(n[0].title, "ADA işini bitirdi");
        assert_eq!(n[0].body, "Sonuca bakabilirsin.");
        // A limit notifies once, with the agent wording for a bound agent, and again after it clears.
        let agent = member("bo", Some("claude"));
        let n = notice_events(&mut lp, &mut lim, &[view(free.clone(), Presence::Off, false), view(agent.clone(), Presence::Off, false)], "en");
        assert!(n.is_empty());
        let n = notice_events(&mut lp, &mut lim, &[view(agent.clone(), Presence::Off, true)], "en");
        assert_eq!(n, vec![Notice { member_id: "bo".into(), title: "BO: usage limit reached".into(), body: "It carries on once the limit resets.".into() }]);
        assert!(notice_events(&mut lp, &mut lim, &[view(agent.clone(), Presence::Off, true)], "en").is_empty());
        notice_events(&mut lp, &mut lim, &[view(agent.clone(), Presence::Off, false)], "en");
        let n = notice_events(&mut lp, &mut lim, &[view(free.clone(), Presence::Off, true)], "tr");
        assert_eq!(n[0].body, "İşe başka bir araçla devam edebilirsin.");
        // A member seen for the first time with a limit is remembered silently.
        let new = member("cy", None);
        assert!(notice_events(&mut lp, &mut lim, &[view(new, Presence::Off, true)], "en").is_empty());
        assert!(lim.contains("cy"));
    }

    fn sref(id: &str, at: Option<&str>, by: Option<PlacedBy>) -> SessionRef {
        SessionRef {
            tool: ToolId::Codex,
            id: id.into(),
            title: Some("T".into()),
            label: None,
            folder: None,
            started_at: None,
            origin: None,
            user_messages: 1,
            placed_at: at.map(String::from),
            placed_by: by,
            brief_at: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn recent_lists_automatic_placements_of_the_last_two_days_newest_first() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-11T12:00:00Z").unwrap().timestamp_millis();
        let mut crew = empty_crew(None);
        let mut m = member("ada", None);
        m.sessions = vec![
            sref("a", Some("2026-11-11T10:00:00.000Z"), Some(PlacedBy::Ai)),
            sref("b", Some("2026-11-11T11:00:00.000Z"), Some(PlacedBy::Folder)),
            sref("c", Some("2026-11-11T11:30:00.000Z"), Some(PlacedBy::You)),
            sref("d", Some("2026-11-01T11:30:00.000Z"), Some(PlacedBy::Ai)),
            sref("e", None, Some(PlacedBy::Ai)),
        ];
        crew.members.push(m);
        let r = recent(&crew, now);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0]["key"], "codex:b");
        assert_eq!(r[0]["placedBy"], "folder");
        assert_eq!(r[0]["label"], "T");
        assert_eq!(r[1]["key"], "codex:a");
        assert_eq!(r[1]["memberName"], "ADA");
    }

    #[test]
    fn view_has_the_shape_the_renderer_reads() {
        let inner = Inner {
            office: offices::MAIN.into(),
            scanned: None,
            settings: Settings::default(),
            crew: empty_crew(None),
            last: None,
            tools: vec![],
            runner_names: vec!["claude".into(), "codex".into()],
            busy: Some("sorting".into()),
            last_error: None,
            global_agents: BTreeMap::new(),
            launches: vec![],
            last_presence: HashMap::new(),
            limited: HashSet::new(),
            last_ai_run: 0,
            last_archive: 0,
            archiving: false,
            crew_skipped: 0,
            crew_error: None,
            mcp_check: None,
            tool_issues: vec![],
            tool_peak: HashMap::new(),
            tool_files: HashMap::new(),
            update: Some("0.6.0".into()),
        };
        let v = build_view(&inner, "0.5.0", "C:\\Users\\x", Some("tr-TR"), 0);
        assert_eq!(v["update"], "0.6.0");
        assert_eq!(v["health"]["crewSkipped"], 0);
        assert_eq!(v["health"]["tools"], json!([]));
        assert_eq!(v["version"], "0.5.0");
        assert_eq!(v["ready"], false);
        assert_eq!(v["lang"], "tr");
        assert!(v.get("office").is_none());
        assert!(v.get("error").is_none());
        assert_eq!(v["busy"], "sorting");
        assert_eq!(v["ai"], json!(["claude", "codex"]));
        assert_eq!(v["aiFound"], json!(["claude", "codex"]));
        assert_eq!(v["agentCapable"], json!(["claude", "codex", "kimi", "agy"]));
        assert_eq!(v["toolNames"]["claude"], "Claude Code");
        assert_eq!(v["maxTraits"], 2);
        assert!(v["traits"][0]["name"]["tr"].is_string());
        assert!(v["traits"][0]["clashes"].is_array());
        assert_eq!(v["leftOut"], 0);
        assert!(v["missing"].as_array().unwrap().iter().any(|m| m["label"] == "Claude Code"));
        assert_eq!(v["settings"]["theme"], "classic");
    }

    #[test]
    fn says_which_tool_failed_read_only_part_or_went_quiet() {
        let mut peak = HashMap::new();
        let mut a = crewroom_core::readers::common::empty_session("a", ToolId::Cursor, Path::new("/x"));
        a.warnings.push("3 unreadable lines skipped".into());
        let b = crewroom_core::readers::common::empty_session("b", ToolId::Codex, Path::new("/x"));
        let mut files = HashMap::new();
        let there = |_: &str| true;
        let issues = tool_issues(&[a.clone(), b.clone()], &["Goose: database is locked".to_string()], &mut peak, &mut files, &there);
        assert!(issues.contains(&json!({ "tool": "Goose", "kind": "failed", "detail": "database is locked" })));
        assert!(issues.contains(&json!({ "tool": "Cursor", "kind": "partial", "count": 1 })));
        assert!(!issues.iter().any(|i| i["kind"] == "vanished"));
        // Cursor shows nothing on the next scan: it is said, with how many it showed before. A tool that
        // reported a failure is not also called silent.
        let issues = tool_issues(&[b], &["Cursor: format changed".to_string()], &mut peak, &mut files, &there);
        assert!(!issues.iter().any(|i| i["kind"] == "vanished"));
        let issues = tool_issues(&[], &[], &mut peak, &mut files, &there);
        assert!(issues.contains(&json!({ "tool": "Cursor", "kind": "vanished", "count": 1 })));
        assert!(issues.contains(&json!({ "tool": "Codex", "kind": "vanished", "count": 1 })));
        // The files themselves are gone: the person removed the tool, so nothing is said and it is forgotten.
        let issues = tool_issues(&[], &[], &mut peak, &mut files, &|_: &str| false);
        assert!(issues.is_empty() && peak.is_empty() && files.is_empty());
    }

    #[test]
    fn ai_order_puts_the_chosen_tool_first_or_nothing() {
        let names = vec!["claude".to_string(), "codex".to_string(), "kimi".to_string()];
        let mut s = Settings::default();
        s.ai_tool = "codex".into();
        assert_eq!(ai_order(&s, &names), vec!["codex", "claude", "kimi"]);
        s.ai_source = "none".into();
        assert!(ai_order(&s, &names).is_empty());
    }

    #[test]
    fn tilde_replaces_the_home_prefix_case_insensitively() {
        assert_eq!(tilde("C:\\Users\\Me\\.claude\\a.md", "c:\\users\\me"), "~\\.claude\\a.md");
        assert_eq!(tilde("D:\\x", "C:\\Users\\me"), "D:\\x");
    }

    fn open_inner() -> Inner {
        Inner {
            settings: Settings::default(),
            crew: crewroom_core::staff::crew::empty_crew(None),
            last: None,
            office: offices::MAIN.into(),
            scanned: None,
            tools: vec![],
            runner_names: vec![],
            busy: None,
            last_error: None,
            global_agents: Default::default(),
            launches: vec![],
            last_presence: Default::default(),
            limited: Default::default(),
            last_ai_run: 0,
            last_archive: 0,
            archiving: false,
            crew_skipped: 0,
            crew_error: None,
            mcp_check: None,
            tool_issues: vec![],
            tool_peak: Default::default(),
            tool_files: Default::default(),
            update: None,
        }
    }

    fn with(ids: &[&str]) -> Crew {
        let mut c = crewroom_core::staff::crew::empty_crew(None);
        c.members = ids.iter().map(|id| tests_member(id)).collect();
        c
    }

    #[test]
    fn a_crew_file_that_cannot_be_read_is_not_saved_over() {
        let t = tempfile::tempdir().unwrap();
        let id = offices::create_office(t.path(), "Studio").unwrap();
        let file = crewroom_core::store::crew_file(&offices::office_dir(t.path(), &id));
        std::fs::write(&file, "{ broken").unwrap();
        let mut inner = open_inner();
        inner.office = id.clone();
        assert!(save_office_crew(t.path(), &mut inner, &id, with(&["sam"])).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ broken");
    }

    #[test]
    fn a_running_conversation_shows_only_in_its_office() {
        use crewroom_core::model::{LiveSession, Session, ToolId};
        let t = tempfile::tempdir().unwrap();
        let id = offices::create_office(t.path(), "Studio").unwrap();
        let session: Session = serde_json::from_value(serde_json::json!({"tool":"codex","id":"a","kind":"main","workspaceRoots":[],"userMessages":1,"assistantMessages":0,"models":{},"toolCalls":{},"prompts":[],"sourceFile":"x"})).unwrap();
        let live = |id: &str| LiveSession { tool: ToolId::Codex, session_id: id.into(), pid: 1, process_alive: true, status: None, origin: None, name: None, cwd: None, updated_at: None, tool_version: None };
        let scanned = Arc::new(Last { sessions: vec![session], live: vec![live("a"), live("unread")] });
        let all = offices::load_all(t.path());
        // Nobody lists "a", so it is the first office's; so is one no history was read of yet.
        assert_eq!(office_last(&all, offices::MAIN, &scanned).live.len(), 2);
        assert!(office_last(&all, &id, &scanned).live.is_empty());
    }

    #[test]
    fn a_task_saves_into_the_office_it_started_in() {
        let t = tempfile::tempdir().unwrap();
        let id = offices::create_office(t.path(), "Studio").unwrap();
        let mut inner = open_inner();
        save_office_crew(t.path(), &mut inner, &id, with(&["sam"])).unwrap();
        assert!(inner.crew.members.is_empty());
        save_office_crew(t.path(), &mut inner, offices::MAIN, with(&["sam"])).unwrap();
        assert!(t.path().join("crew.json").exists());
        assert_eq!(inner.crew.members[0].id, "sam-2", "ids stay unique across offices");
        let studio = crewroom_core::store::load_crew(&offices::office_dir(t.path(), &id)).unwrap();
        assert_eq!(studio.members[0].id, "sam");
    }

    #[test]
    fn agents_are_not_removed_when_an_office_is_unreadable() {
        let t = tempfile::tempdir().unwrap();
        let id = offices::create_office(t.path(), "Studio").unwrap();
        crewroom_core::store::save_crew(t.path(), &with(&["ann"])).unwrap();
        assert_eq!(all_members(&offices::load_all(t.path())).map(|m| m.len()), Some(1));
        std::fs::write(offices::office_dir(t.path(), &id).join("crew.json"), "{").unwrap();
        assert!(all_members(&offices::load_all(t.path())).is_none());
    }
}
