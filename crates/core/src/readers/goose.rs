//! Goose (Block's open-source agent, now under the Agentic AI Foundation).
//!
//! Two on-disk layouts, both inside the `sessions` folder of Goose's data directory (never the
//! config directory, which holds config.yaml and secrets):
//! - Goose 1.10 and later: `sessions/sessions.db` (SQLite; tables `sessions` and `messages`).
//! - Older versions: `sessions/<id>.jsonl`. First line is the session metadata (working_dir,
//!   description, ...); the following lines are messages `{id, role, created, content:[parts]}`.
//!
//! Source: github.com/block/goose, crates/goose/src/session/{session_manager,legacy}.rs and
//! crates/goose/src/config/paths.rs. Not verified against real data.
use super::antigravity::{rows, Row};
use super::common::{add_prompt, bump, empty_session, iso, iso_text, read_cached, stamp_of, str_of, text_of, track_time, GroupCache, SessionCache, Turn};
use crate::model::{Session, SessionKind, ToolId, Turn as TurnState};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::types::Value as Sql;
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Goose];

/// A session is only "running" if its history changed within this many seconds.
const FRESH_SECS: i64 = 120;

fn push_unique(v: &mut Vec<PathBuf>, p: PathBuf) {
    if !v.contains(&p) {
        v.push(p);
    }
}

/// Folders this reader may open (added to the read allow-list): the sessions folders only.
pub fn roots(home: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    // GOOSE_PATH_ROOT (absolute) puts everything under <root>/data.
    if let Some(root) = std::env::var_os("GOOSE_PATH_ROOT").map(PathBuf::from).filter(|p| p.is_absolute()) {
        push_unique(&mut v, root.join("data").join("sessions"));
    }
    if cfg!(windows) {
        // etcetera Windows app strategy: %APPDATA%\Block\goose\data
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from).filter(|p| p.is_absolute()) {
            push_unique(&mut v, appdata.join("Block").join("goose").join("data").join("sessions"));
        }
        push_unique(&mut v, home.join("AppData").join("Roaming").join("Block").join("goose").join("data").join("sessions"));
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
        push_unique(&mut v, xdg.join("goose").join("sessions"));
    }
    // Linux and macOS (etcetera uses XDG paths on both).
    push_unique(&mut v, home.join(".local").join("share").join("goose").join("sessions"));
    if cfg!(target_os = "macos") {
        push_unique(&mut v, home.join("Library").join("Application Support").join("Block.goose").join("sessions"));
    }
    v
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

fn cell(r: &Row, k: &str) -> String {
    match r.get(k) {
        Some(Sql::Text(s)) => s.trim().to_string(),
        _ => String::new(),
    }
}

/// Folds the messages of one session into a Session.
struct Acc {
    s: Session,
    home: String,
    last_user_text: bool,
    requested: HashSet<String>,
    answered: HashSet<String>,
}

impl Acc {
    fn new(s: Session, home: &str) -> Self {
        Acc { s, home: home.to_string(), last_user_text: false, requested: HashSet::new(), answered: HashSet::new() }
    }

    fn feed(&mut self, role: &str, created: &Value, content: &Value) {
        let at = iso(created);
        track_time(&mut self.s, at.as_deref());
        let parts: &[Value] = content.as_array().map(|a| a.as_slice()).unwrap_or(&[]);
        for p in parts {
            match p["type"].as_str() {
                Some("toolRequest") => {
                    let call = &p["toolCall"];
                    let name = str_of(&call["value"]["name"]).or_else(|| str_of(&call["name"])).unwrap_or("tool");
                    bump(&mut self.s.tool_calls, Some(name));
                    if let Some(id) = str_of(&p["id"]) {
                        self.requested.insert(id.to_string());
                    }
                }
                Some("toolResponse") => {
                    if let Some(id) = str_of(&p["id"]) {
                        self.answered.insert(id.to_string());
                    }
                }
                _ => {}
            }
        }
        let text = text_of(content, &["text"]);
        let text = text.trim();
        match role {
            "user" => {
                self.last_user_text = false;
                if !text.is_empty() {
                    add_prompt(&mut self.s, text, &self.home);
                    self.last_user_text = true;
                }
            }
            "assistant" => {
                self.last_user_text = false;
                self.s.assistant_messages += 1;
                if !text.is_empty() {
                    self.s.last_reply = Some(tail(text, 500));
                    self.s.last_reply_at = at;
                }
            }
            _ => {}
        }
    }

