//! Crewroom's shared memory, offered to AI tools over MCP. A conversation asks which crew member it
//! belongs to and reads that member's other conversations, in any tool, and those of the member's room.
//! Another room is closed: looking there is a visit, and the visit log is the only thing written here.
//! Nothing else writes to Crewroom or to the tools.
use crate::archive::{archive_dir, fold_text, tool_name, IndexEntry};
use crate::paths::home_dir;
use crate::rooms::{can_reach, closed_rooms, mates, reach, room_of, Room, Visit};
use crate::staff::crew::{hidden_sessions, now_iso, ref_key, Crew, CrewMember};
use crate::store::load_crew;
use anyhow::{anyhow, Result};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const SERVER_NAME: &str = "crewroom";
pub const SERVER_VERSION: &str = "0.3.0";
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";
/// How an AI tool should use Crewroom. Sent to every tool when the server starts, and written into the
/// person's own instruction file (CLAUDE.md, AGENTS.md) when they connect, so it holds in every tool.
pub const RULES: &str = "Crewroom keeps the person's AI conversations from all their tools, grouped by job (a crew member). Members who share their work sit in a room.
- Before your first answer or action in a conversation, call crew_context. It says which job this conversation belongs to, that job's rules and its recent conversations. Answer from that scope. If a \"Crewroom context\" block was already given to you at the start, you have it: do not call crew_context again.
- Stay in that scope. Do not volunteer unrelated things from other jobs, other tools or the person's global memory (other projects, accounts, unrelated agents). Do not mention connected apps, their sign-in state or the tools you have unless the person asks.
- Look into other conversations only when needed: when the person refers to earlier work, another chat or a decision made before, or when a room mate's earlier work would help with the task at hand, use crew_search (this job and its room by default; everyone only when they mean another job or this one has nothing), then crew_read. Do not load other conversations without such a reason.
- Another room is closed. When the task needs something from one, call crew_visit: it looks there for you and the person sees the visit. Go only for what the task needs, and say in your answer which room you went to and what you took from it.
- When you use something from another conversation, say which one in a few words.
- Global memory may be used quietly when it helps, but never list or show it unprompted. If you save something to memory, tell the person in one line, and keep facts that belong to one job with that job, not in global memory.";

pub const INSTRUCTIONS: &str = RULES;

#[derive(Debug, Clone)]
pub struct Caller {
    /// Process that started this server (the AI tool), to find a Claude Code session.
    pub ppid: u32,
    /// Folder the tool runs in.
    pub cwd: String,
    /// The conversation's own session id, when the caller knows it (a start-up hook is told it).
    pub session: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Ctx {
    pub data_dir: PathBuf,
    pub home: Option<PathBuf>,
}

type Index = BTreeMap<String, IndexEntry>;

fn load_index(ctx: &Ctx) -> Index {
    let Ok(text) = fs::read_to_string(archive_dir(&ctx.data_dir).join("index.json")) else { return Index::new() };
    let Ok(v) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { return Index::new() };
    let mut out = Index::new();
    if let Some(map) = v.get("sessions").and_then(Value::as_object) {
        for (k, e) in map {
            if let Ok(entry) = serde_json::from_value::<IndexEntry>(e.clone()) {
                out.insert(k.clone(), entry);
            }
        }
    }
    out
}

/// The Claude Code session this server was started for and the folder it was opened in, from the
/// tool's per-process file. The server's own working folder is not always the project's, this one is.
fn claude_session_file(ppid: u32, home: &Path) -> Option<(String, Option<String>)> {
    let file = home.join(".claude").join("sessions").join(format!("{ppid}.json"));
    let text = fs::read_to_string(file).ok()?;
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let id = v.get("sessionId").and_then(Value::as_str)?.to_string();
    Some((id, v.get("cwd").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_string)))
}

fn claude_session(ppid: u32, home: &Path) -> Option<String> {
    claude_session_file(ppid, home).map(|s| s.0)
}

fn norm(s: &str) -> String {
    fold_text(s)
}

fn basename(p: &str) -> &str {
    p.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or("")
}

pub struct Detected<'a> {
    pub member: Option<&'a CrewMember>,
    pub how: String,
}

/// Works out which member the calling conversation belongs to: its own session first, then its project folder.
pub fn detect_member<'a>(crew: &'a Crew, caller: &Caller, home: Option<&Path>) -> Detected<'a> {
    let home_buf;
    let home = match home {
        Some(h) => h,
        None => {
            home_buf = home_dir();
            &home_buf
        }
    };
    let file = claude_session_file(caller.ppid, home);
    let sid = caller.session.clone().or_else(|| file.as_ref().map(|f| f.0.clone()));
    if let Some(sid) = sid {
        if let Some(m) = crew.members.iter().find(|m| m.sessions.iter().any(|r| r.tool.as_str() == "claude-code" && r.id == sid)) {
            return Detected { member: Some(m), how: "this conversation is one of theirs".into() };
        }
    }
    // A conversation Crewroom has not seen yet is placed by the project folder it was opened in: the one the
    // tool recorded for it, then the caller's own. The caller's folder alone can be wrong for a tool's helper.
    let mut folders: Vec<&str> = vec![];
    if caller.session.is_none() {
        folders.extend(file.as_ref().and_then(|f| f.1.as_deref()));
    }
    folders.push(&caller.cwd);
    // A folder the person assigned to a member beats any guess from conversations.
    for cwd in &folders {
        if let Some(m) = crate::staff::crew::work_folder_owner(crew, cwd) {
            return Detected { member: Some(m), how: format!("the \"{}\" folder is assigned to them", basename(cwd)) };
        }
    }
    for cwd in folders {
        let base = basename(cwd);
        let folder = norm(base);
        let mut counts: Vec<(&CrewMember, usize)> = crew
            .members
            .iter()
            .map(|m| (m, m.sessions.iter().filter(|r| r.folder.as_deref().map(|f| !f.is_empty() && norm(f) == folder).unwrap_or(false)).count()))
            .filter(|(_, n)| *n > 0)
            .collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1));
        if let Some((m, _)) = counts.first() {
            return Detected { member: Some(m), how: format!("they work in the \"{base}\" folder") };
        }
    }
    Detected { member: None, how: "unknown".into() }
}

fn find_member<'a>(crew: &'a Crew, name: Option<&str>) -> Option<&'a CrewMember> {
    let name = name.filter(|n| !n.is_empty())?;
    let n = norm(name);
    crew.members
        .iter()
        .find(|m| norm(&m.id) == n || norm(&m.name) == n)
        .or_else(|| crew.members.iter().find(|m| norm(&m.name).contains(&n) || norm(&m.role).contains(&n)))
}

fn date10(s: Option<&str>) -> String {
    s.unwrap_or("").chars().take(10).collect()
}

fn list_conversations(m: &CrewMember, index: &Index, hidden: &HashSet<String>) -> Vec<String> {
    let mut sessions: Vec<_> = m.sessions.iter().filter(|r| !hidden.contains(&ref_key(r))).collect();
    sessions.sort_by(|a, b| b.started_at.as_deref().unwrap_or("").cmp(a.started_at.as_deref().unwrap_or("")));
    sessions
        .into_iter()
        .map(|r| {
            let key = ref_key(r);
            let e = index.get(&key);
            let label = r.label.as_deref().or(r.title.as_deref()).or(e.and_then(|e| e.title.as_deref())).unwrap_or("(untitled)");
            format!(
                "- [{key}] {} \u{b7} {} \u{b7} {label}{}",
                date10(r.started_at.as_deref()),
                tool_name(r.tool.as_str()),
                if e.is_some() { "" } else { " (not archived yet)" }
            )
        })
        .collect()
}

