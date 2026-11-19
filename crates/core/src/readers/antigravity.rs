use super::common::{add_prompt, empty_session, iso, iso_from_ms, stamp_of, GroupCache, Turn as TurnMsg};
use crate::agent_marks::{antigravity_agent_of, is_agent_folder};
use crate::model::{Session, SessionKind, ToolId, Turn};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::types::Value as Sql;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub(crate) type Row = HashMap<String, Sql>;

/// Runs a query and returns every row as a column-name map.
pub(crate) fn rows(conn: &Connection, sql: &str, args: &[&str]) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare(sql)?;
    let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let mut q = stmt.query(rusqlite::params_from_iter(args.iter()))?;
    let mut out = Vec::new();
    while let Some(r) = q.next()? {
        let mut m = Row::new();
        for (i, n) in names.iter().enumerate() {
            m.insert(n.clone(), r.get::<_, Sql>(i)?);
        }
        out.push(m);
    }
    Ok(out)
}

/// A SQLite value as JSON (blobs become null).
pub(crate) fn json_of(v: Option<&Sql>) -> Value {
    match v {
        Some(Sql::Integer(i)) => Value::from(*i),
        Some(Sql::Real(f)) => serde_json::Number::from_f64(*f).map(Value::Number).unwrap_or(Value::Null),
        Some(Sql::Text(s)) => Value::String(s.clone()),
        _ => Value::Null,
    }
}

/// A trimmed string cell; anything that is not text is empty.
pub(crate) fn str_cell(r: &Row, k: &str) -> String {
    match r.get(k) {
        Some(Sql::Text(s)) => s.trim().to_string(),
        _ => String::new(),
    }
}

