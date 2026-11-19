//! xAI Grok Build (command `grok`, https://x.ai/cli, open source at github.com/xai-org/grok-build).
//!
//! Storage, taken from the official docs (docs.x.ai/build/features/sessions and the repo's
//! `xai-grok-pager/docs/user-guide/17-sessions.md`) and the open-source code (`xai-grok-config`
//! paths.rs, `xai-grok-shell` session/persistence.rs and session/storage):
//!
//! ```text
//! $GROK_HOME (default ~/.grok) / sessions / <url-encoded cwd> / <session id (UUIDv7)> /
//!     summary.json   one JSON object: info.{id,cwd}, session_summary, generated_title,
//!                    created_at, updated_at, last_active_at, num_messages, current_model_id,
//!                    session_kind, parent_session_id, hidden, ...
//!     updates.jsonl  one line per event: {"timestamp":<unix s>,"method":"session/update",
//!                    "params":{"sessionId":..,"update":{"sessionUpdate":"user_message_chunk"
//!                    | "agent_message_chunk" | "tool_call" | "tool_call_update" | ...}}}
//! ```
//!
//! Only `sessions/` is opened; `$GROK_HOME` itself also holds login and config files, which are
//! never read. The cwd folder name is URL-encoded (a `.cwd` file replaces it for very long paths).
//! Resume is `grok --resume <session-id>` (matched against sessions of the current folder).
//!
//! Verified against documentation and source only (Grok Build is not installed here), never
//! against a real session file. Assumptions: message text sits in `update.content.text` (ACP
//! content block); the tool-call `kind` is a stable label to count; the log has no end-of-turn
//! marker, so "running" is guessed from a trailing unfinished tool call or prompt in a file that
//! changed in the last two minutes. No usage-limit record is documented, so `limit` stays empty.
use super::common::*;
use crate::model::{Session, SessionKind, ToolId, Turn as TurnState};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Grok];

/// A turn counts as in progress only while its file changed within this many milliseconds.
const RECENT_MS: f64 = 120_000.0;

/// `$GROK_HOME` when set, else `~/.grok`.
fn base(home: &Path) -> PathBuf {
    match std::env::var_os("GROK_HOME") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home.join(".grok"),
    }
}

/// Folders this reader may open (added to the read allow-list). Only the sessions folder.
pub fn roots(home: &Path) -> Vec<PathBuf> {
    vec![base(home).join("sessions")]
}

