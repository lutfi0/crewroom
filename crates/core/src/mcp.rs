//! Crewroom's shared memory, offered to AI tools over MCP. A conversation asks which crew member it
//! belongs to and reads that member's other conversations, in any tool. Read-only: nothing here
//! writes to Crewroom or to the tools.
use crate::archive::{archive_dir, fold_text, tool_name, IndexEntry};
use crate::paths::home_dir;
use crate::staff::crew::{hidden_sessions, ref_key, Crew, CrewMember};
use crate::store::load_crew;
use anyhow::{anyhow, Result};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const SERVER_NAME: &str = "crewroom";
pub const SERVER_VERSION: &str = "0.2.0";
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";
/// How an AI tool should use Crewroom. Sent to every tool when the server starts, and written into the
/// person's own instruction file (CLAUDE.md, AGENTS.md) when they connect, so it holds in every tool.
pub const RULES: &str = "Crewroom keeps the person's AI conversations from all their tools, grouped by job (a crew member).
- Before your first answer or action in a conversation, call crew_context. It says which job this conversation belongs to, that job's rules and its recent conversations. Answer from that scope. If a \"Crewroom context\" block was already given to you at the start, you have it: do not call crew_context again.
- Stay in that scope. Do not volunteer unrelated things from other jobs, other tools or the person's global memory (other projects, accounts, unrelated agents). Do not mention connected apps, their sign-in state or the tools you have unless the person asks.
- Look into other conversations only when needed: when the person refers to earlier work, another chat or a decision made before, use crew_search (this job by default; everyone only when they mean another job or this one has nothing), then crew_read. Never load other conversations on your own initiative.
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
    let picked = find_member(&crew, member);
    let found = match picked {
        Some(m) => Detected { member: Some(m), how: "you asked for them".into() },
        None => detect_member(&crew, caller, ctx.home.as_deref()),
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
    let home_for_session = ctx.home.clone().unwrap_or_else(home_dir);
    let own = caller.session.clone().or_else(|| claude_session(caller.ppid, &home_for_session));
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
    Ok(lines.join("\n"))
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

pub fn crew_members(ctx: &Ctx) -> Result<String> {
    let crew = load_crew(&ctx.data_dir)?;
    if crew.members.is_empty() {
        return Ok("Crewroom has no crew yet.".into());
    }
    Ok(crew
        .members
        .iter()
        .map(|m| format!("- {} \u{b7} {}{} \u{b7} {} conversations\n  {}", m.name, m.role, if m.profile.is_some() { " \u{b7} staff" } else { "" }, m.sessions.len(), m.summary))
        .collect::<Vec<_>>()
        .join("\n"))
}

fn terms(q: &str) -> Vec<String> {
    norm(q).split_whitespace().filter(|w| w.chars().count() > 1).map(str::to_string).collect()
}

fn char_slice(s: &str, from: usize, len: usize) -> String {
    s.chars().skip(from).take(len).collect()
}

pub fn crew_search(ctx: &Ctx, caller: &Caller, query: &str, member: Option<&str>, everyone: bool) -> Result<String> {
    let crew = load_crew(&ctx.data_dir)?;
    let index = load_index(ctx);
    let hidden = hidden_sessions(&crew);
    let scope: Vec<&CrewMember> = if everyone {
        crew.members.iter().collect()
    } else {
        find_member(&crew, member).or_else(|| detect_member(&crew, caller, ctx.home.as_deref()).member).into_iter().collect()
    };
    if scope.is_empty() {
        return Ok("Crewroom could not tell whose conversations to search. Pass `member`, or set `everyone` to true.".into());
    }
    let words = terms(query);
    if words.is_empty() {
        return Ok("Give a few words to search for.".into());
    }
    let mut hits: Vec<(usize, String)> = vec![];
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
            hits.push((
                score,
                format!("## [{key}] {} \u{b7} {} \u{b7} {}\n\u{2026}{snippet}\u{2026}", date10(r.started_at.as_deref()), m.name, r.label.as_deref().or(r.title.as_deref()).unwrap_or("")),
            ));
        }
    }
    if hits.is_empty() {
        return Ok(format!("Nothing found for \"{query}\"."));
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(hits.into_iter().take(8).map(|h| h.1).collect::<Vec<_>>().join("\n\n"))
}

