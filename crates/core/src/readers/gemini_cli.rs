//! Gemini CLI and Qwen Code (a Gemini CLI fork).
//!
//! Gemini CLI keeps `~/.gemini/tmp/<project>/chats/session-<time>-<id>.jsonl` (older versions: one
//! `.json` object). The first line is metadata (`sessionId`, `projectHash`, `startTime`, `lastUpdated`,
//! `kind`), later lines are `{"$set":{..}}`, `{"$rewindTo":id}`, `{"$patch":{..}}` or message records
//! (`id`, `timestamp`, `type` user|gemini|info|error|warning, `content`, `displayContent`, `model`,
//! `tokens` {input, output, cached, thoughts, tool, total}, `toolCalls`).
//! The real project folder is in `tmp/<project>/.project_root`. Sub-agent conversations live in
//! `chats/<parent session>/<session id>.jsonl` (no `session-` prefix) with `kind: "subagent"`.
//! The first user message is often not typed by anyone: Gemini CLI records the `<session_context>`
//! block it sends to the model (and `<hook_context>` blocks) as user messages. Its A2A server also
//! writes files here, on some versions all with the same `sessionId` ("a2a-server").
//!
//! Qwen Code keeps `~/.qwen/projects/<folder>/chats/<session>.jsonl`: one record per line with
//! `type` user|assistant|tool_result|system, `cwd`, `model`, `usageMetadata` and a `message` of API
//! parts. User records with a `subtype` (notification, cron, agent_message..) were not typed.
//! Older Qwen builds used the Gemini layout under `~/.qwen/tmp`.
use super::common::{bump, empty_session, add_prompt, iso_text, read_cached, str_of, track_time, GroupCache, SessionCache, Turn};
use crate::model::{Limit, Session, SessionKind, ToolId, Turn as TurnState};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::GeminiCli, ToolId::Qwen];

static LIMIT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)quota|rate.?limit|resource_exhausted|\b429\b").unwrap());
static SAFE_ID: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").unwrap());

/// Opening tags of text the tool puts into a user message itself.
const INJECTED: &[&str] = &["session_context", "hook_context"];
/// A session id that is the same in every file its writer makes, so it names no conversation.
const SHARED_IDS: &[&str] = &["a2a-server"];

/// Folders this reader may open (added to the read allow-list).
pub fn roots(home: &Path) -> Vec<PathBuf> {
    vec![home.join(".gemini").join("tmp"), home.join(".qwen").join("projects"), home.join(".qwen").join("tmp")]
}

fn name_of(p: Option<&Path>) -> String {
    p.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Gemini layout: file names start with "session-".
fn is_gemini_file(file: &Path) -> bool {
    name_of(Some(file)).starts_with("session-")
}

/// Every conversation of these tools on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, _groups: &mut GroupCache) -> Result<Vec<Session>> {
    let mut out = Vec::new();
    let gemini_root = home_dir.join(".gemini").join("tmp");
    let qwen_roots = [home_dir.join(".qwen").join("projects"), home_dir.join(".qwen").join("tmp")];
    let is_history = |n: &str| (n.ends_with(".jsonl") || n.ends_with(".json")) && !n.contains(".tmp-") && !n.contains(".unreadable-");

    let mut work: Vec<(PathBuf, ToolId)> = Vec::new();
    // Sub-agent files are named after their session id, without the "session-" prefix.
    for f in fs.list_files(&gemini_root, true, Some(&is_history)) {
        work.push((f, ToolId::GeminiCli));
    }
    for root in &qwen_roots {
        for f in fs.list_files(root, true, Some(&is_history)) {
            work.push((f, ToolId::Qwen));
        }
    }
    for (file, tool) in work {
        let in_chats = name_of(file.parent()) == "chats" || name_of(file.parent().and_then(|p| p.parent())) == "chats";
        // Directly in chats/ Gemini CLI only keeps "session-" files; anything else is not history.
        if !in_chats || (tool == ToolId::GeminiCli && name_of(file.parent()) == "chats" && !is_gemini_file(&file)) {
            continue;
        }
        let gemini = is_gemini_file(&file) || tool == ToolId::GeminiCli;
        let s = read_cached(fs, &file, files, || {
            if gemini {
                read_gemini(fs, &file, tool, home)
            } else {
                read_qwen(fs, &file, home)
            }
        });
        // One unreadable file must not hide the others.
        if let Ok(s) = s {
            if s.user_messages > 0 || s.assistant_messages > 0 {
                out.push(s);
            }
        }
    }
    Ok(keep_latest(out))
}

/// One session per id. The same conversation can be on disk twice (a legacy `.json` next to the
/// `.jsonl` it was moved to); like the tool itself, keep the copy that was updated last.
fn keep_latest(list: Vec<Session>) -> Vec<Session> {
    let mut out: Vec<Session> = Vec::new();
    for s in list {
        match out.iter_mut().find(|o| o.tool == s.tool && o.id == s.id) {
            Some(o) => {
                if s.ended_at > o.ended_at {
                    *o = s;
                }
            }
            None => out.push(s),
        }
    }
    out
}