fn member_brief(m: &CrewMember) -> Vec<String> {
    let mut out = vec![format!("# {} \u{b7} {}", m.name, m.role), String::new(), m.summary.clone()];
    if let Some(p) = &m.profile {
        out.push(String::new());
        out.push("## Rules (approved by the person)".into());
        out.extend(p.rules.iter().map(|r| format!("- {r}")));
        out.push(String::new());
        out.push("## Where the work stands".into());
        out.push(p.notes.clone());
    }
    out
}

/// What the member's other conversations did in the last three days, newest first, so this one
/// does not start blind to a change made elsewhere. The conversation asking is left out.
fn recent_activity(m: &CrewMember, index: &Index, hidden: &HashSet<String>, own_session: Option<&str>, now_ms: f64) -> Vec<String> {
    let since = now_ms - 3.0 * 86_400_000.0;
    let mut rows: Vec<(&str, String)> = vec![];
    for r in m.sessions.iter().filter(|r| !hidden.contains(&ref_key(r)) && Some(r.id.as_str()) != own_session) {
        let key = ref_key(r);
        let Some(e) = index.get(&key) else { continue };
        let Some(at) = e.modified.as_deref().filter(|a| crate::office::parse_ms(a) >= since) else { continue };
        let label = r.label.as_deref().or(r.title.as_deref()).or(e.title.as_deref()).unwrap_or("(untitled)");
        let asked = e.last_prompt.as_deref().filter(|p| !p.is_empty()).map(|p| format!(" \u{b7} last asked: \"{p}\"")).unwrap_or_default();
        let did = e.actions.filter(|n| *n > 0).map(|n| format!(" \u{b7} {n} tool actions")).unwrap_or_default();
        rows.push((at, format!("- {} UTC \u{b7} {} \u{b7} {label}{asked}{did} [{key}]", at.chars().take(16).collect::<String>().replace('T', " "), tool_name(r.tool.as_str()))));
    }
    rows.sort_by(|a, b| b.0.cmp(a.0));
    rows.into_iter().take(6).map(|(_, l)| l).collect()
}

pub fn crew_context(ctx: &Ctx, caller: &Caller, member: Option<&str>) -> Result<String> {
    let crew = load_crew(&ctx.data_dir)?;
    if crew.members.is_empty() {
        return Ok("Crewroom has no crew yet. Open the Crewroom app and finish the welcome steps first.".into());
    }
    let me = detect_member(&crew, caller, ctx.home.as_deref());
    let found = match find_member(&crew, member) {
        Some(m) => {
            // Naming a member does not open their room: only a conversation Crewroom itself placed there is inside.
            if let Some(room) = room_of(&crew, m).filter(|_| !can_reach(&crew, me.member, m)) {
                return Ok(format!("{} If this conversation is {}'s own, the person can assign its folder to them in Crewroom.", closed_text(m, room), m.name));
            }
            Detected { member: Some(m), how: "you asked for them".into() }
        }
        None => me,
    };
    let Some(m) = found.member else {
        let mut lines = vec![
            "Crewroom could not tell which crew member this conversation belongs to.".to_string(),
            "Call crew_context again with `member` set to one of these:".to_string(),
        ];
        lines.extend(crew.members.iter().map(|m| format!("- {} ({})", m.name, m.role)));
        return Ok(lines.join("\n"));
    };
    let index = load_index(ctx);
    let hidden = hidden_sessions(&crew);
    let mut lines = vec![format!("This conversation belongs to {} ({}).", m.name, found.how), String::new()];
    lines.extend(member_brief(m));
    if let Some(notes) = crate::archive::read_member_notes(&ctx.data_dir, &m.id) {
        lines.push(String::new());
        lines.push("## Notes the person keeps for this job (decisions and conventions)".into());
        lines.push(notes);
    }
    if let Some(room) = room_of(&crew, m) {
        lines.push(String::new());
        lines.push(format!("## Their room \u{b7} {}", room.name));
        let others: Vec<&CrewMember> = mates(&crew, &room.id).into_iter().filter(|x| x.id != m.id).collect();
        if others.is_empty() {
            lines.push(format!("{} is alone in this room for now.", m.name));
        } else {
            lines.push(format!("{} shares this room, and everything in it, with:", m.name));
            lines.extend(others.iter().map(|x| format!("- {} \u{b7} {} \u{b7} {} conversations: {}", x.name, x.role, x.sessions.len(), x.summary)));
            lines.push("crew_search covers the whole room. Reach for a room mate's work when the task calls for it, not before.".into());
        }
        if let Some(notes) = crate::archive::read_room_notes(&ctx.data_dir, &room.id) {
            lines.push(String::new());
            lines.push("### Room notes (kept by the person for everyone in this room)".into());
            lines.push(notes);
        }
    }
    let own = own_session(ctx, caller);
    let recent = recent_activity(m, &index, &hidden, own.as_deref(), chrono::Utc::now().timestamp_millis() as f64);
    if !recent.is_empty() {
        lines.push(String::new());
        lines.push("## Just happened in their other conversations (last 3 days)".into());
        lines.push("Check this before changing something: another conversation may already have.".into());
        lines.extend(recent);
    }
    lines.push(String::new());
    lines.push(format!("## Their other conversations, newest first ({})", m.sessions.len()));
    lines.push("Use crew_search to find something in them and crew_read with an id in [brackets] to read one.".into());
    lines.extend(list_conversations(m, &index, &hidden));
    let closed = closed_rooms(&crew, Some(m));
    if !closed.is_empty() {
        lines.push(String::new());
        lines.push("## Other rooms (closed)".into());
        lines.extend(closed.iter().map(|r| room_line(&crew, r)));
        lines.push("Their work is not in crew_search. When the task needs something from one, crew_visit looks there; the person sees every visit.".into());
    }
    Ok(lines.join("\n"))
}

/// The conversation that is asking, when the tool tells.
fn own_session(ctx: &Ctx, caller: &Caller) -> Option<String> {
    let home = ctx.home.clone().unwrap_or_else(home_dir);
    caller.session.clone().or_else(|| claude_session(caller.ppid, &home))
}

fn room_line(crew: &Crew, room: &Room) -> String {
    let who: Vec<String> = mates(crew, &room.id).into_iter().map(|m| format!("{} ({})", m.name, m.role)).collect();
    format!("- {}: {}", room.name, if who.is_empty() { "empty".to_string() } else { who.join(", ") })
}

/// What a conversation is told when it reaches for a member behind a closed door.
fn closed_text(target: &CrewMember, room: &Room) -> String {
    format!(
        "{} works in the room \"{}\", which is closed to this conversation. To look something up there, call crew_visit with room \"{}\" and what you are looking for; the person sees the visit.",
        target.name, room.name, room.name
    )
}

/// One line naming the rooms a search did not look into, or nothing when there are none.
fn closed_note(crew: &Crew, who: Option<&CrewMember>) -> String {
    let closed = closed_rooms(crew, who);
    if closed.is_empty() {
        return String::new();
    }
    format!("\n\nNot searched, closed rooms: {}. crew_visit looks there.", closed.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", "))
}

/// What a tool's start-up hook puts in front of a new conversation: the same context `crew_context` gives,
/// without waiting for the model to ask. Empty (so the hook adds nothing) when there is no crew yet or the
/// conversation cannot be placed; the model's own `crew_context` call then asks which job it is.
pub fn hook_context(ctx: &Ctx, session: Option<&str>, cwd: &str) -> String {
    let caller = Caller { ppid: 0, cwd: cwd.to_string(), session: session.filter(|s| !s.is_empty()).map(str::to_string) };
    let Ok(body) = crew_context(ctx, &caller, None) else { return String::new() };
    if body.starts_with("Crewroom has no crew yet") || body.starts_with("Crewroom could not tell") {
        return String::new();
    }
    format!("Crewroom context for this conversation, provided automatically at its start (do not call crew_context again; use crew_search and crew_read only when the person points at earlier work):\n\n{body}")
}