fn name_of(p: Option<&Path>) -> String {
    p.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && s.is_char_boundary(i + 1) && s.is_char_boundary(i + 3) {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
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

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

/// The `update` object of one log line (also accepts the older line without the envelope).
fn update_of(j: &Value) -> &Value {
    if j["params"].is_object() {
        &j["params"]["update"]
    } else {
        &j["update"]
    }
}

fn chunk_text(u: &Value) -> String {
    let c = &u["content"];
    if let Some(s) = c["text"].as_str() {
        return s.to_string();
    }
    text_of(c, &["text"])
}

/// Every conversation of this tool on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, _groups: &mut GroupCache) -> Result<Vec<Session>> {
    let root = base(home_dir).join("sessions");
    let mut out = Vec::new();
    for file in fs.list_files(&root, true, Some(&|n: &str| n == "updates.jsonl")) {
        let mut s = read_cached(fs, &file, files, || read_session(fs, &file, home))?;
        if s.user_messages == 0 && s.assistant_messages == 0 {
            continue;
        }
        // "Running" is only believed while the file is still changing.
        if s.turn == Some(TurnState::Running) {
            let now = chrono::Utc::now().timestamp_millis() as f64;
            let fresh = fs.stat(&file).map(|(m, _)| now - m <= RECENT_MS).unwrap_or(false);
            if !fresh {
                s.turn = Some(TurnState::Done);
            }
        }
        out.push(s);
    }
    Ok(out)
}

fn read_session(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let dir = file.parent().unwrap_or(file);
    let mut s = empty_session(&name_of(Some(dir)), ToolId::Grok, file);
    s.origin = Some("cli".into());
    let mut hidden = false;
    match fs.read_text(&dir.join("summary.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        Some(sum) => {
            if let Some(id) = str_of(&sum["info"]["id"]) {
                s.id = id.to_string();
            }
            s.cwd = str_of(&sum["info"]["cwd"]).map(String::from);
            s.title = str_of(&sum["generated_title"]).or_else(|| str_of(&sum["session_summary"])).map(|t| t.chars().take(120).collect());
            track_time(&mut s, iso(&sum["created_at"]).as_deref());
            track_time(&mut s, iso(&sum["updated_at"]).as_deref());
            track_time(&mut s, iso(&sum["last_active_at"]).as_deref());
            bump(&mut s.models, str_of(&sum["current_model_id"]));
            s.parent_id = str_of(&sum["parent_session_id"]).map(String::from);
            if str_of(&sum["session_kind"]).map_or(false, |k| k.starts_with("subagent")) {
                s.kind = SessionKind::Subagent;
            }
            hidden = sum["hidden"].as_bool() == Some(true);
        }
        None => s.warnings.push("summary.json missing or unreadable".into()),
    }
    if s.cwd.is_none() {
        let group = dir.parent();
        s.cwd = fs
            .read_text(&group.map(|g| g.join(".cwd")).unwrap_or_default())
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .or_else(|| {
                let d = percent_decode(&name_of(group));
                (d.starts_with('/') || d.chars().nth(1) == Some(':')).then_some(d)
            });
    }
    if hidden && s.kind == SessionKind::Main {
        s.kind = SessionKind::Internal;
    }

    let mut user = String::new();
    let mut reply = String::new();
    let mut last = "";
    let mut open_tools = 0i64;
    let mut reply_at: Option<String> = None;
    for line in fs.lines(file)? {
        if !["user_message_chunk", "agent_message_chunk", "tool_call"].iter().any(|t| line.contains(t)) {
            continue;
        }
        let Some(j) = parse_line(&line) else { continue };
        let u = update_of(&j);
        let kind = u["sessionUpdate"].as_str().unwrap_or("");
        let at = iso(&j["timestamp"]);
        if !matches!(kind, "user_message_chunk" | "agent_message_chunk" | "tool_call" | "tool_call_update") {
            continue;
        }
        track_time(&mut s, at.as_deref());
        // Chunks of one message arrive in pieces; close the open message when the kind changes.
        if kind != "user_message_chunk" && !user.is_empty() {
            let t = std::mem::take(&mut user);
            if !t.trim().is_empty() {
                add_prompt(&mut s, t.trim(), home);
            }
        }
        if kind != "agent_message_chunk" && !reply.is_empty() {
            s.assistant_messages += 1;
            s.last_reply = Some(tail(&reply, 500));
            s.last_reply_at = reply_at.clone();
            reply.clear();
        }
        match kind {
            "user_message_chunk" => user.push_str(&chunk_text(u)),
            "agent_message_chunk" => {
                reply.push_str(&chunk_text(u));
                reply_at = at;
            }
            "tool_call" => {
                bump(&mut s.tool_calls, str_of(&u["kind"]).or_else(|| str_of(&u["title"])));
                open_tools += 1;
            }
            _ => {
                if matches!(u["status"].as_str(), Some("completed") | Some("failed")) {
                    open_tools = (open_tools - 1).max(0);
                }
            }
        }
        last = match kind {
            "user_message_chunk" => "user",
            "agent_message_chunk" => "agent",
            _ => "tool",
        };
    }
    if !user.is_empty() && !user.trim().is_empty() {
        add_prompt(&mut s, user.trim(), home);
    }
    if !reply.is_empty() {
        s.assistant_messages += 1;
        s.last_reply = Some(tail(&reply, 500));
        s.last_reply_at = reply_at;
    }
    s.turn = Some(if last == "user" || (last == "tool" && open_tools > 0) { TurnState::Running } else { TurnState::Done });
    if s.title.is_none() {
        s.title = s.prompts.first().map(|p| p.chars().take(80).collect());
    }
    if let Some(c) = &s.cwd {
        s.workspace_roots = vec![c.clone()];
    }
    Ok(s)
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    let mut out: Vec<Turn> = Vec::new();
    let mut cur = String::new();
    let mut role = "";
    fn flush(out: &mut Vec<Turn>, role: &str, cur: &mut String) {
        if !role.is_empty() && !cur.trim().is_empty() {
            out.push(Turn { role: role.into(), text: cur.trim().to_string() });
        }
        cur.clear();
    }
    for line in fs.lines(Path::new(&s.source_file))? {
        if !line.contains("_message_chunk") {
            continue;
        }
        let Some(j) = parse_line(&line) else { continue };
        let u = update_of(&j);
        let r = match u["sessionUpdate"].as_str() {
            Some("user_message_chunk") => "person",
            Some("agent_message_chunk") => "assistant",
            _ => continue,
        };
        if r != role {
            flush(&mut out, role, &mut cur);
            role = r;
        }
        cur.push_str(&chunk_text(u));
    }
    flush(&mut out, role, &mut cur);
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if tool != ToolId::Grok || id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return None;
    }
    Some(format!("grok --resume {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn ev(ts: u64, update: &str) -> String {
        format!(r#"{{"timestamp":{ts},"method":"session/update","params":{{"sessionId":"x","update":{update}}}}}"#)
    }

    #[test]
    fn reads_sessions_and_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join(".grok").join("sessions");
        let dir = sessions.join("D%3A%5Cproj").join("0190aaaa-0000-7000-8000-000000000001");
        write(
            &dir.join("summary.json"),
            r#"{"info":{"id":"0190aaaa-0000-7000-8000-000000000001","cwd":"D:\\proj"},"session_summary":"old","generated_title":"Fix bug","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:05:00Z","num_messages":6,"current_model_id":"grok-build-1"}"#,
        );
        let lines = [
            ev(1767225600, r#"{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Fix "}}"#),
            ev(1767225601, r#"{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"the bug"}}"#),
            ev(1767225602, r#"{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Read a.rs","kind":"read","status":"pending"}"#),
            ev(1767225603, r#"{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed"}"#),
            ev(1767225604, r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Fixed "}}"#),
            ev(1767225605, r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"it."}}"#),
            "torn line {".to_string(),
        ]
        .join("\n");
        write(&dir.join("updates.jsonl"), &lines);
        // A tool call that never finished, in a folder named only by its encoded path.
        let open = sessions.join("%2Fhome%2Fme%2Fapp").join("0190aaaa-0000-7000-8000-000000000002");
        write(&open.join("updates.jsonl"), &[ev(1767225600, r#"{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Run it"}}"#), ev(1767225601, r#"{"sessionUpdate":"tool_call","kind":"execute","status":"in_progress"}"#)].join("\n"));
        // Nothing said: skipped.
        write(&sessions.join("e").join("empty-1").join("updates.jsonl"), "");

        let sfs = SafeFs::new(roots(tmp.path()));
        let mut cache = SessionCache::new();
        let mut groups = GroupCache::new();
        let out = read(&sfs, tmp.path(), "", &mut cache, &mut groups).unwrap();
        assert_eq!(out.len(), 2);
        let a = out.iter().find(|s| s.id.ends_with("0001")).unwrap();
        assert_eq!(a.tool, ToolId::Grok);
        assert_eq!(a.origin.as_deref(), Some("cli"));
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(a.title.as_deref(), Some("Fix bug"));
        assert_eq!(a.prompts, vec!["Fix the bug".to_string()]);
        assert_eq!(a.user_messages, 1);
        assert_eq!(a.assistant_messages, 1);
        assert_eq!(a.models.get("grok-build-1"), Some(&1));
        assert_eq!(a.tool_calls.get("read"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Fixed it."));
        assert_eq!(a.turn, Some(TurnState::Done));
        assert_eq!(a.started_at.as_deref(), Some("2026-01-01T00:00:00.000Z"));
        let b = out.iter().find(|s| s.id.ends_with("0002")).unwrap();
        assert_eq!(b.cwd.as_deref(), Some("/home/me/app"));
        assert_eq!(b.warnings.len(), 1);
        assert_eq!(b.title.as_deref(), Some("Run it"));
        // Just written with an unfinished call: running.
        assert_eq!(b.turn, Some(TurnState::Running));
        // The same file long ago: not running any more.
        let f = fs::OpenOptions::new().write(true).open(open.join("updates.jsonl")).unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600)).unwrap();
        drop(f);
        let again = read(&sfs, tmp.path(), "", &mut cache, &mut groups).unwrap();
        assert_eq!(again.iter().find(|s| s.id.ends_with("0002")).unwrap().turn, Some(TurnState::Done));
        assert_eq!(read(&sfs, tmp.path(), "", &mut cache, &mut groups).unwrap().len(), 2);

        let t = turns(&sfs, a).unwrap();
        assert_eq!(t, vec![Turn { role: "person".into(), text: "Fix the bug".into() }, Turn { role: "assistant".into(), text: "Fixed it.".into() }]);
    }

    #[test]
    fn resume_command() {
        assert_eq!(resume(ToolId::Grok, "0190-abc").as_deref(), Some("grok --resume 0190-abc"));
        assert_eq!(resume(ToolId::Grok, "a b; rm"), None);
        assert_eq!(resume(ToolId::Kimi, "x"), None);
    }

    #[test]
    fn roots_only_sessions_folder() {
        let r = roots(Path::new("/h"));
        assert!(r[0].ends_with("sessions"));
    }
}