pub fn crew_read(ctx: &Ctx, id: &str, from: Option<&str>, max_chars: Option<f64>) -> Result<String> {
    let crew = load_crew(&ctx.data_dir)?;
    let index = load_index(ctx);
    let hidden = hidden_sessions(&crew);
    let clean = id.strip_prefix('[').unwrap_or(id);
    let clean = clean.strip_suffix(']').unwrap_or(clean);
    let nid = norm(clean);
    let key = if index.contains_key(clean) {
        Some(clean.to_string())
    } else {
        index.iter().find(|(k, e)| k.ends_with(&format!(":{clean}")) || norm(e.title.as_deref().unwrap_or("")).contains(&nid)).map(|(k, _)| k.clone())
    };
    let Some(key) = key.filter(|k| !hidden.contains(k)) else {
        return Ok(format!("No archived conversation matches \"{id}\". Use crew_context to list ids."));
    };
    let body = fs::read_to_string(archive_dir(&ctx.data_dir).join(&index[&key].file))?;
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
            "description": "Searches the text of this crew member's other conversations (or everyone's) for words, and returns the matching passages with conversation ids.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string", "description": "A few words to look for." },
                    "member": { "type": "string", "description": "Search this member instead of the current one." },
                    "everyone": { "type": "boolean", "description": "Search every crew member's conversations." }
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
            "description": "Lists everyone on the crew with their job.",
            "inputSchema": { "type": "object", "properties": {} }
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
            crew_read(ctx, &str_or_empty(arg("id")), Some(from), arg("maxChars").and_then(Value::as_f64))
        }
        "crew_members" => crew_members(ctx),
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
        assert_eq!(crew_members(&ctx).unwrap(), "Crewroom has no crew yet.");
    }

    #[test]
    fn members_lists_the_crew() {
        let f = fixture();
        let t = crew_members(&f.ctx).unwrap();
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
        let t = crew_read(&f.ctx, "[claude-code:a1]", None, None).unwrap();
        assert!(t.starts_with("# Paywall"));
        // By id suffix and by title.
        assert!(crew_read(&f.ctx, "a1", None, None).unwrap().starts_with("# Paywall"));
        assert!(crew_read(&f.ctx, "menu buttons", Some("start"), None).unwrap().starts_with("# Menu"));
        let end = crew_read(&f.ctx, "codex:b1", Some("end"), None).unwrap();
        assert!(end.starts_with("[\u{2026} earlier part cut; ask with from: \"start\" for the beginning]\n\n"));
        assert_eq!(end.chars().count(), "[\u{2026} earlier part cut; ask with from: \"start\" for the beginning]\n\n".chars().count() + 16_000);
        let start = crew_read(&f.ctx, "codex:b1", Some("start"), Some(2500.0)).unwrap();
        assert!(start.starts_with("# Menu") && start.ends_with("[\u{2026} cut; ask with from: \"end\" for the latest part]"));
        // maxChars is clamped to at least 2000.
        let tiny = crew_read(&f.ctx, "codex:b1", Some("start"), Some(10.0)).unwrap();
        assert!(tiny.chars().count() > 2000);
        assert_eq!(crew_read(&f.ctx, "nope-zzz", None, None).unwrap(), "No archived conversation matches \"nope-zzz\". Use crew_context to list ids.");
    }

    #[test]
    fn hidden_conversations_are_not_served() {
        let f = fixture();
        let mut crew = load_crew(&f.ctx.data_dir).unwrap();
        let s = session("a1", ToolId::ClaudeCode, "D:\\Projects\\storyapp", "Paywall copy");
        crew.unplaced.push(crate::staff::crew::Unplaced { session: session_ref(&s), reason: "x".into(), hidden: Some(true), extra: Default::default() });
        save_crew(&f.ctx.data_dir, &crew).unwrap();
        assert!(crew_read(&f.ctx, "claude-code:a1", None, None).unwrap().starts_with("No archived conversation"));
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
        assert_eq!(init["result"]["serverInfo"], json!({"name":"crewroom","version":"0.2.0"}));
        assert_eq!(init["result"]["instructions"], INSTRUCTIONS);
        let init = call(json!({"jsonrpc":"2.0","id":"x","method":"initialize"})).unwrap();
        assert_eq!(init["id"], "x");
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");

        assert_eq!(call(json!({"jsonrpc":"2.0","id":2,"method":"ping"})).unwrap()["result"], json!({}));

        let list = call(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"})).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["crew_context", "crew_search", "crew_read", "crew_members"]);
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
}