    /// None for sessions without any conversation.
    fn finish(mut self) -> Option<Session> {
        if self.s.user_messages == 0 && self.s.assistant_messages == 0 {
            return None;
        }
        if self.s.title.is_none() {
            self.s.title = self.s.prompts.first().map(|p| p.chars().take(80).collect());
        }
        if let Some(c) = &self.s.cwd {
            self.s.workspace_roots = vec![c.clone()];
        }
        let open_tools = self.requested.difference(&self.answered).next().is_some();
        // Settled to Done by `settle` when the file has not changed lately.
        self.s.turn = Some(if self.last_user_text || open_tools { TurnState::Running } else { TurnState::Done });
        Some(self.s)
    }
}

/// Running only counts while the history is still changing.
fn settle(s: &mut Session) {
    if s.turn != Some(TurnState::Running) {
        return;
    }
    let fresh = s
        .modified_at
        .as_deref()
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map_or(false, |t| (Utc::now() - t.with_timezone(&Utc)).num_seconds() < FRESH_SECS);
    if !fresh {
        s.turn = Some(TurnState::Done);
    }
}

fn model_of(cfg: &str) -> Option<String> {
    let v: Value = serde_json::from_str(cfg).ok()?;
    str_of(&v["model_name"]).or_else(|| str_of(&v["model"])).map(String::from)
}

/// Every conversation of these tools on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let mut out = Vec::new();
    let mut seen_db: HashSet<PathBuf> = HashSet::new();
    let mut seen_file: HashSet<PathBuf> = HashSet::new();
    for dir in roots(home_dir) {
        if !fs.exists(&dir) {
            continue;
        }
        let db = dir.join("sessions.db");
        if fs.exists(&db) && seen_db.insert(db.clone()) {
            // A broken database must not hide the older jsonl sessions next to it.
            if let Ok(mut s) = read_db(fs, &db, home, groups) {
                out.append(&mut s);
            }
        }
        for file in fs.list_files(&dir, false, Some(&|n: &str| n.ends_with(".jsonl"))) {
            if !seen_file.insert(file.clone()) {
                continue;
            }
            if let Ok(mut s) = read_cached(fs, &file, files, || read_jsonl(fs, &file, home)) {
                if s.user_messages == 0 && s.assistant_messages == 0 {
                    continue;
                }
                settle(&mut s);
                out.push(s);
            }
        }
    }
    // The database imports legacy files once; the same id may appear in both.
    let mut ids = HashSet::new();
    out.retain(|s| ids.insert(s.id.clone()));
    Ok(out)
}

fn read_jsonl(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let id = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut s = empty_session(&id, ToolId::Goose, file);
    s.origin = Some("goose".into());
    let mut first = true;
    let mut meta = Value::Null;
    let mut msgs: Vec<Value> = Vec::new();
    for line in fs.lines(file)? {
        let Some(j) = super::common::parse_line(&line) else {
            if first && !line.trim().is_empty() {
                s.warnings.push("metadata line unreadable".into());
            }
            first = false;
            continue;
        };
        if first && j.get("role").is_none() {
            meta = j;
        } else {
            msgs.push(j);
        }
        first = false;
    }
    s.cwd = str_of(&meta["working_dir"]).map(String::from);
    let desc = str_of(&meta["description"]).map(|d| d.split_whitespace().collect::<Vec<_>>().join(" "));
    s.title = desc.filter(|d| !d.is_empty()).or_else(|| str_of(&meta["name"]).map(String::from));
    if let Some(m) = model_of(&meta["model_config"].to_string()) {
        s.models.insert(m, 0);
    }
    match meta["session_type"].as_str() {
        Some("sub_agent") => {
            s.kind = SessionKind::Subagent;
            s.parent_id = str_of(&meta["parent_session_id"]).map(String::from);
        }
        _ => {}
    }
    track_time(&mut s, iso(&meta["created_at"]).as_deref());
    track_time(&mut s, iso(&meta["updated_at"]).as_deref());
    let model = s.models.keys().next().cloned();
    let mut acc = Acc::new(s, home);
    for m in &msgs {
        acc.feed(m["role"].as_str().unwrap_or(""), &m["created"], &m["content"]);
    }
    let mut s = match acc.finish() {
        Some(s) => s,
        None => {
            let mut e = empty_session(&id, ToolId::Goose, file);
            e.warnings.push("empty".into());
            return Ok(e);
        }
    };
    if let Some(m) = model {
        s.models.insert(m, s.assistant_messages);
    }
    Ok(s)
}

