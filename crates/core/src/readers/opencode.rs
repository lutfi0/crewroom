//! Reader for OpenCode (opencode.ai, github.com/sst/opencode). Read-only.
//!
//! Two on-disk layouts, both under OpenCode's data folder (~/.local/share/opencode, or
//! %APPDATA%\opencode on Windows, or $XDG_DATA_HOME/opencode):
//! - 1.2 and newer: a SQLite database `opencode.db` (channel builds: `opencode-<channel>.db`) with
//!   `session`, `message` and `part` tables; message.data and part.data are JSON.
//!   2.x renamed them: `session_v2` (which also carries the model and the token counts) and
//!   `session_message`, whose data holds an answer's parts inline as `content`. A database that was
//!   upgraded can hold both sets; the newer one wins for a session found in both.
//! - older: JSON files storage/session/<projectID>/<sessionID>.json, storage/message/<sessionID>/
//!   <messageID>.json, storage/part/<messageID>/<partID>.json, storage/project/<projectID>.json.
//! The migration to SQLite keeps the old files, so a session found in a database wins over the
//! same id in the JSON files. Nothing else in the data folder (auth.json!) is ever opened.
use super::antigravity::{num_cell, rows, str_cell, Row};
use super::common::{add_prompt, empty_session, iso, iso_from_ms, read_cached, stamp_of, GroupCache, SessionCache, Turn as TurnMsg};
use crate::model::{Limit, Session, SessionKind, ToolId, Turn};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::types::Value as Sql;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::OpenCode];

/// A turn counts as running only while the session changed this recently (ms).
const LIVE_MS: f64 = 120_000.0;

static NOT_TYPED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(<|\[Request interrupted)").unwrap());
static LIMIT_TEXT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)rate.?limit|quota|usage limit|too many requests|\b429\b").unwrap());
static DB_NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^opencode(-[A-Za-z0-9_.-]+)?\.db$").unwrap());
static SAFE_ID: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_-]+$").unwrap());
static PLACEHOLDER_TITLE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(New session|Child session) - ").unwrap());

/// OpenCode's data folders on this computer (they may not exist).
fn data_dirs(home: &Path) -> Vec<PathBuf> {
    let mut v = vec![home.join(".local").join("share").join("opencode"), home.join("AppData").join("Roaming").join("opencode")];
    if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        v.push(PathBuf::from(x).join("opencode"));
    }
    v.dedup();
    v
}

/// Folders this reader may open (added to the read allow-list). The data folder is needed for the
/// database; the reader opens only the database files and storage/ below it, and SafeFs refuses
/// auth.json and other credential-like files anyway.
pub fn roots(home: &Path) -> Vec<PathBuf> {
    data_dirs(home)
}

fn now_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

/// What one part of a message contributes (text of typed parts, tool name of tool parts).
#[derive(Default, Clone)]
struct Part {
    kind: String,
    text: String,
    synthetic: bool,
    tool: String,
}

#[derive(Default, Clone)]
struct Msg {
    id: String,
    role: String,
    created: f64,
    completed: Option<f64>,
    model: String,
    error: String,
    parts: Vec<Part>,
}

struct Meta {
    parent: Option<String>,
    dir: Option<String>,
    title: Option<String>,
    created: f64,
    updated: f64,
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

fn pos(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| *n > 0.0)
}

fn msg_from_json(id: &str, j: &Value) -> Msg {
    let model = if !j["modelID"].is_null() { &j["modelID"] } else { &j["model"]["modelID"] };
    Msg {
        id: id.to_string(),
        role: j["role"].as_str().unwrap_or("").to_string(),
        created: j["time"]["created"].as_f64().unwrap_or(0.0),
        completed: pos(&j["time"]["completed"]),
        model: model.as_str().unwrap_or("").to_string(),
        error: if j["error"].is_null() { String::new() } else { j["error"].to_string() },
        parts: vec![],
    }
}

fn part_from_json(j: &Value) -> Part {
    Part {
        kind: j["type"].as_str().unwrap_or("").to_string(),
        text: text_of(&j["text"]),
        synthetic: j["synthetic"] == Value::Bool(true),
        tool: j["tool"].as_str().unwrap_or("").to_string(),
    }
}

