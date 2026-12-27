//! Crewroom's shared memory, offered to AI tools over MCP. A conversation asks which crew member it
//! belongs to and reads that member's other conversations, in any tool, and those of the member's room.
//! A look into another room is written down in the visit log; a locked room is closed. The crew's manager
//! can also ask for work to be done (`crew_assign`): the job is written down and waits for the person
//! to start it in Crewroom. Nothing else writes to Crewroom, and nothing here writes to the tools.
use crate::archive::{archive_dir, fold_text, tool_name, IndexEntry};
use crate::paths::home_dir;
use crate::rooms::{closed_rooms, locked_out, mates, private_to_lead, reach, room_of, Room, Visit};
use crate::staff::crew::{hidden_sessions, now_iso, ref_key, Crew, CrewMember};
use crate::offices::{load_all, locate, may_see, OfficeData};
use crate::store::load_crew;
use anyhow::{anyhow, Result};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const SERVER_NAME: &str = "crewroom";
pub const SERVER_VERSION: &str = "0.4.0";
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";
/// How an AI tool should use Crewroom. Sent to every tool when the server starts, and written into the
/// person's own instruction file (CLAUDE.md, AGENTS.md) when they connect, so it holds in every tool.
pub const RULES: &str = "Crewroom keeps the person's AI conversations from all their tools, grouped by job (a crew member). Members who share their work sit in a room.
- Before your first answer or action in a conversation, call crew_context. It says which job this conversation belongs to, that job's rules and its recent conversations. Answer from that scope. If a \"Crewroom context\" block was already given to you at the start, you have it: do not call crew_context again.
- Stay in that scope. Do not volunteer unrelated things from other jobs, other tools or the person's global memory (other projects, accounts, unrelated agents). Do not mention connected apps, their sign-in state or the tools you have unless the person asks.
- Look into other conversations only when needed: when the person refers to earlier work, another chat or a decision made before, or when a room mate's earlier work would help with the task at hand, use crew_search (this job and its room by default; everyone only when they mean another job or this one has nothing), then crew_read. Do not load other conversations without such a reason.
- Other rooms are open unless locked: crew_search (`everyone` or `member`) and crew_read reach them, and the person sees each such look. Look only for what the task needs, and say in your answer which room it came from. A locked room's work is private to its people.
- crew_ask puts one question to a colleague, who really works on it and answers; it takes a few minutes of the person's AI plan and the person watches it. Use it when you need that colleague's judgement or a summary of what they know, or when the person tells you to ask them. For a fact, look it up (crew_search) instead. Say in your answer whom you asked and what they said.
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
            // The manager is known only by its own conversations and its own folder: a folder that just
            // has the same name must not open the manager's work to whoever is in it.
            .filter(|m| !m.is_lead())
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

/// The conversations `me` may not be shown: the ones deleted from the crew and, for anyone but the
/// manager, the manager's, wherever they have ended up since.
fn off_limits(crew: &Crew, index: &Index, me: Option<&CrewMember>) -> HashSet<String> {
    let mut out = hidden_sessions(crew);
    if !me.map_or(false, |m| m.is_lead()) {
        out.extend(index.iter().filter(|(_, e)| e.private).map(|(k, _)| k.clone()));
        out.extend(crew.members.iter().filter(|m| m.is_lead()).flat_map(|m| m.sessions.iter()).map(ref_key));
    }
    out
}

/// One office as this conversation may see it: its own in full, another with only what is open to it.
struct Look {
    dir: PathBuf,
    name: String,
    crew: Crew,
    me: Option<String>,
    foreign: bool,
    /// Conversations other offices list: a copy still in this office's archive is not served from it.
    elsewhere: HashSet<String>,
    /// Only the conversations its own people hold are served (another office, or one cannot be read).
    held_only: bool,
}

impl Look {
    fn me(&self) -> Option<&CrewMember> {
        self.me.as_deref().and_then(|id| self.crew.members.iter().find(|m| m.id == id))
    }
}

/// Every office this conversation may look into, its own first.
struct Scope {
    looks: Vec<Look>,
    how: String,
    /// The caller's office by name, written down when it looks into another one.
    office: Option<String>,
    /// No office has anyone yet.
    empty: bool,
}

impl Scope {
    fn own(&self) -> Option<&Look> {
        self.looks.first().filter(|l| !l.foreign)
    }

    fn me(&self) -> Option<&CrewMember> {
        self.own().and_then(Look::me)
    }

    /// A member by name: an exact one in any office before a partial one.
    fn find(&self, name: Option<&str>) -> Option<(&Look, &CrewMember)> {
        let n = norm(name.filter(|n| !n.is_empty())?);
        self.looks
            .iter()
            .find_map(|l| l.crew.members.iter().find(|m| norm(&m.id) == n || norm(&m.name) == n).map(|m| (l, m)))
            .or_else(|| self.looks.iter().find_map(|l| find_member(&l.crew, name).map(|m| (l, m))))
    }

    fn everyone(&self) -> impl Iterator<Item = &CrewMember> {
        self.looks.iter().flat_map(|l| l.crew.members.iter())
    }

    /// Writes down a look into another room or office, in the log of the office looked into, so the person
    /// sees who went where and what they were handed. A look that cannot be written down does not take place.
    fn record_trip(&self, ctx: &Ctx, caller: &Caller, look: &Look, room: &str, what: Visit) -> Result<()> {
        let trip = self.visit(ctx, caller, look, room, what);
        crate::rooms::log_visit(&look.dir, &trip).map_err(|e| anyhow!("The visit could not be written down, so it did not take place: {e}"))
    }

    fn visit(&self, ctx: &Ctx, caller: &Caller, look: &Look, room: &str, what: Visit) -> Visit {
        let me = self.me();
        Visit {
            at: now_iso(),
            from: me.map(|m| m.id.clone()),
            // Room ids mean something only inside their own office.
            from_room: me.filter(|_| !look.foreign).and_then(|m| room_of(&look.crew, m)).map(|r| r.id.clone()),
            from_office: self.office.clone().filter(|_| look.foreign),
            from_name: me.filter(|_| look.foreign).map(|m| m.name.clone()),
            room: room.to_string(),
            session: self.own().and_then(|l| session_key_of(ctx, caller, &l.crew)),
            ..what
        }
    }
}

fn office_name(o: &OfficeData) -> String {
    if o.office.name.is_empty() { "Main office".into() } else { o.office.name.clone() }
}

fn scope(ctx: &Ctx, caller: &Caller) -> Result<Scope> {
    let all = load_all(&ctx.data_dir);
    // With one office, a crew file that cannot be read is reported, as it always was.
    if all.len() == 1 && all[0].crew.is_none() {
        load_crew(&all[0].dir)?;
    }
    let who = locate(&all, caller, ctx.home.as_deref());
    let empty = all.iter().all(|o| o.crew.as_ref().map_or(false, |c| c.members.is_empty()));
    let mine = who.as_ref().map(|w| w.office).or_else(|| (all.len() == 1).then_some(0));
    let order = mine.into_iter().chain((0..all.len()).filter(|i| Some(*i) != mine));
    let looks = order
        .filter_map(|i| {
            let mut crew = all[i].crew.clone()?;
            let foreign = Some(i) != mine;
            if foreign {
                if !all[i].office.open {
                    return None;
                }
                crew.members.retain(|m| may_see(&all, who.as_ref(), i, m));
            }
            crew.members.retain(|m| all[i].moving.as_deref() != Some(m.id.as_str()));
            let me = who.as_ref().filter(|w| w.office == i).map(|w| w.member.id.clone());
            let elsewhere = all
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .filter_map(|(_, o)| o.crew.as_ref())
                .flat_map(|c| c.members.iter().flat_map(|m| m.sessions.iter()).chain(c.unplaced.iter().map(|u| &u.session)))
                .map(ref_key)
                .collect();
            let held_only = foreign || all.iter().any(|o| o.crew.is_none());
            Some(Look { dir: all[i].dir.clone(), name: office_name(&all[i]), crew, me, foreign, elsewhere, held_only })
        })
        .collect();
    let office = who.as_ref().map(|w| office_name(&all[w.office]));
    let how = who.map_or_else(|| "unknown".to_string(), |w| w.how);
    Ok(Scope { looks, how, office, empty })
}