/// Text of a message `content`: a string, or a list of parts with a `text` field.
fn content_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|p| p["thought"] != Value::Bool(true))
            .filter_map(|p| p.as_str().or_else(|| p["text"].as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(_) => v["text"].as_str().unwrap_or("").to_string(),
        _ => String::new(),
    }
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

/// The text without the blocks the tool put in front of it (`<session_context>..</session_context>`).
/// What is left is what the person typed; a message that was only such a block becomes empty.
fn strip_injected(text: &str) -> &str {
    let mut t = text.trim();
    'again: loop {
        for tag in INJECTED {
            if t.strip_prefix('<').and_then(|r| r.strip_prefix(tag)).map_or(false, |r| r.starts_with('>')) {
                let close = format!("</{tag}>");
                t = t.find(&close).map_or("", |i| t[i + close.len()..].trim());
                continue 'again;
            }
        }
        return t;
    }
}

/// What the person typed in a Gemini user message: the displayed text when the tool kept one
/// (the sent `content` may have attached files expanded into it).
fn gemini_prompt(m: &Value) -> String {
    let shown = content_text(&m["displayContent"]);
    let text = if shown.trim().is_empty() { content_text(&m["content"]) } else { shown };
    strip_injected(&text).to_string()
}

/// Tokens of one answer: everything but what was read from the cache. `total` already counts
/// input, output, reasoning and tool-use tokens; without it the parts are added up.
fn spent(total: &Value, input: &Value, cached: &Value, parts: &[&Value]) -> u64 {
    let n = |v: &Value| v.as_f64().filter(|n| n.is_finite() && *n > 0.0).unwrap_or(0.0) as u64;
    let all = if n(total) > 0 { n(total) } else { n(input) + parts.iter().map(|p| n(p)).sum::<u64>() };
    all.saturating_sub(n(cached))
}

fn add_tokens(s: &mut Session, n: u64) {
    if n > 0 {
        s.tokens = Some(s.tokens.unwrap_or(0) + n);
    }
}

fn is_message(j: &Value) -> bool {
    j["id"].is_string() && j["type"].is_string()
}

