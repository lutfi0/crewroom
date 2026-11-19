//! MiniMax Code (CLI `mcode`, npm `@minimax-ai/code`, and the desktop app share one runtime).
//!
//! Layout taken from the open-source repo (MiniMax-AI/minimax-code, packages/local-runtime-v2):
//! user data lives in `~/.minimax` (`~/.minimax-<profile>`, or `MINIMAX_DATA_DIR` / `MAVIS_DATA_DIR`),
//! and the conversations in the SQLite file `<data>/v2/sqlite/runtime-state.sqlite`
//! (tables `local_runtime_sessions` and `local_runtime_message_rows`). Only that folder is opened,
//! never the config or login files next to it. The message JSON shape follows the
//! `SessionMessageView` type of the protocol package and is read tolerantly.
use super::antigravity::{json_of, num_cell, rows, str_cell, Row};
use super::common::{add_prompt, bump, empty_session, iso, stamp_of, text_of, GroupCache, SessionCache, Turn as TurnMsg};
use crate::model::{Session, SessionKind, ToolId, Turn};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::types::Value as Sql;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::MiniMax];

const DB_NAME: &str = "runtime-state.sqlite";
/// A turn counts as running only if it started this recently and has not ended.
const RUNNING_WINDOW_MS: f64 = 10.0 * 60.0 * 1000.0;

static NOT_TYPED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(<|\[Request interrupted)").unwrap());

fn data_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for var in ["MINIMAX_DATA_DIR", "MAVIS_DATA_DIR"] {
        if let Ok(v) = std::env::var(var) {
            if !v.trim().is_empty() {
                dirs.push(PathBuf::from(v.trim()));
            }
        }
    }
    dirs.push(home.join(".minimax"));
    if let Ok(entries) = std::fs::read_dir(home) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // `.minimax-code` is the program folder of the installer, not a profile.
            if name.starts_with(".minimax-") && name != ".minimax-code" && e.file_type().map_or(false, |t| t.is_dir()) {
                dirs.push(e.path());
            }
        }
    }
    dirs
}

/// Folders this reader may open (added to the read allow-list).
pub fn roots(home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = data_dirs(home).into_iter().map(|d| d.join("v2").join("sqlite")).collect();
    out.sort();
    out.dedup();
    out
}

