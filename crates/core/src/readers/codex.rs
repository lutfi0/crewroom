use super::antigravity::{num_cell, rows, str_cell, Row};
use super::common::Turn as TurnMsg;
use super::common::*;
use crate::agent_marks::codex_agent_of;
use crate::model::{Limit, Session, SessionKind, ToolId, Turn};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Codex starts automatic approval checks with this sentence. They are not crew.
const REVIEWER_PROMPT: &str = "The following is the Codex agent history whose request action you are assessing";

/// Longest title, like the other readers.
const TITLE_CHARS: usize = 80;

/// Text Codex adds to a user turn that the person did not type.
static NOT_TYPED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(<|# AGENTS\.md instructions)").unwrap());
static RECORD_TYPES: Lazy<Regex> = Lazy::new(|| Regex::new(r#""type":"(session_meta|turn_context|response_item|event_msg)""#).unwrap());
static TURN_EVENTS: Lazy<Regex> = Lazy::new(|| Regex::new(r#""payload":\{"type":"(task_started|task_complete|turn_aborted|token_count)""#).unwrap());
static ITEM_TYPES: Lazy<Regex> = Lazy::new(|| Regex::new(r#""payload":\{"type":"(message|function_call|custom_tool_call|local_shell_call)""#).unwrap());
static OTHER_ITEM: Lazy<Regex> = Lazy::new(|| Regex::new(r#""payload":\{"type":""#).unwrap());
static MY_REQUEST: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^##\s*My request[^:\n]*:\s*").unwrap());

/// Reads Codex rollouts from ~/.codex/sessions and ~/.codex/archived_sessions.
/// The CLI, the VS Code extension and the ChatGPT desktop app's Codex mode all write here; the
/// originator field tells them apart. Rollouts can be gigabytes, so lines whose type is not needed
/// are skipped before JSON parsing.
/// Codex compresses older rollouts (`.jsonl.zst`) and removes those of archived conversations, so
/// its own thread database beside the session folders is the second source (see `db_threads`).
pub fn read_codex(fs: &SafeFs, dirs: &[&Path], home: &str, cache: &mut SessionCache) -> Result<Vec<Session>> {
    let mut sessions = Vec::new();
    for dir in dirs {
        let files = fs.list_files(dir, true, Some(&|n: &str| n.starts_with("rollout-") && n.ends_with(".jsonl")));
        for file in files {
            sessions.push(read_cached(fs, &file, cache, || read_one(fs, &file, home))?);
        }
    }
    let mut sessions = merge_same_id(sessions);
    // The name Codex itself shows for a conversation wins over the first request.
    let names = thread_names(fs, dirs);
    for s in &mut sessions {
        if let Some(n) = names.get(&s.id) {
            s.title = Some(n.chars().take(TITLE_CHARS).collect());
        }
    }
    // The thread database lists every conversation, also those whose rollout can no longer be read.
    let mut homes: Vec<PathBuf> = Vec::new();
    let mut failed: Option<anyhow::Error> = None;
    for dir in dirs {
        let Some(codex_home) = dir.parent() else { continue };
        if homes.iter().any(|h| h == codex_home) {
            continue;
        }
        homes.push(codex_home.to_path_buf());
        match db_threads(fs, codex_home, home) {
            Ok(threads) => merge_threads(&mut sessions, threads, now_ms()),
            Err(e) => failed = Some(e),
        }
    }
    // A database that could not be read must not hide the rollouts; with nothing else to show it is said.
    if let (true, Some(e)) = (sessions.is_empty(), failed) {
        return Err(e);
    }
    Ok(sessions)
}

/// Conversation names by id from `session_index.jsonl`, which sits next to the sessions folder.
/// Codex appends a line `{"id","thread_name","updated_at"}` when it names or renames a conversation,
/// so the last line for an id is the current name. Sessions run with `codex exec` are not listed.
/// The file is outside the session folders: when it is not on the allow-list this finds nothing.
fn thread_names(fs: &SafeFs, dirs: &[&Path]) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        let Some(index) = dir.parent().map(|p| p.join("session_index.jsonl")) else { continue };
        if seen.contains(&index) {
            continue;
        }
        seen.push(index.clone());
        if !fs.exists(&index) {
            continue;
        }
        let Ok(lines) = fs.lines(&index) else { continue };
        for line in lines {
            let Some(j) = parse_line(&line) else { continue };
            if let (Some(id), Some(name)) = (str_of(&j["id"]), str_of(&j["thread_name"])) {
                let name = name.trim();
                if !name.is_empty() {
                    names.insert(id.to_string(), name.to_string());
                }
            }
        }
    }
    names
}

/// A conversation can be spread over several rollout files that carry the same id: a long thread
/// continues in `rollout-<time>-<id>_<segment>.jsonl` (its session_meta has `history_base`), and an
/// archived copy can sit next to a live one. They become one session, in time order.
fn merge_same_id(sessions: Vec<Session>) -> Vec<Session> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<Session>> = HashMap::new();
    for s in sessions {
        if !groups.contains_key(&s.id) {
            order.push(s.id.clone());
        }
        groups.entry(s.id.clone()).or_default().push(s);
    }
    let mut out = Vec::with_capacity(order.len());
    for id in order {
        let mut parts = groups.remove(&id).unwrap_or_default();
        parts.sort_by(|a, b| a.started_at.cmp(&b.started_at));
        let mut parts = parts.into_iter();
        let Some(mut first) = parts.next() else { continue };
        for later in parts {
            absorb(&mut first, later);
        }
        out.push(first);
    }
    out
}

/// Adds a later part of the same conversation to an earlier one: counts are combined, the state
/// (last reply, turn, limit, file) is the later part's.
fn absorb(a: &mut Session, b: Session) {
    a.user_messages += b.user_messages;
    a.assistant_messages += b.assistant_messages;
    for (k, v) in b.models {
        *a.models.entry(k).or_insert(0) += v;
    }
    for (k, v) in b.tool_calls {
        *a.tool_calls.entry(k).or_insert(0) += v;
    }
    for p in b.prompts.into_iter().chain(b.recent_prompts.unwrap_or_default()) {
        if a.prompts.len() < MAX_PROMPTS {
            a.prompts.push(p);
            continue;
        }
        let recent = a.recent_prompts.get_or_insert_with(Vec::new);
        recent.push(p);
        if recent.len() > 3 {
            recent.remove(0);
        }
    }
    // Token counts are running totals for the conversation, so the parts are not added up.
    a.tokens = a.tokens.max(b.tokens);
    if b.started_at.is_some() && (a.started_at.is_none() || b.started_at < a.started_at) {
        a.started_at = b.started_at;
    }
    a.ended_at = a.ended_at.take().max(b.ended_at);
    a.modified_at = a.modified_at.take().max(b.modified_at);
    if b.last_reply.is_some() {
        a.last_reply = b.last_reply;
        a.last_reply_at = b.last_reply_at;
    }
    if b.turn.is_some() {
        a.turn = b.turn;
        a.limit = b.limit;
    }
    if a.title.is_none() {
        a.title = b.title;
    }
    a.cwd = b.cwd.or(a.cwd.take());
    if !b.workspace_roots.is_empty() {
        a.workspace_roots = b.workspace_roots;
    }
    a.origin = b.origin.or(a.origin.take());
    a.tool_version = b.tool_version.or(a.tool_version.take());
    a.agent = a.agent.take().or(b.agent);
    a.parent_id = a.parent_id.take().or(b.parent_id);
    if a.kind == SessionKind::Main {
        a.kind = b.kind;
    }
    a.source_file = b.source_file;
    a.warnings.extend(b.warnings);
}

/// When a person attaches files, Codex wraps the message as "# Files mentioned by the user: ...
/// ## My request: <what they typed>". Keep only what they typed. What they said aloud comes as
/// "<realtime_delegation><input>..."; the closing summary there has a <source> first and is Codex's own.
pub fn typed_part(text: &str) -> String {
    if let Some(said) = text.strip_prefix("<realtime_delegation>").and_then(|t| t.trim_start().strip_prefix("<input>")) {
        return said.split("</input>").next().unwrap_or("").trim().to_string();
    }
    if !text.starts_with("# Files mentioned by the user") {
        return text.to_string();
    }
    match MY_REQUEST.find(text) {
        Some(m) => text[m.end()..].trim().to_string(),
        None => text.to_string(),
    }
}

fn head(line: &str, n: usize) -> &str {
    let mut end = n.min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

fn wanted(line: &str) -> bool {
    let h = head(line, 240);
    if !RECORD_TYPES.is_match(h) {
        return false;
    }
    // Only the turn start and end events are needed from the (very many) event lines.
    if h.contains(r#""type":"event_msg""#) {
        return TURN_EVENTS.is_match(h);
    }
    if !h.contains(r#""type":"response_item""#) {
        return true;
    }
    // Unknown key order: parse rather than risk dropping a needed record.
    ITEM_TYPES.is_match(h) || !OTHER_ITEM.is_match(h)
}

fn read_one(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut s = empty_session(stem.strip_prefix("rollout-").unwrap_or(&stem), ToolId::Codex, file);
    let mut first_typed: Option<String> = None;
    let mut headed = false;
    let mut is_sub = false;
    let mut bad_lines = 0;

    for line in fs.lines(file)? {
        if !wanted(&line) {
            continue;
        }
        let Some(j) = parse_line(&line) else {
            if !line.trim().is_empty() {
                bad_lines += 1;
            }
            continue;
        };
        track_time(&mut s, str_of(&j["timestamp"]));
        let p = &j["payload"];
        let ty = j["type"].as_str().unwrap_or("");

        if ty == "session_meta" {
            if let Some(id) = str_of(&p["id"]).or(str_of(&p["session_id"])) {
                // A helper's file also carries its parent's header, copied in; the first one is its own.
                if headed && id != s.id {
                    continue;
                }
                headed = true;
                s.id = id.to_string();
            }
            if let Some(c) = str_of(&p["cwd"]) {
                s.cwd = Some(c.to_string());
            }
            if let Some(o) = str_of(&p["originator"]) {
                s.origin = Some(o.to_string());
            }
            if let Some(v) = str_of(&p["cli_version"]) {
                s.tool_version = Some(v.to_string());
            }
            if let Some(roots) = p["runtime_workspace_roots"].as_array() {
                s.workspace_roots = roots.iter().filter_map(|r| r.as_str()).filter(|r| !r.is_empty()).map(String::from).collect();
            }
            if let Some(parent) = str_of(&p["parent_thread_id"]) {
                s.parent_id = Some(parent.to_string());
                is_sub = true;
            } else if p["source"].is_object() {
                is_sub = true;
            }
        } else if ty == "event_msg" && p["type"].as_str() == Some("token_count") {
            // The running total for the conversation; the last one wins. Cached re-reads are left out.
            let used = &p["info"]["total_token_usage"];
            if used.is_object() {
                let n = |k: &str| used[k].as_u64().unwrap_or(0);
                s.tokens = Some(n("input_tokens").saturating_sub(n("cached_input_tokens")) + n("output_tokens"));
            }
            // Codex reports how much of each usage window is used; 100% means the plan's limit is hit.
            let limits = &p["rate_limits"];
            let full = [&limits["primary"], &limits["secondary"]].into_iter().find(|w| w["used_percent"].as_f64().map_or(false, |u| u >= 100.0));
            if let Some(w) = full {
                let reset = w["resets_at"].as_f64().filter(|r| *r > 0.0).and_then(|r| iso_from_ms(r * 1000.0));
                s.limit = Some(Limit {
                    at: str_of(&j["timestamp"]).map(String::from).unwrap_or_else(|| iso_from_ms(chrono::Utc::now().timestamp_millis() as f64).unwrap_or_default()),
                    resets_at: reset,
                    text: None,
                });
            } else if limits.as_object().map_or(false, |o| !o.is_empty()) {
                s.limit = None;
            }
        } else if ty == "event_msg" {
            s.turn = Some(if p["type"].as_str() == Some("task_started") { Turn::Running } else { Turn::Done });
        } else if ty == "turn_context" {
            bump(&mut s.models, str_of(&p["model"]));
        } else if ty == "response_item" {
            let pt = p["type"].as_str().unwrap_or("");
            let role = p["role"].as_str().unwrap_or("");
            if pt == "message" && role == "developer" {
                if s.agent.is_none() {
                    s.agent = codex_agent_of(&text_of(&p["content"], &["input_text", "text"]));
                }
            } else if pt == "message" && role == "user" {
                let raw = text_of(&p["content"], &["input_text", "text"]);
                let text = typed_part(raw.trim());
                if text.is_empty() || NOT_TYPED.is_match(&text) {
                    continue;
                }
                if first_typed.is_none() {
                    first_typed = Some(text.clone());
                }
                add_prompt(&mut s, &text, home);
            } else if pt == "message" && role == "assistant" {
                s.assistant_messages += 1;
                let said = text_of(&p["content"], &["output_text", "text"]);
                let said = said.trim();
                if !said.is_empty() {
                    let chars: Vec<char> = said.chars().collect();
                    s.last_reply = Some(chars[chars.len().saturating_sub(500)..].iter().collect());
                    if let Some(t) = str_of(&j["timestamp"]) {
                        s.last_reply_at = Some(t.to_string());
                    }
                }
            } else if matches!(pt, "function_call" | "custom_tool_call" | "local_shell_call") {
                bump(&mut s.tool_calls, Some(str_of(&p["name"]).unwrap_or(pt)));
            }
        }
    }

    if first_typed.as_deref().map_or(false, |t| t.starts_with(REVIEWER_PROMPT)) {
        s.kind = SessionKind::Reviewer;
    } else if is_sub {
        s.kind = SessionKind::Subagent;
    }
    // Codex names conversations outside the rollout (see `thread_names`); until then, and for
    // `codex exec` runs, the first request is the title, as Codex's own list shows it.
    s.title = s.prompts.first().map(|p| p.chars().take(TITLE_CHARS).collect());
    if s.workspace_roots.is_empty() {
        if let Some(c) = &s.cwd {
            s.workspace_roots = vec![c.clone()];
        }
    }
    if bad_lines > 0 {
        s.warnings.push(format!("{bad_lines} unreadable lines skipped"));
    }
    Ok(s)
}

// ---------------------------------------------------------------- thread database
//
// Codex keeps two SQLite files in its home folder, beside the session folders:
// - `state_<n>.sqlite`: table `threads`, one row per conversation (id, rollout_path, source, cwd,
//   title, name, first_user_message, model, tokens_used, created_at_ms, updated_at_ms, archived, ...).
//   Deleting a conversation removes its row; archiving only sets `archived`.
// - `thread_history_<n>.sqlite`: what was said, projected from the rollouts. `thread_turns` has one
//   row per turn (status), `thread_items` one row per item with `item_type` (userMessage,
//   agentMessage, commandExecution, mcpToolCall, imageGeneration, ...) and the item as JSON. Items
//   with tool output or generated images can be megabytes each, so only the two message types are
//   read, and never through a scan of the table.
// The number in a file name is its layout version; the highest one is the one Codex uses.

static DB_FILE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(state|thread_history)_(\d+)\.sqlite$").unwrap());
static SAFE_ID: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_-]+$").unwrap());

/// A turn the database calls unfinished counts as running only while the thread changed this recently (ms).
const LIVE_MS: f64 = 600_000.0;

/// Items larger than this are tool output or images, never a message. Their type is stored behind
/// the JSON, so even asking for it would read all of it: they are skipped by size alone.
const MAX_MESSAGE_BYTES: usize = 1 << 20;

/// The columns of `threads` this reader uses. Older layouts lack some; those stay empty.
const THREAD_COLUMNS: &[&str] = &[
    "id", "source", "thread_source", "originator", "cwd", "title", "name", "first_user_message", "model", "cli_version", "created_at", "updated_at", "created_at_ms", "updated_at_ms",
];

/// The text parts of every message the person sent in one thread, oldest first. Attached images are
/// part of the same JSON and are left in the database.
const USER_SQL: &str = "select i.rollout_ordinal ord,
        (select group_concat(json_extract(e.value,'$.text'), ' ') from json_each(i.item_json,'$.content') e where json_extract(e.value,'$.type') = 'text') txt
   from thread_items i
  where i.thread_id = ?1 and i.item_type = 'userMessage'
  order by i.rollout_ordinal";

fn now_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

fn wal_of(db: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", db.display()))
}

/// The newest `state_<n>.sqlite` or `thread_history_<n>.sqlite` in Codex's home folder. Only file
/// names are looked at here; opening goes through SafeFs.
fn newest_db(codex_home: &Path, kind: &str) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in std::fs::read_dir(codex_home).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(c) = DB_FILE.captures(&name) else { continue };
        if &c[1] != kind || !entry.file_type().map_or(false, |t| t.is_file()) {
            continue;
        }
        let n: u64 = c[2].parse().unwrap_or(0);
        if best.as_ref().map_or(true, |(b, _)| n > *b) {
            best = Some((n, codex_home.join(&name)));
        }
    }
    best.map(|(_, p)| p)
}

/// The database files this reader opens, for the read allow-list: the newest thread database and
/// the newest history database in Codex's home folder, each with its write-ahead log (whose size
/// and time say when something changed). Nothing else in that folder is needed.
pub fn db_roots(codex_home: &Path) -> Vec<PathBuf> {
    ["state", "thread_history"].iter().filter_map(|kind| newest_db(codex_home, kind)).flat_map(|db| [wal_of(&db), db]).collect()
}

/// True when a session's source file is the thread database, so its text comes from `turns_db`.
pub fn is_db_thread(source: &Path) -> bool {
    source.file_name().map_or(false, |n| DB_FILE.is_match(&n.to_string_lossy()))
}

/// One row of `threads` as a session.
#[derive(Clone)]
struct Thread {
    s: Session,
    /// The name Codex shows for the conversation, when it has one.
    name: Option<String>,
    /// False for Codex's own helper threads and for threads in which nothing was typed.
    listed: bool,
}

/// Who started a thread.
enum Maker {
    Person,
    /// An agent started by another thread (its id, when recorded).
    Spawned(Option<String>),
    /// Codex itself: approval reviews, memory consolidation, compaction.
    Codex,
}

/// `source` is "cli", "vscode", "exec", "mcp" or JSON such as `{"subagent":{"other":"guardian"}}`,
/// `{"subagent":{"thread_spawn":{"parent_thread_id":...}}}` or `{"custom":"chatgpt"}`.
fn maker_of(source: &str, thread_source: &str) -> Maker {
    if matches!(thread_source, "guardian_review" | "memory_consolidation") {
        return Maker::Codex;
    }
    let Ok(j) = serde_json::from_str::<serde_json::Value>(source) else { return Maker::Person };
    let spawn = &j["subagent"]["thread_spawn"];
    if spawn.is_object() {
        Maker::Spawned(str_of(&spawn["parent_thread_id"]).map(String::from))
    } else if !j["subagent"].is_null() || !j["internal"].is_null() {
        Maker::Codex
    } else {
        Maker::Person
    }
}

/// The database stores Windows folders in the long form (`\\?\C:\x`); rollouts and every other tool
/// use the plain one.
fn plain_path(p: &str) -> String {
    match p.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => p.strip_prefix(r"\\?\").unwrap_or(p).to_string(),
    }
}

fn tail(text: &str, n: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

fn names_of(conn: &rusqlite::Connection, sql: &str) -> HashSet<String> {
    rows(conn, sql, &[]).map(|list| list.iter().map(|r| str_cell(r, "name")).collect()).unwrap_or_default()
}

/// The history database, opened once per pass.
struct History {
    conn: rusqlite::Connection,
    path: PathBuf,
    /// When an item was finished; older layouts only say when it began.
    done_at: &'static str,
    has_turns: bool,
    /// How far each thread's history has been written. It moves with every item, so a thread
    /// whose mark is unchanged is not read again.
    marks: HashMap<String, String>,
}

impl History {
    /// None when the file is missing, not on the allow-list or in a layout this reader does not know.
    fn open(fs: &SafeFs, path: Option<&Path>) -> Option<History> {
        let path = path?;
        let conn = fs.open_db(path).ok()?;
        let cols = names_of(&conn, "select name from pragma_table_info('thread_items')");
        if !["thread_id", "item_type", "item_json", "rollout_ordinal", "created_at_ms"].iter().all(|c| cols.contains(*c)) {
            return None;
        }
        let tables = names_of(&conn, "select name from sqlite_master where type = 'table'");
        let has_turns = tables.contains("thread_turns");
        let marks_sql = if tables.contains("thread_history_projection_state") {
            "select thread_id id, next_rollout_ordinal mark from thread_history_projection_state"
        } else if has_turns {
            "select thread_id id, count(*) || ':' || max(coalesce(completed_at, 0)) mark from thread_turns group by thread_id"
        } else {
            ""
        };
        let mut marks = HashMap::new();
        if !marks_sql.is_empty() {
            for r in rows(&conn, marks_sql, &[]).ok()? {
                let mark = match r.get("mark") {
                    Some(rusqlite::types::Value::Integer(i)) => i.to_string(),
                    _ => str_cell(&r, "mark"),
                };
                marks.insert(str_cell(&r, "id"), mark);
            }
        }
        let done_at = if cols.contains("completed_at_ms") { "coalesce(i.completed_at_ms, i.created_at_ms)" } else { "i.created_at_ms" };
        Some(History { conn, path: path.to_path_buf(), done_at, has_turns, marks })
    }

    /// What the person typed in one thread, oldest first, with each message's place in the thread.
    /// One broken item fails the query; only then is every item checked first, which costs a second
    /// pass over the attached images.
    fn typed(&self, id: &str) -> Result<Vec<(f64, String)>> {
        let found = rows(&self.conn, USER_SQL, &[id]).or_else(|_| rows(&self.conn, &USER_SQL.replace("'userMessage'", "'userMessage' and json_valid(i.item_json)"), &[id]))?;
        Ok(found.iter().map(|r| (num_cell(r, "ord"), typed_part(&str_cell(r, "txt")))).filter(|(_, t)| !t.is_empty() && !NOT_TYPED.is_match(t)).collect())
    }

    /// A filter for the assistant's messages of one thread. The size is known without reading the
    /// item; only for small items is the type (and then `then`) looked at.
    fn answers(then: &str) -> String {
        format!("i.thread_id = ?1 and case when octet_length(i.item_json) >= {MAX_MESSAGE_BYTES} then 0 when i.item_type <> 'agentMessage' then 0 else {then} end")
    }

    /// What was said in one thread, as the parts of a session the thread row cannot give:
    /// requests, counts, the last answer and whether a turn is open.
    fn read(&self, id: &str, source: &Path, home: &str) -> Result<Session> {
        let mut s = empty_session(id, ToolId::Codex, source);
        // Only the requests a session keeps (the first ones and the latest) are cleaned and stored.
        let typed = self.typed(id)?;
        let latest = typed.len().saturating_sub(3).max(MAX_PROMPTS.min(typed.len()));
        for (_, text) in typed[..MAX_PROMPTS.min(typed.len())].iter().chain(&typed[latest..]) {
            add_prompt(&mut s, text, home);
        }
        s.user_messages = typed.len() as u32;
        let count = rows(&self.conn, &format!("select count(*) n from thread_items i where {}", Self::answers("1")), &[id])?;
        s.assistant_messages = count.first().map_or(0, |r| num_cell(r, "n").max(0.0) as u32);
        let said = "json_valid(i.item_json) and trim(coalesce(json_extract(i.item_json,'$.text'), '')) <> ''";
        let last = rows(
            &self.conn,
            &format!("select {} at, json_extract(i.item_json,'$.text') txt from thread_items i where {} order by i.rollout_ordinal desc limit 1", self.done_at, Self::answers(said)),
            &[id],
        )?;
        if let Some(r) = last.first() {
            s.last_reply = Some(tail(&str_cell(r, "txt"), 500));
            s.last_reply_at = Some(num_cell(r, "at")).filter(|n| *n > 0.0).and_then(iso_from_ms);
        }
        if self.has_turns {
            let open = rows(&self.conn, "select status from thread_turns where thread_id = ?1 order by rollout_ordinal desc limit 1", &[id])?;
            // Whether it is still running is settled against the clock after any cache (see `settle`).
            s.turn = open.first().map(|r| if str_cell(r, "status") == "inProgress" { Turn::Running } else { Turn::Done });
        }
        Ok(s)
    }
}

/// Results kept between scans, which come every few seconds.
#[derive(Default)]
struct DbCache {
    /// Per thread database: the stamp of the database files and what was read from them.
    lists: HashMap<String, (String, Vec<Thread>)>,
    /// Per thread ("<history database>#<id>"): its mark and what was read from its history.
    threads: HashMap<String, (String, Session)>,
}

static DB_CACHE: Lazy<Mutex<DbCache>> = Lazy::new(|| Mutex::new(DbCache::default()));

/// Every conversation in Codex's thread database, read-only. While none of the database files
/// changed, the last result is returned without opening them; after a change only the threads whose
/// history moved are read again.
fn db_threads(fs: &SafeFs, codex_home: &Path, home: &str) -> Result<Vec<Thread>> {
    let Some(state) = newest_db(codex_home, "state").filter(|p| fs.exists(p)) else { return Ok(vec![]) };
    let history = newest_db(codex_home, "thread_history").filter(|p| fs.exists(p));
    let mut files = vec![state.clone(), wal_of(&state)];
    if let Some(h) = &history {
        files.extend([h.clone(), wal_of(h)]);
    }
    let stamp = stamp_of(fs, &files.iter().map(PathBuf::as_path).collect::<Vec<_>>());
    let key = state.to_string_lossy().into_owned();
    let mut cache = DB_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some(st), Some((cached, list))) = (&stamp, cache.lists.get(&key)) {
        if cached == st {
            return Ok(list.clone());
        }
    }
    let list = read_threads(fs, &state, history.as_deref(), home, &mut cache.threads)?;
    if let Some(st) = stamp {
        cache.lists.insert(key, (st, list.clone()));
    }
    Ok(list)
}

fn read_threads(fs: &SafeFs, state: &Path, history: Option<&Path>, home: &str, cache: &mut HashMap<String, (String, Session)>) -> Result<Vec<Thread>> {
    let conn = fs.open_db(state)?;
    let have = names_of(&conn, "select name from pragma_table_info('threads')");
    if !have.contains("id") {
        anyhow::bail!("this Codex thread database has no threads table Crewroom knows");
    }
    let cols: Vec<&str> = THREAD_COLUMNS.iter().copied().filter(|c| have.contains(*c)).collect();
    let list = rows(&conn, &format!("select {} from threads", cols.join(", ")), &[])?;
    let history = History::open(fs, history);
    let prefix = history.as_ref().map(|h| format!("{}#", h.path.display()));
    let mut kept: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(list.len());
    for r in &list {
        let id = str_cell(r, "id");
        if !SAFE_ID.is_match(&id) {
            continue;
        }
        let maker = maker_of(&str_cell(r, "source"), &str_cell(r, "thread_source"));
        let mut said: Option<Session> = None;
        if let (Some(h), Some(prefix), false) = (&history, &prefix, matches!(maker, Maker::Codex)) {
            let key = format!("{prefix}{id}");
            let mark = format!("{}|{}", h.marks.get(&id).map(String::as_str).unwrap_or("-"), num_cell(r, "updated_at_ms"));
            said = match cache.get(&key) {
                Some((m, s)) if *m == mark => Some(s.clone()),
                _ => h.read(&id, state, home).ok().map(|s| {
                    cache.insert(key.clone(), (mark, s.clone()));
                    s
                }),
            };
            kept.insert(key);
        }
        out.push(thread_of(r, &id, maker, said.unwrap_or_else(|| empty_session(&id, ToolId::Codex, state)), home));
    }
    // Threads deleted in Codex leave the cache too.
    if let Some(prefix) = &prefix {
        cache.retain(|k, _| !k.starts_with(prefix.as_str()) || kept.contains(k));
    }
    Ok(out)
}

/// Completes what the history gave (`s`) with the thread's own row.
fn thread_of(r: &Row, id: &str, maker: Maker, mut s: Session, home: &str) -> Thread {
    let text = |k: &str| Some(str_cell(r, k)).filter(|t| !t.is_empty());
    let ms = |ms_col: &str, s_col: &str| Some(num_cell(r, ms_col)).filter(|n| *n > 0.0).or_else(|| Some(num_cell(r, s_col) * 1000.0).filter(|n| *n > 0.0)).and_then(iso_from_ms);
    s.id = id.to_string();
    if let Maker::Spawned(parent) = &maker {
        s.kind = SessionKind::Subagent;
        s.parent_id = parent.clone();
    }
    if let Some(c) = text("cwd") {
        let c = plain_path(&c);
        s.workspace_roots = vec![c.clone()];
        s.cwd = Some(c);
    }
    s.origin = text("originator");
    s.tool_version = text("cli_version");
    // The row names the model the thread was last set to, not how often each one answered.
    bump(&mut s.models, text("model").as_deref());
    s.started_at = ms("created_at_ms", "created_at");
    s.ended_at = ms("updated_at_ms", "updated_at");
    s.modified_at = s.ended_at.clone();
    // `tokens_used` counts cached re-reads as well, which the rollout figure leaves out. The figure
    // without them is not stored, so there is none for a thread known from the database only.
    if s.prompts.is_empty() {
        // No history for this thread (yet): the first request is all the row knows of what was typed.
        if let Some(first) = text("first_user_message").map(|t| typed_part(&t)).filter(|t| !t.is_empty() && !NOT_TYPED.is_match(t)) {
            add_prompt(&mut s, &first, home);
        }
    }
    let name = text("name");
    s.title = name.clone().or_else(|| s.prompts.first().cloned()).map(|t| t.chars().take(TITLE_CHARS).collect());
    let listed = !matches!(maker, Maker::Codex) && s.user_messages > 0;
    Thread { s, name, listed }
}

/// Adds the database's threads to the sessions read from rollouts. A thread that has a rollout
/// stays that session: the rollout knows more (tools, tokens, every model); the database gives the
/// name and whatever the rollout lacks. Threads without one become sessions of their own.
fn merge_threads(sessions: &mut Vec<Session>, threads: Vec<Thread>, now: f64) {
    let at: HashMap<String, usize> = sessions.iter().enumerate().map(|(i, s)| (s.id.clone(), i)).collect();
    for t in threads {
        match at.get(&t.s.id) {
            Some(i) => fill(&mut sessions[*i], t),
            None if t.listed => {
                let mut s = t.s;
                settle(&mut s, now);
                sessions.push(s);
            }
            None => {}
        }
    }
}

fn fill(a: &mut Session, t: Thread) {
    let b = t.s;
    if let Some(n) = t.name {
        a.title = Some(n.chars().take(TITLE_CHARS).collect());
    } else if a.title.is_none() {
        a.title = b.title;
    }
    if a.cwd.is_none() {
        a.cwd = b.cwd;
    }
    if a.workspace_roots.is_empty() {
        a.workspace_roots = a.cwd.iter().cloned().collect();
    }
    if a.models.is_empty() {
        a.models = b.models;
    }
    // Earlier parts of a long conversation may be compressed; the thread row still knows the start.
    if b.started_at.is_some() && (a.started_at.is_none() || b.started_at < a.started_at) {
        a.started_at = b.started_at;
    }
    a.origin = a.origin.take().or(b.origin);
    a.tool_version = a.tool_version.take().or(b.tool_version);
    a.parent_id = a.parent_id.take().or(b.parent_id);
}

/// The database keeps "inProgress" for a turn that was cut off (a crash, a closed window), so a
/// thread counts as running only while it changed recently.
fn settle(s: &mut Session, now: f64) {
    if s.turn == Some(Turn::Running) {
        let fresh = s.ended_at.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(false, |d| now - (d.timestamp_millis() as f64) < LIVE_MS);
        if !fresh {
            s.turn = Some(Turn::Done);
        }
    }
}

/// What the person and the assistant said in a thread known from the database only, oldest first,
/// for the chat view and handoff notes. `source` is the session's source file (the thread
/// database); the history database beside it is read for this one thread only.
pub fn turns_db(fs: &SafeFs, source: &Path, id: &str) -> Result<Vec<TurnMsg>> {
    if !SAFE_ID.is_match(id) {
        return Ok(vec![]);
    }
    let Some(codex_home) = source.parent() else { return Ok(vec![]) };
    let Some(h) = History::open(fs, newest_db(codex_home, "thread_history").as_deref()) else { return Ok(vec![]) };
    let mut found: Vec<(f64, TurnMsg)> = h.typed(id)?.into_iter().map(|(ord, text)| (ord, TurnMsg { role: "person".into(), text })).collect();
    let sql = format!("select i.rollout_ordinal ord, json_extract(i.item_json,'$.text') txt from thread_items i where {} order by i.rollout_ordinal", History::answers("json_valid(i.item_json)"));
    for r in rows(&h.conn, &sql, &[id])? {
        let text = str_cell(&r, "txt");
        if !text.is_empty() {
            found.push((num_cell(&r, "ord"), TurnMsg { role: "assistant".into(), text }));
        }
    }
    found.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Ok(found.into_iter().map(|(_, t)| t).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_last_running_token_total_without_cached_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("rollout-x.jsonl");
        let lines = [
            r#"{"timestamp":"2026-11-12T10:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":60,"output_tokens":10}}}}"#,
            r#"{"timestamp":"2026-11-12T10:00:05Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":300,"cached_input_tokens":200,"output_tokens":50}}}}"#,
            r#"{"timestamp":"2026-11-12T10:00:06Z","type":"event_msg","payload":{"type":"token_count","info":null}}"#,
        ];
        std::fs::write(&file, lines.join("\n")).unwrap();
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        assert_eq!(read_one(&fs, &file, "").unwrap().tokens, Some(150));
    }

    fn meta(ts: &str, id: &str) -> String {
        format!(r#"{{"timestamp":"{ts}","type":"session_meta","payload":{{"id":"{id}","session_id":"{id}","cwd":"D:\\p","originator":"codex-tui","cli_version":"0.170.0"}}}}"#)
    }

    fn said(ts: &str, role: &str, text: &str) -> String {
        let part = if role == "assistant" { "output_text" } else { "input_text" };
        format!(r#"{{"timestamp":"{ts}","type":"response_item","payload":{{"type":"message","role":"{role}","content":[{{"type":"{part}","text":"{text}"}}]}}}}"#)
    }

    fn tokens(ts: &str, input: u64) -> String {
        format!(r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"cached_input_tokens":0,"output_tokens":0}}}}}}}}"#)
    }

    fn write(p: &Path, lines: &[String]) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, lines.join("\n")).unwrap();
    }

    #[test]
    fn a_helpers_copy_of_its_parents_header_does_not_make_the_parent_a_helper() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join(".codex").join("sessions");
        write(&sessions.join("rollout-2026-12-12T10-00-00-main.jsonl"), &[meta("2026-12-12T10:00:00Z", "main"), said("2026-12-12T10:00:01Z", "user", "List the shop")]);
        let helper = r#"{"timestamp":"2026-12-20T10:00:00Z","type":"session_meta","payload":{"id":"help","session_id":"main","parent_thread_id":"main","cwd":"D:\\p","source":{"subagent":{}}}}"#.to_string();
        write(&sessions.join("rollout-2026-12-20T10-00-00-help.jsonl"), &[helper, meta("2026-12-20T10:00:00Z", "main"), said("2026-12-20T10:00:01Z", "user", "List the shop")]);

        let fs = SafeFs::new([sessions.clone()]);
        let out = read_codex(&fs, &[&sessions], "", &mut SessionCache::new()).unwrap();
        let of = |id: &str| out.iter().find(|s| s.id == id).unwrap();
        assert_eq!(of("main").kind, SessionKind::Main);
        assert_eq!(of("main").user_messages, 1);
        assert_eq!(of("help").kind, SessionKind::Subagent);
    }

    #[test]
    fn what_was_said_aloud_counts_as_typed() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("rollout-2026-12-21T10-00-00-voice.jsonl");
        write(
            &file,
            &[
                meta("2026-12-21T10:00:00Z", "voice"),
                said("2026-12-21T10:00:01Z", "user", "<realtime_delegation>\\n  <input>Answer the customers</input>\\n  <transcript_delta>user: Answer the customers</transcript_delta>\\n</realtime_delegation>"),
                said("2026-12-21T10:00:02Z", "user", "<realtime_delegation>\\n  <source>transcript_tail_flush</source>\\n  <input>The user just closed the session</input>\\n</realtime_delegation>"),
            ],
        );
        let s = read_one(&SafeFs::new([tmp.path().to_path_buf()]), &file, "").unwrap();
        assert_eq!((s.user_messages, s.title.as_deref()), (1, Some("Answer the customers")));
    }

    #[test]
    fn title_is_the_first_request_until_codex_names_the_thread() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join(".codex").join("sessions");
        let long = "x".repeat(200);
        write(
            &sessions.join("rollout-2026-11-18T10-00-00-aaa.jsonl"),
            &[meta("2026-11-18T10:00:00Z", "aaa"), said("2026-11-18T10:00:01Z", "user", "<environment_context>x</environment_context>"), said("2026-11-18T10:00:02Z", "user", "Fix the menu\\nand more"), said("2026-11-18T10:00:03Z", "assistant", "Done")],
        );
        write(&sessions.join("rollout-2026-11-18T11-00-00-bbb.jsonl"), &[meta("2026-11-18T11:00:00Z", "bbb"), said("2026-11-18T11:00:01Z", "user", &long)]);
        write(&sessions.join("rollout-2026-11-18T12-00-00-ccc.jsonl"), &[meta("2026-11-18T12:00:00Z", "ccc"), said("2026-11-18T12:00:01Z", "assistant", "No request")]);
        let index = tmp.path().join(".codex").join("session_index.jsonl");
        std::fs::write(&index, "{\"id\":\"bbb\",\"thread_name\":\"Old name\",\"updated_at\":\"t\"}\nnot json\n{\"id\":\"bbb\",\"thread_name\":\"New name\",\"updated_at\":\"t\"}\n{\"id\":\"zzz\",\"thread_name\":\"Other\"}\n").unwrap();

        // Without the index on the allow-list the first request is the title.
        let fs = SafeFs::new([sessions.clone()]);
        let out = read_codex(&fs, &[&sessions], "", &mut SessionCache::new()).unwrap();
        let title = |out: &[Session], id: &str| out.iter().find(|s| s.id == id).unwrap().title.clone();
        assert_eq!(title(&out, "aaa").as_deref(), Some("Fix the menu and more"));
        assert_eq!(title(&out, "bbb").map(|t| t.chars().count()), Some(80));
        assert_eq!(title(&out, "ccc"), None);

        // With it, the name Codex shows wins, also over a cached session, and the last line counts.
        let fs = SafeFs::new([sessions.clone(), index]);
        let mut cache = SessionCache::new();
        for _ in 0..2 {
            let out = read_codex(&fs, &[&sessions], "", &mut cache).unwrap();
            assert_eq!(title(&out, "aaa").as_deref(), Some("Fix the menu and more"));
            assert_eq!(title(&out, "bbb").as_deref(), Some("New name"));
        }
    }

    #[test]
    fn rollouts_with_the_same_id_become_one_session() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let archived = tmp.path().join("archived_sessions");
        // The continuation sorts first by name but is later in time.
        let mut later = vec![meta("2026-11-18T10:00:00Z", "aaa"), said("2026-11-18T10:00:01Z", "user", "Second"), said("2026-11-18T10:00:02Z", "assistant", "Second answer"), tokens("2026-11-18T10:00:03Z", 500)];
        later.push(r#"{"timestamp":"2026-11-18T10:00:04Z","type":"event_msg","payload":{"type":"task_started"}}"#.to_string());
        write(&sessions.join("rollout-2026-11-01T09-00-00-aaa_seg2.jsonl"), &later);
        write(
            &archived.join("rollout-2026-11-01T09-00-00-aaa.jsonl"),
            &[
                meta("2026-11-01T09:00:00Z", "aaa"),
                said("2026-11-01T09:00:01Z", "user", "First"),
                said("2026-11-01T09:00:02Z", "assistant", "First answer"),
                tokens("2026-11-01T09:00:03Z", 200),
                r#"{"timestamp":"2026-11-01T09:00:04Z","type":"event_msg","payload":{"type":"task_complete"}}"#.to_string(),
            ],
        );
        write(&sessions.join("rollout-2026-11-02T09-00-00-bbb.jsonl"), &[meta("2026-11-02T09:00:00Z", "bbb"), said("2026-11-02T09:00:01Z", "user", "Other")]);
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        let out = read_codex(&fs, &[&sessions, &archived], "", &mut SessionCache::new()).unwrap();
        assert_eq!(out.len(), 2);
        let a = out.iter().find(|s| s.id == "aaa").unwrap();
        assert_eq!(a.prompts, vec!["First".to_string(), "Second".to_string()]);
        assert_eq!((a.user_messages, a.assistant_messages), (2, 2));
        assert_eq!(a.title.as_deref(), Some("First"));
        assert_eq!(a.last_reply.as_deref(), Some("Second answer"));
        assert_eq!(a.started_at.as_deref(), Some("2026-11-01T09:00:00Z"));
        assert_eq!(a.ended_at.as_deref(), Some("2026-11-18T10:00:04Z"));
        // The running total of the latest part, not the sum.
        assert_eq!(a.tokens, Some(500));
        assert_eq!(a.turn, Some(Turn::Running));
        assert!(a.source_file.ends_with("aaa_seg2.jsonl"));
    }

    // ---- thread database fixtures

    const STATE_SCHEMA: &str = "create table threads (id text primary key, rollout_path text not null, created_at integer not null, updated_at integer not null,
        source text not null, model_provider text not null, cwd text not null, title text not null, tokens_used integer not null default 0, archived integer not null default 0,
        cli_version text not null default '', first_user_message text not null default '', model text, created_at_ms integer, updated_at_ms integer, thread_source text,
        preview text not null default '', history_mode text not null default 'legacy', name text, originator text);";

    const HISTORY_SCHEMA: &str = "create table thread_turns (thread_id text not null, turn_id text not null, rollout_ordinal integer not null, status text not null,
        started_at integer, completed_at integer, first_user_item_id text, final_agent_item_id text, primary key (thread_id, turn_id));
        create unique index idx_thread_turns_page on thread_turns(thread_id, rollout_ordinal);
        create table thread_items (thread_id text not null, turn_id text not null, item_id text not null, rollout_ordinal integer not null, created_at_ms integer not null,
        item_json text not null, item_type text not null default '', updated_at_ordinal integer not null default 0, started_at_ms integer, completed_at_ms integer,
        primary key (thread_id, turn_id, item_id));
        create unique index idx_thread_items_page on thread_items(thread_id, rollout_ordinal);
        create index idx_thread_items_user_messages on thread_items(thread_id, rollout_ordinal) where item_type = 'userMessage';
        create table thread_history_projection_state (thread_id text primary key, next_rollout_byte_offset integer not null, next_rollout_ordinal integer not null);";

    /// 2026-11-18T10:00:00Z.
    const T0: i64 = 1_794_996_000_000;

    struct NewThread<'a> {
        id: &'a str,
        source: &'a str,
        name: Option<&'a str>,
        first: &'a str,
        at: i64,
    }

    fn thread(c: &rusqlite::Connection, r: NewThread) {
        c.execute(
            "insert into threads (id, rollout_path, created_at, updated_at, source, model_provider, cwd, title, tokens_used, cli_version, first_user_message, model, created_at_ms, updated_at_ms,
                thread_source, preview, history_mode, name, originator)
             values (?1, 'C:\\gone\\rollout.jsonl', ?2, ?3, ?4, 'openai', '\\\\?\\D:\\work\\app', ?5, 90000, '0.170.0', ?5, 'gpt-x', ?6, ?7, 'user', ?5, 'paginated', ?8, 'codex-tui')",
            rusqlite::params![r.id, r.at / 1000, r.at / 1000 + 60, r.source, r.first, r.at, r.at + 60_000, r.name],
        )
        .unwrap();
    }

    /// One item of a thread's history. The ordinal is also its time, in seconds after T0.
    fn item(c: &rusqlite::Connection, thread: &str, ord: i64, kind: &str, json: &str) {
        c.execute(
            "insert into thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, completed_at_ms) values (?1, 't1', ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![thread, format!("i{ord}"), ord, T0 + ord * 1000, json, kind, T0 + ord * 1000 + 500],
        )
        .unwrap();
        c.execute("insert or replace into thread_history_projection_state values (?1, 0, ?2)", rusqlite::params![thread, ord + 1]).unwrap();
    }

    fn typed(text: &str) -> String {
        format!(r#"{{"type":"userMessage","id":"u","clientId":null,"content":[{{"type":"localImage","path":"C:\\x.png"}},{{"type":"text","text":"{text}","text_elements":[]}}]}}"#)
    }

    fn answered(text: &str) -> String {
        format!(r#"{{"type":"agentMessage","id":"a","text":"{text}","phase":"final_answer","memoryCitation":null}}"#)
    }

    fn turn_row(c: &rusqlite::Connection, thread: &str, status: &str) {
        c.execute("insert into thread_turns (thread_id, turn_id, rollout_ordinal, status) values (?1, 't1', 1, ?2)", rusqlite::params![thread, status]).unwrap();
    }

    /// A Codex home with a thread database, a history database and one rollout (thread `aaa`).
    fn db_home(tmp: &Path) -> (PathBuf, PathBuf) {
        let codex = tmp.join(".codex");
        let sessions = codex.join("sessions");
        write(
            &sessions.join("2026").join("rollout-2026-11-18T10-00-00-aaa.jsonl"),
            &[meta("2026-11-18T10:00:00Z", "aaa"), said("2026-11-18T10:00:01Z", "user", "From the rollout"), said("2026-11-18T10:00:02Z", "assistant", "Rollout answer"), tokens("2026-11-18T10:00:03Z", 700)],
        );
        let state = rusqlite::Connection::open(codex.join("state_5.sqlite")).unwrap();
        state.execute_batch(STATE_SCHEMA).unwrap();
        thread(&state, NewThread { id: "aaa", source: "cli", name: Some("Named by Codex"), first: "From the rollout", at: T0 - 86_400_000 });
        thread(&state, NewThread { id: "bbb", source: "vscode", name: Some("Menu work"), first: "Fix the menu", at: T0 });
        thread(&state, NewThread { id: "ccc", source: r#"{"subagent":{"other":"guardian"}}"#, name: Some("Guardian review"), first: "", at: T0 });
        thread(&state, NewThread { id: "ddd", source: "cli", name: None, first: "", at: T0 });
        thread(&state, NewThread { id: "eee", source: r#"{"subagent":{"thread_spawn":{"parent_thread_id":"bbb","depth":1}}}"#, name: None, first: "Look around", at: T0 });
        thread(&state, NewThread { id: "fff", source: "exec", name: None, first: "# Files mentioned by the user:\n\n## a.rs\n\n## My request for Codex:\nOnly the row knows this", at: T0 });

        let history = rusqlite::Connection::open(codex.join("thread_history_1.sqlite")).unwrap();
        history.execute_batch(HISTORY_SCHEMA).unwrap();
        item(&history, "bbb", 1, "userMessage", &typed("<environment_context>x</environment_context>"));
        item(&history, "bbb", 2, "userMessage", &typed("Fix the menu"));
        item(&history, "bbb", 3, "agentMessage", &answered("Looking"));
        item(&history, "bbb", 4, "commandExecution", r#"{"type":"commandExecution","id":"c","command":"dir","aggregatedOutput":"tool output"}"#);
        // Larger than any message: it must be passed over without being read as one.
        item(&history, "bbb", 5, "imageGeneration", &format!(r#"{{"type":"imageGeneration","id":"g","result":"{}"}}"#, "A".repeat(MAX_MESSAGE_BYTES)));
        item(&history, "bbb", 6, "agentMessage", &answered("Menu fixed"));
        item(&history, "bbb", 7, "userMessage", &typed("Now the footer"));
        item(&history, "bbb", 8, "agentMessage", &answered(""));
        item(&history, "bbb", 9, "userMessage", "{ not json");
        turn_row(&history, "bbb", "completed");
        item(&history, "ccc", 1, "agentMessage", &answered("Approved"));
        item(&history, "eee", 1, "userMessage", &typed("Look around"));
        (codex, sessions)
    }

    fn by_id<'a>(out: &'a [Session], id: &str) -> &'a Session {
        out.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("{id} is not listed"))
    }

    #[test]
    fn database_threads_are_listed_once_and_helper_threads_are_not() {
        let tmp = tempfile::tempdir().unwrap();
        let (codex, sessions) = db_home(tmp.path());
        let home = tmp.path().to_string_lossy().into_owned();
        let fs = SafeFs::new([sessions.clone()].into_iter().chain(db_roots(&codex)));
        let out = read_codex(&fs, &[&sessions, &codex.join("archived_sessions")], &home, &mut SessionCache::new()).unwrap();
        let mut ids: Vec<&str> = out.iter().map(|s| s.id.as_str()).collect();
        ids.sort();
        // ccc is Codex's own approval review, ddd has nothing typed in it.
        assert_eq!(ids, vec!["aaa", "bbb", "eee", "fff"]);

        // A thread with a rollout stays the rollout's session; the database names it.
        let a = by_id(&out, "aaa");
        assert!(a.source_file.ends_with("aaa.jsonl"));
        assert_eq!(a.title.as_deref(), Some("Named by Codex"));
        assert_eq!(a.prompts, vec!["From the rollout".to_string()]);
        assert_eq!(a.tokens, Some(700));
        assert_eq!(a.cwd.as_deref(), Some("D:\\p"));
        // The thread began a day before the rollout that is left of it.
        assert_eq!(a.started_at.as_deref(), Some("2026-11-17T10:00:00.000Z"));

        let b = by_id(&out, "bbb");
        assert!(is_db_thread(Path::new(&b.source_file)));
        assert_eq!((b.kind, b.title.as_deref()), (SessionKind::Main, Some("Menu work")));
        assert_eq!(b.cwd.as_deref(), Some("D:\\work\\app"));
        assert_eq!(b.workspace_roots, vec!["D:\\work\\app".to_string()]);
        assert_eq!(b.prompts, vec!["Fix the menu".to_string(), "Now the footer".to_string()]);
        assert_eq!((b.user_messages, b.assistant_messages), (2, 3));
        assert_eq!(b.last_reply.as_deref(), Some("Menu fixed"));
        assert_eq!(b.last_reply_at.as_deref(), Some("2026-11-18T10:00:06.500Z"));
        assert_eq!(b.models.get("gpt-x"), Some(&1));
        assert_eq!(b.turn, Some(Turn::Done));
        assert_eq!((b.started_at.as_deref(), b.ended_at.as_deref()), (Some("2026-11-18T10:00:00.000Z"), Some("2026-11-18T10:01:00.000Z")));
        assert_eq!((b.origin.as_deref(), b.tool_version.as_deref()), (Some("codex-tui"), Some("0.170.0")));
        // The database's total counts cached re-reads; the figure the rollouts give is not stored.
        assert_eq!(b.tokens, None);
        assert!(b.tool_calls.is_empty());

        let e = by_id(&out, "eee");
        assert_eq!((e.kind, e.parent_id.as_deref()), (SessionKind::Subagent, Some("bbb")));
        assert_eq!(e.title.as_deref(), Some("Look around"));

        // No history: the first request in the row is what is known, without the attached-files wrapper.
        let f = by_id(&out, "fff");
        assert_eq!(f.prompts, vec!["Only the row knows this".to_string()]);
        assert_eq!((f.user_messages, f.assistant_messages, f.last_reply.as_deref(), f.turn), (1, 0, None, None));
    }

    #[test]
    fn database_is_skipped_when_it_is_not_on_the_allow_list() {
        let tmp = tempfile::tempdir().unwrap();
        let (codex, sessions) = db_home(tmp.path());
        let fs = SafeFs::new([sessions.clone()]);
        let out = read_codex(&fs, &[&sessions], "", &mut SessionCache::new()).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title.as_deref(), Some("From the rollout"));
        assert!(fs.opened().iter().all(|p| !p.ends_with(".sqlite")));
        assert!(codex.join("state_5.sqlite").exists());
    }

    #[test]
    fn database_text_of_one_thread_for_the_chat_view() {
        let tmp = tempfile::tempdir().unwrap();
        let (codex, _) = db_home(tmp.path());
        let fs = SafeFs::new(db_roots(&codex));
        let state = codex.join("state_5.sqlite");
        let t = turns_db(&fs, &state, "bbb").unwrap();
        let turn = |role: &str, text: &str| TurnMsg { role: role.into(), text: text.into() };
        assert_eq!(t, vec![turn("person", "Fix the menu"), turn("assistant", "Looking"), turn("assistant", "Menu fixed"), turn("person", "Now the footer")]);
        assert!(turns_db(&fs, &state, "nobody").unwrap().is_empty());
        assert!(turns_db(&fs, &state, "x' or 1=1 --").unwrap().is_empty());
        // The thread database itself holds no text and is not opened for this.
        assert_eq!(fs.opened().len(), 1);
        assert!(fs.opened()[0].ends_with("thread_history_1.sqlite"));
    }

    #[test]
    fn newest_database_version_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let codex = tmp.path().join(".codex");
        let sessions = codex.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        for (file, id) in [("state_5.sqlite", "old"), ("state_12.sqlite", "new")] {
            let c = rusqlite::Connection::open(codex.join(file)).unwrap();
            c.execute_batch(STATE_SCHEMA).unwrap();
            thread(&c, NewThread { id, source: "cli", name: None, first: "Hello", at: T0 });
        }
        // Files that only look alike are not Codex's thread databases.
        std::fs::write(codex.join("state_12.sqlite.bak"), "x").unwrap();
        std::fs::write(codex.join("logs_2.sqlite"), "x").unwrap();
        std::fs::write(codex.join("auth.json"), "{}").unwrap();
        let roots = db_roots(&codex);
        assert_eq!(roots, vec![codex.join("state_12.sqlite-wal"), codex.join("state_12.sqlite")]);
        let fs = SafeFs::new([sessions.clone()].into_iter().chain(roots));
        let out = read_codex(&fs, &[&sessions], "", &mut SessionCache::new()).unwrap();
        assert_eq!(out.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["new"]);
        assert_eq!(fs.opened().len(), 1);
    }

    #[test]
    fn database_is_read_again_only_after_it_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let (codex, sessions) = db_home(tmp.path());
        let roots: Vec<PathBuf> = [sessions.clone()].into_iter().chain(db_roots(&codex)).collect();
        let read = |fs: &SafeFs| read_codex(fs, &[&sessions], "", &mut SessionCache::new()).unwrap();
        let first = SafeFs::new(roots.clone());
        assert_eq!(read(&first).len(), 4);
        assert_eq!(first.opened().iter().filter(|p| p.ends_with(".sqlite")).count(), 2);
        // Nothing changed: neither database is opened.
        let second = SafeFs::new(roots.clone());
        assert_eq!(read(&second).len(), 4);
        assert_eq!(second.opened().iter().filter(|p| p.ends_with(".sqlite")).count(), 0);

        // Codex writes a new thread and an answer in an old one.
        let state = rusqlite::Connection::open(codex.join("state_5.sqlite")).unwrap();
        thread(&state, NewThread { id: "ggg", source: "cli", name: None, first: &"New thread ".repeat(2000), at: T0 });
        state.execute("update threads set updated_at_ms = updated_at_ms + 1000 where id = 'eee'", []).unwrap();
        drop(state);
        let history = rusqlite::Connection::open(codex.join("thread_history_1.sqlite")).unwrap();
        item(&history, "eee", 2, "agentMessage", &answered(&"Found it ".repeat(2000)));
        drop(history);
        let third = SafeFs::new(roots);
        let out = read(&third);
        assert_eq!(out.len(), 5);
        assert!(by_id(&out, "eee").last_reply.as_deref().unwrap().ends_with("Found it"));
        assert_eq!(by_id(&out, "eee").last_reply.as_deref().unwrap().chars().count(), 500);
        assert_eq!(by_id(&out, "bbb").last_reply.as_deref(), Some("Menu fixed"));
    }

    #[test]
    fn unfinished_turn_runs_only_while_the_thread_is_fresh() {
        let tmp = tempfile::tempdir().unwrap();
        let codex = tmp.path().join(".codex");
        let sessions = codex.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let state = rusqlite::Connection::open(codex.join("state_5.sqlite")).unwrap();
        state.execute_batch(STATE_SCHEMA).unwrap();
        thread(&state, NewThread { id: "now", source: "cli", name: None, first: "Working", at: now_ms() as i64 - 60_000 });
        thread(&state, NewThread { id: "cut", source: "cli", name: None, first: "Cut off", at: T0 });
        let history = rusqlite::Connection::open(codex.join("thread_history_1.sqlite")).unwrap();
        history.execute_batch(HISTORY_SCHEMA).unwrap();
        for id in ["now", "cut"] {
            item(&history, id, 1, "userMessage", &typed("Go"));
            turn_row(&history, id, "inProgress");
        }
        let fs = SafeFs::new([sessions.clone()].into_iter().chain(db_roots(&codex)));
        let out = read_codex(&fs, &[&sessions], "", &mut SessionCache::new()).unwrap();
        assert_eq!(by_id(&out, "now").turn, Some(Turn::Running));
        assert_eq!(by_id(&out, "cut").turn, Some(Turn::Done));
    }

    #[test]
    fn unknown_database_layout_is_said_but_does_not_hide_rollouts() {
        let tmp = tempfile::tempdir().unwrap();
        let codex = tmp.path().join(".codex");
        let sessions = codex.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        rusqlite::Connection::open(codex.join("state_9.sqlite")).unwrap().execute_batch("create table conversations (id text);").unwrap();
        // A history database in a layout this reader does not know is left alone.
        rusqlite::Connection::open(codex.join("thread_history_3.sqlite")).unwrap().execute_batch("create table thread_items (thread_id text, body blob);").unwrap();
        let fs = SafeFs::new([sessions.clone()].into_iter().chain(db_roots(&codex)));
        assert!(read_codex(&fs, &[&sessions], "", &mut SessionCache::new()).is_err());
        write(&sessions.join("rollout-2026-11-18T10-00-00-aaa.jsonl"), &[meta("2026-11-18T10:00:00Z", "aaa"), said("2026-11-18T10:00:01Z", "user", "Still here")]);
        let out = read_codex(&fs, &[&sessions], "", &mut SessionCache::new()).unwrap();
        assert_eq!(out.len(), 1);

        // A known thread table beside an unknown history: threads are listed from their rows.
        let state = rusqlite::Connection::open(codex.join("state_10.sqlite")).unwrap();
        state.execute_batch("create table threads (id text primary key, source text, cwd text, first_user_message text, created_at integer, updated_at integer);").unwrap();
        state.execute("insert into threads values ('old', 'cli', 'D:\\x', 'From an old layout', 1794996000, 1794996060)", []).unwrap();
        drop(state);
        let fs = SafeFs::new([sessions.clone()].into_iter().chain(db_roots(&codex)));
        let out = read_codex(&fs, &[&sessions], "", &mut SessionCache::new()).unwrap();
        let old = by_id(&out, "old");
        assert_eq!((old.title.as_deref(), old.cwd.as_deref(), old.started_at.as_deref()), (Some("From an old layout"), Some("D:\\x"), Some("2026-11-18T10:00:00.000Z")));
        assert!(old.models.is_empty());
    }

    #[test]
    fn long_thread_keeps_its_first_and_latest_requests() {
        let tmp = tempfile::tempdir().unwrap();
        let codex = tmp.path().join(".codex");
        let sessions = codex.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let state = rusqlite::Connection::open(codex.join("state_5.sqlite")).unwrap();
        state.execute_batch(STATE_SCHEMA).unwrap();
        thread(&state, NewThread { id: "long", source: "cli", name: None, first: "Request 1", at: T0 });
        let history = rusqlite::Connection::open(codex.join("thread_history_1.sqlite")).unwrap();
        history.execute_batch(HISTORY_SCHEMA).unwrap();
        for n in 1..=9 {
            item(&history, "long", n, "userMessage", &typed(&format!("Request {n}")));
        }
        let fs = SafeFs::new([sessions.clone()].into_iter().chain(db_roots(&codex)));
        let out = read_codex(&fs, &[&sessions], "", &mut SessionCache::new()).unwrap();
        let s = by_id(&out, "long");
        assert_eq!(s.user_messages, 9);
        assert_eq!(s.prompts, (1..=5).map(|n| format!("Request {n}")).collect::<Vec<_>>());
        assert_eq!(s.recent_prompts, Some((7..=9).map(|n| format!("Request {n}")).collect::<Vec<_>>()));
        assert_eq!(s.title.as_deref(), Some("Request 1"));
    }

    #[test]
    fn thread_sources() {
        assert!(matches!(maker_of("cli", "user"), Maker::Person));
        assert!(matches!(maker_of(r#"{"custom":"chatgpt"}"#, ""), Maker::Person));
        assert!(matches!(maker_of(r#"{"subagent":"review"}"#, ""), Maker::Codex));
        assert!(matches!(maker_of(r#"{"subagent":{"other":"guardian"}}"#, "subagent"), Maker::Codex));
        assert!(matches!(maker_of(r#"{"internal":"memory"}"#, ""), Maker::Codex));
        assert!(matches!(maker_of("vscode", "guardian_review"), Maker::Codex));
        assert!(matches!(maker_of(r#"{"subagent":{"thread_spawn":{"parent_thread_id":"p","depth":1}}}"#, "subagent"), Maker::Spawned(Some(p)) if p == "p"));
        assert_eq!(plain_path(r"\\?\C:\Users\x"), r"C:\Users\x");
        assert_eq!(plain_path(r"\\?\UNC\server\share"), r"\\server\share");
        assert_eq!(plain_path("/home/x"), "/home/x");
    }

    #[test]
    fn keeps_only_the_typed_request() {
        let t = "# Files mentioned by the user:\n\n## a.rs\n\n## My request for Codex:\nfix it";
        assert_eq!(typed_part(t), "fix it");
        assert_eq!(typed_part("plain"), "plain");
    }

    #[test]
    fn line_filter() {
        assert!(wanted(r#"{"timestamp":"t","type":"session_meta","payload":{}}"#));
        assert!(!wanted(r#"{"type":"event_msg","payload":{"type":"agent_message"}}"#));
        assert!(wanted(r#"{"type":"event_msg","payload":{"type":"task_started"}}"#));
        assert!(!wanted(r#"{"type":"response_item","payload":{"type":"reasoning"}}"#));
        assert!(wanted(r#"{"type":"response_item","payload":{"type":"message","role":"user"}}"#));
    }
}