fn read_db(fs: &SafeFs, db: &Path, home: &str, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    let stamp = stamp_of(fs, &[db, wal.as_path()]);
    let key = db.to_string_lossy().into_owned();
    let mut sessions = match (&stamp, groups.get(&key)) {
        (Some(st), Some((cached, s))) if cached == st => s.clone(),
        _ => {
            let conn = fs.open_db(db)?;
            let s = read_all(&conn, db, home)?;
            if let Some(st) = &stamp {
                groups.insert(key, (st.clone(), s.clone()));
            }
            s
        }
    };
    for s in sessions.iter_mut() {
        settle(s);
    }
    Ok(sessions)
}

fn read_all(conn: &rusqlite::Connection, db: &Path, home: &str) -> Result<Vec<Session>> {
    let mut accs: Vec<(String, Acc, Option<String>)> = Vec::new();
    for r in rows(conn, "select * from sessions", &[])? {
        let id = cell(&r, "id");
        if id.is_empty() {
            continue;
        }
        let kind = cell(&r, "session_type");
        if kind == "hidden" {
            continue;
        }
        let mut s = empty_session(&id, ToolId::Goose, db);
        s.origin = Some("goose".into());
        let wd = cell(&r, "working_dir");
        s.cwd = Some(wd).filter(|w| !w.is_empty());
        let desc = cell(&r, "description").split_whitespace().collect::<Vec<_>>().join(" ");
        let name = cell(&r, "name");
        s.title = Some(desc).filter(|d| !d.is_empty()).or_else(|| Some(name).filter(|n| !n.is_empty() && n != "CLI Session"));
        if kind == "sub_agent" {
            s.kind = SessionKind::Subagent;
            s.parent_id = Some(cell(&r, "parent_session_id")).filter(|p| !p.is_empty());
        }
        track_time(&mut s, iso_text(&cell(&r, "created_at")).as_deref());
        track_time(&mut s, iso_text(&cell(&r, "updated_at")).as_deref());
        s.modified_at = iso_text(&cell(&r, "updated_at"));
        let model = model_of(&cell(&r, "model_config_json"));
        accs.push((id, Acc::new(s, home), model));
    }
    let index: std::collections::HashMap<String, usize> = accs.iter().enumerate().map(|(i, a)| (a.0.clone(), i)).collect();
    let mut stmt = conn.prepare("select session_id, role, content_json, created_timestamp from messages order by session_id, created_timestamp, id")?;
    let mut q = stmt.query([])?;
    while let Some(row) = q.next()? {
        let sid: String = row.get::<_, Sql>(0).ok().and_then(|v| if let Sql::Text(t) = v { Some(t) } else { None }).unwrap_or_default();
        let Some(&i) = index.get(&sid) else { continue };
        let role: String = match row.get::<_, Sql>(1) {
            Ok(Sql::Text(t)) => t,
            _ => String::new(),
        };
        let content: Value = match row.get::<_, Sql>(2) {
            Ok(Sql::Text(t)) => serde_json::from_str(&t).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        let created: Value = match row.get::<_, Sql>(3) {
            // Seconds; `iso` also accepts milliseconds.
            Ok(Sql::Integer(n)) => Value::from(n),
            _ => Value::Null,
        };
        accs[i].1.feed(&role, &created, &content);
    }
    let mut out = Vec::new();
    for (_, acc, model) in accs {
        if let Some(mut s) = acc.finish() {
            if let Some(m) = model {
                let n = s.assistant_messages;
                s.models.insert(m, n);
            }
            out.push(s);
        }
    }
    Ok(out)
}

fn turn_of(role: &str, content: &Value) -> Option<Turn> {
    let text = text_of(content, &["text"]);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    match role {
        "user" => Some(Turn { role: "person".into(), text: text.to_string() }),
        "assistant" => Some(Turn { role: "assistant".into(), text: text.to_string() }),
        _ => None,
    }
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    let file = Path::new(&s.source_file);
    let mut out = Vec::new();
    if file.extension().map_or(false, |e| e == "jsonl") {
        for line in fs.lines(file)? {
            let Some(j) = super::common::parse_line(&line) else { continue };
            if let Some(role) = j["role"].as_str() {
                out.extend(turn_of(role, &j["content"]));
            }
        }
        return Ok(out);
    }
    let conn = fs.open_db(file)?;
    let mut stmt = conn.prepare("select role, content_json from messages where session_id = ?1 order by created_timestamp, id")?;
    let mut q = stmt.query([&s.id])?;
    while let Some(row) = q.next()? {
        let role: String = row.get(0).unwrap_or_default();
        let content: Value = row.get::<_, String>(1).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        out.extend(turn_of(&role, &content));
    }
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if tool != ToolId::Goose || id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return None;
    }
    Some(format!("goose session --resume --session-id {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::fs;

    const META: &str = r#"{"working_dir":"D:\\proj","description":"Fix  the build","message_count":3,"created_at":"2026-01-01T00:00:00Z"}"#;

    fn msg(role: &str, t: i64, content: &str) -> String {
        format!(r#"{{"id":"m{t}","role":"{role}","created":{t},"content":{content}}}"#)
    }

    fn jsonl_fixture(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        let lines = [
            META.to_string(),
            msg("user", 1767225600, r#"[{"type":"text","text":"Fix the build"}]"#),
            msg("assistant", 1767225601, r#"[{"type":"toolRequest","id":"t1","toolCall":{"status":"success","value":{"name":"developer__shell","arguments":{}}}}]"#),
            msg("user", 1767225602, r#"[{"type":"toolResponse","id":"t1","toolResult":{"status":"success","value":[]}}]"#),
            msg("assistant", 1767225603, r#"[{"type":"text","text":"Fixed it."}]"#),
            "not json".into(),
        ];
        fs::write(dir.join("20260101_1.jsonl"), lines.join("\n")).unwrap();
        fs::write(dir.join("20260101_2.jsonl"), META).unwrap(); // empty session
        fs::write(dir.join("20260101_3.jsonl"), "garbage\n{{").unwrap(); // malformed
        let open = [META.to_string(), msg("user", 1767225600, r#"[{"type":"text","text":"Still going"}]"#)];
        fs::write(dir.join("20260101_4.jsonl"), open.join("\n")).unwrap();
    }

    #[test]
    fn reads_jsonl_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("sessions");
        jsonl_fixture(&dir);
        let sfs = SafeFs::new([tmp.path().to_path_buf()]);
        let mut cache = SessionCache::new();
        let a = read_jsonl(&sfs, &dir.join("20260101_1.jsonl"), "").unwrap();
        assert_eq!(a.id, "20260101_1");
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(a.title.as_deref(), Some("Fix the build"));
        assert_eq!(a.prompts, vec!["Fix the build".to_string()]);
        assert_eq!(a.user_messages, 1);
        assert_eq!(a.assistant_messages, 2);
        assert_eq!(a.tool_calls.get("developer__shell"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Fixed it."));
        assert_eq!(a.turn, Some(TurnState::Done));
        let open = read_jsonl(&sfs, &dir.join("20260101_4.jsonl"), "").unwrap();
        assert_eq!(open.turn, Some(TurnState::Running));
        assert_eq!(read_jsonl(&sfs, &dir.join("20260101_2.jsonl"), "").unwrap().user_messages, 0);
        assert_eq!(read_jsonl(&sfs, &dir.join("20260101_3.jsonl"), "").unwrap().user_messages, 0);

        let t = turns(&sfs, &a).unwrap();
        assert_eq!(t, vec![Turn { role: "person".into(), text: "Fix the build".into() }, Turn { role: "assistant".into(), text: "Fixed it.".into() }]);
        // Cache path works too.
        let s = read_cached(&sfs, &dir.join("20260101_1.jsonl"), &mut cache, || read_jsonl(&sfs, &dir.join("20260101_1.jsonl"), "")).unwrap();
        assert!(s.modified_at.is_some());
    }

    fn db_fixture(dir: &Path) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let db = dir.join("sessions.db");
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "create table sessions (id text primary key, name text, description text, session_type text, working_dir text, created_at text, updated_at text, model_config_json text, parent_session_id text);
             create table messages (id integer primary key autoincrement, session_id text, role text, content_json text, created_timestamp integer);",
        )
        .unwrap();
        c.execute("insert into sessions values ('20260101_1','CLI Session','Add tests','user','D:\\proj','2026-01-01 00:00:00','2026-01-01 00:05:00','{\"model_name\":\"gpt-x\"}',NULL)", []).unwrap();
        c.execute("insert into sessions values ('empty','','','user','D:\\p','2026-01-01 00:00:00','2026-01-01 00:00:00',NULL,NULL)", []).unwrap();
        c.execute("insert into sessions values ('sub','','','sub_agent','D:\\p','2026-01-01 00:00:00','2026-01-01 00:00:00',NULL,'20260101_1')", []).unwrap();
        c.execute("insert into sessions values ('hid','','','hidden','D:\\p','2026-01-01 00:00:00','2026-01-01 00:00:00',NULL,NULL)", []).unwrap();
        let rows = [
            ("20260101_1", "user", r#"[{"type":"text","text":"Add tests"}]"#, 1767225600),
            ("20260101_1", "assistant", r#"[{"type":"toolRequest","id":"a","toolCall":{"value":{"name":"shell"}}}]"#, 1767225601),
            ("20260101_1", "user", r#"[{"type":"toolResponse","id":"a"}]"#, 1767225602),
            ("20260101_1", "assistant", r#"[{"type":"text","text":"Done."}]"#, 1767225603),
            ("sub", "user", r#"[{"type":"text","text":"sub task"}]"#, 1767225600),
            ("hid", "user", r#"[{"type":"text","text":"hidden"}]"#, 1767225600),
            ("20260101_1", "user", "not json", 1767225604),
        ];
        for (s, r, c_, t) in rows {
            c.execute("insert into messages (session_id, role, content_json, created_timestamp) values (?1,?2,?3,?4)", rusqlite::params![s, r, c_, t]).unwrap();
        }
        db
    }

    #[test]
    fn reads_sqlite_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("sessions");
        let db = db_fixture(&dir);
        let sfs = SafeFs::new([tmp.path().to_path_buf()]);
        let mut groups = GroupCache::new();
        let out = read_db(&sfs, &db, "", &mut groups).unwrap();
        assert_eq!(out.len(), 2);
        let a = out.iter().find(|s| s.id == "20260101_1").unwrap();
        assert_eq!(a.title.as_deref(), Some("Add tests"));
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(a.user_messages, 1);
        assert_eq!(a.assistant_messages, 2);
        assert_eq!(a.tool_calls.get("shell"), Some(&1));
        assert_eq!(a.models.get("gpt-x"), Some(&2));
        assert_eq!(a.last_reply.as_deref(), Some("Done."));
        assert_eq!(a.turn, Some(TurnState::Done));
        let b = out.iter().find(|s| s.id == "sub").unwrap();
        assert_eq!(b.kind, SessionKind::Subagent);
        assert_eq!(b.parent_id.as_deref(), Some("20260101_1"));
        assert_eq!(read_db(&sfs, &db, "", &mut groups).unwrap().len(), 2);
        let t = turns(&sfs, a).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].role, "person");
        assert_eq!(t[1].text, "Done.");
    }

    #[test]
    fn resume_is_shell_safe() {
        assert_eq!(resume(ToolId::Goose, "20260101_1").as_deref(), Some("goose session --resume --session-id 20260101_1"));
        assert_eq!(resume(ToolId::Goose, "a; rm -rf /"), None);
        assert_eq!(resume(ToolId::Goose, ""), None);
        assert_eq!(resume(ToolId::Amp, "x"), None);
    }

    #[test]
    fn roots_are_sessions_folders_only() {
        for r in roots(Path::new("/home/me")) {
            assert!(r.ends_with("sessions"), "{r:?}");
        }
    }
}