/// Builds one session from its messages. None when nothing was said.
fn build(id: &str, meta: &Meta, mut msgs: Vec<Msg>, source: &Path, home: &str) -> Option<Session> {
    msgs.sort_by(|a, b| a.created.partial_cmp(&b.created).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.id.cmp(&b.id)));
    let mut s = empty_session(id, ToolId::OpenCode, source);
    s.origin = Some("cli".into());
    s.title = meta.title.clone().filter(|t| !t.is_empty() && !PLACEHOLDER_TITLE.is_match(t));
    if let Some(d) = meta.dir.as_ref().filter(|d| !d.is_empty() && d.as_str() != "/") {
        s.cwd = Some(d.clone());
        s.workspace_roots = vec![d.clone()];
    }
    if let Some(p) = meta.parent.as_ref().filter(|p| !p.is_empty()) {
        s.kind = SessionKind::Subagent;
        s.parent_id = Some(p.clone());
    }
    let mut last_ms = meta.updated.max(meta.created);
    s.started_at = iso(&Value::from(meta.created));
    let mut open_assistant = false;
    let mut last_assistant: Option<&Msg> = None;
    for m in &msgs {
        last_ms = last_ms.max(m.created).max(m.completed.unwrap_or(0.0));
        if s.started_at.is_none() && m.created > 0.0 {
            s.started_at = iso_from_ms(m.created);
        }
        match m.role.as_str() {
            "user" => {
                for p in &m.parts {
                    let t = p.text.trim();
                    if p.kind == "text" && !p.synthetic && !t.is_empty() && !NOT_TYPED.is_match(t) {
                        add_prompt(&mut s, t, home);
                    }
                }
            }
            "assistant" => {
                s.assistant_messages += 1;
                if !m.model.is_empty() {
                    *s.models.entry(m.model.clone()).or_insert(0) += 1;
                }
                for p in &m.parts {
                    if p.kind == "tool" && !p.tool.is_empty() {
                        *s.tool_calls.entry(p.tool.clone()).or_insert(0) += 1;
                    }
                    if p.kind == "text" && !p.synthetic && !p.text.trim().is_empty() {
                        s.last_reply = Some(tail(p.text.trim(), 500));
                        s.last_reply_at = iso_from_ms(m.completed.unwrap_or(m.created));
                    }
                }
                open_assistant = m.completed.is_none() && m.error.is_empty();
                last_assistant = Some(m);
            }
            _ => {}
        }
    }
    if s.user_messages == 0 && s.assistant_messages == 0 {
        return None;
    }
    s.ended_at = iso_from_ms(last_ms);
    s.modified_at = s.ended_at.clone();
    if let Some(m) = last_assistant.filter(|m| !m.error.is_empty() && LIMIT_TEXT.is_match(&m.error)) {
        s.limit = Some(Limit { at: iso_from_ms(m.completed.unwrap_or(m.created).max(1.0)).unwrap_or_default(), resets_at: None, text: Some(tail(&m.error, 200)) });
    }
    // Running is settled against the clock after any cache (see `settle`).
    s.turn = Some(if open_assistant { Turn::Running } else { Turn::Done });
    Some(s)
}

/// A cached session may say Running long after it stopped: only a recent change keeps it open.
fn settle(s: &mut Session, now: f64) {
    if s.turn == Some(Turn::Running) {
        let fresh = s
            .ended_at
            .as_deref()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map_or(false, |d| now - (d.timestamp_millis() as f64) < LIVE_MS);
        if !fresh {
            s.turn = Some(Turn::Done);
        }
    }
}

// ---------------------------------------------------------------- database layout

fn open_wal(db: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", db.display()))
}

fn has_table(conn: &rusqlite::Connection, name: &str) -> bool {
    rows(conn, "select 1 from sqlite_master where type = 'table' and name = ?", &[name]).map_or(false, |r| !r.is_empty())
}

fn read_db_all(fs: &SafeFs, db: &Path, home: &str) -> Result<Vec<Session>> {
    let conn = fs.open_db(db)?;
    let (old, new) = (has_table(&conn, "session") && has_table(&conn, "message"), has_table(&conn, "session_v2") && has_table(&conn, "session_message"));
    if !old && !new {
        anyhow::bail!("this OpenCode database has neither the session tables Crewroom knows");
    }
    let mut out = if new { read_db_v2(&conn, db, home)? } else { vec![] };
    if old {
        let have: HashSet<String> = out.iter().map(|s| s.id.clone()).collect();
        out.extend(read_db_v1(&conn, db, home)?.into_iter().filter(|s| !have.contains(&s.id)));
    }
    Ok(out)
}

