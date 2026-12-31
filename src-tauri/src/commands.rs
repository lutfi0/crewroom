//! One `#[tauri::command]` per UI channel.
//! Channel "member:setFolders" -> command `member_set_folders`.
//!
//! Every body runs on a blocking thread (`run`), so scans, AI calls and process spawns never touch
//! the UI thread or the async runtime's workers.

use crate::connect;
use crate::engine::*;
use crate::state::*;
use crewroom_core::offices::{add_member, emptied, listed_elsewhere, load_all, may_see, move_member, office_dir, take_folders, Who};
use crewroom_core::store::save_crew;
use crewroom_core::focus::{focus_request, focus_session};
use crewroom_core::handoff::{write_handoff, HandoffMember, HandoffOpts};
use crewroom_core::jobs::{self, JobState};
use crewroom_core::launch::{
    agent_resume_command, agent_start_command, agent_start_with, is_safe_text, profile_prompt, app_path, launcher, open_app, open_terminal, resume_command, resume_with_prompt, save_handoff, start_with_handoff, start_work, suggested_launcher, AgentResume,
    Launcher, LauncherKind, LAUNCHERS,
};
use crewroom_core::redact::{redact, RedactOpts};
use crewroom_core::staff::crew::{empty_crew, now_iso, project_folder, ref_key, session_key, session_ref, Crew, CrewMember, MemberProfile, PlacedBy, Unplaced};
use crewroom_core::staff::manage::{add_lead, LeadWords, hide_session, hire_for_session, mark_placed, merge_members, move_session, remove_member, HireOpts};
use crewroom_core::staff::native::{accepts_tool, agent_tool, bound_tool};
use crewroom_core::staff::persona::clean_persona;
use crewroom_core::staff::placement::{folder_staff, pending_sessions};
use crewroom_core::staff::profile::{save_profile_file, write_profile, WriteProfileOpts};
use crewroom_core::staff::project_rules::{brief_need, continue_prompt, member_folders as core_member_folders, remove_project_rules, start_folder, write_project_rules, BriefNeed};
use crewroom_core::staff::staffing::{staff, StaffMode, StaffOptions};
use crewroom_core::staff::start::{history_tool_of, job_tool, launch_record, launcher_for, start_plan, StartPlan};
use crewroom_core::{Session, ToolId};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_opener::OpenerExt;

pub(crate) type CmdResult = Result<Value, String>;

pub(crate) fn es<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

pub(crate) async fn run<F>(app: AppHandle, f: F) -> CmdResult
where
    F: FnOnce(&AppHandle) -> CmdResult + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || f(&app)).await.map_err(es)?
}

/// Same as core's dataDir(): $CREWROOM_HOME or ~/.crewroom.
pub fn data_dir() -> PathBuf {
    crewroom_core::store::data_dir()
}

// ---------- helpers ----------

fn member_of<'a>(crew: &'a Crew, id: &str) -> Result<&'a CrewMember, String> {
    crew.members.iter().find(|m| m.id == id).ok_or_else(|| "Unknown crew member.".to_string())
}

fn tool_label_of(m: &CrewMember) -> String {
    let t = m.profile.as_ref().and_then(|p| p.tool.clone()).unwrap_or_default();
    LAUNCHERS.iter().find(|l| l.id == t).map(|l| l.label.to_string()).unwrap_or(t)
}

fn recency(s: &Session) -> &str {
    s.modified_at.as_deref().or(s.ended_at.as_deref()).unwrap_or("")
}

/// The member's most recent session that is still on disk.
fn latest_session(crew: &Crew, last: Option<&Last>, id: &str) -> Result<Session, String> {
    let m = member_of(crew, id)?;
    let keys: HashSet<String> = m.sessions.iter().map(ref_key).collect();
    let mut own: Vec<Session> = last.map(|l| l.sessions.iter().filter(|s| keys.contains(&session_key(s))).cloned().collect()).unwrap_or_default();
    // An agent carries on in its own AI; conversations from before it was hired, in other tools, are history.
    if bound_tool(m).is_some() {
        own.retain(|s| accepts_tool(m, s.tool));
        if own.is_empty() {
            return Err(format!("no-own-chat:{}", tool_label_of(m)));
        }
    }
    own.sort_by(|a, b| recency(b).cmp(recency(a)));
    own.into_iter().next().ok_or_else(|| "gone".to_string())
}

