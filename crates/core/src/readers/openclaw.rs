//! OpenClaw (open-source personal agent gateway, formerly Clawdbot and Moltbot).
//!
//! Two on-disk layouts, both below the state folder (`~/.openclaw`, the older `~/.clawdbot` and
//! `~/.moltbot`, or the folder named by `OPENCLAW_STATE_DIR` / `OPENCLAW_HOME` / `OPENCLAW_PROFILE`):
//! - 2026.8.1 and newer: one SQLite file per agent, `agents/<agentId>/agent/openclaw-agent.sqlite`.
//!   Taken from the 2026.11.5 sources: `src/state/openclaw-agent-schema.sql` (tables),
//!   `docs/reference/session-management-compaction/store.md` (location) and `.../schema.md` (events).
//!   `session_nodes` maps a session key to its current session id and carries the label,
//!   `session_windows` has one row per session id (one transcript), and `transcript_events` holds the
//!   transcript, one JSON event per row in `event_json`. Events of 1024 bytes or more are stored
//!   zstd-compressed in `event_zstd` instead, with their decoded length in `event_utf8_bytes`
//!   (`src/config/sessions/transcript-payload.ts`), and are decoded here. One that cannot be decoded
//!   is counted from the `message_role` column, and the session carries a warning that says so.
//! - older: JSONL transcripts `agents/<agentId>/sessions/<sessionId>.jsonl` plus the `sessions.json`
//!   index beside them for labels and the channel a chat came from.
//! A session found in a database wins over the same id in the JSONL files.
//!
//! Events have the same shape in both layouts (the pi session format): a header
//! `{type:"session", id, cwd, timestamp}` and entries
//! `{type:"message", timestamp, message:{role, content, model, usage, stopReason}}`.
//!
//! Only `openclaw-agent.sqlite` is opened in an `agent` folder, and only the three tables above are
//! queried: the auth profile tables in the same file and the other files of that folder (auth
//! profiles, the incognito database) are never read. The `credentials` folder is never listed.
use super::antigravity::{num_cell, rows, str_cell, Row};
use super::common::{add_prompt, bump, empty_session, iso, iso_from_ms, read_cached, stamp_of, str_of, text_of, track_time, GroupCache, SessionCache, Turn};
use crate::model::{Session, SessionKind, ToolId, Turn as TurnState};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::OpenClaw];

/// A turn with no activity for this long is not running any more.
const RECENT_MS: f64 = 120_000.0;

/// The per-agent database (`src/state/openclaw-agent.paths.ts`).
const DB_NAME: &str = "openclaw-agent.sqlite";

fn safe_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && s.chars().next().map_or(false, |c| c.is_ascii_alphanumeric())
}

/// State folders for the given overrides, as `src/config/state-dir.ts` resolves them:
/// `OPENCLAW_STATE_DIR` names the folder itself, `OPENCLAW_HOME` replaces the home folder, and a
/// profile other than "default" uses `.openclaw-<profile>`. The default folders are always kept, so
/// history written without the overrides is still found.
fn state_dirs_from(home: &Path, state_dir: Option<&str>, oc_home: Option<&str>, profile: Option<&str>) -> Vec<PathBuf> {
    let expand = |p: &str| -> Option<PathBuf> {
        let p = p.trim();
        if p == "~" {
            return Some(home.to_path_buf());
        }
        if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
            return Some(home.join(rest));
        }
        Some(PathBuf::from(p)).filter(|x| x.is_absolute())
    };
    let mut v = vec![home.join(".openclaw"), home.join(".clawdbot"), home.join(".moltbot")];
    let base = oc_home.and_then(expand).unwrap_or_else(|| home.to_path_buf());
    v.push(base.join(".openclaw"));
    if let Some(p) = profile.map(str::trim).filter(|p| safe_name(p) && !p.eq_ignore_ascii_case("default")) {
        v.push(base.join(format!(".openclaw-{p}")));
    }
    if let Some(d) = state_dir.and_then(expand) {
        v.push(d);
    }
    let mut seen = HashSet::new();
    v.retain(|p| seen.insert(p.clone()));
    v
}

fn state_dirs(home: &Path) -> Vec<PathBuf> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let (dir, oc_home, profile) = (env("OPENCLAW_STATE_DIR"), env("OPENCLAW_HOME"), env("OPENCLAW_PROFILE"));
    state_dirs_from(home, dir.as_deref(), oc_home.as_deref(), profile.as_deref())
}

/// `agents/<agentId>` of every state folder.
fn agent_folders(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for base in state_dirs(home) {
        let agents = base.join("agents");
        let Ok(entries) = std::fs::read_dir(&agents) else { continue };
        for e in entries.flatten() {
            if e.file_type().map_or(false, |t| t.is_dir()) {
                out.push(agents.join(e.file_name()));
            }
        }
    }
    out.sort();
    out
}

/// `sessions` folders of every agent (the JSONL layout).
fn session_dirs(home: &Path) -> Vec<PathBuf> {
    agent_folders(home).into_iter().map(|a| a.join("sessions")).filter(|d| d.is_dir()).collect()
}

/// `agent` folders that hold a database (the SQLite layout).
fn db_dirs(home: &Path) -> Vec<PathBuf> {
    agent_folders(home).into_iter().map(|a| a.join("agent")).filter(|d| d.join(DB_NAME).is_file()).collect()
}

/// Folders this reader may open (added to the read allow-list). An `agent` folder is listed only
/// when it holds the database, and the reader opens nothing but that one file in it.
pub fn roots(home: &Path) -> Vec<PathBuf> {
    [session_dirs(home), db_dirs(home)].concat()
}

/// What the index says about one session.
#[derive(Default, Clone)]
struct Meta {
    key: String,
    label: Option<String>,
}

fn load_index(fs: &SafeFs, dir: &Path) -> HashMap<String, Meta> {
    let mut map = HashMap::new();
    let Ok(text) = fs.read_text(&dir.join("sessions.json")) else { return map };
    let Ok(Value::Object(o)) = serde_json::from_str::<Value>(&text) else { return map };
    for (key, e) in o {
        let Some(id) = str_of(&e["sessionId"]) else { continue };
        let label = ["label", "displayName", "subject"].iter().find_map(|k| str_of(&e[*k])).map(String::from);
        map.insert(id.to_string(), Meta { key, label });
    }
    map
}