/// The 2.x layout. Only what is needed is pulled out of each message, so large tool output is never loaded.
fn read_db_v2(conn: &rusqlite::Connection, db: &Path, home: &str) -> Result<Vec<Session>> {
    let metas = rows(conn, "select * from session_v2", &[])?;
    let mut by_session: HashMap<String, Vec<Msg>> = HashMap::new();
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    let msgs = rows(
        conn,
        "select id, session_id, type, time_created, json_extract(data,'$.text') txt, json_extract(data,'$.model.id') model,
                json_extract(data,'$.time.completed') completed, json_extract(data,'$.error.message') err
           from session_message where type in ('user','assistant') order by session_id, seq",
        &[],
    )?;
    for r in &msgs {
        let (sid, id, role) = (str_cell(r, "session_id"), str_cell(r, "id"), str_cell(r, "type"));
        let mut m = Msg { id: id.clone(), role: role.clone(), created: num_cell(r, "time_created").max(0.0), completed: Some(num_cell(r, "completed")).filter(|n| *n > 0.0), model: str_cell(r, "model"), error: str_cell(r, "err"), parts: vec![] };
        if role == "user" {
            m.parts.push(Part { kind: "text".into(), text: str_cell(r, "txt"), synthetic: false, tool: String::new() });
        }
        let list = by_session.entry(sid.clone()).or_default();
        index.insert((sid, id), list.len());
        list.push(m);
    }
    let parts = rows(
        conn,
        "select m.id message_id, m.session_id, json_extract(e.value,'$.type') kind, json_extract(e.value,'$.text') txt, json_extract(e.value,'$.name') tool
           from session_message m, json_each(m.data,'$.content') e
          where m.type = 'assistant' and json_extract(e.value,'$.type') in ('text','tool') order by m.session_id, m.seq, e.key",
        &[],
    )?;
    for r in &parts {
        let key = (str_cell(r, "session_id"), str_cell(r, "message_id"));
        if let (Some(i), Some(list)) = (index.get(&key), by_session.get_mut(&key.0)) {
            let kind = str_cell(r, "kind");
            list[*i].parts.push(Part { text: if kind == "text" { str_cell(r, "txt") } else { String::new() }, kind, synthetic: false, tool: str_cell(r, "tool") });
        }
    }
    let mut out = Vec::new();
    for r in &metas {
        let id = str_cell(r, "id");
        if id.is_empty() {
            continue;
        }
        let text = |k: &str| Some(str_cell(r, k)).filter(|t| !t.is_empty());
        let meta = Meta { parent: text("parent_id"), dir: text("directory"), title: text("title"), created: num_cell(r, "time_created").max(0.0), updated: num_cell(r, "time_updated").max(0.0) };
        let Some(mut s) = build(&id, &meta, by_session.remove(&id).unwrap_or_default(), db, home) else { continue };
        // The session row keeps the running totals; what was read from the cache is not new work.
        let n = |k: &str| num_cell(r, k).max(0.0);
        let tokens = n("tokens_input") + n("tokens_output") + n("tokens_reasoning") + n("tokens_cache_write");
        if tokens > 0.0 {
            s.tokens = Some(tokens as u64);
        }
        // A conversation whose answers all failed still says which model it was set to.
        if s.models.is_empty() {
            if let Some(m) = text("model").and_then(|m| serde_json::from_str::<Value>(&m).ok()).and_then(|m| m["id"].as_str().map(String::from)) {
                s.models.insert(m, 1);
            }
        }
        out.push(s);
    }
    Ok(out)
}

