use super::antigravity::{json_of, num_cell, rows, str_cell, Row};
use super::common::{add_prompt, empty_session, iso, stamp_of, GroupCache, Turn as TurnMsg};
use crate::model::{LiveSession, Session, SessionKind, ToolId, Turn};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::types::Value as Sql;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

static NOT_TYPED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(<|\[Request interrupted)").unwrap());

/// The text field of a part's JSON data, as String(x ?? "") would give it.
fn part_text(v: Option<&Sql>) -> String {
    let Some(Sql::Text(t)) = v else { return String::new() };
    match serde_json::from_str::<Value>(t) {
        Ok(Value::Object(o)) => match o.get("text") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
        },
        _ => String::new(),
    }
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

fn add_n(map: &mut BTreeMap<String, u32>, key: &str, by: f64) {
    if !key.is_empty() && by.is_finite() {
        *map.entry(key.to_string()).or_insert(0) += by as u32;
    }
}

fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
    rows(conn, "select 1 from pragma_table_info(?) where name = ?", &[table, column]).map_or(false, |r| !r.is_empty())
}

fn is_absolute(dir: &str) -> bool {
    let b = dir.as_bytes();
    dir.starts_with(['/', '\\']) || (b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// Forward slashes, no trailing slash, lowercase: for comparing folders only.
fn norm(dir: &str) -> String {
    dir.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// `path` when it lies below the folder `root`, cut down to `root` plus one more level.
/// None when it is `root` itself or lies elsewhere.
fn child_of(root: &str, path: &str) -> Option<String> {
    let root = root.trim_end_matches(['/', '\\']);
    if path.len() <= root.len() || !path.is_char_boundary(root.len()) || norm(&path[..root.len()]) != norm(root) {
        return None;
    }
    let rest = &path[root.len()..];
    let sep = rest.chars().next().filter(|c| *c == '/' || *c == '\\')?;
    let name = rest[1..].split(['/', '\\']).next().filter(|n| !n.is_empty())?;
    Some(format!("{root}{sep}{name}"))
}

/// Reads ZCode (Z.ai's desktop agent for GLM models) from its local database
/// ~/.zcode/cli/db/db.sqlite (seen with app versions 0.16.9 and 0.17.1; the tables follow
/// OpenCode's `session`, `message` and `part`, plus `model_usage`, `tool_usage` and `turn_usage`).
/// Text the app adds to a turn by itself is marked "synthetic" and skipped.
pub fn read_zcode(fs: &SafeFs, db: &Path, home: &str, groups: &mut GroupCache) -> Result<(Vec<Session>, Vec<LiveSession>)> {
    if !fs.exists(db) {
        return Ok((vec![], vec![]));
    }
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    let stamp = stamp_of(fs, &[db, wal.as_path()]);
    let conn = fs.open_db(db)?;
    // Open turns change often and are cheap to read, so they are not cached.
    let running: Vec<String> = rows(&conn, "select distinct session_id id from turn_usage where status = 'running'", &[])?
        .iter()
        .map(|r| id_of(r, "id"))
        .collect();
    let key = db.to_string_lossy().into_owned();
    let mut sessions = match (&stamp, groups.get(&key)) {
        (Some(st), Some((cached, s))) if cached == st => s.clone(),
        _ => {
            let s = read_all(&conn, db, home)?;
            if let Some(st) = &stamp {
                groups.insert(key, (st.clone(), s.clone()));
            }
            s
        }
    };
    let busy: HashSet<&String> = running.iter().collect();
    for s in sessions.iter_mut() {
        s.turn = Some(if busy.contains(&s.id) { Turn::Running } else { Turn::Done });
    }
    let by_id: HashMap<&str, &Session> = sessions.iter().map(|s| (s.id.as_str(), s)).collect();
    let live = running
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).map(|s| (id, *s)))
        .map(|(id, s)| LiveSession {
            tool: ToolId::Zcode,
            session_id: id.clone(),
            pid: 0,
            process_alive: true,
            status: Some("busy".into()),
            origin: Some("zcode".into()),
            name: s.title.clone(),
            cwd: s.cwd.clone(),
            updated_at: None,
            tool_version: None,
        })
        .collect();
    Ok((sessions, live))
}

fn id_of(r: &Row, k: &str) -> String {
    match r.get(k) {
        Some(Sql::Text(s)) => s.clone(),
        Some(Sql::Integer(i)) => i.to_string(),
        Some(Sql::Real(f)) => f.to_string(),
        _ => "null".to_string(),
    }
}

fn read_all(conn: &Connection, db: &Path, home: &str) -> Result<Vec<Session>> {
    let mut sessions: Vec<Session> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    // <home>/.zcode/cli/db/db.sqlite: a session folder written without a drive is relative to .zcode.
    let zhome = db.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).unwrap_or(db);
    let scratch_root = norm(&zhome.join("workspace").to_string_lossy());
    // The folder of each session that was opened in ZCode's scratch workspace instead of a project.
    let mut scratch: HashMap<String, String> = HashMap::new();
    // `select *`: the columns grew from version to version.
    for r in rows(conn, "select * from session", &[])? {
        // Deleted in the app, kept in the table until it is purged.
        if !matches!(r.get("time_deleted"), None | Some(Sql::Null)) {
            continue;
        }
        let id = id_of(&r, "id");
        let mut s = empty_session(&id, ToolId::Zcode, db);
        s.origin = Some("zcode".into());
        s.title = match r.get("title") {
            Some(Sql::Text(t)) if !t.is_empty() => Some(t.clone()),
            _ => None,
        };
        s.started_at = iso(&json_of(r.get("time_created")));
        s.ended_at = iso(&json_of(r.get("time_updated")));
        s.modified_at = s.ended_at.clone();
        s.tool_version = match r.get("version") {
            Some(Sql::Text(t)) => Some(t.clone()),
            _ => None,
        };
        let mut dir = match r.get("directory") {
            Some(Sql::Text(t)) => t.clone(),
            _ => String::new(),
        };
        // Since 0.17 a scratch folder is stored as "workspace\draft-<id>", relative to ~/.zcode.
        if !dir.is_empty() && !is_absolute(&dir) {
            dir = zhome.join(&dir).to_string_lossy().into_owned();
        }
        if !dir.is_empty() {
            s.cwd = Some(dir.clone());
            // A conversation started without a project runs in ZCode's own scratch workspace
            // (workspace\default or workspace\draft-<id>). Its files are there, so that is the
            // working folder, but it is not a project: unrelated chats share it.
            let n = norm(&dir);
            if n.starts_with(&format!("{scratch_root}/")) || n.contains("/.zcode/workspace/") {
                scratch.insert(id.clone(), dir);
            } else {
                s.workspace_roots = vec![dir];
            }
        }
        let parent = match r.get("parent_id") {
            Some(Sql::Null) | None => String::new(),
            Some(Sql::Text(t)) => t.clone(),
            Some(Sql::Integer(0)) => String::new(),
            _ => id_of(&r, "parent_id"),
        };
        if !parent.is_empty() {
            s.kind = SessionKind::Subagent;
            s.parent_id = Some(parent);
        }
        index.insert(id, sessions.len());
        sessions.push(s);
    }
    let typed = rows(
        conn,
        "select p.session_id sid, p.data pdata from part p join message m on m.id = p.message_id
          where json_extract(m.data, '$.role') = 'user' and json_extract(p.data, '$.type') = 'text'
            and coalesce(json_extract(p.data, '$.synthetic'), 0) = 0
          order by p.session_id, p.time_created",
        &[],
    )?;
    for t in &typed {
        let text = part_text(t.get("pdata"));
        let text = text.trim();
        if let Some(&i) = index.get(&id_of(t, "sid")) {
            if !text.is_empty() && !NOT_TYPED.is_match(text) {
                add_prompt(&mut sessions[i], text, home);
            }
        }
    }
    // The last thing the assistant said in each session.
    let replies = rows(
        conn,
        "select p.session_id sid, p.data pdata, p.time_created t from part p join message m on m.id = p.message_id
          where json_extract(m.data, '$.role') = 'assistant' and json_extract(p.data, '$.type') = 'text'
          order by p.session_id, p.time_created",
        &[],
    )?;
    for r in &replies {
        let text = part_text(r.get("pdata"));
        let text = text.trim();
        if let Some(&i) = index.get(&id_of(r, "sid")) {
            if !text.is_empty() {
                sessions[i].last_reply = Some(tail(text, 500));
                sessions[i].last_reply_at = iso(&json_of(r.get("t")));
            }
        }
    }
    // How many answers each session gave, and from which folder: every answer records where the
    // agent stood at that moment.
    let mut stood: HashMap<String, Vec<(String, f64)>> = HashMap::new();
    for r in rows(
        conn,
        "select session_id sid, json_extract(data, '$.path.cwd') cwd, count(*) n from message
          where json_extract(data, '$.role') = 'assistant' group by sid, cwd",
        &[],
    )? {
        let sid = id_of(&r, "sid");
        let n = num_cell(&r, "n");
        if let Some(&i) = index.get(&sid) {
            if n.is_finite() && n > 0.0 {
                sessions[i].assistant_messages += n as u32;
                stood.entry(sid).or_default().push((str_raw(&r, "cwd"), n));
            }
        }
    }
    // Inside the scratch workspace the agent often makes a folder for the job and works there:
    // when more than half of the answers came from one such folder, that is the project.
    for (sid, root) in &scratch {
        let Some(&i) = index.get(sid) else { continue };
        let list = stood.get(sid).map(Vec::as_slice).unwrap_or(&[]);
        let total: f64 = list.iter().map(|(_, n)| n).sum();
        let mut below: HashMap<String, (String, f64)> = HashMap::new();
        for (cwd, n) in list {
            if let Some(child) = child_of(root, cwd) {
                below.entry(norm(&child)).or_insert((child, 0.0)).1 += n;
            }
        }
        if let Some((child, _)) = below.into_values().find(|(_, n)| n * 2.0 > total) {
            sessions[i].cwd = Some(child.clone());
            sessions[i].workspace_roots = vec![child];
        }
    }
    // Tokens: every model request is a row of model_usage. input_tokens is the whole prompt, cache
    // reads included (the provider's own total is input + output), so the cache reads are taken
    // off; reasoning is part of output and cache writes are part of input. A database without
    // these columns keeps the same numbers on each answer.
    let spent = if has_column(conn, "model_usage", "input_tokens") {
        "select session_id sid, sum(max(coalesce(input_tokens, 0) - coalesce(cache_read_input_tokens, 0), 0) + coalesce(output_tokens, 0)) n
           from model_usage group by sid"
    } else {
        "select session_id sid, sum(max(coalesce(json_extract(data, '$.tokens.input'), 0) - coalesce(json_extract(data, '$.tokens.cache.read'), 0), 0)
                                    + coalesce(json_extract(data, '$.tokens.output'), 0)) n
           from message where json_extract(data, '$.role') = 'assistant' group by sid"
    };
    for r in rows(conn, spent, &[])? {
        if let Some(&i) = index.get(&id_of(&r, "sid")) {
            let n = num_cell(&r, "n");
            if n.is_finite() && n > 0.0 {
                sessions[i].tokens = Some(n as u64);
            }
        }
    }
    for r in rows(conn, "select session_id sid, model_id m, count(*) n from model_usage group by sid, m", &[])? {
        if let Some(&i) = index.get(&id_of(&r, "sid")) {
            add_n(&mut sessions[i].models, &str_raw(&r, "m"), num_cell(&r, "n"));
        }
    }
    for r in rows(conn, "select session_id sid, tool_name t, count(*) n from tool_usage group by sid, t", &[])? {
        if let Some(&i) = index.get(&id_of(&r, "sid")) {
            add_n(&mut sessions[i].tool_calls, &str_raw(&r, "t"), num_cell(&r, "n"));
        }
    }
    Ok(sessions)
}