/// The channel a session key points to: `agent:<id>:<channel>:...`, `cron:...` or `hook:...`.
fn origin_of(key: &str) -> Option<String> {
    if key.starts_with("cron:") {
        return Some("cron".into());
    }
    if key.starts_with("hook:") {
        return Some("webhook".into());
    }
    let parts: Vec<&str> = key.split(':').collect();
    if parts.len() >= 3 && parts[0] == "agent" {
        let c = parts[2];
        if c == "main" {
            return Some("cli".into());
        }
        if c != "subagent" && !c.is_empty() {
            return Some(c.to_string());
        }
    }
    None
}

/// Every conversation of this tool on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let now = now_ms();
    let mut out = Vec::new();
    let mut in_db: HashSet<String> = HashSet::new();
    let mut failed: Option<anyhow::Error> = None;
    for dir in db_dirs(home_dir) {
        match read_db(fs, &dir.join(DB_NAME), home, groups) {
            Ok(list) => {
                for mut s in list {
                    settle(&mut s, now);
                    if in_db.insert(s.id.clone()) {
                        out.push(s);
                    }
                }
            }
            Err(e) => failed = Some(e),
        }
    }
    for dir in session_dirs(home_dir) {
        let index = load_index(fs, &dir);
        for file in fs.list_files(&dir, false, Some(&|n: &str| n.ends_with(".jsonl"))) {
            let Ok(mut s) = read_cached(fs, &file, files, || read_file(fs, &file, home)) else { continue };
            if (s.user_messages == 0 && s.assistant_messages == 0) || in_db.contains(&s.id) {
                continue;
            }
            if let Some(m) = index.get(&s.id) {
                if s.title.is_none() {
                    s.title = m.label.clone();
                }
                s.origin = origin_of(&m.key).or(s.origin);
                if m.key.contains(":subagent:") {
                    s.kind = SessionKind::Subagent;
                }
            }
            if s.title.is_none() {
                s.title = s.prompts.first().map(|p| p.chars().take(80).collect());
            }
            out.push(s);
        }
    }
    // A database that could not be read is said, not passed over: otherwise the tool just looks unused.
    if let (true, Some(e)) = (out.is_empty(), failed) {
        return Err(e);
    }
    Ok(out)
}

fn stem(file: &Path) -> String {
    let n = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    n.strip_suffix(".jsonl").unwrap_or(&n).to_string()
}

fn entry_time(j: &Value) -> Option<String> {
    iso(&j["timestamp"]).or_else(|| iso(&j["message"]["timestamp"]))
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

const TEXT_PARTS: &[&str] = &["text", "input_text", "output_text"];

/// What is carried from one transcript event to the next while a session is built.
#[derive(Default)]
struct Acc {
    /// The last entry leaves the turn open (a prompt, a tool call or a tool result).
    last_open: bool,
    /// input + output + cache-write of every answer read so far.
    tokens: f64,
}

/// Adds one transcript event to a session. `at` is used when the event carries no time of its own.
fn apply(s: &mut Session, acc: &mut Acc, j: &Value, home: &str, at: Option<&str>) {
    let time = entry_time(j).or_else(|| at.map(String::from));
    let ty = j["type"].as_str().unwrap_or("");
    if ty == "session" {
        if s.id.is_empty() {
            if let Some(id) = str_of(&j["id"]) {
                s.id = id.to_string();
            }
        }
        if let Some(c) = str_of(&j["cwd"]) {
            s.cwd = Some(c.to_string());
            s.workspace_roots = vec![c.to_string()];
        }
        if str_of(&j["parentSession"]).is_some() {
            s.kind = SessionKind::Subagent;
        }
        track_time(s, time.as_deref());
        return;
    }
    if ty != "message" {
        return;
    }
    let m = &j["message"];
    track_time(s, time.as_deref());
    match m["role"].as_str().unwrap_or("") {
        "user" => {
            // `synthetic` marks context the host wrote as a user message; nobody typed it.
            let text = text_of(&m["content"], TEXT_PARTS);
            let text = text.trim();
            if !text.is_empty() && m["synthetic"].as_bool() != Some(true) {
                add_prompt(s, text, home);
            }
            acc.last_open = true;
        }
        "assistant" => {
            s.assistant_messages += 1;
            bump(&mut s.models, str_of(&m["model"]));
            let mut calls = false;
            if let Some(parts) = m["content"].as_array() {
                for p in parts {
                    if matches!(p["type"].as_str(), Some("toolCall" | "tool_use" | "toolUse")) {
                        calls = true;
                        bump(&mut s.tool_calls, str_of(&p["name"]));
                    }
                }
            }
            let text = text_of(&m["content"], TEXT_PARTS);
            if !text.trim().is_empty() {
                s.last_reply = Some(tail(text.trim(), 500));
                s.last_reply_at = time.clone();
            }
            // `usage` is {input, output, cacheRead, cacheWrite}; what was read from the cache is not new work.
            let u = &m["usage"];
            acc.tokens += ["input", "output", "cacheWrite"].iter().filter_map(|k| u[*k].as_f64()).filter(|n| n.is_finite() && *n > 0.0).sum::<f64>();
            let stop = m["stopReason"].as_str().unwrap_or("");
            acc.last_open = calls || stop == "toolUse";
        }
        "toolResult" => acc.last_open = true,
        _ => {}
    }
}

fn read_file(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let mut s = empty_session("", ToolId::OpenClaw, file);
    let mut acc = Acc::default();
    for line in fs.lines(file)? {
        let Some(j) = super::common::parse_line(&line) else { continue };
        apply(&mut s, &mut acc, &j, home, None);
    }
    if s.id.is_empty() {
        s.id = stem(file);
    }
    if acc.tokens > 0.0 {
        s.tokens = Some(acc.tokens as u64);
    }
    let recent = fs.stat(file).map_or(false, |(mtime, _)| iso_from_ms(mtime).is_some() && now_ms() - mtime < RECENT_MS);
    s.turn = Some(if acc.last_open && recent { TurnState::Running } else { TurnState::Done });
    Ok(s)
}

fn now_ms() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64
}

// ---------------------------------------------------------------- database layout

fn has_table(conn: &rusqlite::Connection, name: &str) -> bool {
    rows(conn, "select 1 from sqlite_master where type = 'table' and name = ?", &[name]).map_or(false, |r| !r.is_empty())
}

fn columns(conn: &rusqlite::Connection, table: &str) -> HashSet<String> {
    rows(conn, "select name from pragma_table_info(?)", &[table]).map(|r| r.iter().map(|x| str_cell(x, "name")).collect()).unwrap_or_default()
}