/// What a tool's start-up hook tells the helper: the conversation's session id and its project folder. Tools
/// name these differently (`session_id`, `sessionId`, `conversationId`; `cwd`, `workspacePaths`).
pub fn hook_input(input: &Value) -> (Option<String>, Option<String>) {
    let s = |k: &str| input.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
    let session = s("session_id").or_else(|| s("sessionId")).or_else(|| s("conversationId"));
    let cwd = s("cwd").or_else(|| input.get("workspacePaths").and_then(Value::as_array).and_then(|a| a.iter().find_map(|p| p.as_str())).filter(|p| !p.is_empty()).map(str::to_string));
    (session, cwd)
}

/// The text a hook prints so the tool adds `text` to the conversation, in the form that tool reads:
/// `claude` (Claude Code and Codex), `flat` (Copilot CLI), `antigravity`, or `plain` (stdout as it is).
pub fn hook_output(format: &str, text: &str) -> String {
    match format {
        "flat" => json!({ "additionalContext": text }).to_string(),
        "antigravity" => json!({ "injectSteps": [{ "systemMessage": { "systemMessage": text } }] }).to_string(),
        "plain" => text.to_string(),
        _ => json!({ "hookSpecificOutput": { "hookEventName": "SessionStart", "additionalContext": text } }).to_string(),
    }
}

fn member_line(m: &CrewMember) -> String {
    format!("- {} \u{b7} {}{} \u{b7} {} conversations\n  {}", m.name, m.role, if m.profile.is_some() { " \u{b7} staff" } else { "" }, m.sessions.len(), m.summary)
}

pub fn crew_members(ctx: &Ctx, caller: &Caller) -> Result<String> {
    let crew = load_crew(&ctx.data_dir)?;
    if crew.members.is_empty() {
        return Ok("Crewroom has no crew yet.".into());
    }
    if crew.rooms.is_empty() {
        return Ok(crew.members.iter().map(member_line).collect::<Vec<_>>().join("\n"));
    }
    let mine = detect_member(&crew, caller, ctx.home.as_deref()).member.and_then(|m| room_of(&crew, m)).map(|r| r.id.clone());
    let mut out: Vec<String> = vec![];
    for room in &crew.rooms {
        let door = if mine.as_deref() == Some(room.id.as_str()) { "this conversation's room" } else { "closed: crew_visit" };
        out.push(format!("## Room \u{b7} {} ({door})", room.name));
        out.extend(mates(&crew, &room.id).into_iter().map(member_line));
    }
    let open = crate::rooms::common(&crew);
    if !open.is_empty() {
        out.push("## Common area (open to everyone)".into());
        out.extend(open.into_iter().map(member_line));
    }
    Ok(out.join("\n"))
}

fn terms(q: &str) -> Vec<String> {
    norm(q).split_whitespace().filter(|w| w.chars().count() > 1).map(str::to_string).collect()
}

fn char_slice(s: &str, from: usize, len: usize) -> String {
    s.chars().skip(from).take(len).collect()
}

struct Hit {
    score: usize,
    key: String,
    text: String,
}

/// The best passages for `words` in these members' archived conversations, best first.
fn search_members(ctx: &Ctx, scope: &[&CrewMember], index: &Index, hidden: &HashSet<String>, words: &[String]) -> Vec<Hit> {
    let mut hits: Vec<Hit> = vec![];
    for m in scope {
        for r in &m.sessions {
            let key = ref_key(r);
            let Some(e) = index.get(&key) else { continue };
            if hidden.contains(&key) {
                continue;
            }
            let Ok(body) = fs::read_to_string(archive_dir(&ctx.data_dir).join(&e.file)) else { continue };
            let low = norm(&body);
            let score = words.iter().filter(|w| low.contains(w.as_str())).count();
            if score == 0 {
                continue;
            }
            // Show the passage where the most words meet.
            let first = words.iter().find(|w| low.contains(w.as_str())).unwrap();
            let pos = low.find(first.as_str()).map(|b| low[..b].chars().count()).unwrap_or(0);
            let at = pos.saturating_sub(200);
            let snippet = char_slice(&body, at, 600).split_whitespace().collect::<Vec<_>>().join(" ");
            let text = format!("## [{key}] {} \u{b7} {} \u{b7} {}\n\u{2026}{snippet}\u{2026}", date10(r.started_at.as_deref()), m.name, r.label.as_deref().or(r.title.as_deref()).unwrap_or(""));
            hits.push(Hit { score, key, text });
        }
    }
    hits.sort_by(|a, b| b.score.cmp(&a.score));
    hits.truncate(8);
    hits
}

pub fn crew_search(ctx: &Ctx, caller: &Caller, query: &str, member: Option<&str>, everyone: bool) -> Result<String> {
    let crew = load_crew(&ctx.data_dir)?;
    let index = load_index(ctx);
    let hidden = hidden_sessions(&crew);
    let me = detect_member(&crew, caller, ctx.home.as_deref()).member;
    // Without a visit a conversation reaches its own room and the common area, never another room.
    let scope: Vec<&CrewMember> = if everyone {
        reach(&crew, me)
    } else if let Some(m) = find_member(&crew, member) {
        if let Some(room) = room_of(&crew, m).filter(|_| !can_reach(&crew, me, m)) {
            return Ok(closed_text(m, room));
        }
        vec![m]
    } else {
        match me {
            Some(m) => room_of(&crew, m).map(|r| mates(&crew, &r.id)).unwrap_or_else(|| vec![m]),
            None => vec![],
        }
    };
    if scope.is_empty() {
        return Ok(format!("Crewroom could not tell whose conversations to search. Pass `member`, or set `everyone` to true.{}", closed_note(&crew, me)));
    }
    let words = terms(query);
    if words.is_empty() {
        return Ok("Give a few words to search for.".into());
    }
    let hits = search_members(ctx, &scope, &index, &hidden, &words);
    let note = closed_note(&crew, me);
    if hits.is_empty() {
        return Ok(format!("Nothing found for \"{query}\".{note}"));
    }
    Ok(format!("{}{note}", hits.into_iter().map(|h| h.text).collect::<Vec<_>>().join("\n\n")))
}

fn bare_id(id: &str) -> &str {
    let clean = id.trim();
    let clean = clean.strip_prefix('[').unwrap_or(clean);
    clean.strip_suffix(']').unwrap_or(clean)
}

/// An archived conversation's text, cut to `max_chars` from the asked end.
fn read_archived(ctx: &Ctx, index: &Index, key: &str, from: Option<&str>, max_chars: Option<f64>) -> Result<String> {
    let body = fs::read_to_string(archive_dir(&ctx.data_dir).join(&index[key].file))?;
    let max = max_chars.unwrap_or(16_000.0).max(2_000.0).min(60_000.0) as usize;
    let total = body.chars().count();
    if total <= max {
        return Ok(body);
    }
    if from == Some("start") {
        Ok(format!("{}\n\n[\u{2026} cut; ask with from: \"end\" for the latest part]", char_slice(&body, 0, max)))
    } else {
        Ok(format!("[\u{2026} earlier part cut; ask with from: \"start\" for the beginning]\n\n{}", char_slice(&body, total - max, max)))
    }
}