/// The session a member is on right now, or their most recent one.
fn current_session(inner: &Inner, id: &str) -> Result<Session, String> {
    let last = inner.last.as_deref();
    if let Some(l) = last {
        let st = office(inner, l, now_ms());
        if let Some(m) = st.members.iter().find(|x| x.member.id == id) {
            let a = &m.activity;
            if a.presence != crewroom_core::office::Presence::Off {
                if let (Some(sid), Some(tool)) = (&a.session_id, a.tool) {
                    if let Some(s) = l.sessions.iter().find(|x| &x.id == sid && x.tool == tool) {
                        if accepts_tool(member_of(&inner.crew, id)?, s.tool) {
                            return Ok(s.clone());
                        }
                    }
                }
            }
        }
    }
    latest_session(&inner.crew, last, id)
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Opened {
    action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tab: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    front: Option<bool>,
    tool: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    brief: Option<&'static str>,
}

fn cwd_path(s: &Session) -> Option<&Path> {
    s.cwd.as_deref().map(Path::new)
}

/// Brings an open conversation to the front, or resumes it in a terminal, with `prompt` sent first when the tool takes one.
fn open_session(dir: &Path, last: Option<&Last>, tools: &[Launcher], s: &Session, prompt: Option<&str>, as_agent: Option<AgentResume>) -> Result<Opened, String> {
    let tool = s.tool.as_str().to_string();
    // A conversation running in a terminal inside Crewroom is carried on there, never in a second window.
    if crate::term::is_open(&session_key(s)) {
        return Err("open-here".to_string());
    }
    if cfg!(windows) {
        if let Some(l) = last {
            let r = focus_session(&focus_request(s, &l.live), dir);
            if r.ok {
                return Ok(Opened { action: "focused", app: r.app, tab: r.tab, front: r.front, tool, ..Default::default() });
            }
        }
    }
    let Some(cmd) = resume_command(s.tool, &s.id) else {
        // Tools without a resume command (ZCode): open their app; the person picks the chat there.
        let found = LAUNCHERS.iter().find(|l| l.kind == LauncherKind::App && l.resumes == Some(s.tool) && app_path(l).is_some());
        if let Some(l) = found {
            open_app(l, cwd_path(s)).map_err(es)?;
            return Ok(Opened { action: "app", tool, app: Some(l.label.to_string()), ..Default::default() });
        }
        return Err(if s.tool == ToolId::Zcode { "zcode-only" } else { "cannot-resume" }.to_string());
    };
    if !tools.iter().any(|t| t.resumes == Some(s.tool)) {
        return Err(format!("not-installed:{tool}"));
    }
    if let Some(a) = as_agent {
        open_terminal(&a.command, cwd_path(s), true).map_err(es)?;
        return Ok(Opened { action: "resumed", tool, sent: Some(a.sent), ..Default::default() });
    }
    let with_prompt = prompt.and_then(|p| resume_with_prompt(s.tool, &s.id, p));
    open_terminal(with_prompt.as_deref().unwrap_or(&cmd), cwd_path(s), true).map_err(es)?;
    Ok(Opened { action: "resumed", tool, sent: Some(with_prompt.is_some()), ..Default::default() })
}

fn mark_seen(app: &AppHandle, id: &str) {
    st(app).lock().settings.seen.insert(id.to_string(), now_iso());
    save_settings_now(app);
    push(app);
}

fn snapshot(app: &AppHandle) -> (Crew, Option<std::sync::Arc<Last>>, Vec<Launcher>) {
    snapshot_of(app, &current_office(app))
}

fn agent_launchers(tools: &[Launcher]) -> Vec<Launcher> {
    tools.iter().filter(|t| agent_tool(t.id).is_some()).cloned().collect()
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn norm_key(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

// ---------- commands ----------

/// -> View
#[tauri::command]
pub async fn office_get(app: AppHandle) -> CmdResult {
    run(app, |app| Ok(view_now(app))).await
}

/// First run: sort the history into a crew, by AI or by folder. mode: "ai" | "folders"
#[tauri::command]
pub async fn onboard_build(app: AppHandle, mode: String, tool: Option<String>) -> CmdResult {
    run(app, move |app| {
        task(app, "building", || {
            let office = current_office(app);
            let last = last_of(app).ok_or("still-reading")?;
            {
                let mut g = st(app).lock();
                g.settings.ai_source = if mode == "ai" { "subscription" } else { "none" }.into();
                if mode == "ai" {
                    if let Some(t) = tool.as_ref().filter(|t| g.runner_names.contains(t)) {
                        g.settings.ai_tool = t.clone();
                    }
                }
            }
            save_settings_now(app);
            let lang = ai_language(lang_of(app));
            let empty = empty_crew(None);
            let runner = make_runner(app);
            let (mut crew, mode_out, warnings) = if mode == "ai" && runner.is_some() {
                let r = staff(&empty, &last.sessions, &StaffOptions { runner: as_dyn(&runner), language: Some(lang), ..Default::default() });
                let m = match r.mode {
                    StaffMode::Ai => "ai",
                    StaffMode::Folders => "folders",
                    StaffMode::None => "none",
                };
                (r.crew, m, r.warnings)
            } else {
                let r = folder_staff(&empty, &last.sessions, None, Some(lang));
                (r.crew, "folders", r.warnings)
            };
            // Whatever is left are one-off questions; keep them out of "new conversations".
            let left: Vec<Unplaced> = pending_sessions(&crew, &last.sessions).iter().map(|s| Unplaced { session: session_ref(s), reason: "one-off".into(), hidden: None, extra: Map::new() }).collect();
            crew.unplaced.extend(left);
            st(app).lock().last_ai_run = now_ms();
            let members = crew.members.len();
            set_office_crew(app, &office, crew)?;
            Ok(json!({ "members": members, "mode": mode_out, "warnings": warnings }))
        })
    })
    .await
}

#[tauri::command]
pub async fn onboard_finish(app: AppHandle) -> CmdResult {
    run(app, |app| {
        st(app).lock().settings.onboarded = true;
        save_settings_now(app);
        push(app);
        Ok(Value::Null)
    })
    .await
}

#[tauri::command]
pub async fn office_sort(app: AppHandle) -> CmdResult {
    run(app, |app| {
        task(app, "sorting", || {
            let office = current_office(app);
            let (before, last, _) = snapshot_of(app, &office);
            let last = last.ok_or("still-reading")?;
            let runner = make_runner(app);
            let lang = ai_language(lang_of(app));
            let r = staff(&before, &last.sessions, &StaffOptions { runner: as_dyn(&runner), language: Some(lang), ..Default::default() });
            st(app).lock().last_ai_run = now_ms();
            let mode = match r.mode {
                StaffMode::Ai => "ai",
                StaffMode::Folders => "folders",
                StaffMode::None => "none",
            };
            let (new_members, assigned) = (r.new_members.len(), r.assigned);
            save_sorted(app, &office, &before, &mark_placed(&before, &r.crew, if r.mode == StaffMode::Ai { PlacedBy::Ai } else { PlacedBy::Folder }, None))?;
            Ok(json!({ "newMembers": new_members, "assigned": assigned, "mode": mode }))
        })
    })
    .await
}

/// patch: { name?, role?, summary? }
#[tauri::command]
pub async fn member_update(app: AppHandle, id: String, patch: Value) -> CmdResult {
    run(app, move |app| {
        update_crew(app, |crew| {
            let m = crew.members.iter_mut().find(|m| m.id == id).ok_or("Unknown crew member.")?;
            let take = |k: &str| patch.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(|v| v.chars().take(200).collect::<String>());
            if let Some(v) = take("name") {
                m.summary = crewroom_core::staff::manage::rename_in(&m.summary, &m.name, &v);
                m.name = v;
            }
            if let Some(v) = take("role") {
                m.role = v;
            }
            if let Some(v) = take("summary") {
                m.summary = v;
            }
            m.updated_at = now_iso();
            Ok(())
        })?;
        sync_agents(app);
        Ok(Value::Null)
    })
    .await
}

#[tauri::command]
pub async fn member_merge(app: AppHandle, from: String, into: String) -> CmdResult {
    run(app, move |app| {
        update_crew(app, |crew| {
            *crew = merge_members(crew, &from, &into, None).map_err(es)?;
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

#[tauri::command]
pub async fn member_remove(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let folders = update_crew(app, |crew| {
            let folders = member_of(crew, &id)?.profile.as_ref().and_then(|p| p.folders.clone()).unwrap_or_default();
            *crew = remove_member(crew, &id, None).map_err(es)?;
            Ok(folders)
        })?;
        for dir in folders {
            let _ = remove_project_rules(Path::new(&dir), &id);
        }
        sync_agents(app);
        push(app);
        Ok(Value::Null)
    })
    .await
}

/// Moves a conversation to a member, to a newly hired member ("new"), or out of the crew ("none").
#[tauri::command]
pub async fn session_move(app: AppHandle, key: String, target: String) -> CmdResult {
    run(app, move |app| {
        let last = last_of(app).ok_or("still-reading")?;
        if target == "new" {
            let office = current_office(app);
            let crew = snapshot_of(app, &office).0;
            let r = task(app, "hiring", || {
                let runner = make_runner(app);
                let lang = ai_language(lang_of(app));
                hire_for_session(&crew, &key, &last.sessions, &HireOpts { runner: as_dyn(&runner), language: Some(lang), now: None }).map_err(es)
            })?;
            let hired = r.crew.members.iter().find(|m| m.id == r.member_id).cloned().ok_or("Unknown crew member.")?;
            let dir = st(app).dir.clone();
            let member_id = update_office(app, &office, |fresh| {
                // Deleted or moved to another office while the person was being set up: nothing is taken.
                let gone = fresh.unplaced.iter().any(|u| u.hidden == Some(true) && ref_key(&u.session) == key) || listed_elsewhere(&load_all(&dir), &office).contains(&key);
                if gone {
                    return Err("Unknown conversation.".into());
                }
                let mut hired = hired;
                let base = hired.id.clone();
                let mut i = 2;
                while fresh.members.iter().any(|m| m.id == hired.id) {
                    hired.id = format!("{base}-{i}");
                    i += 1;
                }
                for m in fresh.members.iter_mut() {
                    m.sessions.retain(|x| ref_key(x) != key);
                }
                fresh.unplaced.retain(|u| ref_key(&u.session) != key);
                let id = hired.id.clone();
                fresh.members.push(hired);
                Ok(id)
            })?;
            return Ok(json!({ "memberId": member_id }));
        }
        let crew = st(app).lock().crew.clone();
        let to = crew.members.iter().find(|m| m.id == target);
        let s = last.sessions.iter().find(|x| session_key(x) == key);
        if let (Some(to), Some(s)) = (to, s) {
            if !accepts_tool(to, s.tool) {
                return Err(format!("other-ai:{}", tool_label_of(to)));
            }
        }
        update_crew(app, |crew| {
            *crew = move_session(crew, &key, &target, &last.sessions, None).map_err(es)?;
            Ok(())
        })?;
        Ok(json!({ "memberId": if target == "none" { Value::Null } else { json!(target) } }))
    })
    .await
}

/// "Continue": if the conversation is already open its window comes to the front; otherwise it is
/// resumed in a new terminal, with the agent's brief sent first when it needs one.
#[tauri::command]
pub async fn member_open(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let s = st(app);
        let sess = {
            let g = s.lock();
            current_session(&g, &id)?
        };
        // Going to the conversation counts as dealing with it.
        mark_seen(app, &id);
        let (crew, last, tools) = snapshot(app);
        let m = member_of(&crew, &id)?.clone();
        let key = session_key(&sess);
        let rf = m.sessions.iter().find(|r| ref_key(r) == key).cloned();
        let need = rf.as_ref().map(|r| brief_need(&m, r, Some(&sess))).unwrap_or(BriefNeed::None);
        let agent = if bound_tool(&m) == Some(sess.tool) { agent_run(app, &m)? } else { None };
        let file: Option<String> = if need != BriefNeed::None {
            match agent.as_ref().map(|a| a.brief.clone()) {
                Some(b) => Some(b),
                None => save_profile_file(&dir_of_member(app, &m.id), &m).map_err(es)?.map(|p| path_str(&p)),
            }
        } else {
            None
        };
        let prompt = file.map(|f| continue_prompt(&f, need));
        // An agent's own conversation resumes as the tool's agent, so it keeps (or gains) the current definition.
        let as_agent = agent.as_ref().and_then(|a| agent_resume_command(sess.tool, &sess.id, a, prompt.as_deref()));
        let mut r = open_session(&s.dir, last.as_deref(), &tools, &sess, prompt.as_deref(), as_agent)?;
        if prompt.is_some() && rf.is_some() {
            if r.sent == Some(true) {
                update_crew(app, |crew| {
                    for m in crew.members.iter_mut().filter(|m| m.id == id) {
                        for r in m.sessions.iter_mut().filter(|r| ref_key(r) == key) {
                            r.brief_at = Some(now_iso());
                        }
                    }
                    Ok(())
                })?;
                r.brief = Some("sent");
            } else {
                r.brief = Some(if r.action == "focused" { "open" } else { "cannot" });
            }
        }
        serde_json::to_value(r).map_err(es)
    })
    .await
}

/// A walk-in's details, so the person can tell which chat it is before giving it to someone.
#[tauri::command]
pub async fn session_peek(app: AppHandle, key: String) -> CmdResult {
    run(app, move |app| {
        let (crew, last, _) = snapshot(app);
        let home = st(app).home.to_string_lossy().into_owned();
        let Some(last) = last else { return Ok(Value::Null) };
        Ok(peek(&crew, &last.sessions, &key, &home))
    })
    .await
}

fn peek(crew: &Crew, all: &[Session], key: &str, home: &str) -> Value {
    let Some(s) = all.iter().find(|x| session_key(x) == key) else { return Value::Null };
    let folder = project_folder(s);
    let suggest: Vec<String> = match &folder {
        Some(f) => crew
            .members
            .iter()
            .filter(|m| m.sessions.iter().any(|r| all.iter().find(|x| session_key(x) == ref_key(r)).map_or(false, |o| project_folder(o).as_ref() == Some(f))))
            .map(|m| m.id.clone())
            .collect(),
        None => vec![],
    };
    let first = s.prompts.first().cloned();
    let recent: Vec<String> = {
        let list: Vec<&String> = s.recent_prompts.iter().flatten().filter(|p| Some(*p) != first.as_ref()).collect();
        list[list.len().saturating_sub(3)..].iter().map(|p| (*p).clone()).collect()
    };
    let mut o = Map::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            o.insert(k.to_string(), v);
        }
    };
    put("title", s.title.clone().map(Value::from));
    put("folder", Some(json!(crewroom_core::staff::digest::folder_label(s))));
    put("startedAt", s.started_at.clone().map(Value::from));
    put("lastAt", s.last_reply_at.clone().or_else(|| s.ended_at.clone()).or_else(|| s.modified_at.clone()).map(Value::from));
    put("userMessages", Some(json!(s.user_messages)));
    put("first", first.map(Value::from));
    put("recent", Some(json!(recent)));
    // Only the end of the answer is kept; mark where it was cut.
    put(
        "reply",
        s.last_reply.as_ref().map(|r| {
            let chars: Vec<char> = r.chars().collect();
            let tail: String = chars[chars.len().saturating_sub(400)..].iter().collect();
            let text = format!("{}{}", if chars.len() > 400 { "…" } else { "" }, tail);
            json!(redact(&text, RedactOpts { home: Some(home), max_length: Some(420), keep_lines: true }))
        }),
    );
    put("suggest", Some(json!(suggest)));
    Value::Object(o)
}

#[tauri::command]
pub async fn session_open(app: AppHandle, key: String) -> CmdResult {
    run(app, move |app| {
        let (_, last, tools) = snapshot(app);
        let s = last.as_ref().and_then(|l| l.sessions.iter().find(|x| session_key(x) == key)).ok_or("gone")?;
        serde_json::to_value(open_session(&st(app).dir, last.as_deref(), &tools, s, None, None)?).map_err(es)
    })
    .await
}

/// How many messages the desk shows before "show earlier" is asked for.
const DESK_TAIL: usize = 200;

/// Changes whenever the conversation does, so the desk reads a file again only then.
fn desk_stamp(s: &Session) -> String {
    format!("{}|{}|{}", s.modified_at.as_deref().or(s.ended_at.as_deref()).unwrap_or(""), s.user_messages, s.assistant_messages)
}

/// A conversation that went quiet stays listed as "finished a while ago" for this long, unless the
/// person says they are done with it.
const RECENT_MS: f64 = 24.0 * 3_600_000.0;

/// When the person last dealt with a conversation: with it alone, or with everything of its member.
fn seen_at<'a>(seen: &'a std::collections::BTreeMap<String, String>, key: &str, member: Option<&str>) -> Option<&'a str> {
    let own = seen.get(key).map(String::as_str);
    let theirs = member.and_then(|m| seen.get(m)).map(String::as_str);
    own.max(theirs).filter(|x| !x.is_empty())
}

/// Every conversation a person had that is on this computer, newest first, with whose it is.
fn desk_rows(crew: &Crew, all: &[Session], live: &[crewroom_core::LiveSession], now: f64, seen: &std::collections::BTreeMap<String, String>) -> Value {
    let here: HashSet<String> = crate::term::open_keys().into_iter().collect();
    let hidden = crewroom_core::staff::crew::hidden_sessions(crew);
    let mut owner: std::collections::HashMap<String, (&str, Option<&str>)> = std::collections::HashMap::new();
    for m in &crew.members {
        for r in &m.sessions {
            owner.insert(ref_key(r), (m.id.as_str(), r.label.as_deref().or(r.title.as_deref())));
        }
    }
    let mut list: Vec<&Session> = crewroom_core::staff::digest::staffable(all).into_iter().filter(|s| !hidden.contains(&session_key(s))).collect();
    list.sort_by(|a, b| recency(b).cmp(recency(a)));
    let rows: Vec<Value> = list
        .into_iter()
        .map(|s| {
            let key = session_key(s);
            let own = owner.get(&key);
            let key_here = here.contains(&key);
            let title = s.title.clone().or_else(|| own.and_then(|o| o.1.map(String::from))).or_else(|| s.prompts.first().map(|p| p.chars().take(80).collect())).unwrap_or_default();
            let mut models: Vec<(&String, &u32)> = s.models.iter().collect();
            models.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let folder = crewroom_core::staff::digest::folder_label(s);
            let seen = seen_at(seen, &key, own.map(|o| o.0));
            let state = crewroom_core::office::session_presence(s, live, now, seen);
            // At rest, but it moved within the last day and the person has not said they are done with it.
            let moved = s.last_reply_at.as_deref().or(s.modified_at.as_deref()).or(s.ended_at.as_deref()).unwrap_or("");
            let age = now - crewroom_core::office::parse_ms(moved);
            let recent = state == crewroom_core::office::Presence::Off && age.is_finite() && age < RECENT_MS && seen.map_or(true, |sn| sn < moved);
            json!({
                "key": key,
                "tool": s.tool.as_str(),
                "memberId": own.map(|o| o.0),
                "title": title,
                "folder": if folder == "-" { Value::Null } else { json!(folder) },
                "origin": s.origin,
                "startedAt": s.started_at,
                "lastAt": s.modified_at.clone().or_else(|| s.ended_at.clone()).or_else(|| s.started_at.clone()),
                "userMessages": s.user_messages,
                "assistantMessages": s.assistant_messages,
                "tokens": s.tokens,
                "models": models.into_iter().map(|(m, _)| m).collect::<Vec<_>>(),
                "stamp": desk_stamp(s),
                // working, waiting (it asked something), done (it reported back) or off.
                "state": state,
                "recent": recent,
                // Open in some window right now, as far as the tool says (only some tools do).
                "live": open_elsewhere(s, live),
                // Open in a terminal inside Crewroom.
                "here": key_here,
            })
        })
        .collect();
    // A conversation started here a moment ago has no history yet: it is listed by its terminal until it does.
    let listed: HashSet<&str> = rows.iter().filter_map(|r| r["key"].as_str()).collect();
    let mut news: Vec<(String, crate::term::NewTalk)> = crate::term::new_talks().into_iter().filter(|(k, _)| !listed.contains(k.as_str()) && !hidden.contains(k)).collect();
    news.sort_by_key(|(_, n)| std::cmp::Reverse(n.at));
    let mut out: Vec<Value> = news
        .into_iter()
        .map(|(key, n)| {
            let at = chrono::DateTime::from_timestamp_millis(n.at).map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
            json!({ "key": key, "tool": n.tool, "memberId": n.member.filter(|id| crew.members.iter().any(|m| &m.id == id)), "title": "", "folder": Value::Null, "origin": Value::Null,
                "startedAt": at, "lastAt": at, "userMessages": 0, "assistantMessages": 0, "tokens": Value::Null, "models": [], "stamp": "new", "state": "off", "live": false, "here": true, "isNew": true })
        })
        .collect();
    out.extend(rows);
    Value::Array(out)
}