fn dbs(fs: &SafeFs, home_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for r in roots(home_dir) {
        out.extend(fs.list_files(&r, false, Some(&|n: &str| n == DB_NAME)));
    }
    out
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

fn id_of(r: &Row, k: &str) -> String {
    match r.get(k) {
        Some(Sql::Text(s)) => s.clone(),
        Some(Sql::Integer(i)) => i.to_string(),
        _ => String::new(),
    }
}

fn opt_text(r: &Row, k: &str) -> Option<String> {
    let t = str_cell(r, k);
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

fn parse(r: &Row, k: &str) -> Value {
    match r.get(k) {
        Some(Sql::Text(t)) => serde_json::from_str(t).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// "user" / "assistant" from a row's role column or the role inside its JSON.
fn role_of(r: &Row, data: &Value) -> &'static str {
    let role = match str_cell(r, "role") {
        c if !c.is_empty() => c,
        _ => data["role"].as_str().unwrap_or("").to_string(),
    };
    match role.to_lowercase().as_str() {
        "user" | "human" => "user",
        "assistant" | "ai" | "agent" => "assistant",
        _ => "",
    }
}

fn text_from(data: &Value, user: bool) -> String {
    let pick = |k: &str| data[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let found = if user { pick("editContent").or_else(|| pick("msgContent")) } else { pick("msgContent") };
    found.unwrap_or_else(|| text_of(&data["content"], &["text"]).trim().to_string())
}

fn model_of(record: &Value) -> Option<String> {
    let m = &record["model"];
    if let Some(s) = m.as_str().filter(|s| !s.is_empty()) {
        return Some(s.to_string());
    }
    ["modelId", "id", "name", "model"].iter().find_map(|k| m[*k].as_str().filter(|s| !s.is_empty()).map(String::from))
}

fn read_all(conn: &Connection, db: &Path, home: &str) -> Result<Vec<Session>> {
    let mut sessions: Vec<Session> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let list = rows(
        conn,
        "select session_id, title, workspace_dir, created_at_ms, updated_at_ms, parent_session_id, session_kind, archived, record_json
           from local_runtime_sessions",
        &[],
    )?;
    for r in list {
        let id = id_of(&r, "session_id");
        let kind = str_cell(&r, "session_kind");
        if id.is_empty() || kind == "peek" {
            continue;
        }
        let mut s = empty_session(&id, ToolId::MiniMax, db);
        s.origin = Some("cli".into());
        s.title = opt_text(&r, "title");
        s.started_at = iso(&json_of(r.get("created_at_ms")));
        s.ended_at = iso(&json_of(r.get("updated_at_ms")));
        s.modified_at = s.ended_at.clone();
        if let Some(d) = opt_text(&r, "workspace_dir") {
            s.cwd = Some(d.clone());
            s.workspace_roots = vec![d];
        }
        if matches!(kind.as_str(), "task" | "cron" | "channel") {
            s.kind = SessionKind::Internal;
        }
        // A fork keeps pointing at the conversation it came from.
        s.parent_id = opt_text(&r, "parent_session_id");
        bump(&mut s.models, model_of(&parse(&r, "record_json")).as_deref());
        index.insert(id, sessions.len());
        sessions.push(s);
    }
    let msgs = rows(conn, "select session_id, role, data_json, created_at_ms from local_runtime_message_rows order by session_id, created_at_ms, id", &[])?;
    for m in msgs {
        let Some(&i) = index.get(&id_of(&m, "session_id")) else { continue };
        let data = parse(&m, "data_json");
        let s = &mut sessions[i];
        let at = iso(&json_of(m.get("created_at_ms")));
        match role_of(&m, &data) {
            "user" => {
                let text = text_from(&data, true);
                if !text.is_empty() && !NOT_TYPED.is_match(&text) {
                    add_prompt(s, &text, home);
                }
            }
            "assistant" => {
                let text = text_from(&data, false);
                let calls = data["toolCalls"].as_array().cloned().unwrap_or_default();
                if text.is_empty() && calls.is_empty() {
                    continue;
                }
                s.assistant_messages += 1;
                for c in &calls {
                    bump(&mut s.tool_calls, c["toolName"].as_str());
                }
                if !text.is_empty() {
                    s.last_reply = Some(tail(&text, 500));
                    s.last_reply_at = at;
                }
            }
            _ => {}
        }
    }
    for s in sessions.iter_mut() {
        if s.title.is_none() {
            s.title = s.prompts.first().map(|p| p.chars().take(80).collect());
        }
    }
    // Nothing said and nothing recorded: an empty conversation.
    sessions.retain(|s| s.user_messages > 0 || s.assistant_messages > 0);
    Ok(sessions)
}

/// Sessions with a turn accepted a moment ago that has not completed.
fn running(conn: &Connection) -> HashSet<String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
    let found = rows(conn, "select session_id, accepted_at_ms from local_runtime_turn_ingress where status = 'accepted' and completed_at_ms is null", &[]).unwrap_or_default();
    found.iter().filter(|r| now - num_cell(r, "accepted_at_ms") < RUNNING_WINDOW_MS).map(|r| id_of(r, "session_id")).collect()
}

/// Every conversation of this tool on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, _files: &mut SessionCache, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let mut out = Vec::new();
    for db in dbs(fs, home_dir) {
        let wal = PathBuf::from(format!("{}-wal", db.display()));
        let stamp = stamp_of(fs, &[db.as_path(), wal.as_path()]);
        let conn = match fs.open_db(&db) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let key = db.to_string_lossy().into_owned();
        let mut sessions = match (&stamp, groups.get(&key)) {
            (Some(st), Some((cached, s))) if cached == st => s.clone(),
            _ => match read_all(&conn, &db, home) {
                Ok(s) => {
                    if let Some(st) = &stamp {
                        groups.insert(key, (st.clone(), s.clone()));
                    }
                    s
                }
                // Not the layout we know (older or newer version): skip this file.
                Err(_) => continue,
            },
        };
        let busy = running(&conn);
        for s in sessions.iter_mut() {
            s.turn = Some(if busy.contains(&s.id) { Turn::Running } else { Turn::Done });
        }
        out.extend(sessions);
    }
    Ok(out)
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<TurnMsg>> {
    let conn = fs.open_db(Path::new(&s.source_file))?;
    let found = rows(&conn, "select role, data_json from local_runtime_message_rows where session_id = ? order by created_at_ms, id", &[s.id.as_str()])?;
    let mut out = Vec::new();
    for r in found {
        let data = parse(&r, "data_json");
        let (role, user) = match role_of(&r, &data) {
            "user" => ("person", true),
            "assistant" => ("assistant", false),
            _ => continue,
        };
        let text = text_from(&data, user);
        if text.is_empty() || (user && NOT_TYPED.is_match(&text)) {
            continue;
        }
        out.push(TurnMsg { role: role.into(), text });
    }
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can: `mcode --session <id>`
/// (the option is in the CLI's own contract, packages/tui/src/cli/contract.ts).
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if tool != ToolId::MiniMax || id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
        return None;
    }
    Some(format!("mcode --session {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path, accepted_ms: i64) -> PathBuf {
        let sq = dir.join(".minimax").join("v2").join("sqlite");
        std::fs::create_dir_all(&sq).unwrap();
        let db = sq.join(DB_NAME);
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "create table local_runtime_sessions (session_id text, title text, workspace_dir text, created_at_ms integer, updated_at_ms integer, parent_session_id text, session_kind text, archived integer, record_json text);
             create table local_runtime_message_rows (id integer primary key autoincrement, session_id text, msg_id text, role text, created_at_ms integer, data_json text);
             create table local_runtime_turn_ingress (turn_id text, session_id text, status text, accepted_at_ms integer, completed_at_ms integer);",
        )
        .unwrap();
        let ins = "insert into local_runtime_sessions values (?1,?2,?3,1700000000000,1700000500000,?4,?5,0,?6)";
        c.execute(ins, rusqlite::params!["s1", "Work", "D:\\proj", rusqlite::types::Null, "conversation", r#"{"model":{"modelId":"m-test"}}"#]).unwrap();
        c.execute(ins, rusqlite::params!["s2", "", "D:\\proj", "s1", "conversation", "{}"]).unwrap();
        c.execute(ins, rusqlite::params!["s3", "Empty", "D:\\proj", rusqlite::types::Null, "conversation", "{}"]).unwrap();
        c.execute(ins, rusqlite::params!["s4", "Side", "D:\\proj", rusqlite::types::Null, "peek", "{}"]).unwrap();
        let msgs = [
            ("s1", "user", 1700000001000_i64, r#"{"msgContent":" Add a test "}"#),
            ("s1", "assistant", 1700000002000, r#"{"msgContent":"Added the test.","toolCalls":[{"toolName":"bash","toolCallId":"1"}]}"#),
            ("s1", "user", 1700000003000, r#"{"msgContent":"<system-reminder>"}"#),
            ("s1", "tool", 1700000004000, r#"{"msgContent":"ignored"}"#),
            ("s1", "user", 1700000005000, "not json"),
            ("s2", "user", 1700000006000, r#"{"msgContent":"Forked ask"}"#),
        ];
        for (sid, role, t, d) in msgs {
            c.execute("insert into local_runtime_message_rows (session_id, msg_id, role, created_at_ms, data_json) values (?1,'m',?2,?3,?4)", rusqlite::params![sid, role, t, d]).unwrap();
        }
        if accepted_ms > 0 {
            c.execute("insert into local_runtime_turn_ingress values ('t1','s2','accepted',?1,NULL)", [accepted_ms]).unwrap();
        }
        db
    }

    fn now_ms() -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
    }

    #[test]
    fn reads_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        fixture(tmp.path(), now_ms() - 1000);
        let fs = SafeFs::new(roots(tmp.path()));
        let (mut files, mut groups) = (SessionCache::new(), GroupCache::new());
        let out = read(&fs, tmp.path(), "", &mut files, &mut groups).unwrap();
        // Empty and side conversations are skipped.
        assert_eq!(out.len(), 2);
        let a = out.iter().find(|s| s.id == "s1").unwrap();
        assert_eq!(a.tool, ToolId::MiniMax);
        assert_eq!(a.origin.as_deref(), Some("cli"));
        assert_eq!(a.title.as_deref(), Some("Work"));
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(a.prompts, vec!["Add a test".to_string()]);
        assert_eq!(a.user_messages, 1);
        assert_eq!(a.assistant_messages, 1);
        assert_eq!(a.last_reply.as_deref(), Some("Added the test."));
        assert_eq!(a.tool_calls.get("bash"), Some(&1));
        assert_eq!(a.models.get("m-test"), Some(&1));
        assert_eq!(a.turn, Some(Turn::Done));
        assert!(a.started_at.is_some() && a.modified_at.is_some());
        let b = out.iter().find(|s| s.id == "s2").unwrap();
        assert_eq!(b.parent_id.as_deref(), Some("s1"));
        assert_eq!(b.title.as_deref(), Some("Forked ask"));
        assert_eq!(b.turn, Some(Turn::Running));
        // A second read comes from the cache.
        assert_eq!(read(&fs, tmp.path(), "", &mut files, &mut groups).unwrap().len(), 2);
    }

    #[test]
    fn old_open_turn_is_done() {
        let tmp = tempfile::tempdir().unwrap();
        fixture(tmp.path(), now_ms() - 3_600_000);
        let fs = SafeFs::new(roots(tmp.path()));
        let out = read(&fs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert!(out.iter().all(|s| s.turn == Some(Turn::Done)));
    }

    #[test]
    fn missing_or_malformed_database_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let fs = SafeFs::new(roots(tmp.path()));
        let run = || read(&fs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert!(run().is_empty());
        let sq = tmp.path().join(".minimax").join("v2").join("sqlite");
        std::fs::create_dir_all(&sq).unwrap();
        std::fs::write(sq.join(DB_NAME), "this is not a database").unwrap();
        assert!(run().is_empty());
        // A database with another layout is skipped too.
        std::fs::remove_file(sq.join(DB_NAME)).unwrap();
        Connection::open(sq.join(DB_NAME)).unwrap().execute_batch("create table other (a text);").unwrap();
        assert!(run().is_empty());
    }

    #[test]
    fn turns_are_person_and_assistant_text() {
        let tmp = tempfile::tempdir().unwrap();
        let db = fixture(tmp.path(), 0);
        let fs = SafeFs::new(roots(tmp.path()));
        let mut s = empty_session("s1", ToolId::MiniMax, &db);
        let t = turns(&fs, &s).unwrap();
        assert_eq!(t, vec![TurnMsg { role: "person".into(), text: "Add a test".into() }, TurnMsg { role: "assistant".into(), text: "Added the test.".into() }]);
        s.id = "none".into();
        assert!(turns(&fs, &s).unwrap().is_empty());
    }

    #[test]
    fn resumes_by_session_id() {
        assert_eq!(resume(ToolId::MiniMax, "s1").as_deref(), Some("mcode --session s1"));
        assert_eq!(resume(ToolId::MiniMax, "s1; rm"), None);
    }
}
