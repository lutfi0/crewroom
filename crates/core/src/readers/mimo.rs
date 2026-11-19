//! Reader for Xiaomi MiMo Code (command `mimo`, github.com/XiaomiMiMo/MiMo-Code), a fork of OpenCode. Read-only.
//!
//! Sessions live in a SQLite database `mimocode.db` (other channels: `mimocode-<channel>.db`) in the
//! `mimocode` data folder (~/.local/share/mimocode, %LOCALAPPDATA%\mimocode, or
//! ~/Library/Application Support/mimocode), with `session`, `message` and `part` tables whose `data`
//! columns are JSON (same shape as OpenCode). Only the database files are opened; auth.json, memory and
//! logs next to them never are (SafeFs also refuses credential-like files).
use super::antigravity::{num_cell, rows, str_cell, Row};
use super::common::{add_prompt, empty_session, iso, iso_from_ms, stamp_of, GroupCache, SessionCache, Turn as TurnMsg};
use crate::model::{Limit, Session, SessionKind, ToolId, Turn};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::types::Value as Sql;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Mimo];

/// A turn counts as running only while the session changed this recently (ms).
const LIVE_MS: f64 = 120_000.0;

static NOT_TYPED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(<|\[Request interrupted)").unwrap());
static LIMIT_TEXT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)rate.?limit|quota|usage limit|too many requests|\b429\b").unwrap());
static DB_NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^mimocode(-[A-Za-z0-9_.-]+)?\.db$").unwrap());
static SAFE_ID: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_-]+$").unwrap());
static PLACEHOLDER_TITLE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(New session|Child session) - ").unwrap());

/// MiMo Code's data folders on this computer (they may not exist).
fn data_dirs(home: &Path) -> Vec<PathBuf> {
    let mut v = vec![
        home.join(".local").join("share").join("mimocode"),
        home.join("AppData").join("Local").join("mimocode"),
        home.join("Library").join("Application Support").join("mimocode"),
    ];
    if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        v.push(PathBuf::from(x).join("mimocode"));
    }
    v.dedup();
    v
}

/// Folders this reader may open (added to the read allow-list).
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

/// Builds one session from its messages. None when nothing was said.
fn build(id: &str, meta: &Meta, mut msgs: Vec<Msg>, source: &Path, home: &str) -> Option<Session> {
    msgs.sort_by(|a, b| a.created.partial_cmp(&b.created).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.id.cmp(&b.id)));
    let mut s = empty_session(id, ToolId::Mimo, source);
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

fn open_wal(db: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", db.display()))
}

fn read_db_all(fs: &SafeFs, db: &Path, home: &str) -> Result<Vec<Session>> {
    let conn = fs.open_db(db)?;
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

/// Every conversation of this tool on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, _files: &mut SessionCache, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let now = now_ms();
    let mut out: Vec<Session> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for data in data_dirs(home_dir) {
        for db in fs.list_files(&data, false, Some(&|n: &str| DB_NAME.is_match(n))) {
            if let Ok(list) = read_db(fs, &db, home, groups) {
                for s in list {
                    if seen.insert(s.id.clone()) {
                        out.push(s);
                    }
                }
            }
        }
    }
    for s in out.iter_mut() {
        settle(s, now);
    }
    Ok(out)
}

fn turn_of(role: &str, text: &str) -> Option<TurnMsg> {
    let t = text.trim();
    if t.is_empty() || (role == "user" && NOT_TYPED.is_match(t)) {
        return None;
    }
    Some(TurnMsg { role: if role == "user" { "person".into() } else { "assistant".into() }, text: t.to_string() })
}