fn read_db_v1(conn: &rusqlite::Connection, db: &Path, home: &str) -> Result<Vec<Session>> {
    let metas = rows(&conn, "select id, parent_id, directory, title, time_created, time_updated from session", &[])?;
    let mut by_session: HashMap<String, Vec<Msg>> = HashMap::new();
    let mut index: HashMap<(String, String), (usize,)> = HashMap::new();
    for r in rows(&conn, "select id, session_id, time_created, data from message", &[])? {
        let sid = str_cell(&r, "session_id");
        let id = str_cell(&r, "id");
        let Some(Ok(j)) = (match r.get("data") {
            Some(Sql::Text(t)) => Some(serde_json::from_str::<Value>(t)),
            _ => None,
        }) else {
            continue;
        };
        let mut m = msg_from_json(&id, &j);
        if m.created <= 0.0 {
            m.created = num_cell(&r, "time_created").max(0.0);
        }
        let list = by_session.entry(sid.clone()).or_default();
        index.insert((sid, id), (list.len(),));
        list.push(m);
    }
    // Only what is needed is pulled out of each part, so large tool output is never loaded.
    let parts = rows(
        &conn,
        "select message_id, session_id, json_extract(data,'$.type') kind, json_extract(data,'$.text') txt,
                json_extract(data,'$.synthetic') syn, json_extract(data,'$.tool') tool
           from part where json_extract(data,'$.type') in ('text','tool') order by time_created, id",
        &[],
    )?;
    for r in &parts {
        let key = (str_cell(r, "session_id"), str_cell(r, "message_id"));
        if let (Some((i,)), Some(list)) = (index.get(&key), by_session.get_mut(&key.0)) {
            list[*i].parts.push(Part {
                kind: str_cell(r, "kind"),
                text: match r.get("txt") {
                    Some(Sql::Text(t)) => t.clone(),
                    _ => String::new(),
                },
                synthetic: matches!(r.get("syn"), Some(Sql::Integer(1))) || str_cell(r, "syn") == "true",
                tool: str_cell(r, "tool"),
            });
        }
    }
    let mut out = Vec::new();
    for r in &metas {
        let id = str_cell(r, "id");
        if id.is_empty() {
            continue;
        }
        let text = |k: &str| Some(str_cell(r, k)).filter(|t| !t.is_empty());
        let meta = Meta {
            parent: text("parent_id"),
            dir: match r.get("directory") {
                Some(Sql::Text(t)) => Some(t.clone()),
                _ => None,
            },
            title: text("title"),
            created: num_cell(r, "time_created").max(0.0),
            updated: num_cell(r, "time_updated").max(0.0),
        };
        if let Some(s) = build(&id, &meta, by_session.remove(&id).unwrap_or_default(), db, home) {
            out.push(s);
        }
    }
    Ok(out)
}