fn same_dir(a: &str, b: &str) -> bool {
    let n = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_lowercase();
    n(a) == n(b)
}

/// A new conversation started here gets its real key once its tool has written it: the first
/// conversation of that tool begun after the start, in the folder it was started in.
pub fn adopt_new_terms(app: &AppHandle) {
    let Some(last) = st(app).lock().scanned.clone() else { return };
    let mut news: Vec<(String, crate::term::NewTalk)> = crate::term::new_talks().into_iter().filter(|(_, n)| n.placeholder).collect();
    if news.is_empty() {
        return;
    }
    news.sort_by_key(|(_, n)| n.at);
    let mut taken: HashSet<String> = crate::term::open_keys().into_iter().collect();
    for (key, n) in news {
        let started = |s: &Session| crewroom_core::office::parse_ms(s.started_at.as_deref().unwrap_or(""));
        let hit = last
            .sessions
            .iter()
            .filter(|s| s.kind == crewroom_core::SessionKind::Main && s.tool.as_str() == n.tool && !taken.contains(&session_key(s)))
            .filter(|s| started(s) >= n.at as f64 - 5_000.0 && s.cwd.as_deref().map_or(true, |c| same_dir(c, &n.cwd)))
            .min_by(|a, b| started(a).total_cmp(&started(b)));
        if let Some(s) = hit {
            let to = session_key(s);
            if crate::term::rename(app, &key, &to) {
                // A job started in this terminal follows its conversation to the real key.
                let _ = jobs::rekey(&st(app).dir, &key, &to);
                taken.insert(to);
            }
        }
    }
}

fn new_uuid() -> String {
    use std::hash::{BuildHasher, Hasher};
    let part = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_i64(now_ms());
        h.finish()
    };
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&part().to_be_bytes());
    b[8..].copy_from_slice(&part().to_be_bytes());
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// Starts a new conversation in a clean terminal inside Crewroom: for a member (as their agent, or
/// with their brief), or for nobody yet. Returns the terminal and the key it is listed under.
#[tauri::command]
pub async fn term_new(app: AppHandle, member: Option<String>, tool: String, cols: u16, rows: u16, cwd: Option<String>) -> CmdResult {
    // The window joins the terminal right away and says its real size then: the tool starts at that size.
    run(app, move |app| new_term(app, member, tool, cols, rows, cwd, None, true)).await
}

/// Starts a new conversation in a terminal here: for a member (in their own AI tool when `tool` is
/// empty) or for nobody yet. `prompt` is its first message, for a job; a tool that cannot be handed
/// one errors with `no-prompt:<tool>`. `when_shown` leaves the tool to start when a window joins its
/// terminal, at that window's size.
#[allow(clippy::too_many_arguments)]
pub(crate) fn new_term(app: &AppHandle, member: Option<String>, tool: String, cols: u16, rows: u16, cwd: Option<String>, prompt: Option<String>, when_shown: bool) -> CmdResult {
    {
        let office = member.as_deref().filter(|id| !id.is_empty()).map_or_else(|| current_office(app), |id| office_of_member(app, id));
        let (crew, last, tools) = snapshot_of(app, &office);
        let ids: Vec<String> = tools.iter().map(|t| t.id.to_string()).collect();
        let empty = vec![];
        let sessions = last.as_ref().map(|l| &l.sessions).unwrap_or(&empty);
        let m = match member.as_deref().filter(|id| !id.is_empty()) {
            Some(id) => Some(member_of(&crew, id)?.clone()),
            None => None,
        };
        let l = match &m {
            Some(m) => launcher_for(m, Some(&tool), &ids).map_err(es)?,
            None => tools.iter().find(|t| t.id == tool).cloned().ok_or_else(|| format!("not-installed:{tool}"))?,
        };
        if l.kind != LauncherKind::Cli || l.id == "ollama" {
            return Err("not-terminal".into());
        }
        // The folder the person picked, when they picked one: "~" is the home folder. Otherwise the one
        // this member worked in last.
        let picked = cwd.as_deref().map(str::trim).filter(|c| !c.is_empty());
        let cwd = match picked {
            Some("~") => None,
            Some(c) if Path::new(c).is_dir() => Some(c.to_string()),
            Some(c) => return Err(format!("not-a-folder:{c}")),
            // The manager always works in its own folder; others where they worked last, else in a folder assigned to them.
            None => m.as_ref().and_then(|m| {
                let own = m.work_folders().into_iter().find(|f| Path::new(f).is_dir());
                if m.is_lead() {
                    own
                } else {
                    start_folder(&m.sessions, sessions, None).or(own)
                }
            }),
        };
        let mut paste: Option<String> = None;
        let mut with_rules = false;
        let no_prompt = || format!("no-prompt:{}", l.label);
        let mut line = match &m {
            Some(m) if m.profile.is_some() && agent_tool(l.id).is_some() => {
                let a = agent_run(app, m)?.ok_or("This member has no agent files.")?;
                with_rules = true;
                match &prompt {
                    Some(p) => agent_start_with(l.id, &a, p).map_err(es)?,
                    None => agent_start_command(l.id, &a).map_err(es)?,
                }
            }
            Some(m) if prompt.is_some() => {
                let profile = save_profile_file(&dir_of_member(app, &m.id), m).map_err(es)?.map(|p| path_str(&p));
                with_rules = profile.is_some();
                let first = match &profile {
                    Some(p) => format!("{} {}", profile_prompt(p).split(" Then ").next().unwrap_or_default(), prompt.as_deref().unwrap_or_default()),
                    None => prompt.clone().unwrap_or_default(),
                };
                match l.start {
                    Some(start) if is_safe_text(&first) => start(&first),
                    _ => return Err(no_prompt()),
                }
            }
            Some(m) => {
                let profile = save_profile_file(&dir_of_member(app, &m.id), m).map_err(es)?.map(|p| path_str(&p));
                with_rules = profile.is_some();
                match start_plan(&l, profile.as_deref(), None) {
                    StartPlan::Terminal { command, paste: p } => {
                        paste = p;
                        command
                    }
                    _ => return Err("not-terminal".into()),
                }
            }
            None => l.command.to_string(),
        };
        let at = now_ms();
        // Claude Code takes the id of the conversation it is about to start, so its terminal is known by
        // the real key from the first moment. Other tools get theirs when the conversation shows up.
        let key = if l.id == "claude" && (line == "claude" || line.starts_with("claude ")) {
            let id = new_uuid();
            line = format!("claude --session-id {id}{}", &line["claude".len()..]);
            format!("claude-code:{id}")
        } else {
            format!("new:{}:{at}", l.id)
        };
        let home = st(app).home.clone();
        let dir = cwd.as_deref().map(Path::new).filter(|c| c.exists()).unwrap_or(&home).to_path_buf();
        let new = crate::term::NewTalk {
            tool: history_tool_of(l.id).map(|t| t.as_str().to_string()).unwrap_or_else(|| l.id.to_string()),
            member: m.as_ref().map(|m| m.id.clone()),
            at,
            cwd: path_str(&dir),
            placeholder: key.starts_with("new:"),
        };
        let mut opened = if when_shown {
            crate::term::start_when_shown(&key, &line, &dir, new)?;
            json!({ "fresh": true, "replay": "", "end": 0 })
        } else {
            crate::term::open_as(app, &key, &line, &dir, cols, rows, Some(new))?
        };
        if let Some(text) = &paste {
            let _ = app.clipboard().write_text(text.clone());
        }
        if let Some(m) = &m {
            if let Some(launch) = launch_record(&m.id, l.id, cwd.as_deref(), at) {
                st(app).lock().launches.push(launch);
            }
        }
        opened["key"] = json!(key);
        opened["pasted"] = json!(paste.is_some());
        opened["withRules"] = json!(with_rules);
        Ok(opened)
    }
}

// ---------- the manager's jobs ----------

/// Adds the crew's manager: one member above the jobs, whose conversations hand out work. Its
/// conversations open in a folder of its own inside Crewroom's, so each one there is the manager's.
#[tauri::command]
pub async fn lead_add(app: AppHandle) -> CmdResult {
    run(app, move |app| {
        // One manager across all offices.
        if everyone(app).iter().any(|m| m.is_lead()) {
            return Err("lead-exists".into());
        }
        let folder = crew_dir(app).join("manager");
        std::fs::create_dir_all(&folder).map_err(es)?;
        let words = if lang_of(app) == "tr" {
            LeadWords { name: "Yönetici", role: "Ekip yöneticisi", summary: "Ekibe iş dağıtır, işleri takip eder ve sana özetler." }
        } else {
            LeadWords { name: "Manager", role: "Crew manager", summary: "Hands out work to the crew, follows it and sums it up for you." }
        };
        let id = update_crew(app, |c| {
            let (next, id) = add_lead(c, &words, &path_str(&folder), None).map_err(es)?;
            *c = next;
            Ok(id)
        })?;
        push(app);
        Ok(json!(id))
    })
    .await
}

/// What the person reads when a job could not be started.
fn job_failure(e: &str) -> String {
    match e.strip_prefix("no-prompt:") {
        Some(tool) => format!("{tool} cannot be started with a task from Crewroom"),
        None => e.chars().take(200).collect(),
    }
}

/// The person starts a job the manager asked for: the worker's conversation opens in a terminal on
/// the desk, with the task as its first message.
#[tauri::command]
pub async fn job_start(app: AppHandle, id: String, cols: u16, rows: u16) -> CmdResult {
    run(app, move |app| start_job(app, &id, cols, rows, false)).await
}