fn lead_text(target: &CrewMember) -> String {
    format!("{} is the crew's manager: what the manager knows is not shared with anyone. It hands you what you need as a job.", target.name)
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
    let s = scope(ctx, caller)?;
    if s.empty {
        return Ok("Crewroom has no crew yet. Open the Crewroom app and finish the welcome steps first.".into());
    }
    let me = s.me();
    let named = s.find(member);
    let (look, m, how) = match named {
        Some((look, m)) => {
            if look.foreign {
                s.record_trip(ctx, caller, look, m.room_id().unwrap_or(""), Visit { read: Some(m.name.clone()), ..Default::default() })?;
            } else {
                if private_to_lead(me, m) {
                    return Ok(lead_text(m));
                }
                // Naming a member does not open a lock: only a conversation Crewroom itself placed there is inside.
                if let Some(room) = locked_out(&look.crew, me, m) {
                    return Ok(format!("{} If this conversation is {}'s own, the person can assign its folder to them in Crewroom.", locked_text(m, room), m.name));
                }
                // Handing over someone's page from another room is a trip there, like any other look.
                let mine = me.and_then(|x| room_of(&look.crew, x)).map(|r| r.id.as_str());
                if let Some(room) = room_of(&look.crew, m).filter(|r| me.map(|x| &x.id) != Some(&m.id) && Some(r.id.as_str()) != mine) {
                    s.record_trip(ctx, caller, look, &room.id, Visit { read: Some(m.name.clone()), ..Default::default() })?;
                }
            }
            (look, m, "you asked for them".to_string())
        }
        None => match s.own().and_then(|l| l.me().map(|m| (l, m))) {
            Some((look, m)) => (look, m, s.how.clone()),
            None => {
                let mut lines = vec![
                    "Crewroom could not tell which crew member this conversation belongs to.".to_string(),
                    "Call crew_context again with `member` set to one of these:".to_string(),
                ];
                lines.extend(s.everyone().map(|m| format!("- {} ({})", m.name, m.role)));
                return Ok(lines.join("\n"));
            }
        },
    };
    let (crew, root) = (&look.crew, ctx);
    let ctx = &Ctx { data_dir: look.dir.clone(), home: ctx.home.clone() };
    let index = load_index(ctx);
    // Only the conversation's own member is the reader here: naming someone does not make it them.
    let hidden = off_limits(crew, &index, Some(m).filter(|_| !look.foreign));
    let mut lines = vec![format!("This conversation belongs to {} ({}).", m.name, how), String::new()];
    lines.extend(member_brief(m));
    if let Some(notes) = crate::archive::read_member_notes(&ctx.data_dir, &m.id) {
        lines.push(String::new());
        lines.push("## Notes the person keeps for this job (decisions and conventions)".into());
        lines.push(notes);
    }
    if let Some(room) = room_of(crew, m) {
        lines.push(String::new());
        lines.push(format!("## Their room \u{b7} {}", room.name));
        if room.locked {
            lines.push("The room is locked: nobody outside it can look in or ask anyone here.".into());
        }
        let others: Vec<&CrewMember> = mates(crew, &room.id).into_iter().filter(|x| x.id != m.id).collect();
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
    if m.is_lead() && !*STARTED_ASKED {
        lines.push(String::new());
        lines.extend(lead_brief(root, &s, m));
    }
    let closed = closed_rooms(crew, Some(m));
    if !closed.is_empty() && !look.foreign {
        lines.push(String::new());
        lines.push("## Locked rooms".into());
        lines.extend(closed.iter().map(|r| format!("- {}: locked", r.name)));
        lines.push("Nobody outside a locked room can see its work or ask anyone in it.".into());
    }
    Ok(lines.join("\n"))
}

/// The conversation that is asking, when the tool tells.
fn own_session(ctx: &Ctx, caller: &Caller) -> Option<String> {
    let home = ctx.home.clone().unwrap_or_else(home_dir);
    caller.session.clone().or_else(|| claude_session(caller.ppid, &home))
}

/// What a conversation is told when it reaches for a member in a locked room that is not its own.
fn locked_text(target: &CrewMember, room: &Room) -> String {
    format!(
        "{} works in the room \"{}\", which is locked: only the people in it can see its work. Crewroom does not look in there or ask anyone in it for this conversation. If the task needs something from it, tell the person.",
        target.name, room.name
    )
}

/// One line naming the locked rooms a search did not look into, or nothing when there are none.
fn closed_note(crew: &Crew, who: Option<&CrewMember>) -> String {
    let names: Vec<&str> = closed_rooms(crew, who).iter().map(|r| r.name.as_str()).collect();
    if names.is_empty() {
        return String::new();
    }
    format!("\n\nNot searched, locked rooms (nobody outside can look in): {}.", names.join(", "))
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
    let s = scope(ctx, caller)?;
    if s.empty {
        return Ok("Crewroom has no crew yet.".into());
    }
    if s.looks.is_empty() {
        return Ok("No office is open to this conversation: Crewroom could not tell which one it belongs to.".into());
    }
    let mut out: Vec<String> = vec![];
    for look in &s.looks {
        if look.foreign || s.looks.len() > 1 {
            out.push(format!("# Office \u{b7} {}", look.name));
        }
        out.extend(member_lines(look));
    }
    Ok(out.join("\n"))
}

fn member_lines(look: &Look) -> Vec<String> {
    let crew = &look.crew;
    if crew.rooms.is_empty() {
        return crew.members.iter().map(member_line).collect();
    }
    let mine = look.me().and_then(|m| room_of(crew, m)).map(|r| r.id.clone());
    let mut out: Vec<String> = vec![];
    for room in &crew.rooms {
        let own = mine.as_deref() == Some(room.id.as_str());
        if look.foreign && mates(crew, &room.id).is_empty() {
            continue;
        }
        if room.locked && !own {
            // Who works in a locked room is theirs to know too.
            out.push(format!("## Room \u{b7} {} (locked: private to the people in it)", room.name));
            continue;
        }
        let door = if own { "this conversation's room" } else { "open" };
        out.push(format!("## Room \u{b7} {} ({door})", room.name));
        out.extend(mates(crew, &room.id).into_iter().map(member_line));
    }
    let open = crate::rooms::common(crew);
    if !open.is_empty() {
        out.push("## Common area (open to everyone)".into());
        out.extend(open.into_iter().map(member_line));
    }
    out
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
    search_passages(ctx, scope, index, hidden, words, 600)
}

/// Like [`search_members`], with each passage `len` characters long.
fn search_passages(ctx: &Ctx, scope: &[&CrewMember], index: &Index, hidden: &HashSet<String>, words: &[String], len: usize) -> Vec<Hit> {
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
            let at = pos.saturating_sub(len / 3);
            let snippet = char_slice(&body, at, len).split_whitespace().collect::<Vec<_>>().join(" ");
            let text = format!("## [{key}] {} \u{b7} {} \u{b7} {}\n\u{2026}{snippet}\u{2026}", date10(r.started_at.as_deref()), m.name, r.label.as_deref().or(r.title.as_deref()).unwrap_or(""));
            hits.push(Hit { score, key, text });
        }
    }
    hits.sort_by(|a, b| b.score.cmp(&a.score));
    hits.truncate(8);
    hits
}

pub fn crew_search(ctx: &Ctx, caller: &Caller, query: &str, member: Option<&str>, everyone: bool) -> Result<String> {
    let s = scope(ctx, caller)?;
    let me = s.me();
    // Everyone but the manager and other locked rooms; a look into another room is written down below.
    let picked: Vec<(&Look, Vec<&CrewMember>)> = if everyone {
        s.looks.iter().map(|l| (l, reach(&l.crew, l.me()))).collect()
    } else if let Some((look, m)) = s.find(member) {
        if !look.foreign {
            if private_to_lead(me, m) {
                return Ok(lead_text(m));
            }
            if let Some(room) = locked_out(&look.crew, me, m) {
                return Ok(locked_text(m, room));
            }
        }
        vec![(look, vec![m])]
    } else {
        s.own().into_iter().filter_map(|l| l.me().map(|m| (l, room_of(&l.crew, m).map(|r| mates(&l.crew, &r.id)).unwrap_or_else(|| vec![m])))).collect()
    };
    let note = s.own().map(|l| closed_note(&l.crew, me)).unwrap_or_default();
    if picked.iter().all(|(_, members)| members.is_empty()) {
        return Ok(format!("Crewroom could not tell whose conversations to search. Pass `member`, or set `everyone` to true.{note}"));
    }
    let words = terms(query);
    if words.is_empty() {
        return Ok("Give a few words to search for.".into());
    }
    let mut found: Vec<(usize, Hit)> = vec![];
    for (i, (look, members)) in picked.iter().enumerate() {
        let there = Ctx { data_dir: look.dir.clone(), home: ctx.home.clone() };
        let index = load_index(&there);
        let hidden = off_limits(&look.crew, &index, look.me());
        found.extend(search_members(&there, members, &index, &hidden, &words).into_iter().map(|h| (i, h)));
    }
    found.sort_by(|a, b| b.1.score.cmp(&a.1.score));
    found.truncate(8);
    let mut hits: Vec<String> = vec![];
    // What comes out of another room or office is a trip there, written down before anything is handed over.
    for (i, (look, members)) in picked.iter().enumerate() {
        let crew = &look.crew;
        let mine = look.me().and_then(|m| room_of(crew, m)).map(|r| r.id.as_str());
        let mut rooms: Vec<&str> = members.iter().map(|m| room_of(crew, m).map_or("", |r| r.id.as_str())).collect();
        rooms.sort();
        rooms.dedup();
        for id in rooms.into_iter().filter(|id| look.foreign || (!id.is_empty() && Some(*id) != mine)) {
            let inside = |m: &&&CrewMember| room_of(crew, m).map_or("", |r| r.id.as_str()) == id;
            let keys: Vec<String> = found.iter().filter(|(at, h)| *at == i && members.iter().filter(inside).any(|m| m.sessions.iter().any(|r| ref_key(r) == h.key))).map(|(_, h)| h.key.clone()).collect();
            // The room's notes are handed over when they speak of what is asked.
            let notes = Some(id).filter(|id| !id.is_empty()).and_then(|id| crate::archive::read_room_notes(&look.dir, id)).filter(|t| words.iter().any(|w| norm(t).contains(w.as_str())));
            if keys.is_empty() && notes.is_none() {
                continue;
            }
            let trip = Visit { query: crate::rooms::tidy(query), found: keys, notes: notes.is_some(), ..Default::default() };
            s.record_trip(ctx, caller, look, id, trip)?;
            if let (Some(notes), Some(room)) = (notes, crew.rooms.iter().find(|r| r.id == id)) {
                hits.push(format!("## Room notes of {}\n{notes}", room.name));
            }
        }
    }
    hits.extend(found.into_iter().map(|(i, h)| match picked[i].0 {
        l if l.foreign => format!("{}\n(from the office \"{}\")", h.text, l.name),
        _ => h.text,
    }));
    if hits.is_empty() {
        return Ok(format!("Nothing found for \"{query}\".{note}"));
    }
    Ok(format!("{}{note}", hits.join("\n\n")))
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
    let s = scope(ctx, caller)?;
    let clean = bare_id(id);
    let nid = norm(clean);
    let (mut exact, mut close) = (None, None);
    for look in &s.looks {
        let there = Ctx { data_dir: look.dir.clone(), home: ctx.home.clone() };
        let index = load_index(&there);
        let hidden = off_limits(&look.crew, &index, look.me());
        // In another office only the conversations of the people open to this one are there at all.
        let theirs: HashSet<String> = look.crew.members.iter().filter(|_| look.held_only).flat_map(|m| m.sessions.iter()).map(ref_key).collect();
        let shown = |k: &String| !hidden.contains(k) && !look.elsewhere.contains(k) && (!look.held_only || theirs.contains(k));
        if index.contains_key(clean) && shown(&clean.to_string()) {
            exact = Some((look, there, index, clean.to_string()));
            break;
        }
        if close.is_none() {
            let key = index.iter().filter(|(k, _)| shown(k)).find(|(k, e)| k.ends_with(&format!(":{clean}")) || norm(e.title.as_deref().unwrap_or("")).contains(&nid)).map(|(k, _)| k.clone());
            close = key.map(|key| (look, there, index, key));
        }
    }
    let Some((look, there, index, key)) = exact.or(close) else {
        return Ok(format!("No archived conversation matches \"{id}\". Use crew_context to list ids."));
    };
    let crew = &look.crew;
    if let Some(owner) = crew.members.iter().find(|m| m.sessions.iter().any(|r| ref_key(r) == key)) {
        if let Some(room) = locked_out(crew, look.me(), owner).filter(|_| !look.foreign) {
            return Ok(locked_text(owner, room));
        }
        let mine = look.me().and_then(|m| room_of(crew, m)).map(|r| r.id.as_str());
        let room = room_of(crew, owner).map(|r| r.id.as_str());
        if look.foreign || (room.is_some() && room != mine) {
            s.record_trip(ctx, caller, look, room.unwrap_or(""), Visit { read: Some(key.clone()), ..Default::default() })?;
        }
    }
    read_archived(&there, &index, &key, from, max_chars)
}