fn read_db(fs: &SafeFs, db: &Path, home: &str, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let wal = open_wal(db);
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

// ---------------------------------------------------------------- JSON file layout

fn json_files(fs: &SafeFs, dir: &Path) -> Vec<PathBuf> {
    fs.list_files(dir, false, Some(&|n: &str| n.ends_with(".json")))
}

fn read_json(fs: &SafeFs, file: &Path) -> Option<Value> {
    serde_json::from_str::<Value>(&fs.read_text(file).ok()?).ok().filter(|v| v.is_object())
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn load_msgs(fs: &SafeFs, storage: &Path, sid: &str) -> Vec<Msg> {
    let mut msgs = Vec::new();
    for f in json_files(fs, &storage.join("message").join(sid)) {
        let Some(j) = read_json(fs, &f) else { continue };
        let id = j["id"].as_str().map(String::from).unwrap_or_else(|| stem(&f));
        if !SAFE_ID.is_match(&id) {
            continue;
        }
        let mut m = msg_from_json(&id, &j);
        for pf in json_files(fs, &storage.join("part").join(&id)) {
            if let Some(pj) = read_json(fs, &pf) {
                m.parts.push(part_from_json(&pj));
            }
        }
        msgs.push(m);
    }
    msgs
}

fn read_session_file(fs: &SafeFs, storage: &Path, file: &Path, home: &str) -> Result<Session> {
    let j = read_json(fs, file).ok_or_else(|| anyhow::anyhow!("session file unreadable"))?;
    let id = j["id"].as_str().map(String::from).unwrap_or_else(|| stem(file));
    if !SAFE_ID.is_match(&id) {
        anyhow::bail!("unsafe session id");
    }
    let mut dir = j["directory"].as_str().map(String::from);
    if dir.as_deref().map_or(true, str::is_empty) {
        // Fall back to the project's worktree.
        if let Some(pid) = j["projectID"].as_str().filter(|p| SAFE_ID.is_match(p)) {
            dir = read_json(fs, &storage.join("project").join(format!("{pid}.json"))).and_then(|p| p["worktree"].as_str().map(String::from));
        }
    }
    let meta = Meta {
        parent: j["parentID"].as_str().map(String::from),
        dir,
        title: j["title"].as_str().map(String::from),
        created: j["time"]["created"].as_f64().unwrap_or(0.0),
        updated: j["time"]["updated"].as_f64().unwrap_or(0.0),
    };
    let msgs = load_msgs(fs, storage, &id);
    // An empty session is kept as a placeholder so the cache does not re-read it; read() drops it.
    Ok(build(&id, &meta, msgs, file, home).unwrap_or_else(|| {
        let mut e = empty_session(&id, ToolId::OpenCode, file);
        e.warnings.push("empty".into());
        e
    }))
}

/// Every conversation of these tools on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let now = now_ms();
    let mut out: Vec<Session> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut failed: Option<anyhow::Error> = None;
    for data in data_dirs(home_dir) {
        for db in fs.list_files(&data, false, Some(&|n: &str| DB_NAME.is_match(n))) {
            match read_db(fs, &db, home, groups) {
                Ok(list) => {
                    for s in list {
                        if seen.insert(s.id.clone()) {
                            out.push(s);
                        }
                    }
                }
                Err(e) => failed = Some(e),
            }
        }
    }
    for data in data_dirs(home_dir) {
        let storage = data.join("storage");
        let sessions = storage.join("session");
        for file in fs.list_files(&sessions, true, Some(&|n: &str| n.ends_with(".json"))) {
            if stem(&file).is_empty() || seen.contains(&stem(&file)) {
                continue;
            }
            let Ok(s) = read_cached(fs, &file, files, || read_session_file(fs, &storage, &file, home)) else { continue };
            if s.warnings.iter().any(|w| w == "empty") || !seen.insert(s.id.clone()) {
                continue;
            }
            out.push(s);
        }
    }
    // A database that could not be read is said, not passed over: otherwise the tool just looks unused.
    if let (true, Some(e)) = (out.is_empty(), failed) {
        return Err(e);
    }
    for s in out.iter_mut() {
        settle(s, now);
    }
    Ok(out)
}

// ---------------------------------------------------------------- turns

fn turn_of(role: &str, text: &str) -> Option<TurnMsg> {
    let t = text.trim();
    if t.is_empty() || (role == "user" && NOT_TYPED.is_match(t)) {
        return None;
    }
    Some(TurnMsg { role: if role == "user" { "person".into() } else { "assistant".into() }, text: t.to_string() })
}

fn turns_db(fs: &SafeFs, db: &Path, id: &str) -> Result<Vec<TurnMsg>> {
    let conn = fs.open_db(db)?;
    if has_table(&conn, "session_message") {
        let found: Vec<Row> = rows(
            &conn,
            "select m.type role, m.seq seq, -1 n, json_extract(m.data,'$.text') txt from session_message m where m.session_id = ?1 and m.type = 'user'
             union all
             select m.type, m.seq, e.key, json_extract(e.value,'$.text') from session_message m, json_each(m.data,'$.content') e
              where m.session_id = ?1 and m.type = 'assistant' and json_extract(e.value,'$.type') = 'text'
             order by 2, 3",
            &[id],
        )?;
        let list: Vec<TurnMsg> = found
            .iter()
            .filter_map(|r| match (r.get("role"), r.get("txt")) {
                (Some(Sql::Text(role)), Some(Sql::Text(t))) => turn_of(role, t),
                _ => None,
            })
            .collect();
        if !list.is_empty() || !has_table(&conn, "message") {
            return Ok(list);
        }
    }
    let found: Vec<Row> = rows(
        &conn,
        "select json_extract(m.data,'$.role') role, json_extract(p.data,'$.text') txt
           from part p join message m on m.id = p.message_id
          where p.session_id = ? and json_extract(p.data,'$.type') = 'text'
            and coalesce(json_extract(p.data,'$.synthetic'), 0) = 0
          order by m.time_created, m.id, p.time_created, p.id",
        &[id],
    )?;
    Ok(found
        .iter()
        .filter_map(|r| match (r.get("role"), r.get("txt")) {
            (Some(Sql::Text(role)), Some(Sql::Text(t))) if role == "user" || role == "assistant" => turn_of(role, t),
            _ => None,
        })
        .collect())
}

fn turns_files(fs: &SafeFs, session_file: &Path, id: &str) -> Vec<TurnMsg> {
    // <storage>/session/<projectID>/<id>.json
    let Some(storage) = session_file.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) else { return vec![] };
    let mut msgs = load_msgs(fs, storage, id);
    msgs.sort_by(|a, b| a.created.partial_cmp(&b.created).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.id.cmp(&b.id)));
    msgs.iter()
        .filter(|m| m.role == "user" || m.role == "assistant")
        .flat_map(|m| m.parts.iter().filter(|p| p.kind == "text" && !p.synthetic).filter_map(|p| turn_of(&m.role, &p.text)))
        .collect()
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<TurnMsg>> {
    if !SAFE_ID.is_match(&s.id) {
        return Ok(vec![]);
    }
    let src = Path::new(&s.source_file);
    if src.extension().map_or(false, |e| e == "db") {
        turns_db(fs, src, &s.id)
    } else {
        Ok(turns_files(fs, src, &s.id))
    }
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if tool != ToolId::OpenCode || !SAFE_ID.is_match(id) {
        return None;
    }
    Some(format!("opencode --session {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};
    use std::fs;

    fn wr(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn data_of(home: &Path) -> PathBuf {
        home.join(".local").join("share").join("opencode")
    }

    fn json_fixture(home: &Path) {
        let st = data_of(home).join("storage");
        wr(&st.join("project").join("p1.json"), r#"{"id":"p1","worktree":"D:\\work\\app"}"#);
        wr(&st.join("session/p1/ses_a.json"), r#"{"id":"ses_a","projectID":"p1","title":"Fix bug","time":{"created":1700000000000,"updated":1700000900000}}"#);
        wr(&st.join("session/p1/ses_sub.json"), r#"{"id":"ses_sub","projectID":"p1","parentID":"ses_a","directory":"D:\\work\\app","title":"Child session - x","time":{"created":1700000100000}}"#);
        wr(&st.join("session/p1/ses_empty.json"), r#"{"id":"ses_empty","projectID":"p1","time":{"created":1700000000000}}"#);
        wr(&st.join("session/p1/ses_bad.json"), "{ not json");
        wr(&st.join("message/ses_a/msg_1.json"), r#"{"id":"msg_1","role":"user","time":{"created":1700000000100},"model":{"providerID":"x","modelID":"m1"}}"#);
        wr(&st.join("message/ses_a/msg_2.json"), r#"{"id":"msg_2","role":"assistant","modelID":"m1","providerID":"x","time":{"created":1700000000200,"completed":1700000800000}}"#);
        wr(&st.join("part/msg_1/prt_1.json"), r#"{"id":"prt_1","type":"text","text":" Fix the bug "}"#);
        wr(&st.join("part/msg_1/prt_2.json"), r#"{"id":"prt_2","type":"text","text":"injected","synthetic":true}"#);
        wr(&st.join("part/msg_2/prt_3.json"), r#"{"id":"prt_3","type":"tool","tool":"bash","state":{"status":"completed"}}"#);
        wr(&st.join("part/msg_2/prt_4.json"), r#"{"id":"prt_4","type":"reasoning","text":"thinking"}"#);
        wr(&st.join("part/msg_2/prt_5.json"), r#"{"id":"prt_5","type":"text","text":"Fixed it."}"#);
        wr(&st.join("message/ses_sub/msg_9.json"), r#"{"id":"msg_9","role":"user","time":{"created":1700000100100}}"#);
        wr(&st.join("part/msg_9/prt_9.json"), r#"{"id":"prt_9","type":"text","text":"look around"}"#);
        // Credentials next to the data must never be opened.
        wr(&data_of(home).join("auth.json"), r#"{"key":"secret"}"#);
    }

    #[test]
    fn reads_json_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        json_fixture(&home);
        let fs = SafeFs::new(roots(&home));
        let (mut files, mut groups) = (SessionCache::new(), GroupCache::new());
        let list = read(&fs, &home, "", &mut files, &mut groups).unwrap();
        assert_eq!(list.len(), 2);
        let a = list.iter().find(|s| s.id == "ses_a").unwrap();
        assert_eq!(a.tool, ToolId::OpenCode);
        assert_eq!(a.title.as_deref(), Some("Fix bug"));
        assert_eq!(a.cwd.as_deref(), Some("D:\\work\\app"));
        assert_eq!(a.prompts, vec!["Fix the bug".to_string()]);
        assert_eq!(a.user_messages, 1);
        assert_eq!(a.assistant_messages, 1);
        assert_eq!(a.models.get("m1"), Some(&1));
        assert_eq!(a.tool_calls.get("bash"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Fixed it."));
        assert_eq!(a.turn, Some(Turn::Done));
        assert_eq!(a.origin.as_deref(), Some("cli"));
        assert!(a.started_at.is_some() && a.ended_at.is_some());
        let b = list.iter().find(|s| s.id == "ses_sub").unwrap();
        assert_eq!(b.kind, SessionKind::Subagent);
        assert_eq!(b.parent_id.as_deref(), Some("ses_a"));
        assert_eq!(b.title, None);
        assert_eq!(fs.opened().iter().filter(|p| p.contains("auth.json")).count(), 0);
        // Second read comes from the cache.
        assert_eq!(read(&fs, &home, "", &mut files, &mut groups).unwrap().len(), 2);
        let t = turns(&fs, a).unwrap();
        assert_eq!(t, vec![TurnMsg { role: "person".into(), text: "Fix the bug".into() }, TurnMsg { role: "assistant".into(), text: "Fixed it.".into() }]);
    }

    fn db_fixture(home: &Path) -> PathBuf {
        let dir = data_of(home);
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("opencode.db");
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "create table session (id text, project_id text, parent_id text, directory text, title text, time_created integer, time_updated integer);
             create table message (id text, session_id text, time_created integer, data text);
             create table part (id text, message_id text, session_id text, time_created integer, data text);",
        )
        .unwrap();
        let now = now_ms() as i64;
        c.execute("insert into session values ('ses_a','p',NULL,'D:\\proj','Work',?1,?1)", params![now]).unwrap();
        c.execute("insert into session values ('ses_c','p','ses_a','D:\\proj','Sub',?1,?1)", params![now]).unwrap();
        c.execute("insert into session values ('ses_e','p',NULL,'D:\\proj','Empty',?1,?1)", params![now]).unwrap();
        let msgs = [
            ("msg_1", "ses_a", now, r#"{"role":"user","time":{"created":1}}"#.to_string()),
            ("msg_2", "ses_a", now + 1, format!(r#"{{"role":"assistant","modelID":"gpt-x","time":{{"created":{}}}}}"#, now + 1)),
            ("msg_3", "ses_c", now, r#"{"role":"user"}"#.to_string()),
            ("msg_bad", "ses_a", now, "not json".to_string()),
        ];
        for (id, sid, t, d) in msgs {
            c.execute("insert into message values (?1,?2,?3,?4)", params![id, sid, t, d]).unwrap();
        }
        let parts = [
            ("prt_1", "msg_1", "ses_a", 1, r#"{"type":"text","text":" Add a test "}"#),
            ("prt_2", "msg_1", "ses_a", 2, r#"{"type":"text","text":"note","synthetic":true}"#),
            ("prt_3", "msg_2", "ses_a", 3, r#"{"type":"tool","tool":"edit","state":{}}"#),
            ("prt_4", "msg_2", "ses_a", 4, r#"{"type":"text","text":"Added."}"#),
            ("prt_5", "msg_3", "ses_c", 5, r#"{"type":"text","text":"sub task"}"#),
        ];
        for (id, m, s, t, d) in parts {
            c.execute("insert into part values (?1,?2,?3,?4,?5)", params![id, m, s, t, d]).unwrap();
        }
        db
    }

    #[test]
    fn reads_the_2x_database_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let dir = data_of(&home);
        fs::create_dir_all(&dir).unwrap();
        let c = Connection::open(dir.join("opencode.db")).unwrap();
        c.execute_batch(
            "create table session_v2 (id text, project_id text, parent_id text, directory text, title text, model text, tokens_input integer, tokens_output integer,
                tokens_reasoning integer, tokens_cache_read integer, tokens_cache_write integer, time_created integer, time_updated integer);
             create table session_message (id text, session_id text, type text, seq integer, time_created integer, time_updated integer, data text);",
        )
        .unwrap();
        c.execute(r#"insert into session_v2 values ('ses_n','p',NULL,'C:/work/app','Test message','{"id":"qwen-max","providerID":"alibaba"}',5,20,100,9000,30,1000,9000)"#, []).unwrap();
        c.execute(r#"insert into session_v2 values ('ses_f','p',NULL,'C:/work/app',NULL,'{"id":"qwen-flash","providerID":"alibaba"}',0,0,0,0,0,1000,2000)"#, []).unwrap();
        let rows = [
            ("m1", "ses_n", "user", 1, r#"{"time":{"created":1000},"text":"why only one model","files":[]}"#),
            ("m2", "ses_n", "model-switched", 2, r#"{"model":{"id":"qwen-max"}}"#),
            ("m3", "ses_n", "assistant", 3, r#"{"time":{"created":1100,"completed":1900},"model":{"id":"qwen-max","providerID":"alibaba"},"finish":"stop","content":[{"type":"reasoning","text":"thinking"},{"type":"tool","name":"glob","state":{"content":[{"type":"text","text":"big output"}]}},{"type":"text","text":"There are twenty."}]}"#),
            ("m4", "ses_n", "idle", 4, r#"{"outcome":"succeeded"}"#),
            ("m5", "ses_f", "user", 1, r#"{"time":{"created":1000},"text":"test"}"#),
            ("m6", "ses_f", "assistant", 2, r#"{"time":{"created":1100,"completed":1200},"content":[],"finish":"error","error":{"type":"provider.auth","message":"Invalid API-key provided."}}"#),
        ];
        for (id, sid, kind, seq, data) in rows {
            c.execute("insert into session_message values (?1,?2,?3,?4,?5,?5,?6)", params![id, sid, kind, seq, 1000 + seq * 100, data]).unwrap();
        }
        drop(c);
        let fs = SafeFs::new(roots(&home));
        let (mut files, mut groups) = (SessionCache::new(), GroupCache::new());
        let list = read(&fs, &home, "", &mut files, &mut groups).unwrap();
        let a = list.iter().find(|s| s.id == "ses_n").unwrap();
        assert_eq!((a.title.as_deref(), a.cwd.as_deref()), (Some("Test message"), Some("C:/work/app")));
        assert_eq!(a.prompts, vec!["why only one model".to_string()]);
        assert_eq!((a.user_messages, a.assistant_messages), (1, 1));
        assert_eq!(a.models.get("qwen-max"), Some(&1));
        assert_eq!(a.tool_calls.get("glob"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("There are twenty."));
        assert_eq!(a.tokens, Some(155));
        assert_eq!(a.turn, Some(Turn::Done));
        // Every answer failed: the model the conversation was set to is still known.
        let f = list.iter().find(|s| s.id == "ses_f").unwrap();
        assert_eq!(f.models.get("qwen-flash"), Some(&1));
        let t = turns(&fs, a).unwrap();
        assert_eq!(t, vec![TurnMsg { role: "person".into(), text: "why only one model".into() }, TurnMsg { role: "assistant".into(), text: "There are twenty.".into() }]);
    }

    #[test]
    fn says_so_when_a_database_has_tables_it_does_not_know() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(data_of(&home)).unwrap();
        Connection::open(data_of(&home).join("opencode.db")).unwrap().execute_batch("create table session_v9 (id text);").unwrap();
        let fs = SafeFs::new(roots(&home));
        assert!(read(&fs, &home, "", &mut SessionCache::new(), &mut GroupCache::new()).is_err());
    }

    #[test]
    fn reads_database_and_prefers_it() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        json_fixture(&home); // also holds ses_a, the migrated copy must lose
        let db = db_fixture(&home);
        let fs = SafeFs::new(roots(&home));
        let (mut files, mut groups) = (SessionCache::new(), GroupCache::new());
        let list = read(&fs, &home, "", &mut files, &mut groups).unwrap();
        let ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(list.len(), 3, "{ids:?}");
        let a = list.iter().find(|s| s.id == "ses_a").unwrap();
        assert_eq!(a.source_file, db.to_string_lossy());
        assert_eq!(a.title.as_deref(), Some("Work"));
        assert_eq!(a.prompts, vec!["Add a test".to_string()]);
        assert_eq!(a.assistant_messages, 1);
        assert_eq!(a.models.get("gpt-x"), Some(&1));
        assert_eq!(a.tool_calls.get("edit"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Added."));
        // No time.completed and changed just now: still working.
        assert_eq!(a.turn, Some(Turn::Running));
        let c = list.iter().find(|s| s.id == "ses_c").unwrap();
        assert_eq!(c.kind, SessionKind::Subagent);
        assert!(list.iter().any(|s| s.id == "ses_sub"));
        assert!(!list.iter().any(|s| s.id == "ses_e"));
        let t = turns(&fs, a).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].role, "person");
        assert_eq!(t[1], TurnMsg { role: "assistant".into(), text: "Added.".into() });
        // Old activity is not "running".
        let mut old = a.clone();
        old.ended_at = Some("2020-01-01T00:00:00.000Z".into());
        settle(&mut old, now_ms());
        assert_eq!(old.turn, Some(Turn::Done));
        assert!(fs.opened().iter().all(|p| !p.contains("auth.json")));
    }

    #[test]
    fn limit_from_error() {
        let meta = Meta { parent: None, dir: None, title: None, created: 1.7e12, updated: 1.7e12 };
        let m = Msg { id: "a".into(), role: "assistant".into(), created: 1.7e12, error: r#"{"name":"APIError","data":{"message":"Rate limit exceeded","statusCode":429}}"#.into(), ..Default::default() };
        let s = build("ses_x", &meta, vec![m], Path::new("x.db"), "").unwrap();
        assert!(s.limit.is_some());
        assert_eq!(s.turn, Some(Turn::Done));
    }

    #[test]
    fn resume_command() {
        assert_eq!(resume(ToolId::OpenCode, "ses_3a7a61e29ffe"), Some("opencode --session ses_3a7a61e29ffe".into()));
        assert_eq!(resume(ToolId::OpenCode, "x; rm -rf /"), None);
        assert_eq!(resume(ToolId::OpenCode, ""), None);
        assert_eq!(resume(ToolId::Zcode, "ses_a"), None);
    }

    #[test]
    fn missing_folders_are_fine() {
        let tmp = tempfile::tempdir().unwrap();
        let fs = SafeFs::new(roots(tmp.path()));
        let list = read(&fs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert!(list.is_empty());
    }
}