pub fn crew_read(ctx: &Ctx, caller: &Caller, id: &str, from: Option<&str>, max_chars: Option<f64>) -> Result<String> {
    let crew = load_crew(&ctx.data_dir)?;
    let index = load_index(ctx);
    let hidden = hidden_sessions(&crew);
    let clean = bare_id(id);
    let nid = norm(clean);
    let key = if index.contains_key(clean) {
        Some(clean.to_string())
    } else {
        index.iter().find(|(k, e)| k.ends_with(&format!(":{clean}")) || norm(e.title.as_deref().unwrap_or("")).contains(&nid)).map(|(k, _)| k.clone())
    };
    let Some(key) = key.filter(|k| !hidden.contains(k)) else {
        return Ok(format!("No archived conversation matches \"{id}\". Use crew_context to list ids."));
    };
    let me = detect_member(&crew, caller, ctx.home.as_deref()).member;
    if let Some(owner) = crew.members.iter().find(|m| m.sessions.iter().any(|r| ref_key(r) == key)) {
        if let Some(room) = room_of(&crew, owner).filter(|_| !can_reach(&crew, me, owner)) {
            return Ok(format!("{} To read this one, pass `read` \"{key}\" to crew_visit.", closed_text(owner, room)));
        }
    }
    read_archived(ctx, &index, &key, from, max_chars)
}

pub struct VisitAsk<'a> {
    /// A room's name, or the name of someone who works in it.
    pub room: &'a str,
    pub query: Option<&'a str>,
    /// A conversation in that room to read in full.
    pub read: Option<&'a str>,
    pub why: Option<&'a str>,
    pub from: Option<&'a str>,
    pub max_chars: Option<f64>,
}

/// Looks something up in a closed room and writes the visit down, so the person sees who went where
/// and what they were handed. A visit that cannot be written down does not take place.
pub fn crew_visit(ctx: &Ctx, caller: &Caller, ask: &VisitAsk) -> Result<String> {
    let crew = load_crew(&ctx.data_dir)?;
    if crew.rooms.is_empty() {
        return Ok("There are no rooms: everyone is in the common area, and crew_search with `everyone` reaches them all.".into());
    }
    let listing = || crew.rooms.iter().map(|r| room_line(&crew, r)).collect::<Vec<_>>().join("\n");
    let n = norm(ask.room);
    if n.is_empty() {
        return Ok(format!("Say which room to visit:\n{}", listing()));
    }
    let named = find_member(&crew, Some(ask.room));
    let target = crew.rooms.iter().find(|r| norm(&r.id) == n || norm(&r.name) == n).or_else(|| named.and_then(|m| room_of(&crew, m))).or_else(|| crew.rooms.iter().find(|r| norm(&r.name).contains(&n)));
    let Some(target) = target else {
        if let Some(m) = named {
            return Ok(format!("{} is in the common area, which is open: use crew_search with member \"{}\".", m.name, m.name));
        }
        return Ok(format!("No room is called \"{}\". The rooms:\n{}", ask.room, listing()));
    };
    let me = detect_member(&crew, caller, ctx.home.as_deref()).member;
    let mine = me.and_then(|m| room_of(&crew, m));
    if mine.map_or(false, |r| r.id == target.id) {
        return Ok(format!("\"{}\" is this conversation's own room: crew_search already covers it.", target.name));
    }
    let index = load_index(ctx);
    let hidden = hidden_sessions(&crew);
    let hosts = mates(&crew, &target.id);
    let words = terms(ask.query.unwrap_or(""));
    let want = ask.read.map(bare_id).filter(|r| !r.is_empty());
    let mut visit = Visit {
        at: now_iso(),
        from: me.map(|m| m.id.clone()),
        from_room: mine.map(|r| r.id.clone()),
        room: target.id.clone(),
        session: own_session(ctx, caller).and_then(|sid| crew.members.iter().flat_map(|m| m.sessions.iter()).find(|r| r.id == sid).map(ref_key)),
        query: None,
        read: None,
        found: vec![],
        notes: false,
        why: ask.why.and_then(crate::rooms::tidy),
    };
    let body = if let Some(want) = want {
        let key = hosts.iter().flat_map(|m| m.sessions.iter()).map(ref_key).find(|k| (k == want || k.ends_with(&format!(":{want}"))) && !hidden.contains(k) && index.contains_key(k));
        let Some(key) = key else {
            return Ok(format!("No conversation \"{want}\" in the room \"{}\". Visit with `query` first to find one.", target.name));
        };
        let text = read_archived(ctx, &index, &key, ask.from, ask.max_chars)?;
        visit.read = Some(key);
        text
    } else if !words.is_empty() {
        let hits = search_members(ctx, &hosts, &index, &hidden, &words);
        let mut parts: Vec<String> = vec![];
        // The room's notes are handed over when they speak of what the visitor is after.
        if let Some(notes) = crate::archive::read_room_notes(&ctx.data_dir, &target.id).filter(|t| words.iter().any(|w| norm(t).contains(w.as_str()))) {
            visit.notes = true;
            parts.push(format!("## Room notes of {}\n{notes}", target.name));
        }
        visit.query = ask.query.and_then(crate::rooms::tidy);
        visit.found = hits.iter().map(|h| h.key.clone()).collect();
        parts.extend(hits.into_iter().map(|h| h.text));
        if parts.is_empty() {
            format!("Nothing found for \"{}\" in this room.", ask.query.unwrap_or(""))
        } else {
            format!("{}\n\nTo read one of these in full, visit again with `read` set to its id.", parts.join("\n\n"))
        }
    } else {
        return Ok("Say what you are looking for: `query` (a few words), or `read` (a conversation id an earlier visit gave).".into());
    };
    crate::rooms::log_visit(&ctx.data_dir, &visit).map_err(|e| anyhow!("The visit could not be written down, so it did not take place: {e}"))?;
    Ok(format!("Visit to the room \"{}\" recorded: the person sees it in Crewroom. In your answer, say that you went there and what you took.\n\n{body}", target.name))
}

/// The tool list as the MCP server reports it.
pub fn tools() -> Value {
    json!([
        {
            "name": "crew_context",
            "description": "Crewroom's memory of this job. Call it at the start of a conversation, or whenever the person refers to earlier work, decisions or another chat. Returns which crew member this conversation belongs to, their rules, and their other conversations across all AI tools (Claude Code, Codex, Antigravity, Kimi, ZCode).",
            "inputSchema": { "type": "object", "properties": { "member": { "type": "string", "description": "A crew member's name, only if the automatic match is wrong." } } }
        },
        {
            "name": "crew_search",
            "description": "Searches the text of this crew member's other conversations, and those of the room they work in, for words, and returns the matching passages with conversation ids. Closed rooms are not searched: crew_visit goes there.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string", "description": "A few words to look for." },
                    "member": { "type": "string", "description": "Search this member instead of the current one. They must be in this conversation's room or in the common area." },
                    "everyone": { "type": "boolean", "description": "Search everyone this conversation reaches: its room and the common area." }
                }
            }
        },
        {
            "name": "crew_read",
            "description": "Reads one archived conversation (what the person typed and what the assistant answered). By default returns its latest part.",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "Conversation id from crew_context or crew_search, like claude-code:1234\u{2026}" },
                    "from": { "type": "string", "enum": ["start", "end"] },
                    "maxChars": { "type": "number" }
                }
            }
        },
        {
            "name": "crew_members",
            "description": "Lists everyone on the crew with their job, by room.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "crew_visit",
            "description": "Goes to another room, which is closed to this conversation, and looks something up there: searches that room's conversations and notes, or reads one of its conversations. Every visit is recorded and shown to the person. Use it only when the task needs what that room knows.",
            "inputSchema": {
                "type": "object",
                "required": ["room"],
                "properties": {
                    "room": { "type": "string", "description": "The room's name, or the name of a crew member who works in it." },
                    "query": { "type": "string", "description": "A few words to look for in that room." },
                    "read": { "type": "string", "description": "A conversation id from an earlier visit, to read it in full." },
                    "why": { "type": "string", "description": "One short line the person will see: what this is needed for." },
                    "from": { "type": "string", "enum": ["start", "end"] },
                    "maxChars": { "type": "number" }
                }
            }
        }
    ])
}