/// The calling conversation as `tool:id`, when Crewroom knows it.
fn session_key_of(ctx: &Ctx, caller: &Caller, crew: &Crew) -> Option<String> {
    let sid = own_session(ctx, caller)?;
    crew.members.iter().flat_map(|m| m.sessions.iter()).find(|r| r.id == sid).map(ref_key)
}

pub struct AskMember<'a> {
    /// The colleague to ask: a crew member's name.
    pub member: &'a str,
    pub question: &'a str,
    pub why: Option<&'a str>,
    /// True when the caller is itself a colleague answering a question: it cannot pass the question on.
    pub nested: bool,
}

/// How long a colleague gets to answer. AI tools give up on a slow tool call well before the runners' own limit.
pub const ASK_TIMEOUT_MS: u64 = 4 * 60_000;
/// Set for the AI run that answers a question, so that run cannot ask someone else in turn.
pub const ASKED_ENV: &str = "CREWROOM_ASKED";
/// Whether this process was itself started to answer a question. Read once, before this process marks its own children.
static STARTED_ASKED: once_cell::sync::Lazy<bool> = once_cell::sync::Lazy::new(|| std::env::var_os(ASKED_ENV).is_some());

/// What the colleague is told: who they are, and how to answer.
fn ask_system(m: &CrewMember, asker: &str) -> String {
    format!(
        "You are {name}, a member of the person's crew in Crewroom. Your job: {role}. {asker} came to your desk with a question. \
Answer as {name}, from what you know: your rules, your notes and the passages of your own earlier conversations given below. \
Be concrete and short (a few sentences, or a short list). Name the conversation id in [brackets] a fact comes from. \
When what you were given does not answer the question, say so plainly and say what you do know that is close; never guess or invent. \
Do not ask a question back: this is a single answer. Put in `sources` the conversation ids you used.",
        name = m.name,
        role = m.role
    )
}

/// Everything the colleague knows that bears on the question: their brief, the notes kept for them and
/// their room, the list of their conversations and the passages that match the question.
fn ask_material(ctx: &Ctx, crew: &Crew, m: &CrewMember, question: &str, index: &Index, hidden: &HashSet<String>) -> (String, Vec<String>) {
    let mut lines = member_brief(m);
    if let Some(notes) = crate::archive::read_member_notes(&ctx.data_dir, &m.id) {
        lines.push(String::new());
        lines.push("## Notes the person keeps for this job".into());
        lines.push(notes);
    }
    if let Some(notes) = room_of(crew, m).and_then(|r| crate::archive::read_room_notes(&ctx.data_dir, &r.id)) {
        lines.push(String::new());
        lines.push("## Notes of your room".into());
        lines.push(notes);
    }
    lines.push(String::new());
    lines.push("## Your conversations, newest first".into());
    lines.extend(list_conversations(m, index, hidden).into_iter().take(40));
    // Someone answering needs more of each conversation than someone skimming search results.
    let hits = search_passages(ctx, &[m], index, hidden, &terms(question), 2400);
    let found: Vec<String> = hits.iter().map(|h| h.key.clone()).collect();
    lines.push(String::new());
    if hits.is_empty() {
        lines.push("## Passages from your conversations\nNone of your archived conversations mention the words of the question.".into());
    } else {
        lines.push("## Passages from your conversations that match the question".into());
        lines.extend(hits.into_iter().map(|h| h.text));
    }
    (lines.join("\n"), found)
}

fn ask_schema() -> Value {
    json!({
        "type": "object",
        "required": ["answer"],
        "additionalProperties": false,
        "properties": {
            "answer": { "type": "string" },
            "sources": { "type": "array", "items": { "type": "string" } }
        }
    })
}

/// The person's own AI tools that can answer for a colleague, the colleague's own tool first, then the one
/// chosen in Settings. Fails when the person turned AI help off or none of the tools is installed.
pub fn ask_runner(data_dir: &Path, member_tool: Option<&str>) -> Result<Box<dyn crate::staff::runner::LlmRunner>> {
    use crate::staff::runner::{available_runners_within, command_exists, default_work_dir, runner_name_of, FallbackRunner};
    let settings: Value = fs::read_to_string(data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or(Value::Null);
    if settings.get("aiSource").and_then(Value::as_str) == Some("none") {
        return Err(anyhow!("The person turned AI help off in Crewroom's settings, so nobody can be asked. crew_search still reads the records."));
    }
    let mut list = available_runners_within(&|c| command_exists(c), &default_work_dir(data_dir), Some(ASK_TIMEOUT_MS));
    if list.is_empty() {
        return Err(anyhow!("None of the AI tools that can answer without a window (Claude Code, Codex, Antigravity, Kimi) is installed, so nobody can be asked."));
    }
    let own = member_tool.and_then(runner_name_of);
    let chosen = settings.get("aiTool").and_then(Value::as_str).and_then(runner_name_of);
    list.sort_by_key(|r| if Some(r.name()) == own { 0 } else if Some(r.name()) == chosen { 1 } else { 2 });
    Ok(Box::new(FallbackRunner::new(list)))
}

/// Walks to a colleague's desk and asks them a question. The colleague really works on it: one of the
/// person's AI tools runs as that member, with the member's brief, notes and matching conversations, and
/// its answer comes back. Written down when the visitor arrives and again when the answer is there, so the
/// person watches it happen. A question that cannot be written down is not asked.
pub fn crew_ask(ctx: &Ctx, caller: &Caller, ask: &AskMember, runner_for: &dyn Fn(Option<&str>) -> Result<Box<dyn crate::staff::runner::LlmRunner>>) -> Result<String> {
    use crate::staff::runner::LlmRequest;
    if ask.nested {
        return Ok("You are answering a colleague's question yourself right now, so you cannot ask someone else. Answer from what you were given.".into());
    }
    let s = scope(ctx, caller)?;
    if s.empty {
        return Ok("Crewroom has no crew yet.".into());
    }
    let question = ask.question.trim();
    if question.chars().count() < 3 {
        return Ok("Say what you want to ask, as one clear question.".into());
    }
    let Some((look, target)) = s.find(Some(ask.member)) else {
        return Ok(format!("Nobody on the crew is called \"{}\". The crew:\n{}", ask.member, s.everyone().map(|m| format!("- {} ({})", m.name, m.role)).collect::<Vec<_>>().join("\n")));
    };
    let crew = &look.crew;
    let me = s.me();
    if me.map_or(false, |m| m.id == target.id) {
        return Ok(format!("{} is this conversation's own job: its rules and conversations are already yours (crew_context, crew_search).", target.name));
    }
    if private_to_lead(me, target) {
        return Ok(lead_text(target));
    }
    if me.map_or(false, |m| m.is_lead()) {
        // A question carries what the asker knows to the one asked, without the person approving it first.
        return Ok(format!("The manager does not put questions to colleagues, because a question would carry what you know to them. Read {}'s work with crew_search and crew_read, or hand over a job with crew_assign.", target.name));
    }
    if let Some(room) = locked_out(crew, me, target).filter(|_| !look.foreign) {
        // Their answer would come from the room's work, so the question is not put at all.
        return Ok(locked_text(target, room));
    }
    let runner = match runner_for(target.profile.as_ref().and_then(|p| p.tool.as_deref())) {
        Ok(r) => r,
        Err(e) => return Ok(e.to_string()),
    };
    let there = Ctx { data_dir: look.dir.clone(), home: ctx.home.clone() };
    let index = load_index(&there);
    let hidden = off_limits(crew, &index, look.me());
    let asker = match me {
        Some(m) => format!("{} ({}), a colleague,", m.name, m.role),
        None => "A colleague".to_string(),
    };
    let (material, found) = ask_material(&there, crew, target, question, &index, &hidden);
    let asked = Visit {
        id: Some(format!("q{:x}-{:x}", chrono::Utc::now().timestamp_millis(), std::process::id())),
        to: Some(target.id.clone()),
        ask: crate::rooms::tidy(question),
        why: ask.why.and_then(crate::rooms::tidy),
        ..Default::default()
    };
    let line = s.visit(ctx, caller, look, room_of(crew, target).map_or("", |r| r.id.as_str()), asked);
    crate::rooms::log_visit(&look.dir, &line).map_err(|e| anyhow!("The question could not be written down, so it was not asked: {e}"))?;
    let prompt = format!("# The question\n{question}{}\n\n# What you know\n{material}", ask.why.filter(|w| !w.trim().is_empty()).map(|w| format!("\n\nWhy they ask: {}", w.trim())).unwrap_or_default());
    let got = runner.run_json(&LlmRequest { system: ask_system(target, &asker), prompt, schema: ask_schema() });
    let answer = got.as_ref().ok().and_then(|v| v.get("answer").and_then(Value::as_str)).map(str::trim).filter(|a| !a.is_empty()).map(str::to_string);
    let sources: Vec<String> = got
        .as_ref()
        .ok()
        .and_then(|v| v.get("sources").and_then(Value::as_array))
        .map(|a| a.iter().filter_map(Value::as_str).map(|s| bare_id(s).to_string()).filter(|k| found.contains(k)).collect())
        .unwrap_or_default();
    let failed = match (&answer, &got) {
        (Some(_), _) => None,
        (None, Err(e)) => Some(e.0.clone()),
        (None, Ok(_)) => Some("the answer came back empty".to_string()),
    };
    // The second line closes the question for the person, whether or not an answer came.
    let done = Visit { at: now_iso(), answer: answer.as_deref().and_then(crate::rooms::tidy), failed: failed.as_deref().and_then(crate::rooms::tidy), found: sources.clone(), ..line };
    let _ = crate::rooms::log_visit(&look.dir, &done);
    match answer {
        Some(a) => {
            let cited = if sources.is_empty() { String::new() } else { format!("\n\nFrom {}'s conversations: {}", target.name, sources.iter().map(|k| format!("[{k}]")).collect::<Vec<_>>().join(", ")) };
            Ok(format!(
                "You asked {name}, and the person watched you walk to {name}'s desk in Crewroom. In your answer, say that you asked {name} and what you took from the reply.\n\n## {name} answered\n{a}{cited}",
                name = target.name
            ))
        }
        None => Ok(format!(
            "{} could not answer: {}. The person saw the attempt. crew_search reads the records instead.",
            target.name,
            failed.unwrap_or_default()
        )),
    }
}

// ---------------------------------------------------------------------------------------------
// The manager: handing work to the crew
// ---------------------------------------------------------------------------------------------

/// What the manager is told about its part, in crew_context.
fn lead_brief(ctx: &Ctx, s: &Scope, m: &CrewMember) -> Vec<String> {
    let mut lines = vec![
        format!("## {} is the crew's manager", m.name),
        "You can hand work to the people below with crew_assign. A job starts by itself in Crewroom, unless the person has asked to press Start themselves. After handing one out, tell the person in a sentence whom you gave what. They may be reading from their phone: to show them an image, write its full file path. When they give you several things, keep the list, work through all of it in order and do not stop to ask between steps; ask only what you cannot decide. When the request continues work a colleague already has in a conversation, pass that conversation's id as session, so it is written there. Crewroom writes to you when a job is done or stuck: then check it, hand out the next step, or sum up for the person. You cannot answer a tool's permission question; only the person can.".into(),
        "Give one clear task per job, with what the colleague needs to know and what done looks like. Follow the jobs with crew_jobs and read a colleague's conversation with crew_read. Tell the person what you handed out and to whom.".into(),
        "What you know goes one way: you read the others, nobody can search, read or ask you. Keep it that way: a job's text is the only thing that passes to a colleague, so put in it only what that job needs, never what you learned from another colleague or room unless the person asked you to pass it on. Do not write any of it to global memory or to files outside your own folder.".into(),
        String::new(),
        "Who can take work:".into(),
    ];
    for look in &s.looks {
        for x in look.crew.members.iter().filter(|x| x.id != m.id) {
            let note = if !look.foreign && locked_out(&look.crew, Some(m), x).is_some() { " (in a locked room: cannot be given work)" } else { "" };
            let office = if look.foreign { format!(" (office \"{}\")", look.name) } else { String::new() };
            lines.push(format!("- {} \u{b7} {}{office}{note}", x.name, x.role));
        }
    }
    let open: Vec<_> = crate::jobs::all_jobs(&ctx.data_dir).into_iter().filter(|j| j.from == m.id && j.state.is_open()).collect();
    if !open.is_empty() {
        lines.push(String::new());
        lines.push(format!("Open jobs: {} (at most {} at once). crew_jobs shows them.", open.len(), crate::jobs::MAX_OPEN));
    }
    lines
}

fn name_of(s: &Scope, id: &str) -> String {
    s.everyone().find(|m| m.id == id).map_or_else(|| id.to_string(), |m| m.name.clone())
}

/// The caller as the crew's manager, or the words that say why it is not one.
fn as_lead(s: &Scope) -> std::result::Result<&CrewMember, String> {
    if *STARTED_ASKED {
        return Err("You are answering a colleague's question right now, so you cannot hand out work.".into());
    }
    match s.me() {
        Some(m) if m.is_lead() => Ok(m),
        Some(m) => Err(format!("Only the crew's manager hands out work, and {} is not the manager. The person makes someone the manager in Crewroom, on that member's card.", m.name)),
        None => Err("Crewroom could not tell which crew member this conversation belongs to, so it cannot hand out work from here.".into()),
    }
}

pub struct AssignJob<'a> {
    pub member: &'a str,
    pub task: &'a str,
    pub folder: Option<&'a str>,
    pub why: Option<&'a str>,
    /// A conversation of theirs to carry on.
    pub session: Option<&'a str>,
}