/// Starts a waiting job: in a new conversation of the worker's, or in the one of theirs it carries
/// on. `unattended` says no window is waiting to draw the terminal (the phone, or a time budget).
pub(crate) fn start_job(app: &AppHandle, id: &str, cols: u16, rows: u16, unattended: bool) -> CmdResult {
    let dir = st(app).dir.clone();
    let j = jobs::get(&dir, id).ok_or("unknown-job")?;
    if j.state != JobState::Asked {
        return Err("job-not-waiting".into());
    }
    let office = office_of_member(app, &j.to);
    let (crew, _, tools) = snapshot_of(app, &office);
    let to = member_of(&crew, &j.to)?;
    let worker = to.name.clone();
    let boss = everyone(app).into_iter().find(|m| m.id == j.from);
    let manager = boss.as_ref().map(|m| m.name.clone()).unwrap_or_default();
    let failed = |e: String| {
        let _ = jobs::advance(&dir, id, &[JobState::Asked, JobState::Running], JobState::Failed, None, Some(&job_failure(&e)));
        push(app);
        e
    };
    // The room may have been locked, or the office closed, since the job was handed out.
    let all = offices_now(app);
    let theirs = all.iter().position(|o| o.office.id == office).ok_or("unknown-office")?;
    let manager_at = all.iter().enumerate().find_map(|(i, o)| {
        let member = o.crew.as_ref()?.members.iter().find(|m| m.id == j.from)?;
        Some(Who { office: i, member, how: String::new() })
    });
    if !may_see(&all, manager_at.as_ref(), theirs, to) {
        return Err(failed("the worker's room was locked, or their office closed, after the job was handed out".into()));
    }
    if let Some(session) = j.session.clone() {
        // It may have been moved to someone else since the job was handed out.
        if !to.sessions.iter().any(|r| ref_key(r) == session) {
            return Err(failed("that conversation no longer belongs to the worker".into()));
        }
        let was_open = crate::term::is_open(&session);
        let mut opened = if was_open { json!({}) } else { open_talk(app, &session, cols, rows).map_err(&failed)? };
        jobs::advance(&dir, id, &[JobState::Asked], JobState::Running, Some(&session), None).map_err(es)?;
        if unattended && !was_open {
            crate::term::set_unattended(&session);
        }
        let prompt = crate::remote::chat::clean(&jobs::session_prompt(&manager, &j));
        opened["key"] = json!(session);
        let (app_t, dir_t, id) = (app.clone(), dir.clone(), id.to_string());
        // The tool takes a while to be ready; the window joins it meanwhile.
        std::thread::spawn(move || {
            let typed = if was_open { Ok(()) } else { crate::remote::chat::settle(&session) };
            if let Err(e) = typed.and_then(|_| crate::remote::chat::type_into(&session, &prompt)) {
                let why = if e == "asking" { "a question was waiting on that conversation's screen".to_string() } else { job_failure(&e) };
                let _ = jobs::advance(&dir_t, &id, &[JobState::Running], JobState::Failed, None, Some(&why));
                push(&app_t);
            }
        });
        push(app);
        return Ok(opened);
    }
    // An agent works in its own AI; anyone else needs one picked here.
    let tool = match to.profile.as_ref().and_then(|p| p.tool.as_deref()) {
        Some(_) => String::new(),
        None => job_tool(to, &tools.iter().map(|t| t.id.to_string()).collect::<Vec<_>>()).unwrap_or_default().to_string(),
    };
    let file = jobs::write_task_file(&dir, &j, &manager, &worker).map_err(es)?;
    let prompt = jobs::job_prompt(&manager, &path_str(&file));
    let opened = new_term(app, Some(j.to.clone()), tool, cols, rows, j.folder.clone(), Some(prompt), false).map_err(&failed)?;
    jobs::advance(&dir, id, &[JobState::Asked], JobState::Running, opened["key"].as_str(), None).map_err(es)?;
    if let Some(key) = opened["key"].as_str().filter(|_| unattended) {
        crate::term::set_unattended(key);
    }
    push(app);
    Ok(opened)
}

/// The person declines a job the manager asked for.
#[tauri::command]
pub async fn job_refuse(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        jobs::advance(&st(app).dir, &id, &[JobState::Asked], JobState::Refused, None, None).map_err(es)?;
        push(app);
        Ok(Value::Null)
    })
    .await
}

/// The person stops a job at work: its terminal is closed, the conversation stays.
#[tauri::command]
pub async fn job_stop(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let dir = st(app).dir.clone();
        let j = jobs::advance(&dir, &id, &[JobState::Running, JobState::Stopping, JobState::Stuck], JobState::Stopped, None, None).map_err(es)?;
        if let Some(k) = &j.key {
            crate::term::close(k);
        }
        push(app);
        Ok(Value::Null)
    })
    .await
}

/// Keeps the jobs in step with their terminals: a job whose terminal closed has ended, one the manager
/// asked to stop is stopped. Says whether anything changed, and tells the person about new jobs.
pub fn sync_jobs(app: &AppHandle) -> bool {
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<Option<HashSet<String>>>> = OnceLock::new();
    let dir = st(app).dir.clone();
    let all = jobs::all_jobs(&dir);
    let mut changed = false;
    let mut fresh = vec![];
    {
        let mut seen = SEEN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        // The jobs already waiting when Crewroom starts are on the screen; only later ones are announced.
        let first = seen.is_none();
        let seen = seen.get_or_insert_with(HashSet::new);
        let by_hand = !st(app).lock().settings.auto_start;
        for j in all.iter().filter(|j| by_hand && j.state == JobState::Asked) {
            if seen.insert(j.id.clone()) && !first {
                fresh.push(j.clone());
            }
        }
    }
    for j in &all {
        match j.state {
            JobState::Stopping => {
                if let Some(k) = &j.key {
                    crate::term::close(k);
                }
                changed |= jobs::advance(&dir, &j.id, &[JobState::Stopping], JobState::Stopped, None, None).is_ok();
            }
            JobState::Running if !j.key.as_deref().map_or(false, crate::term::is_open) => {
                changed |= jobs::advance(&dir, &j.id, &[JobState::Running], JobState::Ended, None, None).is_ok();
            }
            _ => {}
        }
    }
    if !fresh.is_empty() {
        changed = true;
        notify_jobs(app, &fresh);
    }
    changed
}

fn notify_jobs(app: &AppHandle, fresh: &[jobs::Job]) {
    use tauri::Manager;
    use tauri_plugin_notification::NotificationExt;
    let members = everyone(app);
    let (notify, lang) = {
        let s = st(app);
        let g = s.lock();
        (g.settings.notify, s.lang(&g))
    };
    let focused = app.get_webview_window("main").and_then(|w| w.is_focused().ok()).unwrap_or(false);
    if !notify || focused {
        return;
    }
    let name = |id: &str| members.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_default();
    for j in fresh {
        let title = if lang == "tr" { format!("{} bir iş vermek istiyor", name(&j.from)) } else { format!("{} wants to hand out a job", name(&j.from)) };
        let task: String = j.task.chars().take(120).collect();
        let body = if lang == "tr" { format!("{} için: {task}. Başlatmak Crewroom'da senin elinde.", name(&j.to)) } else { format!("For {}: {task}. It starts only when you start it in Crewroom.", name(&j.to)) };
        let _ = app.notification().builder().title(title).body(body).show();
    }
}

/// The files a tool keeps one conversation in, for the tools that keep each conversation in files of
/// its own. Errors for the others, whose conversations share one store.
fn original_files(s: &Session, all: &[Session]) -> Result<Vec<PathBuf>, String> {
    if !matches!(s.tool, ToolId::ClaudeCode | ToolId::Codex) {
        return Err("cannot-delete-original".into());
    }
    let ours = |p: &Path| p.extension().and_then(|e| e.to_str()) == Some("jsonl") && p.is_file();
    let main = PathBuf::from(&s.source_file);
    if !ours(&main) || !main.file_name().and_then(|n| n.to_str()).map_or(false, |n| n.contains(&s.id)) {
        return Err("cannot-delete-original".into());
    }
    let mut out = vec![main.clone()];
    // Claude Code keeps what a conversation's helpers did in a folder named after it, beside its file.
    let side = main.with_extension("");
    let has_side = s.tool == ToolId::ClaudeCode && side.is_dir();
    for h in all.iter().filter(|h| h.tool == s.tool && h.parent_id.as_deref() == Some(s.id.as_str())) {
        let p = PathBuf::from(&h.source_file);
        if ours(&p) && !(has_side && p.starts_with(&side)) && !out.contains(&p) {
            out.push(p);
        }
    }
    if has_side {
        out.push(side);
    }
    Ok(out)
}

/// The desk's list of conversations.
#[tauri::command]
pub async fn desk_list(app: AppHandle) -> CmdResult {
    run(app, |app| {
        let (crew, last, _) = snapshot(app);
        let seen: std::collections::BTreeMap<String, String> = st(app).lock().settings.seen.clone().into_iter().collect();
        Ok(last.map(|l| desk_rows(&crew, &l.sessions, &l.live, now_ms() as f64, &seen)).unwrap_or_else(|| json!([])))
    })
    .await
}

/// The last `DESK_TAIL` turns, or all of them, and where the kept part starts.
fn desk_tail<T: Clone>(turns: &[T], all: bool, last: Option<usize>) -> (usize, Vec<T>) {
    let from = if all { 0 } else { turns.len().saturating_sub(last.unwrap_or(DESK_TAIL).max(1)) };
    (from, turns[from..].to_vec())
}

/// The person names a conversation in Crewroom; an empty name gives it back the tool's own.
#[tauri::command]
pub async fn desk_rename(app: AppHandle, key: String, title: String) -> CmdResult {
    run(app, move |app| {
        crate::naming::rename(app, &key, &title)?;
        Ok(json!(true))
    })
    .await
}

/// What was said in one conversation, read from the tool's own history file: the person's messages
/// and the assistant's answers, redacted. Only the `latest` messages are sent (all of them with `all`);
/// the desk asks for more as the person scrolls back.
#[tauri::command]
pub async fn desk_read(app: AppHandle, key: String, all: Option<bool>, latest: Option<usize>) -> CmdResult {
    run(app, move |app| {
        let (_, last, _) = snapshot(app);
        let s = last.as_ref().and_then(|l| l.sessions.iter().find(|x| session_key(x) == key)).ok_or("gone")?;
        let home = st(app).home.clone();
        let turns = crate::talks::read(s, &home, &picture_cache(app)).ok_or("gone")?;
        let (from, kept) = desk_tail(&turns, all == Some(true), latest);
        let kept = crate::previews::desk_turns(&kept, &picture_cache(app));
        Ok(json!({ "key": key, "stamp": desk_stamp(s), "total": turns.len(), "from": from, "turns": kept }))
    })
    .await
}

/// Where pictures kept inside histories are written out for the desk.
pub(crate) fn picture_cache(app: &AppHandle) -> PathBuf {
    st(app).dir.join("cache").join("pictures")
}

/// Pictures the desk may show: these kinds, up to this size (the desk is sent a small copy).
const PICTURE_KINDS: &[(&str, &str)] = &[("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp"), ("bmp", "image/bmp")];
const MAX_PICTURE_BYTES: u64 = 30_000_000;

fn picture_kind(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    PICTURE_KINDS.iter().find(|(e, _)| *e == ext).map(|(_, kind)| *kind)
}

/// A picture file a conversation mentions, as a small copy for its preview. Only picture files are
/// ever read this way; null when it is not on this computer any more, is too large or is not a picture.
#[tauri::command]
pub async fn desk_picture(app: AppHandle, path: String) -> CmdResult {
    run(app, move |_| {
        let p = Path::new(&path);
        let Some(kind) = picture_kind(p).filter(|_| p.is_absolute()) else { return Ok(Value::Null) };
        match std::fs::metadata(p) {
            Ok(m) if m.is_file() && m.len() <= MAX_PICTURE_BYTES => {}
            _ => return Ok(Value::Null),
        }
        let Ok(bytes) = std::fs::read(p) else { return Ok(Value::Null) };
        Ok(crate::previews::preview(&bytes, kind).map_or(Value::Null, Value::String))
    })
    .await
}

/// Shows a file a conversation touched in the file manager, selected.
#[tauri::command]
pub async fn desk_reveal(app: AppHandle, path: String) -> CmdResult {
    run(app, move |app| {
        let p = Path::new(&path);
        if !p.is_absolute() || !p.exists() {
            return Err("gone".to_string());
        }
        app.opener().reveal_item_in_dir(p).map_err(es)?;
        Ok(Value::Null)
    })
    .await
}

