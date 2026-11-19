//! Cursor: the IDE (Composer / Agent / Chat) and the Cursor CLI (`cursor-agent`).
//!
//! Formats (from third-party documentation and parsers, NOT verified on real data):
//! - IDE: `<User>/globalStorage/state.vscdb`, SQLite table `cursorDiskKV(key, value)` with
//!   `composerData:<composerId>` (JSON: name, createdAt, lastUpdatedAt, modelConfig,
//!   fullConversationHeadersOnly[{bubbleId,type}], older versions: inline `conversation[]`) and
//!   `bubbleId:<composerId>:<bubbleId>` (JSON: type 1 = person, 2 = assistant, text).
//!   `<User>/workspaceStorage/<hash>/workspace.json` ({"folder": "file:///..."}) plus that folder's
//!   `state.vscdb` ItemTable key `composer.composerData` (allComposers[].composerId) say which
//!   folder a conversation belongs to.
//!   Cursor 3.12 and newer keep that list in the global `state.vscdb` instead: ItemTable key
//!   `composer.composerHeaders`, whose `allComposers[]` entries carry `composerId` and
//!   `workspaceIdentifier` ({id: the workspaceStorage folder name, uri: {scheme, fsPath, external}}).
//!   Cursor publishes no description of this; the key and field names are taken from the
//!   toolpath-cursor 0.2.0 parser (docs.rs/toolpath-cursor, src/reader.rs and src/types.rs), and a
//!   Cursor forum report confirmed by Cursor staff names the `composerHeaders` row in 3.12.17 and
//!   3.12.29 (forum.cursor.com/t/166293). It is read in addition to the older per-workspace list,
//!   which wins when both name a folder.
//! - CLI: `~/.cursor/chats/<hash>/<agentId>/store.db` with tables `meta(key,value)` (key '0' holds
//!   hex-encoded JSON: agentId, name, createdAt, lastUsedModel, latestRootBlobId) and
//!   `blobs(id,data)` (JSON messages {role,content}, or protobuf-like blobs pointing to other blobs
//!   by 32-byte ids).
//!
//! Only the chat keys named above are ever selected. The auth entries that live in the same
//! databases are never touched, and no query reads a whole table.
//! A `state.vscdb` without the `cursorDiskKV` table, or a CLI `store.db` without `blobs`, is an
//! error rather than an empty list, so the person can be told that something is not being read.
use super::common::{add_prompt, empty_session, iso, iso_from_ms, stamp_of, text_of, GroupCache, SessionCache, Turn};
use crate::model::{Session, ToolId, Turn as Live};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Cursor];

const MAX_BUBBLES: usize = 5000;

/// The IDE's `User` folder on this operating system.
fn user_dir(home: &Path) -> PathBuf {
    if cfg!(windows) {
        home.join("AppData").join("Roaming").join("Cursor").join("User")
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support").join("Cursor").join("User")
    } else {
        home.join(".config").join("Cursor").join("User")
    }
}

/// Folders this reader may open (added to the read allow-list).
pub fn roots(home: &Path) -> Vec<PathBuf> {
    let u = user_dir(home);
    vec![u.join("globalStorage"), u.join("workspaceStorage"), home.join(".cursor").join("chats")]
}

fn cell_text(v: ValueRef) -> Option<String> {
    match v {
        ValueRef::Text(b) | ValueRef::Blob(b) => Some(String::from_utf8_lossy(b).into_owned()),
        _ => None,
    }
}

fn kv_get(conn: &Connection, key: &str) -> Option<Value> {
    let text = conn
        .query_row("select value from cursorDiskKV where key = ?1", [key], |r| Ok(cell_text(r.get_ref(0)?)))
        .ok()
        .flatten()?;
    serde_json::from_str(&text).ok()
}