/// Metadata and the final message list of a Gemini CLI conversation file.
fn load_gemini(fs: &SafeFs, file: &Path) -> Result<(serde_json::Map<String, Value>, Vec<Value>)> {
    let mut meta = serde_json::Map::new();
    let mut msgs: Vec<Value> = Vec::new();
    if name_of(Some(file)).ends_with(".json") {
        if let Ok(Value::Object(o)) = serde_json::from_str::<Value>(&fs.read_text(file)?) {
            if let Some(Value::Array(a)) = o.get("messages") {
                msgs = a.iter().filter(|m| m.is_object()).cloned().collect();
            }
            meta = o;
        }
        return Ok((meta, msgs));
    }
    for line in fs.lines(file)? {
        let Some(j) = super::common::parse_line(&line) else { continue };
        if let Some(set) = j.get("$set").and_then(|v| v.as_object()) {
            for (k, v) in set {
                if k == "messages" {
                    msgs = v.as_array().map(|a| a.iter().filter(|m| m.is_object()).cloned().collect()).unwrap_or_default();
                } else {
                    meta.insert(k.clone(), v.clone());
                }
            }
        } else if let Some(id) = j.get("$rewindTo") {
            match msgs.iter().position(|m| m["id"] == *id) {
                Some(i) => msgs.truncate(i),
                None => msgs.clear(),
            }
        } else if let Some(p) = j.get("$patch") {
            let mut patches: Vec<&Value> = p["updates"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
            if p["id"].is_string() {
                patches.push(p);
            }
            for u in patches {
                if let Some(m) = msgs.iter_mut().find(|m| m["id"] == u["id"]) {
                    if !u["content"].is_null() {
                        m["content"] = u["content"].clone();
                    }
                    // Tool results arrive later, as patches of the call they belong to.
                    for tp in u["toolCalls"].as_array().into_iter().flatten() {
                        let Some(calls) = m["toolCalls"].as_array_mut() else { break };
                        if let Some(c) = calls.iter_mut().find(|c| c["id"] == tp["id"]) {
                            if tp.get("result").is_some() {
                                c["result"] = tp["result"].clone();
                            }
                        }
                    }
                }
            }
            if let Some(rm) = p["removeIds"].as_array() {
                msgs.retain(|m| !rm.contains(&m["id"]));
            }
            // The listed messages move to the end, in the listed order.
            if let Some(order) = p["orderIds"].as_array() {
                let mut moved: Vec<Value> = Vec::new();
                for id in order {
                    if let Some(i) = msgs.iter().position(|m| m["id"] == *id) {
                        moved.push(msgs.remove(i));
                    }
                }
                msgs.extend(moved);
            }
        } else if is_message(&j) {
            match msgs.iter().position(|m| m["id"] == j["id"]) {
                Some(i) => msgs[i] = j,
                None => msgs.push(j),
            }
        } else if j["sessionId"].is_string() && j["projectHash"].is_string() {
            for (k, v) in j.as_object().unwrap() {
                if k == "messages" {
                    msgs = v.as_array().map(|a| a.iter().filter(|m| m.is_object()).cloned().collect()).unwrap_or_default();
                } else {
                    meta.insert(k.clone(), v.clone());
                }
            }
        }
    }
    Ok((meta, msgs))
}

fn project_root_of(fs: &SafeFs, file: &Path) -> Option<String> {
    let chats = if name_of(file.parent()) == "chats" { file.parent()? } else { file.parent()?.parent()? };
    let text = fs.read_text(&chats.parent()?.join(".project_root")).ok()?;
    let t = text.trim();
    (!t.is_empty() && t.len() < 1024 && !t.contains('\n')).then(|| t.to_string())
}

fn read_gemini(fs: &SafeFs, file: &Path, tool: ToolId, home: &str) -> Result<Session> {
    let (meta, msgs) = load_gemini(fs, file)?;
    let stem = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // An id every file shares cannot tell conversations apart: the file name does.
    let id = meta.get("sessionId").and_then(|v| v.as_str()).filter(|s| !s.is_empty() && !SHARED_IDS.contains(s)).map(String::from).unwrap_or(stem);
    let mut s = empty_session(&id, tool, file);
    s.origin = Some("cli".into());
    if meta.get("kind").and_then(|v| v.as_str()) == Some("subagent") {
        s.kind = SessionKind::Subagent;
        s.parent_id = file.parent().map(|p| name_of(Some(p))).filter(|n| n != "chats");
    }
    s.cwd = project_root_of(fs, file).or_else(|| meta.get("directories").and_then(|d| d.get(0)).and_then(|d| d.as_str()).filter(|d| !d.is_empty()).map(String::from));
    if let Some(c) = &s.cwd {
        s.workspace_roots = vec![c.clone()];
    }
    track_time(&mut s, meta.get("startTime").and_then(|v| v.as_str()).and_then(iso_text).as_deref());
    track_time(&mut s, meta.get("lastUpdated").and_then(|v| v.as_str()).and_then(iso_text).as_deref());
    let mut last: Option<&Value> = None;
    for m in &msgs {
        let ts = m["timestamp"].as_str().and_then(iso_text);
        track_time(&mut s, ts.as_deref());
        let text = content_text(&m["content"]);
        let text = text.trim();
        match m["type"].as_str().unwrap_or("") {
            "user" => {
                // Context the tool injected is not a typed message.
                let typed = gemini_prompt(m);
                if !typed.is_empty() {
                    add_prompt(&mut s, &typed, home);
                    last = Some(m);
                }
            }
            "gemini" => {
                s.assistant_messages += 1;
                bump(&mut s.models, str_of(&m["model"]));
                let t = &m["tokens"];
                add_tokens(&mut s, spent(&t["total"], &t["input"], &t["cached"], &[&t["output"], &t["thoughts"], &t["tool"]]));
                for t in m["toolCalls"].as_array().into_iter().flatten() {
                    bump(&mut s.tool_calls, str_of(&t["name"]).or_else(|| str_of(&t["displayName"])));
                }
                if !text.is_empty() {
                    s.last_reply = Some(tail(text, 500));
                    s.last_reply_at = ts.clone();
                }
                last = Some(m);
            }
            "error" | "warning" => {
                if LIMIT.is_match(text) {
                    s.limit = Some(Limit { at: ts.clone().or_else(|| s.ended_at.clone()).unwrap_or_default(), resets_at: None, text: Some(tail(text, 200)) });
                }
            }
            _ => {}
        }
    }
    s.turn = last.map(|m| {
        let over = |t: &Value| matches!(t["status"].as_str(), Some("success" | "error" | "cancelled"));
        let pending = m["toolCalls"].as_array().map_or(false, |a| a.iter().any(|t| t["result"].is_null() && !over(t)));
        if m["type"] == "user" || pending {
            TurnState::Running
        } else {
            TurnState::Done
        }
    });
    s.title = str_of(&meta.get("summary").cloned().unwrap_or(Value::Null)).map(String::from).or_else(|| s.prompts.first().map(|p| p.chars().take(80).collect()));
    Ok(s)
}

/// What the person typed in a Qwen user record, or None when nobody typed it (a notification,
/// a scheduled or agent message, a prompt sent by an extension).
fn qwen_prompt(j: &Value) -> Option<String> {
    if str_of(&j["provenance"]).map_or(false, |p| p != "real_user") {
        return None;
    }
    if str_of(&j["subtype"]).map_or(false, |t| t != "mid_turn_user_message") {
        return None;
    }
    // The displayed text is what was typed; the sent parts may carry added context.
    let text = str_of(&j["systemPayload"]["displayText"]).map(String::from).unwrap_or_else(|| content_text(&j["message"]["parts"]));
    let text = strip_injected(&text);
    (!text.is_empty()).then(|| text.to_string())
}

fn read_qwen(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let id = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut s = empty_session(&id, ToolId::Qwen, file);
    s.origin = Some("cli".into());
    let mut turn: Option<TurnState> = None;
    for line in fs.lines(file)? {
        let Some(j) = super::common::parse_line(&line) else { continue };
        if j["isSidechain"] == Value::Bool(true) {
            continue;
        }
        if let Some(sid) = str_of(&j["sessionId"]) {
            if s.id != sid && s.title.is_none() && s.user_messages == 0 && SAFE_ID.is_match(sid) {
                s.id = sid.to_string();
            }
        }
        let ts = j["timestamp"].as_str().and_then(iso_text);
        track_time(&mut s, ts.as_deref());
        if s.cwd.is_none() {
            s.cwd = str_of(&j["cwd"]).map(String::from);
        }
        if s.tool_version.is_none() {
            s.tool_version = str_of(&j["version"]).filter(|v| *v != "unknown").map(String::from);
        }
        let parts = &j["message"]["parts"];
        match j["type"].as_str().unwrap_or("") {
            "user" => {
                if let Some(text) = qwen_prompt(&j) {
                    add_prompt(&mut s, &text, home);
                    turn = Some(TurnState::Running);
                }
            }
            "assistant" => {
                bump(&mut s.models, str_of(&j["model"]));
                let u = &j["usageMetadata"];
                add_tokens(&mut s, spent(&u["totalTokenCount"], &u["promptTokenCount"], &u["cachedContentTokenCount"], &[&u["candidatesTokenCount"], &u["thoughtsTokenCount"], &u["toolUsePromptTokenCount"]]));
                let mut calls = false;
                for p in parts.as_array().into_iter().flatten() {
                    if let Some(name) = str_of(&p["functionCall"]["name"]) {
                        bump(&mut s.tool_calls, Some(name));
                        calls = true;
                    }
                }
                let text = content_text(parts);
                let text = text.trim();
                if !text.is_empty() {
                    s.assistant_messages += 1;
                    s.last_reply = Some(tail(text, 500));
                    s.last_reply_at = ts.clone();
                }
                if !text.is_empty() || calls {
                    turn = Some(if calls { TurnState::Running } else { TurnState::Done });
                }
            }
            "tool_result" => turn = Some(TurnState::Running),
            "system" => {
                if j["subtype"].as_str() == Some("custom_title") {
                    if let Some(t) = str_of(&j["systemPayload"]["customTitle"]) {
                        s.title = Some(t.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    s.turn = turn;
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
    let file = Path::new(&s.source_file);
    let mut out: Vec<Turn> = Vec::new();
    if is_gemini_file(file) || s.tool == ToolId::GeminiCli {
        let (_, msgs) = load_gemini(fs, file)?;
        for m in &msgs {
            let role = match m["type"].as_str() {
                Some("user") => "person",
                Some("gemini") => "assistant",
                _ => continue,
            };
            // The same text the list counts: no injected context as something the person said.
            let text = if role == "person" { gemini_prompt(m) } else { content_text(&m["content"]).trim().to_string() };
            if !text.is_empty() {
                out.push(Turn { role: role.into(), text });
            }
        }
        return Ok(out);
    }
    let mut reply = String::new();
    fn flush(out: &mut Vec<Turn>, reply: &mut String) {
        if !reply.trim().is_empty() {
            out.push(Turn { role: "assistant".into(), text: reply.trim().to_string() });
        }
        reply.clear();
    }
    for line in fs.lines(file)? {
        let Some(j) = super::common::parse_line(&line) else { continue };
        if j["isSidechain"] == Value::Bool(true) {
            continue;
        }
        let text = content_text(&j["message"]["parts"]);
        match j["type"].as_str() {
            Some("user") => {
                if let Some(typed) = qwen_prompt(&j) {
                    flush(&mut out, &mut reply);
                    out.push(Turn { role: "person".into(), text: typed });
                }
            }
            Some("assistant") if !text.trim().is_empty() => {
                if !reply.is_empty() {
                    reply.push('\n');
                }
                reply.push_str(text.trim());
            }
            _ => {}
        }
    }
    flush(&mut out, &mut reply);
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
/// Both tools resume by session id, from the project folder the conversation belongs to.
/// An id taken from the file name ("session-..") is not one the tool knows, so there is no command.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if !SAFE_ID.is_match(id) || id.starts_with("session-") {
        return None;
    }
    match tool {
        ToolId::GeminiCli => Some(format!("gemini --resume {id}")),
        ToolId::Qwen => Some(format!("qwen --resume {id}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn run(home: &Path) -> Vec<Session> {
        let sfs = SafeFs::new(roots(home));
        read(&sfs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap()
    }

    #[test]
    fn roots_are_history_folders_only() {
        let r = roots(Path::new("/h"));
        assert!(r.iter().all(|p| !p.ends_with(".gemini") && !p.ends_with(".qwen")));
    }

    #[test]
    fn reads_gemini_conversations() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let proj = home.join(".gemini").join("tmp").join("projA");
        write(&proj.join(".project_root"), "D:\\synthetic\\proj\n");
        let lines = [
            r#"{"sessionId":"sess-1","projectHash":"h","startTime":"2026-01-01T00:00:00.000Z","lastUpdated":"2026-01-01T00:00:00.000Z","kind":"main"}"#,
            r#"{"id":"m1","timestamp":"2026-01-01T00:00:01.000Z","type":"user","content":[{"text":"Fix the parser"}]}"#,
            r#"{"id":"m2","timestamp":"2026-01-01T00:00:02.000Z","type":"gemini","content":"Done, parser fixed.","model":"gemini-x","toolCalls":[{"id":"t","name":"read_file","result":[{}]}]}"#,
            "garbage {{",
            r#"{"id":"m3","timestamp":"2026-01-01T00:00:03.000Z","type":"error","content":"429 quota exceeded"}"#,
            r#"{"$set":{"lastUpdated":"2026-01-01T00:00:04.000Z"}}"#,
        ];
        write(&proj.join("chats").join("session-2026-01-01T00-00-sess-1.jsonl"), &lines.join("\n"));
        // Empty file and a conversation with no messages are skipped.
        write(&proj.join("chats").join("session-empty.jsonl"), "");
        write(&proj.join("chats").join("session-nomsg.jsonl"), r#"{"sessionId":"x","projectHash":"h","startTime":"2026-01-01T00:00:00Z","lastUpdated":"2026-01-01T00:00:00Z"}"#);
        // A user message with no answer yet is running; a sub-agent file is marked.
        write(&proj.join("chats").join("session-b.jsonl"), "{\"sessionId\":\"sess-2\",\"projectHash\":\"h\",\"startTime\":\"2026-01-02T00:00:00Z\",\"lastUpdated\":\"2026-01-02T00:00:00Z\"}\n{\"$set\":{\"messages\":[{\"id\":\"a\",\"timestamp\":\"2026-01-02T00:00:01Z\",\"type\":\"user\",\"content\":\"Hello\"}]}}\n");
        write(&proj.join("chats").join("sess-1").join("session-sub.jsonl"), "{\"sessionId\":\"sub-1\",\"projectHash\":\"h\",\"startTime\":\"2026-01-01T00:00:00Z\",\"lastUpdated\":\"2026-01-01T00:00:00Z\",\"kind\":\"subagent\"}\n{\"id\":\"s1\",\"timestamp\":\"2026-01-01T00:00:01Z\",\"type\":\"user\",\"content\":\"Sub task\"}\n");
        // Files outside chats/ are not conversations.
        write(&home.join(".gemini").join("tmp").join("bin").join("session-x.json"), "{}");

        let out = run(home);
        assert_eq!(out.len(), 3);
        let a = out.iter().find(|s| s.id == "sess-1").unwrap();
        assert_eq!(a.tool, ToolId::GeminiCli);
        assert_eq!(a.origin.as_deref(), Some("cli"));
        assert_eq!(a.cwd.as_deref(), Some("D:\\synthetic\\proj"));
        assert_eq!(a.prompts, vec!["Fix the parser".to_string()]);
        assert_eq!(a.title.as_deref(), Some("Fix the parser"));
        assert_eq!(a.assistant_messages, 1);
        assert_eq!(a.models.get("gemini-x"), Some(&1));
        assert_eq!(a.tool_calls.get("read_file"), Some(&1));
        assert_eq!(a.last_reply.as_deref(), Some("Done, parser fixed."));
        assert_eq!(a.turn, Some(TurnState::Done));
        assert!(a.limit.is_some());
        assert_eq!(a.started_at.as_deref(), Some("2026-01-01T00:00:00.000Z"));
        assert_eq!(a.ended_at.as_deref(), Some("2026-01-01T00:00:04.000Z"));
        let b = out.iter().find(|s| s.id == "sess-2").unwrap();
        assert_eq!(b.turn, Some(TurnState::Running));
        let c = out.iter().find(|s| s.id == "sub-1").unwrap();
        assert_eq!(c.kind, SessionKind::Subagent);
        assert_eq!(c.parent_id.as_deref(), Some("sess-1"));

        let sfs = SafeFs::new(roots(home));
        let t = turns(&sfs, a).unwrap();
        assert_eq!(t, vec![Turn { role: "person".into(), text: "Fix the parser".into() }, Turn { role: "assistant".into(), text: "Done, parser fixed.".into() }]);
    }

    #[test]
    fn reads_qwen_conversations() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let f = home.join(".qwen").join("projects").join("synthetic-proj").join("chats").join("q-sess-1.jsonl");
        let lines = [
            r#"{"uuid":"1","parentUuid":null,"sessionId":"q-sess-1","timestamp":"2026-02-01T10:00:00.000Z","type":"user","cwd":"D:\\qproj","version":"0.5.0","message":{"role":"user","parts":[{"text":"Add a test"}]}}"#,
            r#"{"uuid":"2","sessionId":"q-sess-1","timestamp":"2026-02-01T10:00:01.000Z","type":"assistant","model":"qwen3-coder","message":{"role":"model","parts":[{"text":"hmm","thought":true},{"functionCall":{"name":"write_file","args":{}}}]}}"#,
            r#"{"uuid":"3","sessionId":"q-sess-1","timestamp":"2026-02-01T10:00:02.000Z","type":"tool_result","message":{"role":"user","parts":[{"functionResponse":{}}]}}"#,
            "not json",
            r#"{"uuid":"4","sessionId":"q-sess-1","timestamp":"2026-02-01T10:00:03.000Z","type":"assistant","model":"qwen3-coder","message":{"role":"model","parts":[{"text":"Test added."}]}}"#,
            r#"{"uuid":"5","sessionId":"q-sess-1","timestamp":"2026-02-01T10:00:04.000Z","type":"system","subtype":"custom_title","systemPayload":{"customTitle":"Tests"}}"#,
        ];
        write(&f, &lines.join("\n"));
        write(&f.with_file_name("empty.jsonl"), "\n");

        let out = run(home);
        assert_eq!(out.len(), 1);
        let s = &out[0];
        assert_eq!(s.tool, ToolId::Qwen);
        assert_eq!(s.id, "q-sess-1");
        assert_eq!(s.cwd.as_deref(), Some("D:\\qproj"));
        assert_eq!(s.title.as_deref(), Some("Tests"));
        assert_eq!(s.user_messages, 1);
        assert_eq!(s.assistant_messages, 1);
        assert_eq!(s.tool_calls.get("write_file"), Some(&1));
        assert_eq!(s.models.get("qwen3-coder"), Some(&2));
        assert_eq!(s.last_reply.as_deref(), Some("Test added."));
        assert_eq!(s.turn, Some(TurnState::Done));
        assert_eq!(s.tool_version.as_deref(), Some("0.5.0"));

        let sfs = SafeFs::new(roots(home));
        let t = turns(&sfs, s).unwrap();
        assert_eq!(t, vec![Turn { role: "person".into(), text: "Add a test".into() }, Turn { role: "assistant".into(), text: "Test added.".into() }]);
    }

    #[test]
    fn reads_legacy_single_json() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join(".gemini").join("tmp").join("p").join("chats").join("session-old.json");
        write(&f, r#"{"sessionId":"old-1","projectHash":"h","startTime":"2025-12-01T00:00:00Z","lastUpdated":"2025-12-01T00:01:00Z","messages":[{"id":"1","timestamp":"2025-12-01T00:00:10Z","type":"user","content":"Old question"}]}"#);
        let out = run(tmp.path());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "old-1");
        assert_eq!(out[0].prompts, vec!["Old question".to_string()]);
    }

    #[test]
    fn injected_context_is_not_a_typed_message() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let chats = home.join(".gemini").join("tmp").join("p").join("chats");
        let head = |id: &str| format!(r#"{{"sessionId":"{id}","projectHash":"h","startTime":"2026-03-01T00:00:00Z","lastUpdated":"2026-03-01T00:00:00Z","kind":"main"}}"#);
        let ctx = r#"{"id":"c","timestamp":"2026-03-01T00:00:01Z","type":"user","content":[{"text":"<session_context>\nThis is the Gemini CLI. Setting up.\n</session_context>"}]}"#;
        // Only the injected block and no answer: nothing happened, so it is no conversation.
        write(&chats.join("session-2026-03-01T00-00-only.jsonl"), &format!("{}\n{{\"$set\":{{\"messages\":[{ctx}]}}}}\n", head("only")));
        // The block, then a hook block, then what the person typed.
        let lines = [
            head("real"),
            ctx.to_string(),
            r#"{"id":"h","timestamp":"2026-03-01T00:00:02Z","type":"user","content":"<hook_context>lint on</hook_context>"}"#.to_string(),
            r#"{"id":"u","timestamp":"2026-03-01T00:00:03Z","type":"user","content":[{"text":"Rename the module\n--- file a.rs ---\nfn a() {}"}],"displayContent":[{"text":"Rename the module"}]}"#.to_string(),
            r#"{"id":"g","timestamp":"2026-03-01T00:00:04Z","type":"gemini","content":"Renamed.","model":"gemini-x"}"#.to_string(),
        ];
        write(&chats.join("session-2026-03-01T00-01-real.jsonl"), &lines.join("\n"));
        // A block and typed text in one message: the typed part is kept.
        write(&chats.join("session-2026-03-01T00-02-both.jsonl"), &format!("{}\n{}\n", head("both"), r#"{"id":"u","timestamp":"2026-03-01T00:00:03Z","type":"user","content":"<session_context>ctx</session_context>\n\nShip it"}"#));

        let out = run(home);
        assert_eq!(out.len(), 2);
        let s = out.iter().find(|s| s.id == "real").unwrap();
        assert_eq!(s.user_messages, 1);
        assert_eq!(s.prompts, vec!["Rename the module".to_string()]);
        assert_eq!(s.title.as_deref(), Some("Rename the module"));
        assert_eq!(s.last_reply.as_deref(), Some("Renamed."));
        let sfs = SafeFs::new(roots(home));
        assert_eq!(turns(&sfs, s).unwrap(), vec![Turn { role: "person".into(), text: "Rename the module".into() }, Turn { role: "assistant".into(), text: "Renamed.".into() }]);
        assert_eq!(out.iter().find(|s| s.id == "both").unwrap().prompts, vec!["Ship it".to_string()]);
    }

    #[test]
    fn shared_session_id_falls_back_to_the_file_name() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let chats = home.join(".gemini").join("tmp").join("p").join("chats");
        for (name, ask) in [("session-2026-03-01T00-01-a2a-serv", "First task"), ("session-2026-03-01T00-02-a2a-serv", "Second task")] {
            let text = format!(
                "{}\n{}\n",
                r#"{"sessionId":"a2a-server","projectHash":"h","startTime":"2026-03-01T00:00:00Z","lastUpdated":"2026-03-01T00:00:00Z","kind":"main"}"#,
                format!(r#"{{"id":"u","timestamp":"2026-03-01T00:00:03Z","type":"user","content":"{ask}"}}"#)
            );
            write(&chats.join(format!("{name}.jsonl")), &text);
        }
        let mut ids: Vec<String> = run(home).into_iter().map(|s| s.id).collect();
        ids.sort();
        assert_eq!(ids, vec!["session-2026-03-01T00-01-a2a-serv".to_string(), "session-2026-03-01T00-02-a2a-serv".to_string()]);
        // Such an id is not one Gemini CLI can resume.
        assert_eq!(resume(ToolId::GeminiCli, &ids[0]), None);
    }

    #[test]
    fn same_conversation_twice_is_listed_once() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let chats = home.join(".gemini").join("tmp").join("p").join("chats");
        write(&chats.join("session-old.json"), r#"{"sessionId":"dup-1","projectHash":"h","startTime":"2026-03-01T00:00:00Z","lastUpdated":"2026-03-01T00:01:00Z","messages":[{"id":"1","timestamp":"2026-03-01T00:00:10Z","type":"user","content":"Question"}]}"#);
        write(&chats.join("session-old.jsonl"), "{\"sessionId\":\"dup-1\",\"projectHash\":\"h\",\"startTime\":\"2026-03-01T00:00:00Z\",\"lastUpdated\":\"2026-03-01T00:05:00Z\"}\n{\"id\":\"1\",\"timestamp\":\"2026-03-01T00:00:10Z\",\"type\":\"user\",\"content\":\"Question\"}\n{\"id\":\"2\",\"timestamp\":\"2026-03-01T00:04:00Z\",\"type\":\"gemini\",\"content\":\"Answer\"}\n");
        let out = run(home);
        assert_eq!(out.len(), 1);
        assert!(out[0].source_file.ends_with(".jsonl"));
        assert_eq!(out[0].assistant_messages, 1);
    }

    #[test]
    fn gemini_tokens_patches_and_subagent_files() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let chats = home.join(".gemini").join("tmp").join("p").join("chats");
        let lines = [
            r#"{"sessionId":"tok-1","projectHash":"h","startTime":"2026-03-01T00:00:00Z","lastUpdated":"2026-03-01T00:00:00Z","kind":"main"}"#,
            r#"{"id":"u1","timestamp":"2026-03-01T00:00:01Z","type":"user","content":"Read it"}"#,
            // total = input + output + thoughts + tool; the cached part of the input is not new work.
            r#"{"id":"g1","timestamp":"2026-03-01T00:00:02Z","type":"gemini","content":"","model":"gemini-x","tokens":{"input":100,"output":20,"cached":40,"thoughts":5,"tool":3,"total":128},"toolCalls":[{"id":"t1","name":"read_file","args":{},"status":"executing"}]}"#,
            r#"{"$patch":{"id":"g1","toolCalls":[{"id":"t1","result":[{"text":"ok"}]}]}}"#,
            r#"{"id":"u2","timestamp":"2026-03-01T00:00:03Z","type":"user","content":"Late"}"#,
            // No total: the parts are added up.
            r#"{"id":"g2","timestamp":"2026-03-01T00:00:04Z","type":"gemini","content":"All read.","model":"gemini-x","tokens":{"input":10,"output":2,"cached":0}}"#,
            r#"{"$patch":{"orderIds":["g2","u2"]}}"#,
        ];
        write(&chats.join("session-2026-03-01T00-00-tok-1.jsonl"), &lines.join("\n"));
        // A sub-agent file is named after its own id, in a folder named after the parent.
        write(&chats.join("tok-1").join("sub-9.jsonl"), "{\"sessionId\":\"sub-9\",\"projectHash\":\"h\",\"startTime\":\"2026-03-01T00:00:00Z\",\"lastUpdated\":\"2026-03-01T00:00:00Z\",\"kind\":\"subagent\"}\n{\"id\":\"s1\",\"timestamp\":\"2026-03-01T00:00:01Z\",\"type\":\"user\",\"content\":\"Sub task\"}\n");
        // Other files directly in chats/ are not conversations.
        write(&chats.join("notes.json"), r#"{"sessionId":"n","projectHash":"h","messages":[{"id":"1","type":"user","content":"x"}]}"#);

        let out = run(home);
        assert_eq!(out.len(), 2);
        let s = out.iter().find(|s| s.id == "tok-1").unwrap();
        assert_eq!(s.tokens, Some(88 + 12));
        assert_eq!(s.models.get("gemini-x"), Some(&2));
        // The patched tool result closed the call, and the reorder left the person's message last.
        assert_eq!(s.turn, Some(TurnState::Running));
        assert_eq!(s.last_reply.as_deref(), Some("All read."));
        let sfs = SafeFs::new(roots(home));
        assert_eq!(turns(&sfs, s).unwrap().last().map(|t| t.text.clone()).as_deref(), Some("Late"));
        let sub = out.iter().find(|s| s.id == "sub-9").unwrap();
        assert_eq!(sub.kind, SessionKind::Subagent);
        assert_eq!(sub.parent_id.as_deref(), Some("tok-1"));
    }

    #[test]
    fn qwen_tokens_and_untyped_user_records() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let f = home.join(".qwen").join("projects").join("p").join("chats").join("q-2.jsonl");
        let lines = [
            r#"{"uuid":"1","sessionId":"q-2","timestamp":"2026-02-01T10:00:00Z","type":"user","provenance":"real_user","cwd":"D:\\q","message":{"role":"user","parts":[{"text":"<hook_context>x</hook_context>\nDo it, with added context"}]},"systemPayload":{"displayText":"Do it"}}"#,
            r#"{"uuid":"2","sessionId":"q-2","timestamp":"2026-02-01T10:00:01Z","type":"user","subtype":"notification","provenance":"system","message":{"role":"user","parts":[{"text":"Background task finished"}]}}"#,
            r#"{"uuid":"3","sessionId":"q-2","timestamp":"2026-02-01T10:00:02Z","type":"user","subtype":"agent_message","message":{"role":"user","parts":[{"text":"From another agent"}]}}"#,
            r#"{"uuid":"4","sessionId":"q-2","timestamp":"2026-02-01T10:00:03Z","type":"assistant","model":"qwen3-coder","usageMetadata":{"promptTokenCount":200,"candidatesTokenCount":30,"cachedContentTokenCount":150,"thoughtsTokenCount":10,"totalTokenCount":230},"message":{"role":"model","parts":[{"text":"Done."}]}}"#,
        ];
        write(&f, &lines.join("\n"));
        let out = run(home);
        assert_eq!(out.len(), 1);
        let s = &out[0];
        assert_eq!(s.user_messages, 1);
        assert_eq!(s.prompts, vec!["Do it".to_string()]);
        assert_eq!(s.title.as_deref(), Some("Do it"));
        // The total already holds the reasoning tokens here; what came from the cache is left out.
        assert_eq!(s.tokens, Some(80));
        let sfs = SafeFs::new(roots(home));
        assert_eq!(turns(&sfs, s).unwrap(), vec![Turn { role: "person".into(), text: "Do it".into() }, Turn { role: "assistant".into(), text: "Done.".into() }]);
    }

    #[test]
    fn resume_commands() {
        assert_eq!(resume(ToolId::GeminiCli, "abc-123").as_deref(), Some("gemini --resume abc-123"));
        assert_eq!(resume(ToolId::Qwen, "abc-123").as_deref(), Some("qwen --resume abc-123"));
        assert_eq!(resume(ToolId::Qwen, "x; rm -rf /"), None);
        assert_eq!(resume(ToolId::GeminiCli, ""), None);
        assert_eq!(resume(ToolId::Kimi, "abc"), None);
    }
}