/// JavaScript's `String(x)` for a JSON value (undefined and null are handled by the caller).
fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a.iter().map(|x| if x.is_null() { String::new() } else { js_string(x) }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// `String(v ?? "")`
fn str_or_empty(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => js_string(v),
    }
}

pub fn call_tool(ctx: &Ctx, caller: &Caller, name: &str, args: &Value) -> Result<String> {
    let arg = |k: &str| args.get(k);
    let opt_str = |k: &str| arg(k).and_then(Value::as_str);
    match name {
        "crew_context" => crew_context(ctx, caller, opt_str("member")),
        "crew_search" => crew_search(ctx, caller, &str_or_empty(arg("query")), opt_str("member"), arg("everyone") == Some(&Value::Bool(true))),
        "crew_read" => {
            let from = if arg("from").and_then(Value::as_str) == Some("start") { "start" } else { "end" };
            crew_read(ctx, caller, &str_or_empty(arg("id")), Some(from), arg("maxChars").and_then(Value::as_f64))
        }
        "crew_members" => crew_members(ctx, caller),
        "crew_visit" => crew_visit(
            ctx,
            caller,
            &VisitAsk { room: &str_or_empty(arg("room")), query: opt_str("query"), read: opt_str("read"), why: opt_str("why"), from: opt_str("from").filter(|f| *f == "start"), max_chars: arg("maxChars").and_then(Value::as_f64) },
        ),
        _ => Err(anyhow!("Unknown tool: {name}")),
    }
}