fn str_raw(r: &Row, k: &str) -> String {
    match r.get(k) {
        Some(Sql::Text(s)) => s.clone(),
        _ => String::new(),
    }
}

/// Conversation text of one session, oldest first, for handoff notes.
pub fn zcode_turns(fs: &SafeFs, db: &Path, id: &str) -> Result<Vec<TurnMsg>> {
    let conn = fs.open_db(db)?;
    let found = rows(
        &conn,
        "select json_extract(m.data, '$.role') role, p.data pdata from part p join message m on m.id = p.message_id
          where p.session_id = ? and json_extract(p.data, '$.type') = 'text'
            and coalesce(json_extract(p.data, '$.synthetic'), 0) = 0
          order by p.time_created",
        &[id],
    )?;
    Ok(found
        .iter()
        .map(|r| TurnMsg {
            role: if str_cell(r, "role") == "user" { "person".into() } else { "assistant".into() },
            text: part_text(r.get("pdata")).trim().to_string(),
        })
        .filter(|t| !t.text.is_empty() && !NOT_TYPED.is_match(&t.text))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn fixture(dir: &Path) -> PathBuf {
        let db = dir.join("zcode.db");
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "create table session (id text, parent_id text, directory text, title text, version text, time_created integer, time_updated integer);
             create table message (id text, session_id text, data text);
             create table part (id text, message_id text, session_id text, time_created integer, data text);
             create table turn_usage (session_id text, status text);
             create table model_usage (session_id text, model_id text);
             create table tool_usage (session_id text, tool_name text);",
        )
        .unwrap();
        c.execute("insert into session values ('s1',NULL,'D:\\proj','Work','1.2',1700000000000,1700000500000)", []).unwrap();
        c.execute("insert into session values ('s2','s1','C:\\Users\\me\\.zcode\\workspace\\x','Sub','1.2',1700000000000,1700000600000)", []).unwrap();
        let msgs = [("m1", "user"), ("m2", "assistant"), ("m3", "user")];
        for (id, role) in msgs {
            c.execute("insert into message values (?1,'s1',?2)", params![id, format!(r#"{{"role":"{role}"}}"#)]).unwrap();
        }
        let parts = [
            ("p1", "m1", 1, r#"{"type":"text","text":" Add a test "}"#),
            ("p2", "m1", 2, r#"{"type":"text","text":"synthetic note","synthetic":true}"#),
            ("p3", "m2", 3, r#"{"type":"text","text":"Added the test."}"#),
            ("p4", "m3", 4, r#"{"type":"text","text":"<system-reminder>"}"#),
        ];
        for (id, m, t, d) in parts {
            c.execute("insert into part values (?1,?2,'s1',?3,?4)", params![id, m, t, d]).unwrap();
        }
        c.execute("insert into turn_usage values ('s1','running')", []).unwrap();
        c.execute("insert into model_usage values ('s1','glm-4.6')", []).unwrap();
        c.execute("insert into model_usage values ('s1','glm-4.6')", []).unwrap();
        c.execute("insert into tool_usage values ('s1','bash')", []).unwrap();
        db
    }

    #[test]
    fn reads_sessions_and_live() {
        let tmp = tempfile::tempdir().unwrap();
        let db = fixture(tmp.path());
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        let mut groups = GroupCache::new();
        let (sessions, live) = read_zcode(&fs, &db, "", &mut groups).unwrap();
        assert_eq!(sessions.len(), 2);
        let a = &sessions[0];
        assert_eq!(a.title.as_deref(), Some("Work"));
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(a.prompts, vec!["Add a test".to_string()]);
        assert_eq!(a.user_messages, 1);
        assert_eq!(a.assistant_messages, 1);
        assert_eq!(a.last_reply.as_deref(), Some("Added the test."));
        assert_eq!(a.models.get("glm-4.6"), Some(&2));
        assert_eq!(a.tool_calls.get("bash"), Some(&1));
        assert_eq!(a.tool_version.as_deref(), Some("1.2"));
        assert_eq!(a.turn, Some(Turn::Running));
        let b = &sessions[1];
        assert_eq!(b.kind, SessionKind::Subagent);
        assert_eq!(b.parent_id.as_deref(), Some("s1"));
        // ZCode's scratch workspace is the working folder, but not a project.
        assert_eq!(b.cwd.as_deref(), Some("C:\\Users\\me\\.zcode\\workspace\\x"));
        assert!(b.workspace_roots.is_empty());
        // This old layout has no token columns and no token counts on the answers.
        assert_eq!(a.tokens, None);
        assert_eq!(b.turn, Some(Turn::Done));
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].session_id, "s1");
        assert_eq!(live[0].status.as_deref(), Some("busy"));
        assert_eq!(live[0].name.as_deref(), Some("Work"));
        // Cached read still reports the open turn state.
        Connection::open(&db).unwrap().execute("update turn_usage set status = 'done'", []).unwrap();
        let (again, live2) = read_zcode(&fs, &db, "", &mut groups).unwrap();
        assert_eq!(again[0].turn, Some(Turn::Done));
        assert!(live2.is_empty());
        let turns = zcode_turns(&fs, &db, "s1").unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0], TurnMsg { role: "person".into(), text: "Add a test".into() });
        assert_eq!(turns[1].role, "assistant");
        assert!(read_zcode(&fs, &tmp.path().join("none.db"), "", &mut groups).unwrap().0.is_empty());
    }

    /// The tables as ZCode 0.17 writes them, cut down to the columns that matter.
    fn fixture_017(home: &Path) -> PathBuf {
        let dir = home.join(".zcode").join("cli").join("db");
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("db.sqlite");
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "create table session (id text, project_id text, parent_id text, directory text, path text, title text, version text,
                time_created integer, time_updated integer, time_deleted integer, last_outcome text);
             create table message (id text, session_id text, time_created integer, time_updated integer, data text, sequence integer);
             create table part (id text, message_id text, session_id text, time_created integer, time_updated integer, data text, sequence integer);
             create table turn_usage (session_id text, turn_id text, status text);
             create table model_usage (id text, session_id text, query_source text, model_id text, status text, input_tokens integer, output_tokens integer,
                reasoning_tokens integer, cache_creation_input_tokens integer, cache_read_input_tokens integer, computed_total_tokens integer);
             create table tool_usage (id text, session_id text, tool_name text);",
        )
        .unwrap();
        let home_text = home.to_string_lossy().into_owned();
        let default = format!("{home_text}\\.zcode\\workspace\\default");
        let sessions = [
            // A project folder the person picked.
            ("s_proj", "D:\\Projects\\Notebook".to_string(), None::<i64>),
            // The shared scratch workspace, where the agent made a folder for the job.
            ("s_made", default.clone(), None),
            // The shared scratch workspace, nothing more.
            ("s_bare", default.clone(), None),
            // 0.17 writes a scratch folder relative to ~/.zcode.
            ("s_draft", "workspace\\draft-453b28aa".to_string(), None),
            ("s_gone", "D:\\Old".to_string(), Some(1700000900000)),
        ];
        for (id, dir, deleted) in &sessions {
            c.execute("insert into session values (?1,'p',NULL,?2,?2,'Title','0.17.1',1700000000000,1700000500000,?3,'completed')", params![id, dir, deleted]).unwrap();
        }
        let answer = |cwd: &str, input: i64, output: i64, read: i64| {
            serde_json::json!({"role": "assistant", "modelId": "GLM-5.3", "path": {"cwd": cwd, "root": cwd}, "finish": "stop",
                "tokens": {"total": input + output, "input": input, "output": output, "reasoning": 0, "cache": {"read": read, "write": 0}}})
            .to_string()
        };
        let made = format!("{default}\\MacVncViewer");
        let msgs = [
            ("m1", "s_proj", r#"{"role":"user"}"#.to_string()),
            ("m2", "s_proj", answer("D:\\Projects\\Notebook", 1000, 50, 900)),
            ("m3", "s_proj", answer("D:\\Projects\\Notebook\\release", 2000, 10, 1900)),
            ("m4", "s_made", answer(&default, 10, 1, 0)),
            ("m5", "s_made", answer(&made, 10, 1, 0)),
            ("m6", "s_made", answer(&format!("{made}\\tests"), 10, 1, 0)),
            ("m7", "s_bare", answer(&default, 10, 1, 0)),
            ("m8", "s_bare", answer(&format!("{default}\\a"), 10, 1, 0)),
            ("m9", "s_bare", answer(&format!("{default}\\b"), 10, 1, 0)),
            ("m10", "s_draft", answer(&format!("{home_text}\\.zcode\\workspace\\draft-453b28aa"), 10, 1, 0)),
            ("m11", "s_gone", answer("D:\\Old", 10, 1, 0)),
        ];
        for (i, (id, sid, data)) in msgs.iter().enumerate() {
            c.execute("insert into message values (?1,?2,?3,?3,?4,?3)", params![id, sid, i as i64, data]).unwrap();
        }
        c.execute(r#"insert into part values ('p1','m1','s_proj',1,1,'{"type":"text","text":"Ship it"}',1)"#, []).unwrap();
        c.execute(r#"insert into part values ('p2','m3','s_proj',2,2,'{"type":"text","text":"Shipped."}',2)"#, []).unwrap();
        // input_tokens holds the whole prompt; the cache reads are part of it.
        let usage = [
            ("u1", "s_proj", "main_turn", "completed", 1000, 50, 900),
            ("u2", "s_proj", "main_turn", "completed", 2000, 10, 1900),
            ("u3", "s_proj", "session_title", "completed", 40, 5, 0),
            ("u4", "s_proj", "main_turn", "cancelled", 0, 0, 0),
            ("u5", "s_made", "main_turn", "completed", 30, 3, 0),
        ];
        for (id, sid, source, status, input, output, read) in usage {
            c.execute("insert into model_usage values (?1,?2,?3,'GLM-5.3',?4,?5,?6,0,0,?7,?5+?6)", params![id, sid, source, status, input, output, read]).unwrap();
        }
        db
    }

    #[test]
    fn tokens_leave_out_what_was_read_from_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let db = fixture_017(tmp.path());
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        let (sessions, _) = read_zcode(&fs, &db, "", &mut GroupCache::new()).unwrap();
        let of = |id: &str| sessions.iter().find(|s| s.id == id).unwrap();
        // (1000 - 900 + 50) + (2000 - 1900 + 10) + the title request (40 + 5).
        assert_eq!(of("s_proj").tokens, Some(305));
        assert_eq!(of("s_made").tokens, Some(33));
        // No request was recorded for it.
        assert_eq!(of("s_bare").tokens, None);
        assert_eq!(of("s_proj").models.get("GLM-5.3"), Some(&4));
        assert_eq!(of("s_proj").assistant_messages, 2);
        assert_eq!(of("s_proj").prompts, vec!["Ship it".to_string()]);
        assert_eq!(of("s_proj").last_reply.as_deref(), Some("Shipped."));
    }

    #[test]
    fn tokens_from_the_answers_when_the_usage_table_has_no_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let db = fixture_017(tmp.path());
        Connection::open(&db).unwrap().execute_batch("drop table model_usage; create table model_usage (session_id text, model_id text);").unwrap();
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        let (sessions, _) = read_zcode(&fs, &db, "", &mut GroupCache::new()).unwrap();
        let of = |id: &str| sessions.iter().find(|s| s.id == id).unwrap();
        assert_eq!(of("s_proj").tokens, Some(260));
        assert_eq!(of("s_bare").tokens, Some(33));
    }

    #[test]
    fn working_folder_of_project_and_scratch_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let db = fixture_017(tmp.path());
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        let (sessions, _) = read_zcode(&fs, &db, "", &mut GroupCache::new()).unwrap();
        let of = |id: &str| sessions.iter().find(|s| s.id == id).unwrap();
        let home = tmp.path().to_string_lossy().into_owned();
        // A deleted session is not listed.
        assert_eq!(sessions.len(), 4);
        // The project stays the project, whatever folder below it the agent stood in.
        assert_eq!(of("s_proj").cwd.as_deref(), Some("D:\\Projects\\Notebook"));
        assert_eq!(of("s_proj").workspace_roots, vec!["D:\\Projects\\Notebook".to_string()]);
        // Two of three answers came from the folder made inside the scratch workspace.
        let made = format!("{home}\\.zcode\\workspace\\default\\MacVncViewer");
        assert_eq!(of("s_made").cwd.as_deref(), Some(made.as_str()));
        assert_eq!(of("s_made").workspace_roots, vec![made.clone()]);
        // No folder holds most of the answers: the scratch workspace itself, and no project.
        let default = format!("{home}\\.zcode\\workspace\\default");
        assert_eq!(of("s_bare").cwd.as_deref(), Some(default.as_str()));
        assert!(of("s_bare").workspace_roots.is_empty());
        // The relative folder of 0.17 is made absolute.
        let draft = tmp.path().join(".zcode").join("workspace\\draft-453b28aa").to_string_lossy().into_owned();
        assert_eq!(of("s_draft").cwd.as_deref(), Some(draft.as_str()));
        assert!(of("s_draft").workspace_roots.is_empty());
    }

    #[test]
    fn child_of_keeps_one_level_below_the_root() {
        assert_eq!(child_of("C:\\w\\default", "c:\\W\\default\\App\\src").as_deref(), Some("C:\\w\\default\\App"));
        assert_eq!(child_of("/w/default/", "/w/default/app").as_deref(), Some("/w/default/app"));
        assert_eq!(child_of("C:\\w\\default", "C:\\w\\default"), None);
        assert_eq!(child_of("C:\\w\\default", "C:\\w\\default2\\x"), None);
        assert_eq!(child_of("C:\\w\\default", "D:\\elsewhere\\far\\away"), None);
        assert!(is_absolute("D:\\x") && is_absolute("/x") && !is_absolute("workspace\\draft-1"));
    }
}