/// Asks for a job to be done by someone on the crew. It is written down and waits: the person starts
/// it in Crewroom, or declines it.
pub fn crew_assign(ctx: &Ctx, caller: &Caller, ask: &AssignJob) -> Result<String> {
    use crate::jobs::{new_id, open_count, write, write_task_file, Job, JobState, MAX_OPEN, MAX_TASK, MIN_TASK};
    let s = scope(ctx, caller)?;
    let me = match as_lead(&s) {
        Ok(m) => m,
        Err(why) => return Ok(why),
    };
    let Some((look, target)) = s.find(Some(ask.member)) else {
        return Ok(format!("Nobody on the crew is called \"{}\". The crew:\n{}", ask.member, s.everyone().filter(|m| m.id != me.id).map(|m| format!("- {} ({})", m.name, m.role)).collect::<Vec<_>>().join("\n")));
    };
    if target.id == me.id {
        return Ok("That is you. Do the work yourself, or hand it to someone else on the crew.".into());
    }
    if let Some(room) = locked_out(&look.crew, Some(me), target).filter(|_| !look.foreign) {
        return Ok(format!("{} works in {}, which is locked: nobody outside it can give them work.", target.name, room.name));
    }
    let task = ask.task.trim();
    let n = task.chars().count();
    if n < MIN_TASK {
        return Ok("Say what is to be done: one clear task, with what the colleague needs to know and what done looks like.".into());
    }
    if n > MAX_TASK {
        return Ok(format!("The task is {n} characters long; a job holds at most {MAX_TASK}. Shorten it, or split it into jobs."));
    }
    let folder = match ask.folder.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) if Path::new(f).is_absolute() && Path::new(f).is_dir() => Some(f.to_string()),
        Some(f) => return Ok(format!("\"{f}\" is not a folder on this computer. Give the full path of an existing folder, or leave it out to use the one {} worked in last.", target.name)),
        None => None,
    };
    if open_count(&ctx.data_dir, &me.id) >= MAX_OPEN {
        return Ok(format!("You have {MAX_OPEN} jobs waiting or at work already, which is as many as you can have. Wait for one to finish (crew_jobs), or take one back with crew_stop."));
    }
    let session = match ask.session.map(|s| s.trim().trim_matches(['[', ']'])).filter(|s| !s.is_empty()) {
        Some(s) => {
            let Some(key) = target.sessions.iter().map(ref_key).find(|k| k == s) else {
                return Ok(format!("[{s}] is not one of {}'s conversations. crew_search and crew_read show theirs with their ids; leave session out to start a new one.", target.name));
            };
            if crate::jobs::all_jobs(&ctx.data_dir).iter().any(|j| j.state.is_open() && j.session.as_deref() == Some(key.as_str())) {
                return Ok("That conversation already has a job waiting or at work. Wait for it (crew_jobs), or take it back with crew_stop.".into());
            }
            Some(key)
        }
        None => None,
    };
    let now = now_iso();
    let job = Job {
        id: new_id(),
        at: now.clone(),
        from: me.id.clone(),
        to: target.id.clone(),
        task: task.to_string(),
        folder,
        why: ask.why.and_then(crate::rooms::tidy),
        session,
        report: None,
        told: false,
        state: JobState::Asked,
        key: None,
        updated: now,
        note: None,
    };
    write_task_file(&ctx.data_dir, &job, &me.name, &target.name).map_err(|e| anyhow!("The task could not be written down, so it was not handed out: {e}"))?;
    write(&ctx.data_dir, &job).map_err(|e| anyhow!("The job could not be written down, so it was not handed out: {e}"))?;
    Ok(format!(
        "Job {id} for {name} is written down. Crewroom shows it to the person and {name} starts on it at once, unless the person has asked to press Start themselves. Tell the person you handed it to {name}. Crewroom writes to you here when it is done or stuck.",
        id = job.id,
        name = target.name
    ))
}

/// The manager's jobs, newest first, with where each one stands.
pub fn crew_jobs(ctx: &Ctx, caller: &Caller) -> Result<String> {
    use crate::jobs::JobState;
    let s = scope(ctx, caller)?;
    let me = match as_lead(&s) {
        Ok(m) => m,
        Err(why) => return Ok(why),
    };
    let mut mine: Vec<_> = crate::jobs::all_jobs(&ctx.data_dir).into_iter().filter(|j| j.from == me.id).collect();
    if mine.is_empty() {
        return Ok("You have not handed out any work yet. crew_assign does.".into());
    }
    mine.reverse();
    let mut lines = vec!["Your jobs, newest first:".to_string()];
    for j in mine.iter().take(15) {
        let conv = j.key.as_deref().filter(|k| !k.starts_with("new:"));
        let state = match (j.state, conv) {
            (JobState::Asked, _) => "waiting for the person to start it".to_string(),
            (JobState::Running, Some(k)) => format!("at work; crew_read [{k}] shows how far it got"),
            (JobState::Running, None) => "just started; its conversation is not written yet".to_string(),
            (JobState::Ended, Some(k)) => format!("its terminal was closed; crew_read [{k}] has the outcome"),
            (JobState::Ended, None) => "its terminal was closed before the conversation was written".to_string(),
            (JobState::Refused, _) => "the person declined it".to_string(),
            (JobState::Withdrawn, _) => "you took it back".to_string(),
            (JobState::Stopping, _) => "being stopped".to_string(),
            (JobState::Stopped, Some(k)) => format!("stopped; crew_read [{k}] shows what was done"),
            (JobState::Stopped, None) => "stopped".to_string(),
            (JobState::Failed, _) => format!("could not be started: {}", j.note.as_deref().unwrap_or("no reason given")),
            (JobState::Done, Some(k)) => format!("done; crew_read [{k}] has the outcome"),
            (JobState::Done, None) => "done".to_string(),
            (JobState::Stuck, Some(k)) => format!("stuck; crew_read [{k}] shows where"),
            (JobState::Stuck, None) => "stuck".to_string(),
        };
        let state = match &j.report {
            Some(r) => format!("{state} (they say: {r})"),
            None => state,
        };
        lines.push(format!("- {} \u{b7} {} \u{b7} {} \u{b7} {}: {}", j.id, name_of(&s, &j.to), date10(Some(&j.at)), state, char_slice(&j.task.replace('\n', " "), 0, 120)));
    }
    Ok(lines.join("\n"))
}

/// Whoever was given a job says how it went. The manager is told by the app.
pub fn crew_report(ctx: &Ctx, caller: &Caller, id: &str, stuck: bool, summary: &str) -> Result<String> {
    use crate::jobs::{get, write, JobState};
    if caller_is_lead(ctx, caller) {
        return Ok("crew_report is for whoever was given a job.".into());
    }
    let Some(mut j) = get(&ctx.data_dir, id.trim()) else {
        return Ok(format!("There is no job {}. The id is in the task you were given.", id.trim()));
    };
    if !matches!(j.state, JobState::Running | JobState::Stuck | JobState::Done) {
        return Ok(format!("Job {} is not at work, so there is nothing to report.", j.id));
    }
    let flat = summary.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return Ok("Say in a few sentences what came of it.".into());
    }
    j.report = Some(char_slice(&flat, 0, 1500).to_string());
    j.state = if stuck { JobState::Stuck } else { JobState::Done };
    j.told = false;
    j.updated = now_iso();
    write(&ctx.data_dir, &j)?;
    Ok("Your manager is told. Nothing more to do with crew_report for this job.".into())
}