/// The wanted columns of a table that this version of it has. Naming the columns keeps the large
/// ones (`entry_json`, `row_transcript_json`) from being loaded, and a column added or missing in
/// another release does not make the query fail.
fn pick(conn: &rusqlite::Connection, table: &str, wanted: &[&str]) -> Result<Vec<Row>> {
    let have = columns(conn, table);
    let cols: Vec<&str> = wanted.iter().copied().filter(|c| have.contains(*c)).collect();
    if cols.is_empty() {
        return Ok(vec![]);
    }
    rows(conn, &format!("select {} from {table}", cols.join(", ")), &[])
}

fn text_cell(r: &Row, k: &str) -> Option<String> {
    Some(str_cell(r, k)).filter(|t| !t.is_empty())
}

fn ms_cell(r: &Row, k: &str) -> Option<f64> {
    Some(num_cell(r, k)).filter(|n| n.is_finite() && *n > 0.0)
}

/// OpenClaw never stores a compressed event larger than this, before or after decoding
/// (`MAX_COMPRESSED_EVENT_BYTES`, also a CHECK in the schema).
const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;

/// The JSON text of a compressed event. None unless it decodes to exactly `len` bytes of UTF-8,
/// as OpenClaw's own reader requires (`scripts/lib/sqlite-transcript-payload.mjs`).
fn unpack(blob: &[u8], len: i64) -> Option<String> {
    use std::io::Read;
    let len = usize::try_from(len).ok().filter(|n| (1..=MAX_EVENT_BYTES).contains(n))?;
    if blob.is_empty() || blob.len() > MAX_EVENT_BYTES {
        return None;
    }
    let decoder = ruzstd::decoding::StreamingDecoder::new(blob).ok()?;
    let mut raw = Vec::with_capacity(len);
    // One byte past the recorded length is enough to see that the frame holds more than it should.
    decoder.take(len as u64 + 1).read_to_end(&mut raw).ok()?;
    if raw.len() != len {
        return None;
    }
    String::from_utf8(raw).ok()
}

/// One session id being built from its rows.
struct Open {
    s: Session,
    acc: Acc,
    /// Compressed message events that could not be decoded, so their text was not read.
    packed: u32,
    packed_answers: bool,
    running: bool,
    /// The model the window row names, used when no answer names one.
    model: Option<String>,
}

fn read_db_all(fs: &SafeFs, db: &Path, home: &str) -> Result<Vec<Session>> {
    let conn = fs.open_db(db)?;
    if !["session_nodes", "session_windows", "transcript_events"].iter().all(|t| has_table(&conn, t)) {
        anyhow::bail!("this OpenClaw database has none of the session tables Crewroom knows (session_nodes, session_windows, transcript_events)");
    }
    // Session key -> its current session id and names.
    let nodes: HashMap<String, Row> = pick(&conn, "session_nodes", &["session_key", "current_session_id", "label", "display_name"])?.into_iter().map(|r| (str_cell(&r, "session_key"), r)).collect();
    let windows = pick(
        &conn,
        "session_windows",
        &["session_id", "session_key", "created_at", "started_at", "ended_at", "status", "channel", "model", "parent_session_key", "display_name"],
    )?;
    let mut open: HashMap<String, Open> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for w in &windows {
        let id = str_cell(w, "session_id");
        if id.is_empty() || open.contains_key(&id) {
            continue;
        }
        let key = str_cell(w, "session_key");
        let mut s = empty_session(&id, ToolId::OpenClaw, db);
        let node = nodes.get(&key);
        s.title = node.and_then(|n| text_cell(n, "label").or_else(|| text_cell(n, "display_name"))).or_else(|| text_cell(w, "display_name"));
        s.origin = origin_of(&key).or_else(|| text_cell(w, "channel"));
        if key.contains(":subagent:") {
            s.kind = SessionKind::Subagent;
            s.parent_id = text_cell(w, "parent_session_key").and_then(|p| nodes.get(&p)).and_then(|n| text_cell(n, "current_session_id"));
        }
        // Timestamps are epoch milliseconds.
        track_time(&mut s, ms_cell(w, "started_at").or_else(|| ms_cell(w, "created_at")).and_then(iso_from_ms).as_deref());
        track_time(&mut s, ms_cell(w, "ended_at").and_then(iso_from_ms).as_deref());
        order.push(id.clone());
        open.insert(id, Open { s, acc: Acc::default(), packed: 0, packed_answers: false, running: str_cell(w, "status") == "running", model: text_cell(w, "model") });
    }

    let have = columns(&conn, "transcript_events");
    let role = if have.contains("message_role") { "message_role" } else { "null" };
    let packed = if have.contains("event_zstd") && have.contains("event_utf8_bytes") { "event_zstd, event_utf8_bytes" } else { "null, null" };
    let mut st = conn.prepare(&format!("select session_id, event_json, created_at, {role}, {packed} from transcript_events order by session_id, seq"))?;
    let mut q = st.query([])?;
    while let Some(r) = q.next()? {
        let Some(o) = r.get::<_, Option<String>>(0)?.and_then(|sid| open.get_mut(&sid)) else { continue };
        let at = r.get::<_, Option<i64>>(2)?.and_then(|ms| iso_from_ms(ms as f64));
        // Stored as text, or compressed when it is 1024 bytes or more.
        let blob = r.get::<_, Option<Vec<u8>>>(4)?;
        let text = match r.get::<_, Option<String>>(1)? {
            Some(t) => Some(t),
            None => blob.as_deref().and_then(|b| unpack(b, r.get::<_, Option<i64>>(5).ok().flatten().unwrap_or(0))),
        };
        if let Some(text) = text {
            if let Some(j) = super::common::parse_line(&text) {
                apply(&mut o.s, &mut o.acc, &j, home, at.as_deref());
            }
            continue;
        }
        if blob.is_none() {
            continue;
        }
        // A compressed event that could not be decoded: only its role is known.
        track_time(&mut o.s, at.as_deref());
        match r.get::<_, Option<String>>(3)?.as_deref() {
            Some("user") => {
                o.s.user_messages += 1;
                o.packed += 1;
                o.acc.last_open = true;
            }
            Some("assistant") => {
                o.s.assistant_messages += 1;
                o.packed += 1;
                o.packed_answers = true;
                // The answer shown must be the last one: an older one would mislead.
                o.s.last_reply = None;
                o.s.last_reply_at = None;
                o.acc.last_open = false;
            }
            Some("toolResult") => o.acc.last_open = true,
            _ => {}
        }
    }

    let mut out = Vec::new();
    for id in order {
        let Some(Open { mut s, acc, packed, packed_answers, running, model }) = open.remove(&id) else { continue };
        if s.user_messages == 0 && s.assistant_messages == 0 {
            continue;
        }
        if s.models.is_empty() {
            if let Some(m) = model {
                s.models.insert(m, 1);
            }
        }
        // A total that leaves out the unread answers would be a wrong number, so none is given.
        if acc.tokens > 0.0 && !packed_answers {
            s.tokens = Some(acc.tokens as u64);
        }
        if packed > 0 {
            s.warnings.push(format!("{packed} compressed messages could not be decoded and were not read"));
        }
        if s.title.is_none() {
            s.title = s.prompts.first().map(|p| p.chars().take(80).collect());
        }
        s.modified_at = s.ended_at.clone();
        // Running is settled against the clock after any cache (see `settle`).
        s.turn = Some(if acc.last_open || running { TurnState::Running } else { TurnState::Done });
        out.push(s);
    }
    Ok(out)
}