/// Number(value) as JavaScript would compute it; NaN when it is not a number.
pub(crate) fn num_cell(r: &Row, k: &str) -> f64 {
    match r.get(k) {
        Some(Sql::Integer(i)) => *i as f64,
        Some(Sql::Real(f)) => *f,
        Some(Sql::Text(s)) => {
            let t = s.trim();
            if t.is_empty() {
                0.0
            } else {
                t.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        Some(Sql::Null) | None => 0.0,
        _ => f64::NAN,
    }
}

static RUNNING: Lazy<Regex> = Lazy::new(|| Regex::new("(?i)RUNNING").unwrap());

/// Step types in a conversation's own database: what the person typed, and one model answer.
const STEP_TYPED: u64 = 14;
const STEP_REPLY: u64 = 15;

fn wal_of(db: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", db.display()))
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

/// One protobuf field value: a number, or a length-delimited run of bytes (text or a nested message).
enum Pb<'a> {
    Num(u64),
    Bytes(&'a [u8]),
}

fn pb_varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut n = 0u64;
    let mut shift = 0u32;
    loop {
        let x = *b.get(*i)?;
        *i += 1;
        if shift < 64 {
            n |= u64::from(x & 0x7f) << shift;
        }
        if x < 0x80 {
            return Some(n);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

/// The fields of a protobuf message, in order. Antigravity stores its steps as protobuf without
/// publishing the schema, so fields are read by number. Reading stops quietly at anything malformed.
fn pb_fields(b: &[u8]) -> Vec<(u64, Pb<'_>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let Some(key) = pb_varint(b, &mut i) else { break };
        let skip = match key & 7 {
            0 => {
                let Some(n) = pb_varint(b, &mut i) else { break };
                out.push((key >> 3, Pb::Num(n)));
                continue;
            }
            2 => {
                let Some(n) = pb_varint(b, &mut i) else { break };
                let Some(end) = usize::try_from(n).ok().and_then(|n| i.checked_add(n)).filter(|e| *e <= b.len()) else { break };
                out.push((key >> 3, Pb::Bytes(&b[i..end])));
                i = end;
                continue;
            }
            1 => 8,
            5 => 4,
            _ => break,
        };
        if i + skip > b.len() {
            break;
        }
        i += skip;
    }
    out
}

fn pb_all(b: &[u8], field: u64) -> Vec<&[u8]> {
    pb_fields(b)
        .into_iter()
        .filter_map(|(f, v)| match v {
            Pb::Bytes(x) if f == field => Some(x),
            _ => None,
        })
        .collect()
}

/// The first value of a bytes field; empty when it is missing.
fn pb_one(b: &[u8], field: u64) -> &[u8] {
    pb_all(b, field).into_iter().next().unwrap_or(&[])
}

fn pb_num(b: &[u8], field: u64) -> u64 {
    pb_fields(b)
        .into_iter()
        .find_map(|(f, v)| match v {
            Pb::Num(n) if f == field => Some(n),
            _ => None,
        })
        .unwrap_or(0)
}

fn pb_text(b: &[u8], field: u64) -> String {
    String::from_utf8_lossy(pb_one(b, field)).into_owned()
}

/// A protobuf timestamp (1: seconds, 2: nanoseconds) as ISO text.
fn pb_time(b: &[u8]) -> Option<String> {
    let secs = pb_num(b, 1);
    if secs == 0 {
        return None;
    }
    iso_from_ms(secs as f64 * 1000.0 + (pb_num(b, 2) / 1_000_000) as f64)
}

/// A name that is safe to use as one path segment.
fn plain_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The folders that can hold a conversation's files: this database's own, then the other
/// Antigravity data folders next to it. The app and its command line each list the other's
/// conversations in their own database, but the files stay with whichever one ran them.
fn data_dirs(db: &Path, app_dir: &str) -> Vec<PathBuf> {
    let Some(own) = db.parent() else { return vec![] };
    let mut out = vec![own.to_path_buf()];
    if let Some(base) = own.parent() {
        for name in [app_dir, "antigravity", "antigravity-cli"] {
            let dir = base.join(name);
            if plain_name(name) && !out.contains(&dir) {
                out.push(dir);
            }
        }
    }
    out
}

/// A conversation's own database (conversations/<id>.db), which newer versions write in readable
/// form. Older versions wrote an encrypted <id>.pb there instead; that one is never opened.
fn transcript_file(fs: &SafeFs, db: &Path, id: &str, app_dir: &str) -> Option<PathBuf> {
    if !plain_name(id) {
        return None;
    }
    data_dirs(db, app_dir).into_iter().map(|d| d.join("conversations").join(format!("{id}.db"))).find(|f| fs.exists(f))
}

struct Step {
    role: &'static str,
    text: String,
    at: Option<String>,
}

#[derive(Default)]
struct Transcript {
    /// Typed messages and model answers that carry text, oldest first.
    steps: Vec<Step>,
    replies: u32,
    tokens: u64,
    models: BTreeMap<String, u32>,
    tool_calls: BTreeMap<String, u32>,
    started_at: Option<String>,
}

/// What the person typed in one step: the plain text (2), or its parts (3, each with text in 1)
/// when the app stored only those.
fn typed_text(input: &[u8]) -> String {
    let plain = pb_text(input, 2);
    if !plain.trim().is_empty() {
        return plain;
    }
    pb_all(input, 3).into_iter().map(|part| pb_text(part, 1)).collect()
}

fn blob(row: &rusqlite::Row, i: usize) -> Vec<u8> {
    match row.get::<_, Sql>(i) {
        Ok(Sql::Blob(b)) => b,
        Ok(Sql::Text(t)) => t.into_bytes(),
        _ => vec![],
    }
}

/// Reads one conversation's own database. `with_models` also reads the per-answer records, which
/// hold the model's name but are large (each one carries the whole prompt).
fn read_transcript(conn: &Connection, with_models: bool) -> Result<Transcript> {
    let mut t = Transcript::default();
    {
        let mut stmt = conn.prepare("select metadata from steps order by idx limit 1")?;
        let mut q = stmt.query([])?;
        if let Some(r) = q.next()? {
            t.started_at = pb_time(pb_one(&blob(r, 0), 1));
        }
    }
    let mut stmt = conn.prepare("select step_type, metadata, step_payload from steps where step_type in (14, 15) order by idx")?;
    let mut q = stmt.query([])?;
    while let Some(r) = q.next()? {
        let kind = r.get::<_, i64>(0).unwrap_or(0) as u64;
        let payload = blob(r, 2);
        let mut meta = blob(r, 1);
        if meta.is_empty() {
            // The step also carries its own copy of the metadata.
            meta = pb_one(&payload, 5).to_vec();
        }
        if kind == STEP_TYPED {
            let text = typed_text(pb_one(&payload, 19));
            if !text.trim().is_empty() {
                t.steps.push(Step { role: "person", text: text.trim().to_string(), at: pb_time(pb_one(&meta, 1)) });
            }
        } else if kind == STEP_REPLY {
            t.replies += 1;
            // Usage of the request behind this answer: 2 input, 3 output (thinking included),
            // 4 cache write, 5 cache read (left out, as for every other tool).
            let usage = pb_one(&meta, 9);
            t.tokens += pb_num(usage, 2) + pb_num(usage, 3) + pb_num(usage, 4);
            let reply = pb_one(&payload, 20);
            for call in pb_all(reply, 7) {
                let name = pb_text(call, 2);
                if !name.is_empty() {
                    *t.tool_calls.entry(name).or_insert(0) += 1;
                }
            }
            let mut text = pb_text(reply, 1);
            if text.trim().is_empty() {
                text = pb_text(reply, 8);
            }
            if !text.trim().is_empty() {
                // Finished (8), else last streamed (7), else created (1).
                let at = [8, 7, 1].into_iter().find_map(|f| pb_time(pb_one(&meta, f)));
                t.steps.push(Step { role: "assistant", text: text.trim().to_string(), at });
            }
        }
    }
    if with_models {
        let mut stmt = conn.prepare("select data from gen_metadata order by idx")?;
        let mut q = stmt.query([])?;
        while let Some(r) = q.next()? {
            let data = blob(r, 0);
            let chat = pb_one(&data, 1);
            // The name shown in the model picker (21); without it, the model id (19).
            let mut name = pb_text(chat, 21);
            if name.trim().is_empty() {
                name = pb_text(chat, 19);
            }
            let name = name.trim();
            if !name.is_empty() {
                *t.models.entry(name.to_string()).or_insert(0) += 1;
            }
        }
    }
    Ok(t)
}

/// The parts of a session that come from the conversation's own database. The result is kept in
/// the group cache under that file's path, so a large conversation is read again only when it changed.
fn transcript_session(fs: &SafeFs, file: &Path, home: &str, groups: &mut GroupCache) -> Option<Session> {
    let wal = wal_of(file);
    let stamp = stamp_of(fs, &[file, wal.as_path()]);
    let key = file.to_string_lossy().into_owned();
    if let (Some(st), Some((cached, list))) = (&stamp, groups.get(&key)) {
        if cached == st {
            return list.first().cloned();
        }
    }
    let conn = fs.open_db(file).ok()?;
    let t = read_transcript(&conn, true).ok()?;
    let mut s = empty_session("", ToolId::Antigravity, file);
    s.started_at = t.started_at;
    s.assistant_messages = t.replies;
    s.models = t.models;
    s.tool_calls = t.tool_calls;
    s.tokens = Some(t.tokens).filter(|n| *n > 0);
    for step in &t.steps {
        if step.role == "person" {
            add_prompt(&mut s, &step.text, home);
        } else {
            s.last_reply = Some(tail(&step.text, 500));
            s.last_reply_at = step.at.clone();
        }
    }
    if let Some(st) = stamp {
        groups.insert(key, (st, vec![s.clone()]));
    }
    Some(s)
}

/// A conversation's rows in the search index: one per chunk of steps, plus one (chunk -1) for the title.
fn chunks_of(conn: &Connection, id: &str) -> Result<Vec<Row>> {
    rows(conn, "select * from conversations_fts where conversation_id = ? order by chunk_index", &[id])
}

/// The summary databases of the other Antigravity data folders.
fn sibling_dbs(fs: &SafeFs, db: &Path, app_dir: &str) -> Vec<PathBuf> {
    data_dirs(db, app_dir).into_iter().skip(1).map(|d| d.join("conversation_summaries.db")).filter(|f| fs.exists(f)).collect()
}

/// Reads Antigravity (Google) conversations, from the app and from its command line (agy).
///
/// The summary database lists every conversation: title, workspace, status, and a search index
/// with the text the person typed and the text of the answers. Newer versions also keep each
/// conversation in its own database (conversations/<id>.db), which adds the model, the token
/// usage and the tool calls. Older conversations are encrypted <id>.pb files that are never
/// opened: for those the model and the usage are not known.
pub fn read_antigravity(fs: &SafeFs, db: &Path, home: &str, groups: &mut GroupCache, label: Option<&str>) -> Result<Vec<Session>> {
    if !fs.exists(db) {
        return Ok(vec![]);
    }
    // A row can be filled in from the other data folder's database, so that one is watched too.
    let mut watched = vec![db.to_path_buf(), wal_of(db)];
    for dir in data_dirs(db, "").into_iter().skip(1) {
        let other = dir.join("conversation_summaries.db");
        watched.push(wal_of(&other));
        watched.push(other);
    }
    let stamp = stamp_of(fs, &watched.iter().map(|p| p.as_path()).collect::<Vec<_>>());
    let key = db.to_string_lossy().into_owned();
    if let (Some(st), Some((cached, sessions))) = (&stamp, groups.get(&key)) {
        if cached == st {
            return Ok(sessions.clone());
        }
    }
    let origin = label.unwrap_or("antigravity");
    let conn = fs.open_db(db)?;
    // Older versions lack some columns.
    let columns: Vec<String> = rows(&conn, "pragma table_info(conversation_summaries)", &[])?.iter().map(|r| str_cell(r, "name")).collect();
    let optional: String = ["agent_name", "app_data_dir", "raw_summary"].iter().filter(|c| columns.iter().any(|k| k == *c)).map(|c| format!(", {c}")).collect();
    let summaries = rows(
        &conn,
        &format!(
            "select conversation_id id, title, preview, step_count, last_modified_time, last_user_input_time,
                    workspace_uris, status, parent_conversation_id parent, nesting_depth depth, not_fully_idle busy{optional}
               from conversation_summaries"
        ),
        &[],
    )?;
    // The other data folders' databases, opened only when a row here has no text of its own.
    let mut others: HashMap<PathBuf, Option<Connection>> = HashMap::new();
    let mut sessions = Vec::new();
    for r in &summaries {
        let id = match r.get("id") {
            Some(Sql::Text(s)) => s.clone(),
            Some(Sql::Integer(i)) => i.to_string(),
            Some(Sql::Real(f)) => f.to_string(),
            _ => "null".to_string(),
        };
        let mut s = empty_session(&id, ToolId::Antigravity, db);
        s.origin = Some(origin.to_string());
        s.ended_at = iso(&json_of(r.get("last_modified_time")));
        s.started_at = s.ended_at.clone();
        s.modified_at = s.ended_at.clone();
        let roots = parse_uris(r.get("workspace_uris"));
        // Crewroom's own agent folder is attached to agent conversations; it is not the project.
        let agent_name = str_cell(r, "agent_name");
        s.agent = antigravity_agent_of(Some(&agent_name));
        s.workspace_roots = roots.iter().filter(|d| !is_agent_folder(d)).cloned().collect();
        s.cwd = s.workspace_roots.first().cloned();
        let title = str_cell(r, "title");
        let preview = str_cell(r, "preview");
        s.title = [title, preview].into_iter().find(|t| !t.is_empty());
        let steps = num_cell(r, "step_count");
        s.assistant_messages = if steps.is_finite() && steps > 0.0 { steps as u32 } else { 0 };
        let status = match r.get("status") {
            Some(Sql::Text(t)) => t.clone(),
            _ => String::new(),
        };
        s.turn = Some(if RUNNING.is_match(&status) || num_cell(r, "busy") == 1.0 { Turn::Running } else { Turn::Done });
        let parent = str_cell(r, "parent");
        if !parent.is_empty() || num_cell(r, "depth") > 0.0 {
            s.kind = SessionKind::Subagent;
            s.parent_id = Some(parent).filter(|p| !p.is_empty());
        }
        // The summary record knows when the conversation was created (7).
        let created = match r.get("raw_summary") {
            Some(Sql::Blob(b)) => pb_time(pb_one(b, 7)),
            _ => None,
        };
        let app_dir = str_cell(r, "app_data_dir");
        let detail = transcript_file(fs, db, &id, &app_dir).and_then(|f| transcript_session(fs, &f, home, groups));

        let mut chunks = chunks_of(&conn, &id)?;
        if chunks.is_empty() && detail.is_none() {
            // Listed here but run by the other one (app or command line): its text is indexed there.
            for other in sibling_dbs(fs, db, &app_dir) {
                let found = others.entry(other.clone()).or_insert_with(|| fs.open_db(&other).ok()).as_ref().and_then(|c| chunks_of(c, &id).ok());
                if let Some(found) = found.filter(|f| !f.is_empty()) {
                    chunks = found;
                    break;
                }
            }
        }
        let mut last_step_at = None;
        let mut reply = None;
        for c in &chunks {
            if num_cell(c, "chunk_index") < 0.0 {
                if s.title.is_none() {
                    s.title = Some(str_cell(c, "title")).filter(|t| !t.is_empty());
                }
                // Nanoseconds.
                let at = num_cell(c, "last_step_created_at");
                if at.is_finite() && at > 0.0 {
                    last_step_at = iso_from_ms(at / 1e6);
                }
                continue;
            }
            if detail.is_some() {
                continue;
            }
            for text in split_typed(c.get("user_body"), c.get("user_step_byte_offsets")) {
                add_prompt(&mut s, &text, home);
            }
            if let Some((_, text)) = split_steps(c.get("agent_body"), c.get("agent_step_byte_offsets")).pop() {
                reply = Some(text);
            }
        }
        if let Some(d) = detail {
            s.user_messages = d.user_messages;
            s.prompts = d.prompts;
            s.recent_prompts = d.recent_prompts;
            s.assistant_messages = d.assistant_messages;
            s.models = d.models;
            s.tool_calls = d.tool_calls;
            s.tokens = d.tokens;
            s.last_reply = d.last_reply;
            s.last_reply_at = d.last_reply_at;
            if d.started_at.is_some() {
                s.started_at = d.started_at;
            }
        } else if let Some(text) = reply {
            s.last_reply = Some(tail(&text, 500));
            s.last_reply_at = last_step_at.or_else(|| s.ended_at.clone());
        }
        if created.is_some() {
            s.started_at = created;
        }
        sessions.push(s);
    }
    if let Some(st) = stamp {
        groups.insert(key, (st, sessions.clone()));
    }
    Ok(sessions)
}

/// The typed messages and the answers of one conversation, oldest first, for the chat view and
/// handoff notes. Read from the conversation's own database when there is one, else from the
/// search index (here, or in the other data folder's database when this one only lists it).
pub fn antigravity_turns(fs: &SafeFs, db: &Path, id: &str) -> Result<Vec<TurnMsg>> {
    if let Some(file) = transcript_file(fs, db, id, "") {
        if let Ok(t) = fs.open_db(&file).and_then(|c| read_transcript(&c, false)) {
            return Ok(t.steps.into_iter().map(|s| TurnMsg { role: s.role.into(), text: s.text }).collect());
        }
    }
    let mut found = chunks_of(&fs.open_db(db)?, id)?;
    if found.is_empty() {
        for other in sibling_dbs(fs, db, "") {
            if let Some(rows) = fs.open_db(&other).ok().and_then(|c| chunks_of(&c, id).ok()).filter(|f| !f.is_empty()) {
                found = rows;
                break;
            }
        }
    }
    let mut out = Vec::new();
    for r in found.iter().filter(|r| num_cell(r, "chunk_index") >= 0.0) {
        // Both columns say which step each piece belongs to, which gives the order they were said in.
        let mut parts: Vec<(f64, &str, String)> = Vec::new();
        for (step, text) in split_steps(r.get("user_body"), r.get("user_step_byte_offsets")) {
            parts.push((step.unwrap_or(f64::NEG_INFINITY), "person", text));
        }
        for (step, text) in split_steps(r.get("agent_body"), r.get("agent_step_byte_offsets")) {
            parts.push((step.unwrap_or(f64::INFINITY), "assistant", text));
        }
        parts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        out.extend(parts.into_iter().map(|(_, role, text)| TurnMsg { role: role.into(), text }));
    }
    Ok(out)
}

/// decodeURIComponent; None when the text is malformed.
fn decode_uri(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn parse_uris(v: Option<&Sql>) -> Vec<String> {
    let Some(Sql::Text(text)) = v else { return vec![] };
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(text) else { return vec![] };
    let mut out = Vec::new();
    for u in list.iter().filter_map(|u| u.as_str()).filter(|u| u.starts_with("file:")) {
        let rest = u.strip_prefix("file://").map(|r| r.strip_prefix('/').unwrap_or(r)).unwrap_or(&u[5..]);
        let Some(decoded) = decode_uri(rest) else { return vec![] };
        let mut p = decoded.replace('/', "\\");
        let b = p.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            let up = p[..1].to_uppercase();
            p.replace_range(..1, &up);
        }
        out.push(p);
    }
    out
}

fn js_index(m: f64, len: usize) -> usize {
    let m = m.trunc();
    if m < 0.0 {
        (len as f64 + m).max(0.0) as usize
    } else {
        m.min(len as f64) as usize
    }
}

/// user_body holds all typed messages back to back; the offsets column lists [step, byte offset] pairs.
pub fn split_typed(body: Option<&Sql>, offsets: Option<&Sql>) -> Vec<String> {
    split_steps(body, offsets).into_iter().map(|(_, text)| text).collect()
}

fn js_number(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        Some(Value::Bool(b)) => Some(*b as u8 as f64),
        Some(Value::Null) => Some(0.0),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

/// Splits a body column (typed messages, or answers) into its steps, each with its step number.
/// Without offsets the whole body is one piece with no step number. Empty pieces are dropped.
fn split_steps(body: Option<&Sql>, offsets: Option<&Sql>) -> Vec<(Option<f64>, String)> {
    let text = match body {
        Some(Sql::Text(t)) => t.as_str(),
        _ => "",
    };
    if text.is_empty() {
        return vec![];
    }
    let raw = match offsets {
        Some(Sql::Blob(b)) => String::from_utf8_lossy(b).into_owned(),
        Some(Sql::Text(t)) => t.clone(),
        Some(Sql::Integer(i)) => i.to_string(),
        Some(Sql::Real(f)) => f.to_string(),
        _ => String::new(),
    };
    // (step, byte offset)
    let mut marks: Vec<(Option<f64>, f64)> = vec![];
    if let Ok(Value::Array(pairs)) = serde_json::from_str::<Value>(&raw) {
        marks = pairs
            .iter()
            .filter_map(|p| match p {
                Value::Array(a) => js_number(a.get(1)).map(|offset| (js_number(a.first()), offset)),
                _ => None,
            })
            .collect();
    }
    if marks.is_empty() {
        let t = text.trim();
        return if t.is_empty() { vec![] } else { vec![(None, t.to_string())] };
    }
    let bytes = text.as_bytes();
    let mut parts = Vec::new();
    for i in 0..marks.len() {
        let start = js_index(marks[i].1, bytes.len());
        let end = marks.get(i + 1).map_or(bytes.len(), |m| js_index(m.1, bytes.len()));
        let slice = if start < end { &bytes[start..end] } else { &[][..] };
        let part = String::from_utf8_lossy(slice);
        let part = part.trim();
        if !part.is_empty() {
            parts.push((marks[i].0, part.to_string()));
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn fixture(dir: &Path, with_agent: bool) -> PathBuf {
        let db = dir.join("agy.db");
        let c = Connection::open(&db).unwrap();
        let agent = if with_agent { ", agent_name text" } else { "" };
        c.execute_batch(&format!(
            "create table conversation_summaries (conversation_id text, title text, preview text, step_count integer,
               last_modified_time integer, last_user_input_time integer, workspace_uris text, status text,
               parent_conversation_id text, nesting_depth integer, not_fully_idle integer{agent});
             create table conversations_fts (conversation_id text, chunk_index integer, title text, user_body text,
               agent_body text, user_step_byte_offsets blob);"
        ))
        .unwrap();
        let uris = r#"["file:///c:/Users/me/proj%20x","file:///C:/Users/me/.crewroom/antigravity-agents/mindy"]"#;
        if with_agent {
            c.execute("insert into conversation_summaries values ('c1','Fix it','prev',7,1700000000000,0,?1,'IDLE','',0,0,'Mindy')", params![uris]).unwrap();
            c.execute("insert into conversation_summaries values ('c2','','Child preview',2,1700000100000,0,'[]','RUNNING','c1',1,0,'')", []).unwrap();
        }
        let body = "first askSecond ask";
        c.execute("insert into conversations_fts values ('c1',0,'',?1,'Done.',?2)", params![body, b"[[1,0],[2,9]]".to_vec()]).unwrap();
        c.execute("insert into conversations_fts values ('c1',-1,'Chunk title','','',NULL)", []).unwrap();
        db
    }

    #[test]
    fn reads_conversations() {
        let tmp = tempfile::tempdir().unwrap();
        let db = fixture(tmp.path(), true);
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        let mut groups = GroupCache::new();
        let out = read_antigravity(&fs, &db, "/home/x", &mut groups, Some("antigravity-cli")).unwrap();
        assert_eq!(out.len(), 2);
        let a = &out[0];
        assert_eq!(a.id, "c1");
        assert_eq!(a.origin.as_deref(), Some("antigravity-cli"));
        assert_eq!(a.agent.as_deref(), Some("mindy"));
        assert_eq!(a.workspace_roots, vec![r"C:\Users\me\proj x".to_string()]);
        assert_eq!(a.cwd.as_deref(), Some(r"C:\Users\me\proj x"));
        assert_eq!(a.title.as_deref(), Some("Fix it"));
        assert_eq!(a.assistant_messages, 7);
        assert_eq!(a.turn, Some(Turn::Done));
        assert_eq!(a.prompts, vec!["first ask".to_string(), "Second ask".to_string()]);
        assert_eq!(a.user_messages, 2);
        assert_eq!(a.ended_at.as_deref(), Some("2023-11-14T22:13:20.000Z"));
        let b = &out[1];
        assert_eq!(b.kind, SessionKind::Subagent);
        assert_eq!(b.parent_id.as_deref(), Some("c1"));
        assert_eq!(b.turn, Some(Turn::Running));
        assert_eq!(b.title.as_deref(), Some("Child preview"));
        // A second read is served from the cache.
        assert_eq!(read_antigravity(&fs, &db, "/home/x", &mut groups, None).unwrap().len(), 2);
        let turns = antigravity_turns(&fs, &db, "c1").unwrap();
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[2], TurnMsg { role: "assistant".into(), text: "Done.".into() });
    }

    #[test]
    fn old_schema_without_agent_column() {
        let tmp = tempfile::tempdir().unwrap();
        let db = fixture(tmp.path(), false);
        Connection::open(&db)
            .unwrap()
            .execute("insert into conversation_summaries values ('o1','Old','',1,1700000000000,0,'[]','IDLE','',0,0)", [])
            .unwrap();
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        let out = read_antigravity(&fs, &db, "", &mut GroupCache::new(), None).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].agent, None);
        assert!(read_antigravity(&fs, &tmp.path().join("none.db"), "", &mut GroupCache::new(), None).unwrap().is_empty());
    }

    #[test]
    fn splits_without_offsets() {
        assert_eq!(split_typed(Some(&Sql::Text(" hi ".into())), None), vec!["hi".to_string()]);
        assert!(split_typed(Some(&Sql::Text(String::new())), None).is_empty());
    }

    // Small protobuf writers, to build conversation databases like the ones Antigravity writes.
    fn varint(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let b = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(b);
                return out;
            }
            out.push(b | 0x80);
        }
    }

    fn num(field: u64, n: u64) -> Vec<u8> {
        [varint(field << 3), varint(n)].concat()
    }

    fn bytes(field: u64, b: &[u8]) -> Vec<u8> {
        [varint(field << 3 | 2), varint(b.len() as u64), b.to_vec()].concat()
    }

    fn time(field: u64, secs: u64) -> Vec<u8> {
        bytes(field, &num(1, secs))
    }

    /// A summary database with the columns of the current version, in its own data folder.
    fn summary_db(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir.join("conversations")).unwrap();
        let db = dir.join("conversation_summaries.db");
        Connection::open(&db)
            .unwrap()
            .execute_batch(
                "create table conversation_summaries (conversation_id text, title text, preview text, step_count integer,
                   last_modified_time text, last_user_input_time text, workspace_uris text, status text,
                   parent_conversation_id text, nesting_depth integer, not_fully_idle integer, agent_name text,
                   app_data_dir text, raw_summary blob);
                 create table conversations_fts (conversation_id text, chunk_index integer, last_step_created_at integer,
                   user_step_byte_offsets blob, agent_step_byte_offsets blob, title text, user_body text, agent_body text);",
            )
            .unwrap();
        db
    }

    fn summary_row(db: &Path, id: &str, title: &str, app_dir: &str, raw: Option<Vec<u8>>) {
        Connection::open(db)
            .unwrap()
            .execute(
                "insert into conversation_summaries values (?1, ?2, '', 9, '2026-11-11 01:20:12.64+00:00', '', '[]', 'CASCADE_RUN_STATUS_IDLE', '', 0, 0, '', ?3, ?4)",
                params![id, title, app_dir, raw],
            )
            .unwrap();
    }

    /// A conversation's own database: steps (type, metadata, payload) and per-answer records.
    fn transcript_db(file: &Path, steps: &[(i64, Vec<u8>, Vec<u8>)], answers: &[Vec<u8>]) {
        let c = Connection::open(file).unwrap();
        c.execute_batch(
            "create table steps (idx integer primary key, step_type integer, status integer, metadata blob, step_payload blob);
             create table gen_metadata (idx integer primary key, data blob, size integer);",
        )
        .unwrap();
        for (i, (kind, meta, payload)) in steps.iter().enumerate() {
            c.execute("insert into steps values (?1, ?2, 3, ?3, ?4)", params![i as i64, kind, meta, payload]).unwrap();
        }
        for (i, data) in answers.iter().enumerate() {
            c.execute("insert into gen_metadata values (?1, ?2, 0)", params![i as i64, data]).unwrap();
        }
    }

    /// input, output, cache write, cache read
    fn reply_meta(secs: u64, usage: [u64; 4]) -> Vec<u8> {
        let u = [num(1, 1418), num(2, usage[0]), num(3, usage[1]), num(4, usage[2]), num(5, usage[3]), num(9, 1), num(10, 2)].concat();
        [time(1, secs), time(8, secs + 5), bytes(9, &u)].concat()
    }

    fn sample_steps() -> Vec<(i64, Vec<u8>, Vec<u8>)> {
        let call = [bytes(1, b"call_1"), bytes(2, b"run_command"), bytes(3, b"{}")].concat();
        vec![
            // Typed, command-line form: the plain text is in field 2.
            (14, time(1, 1_700_000_000), bytes(19, &bytes(2, b"Who are you?"))),
            // An answer that only calls a tool.
            (15, reply_meta(1_700_000_001, [100, 20, 3, 5000]), bytes(20, &bytes(7, &call))),
            (132, time(1, 1_700_000_002), bytes(140, b"tool output")),
            (15, reply_meta(1_700_000_010, [200, 30, 0, 9000]), bytes(20, &[bytes(1, b"I am Zelda."), bytes(3, b"thinking")].concat())),
            // Typed, app form: only parts, each with its text in field 1.
            (14, time(1, 1_700_000_020), bytes(19, &[bytes(3, &bytes(1, b"And ")), bytes(3, &bytes(1, b"then?"))].concat())),
            // A system notice is not something the person typed.
            (101, time(1, 1_700_000_021), bytes(114, &bytes(1, b"[Notice] background tasks finished"))),
            (15, reply_meta(1_700_000_030, [300, 40, 0, 0]), bytes(20, &bytes(8, b"Then we ship."))),
        ]
    }

    fn sample_answers() -> Vec<Vec<u8>> {
        let named = |id: &[u8], shown: &[u8]| bytes(1, &[num(3, 1418), bytes(19, id), bytes(21, shown)].concat());
        vec![
            [bytes(3, b"request settings"), named(b"gemini-x-trial", b"Gemini X (Medium)")].concat(),
            named(b"gemini-x-trial", b"Gemini X (Medium)"),
            // No shown name: the model id is used.
            bytes(1, &bytes(19, b"gemini-flash-tiered")),
        ]
    }

    #[test]
    fn reads_model_tokens_and_reply_from_the_conversation_database() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("antigravity-cli");
        let db = summary_db(&dir);
        summary_row(&db, "t1", "Zelda", "antigravity-cli", Some(time(7, 1_699_999_000)));
        // The search index would give a different answer; the conversation's own database wins.
        Connection::open(&db).unwrap().execute("insert into conversations_fts values ('t1', 0, 0, ?1, ?2, '', 'from index', 'index reply')", params![b"[[0,0]]".to_vec(), b"[[1,0]]".to_vec()]).unwrap();
        transcript_db(&dir.join("conversations").join("t1.db"), &sample_steps(), &sample_answers());
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        let mut groups = GroupCache::new();
        let out = read_antigravity(&fs, &db, "", &mut groups, Some("antigravity-cli")).unwrap();
        let a = &out[0];
        assert_eq!(a.prompts, vec!["Who are you?".to_string(), "And then?".to_string()]);
        assert_eq!(a.user_messages, 2);
        assert_eq!(a.assistant_messages, 3);
        assert_eq!(a.models.get("Gemini X (Medium)"), Some(&2));
        assert_eq!(a.models.get("gemini-flash-tiered"), Some(&1));
        // Input + output + cache write; cache reads are left out.
        assert_eq!(a.tokens, Some(100 + 20 + 3 + 200 + 30 + 300 + 40));
        assert_eq!(a.tool_calls.get("run_command"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Then we ship."));
        assert_eq!(a.last_reply_at.as_deref(), Some("2023-11-14T22:13:55.000Z"));
        assert_eq!(a.started_at.as_deref(), Some("2023-11-14T21:56:40.000Z"));
        assert_eq!(a.ended_at.as_deref(), Some("2026-11-11T01:20:12.640Z"));
        // The conversation's own database is cached under its own path.
        assert!(groups.keys().any(|k| k.ends_with("t1.db")));
        assert_eq!(read_antigravity(&fs, &db, "", &mut groups, None).unwrap()[0].tokens, a.tokens);

        let turns = antigravity_turns(&fs, &db, "t1").unwrap();
        let said: Vec<(&str, &str)> = turns.iter().map(|t| (t.role.as_str(), t.text.as_str())).collect();
        assert_eq!(said, vec![("person", "Who are you?"), ("assistant", "I am Zelda."), ("person", "And then?"), ("assistant", "Then we ship.")]);
    }

    #[test]
    fn rows_listed_for_the_other_folder_are_filled_from_it() {
        let tmp = tempfile::tempdir().unwrap();
        let app = summary_db(&tmp.path().join("antigravity"));
        let cli = summary_db(&tmp.path().join("antigravity-cli"));
        // An old app conversation: indexed by the app, only listed by the command line.
        summary_row(&app, "old", "Old one", "antigravity", None);
        summary_row(&cli, "old", "Old one", "antigravity", None);
        let c = Connection::open(&app).unwrap();
        c.execute("insert into conversations_fts values ('old', -1, 1700000000000000000, '', '', 'Old one', '', '')", []).unwrap();
        c.execute(
            "insert into conversations_fts values ('old', 0, 0, ?1, ?2, '', 'first askSecond ask', ?3)",
            params![b"[[0,0],[4,9]]".to_vec(), b"[[1,0],[2,1],[5,10]]".to_vec(), "\nAnswer 1\nAnswer 2"],
        )
        .unwrap();
        // A command-line conversation: its own database is in the command line's folder, the app only lists it.
        summary_row(&app, "new", "New one", "antigravity", None);
        summary_row(&cli, "new", "New one", "antigravity-cli", None);
        transcript_db(&tmp.path().join("antigravity-cli").join("conversations").join("new.db"), &sample_steps(), &sample_answers());

        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        for db in [&app, &cli] {
            let out = read_antigravity(&fs, db, "", &mut GroupCache::new(), None).unwrap();
            let old = out.iter().find(|s| s.id == "old").unwrap();
            assert_eq!(old.prompts, vec!["first ask".to_string(), "Second ask".to_string()]);
            assert_eq!(old.last_reply.as_deref(), Some("Answer 2"));
            assert_eq!(old.last_reply_at.as_deref(), Some("2023-11-14T22:13:20.000Z"));
            // The old transcript is encrypted: no model, no usage.
            assert!(old.models.is_empty());
            assert_eq!(old.tokens, None);
            let new = out.iter().find(|s| s.id == "new").unwrap();
            assert_eq!(new.user_messages, 2);
            assert_eq!(new.tokens, Some(693));
            assert_eq!(new.last_reply.as_deref(), Some("Then we ship."));

            // The chat view gets the answers in the order they were said, from either database.
            let turns = antigravity_turns(&fs, db, "old").unwrap();
            let said: Vec<&str> = turns.iter().map(|t| t.text.as_str()).collect();
            assert_eq!(said, vec!["first ask", "Answer 1", "Second ask", "Answer 2"]);
            assert_eq!(turns[1].role, "assistant");
            assert_eq!(antigravity_turns(&fs, db, "new").unwrap().len(), 4);
        }
    }

    #[test]
    fn protobuf_reader_survives_broken_input() {
        let good = [num(1, 300), bytes(2, b"hi"), bytes(2, b"again")].concat();
        assert_eq!(pb_num(&good, 1), 300);
        assert_eq!(pb_text(&good, 2), "hi");
        assert_eq!(pb_all(&good, 2).len(), 2);
        assert_eq!(pb_num(&good, 9), 0);
        // A length that runs past the end, an endless varint, an unknown wire type.
        assert!(pb_fields(&[0x12, 0x7f, 1, 2]).is_empty());
        assert!(pb_fields(&[0xff; 12]).is_empty());
        assert!(pb_fields(&[0x0b, 1, 2]).is_empty());
        assert_eq!(pb_time(&[]), None);
        assert_eq!(typed_text(&[0x12, 0x7f]), "");
    }
}