/// Takes back a job that has not started, or asks the app to stop one at work.
pub fn crew_stop(ctx: &Ctx, caller: &Caller, id: &str) -> Result<String> {
    use crate::jobs::{advance, get, JobState};
    let s = scope(ctx, caller)?;
    let me = match as_lead(&s) {
        Ok(m) => m,
        Err(why) => return Ok(why),
    };
    let id = id.trim();
    let Some(j) = get(&ctx.data_dir, id).filter(|j| j.from == me.id) else {
        return Ok(format!("You have no job {id}. crew_jobs lists yours."));
    };
    let who = name_of(&s, &j.to);
    match j.state {
        JobState::Asked => {
            advance(&ctx.data_dir, id, &[JobState::Asked], JobState::Withdrawn, None, None)?;
            Ok(format!("Job {id} is taken back before {who} started it."))
        }
        JobState::Running => {
            advance(&ctx.data_dir, id, &[JobState::Running], JobState::Stopping, None, None)?;
            Ok(format!("Crewroom stops {who}'s work on job {id} and closes its terminal. What was done so far stays in the conversation. Tell the person you stopped it."))
        }
        _ => Ok(format!("Job {id} is not at work any more; nothing to stop.")),
    }
}

/// Whether this conversation belongs to the crew's manager, so it is offered the job tools.
fn caller_is_lead(ctx: &Ctx, caller: &Caller) -> bool {
    if *STARTED_ASKED {
        return false;
    }
    let Ok(s) = scope(ctx, caller) else { return false };
    s.me().map_or(false, |m| m.is_lead())
}

/// The tools the crew's manager gets on top of everyone's.
pub fn lead_tools() -> Value {
    json!([
        {
            "name": "crew_assign",
            "description": "Hands a job to someone on the crew. The job waits until the person starts it in Crewroom (or declines it); then that colleague works on it in their own AI tool, in a conversation on the person's desk. One clear task per job.",
            "inputSchema": {
                "type": "object",
                "required": ["member", "task"],
                "properties": {
                    "member": { "type": "string", "description": "Who is to do it: a crew member's name." },
                    "task": { "type": "string", "description": "What to do, with what they need to know and what done looks like. At most 4000 characters." },
                    "folder": { "type": "string", "description": "The full path of the folder to work in. Leave it out to use the one they worked in last." },
                    "why": { "type": "string", "description": "One short line the person will see: what this is needed for." },
                    "session": { "type": "string", "description": "The id of a conversation of theirs to carry on, such as claude-code:1234. Use it when the request continues work they already have in a conversation: what you ask is written into it. Leave it out for new work." }
                }
            }
        },
        {
            "name": "crew_jobs",
            "description": "Lists the jobs you handed out, newest first: waiting, at work or done, with the conversation that holds each one's work.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "crew_stop",
            "description": "Takes back a job that has not started, or stops one at work (its terminal is closed; what was done stays).",
            "inputSchema": { "type": "object", "required": ["job"], "properties": { "job": { "type": "string", "description": "The job's id from crew_jobs or crew_assign." } } }
        }
    ])
}