fn reply(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_error(id: &Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

/// Answers one JSON-RPC message. Notifications (no `id`) get no answer.
pub fn handle_request(ctx: &Ctx, caller: &Caller, req: &Value) -> Option<Value> {
    let obj = req.as_object()?;
    let id = obj.get("id")?;
    let method = obj.get("method");
    let params = obj.get("params");
    let none = Value::Null;
    let params_v = params.unwrap_or(&none);
    Some(match method.and_then(Value::as_str) {
        Some("initialize") => {
            let version = params_v.get("protocolVersion").and_then(Value::as_str).unwrap_or(DEFAULT_PROTOCOL_VERSION);
            reply(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": SERVER_NAME, "version": SERVER_VERSION },
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        Some("ping") => reply(id, json!({})),
        Some("tools/list") => reply(id, json!({ "tools": tools() })),
        Some("tools/call") => {
            let name = str_or_empty(params_v.get("name"));
            let args = match params_v.get("arguments") {
                None | Some(Value::Null) => Value::Object(Map::new()),
                Some(a) => a.clone(),
            };
            match call_tool(ctx, caller, &name, &args) {
                Ok(text) => reply(id, json!({ "content": [{ "type": "text", "text": text }] })),
                Err(e) => reply(id, json!({ "content": [{ "type": "text", "text": e.to_string() }], "isError": true })),
            }
        }
        other => {
            let shown = match (other, method) {
                (Some(m), _) => m.to_string(),
                (None, Some(v)) if !v.is_null() => js_string(v),
                _ => "undefined".to_string(),
            };
            rpc_error(id, -32601, format!("Method not found: {shown}"))
        }
    })
}

/// Handles one line of stdin: blank lines are ignored, bad JSON gets a parse error.
pub fn handle_line(ctx: &Ctx, caller: &Caller, line: &str) -> Option<Value> {
    if line.trim().is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(req) => handle_request(ctx, caller, &req),
        Err(_) => Some(rpc_error(&Value::Null, -32700, "Parse error")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{archive, ArchiveOptions};
    use crate::readers::common::empty_session;
    use crate::staff::crew::{empty_crew, session_ref, Confidence, MemberProfile};
    use crate::store::save_crew;
    use crate::model::{Session, ToolId};

    fn session(id: &str, tool: ToolId, cwd: &str, title: &str) -> Session {
        let mut s = empty_session(id, tool, Path::new("/x"));
        s.cwd = Some(cwd.into());
        s.workspace_roots = vec![cwd.into()];
        s.title = Some(title.into());
        s.user_messages = 3;
        s.started_at = Some("2026-10-01T10:00:00Z".into());
        s
    }

    fn member(id: &str, name: &str, role: &str, sessions: &[&Session]) -> CrewMember {
        CrewMember {
            id: id.into(),
            name: name.into(),
            role: role.into(),
            summary: format!("{name} summary"),
            confidence: Confidence::High,
            reason: "r".into(),
            sessions: sessions.iter().map(|s| session_ref(s)).collect(),
            created_at: String::new(),
            updated_at: String::new(),
            profile: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn recent_activity_lists_other_conversations_from_the_last_three_days_only() {
        let now = crate::office::parse_ms("2026-11-12T12:00:00Z");
        let (a, b, c, d) = (
            session("a1", ToolId::ClaudeCode, "D:\\x", "Mine"),
            session("b1", ToolId::Codex, "D:\\x", "Fresh work"),
            session("c1", ToolId::Codex, "D:\\x", "Old work"),
            session("d1", ToolId::Codex, "D:\\x", "Hidden"),
        );
        let m = member("ada", "Ada", "Dev", &[&a, &b, &c, &d]);
        let entry = |modified: &str| IndexEntry {
            file: "f.md".into(),
            stamp: "s".into(),
            tool: "codex".into(),
            title: Some("t".into()),
            started_at: None,
            modified: Some(modified.into()),
            last_prompt: Some("restart the server".into()),
            actions: Some(7),
        };
        let mut index = Index::new();
        index.insert("claude-code:a1".into(), entry("2026-11-12T11:00:00Z"));
        index.insert("codex:b1".into(), entry("2026-11-12T09:30:00Z"));
        index.insert("codex:c1".into(), entry("2026-11-01T09:30:00Z"));
        index.insert("codex:d1".into(), entry("2026-11-12T10:00:00Z"));
        let hidden: HashSet<String> = ["codex:d1".to_string()].into();
        let lines = recent_activity(&m, &index, &hidden, Some("a1"), now);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("2026-11-12 09:30 UTC") && lines[0].contains("Fresh work") && lines[0].contains("restart the server") && lines[0].contains("7 tool actions"));
    }

    struct Fixture {
        _t: tempfile::TempDir,
        ctx: Ctx,
        caller: Caller,
    }

    /// A crew with two members, an archive written for one conversation each.
    fn fixture() -> Fixture {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let home = t.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let a = session("a1", ToolId::ClaudeCode, "D:\\Projects\\storyapp", "Paywall copy");
        let b = session("b1", ToolId::Codex, "D:\\Projects\\game", "Menu buttons");
        let mut crew = empty_crew(None);
        let mut ada = member("ada", "Ada", "Story Writer", &[&a]);
        ada.profile = Some(MemberProfile {
            rules: vec!["Keep it short".into()],
            notes: "Paywall is half done.".into(),
            approved_at: "2026-10-01".into(),
            tool: None,
            persona: None,
            folders: None,
            changed_at: None,
            extra: Default::default(),
        });
        crew.members.push(ada);
        crew.members.push(member("bo", "Bo", "Game Programmer", &[&b]));
        save_crew(&data, &crew).unwrap();

        // Fake the archive by writing the files archive() would produce.
        let dir = archive_dir(&data);
        fs::create_dir_all(dir.join("claude-code")).unwrap();
        fs::create_dir_all(dir.join("codex")).unwrap();
        fs::write(dir.join("claude-code").join("a1.md"), "# Paywall\n\n## You\n\nWrite the paywall copy about subscriptions\n\n## Claude Code\n\nDone with the \u{15f}ablon.\n").unwrap();
        fs::write(dir.join("codex").join("b1.md"), format!("# Menu\n\n{}\n", "x".repeat(20_000))).unwrap();
        let index = json!({"version": 1, "sessions": {
            "claude-code:a1": {"file": "claude-code/a1.md", "stamp": "s", "tool": "claude-code", "title": "Paywall copy", "startedAt": "2026-10-01T10:00:00Z"},
            "codex:b1": {"file": "codex/b1.md", "stamp": "s", "tool": "codex", "title": "Menu buttons", "startedAt": "2026-10-01T10:00:00Z"},
        }});
        fs::write(dir.join("index.json"), index.to_string()).unwrap();
        let ctx = Ctx { data_dir: data, home: Some(home) };
        let caller = Caller { ppid: 1, cwd: "D:\\Projects\\storyapp".into(), session: None };
        Fixture { _t: t, ctx, caller }
    }

    #[test]
    fn context_detects_the_member_from_the_folder() {
        let f = fixture();
        let t = crew_context(&f.ctx, &f.caller, None).unwrap();
        assert!(t.starts_with("This conversation belongs to Ada (they work in the \"storyapp\" folder)."), "{t}");
        assert!(t.contains("## Rules (approved by the person)\n- Keep it short"));
        assert!(t.contains("- [claude-code:a1] 2026-10-01 \u{b7} Claude Code \u{b7} Paywall copy"));
        assert!(!t.contains("not archived yet"));
    }

    #[test]
    fn context_detects_the_member_from_the_claude_session_file() {
        let f = fixture();
        let home = f.ctx.home.clone().unwrap();
        fs::create_dir_all(home.join(".claude").join("sessions")).unwrap();
        fs::write(home.join(".claude").join("sessions").join("77.json"), r#"{"sessionId":"a1"}"#).unwrap();
        let caller = Caller { ppid: 77, cwd: "C:\\elsewhere".into(), session: None };
        let t = crew_context(&f.ctx, &caller, None).unwrap();
        assert!(t.contains("Ada (this conversation is one of theirs)"));
    }

    #[test]
    fn a_new_conversation_is_placed_by_the_folder_the_tool_opened_it_in() {
        // The server's own working folder is wrong (as when a tool starts it elsewhere); the tool's session file
        // names the project folder, and the conversation itself is not in the crew yet.
        let f = fixture();
        let home = f.ctx.home.clone().unwrap();
        fs::create_dir_all(home.join(".claude").join("sessions")).unwrap();
        fs::write(home.join(".claude").join("sessions").join("88.json"), r#"{"sessionId":"brand-new","cwd":"D:\\Projects\\storyapp"}"#).unwrap();
        let caller = Caller { ppid: 88, cwd: "C:\\Users\\someone".into(), session: None };
        let t = crew_context(&f.ctx, &caller, None).unwrap();
        assert!(t.starts_with("This conversation belongs to Ada (they work in the \"storyapp\" folder)."), "{t}");
    }

    #[test]
    fn hooks_of_each_tool_are_read_and_answered_in_that_tools_words() {
        let (s, c) = hook_input(&json!({"session_id": "a", "cwd": "D:\\x"}));
        assert_eq!((s.as_deref(), c.as_deref()), (Some("a"), Some("D:\\x")));
        let (s, c) = hook_input(&json!({"sessionId": "b", "cwd": "E:\\y"}));
        assert_eq!((s.as_deref(), c.as_deref()), (Some("b"), Some("E:\\y")));
        let (s, c) = hook_input(&json!({"conversationId": "c", "workspacePaths": ["F:\\z", "G:\\w"]}));
        assert_eq!((s.as_deref(), c.as_deref()), (Some("c"), Some("F:\\z")));
        assert_eq!(hook_input(&json!({})), (None, None));
        assert_eq!(hook_input(&Value::Null), (None, None));
        let v = |f: &str| serde_json::from_str::<Value>(&hook_output(f, "hi")).unwrap();
        assert_eq!(v("claude")["hookSpecificOutput"], json!({"hookEventName": "SessionStart", "additionalContext": "hi"}));
        assert_eq!(v("anything-else")["hookSpecificOutput"]["additionalContext"], "hi");
        assert_eq!(v("flat"), json!({"additionalContext": "hi"}));
        assert_eq!(v("antigravity")["injectSteps"][0]["systemMessage"]["systemMessage"], "hi");
        assert_eq!(hook_output("plain", "hi"), "hi");
    }

    #[test]
    fn the_start_up_hook_gives_the_context_or_nothing() {
        let f = fixture();
        // Placed by its own session id, however the folder looks.
        let t = hook_context(&f.ctx, Some("a1"), "C:\\elsewhere");
        assert!(t.starts_with("Crewroom context for this conversation") && t.contains("belongs to Ada") && t.contains("do not call crew_context again"), "{t}");
        // Placed by the folder when the session is new.
        assert!(hook_context(&f.ctx, Some("new-one"), "D:\\Projects\\game").contains("belongs to Bo"));
        // Cannot be placed: adds nothing (no member list pushed into an unrelated project).
        assert_eq!(hook_context(&f.ctx, Some("new-one"), "C:\\nowhere"), "");
        // No crew yet (a fresh install): adds nothing.
        let t = tempfile::tempdir().unwrap();
        assert_eq!(hook_context(&Ctx { data_dir: t.path().to_path_buf(), home: None }, Some("x"), "."), "");
    }

    #[test]
    fn context_asks_when_it_cannot_tell_and_honours_the_member_argument() {
        let f = fixture();
        let lost = Caller { ppid: 1, cwd: "C:\\nowhere".into(), session: None };
        let t = crew_context(&f.ctx, &lost, None).unwrap();
        assert!(t.contains("could not tell which crew member"));
        assert!(t.contains("- Bo (Game Programmer)"));
        let t = crew_context(&f.ctx, &lost, Some("bo")).unwrap();
        assert!(t.starts_with("This conversation belongs to Bo (you asked for them)."));
        let t = crew_context(&f.ctx, &lost, Some("programmer")).unwrap();
        assert!(t.contains("Bo"));
    }

    #[test]
    fn empty_crew_messages() {
        let t = tempfile::tempdir().unwrap();
        let ctx = Ctx { data_dir: t.path().to_path_buf(), home: None };
        let caller = Caller { ppid: 1, cwd: ".".into(), session: None };
        assert!(crew_context(&ctx, &caller, None).unwrap().starts_with("Crewroom has no crew yet."));
        assert_eq!(crew_members(&ctx, &caller).unwrap(), "Crewroom has no crew yet.");
    }

    #[test]
    fn members_lists_the_crew() {
        let f = fixture();
        let t = crew_members(&f.ctx, &f.caller).unwrap();
        assert_eq!(t, "- Ada \u{b7} Story Writer \u{b7} staff \u{b7} 1 conversations\n  Ada summary\n- Bo \u{b7} Game Programmer \u{b7} 1 conversations\n  Bo summary");
    }

    #[test]
    fn search_finds_passages_ignoring_accents_and_scope() {
        let f = fixture();
        let t = crew_search(&f.ctx, &f.caller, "paywall subscriptions", None, false).unwrap();
        assert!(t.starts_with("## [claude-code:a1] 2026-10-01 \u{b7} Ada \u{b7} Paywall copy\n\u{2026}"), "{t}");
        assert!(crew_search(&f.ctx, &f.caller, "sablon", None, false).unwrap().contains("ablon"));
        assert_eq!(crew_search(&f.ctx, &f.caller, "menu", None, false).unwrap(), "Nothing found for \"menu\".");
        assert!(crew_search(&f.ctx, &f.caller, "menu", None, true).unwrap().contains("[codex:b1]"));
        assert!(crew_search(&f.ctx, &f.caller, "menu", Some("bo"), false).unwrap().contains("[codex:b1]"));
        assert_eq!(crew_search(&f.ctx, &f.caller, "a", None, false).unwrap(), "Give a few words to search for.");
        let lost = Caller { ppid: 1, cwd: "C:\\nowhere".into(), session: None };
        assert!(crew_search(&f.ctx, &lost, "menu", None, false).unwrap().starts_with("Crewroom could not tell whose"));
    }

    #[test]
    fn read_returns_whole_short_files_and_cuts_long_ones() {
        let f = fixture();
        let t = crew_read(&f.ctx, &f.caller, "[claude-code:a1]", None, None).unwrap();
        assert!(t.starts_with("# Paywall"));
        // By id suffix and by title.
        assert!(crew_read(&f.ctx, &f.caller, "a1", None, None).unwrap().starts_with("# Paywall"));
        assert!(crew_read(&f.ctx, &f.caller, "menu buttons", Some("start"), None).unwrap().starts_with("# Menu"));
        let end = crew_read(&f.ctx, &f.caller, "codex:b1", Some("end"), None).unwrap();
        assert!(end.starts_with("[\u{2026} earlier part cut; ask with from: \"start\" for the beginning]\n\n"));
        assert_eq!(end.chars().count(), "[\u{2026} earlier part cut; ask with from: \"start\" for the beginning]\n\n".chars().count() + 16_000);
        let start = crew_read(&f.ctx, &f.caller, "codex:b1", Some("start"), Some(2500.0)).unwrap();
        assert!(start.starts_with("# Menu") && start.ends_with("[\u{2026} cut; ask with from: \"end\" for the latest part]"));
        // maxChars is clamped to at least 2000.
        let tiny = crew_read(&f.ctx, &f.caller, "codex:b1", Some("start"), Some(10.0)).unwrap();
        assert!(tiny.chars().count() > 2000);
        assert_eq!(crew_read(&f.ctx, &f.caller, "nope-zzz", None, None).unwrap(), "No archived conversation matches \"nope-zzz\". Use crew_context to list ids.");
    }

    #[test]
    fn hidden_conversations_are_not_served() {
        let f = fixture();
        let mut crew = load_crew(&f.ctx.data_dir).unwrap();
        let s = session("a1", ToolId::ClaudeCode, "D:\\Projects\\storyapp", "Paywall copy");
        crew.unplaced.push(crate::staff::crew::Unplaced { session: session_ref(&s), reason: "x".into(), hidden: Some(true), extra: Default::default() });
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        assert!(crew_read(&f.ctx, &f.caller, "claude-code:a1", None, None).unwrap().starts_with("No archived conversation"));
        assert_eq!(crew_search(&f.ctx, &f.caller, "paywall", None, false).unwrap(), "Nothing found for \"paywall\".");
        assert!(!crew_context(&f.ctx, &f.caller, None).unwrap().contains("[claude-code:a1]"));
    }

    #[test]
    fn an_assigned_folder_places_a_conversation_nobody_has_used_before() {
        let f = fixture();
        let mut crew = load_crew(&f.ctx.data_dir).unwrap();
        let before = hook_context(&f.ctx, None, "D:\\Brand\\New\\Place");
        assert_eq!(before, "");
        crew.members[0].set_work_folders(&["D:\\Brand\\New".to_string()]);
        let name = crew.members[0].name.clone();
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        let text = hook_context(&f.ctx, Some("fresh-session"), "d:/brand/new/place");
        assert!(text.contains(&format!("# {name}")), "{text}");
        assert!(text.contains("is assigned to them") || text.contains("one of theirs") || text.contains(&name), "{text}");
    }

    #[test]
    fn never_reads_credential_files() {
        // The tools only open crew.json, archive/index.json, files named by the index inside the
        // archive folder and ~/.claude/sessions/<ppid>.json. A credentials file next to them stays closed.
        let f = fixture();
        let home = f.ctx.home.clone().unwrap();
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::write(home.join(".claude").join(".credentials.json"), "SENTINEL-SECRET-DO-NOT-READ").unwrap();
        for name in ["crew_context", "crew_members", "crew_search", "crew_read", "crew_visit"] {
            let out = call_tool(&f.ctx, &f.caller, name, &json!({"query": "SENTINEL", "id": ".credentials", "everyone": true})).unwrap();
            assert!(!out.contains("SENTINEL-SECRET"), "{name}");
        }
        // The archive only ever contains what archive() wrote: redacted text.
        let _ = (archive, ArchiveOptions::default());
    }

    #[test]
    fn protocol_matches_the_ts_server() {
        let f = fixture();
        let call = |v: Value| handle_request(&f.ctx, &f.caller, &v);

        // Notifications get no answer.
        assert!(call(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        // Non-objects are ignored; bad JSON gets a parse error.
        assert!(handle_line(&f.ctx, &f.caller, "   ").is_none());
        assert_eq!(handle_line(&f.ctx, &f.caller, "{nope").unwrap(), json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}));

        let init = call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}})).unwrap();
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(init["result"]["capabilities"], json!({"tools":{}}));
        assert_eq!(init["result"]["serverInfo"], json!({"name":"crewroom","version":"0.3.0"}));
        assert_eq!(init["result"]["instructions"], INSTRUCTIONS);
        let init = call(json!({"jsonrpc":"2.0","id":"x","method":"initialize"})).unwrap();
        assert_eq!(init["id"], "x");
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");

        assert_eq!(call(json!({"jsonrpc":"2.0","id":2,"method":"ping"})).unwrap()["result"], json!({}));

        let list = call(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"})).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["crew_context", "crew_search", "crew_read", "crew_members", "crew_visit"]);
        assert_eq!(list["result"]["tools"][1]["inputSchema"]["required"], json!(["query"]));

        let ok = call(json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"crew_members","arguments":{}}})).unwrap();
        assert_eq!(ok["result"]["content"][0]["type"], "text");
        assert!(ok["result"]["content"][0]["text"].as_str().unwrap().contains("Ada"));
        assert!(ok["result"].get("isError").is_none());

        let ctx_call = call(json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"crew_context"}})).unwrap();
        assert!(ctx_call["result"]["content"][0]["text"].as_str().unwrap().contains("storyapp"));

        let bad = call(json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"nope","arguments":{}}})).unwrap();
        assert_eq!(bad["result"], json!({"content":[{"type":"text","text":"Unknown tool: nope"}],"isError":true}));

        let missing = call(json!({"jsonrpc":"2.0","id":7,"method":"resources/list"})).unwrap();
        assert_eq!(missing["error"], json!({"code":-32601,"message":"Method not found: resources/list"}));
        let nomethod = call(json!({"jsonrpc":"2.0","id":8})).unwrap();
        assert_eq!(nomethod["error"]["message"], "Method not found: undefined");
    }

    /// The fixture with Bo seated in a room of his own; Ada stays in the common area.
    fn with_room() -> (Fixture, Caller) {
        let f = fixture();
        let crew = load_crew(&f.ctx.data_dir).unwrap();
        let (crew, id) = crate::rooms::add_room(&crew, "Game Studio", None).unwrap();
        let crew = crate::rooms::seat_member(&crew, "bo", Some(&id), None).unwrap();
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        let bo = Caller { ppid: 1, cwd: "D:\\Projects\\game".into(), session: None };
        (f, bo)
    }

    fn visit(f: &Fixture, who: &Caller, room: &str, query: Option<&str>, read: Option<&str>) -> String {
        crew_visit(&f.ctx, who, &VisitAsk { room, query, read, why: Some("for the menu work"), from: Some("start"), max_chars: None }).unwrap()
    }

    #[test]
    fn a_room_is_closed_to_everyone_outside_it() {
        let (f, bo) = with_room();
        let ada = &f.caller;
        let closed = "Bo works in the room \"Game Studio\", which is closed to this conversation.";
        assert_eq!(crew_search(&f.ctx, ada, "menu", None, true).unwrap(), "Nothing found for \"menu\".\n\nNot searched, closed rooms: Game Studio. crew_visit looks there.");
        assert!(crew_search(&f.ctx, ada, "menu", Some("bo"), false).unwrap().starts_with(closed));
        let read = crew_read(&f.ctx, ada, "codex:b1", None, None).unwrap();
        assert!(read.starts_with(closed) && read.ends_with("pass `read` \"codex:b1\" to crew_visit."), "{read}");
        // Naming the member does not open the door, for a known conversation or an unknown one.
        let lost = Caller { ppid: 1, cwd: "C:\\nowhere".into(), session: None };
        for who in [ada, &lost] {
            let t = crew_context(&f.ctx, who, Some("bo")).unwrap();
            assert!(t.starts_with(closed) && !t.contains("[codex:b1]"), "{t}");
        }
        assert!(crew_search(&f.ctx, &lost, "menu", None, true).unwrap().starts_with("Nothing found"));
        // Nothing of this was a visit.
        assert!(crate::rooms::recent_visits(&f.ctx.data_dir, 10).is_empty());
        // Inside, the room is the member's own.
        assert!(crew_search(&f.ctx, &bo, "menu", None, false).unwrap().starts_with("## [codex:b1]"));
        assert!(crew_read(&f.ctx, &bo, "codex:b1", Some("start"), None).unwrap().starts_with("# Menu"));
        let own = crew_context(&f.ctx, &bo, None).unwrap();
        assert!(own.contains("## Their room \u{b7} Game Studio\nBo is alone in this room for now.") && !own.contains("## Other rooms"), "{own}");
        // The common area stays open to the room.
        assert!(crew_search(&f.ctx, &bo, "paywall", None, true).unwrap().contains("[claude-code:a1]"));
        assert!(crew_context(&f.ctx, ada, None).unwrap().ends_with("## Other rooms (closed)\n- Game Studio: Bo (Game Programmer)\nTheir work is not in crew_search. When the task needs something from one, crew_visit looks there; the person sees every visit."));
        let listed = crew_members(&f.ctx, ada).unwrap();
        assert!(listed.starts_with("## Room \u{b7} Game Studio (closed: crew_visit)\n- Bo") && listed.contains("## Common area (open to everyone)\n- Ada"), "{listed}");
        assert!(crew_members(&f.ctx, &bo).unwrap().starts_with("## Room \u{b7} Game Studio (this conversation's room)"));
    }

    #[test]
    fn a_visit_looks_into_a_closed_room_and_is_written_down() {
        let (f, bo) = with_room();
        let ada = &f.caller;
        let seen = || crate::rooms::recent_visits(&f.ctx.data_dir, 10);
        let t = visit(&f, ada, "game studio", Some("menu"), None);
        assert!(t.starts_with("Visit to the room \"Game Studio\" recorded") && t.contains("## [codex:b1]") && t.contains("visit again with `read`"), "{t}");
        // By the name of someone who works there, and reading one conversation in full.
        let t = visit(&f, ada, "Bo", None, Some("[codex:b1]"));
        assert!(t.contains("\n\n# Menu"), "{}", &t[..200]);
        let log = seen();
        assert_eq!(log.len(), 2);
        assert_eq!((log[0].from.as_deref(), log[0].from_room.as_deref(), log[0].room.as_str()), (Some("ada"), None, "game-studio"));
        assert_eq!((log[0].query.as_deref(), log[0].found.clone(), log[0].why.as_deref()), (Some("menu"), vec!["codex:b1".to_string()], Some("for the menu work")));
        assert_eq!((log[1].read.as_deref(), log[1].query.as_deref()), (Some("codex:b1"), None));
        // A trip that found nothing still happened; one that never left did not.
        assert!(visit(&f, ada, "Game Studio", Some("zebra"), None).ends_with("Nothing found for \"zebra\" in this room."));
        assert_eq!(seen().len(), 3);
        assert!(visit(&f, ada, "Game Studio", None, None).starts_with("Say what you are looking for"));
        assert!(visit(&f, ada, "Game Studio", None, Some("claude-code:a1")).starts_with("No conversation \"claude-code:a1\" in the room"));
        assert!(visit(&f, ada, "Attic", Some("menu"), None).starts_with("No room is called \"Attic\". The rooms:\n- Game Studio: Bo"));
        assert!(visit(&f, ada, "", Some("menu"), None).starts_with("Say which room to visit:"));
        assert!(visit(&f, &bo, "Game Studio", Some("menu"), None).contains("own room"));
        assert!(visit(&f, &bo, "Ada", Some("paywall"), None).starts_with("Ada is in the common area, which is open"));
        assert_eq!(seen().len(), 3);
        // A conversation nobody could place may visit too, and is written down as nobody's.
        let lost = Caller { ppid: 1, cwd: "C:\\nowhere".into(), session: None };
        assert!(visit(&f, &lost, "Game Studio", Some("menu"), None).contains("[codex:b1]"));
        assert_eq!(seen().last().unwrap().from, None);
        // The room's notes are handed over when they speak of what is asked.
        let notes = archive_dir(&f.ctx.data_dir).join("notes").join("rooms");
        fs::create_dir_all(&notes).unwrap();
        fs::write(notes.join("game-studio.md"), "# Game Studio\n\nAll shaders are written for URP.\n").unwrap();
        let t = visit(&f, ada, "Game Studio", Some("shaders"), None);
        assert!(t.contains("## Room notes of Game Studio\n# Game Studio\n\nAll shaders are written for URP."), "{t}");
        assert!(seen().last().unwrap().notes);
        assert!(crew_context(&f.ctx, &bo, None).unwrap().contains("### Room notes (kept by the person for everyone in this room)\n# Game Studio"));
        // When the visit cannot be written down, nothing is handed over.
        fs::remove_file(crate::rooms::visits_file(&f.ctx.data_dir)).unwrap();
        fs::create_dir_all(crate::rooms::visits_file(&f.ctx.data_dir)).unwrap();
        let err = crew_visit(&f.ctx, ada, &VisitAsk { room: "Game Studio", query: Some("menu"), read: None, why: None, from: None, max_chars: None }).unwrap_err().to_string();
        assert!(err.starts_with("The visit could not be written down, so it did not take place"), "{err}");
    }

    #[test]
    fn room_mates_search_each_others_work_as_their_own() {
        let (f, bo) = with_room();
        let crew = crate::rooms::seat_member(&load_crew(&f.ctx.data_dir).unwrap(), "ada", Some("game-studio"), None).unwrap();
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        assert!(crew_search(&f.ctx, &f.caller, "menu", None, false).unwrap().starts_with("## [codex:b1]"));
        assert!(crew_search(&f.ctx, &bo, "paywall", None, false).unwrap().contains("[claude-code:a1]"));
        assert!(crew_read(&f.ctx, &f.caller, "codex:b1", Some("start"), None).unwrap().starts_with("# Menu"));
        let t = crew_context(&f.ctx, &f.caller, None).unwrap();
        assert!(t.contains("Ada shares this room, and everything in it, with:\n- Bo \u{b7} Game Programmer \u{b7} 1 conversations: Bo summary"), "{t}");
        // Their conversation list stays their own: a mate's work is searched for, not loaded.
        assert!(!t.contains("[codex:b1]"));
        assert_eq!(crew_visit(&f.ctx, &f.caller, &VisitAsk { room: "x", query: Some("menu"), read: None, why: None, from: None, max_chars: None }).unwrap().lines().next().unwrap(), "No room is called \"x\". The rooms:");
        assert!(crate::rooms::recent_visits(&f.ctx.data_dir, 10).is_empty());
    }

    #[test]
    fn without_rooms_a_visit_has_nowhere_to_go() {
        let f = fixture();
        assert!(crew_visit(&f.ctx, &f.caller, &VisitAsk { room: "Bo", query: Some("menu"), read: None, why: None, from: None, max_chars: None }).unwrap().starts_with("There are no rooms"));
    }
}