fn blob_bytes(conn: &Connection, id: &str) -> Option<Vec<u8>> {
    conn.query_row("select data from blobs where id = ?1", [id], |r| {
        Ok(match r.get_ref(0)? {
            ValueRef::Text(b) | ValueRef::Blob(b) => Some(b.to_vec()),
            _ => None,
        })
    })
    .ok()
    .flatten()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `file:///c%3A/Users/me/proj` to a local path. Other schemes (remote, virtual) give None.
fn folder_of_uri(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let p = percent_decode(rest);
    let bytes = p.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[2] == b':' && bytes[1].is_ascii_alphabetic() {
        let drive = (bytes[1] as char).to_ascii_uppercase();
        let tail = &p[3..];
        let sep = if cfg!(windows) { '\\' } else { '/' };
        return Some(format!("{drive}:{}", tail.replace('/', &sep.to_string())));
    }
    if p.starts_with('/') {
        Some(p)
    } else {
        None
    }
}

fn short(s: &str, n: usize) -> String {
    let t = s.trim().replace(['\r', '\n'], " ");
    if t.chars().count() <= n {
        t
    } else {
        t.chars().take(n).collect::<String>() + "..."
    }
}

fn wal_of(db: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", db.display()))
}

/// One bubble (message) of a composer: its type, and its text when stored inline.
struct Head {
    id: Option<String>,
    kind: i64,
    inline: Option<String>,
}

fn heads_of(c: &Value) -> Vec<Head> {
    let mut out = Vec::new();
    if let Some(a) = c["fullConversationHeadersOnly"].as_array().filter(|a| !a.is_empty()) {
        for h in a {
            out.push(Head { id: h["bubbleId"].as_str().map(String::from), kind: h["type"].as_i64().unwrap_or(0), inline: None });
        }
    } else if let Some(a) = c["conversation"].as_array() {
        for b in a {
            out.push(Head {
                id: b["bubbleId"].as_str().map(String::from),
                kind: b["type"].as_i64().unwrap_or(0),
                inline: b["text"].as_str().map(String::from),
            });
        }
    }
    out
}

fn bubble_text(conn: &Connection, cid: &str, h: &Head) -> String {
    if let Some(t) = &h.inline {
        return t.trim().to_string();
    }
    let Some(id) = &h.id else { return String::new() };
    kv_get(conn, &format!("bubbleId:{cid}:{id}")).and_then(|b| b["text"].as_str().map(|t| t.trim().to_string())).unwrap_or_default()
}

fn has_table(conn: &Connection, name: &str) -> bool {
    conn.query_row("select 1 from sqlite_master where type = 'table' and name = ?1", [name], |_| Ok(())).is_ok()
}

/// The folder a workspaceStorage entry was opened on.
fn workspace_folder(fs: &SafeFs, dir: &Path) -> Option<String> {
    let text = fs.read_text(&dir.join("workspace.json")).ok()?;
    serde_json::from_str::<Value>(&text).ok().and_then(|v| v["folder"].as_str().and_then(folder_of_uri))
}

/// Composer id -> folder, from the cross-workspace list of Cursor 3.12 and newer (see the top of
/// this file). `folder_of_ws` resolves a workspaceStorage folder name. Only this one key is selected.
fn header_folders(conn: &Connection, folder_of_ws: &dyn Fn(&str) -> Option<String>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let value = conn
        .query_row("select value from ItemTable where key = 'composer.composerHeaders'", [], |r| Ok(cell_text(r.get_ref(0)?)))
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let Some(v) = value else { return out };
    let mut by_ws: HashMap<String, Option<String>> = HashMap::new();
    for h in v["allComposers"].as_array().into_iter().flatten() {
        let Some(id) = h["composerId"].as_str() else { continue };
        let w = &h["workspaceIdentifier"];
        let uri = &w["uri"];
        let safe = |i: &&str| !i.is_empty() && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let folder = uri["external"]
            .as_str()
            .and_then(folder_of_uri)
            .or_else(|| w["id"].as_str().filter(safe).and_then(|i| by_ws.entry(i.to_string()).or_insert_with(|| folder_of_ws(i)).clone()))
            .or_else(|| uri["fsPath"].as_str().filter(|p| !p.is_empty() && uri["scheme"].as_str() == Some("file")).map(String::from));
        if let Some(f) = folder {
            out.insert(id.to_string(), f);
        }
    }
    out
}

fn read_global(conn: &Connection, db: &Path, home: &str, folders: &HashMap<String, String>) -> Vec<Session> {
    let keys: Vec<String> = (|| -> rusqlite::Result<Vec<String>> {
        let mut st = conn.prepare("select key from cursorDiskKV where key like 'composerData:%'")?;
        let it = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(it.flatten().collect())
    })()
    .unwrap_or_default();
    let mut out = Vec::new();
    for key in keys {
        let cid = key["composerData:".len()..].to_string();
        let Some(c) = kv_get(conn, &key) else { continue };
        let heads = heads_of(&c);
        let mut s = empty_session(&cid, ToolId::Cursor, db);
        s.origin = Some("cursor-ide".into());
        s.turn = Some(Live::Done);
        if let Some(f) = folders.get(&cid) {
            s.cwd = Some(f.clone());
            s.workspace_roots = vec![f.clone()];
        }
        for h in heads.iter().filter(|h| h.kind == 1).take(MAX_BUBBLES) {
            let t = bubble_text(conn, &cid, h);
            if !t.is_empty() {
                add_prompt(&mut s, &t, home);
            }
        }
        s.assistant_messages = heads.iter().filter(|h| h.kind == 2).count() as u32;
        for h in heads.iter().rev().filter(|h| h.kind == 2).take(20) {
            let t = bubble_text(conn, &cid, h);
            if !t.is_empty() {
                s.last_reply = Some(t.chars().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect());
                break;
            }
        }
        if s.user_messages == 0 && s.assistant_messages == 0 {
            continue;
        }
        let name = c["name"].as_str().map(str::trim).filter(|n| !n.is_empty());
        s.title = name.map(String::from).or_else(|| s.prompts.first().map(|p| short(p, 80)));
        s.started_at = iso(&c["createdAt"]);
        s.ended_at = iso(&c["lastUpdatedAt"]).or_else(|| s.started_at.clone());
        s.modified_at = s.ended_at.clone();
        let model = c["modelConfig"]["modelName"].as_str().filter(|m| !m.is_empty());
        if let Some(m) = model {
            s.models.insert(m.to_string(), 1);
        }
        out.push(s);
    }
    out
}

/// Pseudo-sessions (id and folder only) for the conversations of one workspace database.
fn read_workspace(fs: &SafeFs, dir: &Path, db: &Path) -> Vec<Session> {
    let Some(folder) = workspace_folder(fs, dir) else { return vec![] };
    let Ok(conn) = fs.open_db(db) else { return vec![] };
    let value = conn
        .query_row("select value from ItemTable where key = 'composer.composerData'", [], |r| Ok(cell_text(r.get_ref(0)?)))
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let Some(v) = value else { return vec![] };
    v["allComposers"]
        .as_array()
        .map(|a| a.iter().filter_map(|c| c["composerId"].as_str()).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|id| {
            let mut s = empty_session(id, ToolId::Cursor, db);
            s.cwd = Some(folder.clone());
            s.workspace_roots = vec![folder.clone()];
            s
        })
        .collect()
}

/// The sessions of one database, read again only when it changed. A failed read is not cached.
fn cached(fs: &SafeFs, groups: &mut GroupCache, db: &Path, extra: &[&Path], make: impl FnOnce() -> Result<Vec<Session>>) -> Result<Vec<Session>> {
    let wal = wal_of(db);
    let mut files: Vec<&Path> = vec![db, wal.as_path()];
    files.extend_from_slice(extra);
    let stamp = stamp_of(fs, &files);
    let key = db.to_string_lossy().into_owned();
    if let (Some(st), Some((c, s))) = (&stamp, groups.get(&key)) {
        if c == st {
            return Ok(s.clone());
        }
    }
    let s = make()?;
    if let Some(st) = stamp {
        groups.insert(key, (st, s.clone()));
    }
    Ok(s)
}

// ---- CLI -------------------------------------------------------------------------------------

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 || s.is_empty() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn cli_meta(conn: &Connection) -> Option<Value> {
    let raw = conn.query_row("select value from meta where key = '0'", [], |r| Ok(cell_text(r.get_ref(0)?))).ok().flatten()?;
    let json = match unhex(&raw) {
        Some(b) => String::from_utf8_lossy(&b).into_owned(),
        None => raw,
    };
    serde_json::from_str(&json).ok()
}

fn collect_json(v: &Value, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(o) => {
            let role = o.get("role").and_then(|r| r.as_str());
            if let (Some(role @ ("user" | "assistant")), Some(c)) = (role, o.get("content")) {
                if v["providerOptions"]["cursor"]["isSummary"].as_bool() != Some(true) {
                    let text = text_of(c, &["text"]).trim().to_string();
                    if !text.is_empty() {
                        out.push((if role == "user" { "person" } else { "assistant" }.into(), text));
                    }
                }
                return;
            }
            for x in o.values() {
                collect_json(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_json(x, out)),
        _ => {}
    }
}

fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..70).step_by(7) {
        let byte = *b.get(*i)?;
        *i += 1;
        v |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

fn walk_blob(conn: &Connection, bytes: &[u8], depth: u32, seen: &mut HashSet<String>, out: &mut Vec<(String, String)>) {
    if depth > 8 {
        return;
    }
    if let Ok(v) = serde_json::from_slice::<Value>(bytes) {
        if v.is_object() || v.is_array() {
            collect_json(&v, out);
            return;
        }
    }
    let mut i = 0;
    while i < bytes.len() {
        let Some(key) = varint(bytes, &mut i) else { return };
        match key & 7 {
            0 => {
                if varint(bytes, &mut i).is_none() {
                    return;
                }
            }
            1 => i += 8,
            5 => i += 4,
            2 => {
                let Some(len) = varint(bytes, &mut i) else { return };
                let len = len as usize;
                let Some(end) = i.checked_add(len).filter(|e| *e <= bytes.len()) else { return };
                let payload = &bytes[i..end];
                i = end;
                if len == 32 {
                    let id: String = payload.iter().map(|b| format!("{b:02x}")).collect();
                    if seen.insert(id.clone()) {
                        if let Some(child) = blob_bytes(conn, &id) {
                            walk_blob(conn, &child, depth + 1, seen, out);
                        }
                    }
                } else if !payload.is_empty() {
                    walk_blob(conn, payload, depth + 1, seen, out);
                }
            }
            _ => return,
        }
    }
}

/// The conversation of one CLI store, oldest first: ("person" | "assistant", text).
fn cli_messages(conn: &Connection, meta: Option<&Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let root = meta.and_then(|m| m["latestRootBlobId"].as_str());
    if let Some(root) = root {
        if let Some(b) = blob_bytes(conn, root) {
            seen.insert(root.to_string());
            walk_blob(conn, &b, 0, &mut seen, &mut out);
        }
    }
    if out.is_empty() {
        // No usable root: fall back to every JSON message blob, in storage order.
        let ids: Vec<String> = (|| -> rusqlite::Result<Vec<String>> {
            let mut st = conn.prepare("select id from blobs order by rowid")?;
            let it = st.query_map([], |r| r.get::<_, String>(0))?;
            Ok(it.flatten().collect())
        })()
        .unwrap_or_default();
        for id in ids {
            if let Some(b) = blob_bytes(conn, &id) {
                if let Ok(v) = serde_json::from_slice::<Value>(&b) {
                    collect_json(&v, &mut out);
                }
            }
        }
    }
    out
}

/// The typed request inside the CLI's wrapper; the app's own context blocks are not prompts.
fn typed(text: &str) -> Option<String> {
    if let Some(a) = text.find("<user_query>") {
        let rest = &text[a + "<user_query>".len()..];
        let inner = rest.split("</user_query>").next().unwrap_or(rest).trim();
        return if inner.is_empty() { None } else { Some(inner.to_string()) };
    }
    if text.trim_start().starts_with('<') {
        return None;
    }
    Some(text.trim().to_string())
}

fn workspace_hint(text: &str) -> Option<String> {
    let i = text.find("Workspace Path:")?;
    let line = text[i + "Workspace Path:".len()..].lines().next()?.trim();
    if line.is_empty() {
        None
    } else {
        Some(line.to_string())
    }
}

fn read_cli(conn: &Connection, db: &Path, home: &str) -> Option<Session> {
    let meta = cli_meta(conn);
    let msgs = cli_messages(conn, meta.as_ref());
    let id = meta
        .as_ref()
        .and_then(|m| m["agentId"].as_str().map(String::from))
        .or_else(|| db.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()))?;
    let mut s = empty_session(&id, ToolId::Cursor, db);
    s.origin = Some("cli".into());
    s.turn = Some(Live::Done);
    for (role, text) in &msgs {
        if role == "person" {
            if s.cwd.is_none() {
                if let Some(w) = workspace_hint(text) {
                    s.cwd = Some(w.clone());
                    s.workspace_roots = vec![w];
                }
            }
            if let Some(t) = typed(text) {
                add_prompt(&mut s, &t, home);
            }
        } else {
            s.assistant_messages += 1;
            s.last_reply = Some(text.chars().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect());
        }
    }
    if s.user_messages == 0 && s.assistant_messages == 0 {
        return None;
    }
    if let Some(m) = &meta {
        s.title = m["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(String::from);
        s.started_at = iso(&m["createdAt"]);
        if let Some(model) = m["lastUsedModel"].as_str().filter(|x| !x.is_empty()) {
            s.models.insert(model.to_string(), 1);
        }
    }
    if s.title.is_none() {
        s.title = s.prompts.first().map(|p| short(p, 80));
    }
    Some(s)
}

/// Every conversation of these tools on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, _files: &mut SessionCache, groups: &mut GroupCache) -> Result<Vec<Session>> {
    let user = user_dir(home_dir);
    let mut sessions: Vec<Session> = Vec::new();
    let mut failed: Option<anyhow::Error> = None;

    // Which folder each IDE conversation belongs to.
    let mut folders: HashMap<String, Session> = HashMap::new();
    let ws_root = user.join("workspaceStorage");
    for db in fs.list_files(&ws_root, true, Some(&|n: &str| n == "state.vscdb")) {
        let Some(dir) = db.parent().map(Path::to_path_buf) else { continue };
        let wj = dir.join("workspace.json");
        let found = cached(fs, groups, &db, &[wj.as_path()], || Ok(read_workspace(fs, &dir, &db)));
        for f in found.unwrap_or_default() {
            folders.entry(f.id.clone()).or_insert(f);
        }
    }

    let global = user.join("globalStorage").join("state.vscdb");
    if fs.exists(&global) {
        let ide = cached(fs, groups, &global, &[], || {
            let conn = fs.open_db(&global)?;
            if !has_table(&conn, "cursorDiskKV") {
                anyhow::bail!("Cursor's state.vscdb has no cursorDiskKV table, the only place Crewroom knows to look for its conversations");
            }
            let from_headers = header_folders(&conn, &|id| workspace_folder(fs, &ws_root.join(id)));
            Ok(read_global(&conn, &global, home, &from_headers))
        });
        match ide {
            Ok(list) => {
                for mut s in list {
                    // The per-workspace list, where there is one, wins over the newer global one.
                    if let Some(f) = folders.get(&s.id) {
                        s.cwd = f.cwd.clone();
                        s.workspace_roots = f.workspace_roots.clone();
                    }
                    sessions.push(s);
                }
            }
            Err(e) => failed = Some(e),
        }
    }

    let chats = home_dir.join(".cursor").join("chats");
    for db in fs.list_files(&chats, true, Some(&|n: &str| n == "store.db")) {
        let one = cached(fs, groups, &db, &[], || {
            let conn = fs.open_db(&db)?;
            if !has_table(&conn, "blobs") {
                anyhow::bail!("a Cursor CLI store.db has no blobs table, the only place Crewroom knows to look for its messages");
            }
            let mut s: Vec<Session> = read_cli(&conn, &db, home).into_iter().collect();
            if let Some(x) = s.first_mut() {
                x.modified_at = fs.stat(&db).ok().and_then(|(m, _)| iso_from_ms(m));
                x.ended_at = x.modified_at.clone();
            }
            Ok(s)
        });
        match one {
            Ok(list) => sessions.extend(list),
            Err(e) => failed = failed.or(Some(e)),
        }
    }
    // A store that could not be read is said, not passed over: otherwise the tool just looks unused.
    if let (true, Some(e)) = (sessions.is_empty(), failed) {
        return Err(e);
    }
    Ok(sessions)
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    let db = Path::new(&s.source_file);
    let conn = fs.open_db(db)?;
    if s.origin.as_deref() == Some("cli") {
        let meta = cli_meta(&conn);
        return Ok(cli_messages(&conn, meta.as_ref())
            .into_iter()
            .filter_map(|(role, text)| {
                let text = if role == "person" { typed(&text)? } else { text };
                Some(Turn { role, text })
            })
            .collect());
    }
    let Some(c) = kv_get(&conn, &format!("composerData:{}", s.id)) else { return Ok(vec![]) };
    Ok(heads_of(&c)
        .iter()
        .take(MAX_BUBBLES)
        .filter(|h| h.kind == 1 || h.kind == 2)
        .filter_map(|h| {
            let text = bubble_text(&conn, &s.id, h);
            (!text.is_empty()).then(|| Turn { role: if h.kind == 1 { "person".into() } else { "assistant".into() }, text })
        })
        .collect())
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
/// Only CLI chats can be resumed (`cursor-agent --resume <id>`); IDE chats share the id shape,
/// so a launcher that offers this for an IDE chat will fail inside cursor-agent.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if tool != ToolId::Cursor || id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    Some(format!("cursor-agent --resume {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn kv_db(path: &Path) -> Connection {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let c = Connection::open(path).unwrap();
        c.execute_batch("create table cursorDiskKV (key text primary key, value blob); create table ItemTable (key text unique, value blob);").unwrap();
        c
    }

    fn put(c: &Connection, k: &str, v: &str) {
        c.execute("insert into cursorDiskKV values (?1, ?2)", params![k, v]).unwrap();
    }

    fn setup(tmp: &Path) -> SafeFs {
        SafeFs::new(roots(tmp))
    }

    fn global_fixture(home: &Path) -> PathBuf {
        let db = user_dir(home).join("globalStorage").join("state.vscdb");
        let c = kv_db(&db);
        c.execute("insert into ItemTable values ('cursorAuth/accessToken','SECRET')", []).unwrap();
        put(
            &c,
            "composerData:c1",
            r#"{"composerId":"c1","name":"Fix login","createdAt":1700000000000,"lastUpdatedAt":1700000500000,"modelConfig":{"modelName":"claude-4-sonnet"},
               "fullConversationHeadersOnly":[{"bubbleId":"b1","type":1},{"bubbleId":"b2","type":2},{"bubbleId":"b3","type":2},{"bubbleId":"b4","type":1}]}"#,
        );
        put(&c, "bubbleId:c1:b1", r#"{"type":1,"text":"Fix the login bug"}"#);
        put(&c, "bubbleId:c1:b2", r#"{"type":2,"text":"Looking at it."}"#);
        put(&c, "bubbleId:c1:b3", r#"{"type":2,"text":""}"#);
        put(&c, "bubbleId:c1:b4", r#"{"type":1,"text":"Thanks"}"#);
        put(&c, "composerData:c2", r#"{"composerId":"c2","createdAt":1700000000000,"conversation":[{"type":1,"text":"Old style chat"},{"type":2,"text":"ok"}]}"#);
        put(&c, "composerData:empty", r#"{"composerId":"empty","fullConversationHeadersOnly":[]}"#);
        put(&c, "composerData:bad", "not json");
        db
    }

    #[test]
    fn reads_ide_composers_and_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        global_fixture(home);
        let ws = user_dir(home).join("workspaceStorage").join("abc");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("workspace.json"), r#"{"folder":"file:///d%3A/My%20Proj/app"}"#).unwrap();
        let c = kv_db(&ws.join("state.vscdb"));
        c.execute("insert into ItemTable values ('composer.composerData', ?1)", [r#"{"allComposers":[{"composerId":"c1"}]}"#]).unwrap();
        drop(c);
        let fs = setup(home);
        let mut groups = GroupCache::new();
        let mut files = SessionCache::new();
        let mut s = read(&fs, home, "", &mut files, &mut groups).unwrap();
        s.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(s.len(), 2);
        let a = &s[0];
        assert_eq!(a.id, "c1");
        assert_eq!(a.tool, ToolId::Cursor);
        assert_eq!(a.origin.as_deref(), Some("cursor-ide"));
        assert_eq!(a.title.as_deref(), Some("Fix login"));
        assert_eq!(a.user_messages, 2);
        assert_eq!(a.assistant_messages, 2);
        assert_eq!(a.prompts, vec!["Fix the login bug".to_string(), "Thanks".to_string()]);
        assert_eq!(a.last_reply.as_deref(), Some("Looking at it."));
        assert_eq!(a.models.get("claude-4-sonnet"), Some(&1));
        assert_eq!(a.started_at.as_deref(), Some("2023-11-14T22:13:20.000Z"));
        assert!(a.cwd.as_deref().unwrap().contains("My Proj"));
        let b = &s[1];
        assert_eq!(b.title.as_deref(), Some("Old style chat"));
        assert_eq!(b.cwd, None);
        // second scan comes from the cache
        assert_eq!(read(&fs, home, "", &mut files, &mut groups).unwrap().len(), 2);
        // the credential row was never opened by a query: nothing here reads ItemTable of the global db
        let t = turns(&fs, a).unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(t[0], Turn { role: "person".into(), text: "Fix the login bug".into() });
        assert_eq!(t[1].role, "assistant");
    }

    #[test]
    fn missing_or_corrupt_databases_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let fs = setup(home);
        let mut g = GroupCache::new();
        let mut f = SessionCache::new();
        assert!(read(&fs, home, "", &mut f, &mut g).unwrap().is_empty());
        let bad = user_dir(home).join("globalStorage").join("state.vscdb");
        std::fs::create_dir_all(bad.parent().unwrap()).unwrap();
        std::fs::write(&bad, b"this is not sqlite at all, just bytes").unwrap();
        let cli = home.join(".cursor").join("chats").join("h").join("id1").join("store.db");
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        make_cli(&cli);
        let s = read(&fs, home, "", &mut f, &mut g).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].origin.as_deref(), Some("cli"));
    }

    #[test]
    fn folder_from_the_global_composer_headers() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let db = global_fixture(home);
        let ws = user_dir(home).join("workspaceStorage");
        // c1 is also in an older per-workspace list, which must win over the header.
        std::fs::create_dir_all(ws.join("abc")).unwrap();
        std::fs::write(ws.join("abc").join("workspace.json"), r#"{"folder":"file:///d%3A/My%20Proj/app"}"#).unwrap();
        let c = kv_db(&ws.join("abc").join("state.vscdb"));
        c.execute("insert into ItemTable values ('composer.composerData', ?1)", [r#"{"allComposers":[{"composerId":"c1"}]}"#]).unwrap();
        drop(c);
        // c2 is only in the global headers, by workspace id; that workspace has no list of its own.
        std::fs::create_dir_all(ws.join("9f8e7d6c5b4a")).unwrap();
        std::fs::write(ws.join("9f8e7d6c5b4a").join("workspace.json"), r#"{"folder":"file:///d%3A/New/site"}"#).unwrap();
        // Header shape as in toolpath-cursor 0.2.0 (src/reader.rs and src/types.rs tests).
        let headers = r#"{"allComposers":[
            {"type":"head","composerId":"c1","name":"Fix login","createdAt":1000,"lastUpdatedAt":2000,"unifiedMode":"agent","workspaceIdentifier":{"id":"zzz","uri":{"$mid":1,"fsPath":"/elsewhere","external":"file:///elsewhere","path":"/elsewhere","scheme":"file"}}},
            {"type":"head","composerId":"c2","isArchived":true,"workspaceIdentifier":{"id":"9f8e7d6c5b4a","uri":{}}},
            {"type":"head","composerId":"gone","workspaceIdentifier":{"id":"../../secret"}},
            {"type":"head","composerId":"empty-window","workspaceIdentifier":{"id":"1780325463952","uri":{}}}
        ]}"#;
        let c = Connection::open(&db).unwrap();
        c.execute("insert into ItemTable values ('composer.composerHeaders', ?1)", [headers]).unwrap();
        let direct = header_folders(&c, &|_| None);
        assert_eq!(direct.get("c1").map(String::as_str), Some("/elsewhere"));
        assert_eq!(direct.len(), 1);
        drop(c);
        let fs = setup(home);
        let mut s = read(&fs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        s.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(s.len(), 2);
        assert!(s[0].cwd.as_deref().unwrap().contains("My Proj"));
        assert!(s[1].cwd.as_deref().unwrap().contains("site"), "{:?}", s[1].cwd);
        assert_eq!(s[1].workspace_roots.len(), 1);
        // Nothing but the databases and the workspace.json files was opened.
        assert!(fs.opened().iter().all(|p| p.ends_with("state.vscdb") || p.ends_with("workspace.json")));
    }

    #[test]
    fn says_so_when_a_store_has_no_table_it_knows() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let db = user_dir(home).join("globalStorage").join("state.vscdb");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        Connection::open(&db).unwrap().execute_batch("create table ItemTable (key text unique, value blob); create table chatStore (key text, value blob);").unwrap();
        let fs = setup(home);
        let (mut f, mut g) = (SessionCache::new(), GroupCache::new());
        assert!(read(&fs, home, "", &mut f, &mut g).is_err());
        // Asked again, it still says so: a failed read is not remembered as "no conversations".
        assert!(read(&fs, home, "", &mut f, &mut g).is_err());
        std::fs::remove_file(&db).unwrap();
        let cli = home.join(".cursor").join("chats").join("h").join("id9").join("store.db");
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        Connection::open(&cli).unwrap().execute_batch("create table meta (key text primary key, value text); create table messages (id text);").unwrap();
        assert!(read(&fs, home, "", &mut f, &mut g).is_err());
        // An empty but known store is simply empty.
        std::fs::remove_file(&cli).unwrap();
        drop(kv_db(&db));
        assert!(read(&fs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap().is_empty());
    }

    fn make_cli(db: &Path) {
        let c = Connection::open(db).unwrap();
        c.execute_batch("create table meta (key text primary key, value text); create table blobs (id text primary key, data blob);").unwrap();
        let meta = r#"{"agentId":"id1","latestRootBlobId":"aa","name":"CLI chat","createdAt":1700000000000,"lastUsedModel":"gpt-5"}"#;
        let hex: String = meta.bytes().map(|b| format!("{b:02x}")).collect();
        c.execute("insert into meta values ('0', ?1)", [hex]).unwrap();
        // root blob (protobuf-like): field 1, len 32, pointing at the child blob id
        let child = "ab".repeat(32);
        let mut root = vec![0x0a, 32];
        root.extend(std::iter::repeat(0xab).take(32));
        // a second reference to a JSON blob (user first)
        let child2 = "cd".repeat(32);
        let mut root_all = vec![0x0a, 32];
        root_all.extend(std::iter::repeat(0xcd).take(32));
        root_all.extend(root);
        c.execute("insert into blobs values ('aa', ?1)", [root_all]).unwrap();
        c.execute(
            "insert into blobs values (?1, ?2)",
            params![child2, br#"{"role":"user","content":[{"type":"text","text":"<user_info>Workspace Path: D:\\proj\n</user_info>"},{"type":"text","text":"<user_query>Add tests</user_query>"}]}"#.to_vec()],
        )
        .unwrap();
        c.execute("insert into blobs values (?1, ?2)", params![child, br#"{"role":"assistant","content":"Done, tests added."}"#.to_vec()]).unwrap();
    }

    #[test]
    fn reads_cli_store_and_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let db = home.join(".cursor").join("chats").join("hash").join("id1").join("store.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        make_cli(&db);
        let fs = setup(home);
        let s = read(&fs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert_eq!(s.len(), 1);
        let x = &s[0];
        assert_eq!(x.id, "id1");
        assert_eq!(x.title.as_deref(), Some("CLI chat"));
        assert_eq!(x.prompts, vec!["Add tests".to_string()]);
        assert_eq!(x.assistant_messages, 1);
        assert_eq!(x.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(x.models.get("gpt-5"), Some(&1));
        let t = turns(&fs, x).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0], Turn { role: "person".into(), text: "Add tests".into() });
        assert_eq!(t[1].text, "Done, tests added.");
    }

    #[test]
    fn resume_and_paths() {
        assert_eq!(resume(ToolId::Cursor, "abc-123").as_deref(), Some("cursor-agent --resume abc-123"));
        assert_eq!(resume(ToolId::Cursor, "x; rm -rf"), None);
        assert_eq!(resume(ToolId::Zcode, "abc"), None);
        assert_eq!(roots(Path::new("/h")).len(), 3);
        assert_eq!(folder_of_uri("file:///c%3A/a/b").as_deref().map(|p| p.starts_with("C:")), Some(true));
        assert_eq!(folder_of_uri("vscode-remote://x/y"), None);
    }
}