/// How a conversation is carried on in its own tool.
struct CarryOn {
    line: String,
    /// The member it belongs to, when it belongs to someone.
    member: Option<String>,
    /// The member's brief goes with it as the first message (the tool takes one on its command line).
    brief_sent: bool,
}

/// The command that carries a conversation on in its own tool, the same whichever button asked: as
/// the member's agent when it is an agent's conversation in its own AI, and with the member's brief
/// as the first message when the conversation has not had the current one yet.
fn carry_on(app: &AppHandle, crew: &Crew, tools: &[Launcher], s: &Session) -> Result<CarryOn, String> {
    if !tools.iter().any(|t| t.resumes == Some(s.tool)) {
        return Err(format!("not-installed:{}", s.tool.as_str()));
    }
    let key = session_key(s);
    let owner = crew.members.iter().find(|m| m.sessions.iter().any(|r| ref_key(r) == key));
    let rf = owner.and_then(|m| m.sessions.iter().find(|r| ref_key(r) == key));
    let need = match (owner, rf) {
        (Some(m), Some(r)) => brief_need(m, r, Some(s)),
        _ => BriefNeed::None,
    };
    let agent = match owner.filter(|m| bound_tool(m) == Some(s.tool)) {
        Some(m) => agent_run(app, m)?,
        None => None,
    };
    let file: Option<String> = match owner.filter(|_| need != BriefNeed::None) {
        Some(m) => match agent.as_ref().map(|a| a.brief.clone()) {
            Some(b) => Some(b),
            None => save_profile_file(&dir_of_member(app, &m.id), m).map_err(es)?.map(|p| path_str(&p)),
        },
        None => None,
    };
    let prompt = file.map(|f| continue_prompt(&f, need));
    let member = owner.map(|m| m.id.clone());
    if let Some(a) = agent.as_ref().and_then(|a| agent_resume_command(s.tool, &s.id, a, prompt.as_deref())) {
        return Ok(CarryOn { line: a.command, member, brief_sent: prompt.is_some() && a.sent });
    }
    if let Some(line) = prompt.as_deref().and_then(|p| resume_with_prompt(s.tool, &s.id, p)) {
        return Ok(CarryOn { line, member, brief_sent: true });
    }
    let line = resume_command(s.tool, &s.id).ok_or_else(|| if s.tool == ToolId::Zcode { "zcode-only" } else { "cannot-resume" }.to_string())?;
    Ok(CarryOn { line, member, brief_sent: false })
}

/// Where "Continue" on a member leads: their current conversation, and whether it is open in a
/// window outside Crewroom (it is then carried on there, not started a second time).
#[tauri::command]
pub async fn member_current(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let sess = {
            let g = st(app).lock();
            current_session(&g, &id)?
        };
        let key = session_key(&sess);
        let (_, last, _) = snapshot(app);
        let elsewhere = !crate::term::is_open(&key) && open_elsewhere(&sess, last.as_ref().map(|l| l.live.as_slice()).unwrap_or(&[]));
        Ok(json!({ "key": key, "elsewhere": elsewhere }))
    })
    .await
}

/// Whether the tool says this conversation is open in a running process right now (only some tools say).
fn open_elsewhere(s: &Session, live: &[crewroom_core::LiveSession]) -> bool {
    live.iter().any(|l| l.process_alive && l.tool == s.tool && l.session_id == s.id)
}

/// Opens the conversation's terminal inside Crewroom, starting its tool there when it is not running yet.
#[tauri::command]
pub async fn term_open(app: AppHandle, key: String, cols: u16, rows: u16) -> CmdResult {
    run(app, move |app| open_talk(app, &key, cols, rows)).await
}

/// Joins the conversation's terminal, resuming it in its tool when it is not running here.
pub(crate) fn open_talk(app: &AppHandle, key: &str, cols: u16, rows: u16) -> CmdResult {
    if crate::term::is_open(key) {
        return crate::term::open(app, key, "", Path::new(""), cols, rows);
    }
    // The conversation may be one of another office's people (a job), so it is opened as theirs.
    let office = offices_now(app)
        .into_iter()
        .find(|o| o.crew.as_ref().map_or(false, |c| c.members.iter().any(|m| m.sessions.iter().any(|r| ref_key(r) == key))))
        .map_or_else(|| current_office(app), |o| o.office.id);
    let (crew, last, tools) = snapshot_of(app, &office);
    let s = last.as_ref().and_then(|l| l.sessions.iter().find(|x| session_key(x) == key)).ok_or("gone")?;
    // Open in another window: starting it here too would have two writers on one conversation.
    if open_elsewhere(s, last.as_ref().map(|l| l.live.as_slice()).unwrap_or(&[])) {
        return Err("open-elsewhere".to_string());
    }
    let plan = carry_on(app, &crew, &tools, s)?;
    let home = st(app).home.clone();
    let cwd = cwd_path(s).filter(|c| c.exists()).unwrap_or(&home);
    let opened = crate::term::open(app, key, &plan.line, cwd, cols, rows)?;
    if let Some(id) = plan.member.filter(|_| opened["fresh"] == true) {
        // Carrying a conversation on counts as dealing with it, and the brief that went with it is noted.
        if plan.brief_sent {
            update_office(app, &office, |crew| {
                for m in crew.members.iter_mut().filter(|m| m.id == id) {
                    for r in m.sessions.iter_mut().filter(|r| ref_key(r) == key) {
                        r.brief_at = Some(now_iso());
                    }
                }
                Ok(())
            })?;
        }
        mark_seen(app, &id);
    }
    Ok(opened)
}

#[tauri::command]
pub async fn term_write(app: AppHandle, key: String, data: String) -> CmdResult {
    run(app, move |_| crate::term::write(&key, &data).map(|_| Value::Null)).await
}

#[tauri::command]
pub async fn term_resize(app: AppHandle, key: String, cols: u16, rows: u16) -> CmdResult {
    run(app, move |_| crate::term::resize(&key, cols, rows).map(|_| Value::Null)).await
}

#[tauri::command]
pub async fn term_close(app: AppHandle, key: String) -> CmdResult {
    run(app, move |_| {
        crate::term::close(&key);
        Ok(Value::Null)
    })
    .await
}

/// Percent-encodes text for a page address.
fn url_part(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Shows the conversation's terminal in a window of its own, for a second screen; or brings that window
/// to the front when there is one. The tool keeps running in the same terminal, so nothing restarts.
#[tauri::command]
pub async fn term_popout(app: AppHandle, key: String, title: Option<String>, lang: Option<String>) -> CmdResult {
    use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
    run(app, move |app| {
        let had = crate::term::popped().lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
        if let Some(w) = had.and_then(|label| app.get_webview_window(&label)) {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            return Ok(Value::Null);
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let label = format!("term-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let title = title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "Crewroom".into());
        let page = format!("term.html?key={}&title={}&lang={}", url_part(&key), url_part(&title), url_part(lang.as_deref().unwrap_or("en")));
        let w = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(page.into()))
            .title(format!("{title} \u{b7} Crewroom"))
            .inner_size(960.0, 620.0)
            .min_inner_size(420.0, 260.0)
            .background_color(tauri::window::Color(23, 20, 27, 255))
            .on_navigation(|url| crate::app_page(url))
            .build()
            .map_err(es)?;
        crate::term::popped().lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), label.clone());
        let h = app.clone();
        w.on_window_event(move |e| {
            if let WindowEvent::Destroyed = e {
                crate::term::popped().lock().unwrap_or_else(|e| e.into_inner()).retain(|_, l| l != &label);
                crate::term::emit_popped(&h);
            }
        });
        crate::term::emit_popped(app);
        Ok(Value::Null)
    })
    .await
}

/// Closes the conversation's own terminal window; the terminal shows in the desk again and keeps running.
#[tauri::command]
pub async fn term_popin(app: AppHandle, key: String) -> CmdResult {
    use tauri::Manager;
    run(app, move |app| {
        let label = crate::term::popped().lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
        if let Some(w) = label.and_then(|l| app.get_webview_window(&l)) {
            let _ = w.close();
        }
        Ok(Value::Null)
    })
    .await
}

/// The conversations whose terminal is in a window of its own.
#[tauri::command]
pub async fn term_popped(app: AppHandle) -> CmdResult {
    run(app, move |_| Ok(json!(crate::term::popped_keys()))).await
}

/// "OK" on conversations in the desk: each one stops asking for attention. A member none of whose
/// conversations asks for anything after that is dealt with as well, so the office agrees.
#[tauri::command]
pub async fn desk_ack(app: AppHandle, keys: Vec<String>) -> CmdResult {
    run(app, move |app| {
        let (crew, last, _) = snapshot(app);
        let now = now_iso();
        let seen: std::collections::BTreeMap<String, String> = {
            let mut g = st(app).lock();
            // Marks of conversations that left the list long ago are dropped; members' marks stay.
            let old = chrono::DateTime::from_timestamp_millis(now_ms() as i64 - 3 * RECENT_MS as i64).map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)).unwrap_or_default();
            g.settings.seen.retain(|k, at| crew.members.iter().any(|m| &m.id == k) || at.as_str() >= old.as_str());
            for k in &keys {
                g.settings.seen.insert(k.clone(), now.clone());
            }
            g.settings.seen.clone().into_iter().collect()
        };
        if let Some(l) = last {
            let rows = desk_rows(&crew, &l.sessions, &l.live, now_ms() as f64, &seen);
            let rows = rows.as_array().cloned().unwrap_or_default();
            let asks = |r: &Value| matches!(r["state"].as_str(), Some("waiting" | "done"));
            let mut g = st(app).lock();
            for m in &crew.members {
                let own = |r: &&Value| r["memberId"] == m.id.as_str();
                if rows.iter().filter(own).any(|r| keys.iter().any(|k| r["key"] == k.as_str())) && !rows.iter().filter(own).any(asks) {
                    g.settings.seen.insert(m.id.clone(), now.clone());
                }
            }
        }
        save_settings_now(app);
        push(app);
        Ok(Value::Null)
    })
    .await
}

#[tauri::command]
pub async fn member_ack(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        mark_seen(app, &id);
        Ok(Value::Null)
    })
    .await
}

/// Deletes a conversation from the crew and from everything Crewroom keeps of it: its copy in the
/// notes, the links to it, handoff notes, and its terminal here. The tool's own copy stays.
#[tauri::command]
pub async fn session_hide(app: AppHandle, key: String, original: Option<bool>) -> CmdResult {
    run(app, move |app| {
        let last = last_of(app).ok_or("still-reading")?;
        // With `original`, the tool's own files of the conversation go to the Recycle Bin as well.
        let files = if original == Some(true) {
            let s = last.sessions.iter().find(|x| session_key(x) == key).ok_or("gone")?;
            // Open in a window outside Crewroom: its tool would write the file again.
            if !crate::term::is_open(&key) && open_elsewhere(s, &last.live) {
                return Err("close-first".into());
            }
            original_files(s, &last.sessions)?
        } else {
            vec![]
        };
        let office = current_office(app);
        let next = update_office(app, &office, |crew| {
            *crew = hide_session(crew, &key, &last.sessions, None).map_err(es)?;
            Ok(crew.clone())
        })?;
        crate::term::close(&key);
        {
            // An archive pass that started before would write the copy back.
            let _disk = DISK.lock().unwrap_or_else(|e| e.into_inner());
            crewroom_core::archive::forget_hidden(&next, &office_dir(&st(app).dir, &office)).map_err(es)?;
        }
        if !files.is_empty() {
            // A tool that was just stopped may hold its file a moment longer.
            let mut tries = 0;
            loop {
                match trash::delete_all(files.iter().filter(|p| p.exists())) {
                    Ok(()) => break,
                    Err(e) if tries >= 5 => return Err(format!("original-stays:{e}")),
                    Err(_) => {
                        tries += 1;
                        std::thread::sleep(std::time::Duration::from_millis(400));
                    }
                }
            }
        }
        Ok(Value::Null)
    })
    .await
}

