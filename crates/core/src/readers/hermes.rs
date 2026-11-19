//! Hermes Agent (Nous Research).
//!
//! Reads `~/.hermes/state.db` (SQLite, WAL): tables `sessions` (id, source, model, title,
//! started_at, ended_at, parent_session_id, cwd, ...) and `messages` (session_id, role, content,
//! tool_calls, timestamp, ...). Timestamps are epoch seconds. Only that file is opened; config.yaml,
//! .env and auth files in `~/.hermes` are not. The older `sessions/*.jsonl` files are no longer
//! written by Hermes and are not read.
//!
//! Source: hermes-agent.nousresearch.com/docs/user-guide/sessions and hermes_state*.py. The full
//! DDL was not available, so optional columns are looked up with PRAGMA table_info and skipped if
//! absent.
use super::common::{add_prompt, bump, empty_session, iso, stamp_of, text_of, GroupCache, Turn};
use crate::model::{Session, SessionKind, ToolId, Turn as TurnState};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use rusqlite::types::Value as Sql;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Hermes];

/// A turn with no activity for this long is not running any more.
const RECENT_S: f64 = 120.0;

fn db_path(home: &Path) -> PathBuf {
    home.join(".hermes").join("state.db")
}

/// Every place Hermes may keep its database: `~/.hermes` (macOS, Linux, WSL), `%LOCALAPPDATA%\hermes`
/// (native Windows, since Hermes got a Windows build) and wherever `HERMES_HOME` points.
fn db_paths(home: &Path) -> Vec<PathBuf> {
    let mut v = vec![db_path(home), home.join("AppData").join("Local").join("hermes").join("state.db")];
    if let Some(x) = std::env::var_os("HERMES_HOME").filter(|x| !x.is_empty()) {
        v.push(PathBuf::from(x).join("state.db"));
    }
    v.dedup();
    v
}

fn wal_of(db: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", db.display()))
}

/// Folders this reader may open (added to the read allow-list). Only the databases and their journals.
pub fn roots(home: &Path) -> Vec<PathBuf> {
    db_paths(home).into_iter().flat_map(|db| [wal_of(&db), db]).collect()
}

fn columns(conn: &Connection, table: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Ok(mut st) = conn.prepare(&format!("pragma table_info({table})")) {
        if let Ok(rows) = st.query_map([], |r| r.get::<_, String>(1)) {
            out.extend(rows.flatten());
        }
    }
    out
}

fn text(v: &Sql) -> Option<String> {
    match v {
        Sql::Text(t) if !t.is_empty() => Some(t.clone()),
        Sql::Integer(i) => Some(i.to_string()),
        _ => None,
    }
}

fn num(v: &Sql) -> Option<f64> {
    match v {
        Sql::Integer(i) => Some(*i as f64),
        Sql::Real(f) => Some(*f),
        _ => None,
    }
}

fn stamp_iso(v: &Sql) -> Option<String> {
    iso(&serde_json::json!(num(v)?))
}

/// Message text. Structured content is stored as JSON after a "\0json:" marker.
fn content_text(v: &Sql) -> String {
    let Sql::Text(t) = v else { return String::new() };
    match t.strip_prefix("\u{0}json:") {
        Some(j) => match serde_json::from_str::<Value>(j) {
            Ok(v) => text_of(&v, &["text", "input_text", "output_text"]),
            Err(_) => String::new(),
        },
        None => t.clone(),
    }
}

fn tool_names(v: &Sql) -> Vec<String> {
    let Sql::Text(t) = v else { return vec![] };
    let Ok(Value::Array(a)) = serde_json::from_str::<Value>(t) else { return vec![] };
    a.iter().filter_map(|c| c["function"]["name"].as_str().or_else(|| c["name"].as_str())).map(String::from).collect()
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

fn now_s() -> f64 {
    chrono::Utc::now().timestamp() as f64
}

/// Every conversation of this tool on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, _files: &mut super::common::SessionCache, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let mut out: Vec<Session> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for db in db_paths(home_dir) {
        if fs.exists(&db) {
            out.extend(read_one_db(fs, &db, home, groups)?.into_iter().filter(|s| seen.insert(s.id.clone())));
        }
    }
    Ok(out)
}

fn read_one_db(fs: &SafeFs, db: &Path, home: &str, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let db = db.to_path_buf();
    let wal = wal_of(&db);
    let stamp = stamp_of(fs, &[db.as_path(), wal.as_path()]);
    let key = db.to_string_lossy().into_owned();
    if let (Some(st), Some((cached, s))) = (&stamp, groups.get(&key)) {
        if cached == st {
            return Ok(s.clone());
        }
    }
    let conn = fs.open_db(&db)?;
    let sessions = read_all(&conn, &db, home).unwrap_or_default();
    if let Some(st) = stamp {
        groups.insert(key, (st, sessions.clone()));
    }
    Ok(sessions)
}