/// The tools this conversation is offered: everyone's, plus the manager's to the crew's manager.
pub fn tools_for(lead: bool) -> Value {
    let mut all = tools();
    if lead {
        if let (Some(a), Some(b)) = (all.as_array_mut(), lead_tools().as_array()) {
            a.extend(b.iter().cloned());
        }
    }
    all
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
            "description": "Searches the text of this crew member's other conversations, and those of the room they work in, for words, and returns the matching passages with conversation ids. `member` or `everyone` also reach other rooms that are not locked, and the person sees each such look.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string", "description": "A few words to look for." },
                    "member": { "type": "string", "description": "Search this member instead of the current one. They must not be in another, locked room." },
                    "everyone": { "type": "boolean", "description": "Search everyone this conversation reaches: all but other locked rooms." }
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
            "name": "crew_ask",
            "description": "Walks to another crew member's desk and asks them one question. That colleague really works on it: one of the person's AI tools runs as them, with their rules, notes and own conversations, and their answer comes back. It takes up to a few minutes and uses the person's AI plan, and the person watches it happen. Use it when you need that colleague's judgement or a summary of what they know, not for a fact crew_search can look up.",
            "inputSchema": {
                "type": "object",
                "required": ["member", "question"],
                "properties": {
                    "member": { "type": "string", "description": "The crew member to ask, by name." },
                    "question": { "type": "string", "description": "One clear question, with the context the colleague needs to answer it." },
                    "why": { "type": "string", "description": "One short line the person will see: what this is needed for." }
                }
            }
        },
        {
            "name": "crew_report",
            "description": "Tells your manager how a job you were given went. Call it once you are done with it, or when you cannot go on without the person. Only for a job whose id you were given.",
            "inputSchema": {
                "type": "object",
                "required": ["job", "status", "summary"],
                "properties": {
                    "job": { "type": "string", "description": "The job's id, from the task you were given." },
                    "status": { "type": "string", "enum": ["done", "stuck"] },
                    "summary": { "type": "string", "description": "What you did and what is left, or what you need from the person. A few sentences." }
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
        "crew_ask" => crew_ask(
            ctx,
            caller,
            &AskMember { member: &str_or_empty(arg("member")), question: &str_or_empty(arg("question")), why: opt_str("why"), nested: *STARTED_ASKED },
            &|tool| {
                // The tool that answers starts from this process, so it inherits the mark and cannot ask on.
                std::env::set_var(ASKED_ENV, "1");
                ask_runner(&ctx.data_dir, tool)
            },
        ),
        "crew_assign" => crew_assign(ctx, caller, &AssignJob { member: &str_or_empty(arg("member")), task: &str_or_empty(arg("task")), folder: opt_str("folder"), why: opt_str("why"), session: opt_str("session") }),
        "crew_report" => crew_report(ctx, caller, &str_or_empty(arg("job")), arg("status").and_then(Value::as_str) == Some("stuck"), &str_or_empty(arg("summary"))),
        "crew_jobs" => crew_jobs(ctx, caller),
        "crew_stop" => crew_stop(ctx, caller, &str_or_empty(arg("job"))),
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
        Some("tools/list") => reply(id, json!({ "tools": tools_for(caller_is_lead(ctx, caller)) })),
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
            private: false,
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
        for name in ["crew_context", "crew_members", "crew_search", "crew_read"] {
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
        assert_eq!(init["result"]["serverInfo"], json!({"name":"crewroom","version":"0.4.0"}));
        assert_eq!(init["result"]["instructions"], INSTRUCTIONS);
        let init = call(json!({"jsonrpc":"2.0","id":"x","method":"initialize"})).unwrap();
        assert_eq!(init["id"], "x");
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");

        assert_eq!(call(json!({"jsonrpc":"2.0","id":2,"method":"ping"})).unwrap()["result"], json!({}));

        let list = call(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"})).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["crew_context", "crew_search", "crew_read", "crew_members", "crew_ask", "crew_report"]);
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
    fn make_lead(f: &Fixture, id: &str) {
        let mut crew = load_crew(&f.ctx.data_dir).unwrap();
        let lead = crew.members.iter_mut().find(|m| m.id == id).unwrap();
        lead.set_lead(true);
        // The manager is known by its own folder, never by a folder's name.
        lead.set_work_folders(&["D:\\Projects\\storyapp".to_string()]);
        save_crew(&f.ctx.data_dir, &crew).unwrap();
    }

    #[test]
    fn what_the_manager_knows_reaches_nobody_else() {
        let f = fixture();
        make_lead(&f, "ada");
        let bo = Caller { ppid: 1, cwd: r"D:\Projects\game".into(), session: None };
        let stranger = Caller { ppid: 1, cwd: r"D:\Elsewhere\storyapp".into(), session: None };
        let search = |who: &Caller, member: Option<&str>, everyone| crew_search(&f.ctx, who, "paywall subscriptions", member, everyone).unwrap();
        for who in [&bo, &stranger] {
            for out in [
                crew_context(&f.ctx, who, Some("Ada")).unwrap(),
                search(who, Some("Ada"), false),
                search(who, None, true),
                crew_read(&f.ctx, who, "claude-code:a1", None, None).unwrap(),
                crew_read(&f.ctx, who, "Paywall", None, None).unwrap(),
                crew_ask(&f.ctx, who, &AskMember { member: "Ada", question: "What about the paywall?", why: None, nested: false }, &|_| unreachable!("nobody is run")).unwrap(),
            ] {
                assert!(!out.contains("copy about subscriptions") && !out.contains("half done") && !out.contains("Keep it short"), "{out}");
            }
        }
        // It stays private after the conversation is someone else's: the archive remembers whose it was.
        let index_file = archive_dir(&f.ctx.data_dir).join("index.json");
        let mut index: Value = serde_json::from_str(&fs::read_to_string(&index_file).unwrap()).unwrap();
        index["sessions"]["claude-code:a1"]["private"] = json!(true);
        fs::write(&index_file, index.to_string()).unwrap();
        let mut crew = load_crew(&f.ctx.data_dir).unwrap();
        let moved = crew.members[0].sessions.remove(0);
        crew.members[1].sessions.push(moved);
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        assert!(!crew_read(&f.ctx, &bo, "claude-code:a1", None, None).unwrap().contains("copy about subscriptions"));
        assert!(!search(&bo, None, false).contains("copy about subscriptions"));
    }

    #[test]
    fn the_manager_reads_others_but_puts_no_questions_to_them() {
        let f = fixture();
        make_lead(&f, "ada");
        assert!(crew_search(&f.ctx, &f.caller, "Menu", Some("Bo"), false).unwrap().contains("[codex:b1]"));
        let asked = crew_ask(&f.ctx, &f.caller, &AskMember { member: "Bo", question: "How are the menus?", why: None, nested: false }, &|_| unreachable!("nobody is run")).unwrap();
        assert!(asked.starts_with("The manager does not put questions"), "{asked}");
    }

    fn assign(f: &Fixture, who: &Caller, member: &str, task: &str, folder: Option<&str>) -> String {
        crew_assign(&f.ctx, who, &AssignJob { member, task, folder, why: Some("the menu needs it"), session: None }).unwrap()
    }

    #[test]
    fn only_the_manager_is_offered_and_can_use_the_job_tools() {
        let f = fixture();
        let names = |caller: &Caller| -> Vec<String> {
            let list = handle_request(&f.ctx, caller, &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
            list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
        };
        assert!(!names(&f.caller).iter().any(|n| n == "crew_assign"));
        let t = assign(&f, &f.caller, "Bo", "Fix the menu buttons on the start screen", None);
        assert!(t.starts_with("Only the crew's manager hands out work, and Ada is not the manager."), "{t}");
        assert!(crate::jobs::all_jobs(&f.ctx.data_dir).is_empty());
        assert!(!crew_context(&f.ctx, &f.caller, None).unwrap().contains("crew's manager"));

        make_lead(&f, "ada");
        assert_eq!(names(&f.caller)[6..], ["crew_assign", "crew_jobs", "crew_stop"]);
        let ctx = crew_context(&f.ctx, &f.caller, None).unwrap();
        assert!(ctx.contains("## Ada is the crew's manager") && ctx.contains("- Bo \u{b7} Game Programmer"), "{ctx}");
        let bo = Caller { ppid: 1, cwd: r"D:\Projects\game".into(), session: None };
        assert!(!names(&bo).iter().any(|n| n == "crew_assign"));
    }

    #[test]
    fn a_job_can_carry_on_a_conversation_and_its_worker_reports_back() {
        use crate::jobs::{advance, all_jobs, session_prompt, JobState};
        let f = fixture();
        make_lead(&f, "ada");
        let crew = load_crew(&f.ctx.data_dir).unwrap();
        let key = ref_key(&crew.members.iter().find(|m| m.id == "bo").unwrap().sessions[0]);
        let ask = |session: &str| {
            crew_assign(&f.ctx, &f.caller, &AssignJob { member: "Bo", task: "Add the Start button to the phone page", folder: None, why: None, session: Some(session) }).unwrap()
        };
        assert!(ask("claude-code:nobodys").contains("is not one of Bo's conversations"));
        assert!(ask(&format!("[{key}]")).contains("is written down"));
        assert!(ask(&key).contains("already has a job"));
        let j = all_jobs(&f.ctx.data_dir)[0].clone();
        assert_eq!(j.session.as_deref(), Some(key.as_str()));
        let typed = session_prompt("Ada", &j);
        assert!(typed.starts_with("Ada (your manager) passes this on") && typed.contains("Add the Start button") && typed.contains(&j.id), "{typed}");

        let bo = Caller { ppid: 1, cwd: r"D:\Projects\game".into(), session: None };
        let report = |who: &Caller, id: &str, stuck, text: &str| crew_report(&f.ctx, who, id, stuck, text).unwrap();
        assert!(report(&bo, &j.id, false, "done").contains("not at work"), "not started yet");
        advance(&f.ctx.data_dir, &j.id, &[JobState::Asked], JobState::Running, Some(&key), None).unwrap();
        assert!(report(&bo, "j-none", false, "done").contains("There is no job"));
        assert!(report(&f.caller, &j.id, false, "done").contains("whoever was given a job"), "not the manager");
        assert!(report(&bo, &j.id, false, "  ").contains("what came of it"));
        assert!(report(&bo, &j.id, true, "I need the\nsigning key.").starts_with("Your manager is told"));
        let now = all_jobs(&f.ctx.data_dir)[0].clone();
        assert_eq!((now.state, now.report.as_deref(), now.told), (JobState::Stuck, Some("I need the signing key."), false));
        assert!(report(&bo, &j.id, false, "Button added, tests pass.").starts_with("Your manager is told"));
        assert_eq!(all_jobs(&f.ctx.data_dir)[0].state, JobState::Done);
        let list = crew_jobs(&f.ctx, &f.caller).unwrap();
        assert!(list.contains("done; crew_read") && list.contains("Button added, tests pass."), "{list}");
    }

    #[test]
    fn the_manager_asks_and_the_job_waits_for_the_person() {
        let f = fixture();
        make_lead(&f, "ada");
        assert_eq!(assign(&f, &f.caller, "Nobody", "Fix the menu buttons", None).lines().next().unwrap(), "Nobody on the crew is called \"Nobody\". The crew:");
        assert!(assign(&f, &f.caller, "Ada", "Fix the menu buttons", None).starts_with("That is you."));
        assert!(assign(&f, &f.caller, "Bo", "fix", None).starts_with("Say what is to be done"));
        assert!(assign(&f, &f.caller, "Bo", &"x".repeat(crate::jobs::MAX_TASK + 1), None).contains("at most 4000"));
        assert!(assign(&f, &f.caller, "Bo", "Fix the menu buttons", Some(r"relative\folder")).contains("is not a folder on this computer"));

        let folder = f.ctx.home.clone().unwrap();
        let t = assign(&f, &f.caller, "bo", "Fix the menu buttons on the start screen", Some(&folder.to_string_lossy()));
        assert!(t.contains("for Bo is written down. Crewroom shows it to the person"), "{t}");
        let jobs = crate::jobs::all_jobs(&f.ctx.data_dir);
        assert_eq!(jobs.len(), 1);
        let j = &jobs[0];
        assert_eq!((j.from.as_str(), j.to.as_str(), j.state), ("ada", "bo", crate::jobs::JobState::Asked));
        assert_eq!(j.why.as_deref(), Some("the menu needs it"));
        let file = fs::read_to_string(crate::jobs::task_file(&f.ctx.data_dir, &j.id)).unwrap();
        assert!(file.contains("# Task from Ada") && file.contains("Fix the menu buttons on the start screen"));
        let list = crew_jobs(&f.ctx, &f.caller).unwrap();
        assert!(list.contains(&format!("- {} \u{b7} Bo \u{b7}", j.id)) && list.contains("waiting for the person to start it"), "{list}");

        // At most a few open at once.
        assign(&f, &f.caller, "Bo", "Second job for the menu", None);
        assign(&f, &f.caller, "Bo", "Third job for the menu", None);
        assert!(assign(&f, &f.caller, "Bo", "Fourth job for the menu", None).contains("as many as you can have"));

        // Taking one back frees a place; a job at work is asked to stop.
        assert!(crew_stop(&f.ctx, &f.caller, &j.id).unwrap().contains("taken back"));
        assert!(crew_stop(&f.ctx, &f.caller, &j.id).unwrap().contains("not at work any more"));
        assert!(crew_stop(&f.ctx, &f.caller, "j-none").unwrap().contains("You have no job"));
        let second = crate::jobs::all_jobs(&f.ctx.data_dir)[1].id.clone();
        crate::jobs::advance(&f.ctx.data_dir, &second, &[crate::jobs::JobState::Asked], crate::jobs::JobState::Running, Some("codex:b1"), None).unwrap();
        assert!(crew_stop(&f.ctx, &f.caller, &second).unwrap().contains("closes its terminal"));
        assert_eq!(crate::jobs::get(&f.ctx.data_dir, &second).unwrap().state, crate::jobs::JobState::Stopping);
        assert!(crew_jobs(&f.ctx, &f.caller).unwrap().contains("being stopped"));

        // Bo cannot stop or list Ada's jobs.
        let bo = Caller { ppid: 1, cwd: r"D:\Projects\game".into(), session: None };
        assert!(crew_stop(&f.ctx, &bo, &second).unwrap().starts_with("Only the crew's manager"));
    }

    #[test]
    fn a_locked_room_cannot_be_given_work() {
        let (f, _) = with_room();
        let crew = load_crew(&f.ctx.data_dir).unwrap();
        let crew = crate::rooms::lock_room(&crew, "game-studio", true, None).unwrap();
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        make_lead(&f, "ada");
        assert!(assign(&f, &f.caller, "Bo", "Fix the menu buttons", None).contains("which is locked"));
        assert!(crew_context(&f.ctx, &f.caller, None).unwrap().contains("- Bo \u{b7} Game Programmer (in a locked room: cannot be given work)"));
        assert!(crate::jobs::all_jobs(&f.ctx.data_dir).is_empty());
    }

    fn with_room() -> (Fixture, Caller) {
        let f = fixture();
        let crew = load_crew(&f.ctx.data_dir).unwrap();
        let (crew, id) = crate::rooms::add_room(&crew, "Game Studio", None).unwrap();
        let crew = crate::rooms::seat_member(&crew, "bo", Some(&id), None).unwrap();
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        let bo = Caller { ppid: 1, cwd: "D:\\Projects\\game".into(), session: None };
        (f, bo)
    }

    fn seen(f: &Fixture) -> Vec<Visit> {
        crate::rooms::recent_visits(&f.ctx.data_dir, 10)
    }

    fn lock(f: &Fixture) {
        let crew = load_crew(&f.ctx.data_dir).unwrap();
        save_crew(&f.ctx.data_dir, &crate::rooms::lock_room(&crew, "game-studio", true, None).unwrap()).unwrap();
    }

    fn lost() -> Caller {
        Caller { ppid: 1, cwd: "C:\\nowhere".into(), session: None }
    }

    #[test]
    fn an_open_room_is_read_from_outside_and_every_look_is_written_down() {
        let (f, bo) = with_room();
        let ada = &f.caller;
        // Inside, nothing is a trip.
        assert!(crew_search(&f.ctx, &bo, "menu", None, false).unwrap().starts_with("## [codex:b1]"));
        assert!(crew_read(&f.ctx, &bo, "codex:b1", Some("start"), None).unwrap().starts_with("# Menu"));
        assert!(seen(&f).is_empty());
        // Outside: searching everyone, naming the member and reading in full all work, each one a trip.
        assert!(crew_search(&f.ctx, ada, "menu", None, true).unwrap().contains("## [codex:b1]"));
        assert!(crew_search(&f.ctx, ada, "menu", Some("bo"), false).unwrap().starts_with("## [codex:b1]"));
        assert!(crew_read(&f.ctx, ada, "codex:b1", Some("start"), None).unwrap().starts_with("# Menu"));
        let log = seen(&f);
        assert_eq!(log.len(), 3);
        assert_eq!((log[0].from.as_deref(), log[0].from_room.as_deref(), log[0].room.as_str()), (Some("ada"), None, "game-studio"));
        assert_eq!((log[0].query.as_deref(), log[0].found.clone()), (Some("menu"), vec!["codex:b1".to_string()]));
        assert_eq!((log[2].read.as_deref(), log[2].query.as_deref()), (Some("codex:b1"), None));
        // Finding nothing over there hands nothing over, so nothing is written down.
        crew_search(&f.ctx, ada, "zebra", None, true).unwrap();
        assert_eq!(seen(&f).len(), 3);
        // A conversation nobody could place is written down as nobody's.
        assert!(crew_read(&f.ctx, &lost(), "codex:b1", Some("start"), None).unwrap().contains("Menu"));
        assert_eq!(seen(&f).last().unwrap().from, None);
        // The room's notes come along when they speak of what is asked.
        let notes = archive_dir(&f.ctx.data_dir).join("notes").join("rooms");
        fs::create_dir_all(&notes).unwrap();
        fs::write(notes.join("game-studio.md"), "# Game Studio\n\nAll shaders are written for URP.\n").unwrap();
        let t = crew_search(&f.ctx, ada, "shaders", None, true).unwrap();
        assert!(t.contains("## Room notes of Game Studio\n# Game Studio\n\nAll shaders are written for URP."), "{t}");
        assert!(seen(&f).last().unwrap().notes);
        // Asking for someone's page from outside is a trip too.
        let n = seen(&f).len();
        crew_context(&f.ctx, ada, Some("bo")).unwrap();
        assert_eq!((seen(&f).len(), seen(&f).last().unwrap().read.as_deref()), (n + 1, Some("Bo")));
        assert!(crew_context(&f.ctx, &bo, None).unwrap().contains("### Room notes (kept by the person for everyone in this room)\n# Game Studio"));
        // The room is listed as open, and context has no section about closed rooms.
        assert!(!crew_context(&f.ctx, ada, None).unwrap().contains("## Other rooms"));
        assert!(crew_members(&f.ctx, ada).unwrap().starts_with("## Room \u{b7} Game Studio (open)\n- Bo"));
        // What cannot be written down is not handed over.
        fs::remove_file(crate::rooms::visits_file(&f.ctx.data_dir)).unwrap();
        fs::create_dir_all(crate::rooms::visits_file(&f.ctx.data_dir)).unwrap();
        for r in [crew_read(&f.ctx, ada, "codex:b1", None, None), crew_search(&f.ctx, ada, "menu", None, true), crew_context(&f.ctx, ada, Some("bo"))] {
            assert!(r.unwrap_err().to_string().starts_with("The visit could not be written down"));
        }
    }

    #[test]
    fn a_locked_room_cannot_be_looked_into_or_asked_and_leaves_no_trace() {
        let (f, bo) = with_room();
        lock(&f);
        let ada = &f.caller;
        let locked = "Bo works in the room \"Game Studio\", which is locked: only the people in it can see its work.";
        for who in [ada, &lost()] {
            let r = ask(&f, who, "Bo", "How are the menu buttons built?", Ok(json!({"answer": "With one prefab."})));
            assert!(r.text.starts_with(locked) && r.heard.is_empty() && r.tools.is_empty(), "{}", r.text);
            assert!(crew_search(&f.ctx, who, "menu", Some("bo"), false).unwrap().starts_with(locked));
            assert_eq!(crew_read(&f.ctx, who, "codex:b1", None, None).unwrap(), format!("{locked} Crewroom does not look in there or ask anyone in it for this conversation. If the task needs something from it, tell the person."));
            assert!(crew_context(&f.ctx, who, Some("bo")).unwrap().starts_with(locked));
            assert!(!crew_search(&f.ctx, who, "menu", None, true).unwrap().contains("[codex:b1]"));
        }
        assert!(seen(&f).is_empty());
        // Outside, the room shows as locked, without who works there.
        let ctx = crew_context(&f.ctx, ada, None).unwrap();
        assert!(ctx.ends_with("## Locked rooms\n- Game Studio: locked\nNobody outside a locked room can see its work or ask anyone in it.") && !ctx.contains("Bo"), "{ctx}");
        let listed = crew_members(&f.ctx, ada).unwrap();
        assert!(listed.starts_with("## Room \u{b7} Game Studio (locked: private to the people in it)\n## Common area") && !listed.contains("Bo"), "{listed}");
        assert!(crew_search(&f.ctx, ada, "menu", None, true).unwrap().ends_with("\n\nNot searched, locked rooms (nobody outside can look in): Game Studio."));
        // Inside, nothing changes, and the room knows it is locked.
        assert!(crew_search(&f.ctx, &bo, "menu", None, false).unwrap().starts_with("## [codex:b1]"));
        assert!(crew_context(&f.ctx, &bo, None).unwrap().contains("## Their room \u{b7} Game Studio\nThe room is locked: nobody outside it can look in or ask anyone here.\n"));
        assert!(crew_members(&f.ctx, &bo).unwrap().starts_with("## Room \u{b7} Game Studio (this conversation's room)\n- Bo"));
        let r = ask(&f, &bo, "Ada", "Is the paywall copy finished?", Ok(json!({"answer": "Half done."})));
        assert!(r.text.ends_with("## Ada answered\nHalf done."), "{}", r.text);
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
        assert!(seen(&f).is_empty());
    }

    /// A stand-in for the AI tool that answers as a colleague: it keeps what it was asked and replies as told.
    struct Colleague {
        reply: std::result::Result<Value, String>,
        heard: std::sync::Arc<std::sync::Mutex<Vec<crate::staff::runner::LlmRequest>>>,
    }
    impl crate::staff::runner::LlmRunner for Colleague {
        fn name(&self) -> &str {
            "fake"
        }
        fn run_json(&self, req: &crate::staff::runner::LlmRequest) -> std::result::Result<Value, crate::staff::runner::RunnerError> {
            self.heard.lock().unwrap().push(req.clone());
            self.reply.clone().map_err(crate::staff::runner::RunnerError::new)
        }
    }

    struct Asked {
        text: String,
        heard: Vec<crate::staff::runner::LlmRequest>,
        tools: Vec<Option<String>>,
    }

    fn ask(f: &Fixture, who: &Caller, member: &str, question: &str, reply: std::result::Result<Value, &str>) -> Asked {
        let heard = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let tools = std::sync::Mutex::new(vec![]);
        let text = crew_ask(&f.ctx, who, &AskMember { member, question, why: Some("for the menu work"), nested: false }, &|tool| {
            tools.lock().unwrap().push(tool.map(str::to_string));
            Ok(Box::new(Colleague { reply: reply.clone().map_err(str::to_string), heard: heard.clone() }))
        })
        .unwrap();
        let heard = heard.lock().unwrap().clone();
        Asked { text, heard, tools: tools.into_inner().unwrap() }
    }

    #[test]
    fn asking_a_colleague_runs_them_with_what_they_know_and_is_written_down_twice() {
        let (f, bo) = with_room();
        let ada = &f.caller;
        let seen = || crate::rooms::recent_visits(&f.ctx.data_dir, 10);
        let r = ask(&f, ada, "Bo", "How are the menu buttons built?", Ok(json!({"answer": "  With one prefab, see [codex:b1].  ", "sources": ["[codex:b1]", "codex:made-up"]})));
        // The colleague was run once, as Bo, told who asks, and given Bo's own work and nothing of Ada's.
        assert_eq!(r.heard.len(), 1);
        assert_eq!(r.tools, vec![None]);
        let (system, prompt) = (&r.heard[0].system, &r.heard[0].prompt);
        assert!(system.starts_with("You are Bo, a member of the person's crew in Crewroom. Your job: Game Programmer. Ada (Story Writer), a colleague, came to your desk"), "{system}");
        assert!(prompt.starts_with("# The question\nHow are the menu buttons built?\n\nWhy they ask: for the menu work\n\n# What you know\n# Bo \u{b7} Game Programmer"), "{prompt}");
        assert!(prompt.contains("## Passages from your conversations that match the question\n## [codex:b1]") && prompt.contains("- [codex:b1] 2026-10-01"), "{prompt}");
        assert!(!prompt.contains("claude-code:a1") && !prompt.to_lowercase().contains("paywall"), "{prompt}");
        assert_eq!(r.heard[0].schema["required"], json!(["answer"]));
        // The asker gets the answer, with only the sources the colleague was really handed.
        assert!(r.text.starts_with("You asked Bo, and the person watched you walk to Bo's desk in Crewroom."), "{}", r.text);
        assert!(r.text.ends_with("## Bo answered\nWith one prefab, see [codex:b1].\n\nFrom Bo's conversations: [codex:b1]"), "{}", r.text);
        // Two lines under one id: the arrival, then the answer.
        let log = seen();
        assert_eq!(log.len(), 2);
        assert!(log[0].id.is_some() && log[0].id == log[1].id);
        assert_eq!((log[0].from.as_deref(), log[0].to.as_deref(), log[0].room.as_str(), log[0].from_room.as_deref()), (Some("ada"), Some("bo"), "game-studio", None));
        assert_eq!((log[0].ask.as_deref(), log[0].why.as_deref(), log[0].answer.as_deref()), (Some("How are the menu buttons built?"), Some("for the menu work"), None));
        assert_eq!((log[1].answer.as_deref(), log[1].failed.as_deref(), log[1].found.clone()), (Some("With one prefab, see [codex:b1]."), None, vec!["codex:b1".to_string()]));
        assert_eq!(log[1].ask, log[0].ask);

        // A colleague in the common area is asked the same way; the line names no room. Their own tool goes first.
        let mut crew = load_crew(&f.ctx.data_dir).unwrap();
        crew.members.iter_mut().find(|m| m.id == "ada").unwrap().profile.as_mut().unwrap().tool = Some("codex".into());
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        let r = ask(&f, &bo, "ada", "Is the paywall copy finished?", Ok(json!({"answer": "Half done."})));
        assert_eq!(r.tools, vec![Some("codex".to_string())]);
        assert!(r.heard[0].system.contains("You are Ada") && r.heard[0].system.contains("Bo (Game Programmer), a colleague,"));
        assert!(r.heard[0].prompt.contains("## Rules (approved by the person)\n- Keep it short") && r.heard[0].prompt.contains("Paywall is half done."));
        assert!(r.text.ends_with("## Ada answered\nHalf done."), "{}", r.text);
        let log = seen();
        assert_eq!((log[2].room.as_str(), log[2].from_room.as_deref(), log[2].to.as_deref()), ("", Some("game-studio"), Some("ada")));
        // A conversation nobody could place may ask too.
        let lost = Caller { ppid: 1, cwd: "C:\\nowhere".into(), session: None };
        let r = ask(&f, &lost, "Bo", "Which menu?", Ok(json!({"answer": "The main one."})));
        assert!(r.heard[0].system.contains("A colleague came to your desk"));
        assert_eq!(seen().last().unwrap().from, None);
    }

    #[test]
    fn a_question_that_gets_no_answer_is_closed_and_one_that_cannot_be_asked_leaves_no_trace() {
        let (f, bo) = with_room();
        let ada = &f.caller;
        let seen = || crate::rooms::recent_visits(&f.ctx.data_dir, 10);
        // The tool failed, or answered nothing: the person still sees how it ended.
        let r = ask(&f, ada, "Bo", "How are the menu buttons built?", Err("codex did not answer within 240 s"));
        assert_eq!(r.text, "Bo could not answer: codex did not answer within 240 s. The person saw the attempt. crew_search reads the records instead.");
        let r = ask(&f, &bo, "Ada", "Is the paywall done?", Ok(json!({"answer": "   "})));
        assert_eq!(r.text, "Ada could not answer: the answer came back empty. The person saw the attempt. crew_search reads the records instead.");
        let log = seen();
        assert_eq!(log.len(), 4);
        assert_eq!((log[1].failed.as_deref(), log[1].answer.as_deref()), (Some("codex did not answer within 240 s"), None));
        assert_eq!(log[3].failed.as_deref(), Some("the answer came back empty"));
        // None of these reach the colleague or the log.
        for (who, member, question, starts) in [
            (ada, "Zed", "How are the menus built?", "Nobody on the crew is called \"Zed\". The crew:\n- Ada (Story Writer)\n- Bo (Game Programmer)"),
            (ada, "Ada", "How is the paywall?", "Ada is this conversation's own job"),
            (ada, "Bo", " ? ", "Say what you want to ask"),
        ] {
            let r = ask(&f, who, member, question, Ok(json!({"answer": "x"})));
            assert!(r.text.starts_with(starts), "{}", r.text);
            assert!(r.heard.is_empty());
        }
        // Someone who is answering a question cannot pass it on.
        let none = |_: Option<&str>| -> Result<Box<dyn crate::staff::runner::LlmRunner>> { panic!("no tool may be started") };
        let nested = crew_ask(&f.ctx, ada, &AskMember { member: "Bo", question: "How are the menus built?", why: None, nested: true }, &none).unwrap();
        assert!(nested.starts_with("You are answering a colleague's question yourself right now"));
        // With AI help off, or no tool to run, the reason is passed on.
        let off = crew_ask(&f.ctx, ada, &AskMember { member: "Bo", question: "How are the menus built?", why: None, nested: false }, &|_| Err(anyhow!("No tool."))).unwrap();
        assert_eq!(off, "No tool.");
        assert_eq!(seen().len(), 4);
        fs::write(f.ctx.data_dir.join("settings.json"), r#"{"aiSource":"none","aiTool":"codex"}"#).unwrap();
        let err = ask_runner(&f.ctx.data_dir, Some("claude")).err().unwrap().to_string();
        assert!(err.starts_with("The person turned AI help off in Crewroom's settings"), "{err}");
        // A question that cannot be written down is not asked.
        fs::remove_file(crate::rooms::visits_file(&f.ctx.data_dir)).unwrap();
        fs::create_dir_all(crate::rooms::visits_file(&f.ctx.data_dir)).unwrap();
        let heard = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let h = heard.clone();
        let err = crew_ask(&f.ctx, ada, &AskMember { member: "Bo", question: "How are the menus built?", why: None, nested: false }, &move |_| Ok(Box::new(Colleague { reply: Ok(json!({"answer": "x"})), heard: h.clone() })))
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("The question could not be written down, so it was not asked"), "{err}");
        assert!(heard.lock().unwrap().is_empty());
    }
    /// Ada stays in the first office; Bo and Bo's archive are in a second one, "Studio".
    fn two_offices(open: bool) -> (Fixture, PathBuf, Caller) {
        let f = fixture();
        let root = f.ctx.data_dir.clone();
        let id = crate::offices::create_office(&root, "Studio").unwrap();
        let dir = crate::offices::office_dir(&root, &id);
        let mut crew = load_crew(&root).unwrap();
        let bo = crew.members.remove(1);
        save_crew(&root, &crew).unwrap();
        let mut studio = empty_crew(None);
        studio.members.push(bo);
        save_crew(&dir, &studio).unwrap();
        fs::create_dir_all(archive_dir(&dir).join("codex")).unwrap();
        fs::rename(archive_dir(&root).join("codex").join("b1.md"), archive_dir(&dir).join("codex").join("b1.md")).unwrap();
        let index = json!({"version": 1, "sessions": {"codex:b1": {"file": "codex/b1.md", "stamp": "s", "tool": "codex", "title": "Menu buttons", "startedAt": "2026-10-01T10:00:00Z"}}});
        fs::write(archive_dir(&dir).join("index.json"), index.to_string()).unwrap();
        // A move takes the conversation out of the office it left.
        let mut left: Value = serde_json::from_str(&fs::read_to_string(archive_dir(&root).join("index.json")).unwrap()).unwrap();
        left["sessions"].as_object_mut().unwrap().remove("codex:b1");
        fs::write(archive_dir(&root).join("index.json"), left.to_string()).unwrap();
        crate::offices::set_open(&root, &id, open).unwrap();
        (f, dir, Caller { ppid: 1, cwd: "D:\\Projects\\game".into(), session: None })
    }

    fn visits(dir: &Path) -> Vec<Visit> {
        crate::rooms::recent_visits(dir, 10)
    }

    #[test]
    fn a_closed_office_is_invisible_to_every_tool() {
        let (f, dir, bo) = two_offices(false);
        let ada = &f.caller;
        assert!(!crew_members(&f.ctx, ada).unwrap().contains("Bo"));
        assert!(!crew_context(&f.ctx, ada, Some("bo")).unwrap().contains("Game Programmer"));
        assert!(crew_search(&f.ctx, ada, "menu", None, true).unwrap().starts_with("Nothing found"));
        assert!(!crew_search(&f.ctx, ada, "menu", Some("bo"), false).unwrap().contains("codex:b1"));
        assert!(crew_read(&f.ctx, ada, "codex:b1", None, None).unwrap().starts_with("No archived conversation matches"));
        let r = ask(&f, ada, "Bo", "How are the menu buttons built?", Ok(json!({"answer": "x"})));
        assert!(r.text.starts_with("Nobody on the crew is called") && r.heard.is_empty());
        assert!(visits(&dir).is_empty() && visits(&f.ctx.data_dir).is_empty());
        // Inside, Bo works as before.
        assert!(crew_context(&f.ctx, &bo, None).unwrap().starts_with("This conversation belongs to Bo"));
        assert!(crew_read(&f.ctx, &bo, "codex:b1", Some("start"), None).unwrap().starts_with("# Menu"));
        assert!(!crew_members(&f.ctx, &bo).unwrap().contains("Ada"));
        assert!(crew_read(&f.ctx, &bo, "claude-code:a1", None, None).unwrap().starts_with("No archived conversation matches"));
    }

    #[test]
    fn a_copy_left_behind_in_another_archive_stays_closed() {
        let (f, dir, _) = two_offices(false);
        // The first office archived the conversation before it was the Studio's.
        let root = archive_dir(&f.ctx.data_dir);
        fs::copy(archive_dir(&dir).join("codex").join("b1.md"), root.join("codex").join("b1.md")).unwrap();
        let mut index: Value = serde_json::from_str(&fs::read_to_string(root.join("index.json")).unwrap()).unwrap();
        index["sessions"]["codex:b1"] = json!({"file": "codex/b1.md", "stamp": "s", "tool": "codex", "title": "Menu buttons"});
        fs::write(root.join("index.json"), index.to_string()).unwrap();
        for id in ["codex:b1", "b1", "Menu buttons"] {
            assert!(crew_read(&f.ctx, &f.caller, id, None, None).unwrap().starts_with("No archived conversation matches"), "{id}");
        }
    }

    #[test]
    fn an_open_office_is_searched_and_the_look_is_written_in_its_log() {
        let (f, dir, _) = two_offices(true);
        let ada = &f.caller;
        assert!(crew_members(&f.ctx, ada).unwrap().contains("Bo"));
        assert!(crew_search(&f.ctx, ada, "menu", None, true).unwrap().contains("## [codex:b1]"));
        assert!(crew_read(&f.ctx, ada, "codex:b1", Some("start"), None).unwrap().starts_with("# Menu"));
        assert!(crew_context(&f.ctx, ada, Some("bo")).unwrap().contains("Game Programmer"));
        let log = visits(&dir);
        assert_eq!(log.len(), 3);
        assert!(log.iter().all(|v| v.from.as_deref() == Some("ada") && v.from_office.as_deref() == Some("Main office") && v.from_name.is_some()));
        assert!(visits(&f.ctx.data_dir).is_empty());
    }

    #[test]
    fn a_locked_room_in_an_open_office_stays_closed() {
        let (f, dir, _) = two_offices(true);
        let crew = load_crew(&dir).unwrap();
        let (crew, id) = crate::rooms::add_room(&crew, "Vault", None).unwrap();
        let crew = crate::rooms::seat_member(&crew, "bo", Some(&id), None).unwrap();
        save_crew(&dir, &crate::rooms::lock_room(&crew, &id, true, None).unwrap()).unwrap();
        assert!(crew_read(&f.ctx, &f.caller, "codex:b1", None, None).unwrap().starts_with("No archived conversation matches"));
        assert!(!crew_members(&f.ctx, &f.caller).unwrap().contains("Bo"));
    }

    #[test]
    fn a_look_into_another_office_that_cannot_be_written_down_does_not_happen() {
        let (f, dir, _) = two_offices(true);
        fs::create_dir_all(crate::rooms::visits_file(&dir)).unwrap();
        for r in [crew_read(&f.ctx, &f.caller, "codex:b1", None, None), crew_search(&f.ctx, &f.caller, "menu", None, true), crew_context(&f.ctx, &f.caller, Some("bo"))] {
            assert!(r.unwrap_err().to_string().starts_with("The visit could not be written down"));
        }
    }

    #[test]
    fn a_job_cannot_be_given_into_a_closed_office() {
        let (f, _, _) = two_offices(false);
        let mut crew = load_crew(&f.ctx.data_dir).unwrap();
        crew.members[0].set_lead(true);
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        let job = AssignJob { member: "Bo", task: "Check that the menu buttons still open.", folder: None, why: None, session: None };
        let ada = Caller { ppid: 1, cwd: "C:\\nowhere".into(), session: Some("a1".into()) };
        let said = crew_assign(&f.ctx, &ada, &job).unwrap();
        assert!(said.starts_with("Nobody on the crew is called"), "{said}");
        assert!(crate::jobs::all_jobs(&f.ctx.data_dir).is_empty());
    }
}