/// Lets conversations read each other through Crewroom (MCP), or stops it.
#[tauri::command]
pub async fn connect_set(app: AppHandle, on: bool) -> CmdResult {
    run(app, move |app| {
        task(app, "connecting", || {
            let dir = st(app).dir.clone();
            if on {
                // The helper opens unlocked rooms, so it waits until the rooms from before were locked.
                if !st(app).lock().settings.room_access_opened {
                    return Err("Crewroom could not read or save your crew, so it cannot connect yet. Restart Crewroom.".into());
                }
                let r = connect::connect(&dir)?;
                st(app).lock().settings.connected = r.iter().any(|(_, ok)| *ok);
                save_settings_now(app);
                archive_forced_soon(app);
                // Say at once whether it works, not only that the tools accepted it.
                let check = run_connect_check(&dir);
                st(app).lock().mcp_check = Some(check);
                return Ok(Value::Array(r.into_iter().map(|(tool, ok)| json!({ "tool": tool, "ok": ok })).collect()));
            }
            connect::disconnect();
            {
                let mut g = st(app).lock();
                g.settings.connected = false;
                g.mcp_check = None;
            }
            save_settings_now(app);
            Ok(json!([]))
        })
    })
    .await
}

/// Starts the installed helper the way a tool does and asks each tool whether it lists it.
/// The result is what the window shows: `{ at, server: { ok, tools?, members?, ms?, error? }, tools: [{ tool, registered, current }] }`.
pub fn run_connect_check(dir: &std::path::Path) -> Value {
    let server = match connect::test_server(dir) {
        Ok(c) => json!({ "ok": true, "tools": c.tools, "members": c.members, "ms": c.ms as u64 }),
        Err(e) => json!({ "ok": false, "error": e }),
    };
    let bin = dir.join("mcp").join(if cfg!(windows) { "crewroom-mcp.exe" } else { "crewroom-mcp" });
    let tools: Vec<Value> = connect::MCP_TOOLS
        .iter()
        .filter(|t| crewroom_core::launch::is_installed(t.command))
        .map(|t| {
            let r = connect::registered_in(t, &bin);
            json!({ "tool": t.id, "registered": r.is_some(), "current": r == Some(true) })
        })
        .collect();
    json!({ "at": crewroom_core::staff::crew::now_iso(), "server": server, "tools": tools })
}

/// "Test the connection": the helper really starts and answers, and each AI tool lists it.
#[tauri::command]
pub async fn connect_test(app: AppHandle) -> CmdResult {
    run(app, move |app| {
        task(app, "testing", || {
            let dir = st(app).dir.clone();
            let check = run_connect_check(&dir);
            st(app).lock().mcp_check = Some(check.clone());
            Ok(check)
        })
    })
    .await
}

/// Starts new work for a member in a tool: with their rules when they are an agent.
/// With no tool given, an agent starts in its own tool.
#[tauri::command]
pub async fn member_start(app: AppHandle, id: String, requested: Option<String>) -> CmdResult {
    run(app, move |app| {
        let (crew, last, tools) = snapshot(app);
        let m = member_of(&crew, &id)?.clone();
        let ids: Vec<String> = tools.iter().map(|t| t.id.to_string()).collect();
        let l = launcher_for(&m, requested.as_deref(), &ids).map_err(es)?;
        // The project the member works in most, not wherever its latest one-off chat happened.
        let empty = vec![];
        let sessions = last.as_ref().map(|l| &l.sessions).unwrap_or(&empty);
        let cwd = start_folder(&m.sessions, sessions, None);
        let record = |app: &AppHandle| {
            if let Some(launch) = launch_record(&id, l.id, cwd.as_deref(), now_ms()) {
                st(app).lock().launches.push(launch);
            }
        };
        // An agent starts as its tool's own agent: a Claude Code agent, Codex developer instructions, a Kimi agent file.
        if m.profile.is_some() && agent_tool(l.id).is_some() {
            let a = agent_run(app, &m)?.ok_or("This member has no agent files.")?;
            let cmd = agent_start_command(l.id, &a).map_err(es)?;
            open_terminal(&cmd, cwd.as_deref().map(Path::new), true).map_err(es)?;
            record(app);
            return Ok(json!({ "withRules": true, "pasted": false }));
        }
        let profile = save_profile_file(&dir_of_member(app, &m.id), &m).map_err(es)?.map(|p| path_str(&p));
        // Freelancers have no rules file; a short brief still tells the new chat what the job is.
        let brief = format!("{}: {}{}", m.role, m.summary, cwd.as_ref().map(|c| format!(" (project folder: {c})")).unwrap_or_default());
        let r = start_work(l.id, cwd.as_deref().map(Path::new), profile.as_deref(), Some(&brief)).map_err(es)?;
        if let Some(text) = &r.paste {
            let _ = app.clipboard().write_text(text.clone());
        }
        record(app);
        Ok(json!({ "withRules": profile.is_some(), "pasted": r.paste.is_some() }))
    })
    .await
}

#[tauri::command]
pub async fn member_handoff(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        task(app, "handoff", || {
            let (crew, last, _) = snapshot(app);
            let m = member_of(&crew, &id)?.clone();
            let s = latest_session(&crew, last.as_deref(), &id)?;
            let runner = make_runner(app).ok_or("no-ai")?;
            let lang = ai_language(lang_of(app)).to_string();
            let note = write_handoff(&HandoffMember::from(&m), &s, &runner, &HandoffOpts { language: Some(lang), ..Default::default() }).map_err(es)?;
            let path = save_handoff(&dir_of_member(app, &m.id), &m.id, &note).map_err(es)?;
            let mut o = Map::new();
            o.insert("path".into(), json!(path_str(&path)));
            o.insert("title".into(), json!(note.title));
            o.insert("note".into(), json!(note.note));
            o.insert("fromTool".into(), json!(s.tool.as_str()));
            if let Some(c) = &s.cwd {
                o.insert("cwd".into(), json!(c));
            }
            Ok(Value::Object(o))
        })
    })
    .await
}

/// A freelancer carries on in another tool; the conversation that tool starts is theirs.
#[tauri::command]
pub async fn handoff_start(app: AppHandle, launcher_id: String, path: String, cwd: Option<String>, member_id: Option<String>) -> CmdResult {
    run(app, move |app| {
        let dir = crew_dir(app);
        let p = Path::new(&path);
        if !p.starts_with(dir.join("handoffs")) || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err("Not a Crewroom handoff note.".into());
        }
        let crew = st(app).lock().crew.clone();
        let m = member_id.as_deref().and_then(|id| crew.members.iter().find(|x| x.id == id));
        if m.map_or(false, |m| bound_tool(m).is_some()) {
            return Err("bound".into());
        }
        start_with_handoff(&launcher_id, &path, cwd.as_deref().map(Path::new)).map_err(es)?;
        if let Some(m) = m {
            if let Some(launch) = launch_record(&m.id, &launcher_id, cwd.as_deref(), now_ms()) {
                st(app).lock().launches.push(launch);
            }
        }
        Ok(Value::Null)
    })
    .await
}

fn suggest_tool(m: &CrewMember, tools: &[Launcher]) -> Option<String> {
    m.profile.as_ref().and_then(|p| p.tool.clone()).or_else(|| {
        let ts: Vec<ToolId> = m.sessions.iter().map(|s| s.tool).collect();
        suggested_launcher(&ts, &agent_launchers(tools))
    })
}

/// Drafts a member's rules from their conversations; nothing is saved until approved.
#[tauri::command]
pub async fn member_rules_draft(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        task(app, "rules", || {
            let runner = make_runner(app).ok_or("no-ai")?;
            let last = last_of(app).ok_or("still-reading")?;
            let (crew, _, tools) = snapshot(app);
            let m = member_of(&crew, &id)?.clone();
            let lang = ai_language(lang_of(app)).to_string();
            let draft = write_profile(&m, &last.sessions, &runner, &WriteProfileOpts { language: Some(lang), ..Default::default() }).map_err(es)?;
            let mut o = Map::new();
            o.insert("rules".into(), json!(draft.rules));
            o.insert("notes".into(), json!(draft.notes));
            if let Some(t) = suggest_tool(&m, &tools) {
                o.insert("tool".into(), json!(t));
            }
            Ok(Value::Object(o))
        })
    })
    .await
}

/// The tool most of this member's conversations used, among the installed ones.
#[tauri::command]
pub async fn member_suggest_tool(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let (crew, _, tools) = snapshot(app);
        Ok(suggest_tool(member_of(&crew, &id)?, &tools).map(Value::from).unwrap_or(Value::Null))
    })
    .await
}