/// A cached session may say Running long after it stopped: only a recent change keeps it open.
fn settle(s: &mut Session, now: f64) {
    if s.turn == Some(TurnState::Running) {
        let fresh = s.ended_at.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(false, |d| now - (d.timestamp_millis() as f64) < RECENT_MS);
        if !fresh {
            s.turn = Some(TurnState::Done);
        }
    }
}

fn read_db(fs: &SafeFs, db: &Path, home: &str, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    let stamp = stamp_of(fs, &[db, wal.as_path()]);
    let key = db.to_string_lossy().into_owned();
    if let (Some(st), Some((cached, s))) = (&stamp, groups.get(&key)) {
        if cached == st {
            return Ok(s.clone());
        }
    }
    let s = read_db_all(fs, db, home)?;
    if let Some(st) = stamp {
        groups.insert(key, (st, s.clone()));
    }
    Ok(s)
}

// ---------------------------------------------------------------- turns

fn turn_of(j: &Value) -> Option<Turn> {
    if j["type"].as_str() != Some("message") {
        return None;
    }
    let m = &j["message"];
    let role = match m["role"].as_str() {
        Some("user") if m["synthetic"].as_bool() != Some(true) => "person",
        Some("assistant") => "assistant",
        _ => return None,
    };
    let text = text_of(&m["content"], TEXT_PARTS);
    (!text.trim().is_empty()).then(|| Turn { role: role.into(), text: text.trim().to_string() })
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    let src = Path::new(&s.source_file);
    if src.file_name().map_or(false, |n| n == DB_NAME) {
        let conn = fs.open_db(src)?;
        let have = columns(&conn, "transcript_events");
        let packed = if have.contains("event_zstd") && have.contains("event_utf8_bytes") { "event_zstd, event_utf8_bytes" } else { "null, null" };
        let mut st = conn.prepare(&format!("select event_json, {packed} from transcript_events where session_id = ?1 order by seq"))?;
        let mut q = st.query([s.id.as_str()])?;
        let mut out = Vec::new();
        while let Some(r) = q.next()? {
            let text = match r.get::<_, Option<String>>(0)? {
                Some(t) => Some(t),
                None => r.get::<_, Option<Vec<u8>>>(1)?.and_then(|b| unpack(&b, r.get::<_, Option<i64>>(2).ok().flatten().unwrap_or(0))),
            };
            out.extend(text.and_then(|t| super::common::parse_line(&t)).and_then(|j| turn_of(&j)));
        }
        return Ok(out);
    }
    let mut out = Vec::new();
    for line in fs.lines(src)? {
        let Some(j) = super::common::parse_line(&line) else { continue };
        out.extend(turn_of(&j));
    }
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
/// `openclaw resume <query>` (docs/cli/resume.md) matches session keys, display names and labels,
/// never the session id, so a command is offered only for a fully qualified key
/// (`agent:<agentId>:...`). Crewroom lists conversations by session id, so for those none is offered.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    let parts: Vec<&str> = id.split(':').collect();
    let safe = |p: &&str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '@' | '+'));
    if tool != ToolId::OpenClaw || id.len() > 512 || parts.len() < 3 || parts[0] != "agent" || !parts.iter().all(safe) {
        return None;
    }
    Some(format!("openclaw resume {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};
    use std::fs;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn fixture(home: &Path) -> PathBuf {
        let dir = home.join(".openclaw").join("agents").join("main").join("sessions");
        let lines = [
            r#"{"type":"session","version":3,"id":"abc-1","timestamp":"2026-01-01T00:00:00.000Z","cwd":"D:\\proj"}"#,
            r#"{"type":"message","id":"a","timestamp":"2026-01-01T00:00:01.000Z","message":{"role":"user","content":[{"type":"text","text":"Fix the bug"}]}}"#,
            r#"{"type":"message","id":"b","timestamp":"2026-01-01T00:00:02.000Z","message":{"role":"assistant","model":"gpt-x","stopReason":"toolUse","content":[{"type":"toolCall","name":"exec"}]}}"#,
            r#"{"type":"message","id":"c","timestamp":"2026-01-01T00:00:03.000Z","message":{"role":"toolResult","content":[{"type":"text","text":"ok"}]}}"#,
            r#"{"type":"message","id":"d","timestamp":"2026-01-01T00:00:04.000Z","message":{"role":"assistant","model":"gpt-x","stopReason":"stop","content":[{"type":"text","text":"Fixed it."}]}}"#,
            "not json",
        ]
        .join("\n");
        write(&dir.join("abc-1.jsonl"), &lines);
        write(&dir.join("sessions.json"), r#"{"agent:main:telegram:group:1":{"sessionId":"abc-1","label":"Bug chat"}}"#);
        write(&dir.join("empty.jsonl"), "");
        write(&dir.join("broken.jsonl"), "{{{\n[1]\n");
        write(&dir.join("abc-1.jsonl.reset.2026"), "{}");
        dir
    }

    #[test]
    fn reads_transcripts_with_index() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = fixture(tmp.path());
        assert_eq!(roots(tmp.path()), vec![dir.clone()]);
        let sfs = SafeFs::new(roots(tmp.path()));
        let mut cache = SessionCache::new();
        let mut groups = GroupCache::new();
        let out = read(&sfs, tmp.path(), "", &mut cache, &mut groups).unwrap();
        assert_eq!(out.len(), 1);
        let a = &out[0];
        assert_eq!(a.id, "abc-1");
        assert_eq!(a.tool, ToolId::OpenClaw);
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(a.title.as_deref(), Some("Bug chat"));
        assert_eq!(a.origin.as_deref(), Some("telegram"));
        assert_eq!(a.prompts, vec!["Fix the bug".to_string()]);
        assert_eq!(a.assistant_messages, 2);
        assert_eq!(a.models.get("gpt-x"), Some(&2));
        assert_eq!(a.tool_calls.get("exec"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Fixed it."));
        assert_eq!(a.turn, Some(TurnState::Done));
        assert_eq!(a.started_at.as_deref(), Some("2026-01-01T00:00:00.000Z"));
        assert!(a.modified_at.is_some());
        // No usage was stored, so no token count is made up.
        assert_eq!(a.tokens, None);
        assert_eq!(read(&sfs, tmp.path(), "", &mut cache, &mut groups).unwrap().len(), 1);

        let t = turns(&sfs, a).unwrap();
        assert_eq!(t, vec![Turn { role: "person".into(), text: "Fix the bug".into() }, Turn { role: "assistant".into(), text: "Fixed it.".into() }]);
    }

    #[test]
    fn missing_folders_and_resume() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(roots(tmp.path()).is_empty());
        let sfs = SafeFs::new(roots(tmp.path()));
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert!(out.is_empty());
        // A session id is not something `openclaw resume` can find; a qualified key is.
        assert_eq!(resume(ToolId::OpenClaw, "abc-1"), None);
        assert_eq!(resume(ToolId::OpenClaw, "agent:main:bugfix").as_deref(), Some("openclaw resume agent:main:bugfix"));
        assert_eq!(resume(ToolId::OpenClaw, "agent:main:x; rm -rf /"), None);
        assert_eq!(resume(ToolId::OpenClaw, "agent::main"), None);
        assert_eq!(resume(ToolId::Zcode, "agent:main:bugfix"), None);
    }

    #[test]
    fn running_only_when_recent_and_open() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".clawdbot").join("agents").join("a").join("sessions");
        write(&dir.join("s.jsonl"), r#"{"type":"message","timestamp":"2026-01-01T00:00:01.000Z","message":{"role":"user","content":"hi"}}"#);
        let sfs = SafeFs::new(roots(tmp.path()));
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert_eq!(out[0].turn, Some(TurnState::Running));
        assert_eq!(out[0].id, "s");
    }

    #[test]
    fn state_folder_overrides() {
        let home = Path::new(if cfg!(windows) { "C:\\Users\\me" } else { "/home/me" });
        let other = if cfg!(windows) { "D:\\claw" } else { "/srv/claw" };
        assert_eq!(state_dirs_from(home, None, None, None), vec![home.join(".openclaw"), home.join(".clawdbot"), home.join(".moltbot")]);
        let v = state_dirs_from(home, Some(other), None, Some("work"));
        assert!(v.contains(&PathBuf::from(other)) && v.contains(&home.join(".openclaw-work")) && v.contains(&home.join(".openclaw")));
        let v = state_dirs_from(home, Some("~/state"), Some(other), Some("Default"));
        assert!(v.contains(&home.join("state")) && v.contains(&Path::new(other).join(".openclaw")));
        assert!(!v.iter().any(|p| p.to_string_lossy().contains(".openclaw-")));
        // A relative folder depends on where OpenClaw was started, and a profile is a plain name.
        assert_eq!(state_dirs_from(home, Some("relative/dir"), None, Some("../x")).len(), 3);
    }

    /// The three tables as `src/state/openclaw-agent-schema.sql` of 2026.11.5 declares them (the
    /// second CHECK of transcript_events, on navigation_json, is left out), plus one of the auth
    /// tables that live in the same file.
    const SCHEMA: &str = r#"
        CREATE TABLE session_nodes (
          session_key TEXT NOT NULL PRIMARY KEY, current_session_id TEXT NOT NULL, entry_json TEXT NOT NULL,
          session_started_at INTEGER, has_optional_references INTEGER NOT NULL DEFAULT 0, snapshot_revision INTEGER NOT NULL DEFAULT 0,
          legacy_acp_migration_json TEXT, entry_valid INTEGER NOT NULL DEFAULT 0 CHECK (entry_valid IN (-1, 0, 1)), updated_at INTEGER NOT NULL,
          status TEXT CHECK (status IS NULL OR status IN ('running', 'done', 'failed', 'killed', 'timeout')), created_at INTEGER,
          created_via TEXT, created_actor_type TEXT, created_actor_id TEXT, owner_actor_type TEXT, owner_actor_id TEXT, owner_assigned_by_type TEXT,
          owner_assigned_by_id TEXT, owner_assigned_at INTEGER, project_id TEXT, parent_session_key TEXT, spawned_by TEXT, fork_source_session_key TEXT,
          fork_source_session_id TEXT, fork_source_entry_id TEXT, label TEXT, display_name TEXT, category TEXT, icon TEXT, pinned_at INTEGER,
          archived_at INTEGER, last_read_at INTEGER, last_interaction_at INTEGER, last_activity_at INTEGER
        ) STRICT;
        CREATE TABLE session_windows (
          session_id TEXT NOT NULL PRIMARY KEY, session_key TEXT NOT NULL, previous_session_id TEXT, reason TEXT,
          session_scope TEXT NOT NULL DEFAULT 'conversation', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
          transcript_updated_at INTEGER DEFAULT NULL, row_transcript_json TEXT, row_transcript_updated_at INTEGER, transcript_observed_at INTEGER DEFAULT NULL,
          session_entry_provenance INTEGER NOT NULL DEFAULT 0, acp_owned INTEGER NOT NULL DEFAULT 0, plugin_owner_id TEXT, hook_external_content_source TEXT,
          started_at INTEGER, ended_at INTEGER, status TEXT CHECK (status IS NULL OR status IN ('running', 'done', 'failed', 'killed', 'timeout')),
          chat_type TEXT, channel TEXT, account_id TEXT, primary_conversation_id TEXT, model_provider TEXT, model TEXT, agent_harness_id TEXT,
          parent_session_key TEXT, spawned_by TEXT, display_name TEXT,
          FOREIGN KEY (session_key) REFERENCES session_nodes(session_key) ON DELETE CASCADE
        ) STRICT;
        CREATE TABLE transcript_events (
          session_id TEXT NOT NULL, seq INTEGER NOT NULL, event_json TEXT, created_at INTEGER NOT NULL, event_zstd BLOB,
          event_utf8_bytes INTEGER CHECK (event_utf8_bytes IS NULL OR event_utf8_bytes >= 0), navigation_json TEXT, navigation_type TEXT,
          navigation_custom_type TEXT, navigation_display INTEGER NOT NULL DEFAULT 0, message_role TEXT, navigation_last_type TEXT,
          navigation_last_custom_type TEXT, navigation_valid INTEGER NOT NULL DEFAULT 1,
          PRIMARY KEY (session_id, seq),
          FOREIGN KEY (session_id) REFERENCES "session_windows"(session_id) ON DELETE CASCADE,
          CHECK ((event_json IS NOT NULL AND event_zstd IS NULL) OR (event_json IS NULL AND event_zstd IS NOT NULL
              AND event_utf8_bytes IS NOT NULL AND event_utf8_bytes BETWEEN 1 AND 4194304 AND length(event_zstd) BETWEEN 1 AND 4194304
              AND navigation_json IS NOT NULL))
        ) STRICT;
        CREATE TABLE auth_profile_store (store_key TEXT NOT NULL PRIMARY KEY, store_json TEXT NOT NULL, updated_at INTEGER NOT NULL) STRICT;
    "#;

    fn db_path(home: &Path, agent: &str) -> PathBuf {
        home.join(".openclaw").join("agents").join(agent).join("agent").join(DB_NAME)
    }

    fn node(c: &Connection, key: &str, sid: &str, label: Option<&str>, name: Option<&str>) {
        c.execute("insert into session_nodes (session_key, current_session_id, entry_json, updated_at, label, display_name) values (?1,?2,'{}',1,?3,?4)", params![key, sid, label, name]).unwrap();
    }

    fn window(c: &Connection, sid: &str, key: &str, started: i64, status: Option<&str>, channel: Option<&str>, model: Option<&str>, parent: Option<&str>) {
        c.execute(
            "insert into session_windows (session_id, session_key, created_at, updated_at, started_at, status, channel, model, parent_session_key) values (?1,?2,?3,?3,?3,?4,?5,?6,?7)",
            params![sid, key, started, status, channel, model, parent],
        )
        .unwrap();
    }

    fn event(c: &Connection, sid: &str, seq: i64, at: i64, role: Option<&str>, json: &str) {
        c.execute("insert into transcript_events (session_id, seq, event_json, created_at, message_role) values (?1,?2,?3,?4,?5)", params![sid, seq, json, at, role]).unwrap();
    }

    /// An event of 1024 bytes or more: only the compressed bytes, their decoded length and the role are stored.
    fn packed_event(c: &Connection, sid: &str, seq: i64, at: i64, role: &str, frame: &[u8], utf8_bytes: i64) {
        c.execute(
            "insert into transcript_events (session_id, seq, created_at, event_zstd, event_utf8_bytes, navigation_json, message_role) values (?1,?2,?3,?4,?5,'{}',?6)",
            params![sid, seq, at, frame, utf8_bytes, role],
        )
        .unwrap();
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// Real zstd frames, made once with Node's `zlib.zstdCompressSync` (the call OpenClaw itself uses,
    /// `src/infra/zstd-codec.ts`). The first is this event, 1206 bytes of UTF-8:
    /// `{"type":"message","id":"c","parentId":"b","message":{"role":"user","content":"Add the hotel list. <FILL>","timestamp":1790000002000}}`
    /// and the second this one, 1350 bytes:
    /// `{"type":"message","id":"d","parentId":"c","message":{"role":"assistant","model":"gpt-x","stopReason":"stop","timestamp":1790000003000,"usage":{"input":50,"output":40,"cacheRead":900,"cacheWrite":10,"totalTokens":1000},"content":[{"type":"text","text":"Hotels added. <FILL>"}]}}`
    /// where <FILL> is "lorem ipsum" 90 times, separated by spaces.
    const USER_FRAME: (&str, i64) = ("28b52ffd60b6037d03008287171980a93a162b2ba8767fd66faaadb18a5c88e0c87020998c280849628c1118c2209076ebac7ea575f13ad4255c7f4d2160352954df66e08d45840a4e2ffbb256b8f85d0fa7afda3392c507c3b2bfe35c5c388d928b8f38aa5f4edf25d64804007042d0145efe2e4addc49a64", 1206);
    const ANSWER_FRAME: (&str, i64) = ("28b52ffd6046042d0600728d271f604bda06c6a54c366ea1e2c9af6d2394416f1f907b8a74dd7532094010dc0acbb2b03c25bc8e91145964041835260d46da6b7074d056c0b7d2567bdc963b56dab008287bfb7608bcf641122e8137a90a6538f2b8dd40277b3b027c274b9d2b98dcee4ee0120508fc4ad9ace9f4ed78b59caa58db7cbb0340afc5f148cdb6cae6c39cc72b5ae40ada8f83568ae4badd1c6fceedba48664dc7eb7ae82b010d00a7f0f24725f66561409baa6806712681af037f681b4ec2300f0fcadaa2ca4d824906", 1350);

    fn fill() -> String {
        vec!["lorem ipsum"; 90].join(" ")
    }

    const T0: i64 = 1_790_000_000_000;

    fn db_fixture(home: &Path) -> PathBuf {
        let db = db_path(home, "main");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let c = Connection::open(&db).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        c.execute("insert into auth_profile_store values ('k','{\"token\":\"SECRET\"}',1)", []).unwrap();
        node(&c, "agent:main:main", "s-main", Some("Release notes"), Some("generated title"));
        node(&c, "agent:main:telegram:group:7", "s-tg2", None, Some("Family group"));
        node(&c, "agent:main:subagent:42", "s-sub", None, None);
        window(&c, "s-main", "agent:main:main", T0, Some("done"), None, Some("claude-x"), None);
        // The same key had an earlier transcript before a daily reset.
        window(&c, "s-tg1", "agent:main:telegram:group:7", T0 - 86_400_000, Some("done"), Some("telegram"), Some("gpt-x"), None);
        window(&c, "s-tg2", "agent:main:telegram:group:7", T0, Some("done"), Some("telegram"), Some("gpt-x"), None);
        window(&c, "s-sub", "agent:main:subagent:42", T0, Some("done"), None, None, Some("agent:main:main"));
        window(&c, "s-empty", "agent:main:main", T0, None, None, None, None);

        event(&c, "s-main", 1, T0, None, r#"{"type":"session","version":3,"id":"s-main","timestamp":"2026-09-21T14:13:20.000Z","cwd":"/work/app"}"#);
        event(&c, "s-main", 2, T0 + 1000, Some("user"), r#"{"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"Write the release notes","timestamp":1790000001000}}"#);
        event(&c, "s-main", 3, T0 + 1500, Some("user"), r#"{"type":"message","id":"a2","parentId":"a","message":{"role":"user","synthetic":true,"content":"host context","timestamp":1790000001500}}"#);
        event(
            &c,
            "s-main",
            4,
            T0 + 2000,
            Some("assistant"),
            r#"{"type":"message","id":"b","parentId":"a2","message":{"role":"assistant","provider":"anthropic","model":"claude-x","stopReason":"toolUse","timestamp":1790000002000,"usage":{"input":100,"output":20,"cacheRead":5000,"cacheWrite":30,"totalTokens":5150},"content":[{"type":"thinking","thinking":"hm"},{"type":"toolCall","id":"t1","name":"read","arguments":{}}]}}"#,
        );
        event(&c, "s-main", 5, T0 + 3000, Some("toolResult"), r#"{"type":"message","id":"c","parentId":"b","message":{"role":"toolResult","toolCallId":"t1","toolName":"read","content":[{"type":"text","text":"ok"}],"isError":false,"timestamp":1790000003000}}"#);
        event(&c, "s-main", 6, T0 + 4000, None, r#"{"type":"compaction","id":"k","parentId":"c","firstKeptEntryId":"a","tokensBefore":9}"#);
        event(
            &c,
            "s-main",
            7,
            T0 + 5000,
            Some("assistant"),
            r#"{"type":"message","id":"d","parentId":"k","message":{"role":"assistant","model":"claude-x","stopReason":"stop","timestamp":1790000005000,"usage":{"input":7,"output":3,"cacheRead":0,"cacheWrite":0,"totalTokens":10},"content":[{"type":"text","text":"Notes written."}]}}"#,
        );

        event(&c, "s-tg1", 1, T0 - 86_400_000, Some("user"), r#"{"type":"message","id":"a","message":{"role":"user","content":[{"type":"text","text":"Yesterday's question"}]}}"#);
        event(&c, "s-tg1", 2, T0 - 86_399_000, Some("assistant"), r#"{"type":"message","id":"b","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"Short answer."}]}}"#);

        event(&c, "s-tg2", 1, T0, Some("user"), r#"{"type":"message","id":"a","message":{"role":"user","content":"Plan the trip"}}"#);
        event(&c, "s-tg2", 2, T0 + 1000, Some("assistant"), r#"{"type":"message","id":"b","message":{"role":"assistant","model":"gpt-x","stopReason":"stop","usage":{"input":9,"output":1,"cacheRead":0,"cacheWrite":0},"content":[{"type":"text","text":"On it."}]}}"#);
        packed_event(&c, "s-tg2", 3, T0 + 2000, "user", &unhex(USER_FRAME.0), USER_FRAME.1);
        packed_event(&c, "s-tg2", 4, T0 + 3000, "assistant", &unhex(ANSWER_FRAME.0), ANSWER_FRAME.1);

        event(&c, "s-sub", 1, T0, Some("user"), r#"{"type":"message","id":"a","message":{"role":"user","content":"look around"}}"#);
        db
    }

    #[test]
    fn reads_the_sqlite_store() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let db = db_fixture(home);
        // Other files of the agent folder must never be opened.
        write(&db.parent().unwrap().join("auth-profiles.json"), r#"{"token":"SECRET"}"#);
        write(&db.parent().unwrap().join("incognito-openclaw-agent.sqlite"), "x");
        assert_eq!(roots(home), vec![db.parent().unwrap().to_path_buf()]);
        let sfs = SafeFs::new(roots(home));
        let (mut files, mut groups) = (SessionCache::new(), GroupCache::new());
        let out = read(&sfs, home, "", &mut files, &mut groups).unwrap();
        let ids: Vec<&str> = out.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(out.len(), 4, "{ids:?}");

        let a = out.iter().find(|s| s.id == "s-main").unwrap();
        assert_eq!(a.source_file, db.to_string_lossy());
        assert_eq!(a.title.as_deref(), Some("Release notes"));
        assert_eq!(a.origin.as_deref(), Some("cli"));
        assert_eq!(a.kind, SessionKind::Main);
        assert_eq!(a.cwd.as_deref(), Some("/work/app"));
        assert_eq!(a.prompts, vec!["Write the release notes".to_string()]);
        assert_eq!((a.user_messages, a.assistant_messages), (1, 2));
        assert_eq!(a.models.get("claude-x"), Some(&2));
        assert_eq!(a.tool_calls.get("read"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Notes written."));
        assert_eq!(a.last_reply_at.as_deref(), Some("2026-09-21T14:13:25.000Z"));
        // input + output + cache-write of both answers; what was read from the cache is left out.
        assert_eq!(a.tokens, Some(160));
        assert_eq!(a.started_at.as_deref(), Some("2026-09-21T14:13:20.000Z"));
        assert_eq!(a.ended_at.as_deref(), Some("2026-09-21T14:13:25.000Z"));
        assert_eq!(a.turn, Some(TurnState::Done));
        assert!(a.warnings.is_empty());

        // An earlier transcript of the same key is its own conversation; the window says the model.
        let old = out.iter().find(|s| s.id == "s-tg1").unwrap();
        assert_eq!(old.origin.as_deref(), Some("telegram"));
        assert_eq!(old.title.as_deref(), Some("Family group"));
        assert_eq!(old.models.get("gpt-x"), Some(&1));
        assert_eq!(old.tokens, None);

        // Compressed events are decoded and read like the others.
        let b = out.iter().find(|s| s.id == "s-tg2").unwrap();
        assert_eq!((b.user_messages, b.assistant_messages), (2, 2));
        // Stored prompts are shortened; the whole text is checked through `turns` below.
        assert_eq!(b.prompts.len(), 2);
        assert!(b.prompts[1].starts_with("Add the hotel list. lorem ipsum"));
        assert_eq!(b.last_reply, Some(tail(&format!("Hotels added. {}", fill()), 500)));
        assert_eq!(b.last_reply_at.as_deref(), Some("2026-09-21T14:13:23.000Z"));
        assert_eq!(b.tokens, Some(110));
        assert_eq!(b.models.get("gpt-x"), Some(&2));
        assert!(b.warnings.is_empty());
        assert_eq!(b.ended_at.as_deref(), Some("2026-09-21T14:13:23.000Z"));

        let sub = out.iter().find(|s| s.id == "s-sub").unwrap();
        assert_eq!(sub.kind, SessionKind::Subagent);
        assert_eq!(sub.parent_id.as_deref(), Some("s-main"));
        // Its last entry is a prompt, but that was long ago: not running.
        assert_eq!(sub.turn, Some(TurnState::Done));

        let t = turns(&sfs, a).unwrap();
        assert_eq!(t, vec![Turn { role: "person".into(), text: "Write the release notes".into() }, Turn { role: "assistant".into(), text: "Notes written.".into() }]);
        let tb = turns(&sfs, b).unwrap();
        assert_eq!(tb.len(), 4);
        assert_eq!(tb[2], Turn { role: "person".into(), text: format!("Add the hotel list. {}", fill()) });
        assert_eq!(tb[3], Turn { role: "assistant".into(), text: format!("Hotels added. {}", fill()) });
        // Second read comes from the cache.
        assert_eq!(read(&sfs, home, "", &mut files, &mut groups).unwrap().len(), 4);
        let opened = sfs.opened();
        assert!(opened.iter().all(|p| p.ends_with(DB_NAME) && !p.contains("incognito")), "{opened:?}");
    }

    #[test]
    fn unpack_checks_the_frame_and_its_recorded_length() {
        let frame = unhex(USER_FRAME.0);
        let text = unpack(&frame, USER_FRAME.1).unwrap();
        assert_eq!(text.len(), 1206);
        assert!(text.starts_with(r#"{"type":"message","id":"c""#) && text.ends_with("}}"));
        // The decoded length must be the recorded one, neither shorter nor longer.
        assert_eq!(unpack(&frame, 1205), None);
        assert_eq!(unpack(&frame, 1207), None);
        assert_eq!(unpack(&frame, 0), None);
        assert_eq!(unpack(&frame, -1), None);
        assert_eq!(unpack(&frame, MAX_EVENT_BYTES as i64 + 1), None);
        assert_eq!(unpack(&[], 10), None);
        assert_eq!(unpack(b"not a zstd frame", 10), None);
        assert_eq!(unpack(&frame[..frame.len() - 5], USER_FRAME.1), None);
    }

    #[test]
    fn compressed_events_that_cannot_be_decoded_are_counted_and_said() {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_path(tmp.path(), "main");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let c = Connection::open(&db).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        node(&c, "agent:main:main", "s1", None, None);
        window(&c, "s1", "agent:main:main", T0, Some("done"), None, None, None);
        event(&c, "s1", 1, T0, Some("user"), r#"{"type":"message","id":"a","message":{"role":"user","content":"Plan the trip"}}"#);
        event(&c, "s1", 2, T0 + 1000, Some("assistant"), r#"{"type":"message","id":"b","message":{"role":"assistant","stopReason":"stop","usage":{"input":9,"output":1,"cacheRead":0,"cacheWrite":0},"content":[{"type":"text","text":"On it."}]}}"#);
        // A good frame, then one that is not zstd and one whose recorded length is wrong.
        packed_event(&c, "s1", 3, T0 + 2000, "user", &unhex(USER_FRAME.0), USER_FRAME.1);
        packed_event(&c, "s1", 4, T0 + 3000, "user", &[0x28, 0xb5, 0x2f, 0xfd, 0x00], 2000);
        packed_event(&c, "s1", 5, T0 + 4000, "assistant", &unhex(ANSWER_FRAME.0), ANSWER_FRAME.1 + 1);
        drop(c);
        let sfs = SafeFs::new(roots(tmp.path()));
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        let a = &out[0];
        assert_eq!((a.user_messages, a.assistant_messages), (3, 2));
        assert_eq!(a.prompts.len(), 2);
        // The last answer was not read, so no older one is shown and no partial total is given.
        assert_eq!(a.last_reply, None);
        assert_eq!(a.tokens, None);
        assert_eq!(a.warnings, vec!["2 compressed messages could not be decoded and were not read".to_string()]);
        assert_eq!(a.ended_at.as_deref(), Some("2026-09-21T14:13:24.000Z"));
        assert_eq!(turns(&sfs, a).unwrap().len(), 3);
    }

    #[test]
    fn open_turn_in_a_fresh_database_is_running() {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_path(tmp.path(), "main");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let c = Connection::open(&db).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        let now = now_ms() as i64;
        node(&c, "agent:main:main", "s1", None, None);
        window(&c, "s1", "agent:main:main", now, Some("running"), None, None, None);
        event(&c, "s1", 1, now, Some("user"), r#"{"type":"message","id":"a","message":{"role":"user","content":"go"}}"#);
        drop(c);
        let sfs = SafeFs::new(roots(tmp.path()));
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert_eq!(out[0].turn, Some(TurnState::Running));
        assert_eq!(out[0].title.as_deref(), Some("go"));
        let mut old = out[0].clone();
        old.ended_at = Some("2020-01-01T00:00:00.000Z".into());
        settle(&mut old, now_ms());
        assert_eq!(old.turn, Some(TurnState::Done));
    }

    #[test]
    fn database_wins_over_the_same_transcript_file() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        fixture(home); // abc-1 as a JSONL transcript
        let db = db_path(home, "main");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let c = Connection::open(&db).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        node(&c, "agent:main:main", "abc-1", Some("Migrated"), None);
        window(&c, "abc-1", "agent:main:main", T0, None, None, None, None);
        event(&c, "abc-1", 1, T0, Some("user"), r#"{"type":"message","id":"a","message":{"role":"user","content":"Fix the bug"}}"#);
        drop(c);
        let sfs = SafeFs::new(roots(home));
        let out = read(&sfs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title.as_deref(), Some("Migrated"));
        assert_eq!(out[0].source_file, db.to_string_lossy());
    }

    #[test]
    fn says_so_when_a_database_has_tables_it_does_not_know() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let db = db_path(home, "main");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        Connection::open(&db).unwrap().execute_batch("create table session_nodes_v2 (session_key text);").unwrap();
        let sfs = SafeFs::new(roots(home));
        assert!(read(&sfs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).is_err());
        // Older transcripts beside it are still listed.
        fixture(home);
        let sfs = SafeFs::new(roots(home));
        assert_eq!(read(&sfs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap().len(), 1);
    }

    #[test]
    fn older_database_without_the_compressed_column() {
        let tmp = tempfile::tempdir().unwrap();
        let db = db_path(tmp.path(), "main");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "create table session_nodes (session_key text primary key, current_session_id text, entry_json text, updated_at integer);
             create table session_windows (session_id text primary key, session_key text, created_at integer, updated_at integer);
             create table transcript_events (session_id text, seq integer, event_json text, created_at integer);",
        )
        .unwrap();
        c.execute("insert into session_nodes values ('hook:1','s1','{}',1)", []).unwrap();
        c.execute("insert into session_windows values ('s1','hook:1',?1,?1)", params![T0]).unwrap();
        c.execute("insert into transcript_events values ('s1',1,?1,?2)", params![r#"{"type":"message","message":{"role":"user","content":"ping"}}"#, T0]).unwrap();
        drop(c);
        let sfs = SafeFs::new(roots(tmp.path()));
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].origin.as_deref(), Some("webhook"));
        assert_eq!(out[0].started_at.as_deref(), Some("2026-09-21T14:13:20.000Z"));
    }
}