fn read_all(conn: &Connection, db: &Path, home: &str) -> Result<Vec<Session>> {
    let scols = columns(conn, "sessions");
    let mcols = columns(conn, "messages");
    if !scols.contains("id") || !mcols.contains("session_id") || !mcols.contains("role") {
        return Ok(vec![]);
    }
    let pick = |set: &HashSet<String>, c: &str| if set.contains(c) { c.to_string() } else { format!("null as {c}") };
    let want = ["source", "model", "title", "started_at", "ended_at", "parent_session_id", "cwd"];
    let sql = format!("select id, {} from sessions", want.iter().map(|c| pick(&scols, c)).collect::<Vec<_>>().join(", "));
    let mut sessions: Vec<Session> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut open: Vec<bool> = Vec::new();
    {
        let mut st = conn.prepare(&sql)?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let c = |i: usize| r.get::<_, Sql>(i).unwrap_or(Sql::Null);
            let Some(id) = text(&c(0)) else { continue };
            let mut s = empty_session(&id, ToolId::Hermes, db);
            s.origin = text(&c(1));
            if let Some(m) = text(&c(2)) {
                s.models.insert(m, 0);
            }
            s.title = text(&c(3));
            s.started_at = stamp_iso(&c(4));
            s.ended_at = stamp_iso(&c(5));
            open.push(matches!(c(5), Sql::Null));
            if let Some(p) = text(&c(6)) {
                s.kind = SessionKind::Subagent;
                s.parent_id = Some(p);
            }
            if let Some(cwd) = text(&c(7)) {
                s.workspace_roots = vec![cwd.clone()];
                s.cwd = Some(cwd);
            }
            s.modified_at = s.ended_at.clone().or_else(|| s.started_at.clone());
            index.insert(id, sessions.len());
            sessions.push(s);
        }
    }
    let active = if mcols.contains("active") { "where coalesce(active, 1) = 1" } else { "" };
    let sql = format!(
        "select session_id, role, content, {}, {} from messages {active} order by {} id",
        pick(&mcols, "tool_calls"),
        pick(&mcols, "timestamp"),
        if mcols.contains("timestamp") { "timestamp," } else { "" }
    );
    let mut last_ts: Vec<f64> = vec![0.0; sessions.len()];
    let mut last_role: Vec<String> = vec![String::new(); sessions.len()];
    let mut st = conn.prepare(&sql)?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let c = |i: usize| r.get::<_, Sql>(i).unwrap_or(Sql::Null);
        let Some(&i) = text(&c(0)).and_then(|id| index.get(&id)) else { continue };
        let role = text(&c(1)).unwrap_or_default();
        let body = content_text(&c(2));
        let body = body.trim();
        let when = stamp_iso(&c(4));
        if let Some(t) = num(&c(4)) {
            last_ts[i] = last_ts[i].max(t);
        }
        let s = &mut sessions[i];
        if s.started_at.is_none() {
            s.started_at = when.clone();
        }
        match role.as_str() {
            "user" => {
                if !body.is_empty() {
                    add_prompt(s, body, home);
                }
            }
            "assistant" => {
                s.assistant_messages += 1;
                for n in tool_names(&c(3)) {
                    bump(&mut s.tool_calls, Some(&n));
                }
                if !body.is_empty() {
                    s.last_reply = Some(tail(body, 500));
                    s.last_reply_at = when.clone();
                }
            }
            _ => {}
        }
        last_role[i] = role;
        if let Some(w) = when {
            if s.ended_at.as_deref().map_or(true, |e| w.as_str() > e) {
                s.ended_at = Some(w);
            }
        }
    }
    for (i, s) in sessions.iter_mut().enumerate() {
        // The model recorded for the session is counted once per assistant message.
        for n in s.models.values_mut() {
            *n = s.assistant_messages;
        }
        let recent = last_ts[i] > 0.0 && now_s() - last_ts[i] < RECENT_S;
        s.turn = Some(if open[i] && recent && last_role[i] != "assistant" { TurnState::Running } else { TurnState::Done });
        if s.title.is_none() {
            s.title = s.prompts.first().map(|p| p.chars().take(80).collect());
        }
    }
    sessions.retain(|s| s.user_messages > 0 || s.assistant_messages > 0);
    Ok(sessions)
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    let conn = fs.open_db(Path::new(&s.source_file))?;
    let mcols = columns(&conn, "messages");
    let active = if mcols.contains("active") { "and coalesce(active, 1) = 1" } else { "" };
    let order = if mcols.contains("timestamp") { "timestamp, id" } else { "id" };
    let mut st = conn.prepare(&format!("select role, content from messages where session_id = ?1 {active} order by {order}"))?;
    let mut rows = st.query([&s.id])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let role = match r.get::<_, String>(0).unwrap_or_default().as_str() {
            "user" => "person",
            "assistant" => "assistant",
            _ => continue,
        };
        let body = content_text(&r.get::<_, Sql>(1).unwrap_or(Sql::Null));
        if !body.trim().is_empty() {
            out.push(Turn { role: role.into(), text: body.trim().to_string() });
        }
    }
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if tool != ToolId::Hermes || id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return None;
    }
    Some(format!("hermes --resume {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::SessionCache;

    fn fixture(home: &Path) {
        std::fs::create_dir_all(home.join(".hermes")).unwrap();
        let c = Connection::open(db_path(home)).unwrap();
        c.execute_batch(
            "create table sessions (id text primary key, source text, model text, title text, started_at real, ended_at real, parent_session_id text, cwd text);
             create table messages (id integer primary key autoincrement, session_id text, role text, content text, tool_calls text, timestamp real, active integer default 1);
             insert into sessions values ('20260101_000000_abc123','telegram','hermes-3','Named',1767225600,1767225700,NULL,'D:\\proj');
             insert into sessions values ('20260101_000100_def456','cli',NULL,NULL,1767225800,NULL,'20260101_000000_abc123',NULL);
             insert into sessions values ('empty','cli',NULL,NULL,1767225800,NULL,NULL,NULL);
             insert into messages (session_id, role, content, tool_calls, timestamp) values ('20260101_000000_abc123','user','Fix the bug',NULL,1767225601);
             insert into messages (session_id, role, content, tool_calls, timestamp) values ('20260101_000000_abc123','assistant','',  '[{\"function\":{\"name\":\"terminal\"}}]',1767225602);
             insert into messages (session_id, role, content, tool_calls, timestamp) values ('20260101_000000_abc123','tool','ok',NULL,1767225603);
             insert into messages (session_id, role, content, tool_calls, timestamp) values ('20260101_000000_abc123','assistant','Fixed it.',NULL,1767225604);
             insert into messages (session_id, role, content, tool_calls, timestamp, active) values ('20260101_000000_abc123','user','hidden',NULL,1767225605,0);
             insert into messages (session_id, role, content, tool_calls, timestamp) values ('20260101_000100_def456','user',char(0)||'json:[{\"type\":\"text\",\"text\":\"Sub task\"}]',NULL,1767225801);",
        )
        .unwrap();
    }

    #[test]
    fn finds_the_database_of_a_native_windows_install() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("AppData").join("Local").join("hermes");
        std::fs::create_dir_all(&dir).unwrap();
        fixture(tmp.path());
        std::fs::rename(db_path(tmp.path()), dir.join("state.db")).unwrap();
        let fs = SafeFs::new(roots(tmp.path()));
        let list = read(&fs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert!(!list.is_empty());
        assert!(list[0].source_file.contains("AppData"));
    }

    #[test]
    fn reads_sessions_and_turns() {
        let tmp = tempfile::tempdir().unwrap();
        fixture(tmp.path());
        let sfs = SafeFs::new(roots(tmp.path()));
        let mut groups = GroupCache::new();
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut groups).unwrap();
        assert_eq!(out.len(), 2);
        let a = out.iter().find(|s| s.id == "20260101_000000_abc123").unwrap();
        assert_eq!(a.tool, ToolId::Hermes);
        assert_eq!(a.origin.as_deref(), Some("telegram"));
        assert_eq!(a.title.as_deref(), Some("Named"));
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(a.prompts, vec!["Fix the bug".to_string()]);
        assert_eq!(a.user_messages, 1);
        assert_eq!(a.assistant_messages, 2);
        assert_eq!(a.models.get("hermes-3"), Some(&2));
        assert_eq!(a.tool_calls.get("terminal"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Fixed it."));
        assert_eq!(a.turn, Some(TurnState::Done));
        assert_eq!(a.started_at.as_deref(), Some("2026-01-01T00:00:00.000Z"));
        let b = out.iter().find(|s| s.id == "20260101_000100_def456").unwrap();
        assert_eq!(b.kind, SessionKind::Subagent);
        assert_eq!(b.parent_id.as_deref(), Some("20260101_000000_abc123"));
        assert_eq!(b.prompts, vec!["Sub task".to_string()]);
        // Second read comes from the cache.
        assert_eq!(read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut groups).unwrap().len(), 2);

        let t = turns(&sfs, a).unwrap();
        assert_eq!(t, vec![Turn { role: "person".into(), text: "Fix the bug".into() }, Turn { role: "assistant".into(), text: "Fixed it.".into() }]);
    }

    #[test]
    fn missing_or_malformed_db() {
        let tmp = tempfile::tempdir().unwrap();
        let sfs = SafeFs::new(roots(tmp.path()));
        let mut groups = GroupCache::new();
        assert!(read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut groups).unwrap().is_empty());
        // A database without the expected tables gives no sessions.
        std::fs::create_dir_all(tmp.path().join(".hermes")).unwrap();
        Connection::open(db_path(tmp.path())).unwrap().execute_batch("create table other (x)").unwrap();
        assert!(read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut groups).unwrap().is_empty());
    }

    #[test]
    fn resume_is_shell_safe() {
        assert_eq!(resume(ToolId::Hermes, "20260101_000000_abc123").as_deref(), Some("hermes --resume 20260101_000000_abc123"));
        assert_eq!(resume(ToolId::Hermes, "a; rm -rf /"), None);
        assert_eq!(resume(ToolId::Hermes, ""), None);
        assert_eq!(resume(ToolId::Amp, "x"), None);
    }
}