/// An agent without a tool (hired by an older version) gets one, once; after that it is bound to it.
#[tauri::command]
pub async fn member_set_tool(app: AppHandle, id: String, launcher_id: String) -> CmdResult {
    run(app, move |app| {
        profile_changed(app, &id, |m| {
            if m.profile.is_none() {
                return Err("Only staff have a tool of their own.".into());
            }
            if agent_tool(&launcher_id).is_none() {
                return Err(format!("no-agents:{}", launcher(&launcher_id).map(|l| l.label).unwrap_or(&launcher_id)));
            }
            if bound_tool(m).is_some() {
                return Err("bound".into());
            }
            m.profile.as_mut().unwrap().tool = Some(launcher_id.clone());
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

/// The project folders this agent's conversations were opened in, and which ones carry its rules.
#[tauri::command]
pub async fn member_folders(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let (crew, last, _) = snapshot(app);
        let m = member_of(&crew, &id)?;
        let empty = vec![];
        let sessions = last.as_ref().map(|l| &l.sessions).unwrap_or(&empty);
        let chosen: HashSet<String> = m.profile.as_ref().and_then(|p| p.folders.clone()).unwrap_or_default().iter().map(|p| norm_key(p)).collect();
        // Other agents already written into the same folder: their rules would mix with this one's.
        let others = |p: &str| -> Vec<String> {
            crew.members
                .iter()
                .filter(|x| x.id != id && x.profile.as_ref().and_then(|p| p.folders.as_ref()).map_or(false, |fs| fs.iter().any(|f| norm_key(f) == norm_key(p))))
                .map(|x| x.name.clone())
                .collect()
        };
        let out: Vec<Value> = core_member_folders(&m.sessions, sessions, None)
            .into_iter()
            .map(|f| {
                let mut v = serde_json::to_value(&f).unwrap_or(Value::Null);
                if let Value::Object(o) = &mut v {
                    o.insert("on".into(), json!(chosen.contains(&norm_key(&f.path))));
                    o.insert("others".into(), json!(others(&f.path)));
                }
                v
            })
            .collect();
        Ok(Value::Array(out))
    })
    .await
}

/// The folders assigned to a member: conversations opened there, in any tool, belong to them.
/// -> string[]
#[tauri::command]
pub async fn member_work_folders(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let (crew, _, _) = snapshot(app);
        let m = member_of(&crew, &id)?;
        Ok(json!(m.work_folders()))
    })
    .await
}

/// The folders a person may be given: real ones, each once, and nothing as wide as the home folder.
fn work_folders_of(paths: &[String]) -> Result<Vec<String>, String> {
    let home = norm_key(&path_str(&crewroom_core::paths::home_dir()));
    let mut next: Vec<String> = vec![];
    for p in paths.iter().map(|p| p.trim().trim_matches('"').trim()).filter(|p| !p.is_empty()) {
        let path = Path::new(p);
        if !path.is_dir() {
            return Err(format!("not-a-folder:{p}"));
        }
        if path.parent().is_none() || norm_key(p) == home {
            return Err(format!("too-broad:{p}"));
        }
        if !next.iter().any(|x| norm_key(x) == norm_key(p)) {
            next.push(p.to_string());
        }
    }
    Ok(next)
}

/// Moves a person, with their conversations and notes, into another office.
#[tauri::command]
pub async fn member_move(app: AppHandle, id: String, office: String) -> CmdResult {
    run(app, move |app| {
        // Nothing else that saves a crew runs meanwhile, or it could bring the person back.
        task(app, "moving", || {
            let m = everyone(app).into_iter().find(|m| m.id == id).ok_or("Unknown crew member.")?;
            let talking = crate::term::open_keys().iter().any(|k| m.sessions.iter().any(|r| &ref_key(r) == k)) || crate::term::new_talks().iter().any(|(_, n)| n.member.as_deref() == Some(id.as_str()));
            let working = jobs::all_jobs(&st(app).dir).iter().any(|j| j.to == id && matches!(j.state, JobState::Running | JobState::Stuck | JobState::Stopping | JobState::Asked));
            if talking || working {
                return Err("move-busy".into());
            }
            let root = st(app).dir.clone();
            crate::offices::change_on_disk(app, || move_member(&root, &id, &office).map_err(es))?;
            Ok(Value::Null)
        })
    })
    .await
}

/// Adds a person by hand, with an empty history. -> { id }
#[tauri::command]
pub async fn member_add(app: AppHandle, name: String, role: String, folder: Option<String>) -> CmdResult {
    run(app, move |app| {
        let folder = work_folders_of(&folder.into_iter().collect::<Vec<_>>())?.pop();
        let office = current_office(app);
        let root = st(app).dir.clone();
        let mut id = String::new();
        crate::offices::change_on_disk(app, || {
            let all = load_all(&root);
            let at = all.iter().position(|o| o.office.id == office).ok_or("unknown-office")?;
            let (next, new) = add_member(&all, at, &name, &role, folder.as_deref()).map_err(es)?;
            // The new owner is saved first, so a failure never leaves the folder with nobody.
            save_crew(&all[at].dir, &next).map_err(es)?;
            take_folders(&root, &office, &folder.iter().cloned().collect::<Vec<_>>()).map_err(es)?;
            id = new;
            Ok(())
        })?;
        Ok(json!({ "id": id }))
    })
    .await
}

/// Sets the folders assigned to a member. Each must be an existing folder, not the home folder or a drive root,
/// and is then removed from any other member so a folder has one owner.
#[tauri::command]
pub async fn member_set_work_folders(app: AppHandle, id: String, paths: Vec<String>) -> CmdResult {
    run(app, move |app| {
        let next = work_folders_of(&paths)?;
        let office = current_office(app);
        update_office(app, &office, |crew| {
            if !crew.members.iter().any(|x| x.id == id) {
                return Err("Unknown crew member.".into());
            }
            let now = now_iso();
            for m in crew.members.iter_mut() {
                if m.id == id {
                    m.set_work_folders(&next);
                    m.updated_at = now.clone();
                } else {
                    let keep: Vec<String> = m.work_folders().into_iter().filter(|f| !next.iter().any(|n| norm_key(n) == norm_key(f))).collect();
                    if keep.len() != m.work_folders().len() {
                        m.set_work_folders(&keep);
                        m.updated_at = now.clone();
                    }
                }
            }
            Ok(())
        })?;
        let root = st(app).dir.clone();
        crate::offices::change_on_disk(app, || take_folders(&root, &office, &next).map_err(es))?;
        Ok(Value::Null)
    })
    .await
}

/// Writes the agent into the chosen project folders and takes it out of the others.
#[tauri::command]
pub async fn member_set_folders(app: AppHandle, id: String, paths: Vec<String>) -> CmdResult {
    run(app, move |app| {
        let (crew, last, _) = snapshot(app);
        let m = member_of(&crew, &id)?.clone();
        let Some(profile) = m.profile.as_ref() else { return Err("Only staff can be written into project folders.".into()) };
        let empty = vec![];
        let sessions = last.as_ref().map(|l| &l.sessions).unwrap_or(&empty);
        // Only folders this member's own conversations were opened in, or ones already chosen.
        let before = profile.folders.clone().unwrap_or_default();
        let allowed: Vec<(String, String)> = core_member_folders(&m.sessions, sessions, None).into_iter().map(|f| f.path).chain(before.iter().cloned()).map(|p| (p.to_lowercase(), p)).collect();
        let mut next: Vec<String> = vec![];
        for p in &paths {
            if let Some((_, orig)) = allowed.iter().rev().find(|(k, _)| *k == p.to_lowercase()) {
                if !next.contains(orig) {
                    next.push(orig.clone());
                }
            }
        }
        for dir in &before {
            if !next.iter().any(|p| p.to_lowercase() == dir.to_lowercase()) {
                let _ = remove_project_rules(Path::new(dir), &m.id);
            }
        }
        for dir in &next {
            write_project_rules(Path::new(dir), &m).map_err(es)?;
        }
        update_crew(app, |crew| {
            let m = crew.members.iter_mut().find(|x| x.id == id).ok_or("Unknown crew member.")?;
            if let Some(p) = m.profile.as_mut() {
                p.folders = if next.is_empty() { None } else { Some(next.clone()) };
            }
            m.updated_at = now_iso();
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

/// persona: Persona object (traits etc.), or null to clear
#[tauri::command]
pub async fn member_set_persona(app: AppHandle, id: String, persona: Option<Value>) -> CmdResult {
    run(app, move |app| {
        profile_changed(app, &id, |m| {
            let Some(p) = m.profile.as_mut() else { return Err("Only staff have a character.".into()) };
            p.persona = persona.as_ref().and_then(clean_persona);
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

/// draft: { rules: string[], notes: string, tool?: string, persona?: unknown }
#[tauri::command]
pub async fn member_rules_save(app: AppHandle, id: String, draft: Value) -> CmdResult {
    run(app, move |app| {
        profile_changed(app, &id, |m| {
            let before = m.profile.clone();
            // Hiring binds the agent to one AI; later edits keep it there.
            let locked = before.as_ref().filter(|_| bound_tool(m).is_some()).and_then(|b| b.tool.clone());
            let tool = locked.or_else(|| draft.get("tool").and_then(Value::as_str).filter(|t| agent_tool(t).is_some()).map(String::from)).ok_or("no-tool")?;
            let persona = match draft.get("persona") {
                None => before.as_ref().and_then(|b| b.persona.clone()),
                Some(v) => clean_persona(v),
            };
            let rules: Vec<String> = draft.get("rules").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).take(20).collect()).unwrap_or_default();
            let notes = draft.get("notes").and_then(Value::as_str).unwrap_or("").trim().to_string();
            m.profile = Some(MemberProfile {
                rules,
                notes,
                approved_at: now_iso(),
                tool: Some(tool),
                persona,
                folders: before.and_then(|b| b.folders),
                changed_at: None,
                extra: Map::new(),
            });
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

#[tauri::command]
pub async fn member_rules_remove(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let crew = st(app).lock().crew.clone();
        // No longer staff: take the agent out of every project folder it was written into.
        for dir in member_of(&crew, &id)?.profile.as_ref().and_then(|p| p.folders.clone()).unwrap_or_default() {
            let _ = remove_project_rules(Path::new(&dir), &id);
        }
        update_crew(app, |crew| {
            let m = crew.members.iter_mut().find(|x| x.id == id).ok_or("Unknown crew member.")?;
            m.profile = None;
            Ok(())
        })?;
        // Out of its AI's agents folder too.
        sync_agents(app);
        push(app);
        Ok(Value::Null)
    })
    .await
}

/// patch: Partial<Settings>
#[tauri::command]
pub async fn settings_set(app: AppHandle, patch: Value) -> CmdResult {
    run(app, move |app| {
        let appearance = {
            let mut g = st(app).lock();
            let names = g.runner_names.clone();
            apply_settings_patch(&mut g.settings, &patch, &names)
        };
        save_settings_now(app);
        if appearance {
            apply_appearance(app);
        }
        push(app);
        Ok(Value::Null)
    })
    .await
}

/// Starts over: the current crew file is kept as a backup.
#[tauri::command]
pub async fn crew_reset(app: AppHandle) -> CmdResult {
    run(app, |app| {
        let office = current_office(app);
        let dir = office_dir(&st(app).dir, &office);
        let _ = std::fs::copy(crewroom_core::store::crew_file(&dir), dir.join(format!("crew.backup-{}.json", now_ms())));
        if load_all(&st(app).dir).len() > 1 {
            // Only this office is emptied; the app stays set up and its conversations stay its own.
            update_office(app, &office, |crew| {
                *crew = emptied(crew);
                Ok(())
            })?;
        } else {
            st(app).lock().settings.onboarded = false;
            save_settings_now(app);
            set_office_crew(app, &office, empty_crew(None))?;
        }
        Ok(Value::Null)
    })
    .await
}

/// Opens a new, empty room. -> { roomId }
#[tauri::command]
pub async fn room_add(app: AppHandle, name: String) -> CmdResult {
    run(app, move |app| {
        let office = current_office(app);
        let dir = office_dir(&st(app).dir, &office);
        let id = update_office(app, &office, |crew| {
            let (next, id) = crewroom_core::rooms::add_room_avoiding(crew, &name, None, &|id| crewroom_core::archive::room_notes_exist(&dir, id)).map_err(es)?;
            *crew = next;
            Ok(id)
        })?;
        Ok(json!({ "roomId": id }))
    })
    .await
}

#[tauri::command]
pub async fn room_rename(app: AppHandle, id: String, name: String) -> CmdResult {
    run(app, move |app| {
        update_crew(app, |c| {
            *c = crewroom_core::rooms::rename_room(c, &id, &name, None).map_err(es)?;
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

/// Locks a room, so nobody outside it can look in or ask anyone in it, or opens it again for visits.
#[tauri::command]
pub async fn room_lock(app: AppHandle, id: String, locked: bool) -> CmdResult {
    run(app, move |app| {
        update_crew(app, |c| {
            *c = crewroom_core::rooms::lock_room(c, &id, locked, None).map_err(es)?;
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

/// Closes a room; its members go back to the common area.
#[tauri::command]
pub async fn room_remove(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        update_crew(app, |c| {
            *c = crewroom_core::rooms::remove_room(c, &id, None).map_err(es)?;
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

/// Keeps where the person put the desks; the window reads and checks it. `floor` missing forgets it.
#[tauri::command]
pub async fn floor_save(app: AppHandle, floor: Option<Value>) -> CmdResult {
    run(app, move |app| {
        update_crew(app, |crew| {
            match floor {
                Some(f) if f.to_string().len() > 100_000 => return Err("the floor plan is too large".into()),
                Some(f) => crew.extra.insert("floor".into(), f),
                None => crew.extra.remove("floor"),
            };
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

/// Seats a member in a room, or in the common area when `room` is missing.
#[tauri::command]
pub async fn member_seat(app: AppHandle, id: String, room: Option<String>) -> CmdResult {
    run(app, move |app| {
        let room = room.as_deref().filter(|r| !r.is_empty());
        update_crew(app, |c| {
            *c = crewroom_core::rooms::seat_member(c, &id, room, None).map_err(es)?;
            Ok(())
        })?;
        Ok(Value::Null)
    })
    .await
}

/// Opens the room's notes file, which everyone in the room reads.
#[tauri::command]
pub async fn room_notes(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let crew = st(app).lock().crew.clone();
        let room = crew.rooms.iter().find(|r| r.id == id).ok_or("Unknown room.")?;
        let file = crewroom_core::archive::room_notes_file(&crew_dir(app), room).map_err(es)?;
        app.opener().open_path(path_str(&file), None::<&str>).map_err(es)?;
        Ok(Value::Null)
    })
    .await
}

fn open_path(app: &AppHandle, dir: &Path) -> CmdResult {
    std::fs::create_dir_all(dir).map_err(es)?;
    app.opener().open_path(path_str(dir), None::<&str>).map_err(es)?;
    Ok(Value::Null)
}

/// Opens the data folder in the file manager.
#[tauri::command]
pub async fn open_data(app: AppHandle) -> CmdResult {
    run(app, |app| open_path(app, &st(app).dir.clone())).await
}

/// Download pages of tools that are not installed. Only https links from Crewroom's own list.
#[tauri::command]
pub async fn open_site(app: AppHandle, url: String) -> CmdResult {
    run(app, move |app| {
        if LAUNCHERS.iter().any(|l| l.site == Some(url.as_str())) && url.starts_with("https://") {
            app.opener().open_url(url, None::<&str>).map_err(es)?;
        }
        Ok(Value::Null)
    })
    .await
}

/// Opens a web link the person clicked in a conversation or a terminal, in their own browser. Only
/// http and https, and never an address that carries a user name or password.
#[tauri::command]
pub async fn open_link(app: AppHandle, url: String) -> CmdResult {
    run(app, move |app| {
        let u = tauri::Url::parse(url.trim()).map_err(|_| "not-a-link".to_string())?;
        if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() || !u.username().is_empty() || u.password().is_some() {
            return Err("not-a-link".into());
        }
        app.opener().open_url(u.as_str(), None::<&str>).map_err(es)?;
        Ok(Value::Null)
    })
    .await
}

/// The PIN the phone asks for before anything is allowed or started from it.
#[tauri::command]
pub async fn remote_set_pin(app: AppHandle, pin: String) -> CmdResult {
    run(app, move |app| {
        let remote = app.state::<crate::remote::Remote>();
        remote.set_pin(&pin)?;
        Ok(remote.view())
    })
    .await
}

/// Phone access as the settings page shows it.
#[tauri::command]
pub async fn remote_get(app: AppHandle) -> CmdResult {
    run(app, |app| Ok(app.state::<crate::remote::Remote>().view())).await
}

#[tauri::command]
pub async fn remote_set(app: AppHandle, patch: Value) -> CmdResult {
    run(app, move |app| {
        let remote = app.state::<crate::remote::Remote>();
        remote.configure(app, &patch)?;
        Ok(remote.view())
    })
    .await
}

/// A one-time code and QR code for adding a phone.
#[tauri::command]
pub async fn remote_pair(app: AppHandle) -> CmdResult {
    run(app, |app| app.state::<crate::remote::Remote>().pairing()).await
}

#[tauri::command]
pub async fn remote_revoke(app: AppHandle, id: String) -> CmdResult {
    run(app, move |app| {
        let remote = app.state::<crate::remote::Remote>();
        remote.revoke(&id)?;
        Ok(remote.view())
    })
    .await
}

/// Opens the Tailscale page that setting up phone access is waiting on.
#[tauri::command]
pub async fn remote_open(app: AppHandle) -> CmdResult {
    run(app, |app| {
        if let Some(url) = app.state::<crate::remote::Remote>().setup_link() {
            app.opener().open_url(url, None::<&str>).map_err(es)?;
        }
        Ok(Value::Null)
    })
    .await
}

/// Writes the Markdown archive now, then opens it.
#[tauri::command]
pub async fn open_archive(app: AppHandle) -> CmdResult {
    run(app, |app| {
        archive_forced_wait(app);
        let dir = crewroom_core::archive::archive_dir(&crew_dir(app));
        open_path(app, &dir)
    })
    .await
}

/// Percent-encodes a path for an `obsidian://` link.
fn uri_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.replace('\\', "/").bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Opens the notes folder in Obsidian. When Obsidian is missing, or does not know this folder as a
/// vault yet, the folder opens in the file manager instead.
#[tauri::command]
pub async fn open_obsidian(app: AppHandle) -> CmdResult {
    run(app, |app| {
        archive_forced_wait(app);
        let dir = crewroom_core::archive::archive_dir(&crew_dir(app));
        std::fs::create_dir_all(&dir).map_err(es)?;
        let url = format!("obsidian://open?path={}", uri_encode(&path_str(&dir)));
        if app.opener().open_url(url, None::<&str>).is_err() {
            return open_path(app, &dir);
        }
        Ok(json!({"opened": "obsidian"}))
    })
    .await
}


/// Test aid: lets a CREWROOM_SCRIPT write what it saw to <data dir>/script.log. Does nothing without that variable.
#[tauri::command]
pub async fn debug_log(app: AppHandle, text: String) -> CmdResult {
    if std::env::var_os("CREWROOM_SCRIPT").is_some() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(st(&app).dir.join("script.log")) {
            let _ = writeln!(f, "{text}");
        }
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crewroom_core::readers::common::empty_session;
    use crewroom_core::staff::crew::{empty_crew, session_ref};

    fn sess(id: &str, cwd: &str) -> Session {
        let mut s = empty_session(id, ToolId::Codex, Path::new("f"));
        s.cwd = Some(cwd.into());
        s.workspace_roots = vec![cwd.into()];
        s.title = Some("Title".into());
        s.user_messages = 3;
        s.prompts = vec!["first".into(), "second".into(), "third".into()];
        s.recent_prompts = Some(vec!["first".into(), "a".into(), "b".into(), "c".into(), "d".into()]);
        s.last_reply = Some(format!("{}END C:\\Users\\me\\x", "x".repeat(500)));
        s.started_at = Some("2026-11-01T10:00:00.000Z".into());
        s
    }

    #[test]
    fn peek_describes_a_conversation_and_suggests_members_of_the_same_folder() {
        let all = vec![sess("a", "C:\\work\\proj"), sess("b", "C:\\work\\proj")];
        let mut crew = empty_crew(None);
        let mut m = crate::state::tests_member("ada");
        m.sessions = vec![session_ref(&all[1])];
        crew.members.push(m);
        let v = peek(&crew, &all, "codex:a", "C:\\Users\\me");
        assert_eq!(v["title"], "Title");
        assert_eq!(v["folder"], "proj");
        assert_eq!(v["first"], "first");
        assert_eq!(v["recent"], json!(["b", "c", "d"]));
        assert_eq!(v["suggest"], json!(["ada"]));
        let reply = v["reply"].as_str().unwrap();
        assert!(reply.starts_with('\u{2026}'));
        assert!(reply.contains("END ~"));
        assert!(!reply.contains("Users"));
        assert_eq!(peek(&crew, &all, "codex:zzz", "h"), Value::Null);
    }

    #[test]
    fn desk_lists_typed_conversations_newest_first_with_their_owner_and_without_deleted_ones() {
        let mut a = sess("a", "C:\\work\\proj");
        a.modified_at = Some("2026-11-02T00:00:00Z".into());
        a.models = [("small".to_string(), 1), ("big".to_string(), 4)].into_iter().collect();
        a.tokens = Some(1200);
        let mut b = sess("b", "C:\\work\\proj");
        b.modified_at = Some("2026-11-03T00:00:00Z".into());
        b.title = None;
        let mut hidden = sess("h", "C:\\x");
        hidden.modified_at = Some("2026-11-04T00:00:00Z".into());
        let mut silent = sess("s", "C:\\x");
        silent.user_messages = 0;
        let mut crew = empty_crew(None);
        let mut m = crate::state::tests_member("ada");
        m.sessions = vec![session_ref(&a)];
        crew.members.push(m);
        let all = [a.clone(), b, hidden, silent];
        let crew = hide_session(&crew, "codex:h", &all, None).unwrap();
        let v = desk_rows(&crew, &all, &[], 0.0, &Default::default());
        let rows = v.as_array().unwrap();
        assert_eq!(rows.iter().map(|r| r["key"].as_str().unwrap()).collect::<Vec<_>>(), vec!["codex:b", "codex:a"]);
        assert_eq!(rows[0]["memberId"], Value::Null);
        assert_eq!(rows[0]["title"], "first");
        assert_eq!(rows[1]["memberId"], "ada");
        assert_eq!(rows[1]["folder"], "proj");
        assert_eq!(rows[1]["models"], json!(["big", "small"]));
        assert_eq!(rows[1]["tokens"], 1200);
        assert_eq!(rows[1]["stamp"], desk_stamp(&a));
    }

    #[test]
    fn a_conversation_that_went_quiet_stays_recent_for_a_day_or_until_it_is_dealt_with() {
        let mut a = sess("a", "C:\\x");
        a.modified_at = Some("2026-11-02T10:00:00Z".into());
        a.last_reply_at = Some("2026-11-02T10:00:00Z".into());
        let mut crew = empty_crew(None);
        let mut m = crate::state::tests_member("ada");
        m.sessions = vec![session_ref(&a)];
        crew.members.push(m);
        let all = [a];
        let at = |iso: &str| crewroom_core::office::parse_ms(iso);
        let row = |now: &str, seen: &[(&str, &str)]| {
            let seen = seen.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            desk_rows(&crew, &all, &[], at(now), &seen)[0].clone()
        };
        // Two hours on it asks for nothing any more, but it is still among the recent ones.
        let r = row("2026-11-02T12:00:00Z", &[]);
        assert_eq!((r["state"].as_str(), r["recent"].as_bool()), (Some("off"), Some(true)));
        // Dealt with: by itself, or through its member.
        assert_eq!(row("2026-11-02T12:00:00Z", &[("codex:a", "2026-11-02T11:00:00Z")])["recent"], false);
        assert_eq!(row("2026-11-02T12:00:00Z", &[("ada", "2026-11-02T11:00:00Z")])["recent"], false);
        // A mark from before its last answer does not count.
        assert_eq!(row("2026-11-02T12:00:00Z", &[("codex:a", "2026-11-02T09:00:00Z")])["recent"], true);
        // After a day it is an ordinary conversation again.
        assert_eq!(row("2026-11-03T11:00:00Z", &[])["recent"], false);
    }

    #[test]
    fn a_conversation_open_in_a_running_process_counts_as_open_elsewhere() {
        let s = sess("a", "C:\\x");
        let live = |id: &str, alive: bool| crewroom_core::LiveSession { tool: ToolId::Codex, session_id: id.into(), pid: 1, process_alive: alive, status: None, origin: None, name: None, cwd: None, updated_at: None, tool_version: None };
        assert!(open_elsewhere(&s, &[live("a", true)]));
        assert!(!open_elsewhere(&s, &[live("a", false), live("b", true)]));
    }

    #[test]
    fn only_picture_files_count_as_pictures() {
        assert_eq!(picture_kind(Path::new("C:/x/Shot.PNG")), Some("image/png"));
        assert_eq!(picture_kind(Path::new("/x/a.jpeg")), Some("image/jpeg"));
        assert_eq!(picture_kind(Path::new("/x/id_rsa")), None);
        assert_eq!(picture_kind(Path::new("/x/notes.txt")), None);
    }

    #[test]
    fn desk_keeps_the_latest_messages_unless_asked_for_all() {
        let turns: Vec<usize> = (0..DESK_TAIL + 5).collect();
        let (from, kept) = desk_tail(&turns, false, None);
        assert_eq!((from, kept.len(), kept[0]), (5, DESK_TAIL, 5));
        assert_eq!(desk_tail(&turns, true, None).0, 0);
        assert_eq!(desk_tail(&turns[..3], false, None), (0, vec![0, 1, 2]));
        assert_eq!(desk_tail(&turns, false, Some(40)).1.len(), 40, "the desk asks for the latest few first");
        assert_eq!(desk_tail(&turns, false, Some(0)).1.len(), 1);
    }

    #[test]
    fn latest_session_prefers_the_newest_and_explains_a_missing_one() {
        let mut a = sess("a", "C:\\x");
        a.modified_at = Some("2026-11-02T00:00:00Z".into());
        let mut b = sess("b", "C:\\x");
        b.modified_at = Some("2026-11-03T00:00:00Z".into());
        let mut crew = empty_crew(None);
        let mut m = crate::state::tests_member("ada");
        m.sessions = vec![session_ref(&a), session_ref(&b)];
        crew.members.push(m);
        let last = Last { sessions: vec![a.clone(), b.clone()], live: vec![] };
        assert_eq!(latest_session(&crew, Some(&last), "ada").unwrap().id, "b");
        assert_eq!(latest_session(&crew, None, "ada").unwrap_err(), "gone");
        assert_eq!(latest_session(&crew, Some(&last), "nobody").unwrap_err(), "Unknown crew member.");
    }
}