fn turns_db(fs: &SafeFs, db: &Path, id: &str) -> Result<Vec<TurnMsg>> {
    let conn = fs.open_db(db)?;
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

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<TurnMsg>> {
    let src = Path::new(&s.source_file);
    if !SAFE_ID.is_match(&s.id) || !src.extension().map_or(false, |e| e == "db") {
        return Ok(vec![]);
    }
    turns_db(fs, src, &s.id)
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if tool != ToolId::Mimo || !SAFE_ID.is_match(id) {
        return None;
    }
    Some(format!("mimo --session {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};
    use std::fs;

    fn data_of(home: &Path) -> PathBuf {
        home.join(".local").join("share").join("mimocode")
    }

    fn db_fixture(home: &Path) -> PathBuf {
        let dir = data_of(home);
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("mimocode.db");
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "create table session (id text, project_id text, parent_id text, directory text, title text, time_created integer, time_updated integer);
             create table message (id text, session_id text, agent_id text, time_created integer, data text);
             create table part (id text, message_id text, session_id text, time_created integer, data text);",
        )
        .unwrap();
        let now = now_ms() as i64;
        c.execute("insert into session values ('ses_a','p',NULL,'D:/proj','Work',?1,?1)", params![now]).unwrap();
        c.execute("insert into session values ('ses_c','p','ses_a','D:/proj','Sub',?1,?1)", params![now]).unwrap();
        c.execute("insert into session values ('ses_e','p',NULL,'D:/proj','Empty',?1,?1)", params![now]).unwrap();
        let msgs = [
            ("msg_1", "ses_a", now, r#"{"role":"user","time":{"created":1}}"#.to_string()),
            ("msg_2", "ses_a", now + 1, format!(r#"{{"role":"assistant","modelID":"mimo-x","time":{{"created":{}}}}}"#, now + 1)),
            ("msg_3", "ses_c", now, r#"{"role":"user"}"#.to_string()),
            ("msg_bad", "ses_a", now, "not json".to_string()),
        ];
        for (id, sid, t, d) in msgs {
            c.execute("insert into message values (?1,?2,'main',?3,?4)", params![id, sid, t, d]).unwrap();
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
    fn reads_database() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let db = db_fixture(&home);
        fs::write(data_of(&home).join("auth.json"), r#"{"key":"secret"}"#).unwrap();
        let fs = SafeFs::new(roots(&home));
        let (mut files, mut groups) = (SessionCache::new(), GroupCache::new());
        let list = read(&fs, &home, "", &mut files, &mut groups).unwrap();
        assert_eq!(list.len(), 2);
        let a = list.iter().find(|s| s.id == "ses_a").unwrap();
        assert_eq!(a.tool, ToolId::Mimo);
        assert_eq!(a.source_file, db.to_string_lossy());
        assert_eq!(a.title.as_deref(), Some("Work"));
        assert_eq!(a.prompts, vec!["Add a test".to_string()]);
        assert_eq!(a.assistant_messages, 1);
        assert_eq!(a.models.get("mimo-x"), Some(&1));
        assert_eq!(a.tool_calls.get("edit"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Added."));
        assert_eq!(a.origin.as_deref(), Some("cli"));
        // No time.completed and changed just now: still working.
        assert_eq!(a.turn, Some(Turn::Running));
        // Second read is served from the cache.
        assert_eq!(read(&fs, &home, "", &mut files, &mut groups).unwrap().len(), 2);
        // Subagent.
        let c = list.iter().find(|s| s.id == "ses_c").unwrap();
        assert_eq!(c.kind, SessionKind::Subagent);
        assert_eq!(c.parent_id.as_deref(), Some("ses_a"));
        // Empty session skipped.
        assert!(!list.iter().any(|s| s.id == "ses_e"));
        // Turns.
        let t = turns(&fs, a).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0], TurnMsg { role: "person".into(), text: "Add a test".into() });
        assert_eq!(t[1], TurnMsg { role: "assistant".into(), text: "Added.".into() });
        // Old activity is not running.
        let mut old = a.clone();
        old.ended_at = Some("2020-01-01T00:00:00.000Z".into());
        settle(&mut old, now_ms());
        assert_eq!(old.turn, Some(Turn::Done));
        assert!(fs.opened().iter().all(|p| !p.contains("auth.json")));
    }

    #[test]
    fn malformed_database_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(data_of(&home)).unwrap();
        fs::write(data_of(&home).join("mimocode.db"), "garbage").unwrap();
        let fs = SafeFs::new(roots(&home));
        let list = read(&fs, &home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert!(list.is_empty());
    }

    #[test]
    fn limit_from_error() {
        let meta = Meta { parent: None, dir: None, title: None, created: 1.7e12, updated: 1.7e12 };
        let m = Msg { id: "a".into(), role: "assistant".into(), created: 1.7e12, error: r#"{"message":"Rate limit exceeded","statusCode":429}"#.into(), ..Default::default() };
        let s = build("ses_x", &meta, vec![m], Path::new("x.db"), "").unwrap();
        assert!(s.limit.is_some());
        assert_eq!(s.turn, Some(Turn::Done));
    }

    #[test]
    fn resume_command() {
        assert_eq!(resume(ToolId::Mimo, "ses_3a7a61e29ffe"), Some("mimo --session ses_3a7a61e29ffe".into()));
        assert_eq!(resume(ToolId::Mimo, "x; rm -rf /"), None);
        assert_eq!(resume(ToolId::Mimo, ""), None);
        assert_eq!(resume(ToolId::OpenCode, "ses_a"), None);
    }

    #[test]
    fn missing_folders_are_fine() {
        let tmp = tempfile::tempdir().unwrap();
        let fs = SafeFs::new(roots(tmp.path()));
        let list = read(&fs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert!(list.is_empty());
    }
}
