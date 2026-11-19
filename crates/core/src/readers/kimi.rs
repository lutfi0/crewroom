//! Reader for Kimi Code (Moonshot's `kimi` command line and its VS Code extension). Read-only.
//!
//! Three on-disk layouts, all seen on real machines:
//! - Kimi Code, wire protocol 1.5 (CLI 2.x): ~/.kimi-code/sessions/wd_<folder>_<hash>/session_<id>/ with
//!   state.json (`cwd`, times as milliseconds) and agents/main/wire.jsonl. Each turn closes with
//!   `turn.ended`; `profile.bind` repeats the folder; sub-agents write agents/<name>/wire.jsonl.
//! - Kimi Code, wire protocol 1.4: the same folders, but state.json says `workDir` and holds its
//!   times as text, and a turn has no closing event (the last `step.end` decides).
//! - Kimi CLI (the older Python tool): ~/.kimi/sessions/<md5 of the folder>/<id>/ with context.jsonl
//!   (what the model currently sees, cut down after every compaction) and wire.jsonl (protocol 1.x,
//!   `{"timestamp", "message": {"type", "payload"}}`: every turn, with times and token usage). The
//!   folder is named only in the system prompt, the first line of context.jsonl.
//! `kimi migrate` copies a Kimi CLI session into Kimi Code as ses_<id> with only the compacted
//! messages; such a copy is filled in from the original, which is then not listed a second time.
//! The credentials folders sit outside both session folders.
use super::common::*;
use crate::agent_marks::kimi_agent_of;
use crate::model::{Limit, Session, ToolId, Turn as TurnState};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A turn left open counts as running only while the conversation changed this recently (ms).
const STALE_MS: f64 = 15.0 * 60.0 * 1000.0;

static NOT_TYPED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(<|\[Request interrupted)").unwrap());
static WANTED: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"^\{"type":"(turn\.prompt|turn\.cancel|turn\.ended|llm\.request|usage\.record|context\.append_loop_event|context\.append_message|profile\.bind|config\.update|metadata)""#).unwrap()
});
static USAGE_LINE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^\{"type":"(usage\.record|context\.append_loop_event)""#).unwrap());
static OLD_WANTED: Lazy<Regex> = Lazy::new(|| Regex::new(r#""type": ?"(TurnBegin|TurnEnd|ContentPart|ToolCall|StatusUpdate|SubagentEvent)""#).unwrap());
static WORKDIR: Lazy<Regex> = Lazy::new(|| Regex::new(r"^wd_(.+)_[0-9a-f]{6,}$").unwrap());
static TOOL: Lazy<Regex> = Lazy::new(|| Regex::new("(?i)tool").unwrap());
static PROMPT_CWD: Lazy<Regex> = Lazy::new(|| Regex::new(r"working directory is `([^`\r\n]+)`").unwrap());
static LIMIT_TEXT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)usage limit|quota").unwrap());

fn name_of(p: Option<&Path>) -> String {
    p.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn now_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

/// Reads Kimi Code sessions from ~/.kimi-code/sessions and Kimi CLI sessions from ~/.kimi/sessions
/// (see the top of this file for the layouts).
pub fn read_kimi(fs: &SafeFs, current: &Path, legacy: &Path, home: &str, cache: &mut SessionCache) -> Result<Vec<Session>> {
    // Kimi CLI sessions by id, so a copy that `kimi migrate` made can find its original.
    let mut old: Vec<PathBuf> = Vec::new();
    let mut old_by_id: HashMap<String, PathBuf> = HashMap::new();
    for file in fs.list_files(legacy, true, Some(&|n: &str| n == "context.jsonl")) {
        // <session>/subagents/<agent>/context.jsonl is a helper's context, not a conversation.
        if name_of(file.parent().and_then(|p| p.parent())) == "subagents" {
            continue;
        }
        old_by_id.insert(name_of(file.parent()), file.clone());
        old.push(file);
    }
    let mut sessions = Vec::new();
    for wire in fs.list_files(current, true, Some(&|n: &str| n == "wire.jsonl")) {
        if name_of(wire.parent()) != "main" || name_of(wire.parent().and_then(|p| p.parent())) != "agents" {
            continue;
        }
        sessions.push(read_cached(fs, &wire, cache, || read_wire(fs, &wire, &old_by_id, home))?);
    }
    let copied: HashSet<String> = sessions.iter().map(|s| s.source_file.clone()).collect();
    for file in &old {
        let s = read_cached(fs, file, cache, || read_legacy(fs, file, home))?;
        // Kimi CLI made a folder for every start; one where nothing was said is not a conversation.
        if (s.user_messages == 0 && s.assistant_messages == 0) || copied.contains(&s.source_file) {
            continue;
        }
        sessions.push(s);
    }
    let now = now_ms();
    for s in sessions.iter_mut() {
        settle(s, now);
    }
    Ok(sessions)
}

/// A session closed in the middle of a turn (the window was shut while it waited for an approval)
/// has no closing event: only a recent change keeps it running.
fn settle(s: &mut Session, now: f64) {
    if s.turn != Some(TurnState::Running) {
        return;
    }
    let last = s.modified_at.as_deref().or(s.ended_at.as_deref());
    let fresh = last.and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(false, |d| now - (d.timestamp_millis() as f64) < STALE_MS);
    if !fresh {
        s.turn = Some(TurnState::Done);
    }
}

fn head(line: &str, n: usize) -> &str {
    let mut end = n.min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

/// String(x ?? "").
fn text_field(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// New work of one request: what was sent and written, without what was read back from the cache.
/// Kimi Code spells the keys inputOther/inputCacheCreation, Kimi CLI input_other/input_cache_creation.
fn usage_tokens(u: &Value) -> u64 {
    let n = |a: &str, b: &str| u[a].as_u64().or_else(|| u[b].as_u64()).unwrap_or(0);
    n("inputOther", "input_other") + n("output", "output") + n("inputCacheCreation", "input_cache_creation")
}

/// Only a prompt the person sent counts as typed; task notices and sub-agent briefs carry another origin.
fn from_person(j: &Value) -> bool {
    j["origin"]["kind"].as_str().map_or(true, |k| k == "user")
}

/// Token totals of one wire file: (sum of `usage.record`, sum of the usage on `step.end`).
/// Both describe the same requests; a retried or interrupted step appears only in the first.
#[derive(Default)]
struct Spent {
    records: u64,
    steps: u64,
}

impl Spent {
    fn add(&mut self, j: &Value) {
        match j["type"].as_str() {
            Some("usage.record") => self.records += usage_tokens(&j["usage"]),
            Some("context.append_loop_event") if j["event"]["type"].as_str() == Some("step.end") => self.steps += usage_tokens(&j["event"]["usage"]),
            _ => {}
        }
    }

    fn total(&self) -> u64 {
        if self.records > 0 {
            self.records
        } else {
            self.steps
        }
    }
}

/// What a sub-agent of the conversation spent, from its own wire file.
fn spent_in(fs: &SafeFs, wire: &Path) -> u64 {
    let mut spent = Spent::default();
    let Ok(lines) = fs.lines(wire) else { return 0 };
    for line in lines {
        if !USAGE_LINE.is_match(head(&line, 60)) {
            continue;
        }
        if let Some(j) = parse_line(&line) {
            spent.add(&j);
        }
    }
    spent.total()
}

/// Messages of a wire file that has no turn events: `kimi migrate` writes only the context it kept.
#[derive(Default)]
struct Kept {
    prompts: Vec<String>,
    replies: u32,
    last_reply: Option<String>,
    tools: Vec<String>,
}

impl Kept {
    fn add(&mut self, message: &Value) {
        let text = text_of(&message["content"], &["text"]);
        let text = text.trim();
        match message["role"].as_str() {
            Some("user") if !text.is_empty() && !NOT_TYPED.is_match(text) => self.prompts.push(text.to_string()),
            Some("assistant") => {
                if !text.is_empty() {
                    self.replies += 1;
                    self.last_reply = Some(tail(text, 500));
                }
                for call in message["toolCalls"].as_array().into_iter().flatten() {
                    if let Some(name) = str_of(&call["function"]["name"]).or(str_of(&call["name"])) {
                        self.tools.push(name.to_string());
                    }
                }
            }
            _ => {}
        }
    }
}

fn read_wire(fs: &SafeFs, wire: &Path, old_by_id: &HashMap<String, PathBuf>, home: &str) -> Result<Session> {
    let session_dir = wire.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).unwrap_or(wire);
    let mut s = empty_session(&name_of(Some(session_dir)), ToolId::Kimi, wire);
    s.origin = Some("kimi-code".into());
    let state = fs.read_text(&session_dir.join("state.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let mut copied_from: Option<String> = None;
    match &state {
        Some(state) => {
            // `cwd` since wire protocol 1.5, `workDir` before. A session copied from Kimi CLI has neither.
            s.cwd = str_of(&state["cwd"]).or(str_of(&state["workDir"])).map(String::from);
            s.title = if state["isCustomTitle"] == Value::Bool(true) { str_of(&state["title"]).map(String::from) } else { None };
            // Milliseconds since protocol 1.5, date text before.
            track_time(&mut s, iso(&state["createdAt"]).as_deref());
            track_time(&mut s, iso(&state["updatedAt"]).as_deref());
            copied_from = str_of(&state["custom"]["kimi_cli_session_id"]).map(String::from);
        }
        None => s.warnings.push("state.json missing or unreadable".into()),
    }
    let mut spent = Spent::default();
    let mut kept = Kept::default();
    let mut has_turns = false;
    for line in fs.lines(wire)? {
        if !WANTED.is_match(head(&line, 60)) {
            continue;
        }
        // Once a turn was seen, the context messages only repeat it (and carry large tool output).
        if has_turns && line.starts_with(r#"{"type":"context.append_message""#) {
            continue;
        }
        let Some(j) = parse_line(&line) else { continue };
        let stamp = if j["time"].is_null() { &j["created_at"] } else { &j["time"] };
        track_time(&mut s, iso(stamp).as_deref());
        let ty = j["type"].as_str().unwrap_or("");
        match ty {
            "turn.cancel" | "turn.ended" => {
                s.turn = Some(TurnState::Done);
                // The plan's limit ended the turn: "You've reached your monthly usage limit ...".
                let error = &j["error"];
                let text = text_field(&error["message"]);
                if ty == "turn.ended" && (LIMIT_TEXT.is_match(&text) || LIMIT_TEXT.is_match(&text_field(&error["name"]))) {
                    s.limit = Some(Limit { at: iso(stamp).unwrap_or_default(), resets_at: None, text: Some(text.chars().take(120).collect()) });
                }
            }
            "profile.bind" | "config.update" => {
                if s.agent.is_none() {
                    s.agent = kimi_agent_of(str_of(&j["systemPrompt"]));
                }
                if s.cwd.is_none() {
                    s.cwd = str_of(&j["environmentDisclosure"]["cwd"]).map(String::from);
                }
            }
            "turn.prompt" => {
                has_turns = true;
                s.turn = Some(TurnState::Running);
                let text = text_of(&j["input"], &["text"]);
                let text = text.trim();
                if from_person(&j) && !text.is_empty() && !NOT_TYPED.is_match(text) {
                    add_prompt(&mut s, text, home);
                }
            }
            "llm.request" => {
                bump(&mut s.models, str_of(&j["model"]));
                s.turn = Some(TurnState::Running);
            }
            "usage.record" => spent.add(&j),
            "context.append_message" => kept.add(&j["message"]),
            "context.append_loop_event" => {
                let e = &j["event"];
                let et = e["type"].as_str().unwrap_or("");
                if et == "tool.call" {
                    bump(&mut s.tool_calls, str_of(&e["name"]));
                } else if et == "step.end" {
                    spent.add(&j);
                    if !e["usage"].is_null() {
                        // An answer came through, so the limit is over.
                        s.limit = None;
                    }
                    // A step that ends without asking for a tool ends the turn.
                    s.turn = Some(if TOOL.is_match(&text_field(&e["finishReason"])) { TurnState::Running } else { TurnState::Done });
                } else if et == "content.part" && e["part"]["type"].as_str() == Some("text") {
                    s.assistant_messages += 1;
                    // Parts stream in pieces; keep the tail of the current answer.
                    let at = iso(&j["time"]);
                    let base = if s.last_reply_at == at { s.last_reply.clone().unwrap_or_default() } else { String::new() };
                    s.last_reply = Some(tail(&(base + &text_field(&e["part"]["text"])), 500));
                    s.last_reply_at = at;
                }
            }
            _ => {}
        }
    }
    // Sub-agents are not conversations of their own, but what they spent belongs to this one.
    let mut tokens = spent.total();
    for other in fs.list_files(&session_dir.join("agents"), true, Some(&|n: &str| n == "wire.jsonl")) {
        if other != wire && name_of(other.parent().and_then(|p| p.parent())) == "agents" {
            tokens += spent_in(fs, &other);
        }
    }
    if tokens > 0 {
        s.tokens = Some(tokens);
    }
    if !has_turns {
        fill_copied(fs, &mut s, kept, copied_from.and_then(|id| old_by_id.get(&id)), home);
    }
    if s.title.is_none() {
        s.title = s.prompts.first().map(|p| p.chars().take(80).collect());
    }
    if let Some(c) = &s.cwd {
        s.workspace_roots = vec![c.clone()];
    } else {
        // Folders are named wd_<project>_<hash>; the project name is enough for grouping.
        let dir = name_of(session_dir.parent());
        if let Some(m) = WORKDIR.captures(&dir) {
            s.workspace_roots = vec![m[1].to_string()];
        }
    }
    Ok(s)
}

/// A session `kimi migrate` copied from Kimi CLI holds only the messages left after compaction.
/// The original, when it is still on disk, has every turn, the times and the token usage.
fn fill_copied(fs: &SafeFs, s: &mut Session, kept: Kept, original: Option<&PathBuf>, home: &str) {
    if let Some(old) = original.and_then(|file| read_legacy(fs, file, home).ok()).filter(|o| o.user_messages > 0 || o.assistant_messages > 0) {
        s.source_file = old.source_file;
        s.prompts = old.prompts;
        s.recent_prompts = old.recent_prompts;
        s.user_messages = old.user_messages;
        s.assistant_messages = old.assistant_messages;
        s.tool_calls = old.tool_calls;
        s.tokens = old.tokens;
        s.last_reply = old.last_reply;
        s.last_reply_at = old.last_reply_at;
        s.started_at = old.started_at.or(s.started_at.take());
        s.ended_at = old.ended_at.or(s.ended_at.take());
        s.cwd = s.cwd.take().or(old.cwd);
        s.title = s.title.take().or(old.title);
        s.turn = Some(TurnState::Done);
        return;
    }
    for p in &kept.prompts {
        add_prompt(s, p, home);
    }
    s.assistant_messages = kept.replies;
    s.last_reply = kept.last_reply;
    for t in &kept.tools {
        bump(&mut s.tool_calls, Some(t));
    }
    if s.user_messages > 0 || s.assistant_messages > 0 {
        s.turn = Some(TurnState::Done);
    }
}

/// One Kimi CLI session, given its context.jsonl. The wire file beside it is preferred: the context
/// is rewritten at every compaction, the wire file keeps every turn.
fn read_legacy(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let dir = file.parent().unwrap_or(file);
    let wire = dir.join("wire.jsonl");
    let from_wire = fs.exists(&wire);
    let mut s = empty_session(&name_of(Some(dir)), ToolId::Kimi, if from_wire { &wire } else { file });
    s.origin = Some("kimi-cli".into());
    for line in fs.lines(file)? {
        let Some(j) = parse_line(&line) else { continue };
        match j["role"].as_str() {
            // The only place Kimi CLI writes the folder down inside the session.
            Some("_system_prompt") => {
                if s.cwd.is_none() {
                    s.cwd = str_of(&j["content"]).and_then(|t| PROMPT_CWD.captures(t)).map(|m| m[1].to_string());
                }
                if from_wire {
                    break;
                }
            }
            Some("user") if !from_wire => {
                let text = text_of(&j["content"], &["text"]);
                let text = text.trim();
                if !text.is_empty() && !NOT_TYPED.is_match(text) {
                    add_prompt(&mut s, text, home);
                }
            }
            Some("assistant") if !from_wire => {
                s.assistant_messages += 1;
                let text = text_of(&j["content"], &["text"]);
                if !text.trim().is_empty() {
                    s.last_reply = Some(tail(text.trim(), 500));
                }
                for call in j["tool_calls"].as_array().into_iter().flatten() {
                    bump(&mut s.tool_calls, str_of(&call["function"]["name"]));
                }
            }
            _ => {}
        }
    }
    if from_wire {
        read_legacy_wire(fs, &wire, &mut s, home)?;
    }
    if let Some(state) = fs.read_text(&dir.join("state.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        s.title = str_of(&state["custom_title"]).map(String::from);
    }
    if let Some(c) = &s.cwd {
        s.workspace_roots = vec![c.clone()];
    }
    if s.user_messages > 0 || s.assistant_messages > 0 {
        // Kimi CLI is no longer installed next to Kimi Code, and its files carry no open-turn mark worth trusting.
        s.turn = Some(TurnState::Done);
    }
    Ok(s)
}

/// Kimi CLI's wire file: one event per line, with the time in seconds.
fn read_legacy_wire(fs: &SafeFs, wire: &Path, s: &mut Session, home: &str) -> Result<()> {
    let mut tokens = 0u64;
    for line in fs.lines(wire)? {
        if !OLD_WANTED.is_match(head(&line, 120)) {
            continue;
        }
        let Some(j) = parse_line(&line) else { continue };
        let at = iso(&j["timestamp"]);
        track_time(s, at.as_deref());
        let payload = &j["message"]["payload"];
        match j["message"]["type"].as_str().unwrap_or("") {
            "TurnBegin" => {
                let text = text_of(&payload["user_input"], &["text"]);
                let text = text.trim();
                if !text.is_empty() && !NOT_TYPED.is_match(text) {
                    add_prompt(s, text, home);
                }
            }
            "ContentPart" if payload["type"].as_str() == Some("text") => {
                let text = text_field(&payload["text"]);
                if !text.trim().is_empty() {
                    s.assistant_messages += 1;
                    s.last_reply = Some(tail(text.trim(), 500));
                    s.last_reply_at = at;
                }
            }
            "ToolCall" => bump(&mut s.tool_calls, str_of(&payload["function"]["name"])),
            "StatusUpdate" => tokens += usage_tokens(&payload["token_usage"]),
            // What a helper spent is reported through its parent.
            "SubagentEvent" if payload["event"]["type"].as_str() == Some("StatusUpdate") => tokens += usage_tokens(&payload["event"]["payload"]["token_usage"]),
            _ => {}
        }
    }
    if tokens > 0 {
        s.tokens = Some(tokens);
    }
    Ok(())
}

/// Conversation text of one session, oldest first, for handoff notes. The layout is told from each
/// line: Kimi CLI context (`role`), Kimi CLI wire (`timestamp` + `message`), Kimi Code wire (`type`).
pub fn kimi_turns(fs: &SafeFs, file: &Path) -> Result<Vec<Turn>> {
    let mut out: Vec<Turn> = Vec::new();
    let mut reply = String::new();
    // The step the last piece of the answer belonged to: pieces of one step join, steps are set apart.
    let mut step = Value::Null;
    let mut has_turns = false;
    fn flush(out: &mut Vec<Turn>, reply: &mut String) {
        if !reply.trim().is_empty() {
            out.push(Turn { role: "assistant".into(), text: reply.trim().to_string() });
        }
        reply.clear();
    }
    for line in fs.lines(file)? {
        if has_turns && line.starts_with(r#"{"type":"context.append_message""#) {
            continue;
        }
        let Some(j) = parse_line(&line) else { continue };
        if let Some(role) = j["role"].as_str() {
            match role {
                "user" => out.push(Turn { role: "person".into(), text: text_of(&j["content"], &["text"]) }),
                "assistant" => out.push(Turn { role: "assistant".into(), text: text_of(&j["content"], &["text"]) }),
                _ => {}
            }
            continue;
        }
        if !j["timestamp"].is_null() {
            let payload = &j["message"]["payload"];
            match j["message"]["type"].as_str().unwrap_or("") {
                "TurnBegin" => {
                    flush(&mut out, &mut reply);
                    out.push(Turn { role: "person".into(), text: text_of(&payload["user_input"], &["text"]) });
                }
                "ContentPart" if payload["type"].as_str() == Some("text") => {
                    if !reply.is_empty() {
                        reply.push_str("\n\n");
                    }
                    reply.push_str(&text_field(&payload["text"]));
                }
                _ => {}
            }
            continue;
        }
        let ty = j["type"].as_str().unwrap_or("");
        if ty == "turn.prompt" {
            has_turns = true;
            flush(&mut out, &mut reply);
            if from_person(&j) {
                out.push(Turn { role: "person".into(), text: text_of(&j["input"], &["text"]) });
            }
        } else if ty == "context.append_message" {
            // Only a session copied from Kimi CLI gets here: it has messages and no turns.
            let m = &j["message"];
            match m["role"].as_str() {
                Some("user") => out.push(Turn { role: "person".into(), text: text_of(&m["content"], &["text"]) }),
                Some("assistant") => out.push(Turn { role: "assistant".into(), text: text_of(&m["content"], &["text"]) }),
                _ => {}
            }
        } else if ty == "context.append_loop_event" {
            let e = &j["event"];
            if e["type"].as_str() == Some("content.part") && e["part"]["type"].as_str() == Some("text") {
                let of = if e["stepUuid"].is_null() { &e["step"] } else { &e["stepUuid"] };
                if !reply.is_empty() && *of != step {
                    reply.push_str("\n\n");
                }
                step = of.clone();
                reply.push_str(&text_field(&e["part"]["text"]));
            }
        }
    }
    flush(&mut out, &mut reply);
    out.retain(|t| !t.text.trim().is_empty() && !NOT_TYPED.is_match(t.text.trim()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn person(text: &str) -> Turn {
        Turn { role: "person".into(), text: text.into() }
    }

    fn assistant(text: &str) -> Turn {
        Turn { role: "assistant".into(), text: text.into() }
    }

    #[test]
    fn reads_kimi_code_and_legacy() {
        let tmp = tempfile::tempdir().unwrap();
        let cur = tmp.path().join("kimi-code").join("sessions");
        let leg = tmp.path().join("kimi").join("sessions");
        let sdir = cur.join("wd_myproj_abcdef12").join("sess-1");
        write(&sdir.join("state.json"), r#"{"workDir":"D:\\proj","title":"Named","isCustomTitle":true,"createdAt":"2026-01-01T00:00:00.000Z","updatedAt":"2026-01-01T01:00:00.000Z"}"#);
        let wire = [
            r#"{"type":"turn.prompt","time":1767225600000,"input":[{"type":"text","text":"Fix the bug"}]}"#,
            r#"{"type":"llm.request","time":1767225601000,"model":"kimi-k2"}"#,
            r#"{"type":"context.append_loop_event","time":1767225602000,"event":{"type":"tool.call","name":"Shell"}}"#,
            r#"{"type":"context.append_loop_event","time":1767225603000,"event":{"type":"step.end","finishReason":"tool_calls"}}"#,
            r#"{"type":"context.append_loop_event","time":1767225604000,"event":{"type":"content.part","part":{"type":"text","text":"Fixed "}}}"#,
            r#"{"type":"context.append_loop_event","time":1767225604000,"event":{"type":"content.part","part":{"type":"text","text":"it."}}}"#,
            r#"{"type":"context.append_loop_event","time":1767225605000,"event":{"type":"step.end","finishReason":"stop"}}"#,
            "not json",
        ]
        .join("\n");
        write(&sdir.join("agents").join("main").join("wire.jsonl"), &wire);
        // A sub-agent wire is not a session of its own.
        write(&sdir.join("agents").join("other").join("wire.jsonl"), &wire);
        // No state.json: warning, title from the first prompt, folder from the directory name.
        let bare = cur.join("wd_other-proj_0123456789").join("sess-2");
        write(&bare.join("agents").join("main").join("wire.jsonl"), r#"{"type":"turn.prompt","input":"Hello there"}"#);
        write(&leg.join("hash1").join("old-1").join("context.jsonl"), "{\"role\":\"user\",\"content\":\"Legacy ask\"}\n{\"role\":\"assistant\",\"content\":\"ok\"}\n{\"role\":\"user\",\"content\":\"<x>\"}\n");

        let sfs = SafeFs::new([tmp.path().to_path_buf()]);
        let mut cache = SessionCache::new();
        let out = read_kimi(&sfs, &cur, &leg, "", &mut cache).unwrap();
        assert_eq!(out.len(), 3);
        let a = out.iter().find(|s| s.id == "sess-1").unwrap();
        assert_eq!(a.origin.as_deref(), Some("kimi-code"));
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(a.workspace_roots, vec!["D:\\proj".to_string()]);
        assert_eq!(a.title.as_deref(), Some("Named"));
        assert_eq!(a.prompts, vec!["Fix the bug".to_string()]);
        assert_eq!(a.models.get("kimi-k2"), Some(&1));
        assert_eq!(a.tool_calls.get("Shell"), Some(&1));
        assert_eq!(a.assistant_messages, 2);
        assert_eq!(a.last_reply.as_deref(), Some("Fixed it."));
        assert_eq!(a.turn, Some(TurnState::Done));
        assert!(a.warnings.is_empty());
        let b = out.iter().find(|s| s.id == "sess-2").unwrap();
        assert_eq!(b.warnings, vec!["state.json missing or unreadable".to_string()]);
        assert_eq!(b.title.as_deref(), Some("Hello there"));
        assert_eq!(b.workspace_roots, vec!["other-proj".to_string()]);
        // The turn was never closed, but the file was written just now.
        assert_eq!(b.turn, Some(TurnState::Running));
        let c = out.iter().find(|s| s.id == "old-1").unwrap();
        assert_eq!(c.origin.as_deref(), Some("kimi-cli"));
        assert_eq!(c.prompts, vec!["Legacy ask".to_string()]);
        assert_eq!(c.assistant_messages, 1);
        assert_eq!(c.last_reply.as_deref(), Some("ok"));
        assert_eq!(c.turn, Some(TurnState::Done));
        // Served from the cache the second time.
        assert_eq!(read_kimi(&sfs, &cur, &leg, "", &mut cache).unwrap().len(), 3);

        let turns = kimi_turns(&sfs, &sdir.join("agents").join("main").join("wire.jsonl")).unwrap();
        assert_eq!(turns, vec![person("Fix the bug"), assistant("Fixed it.")]);
        let old = kimi_turns(&sfs, &leg.join("hash1").join("old-1").join("context.jsonl")).unwrap();
        assert_eq!(old.len(), 2);
    }

    /// Wire protocol 1.5 as Kimi Code 2.x writes it.
    #[test]
    fn kimi_code_v2_folder_tokens_and_closed_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let cur = tmp.path().join("kimi-code").join("sessions");
        let leg = tmp.path().join("kimi").join("sessions");
        let sdir = cur.join("wd_game_09ad10112358").join("session_a");
        write(&sdir.join("state.json"), r#"{"id":"session_a","version":2,"cwd":"d:/Repos/Game","createdAt":1793002973475,"updatedAt":1793004080659,"title":"Add the head look","titleKind":"replaceable","isCustomTitle":false}"#);
        let wire = [
            r#"{"type":"metadata","protocol_version":"1.5","created_at":1793002973000}"#,
            r#"{"type":"profile.bind","agentId":"main","modelAlias":"kimi-code/k3","systemPrompt":"You are Kimi.","environmentDisclosure":{"cwd":"d:\\Repos\\Game"},"time":1793002973100}"#,
            r#"{"message":{"message":{"role":"user","content":[{"type":"text","text":"Add the head look"}]}},"type":"agent.message.appended","time":1793002973200,"kind":"event"}"#,
            r#"{"type":"turn.prompt","input":[{"type":"text","text":"Add the head look"}],"origin":{"kind":"user"},"time":1793002973300}"#,
            r#"{"type":"context.append_message","message":{"role":"user","content":[{"type":"text","text":"Add the head look"}],"toolCalls":[]},"time":1793002973300}"#,
            r#"{"type":"llm.request","kind":"loop","provider":"kimi","model":"k3","modelAlias":"kimi-code/k3","time":1793002973400}"#,
            r#"{"type":"context.append_loop_event","event":{"type":"content.part","step":1,"stepUuid":"s1","part":{"type":"think","think":"hm"}},"time":1793002973500}"#,
            r#"{"type":"context.append_loop_event","event":{"type":"content.part","step":1,"stepUuid":"s1","part":{"type":"text","text":"Looking."}},"time":1793002973600}"#,
            r#"{"type":"context.append_loop_event","event":{"type":"tool.call","step":1,"name":"Read","args":{"path":"a.cs"}},"time":1793002973700}"#,
            r#"{"type":"context.append_loop_event","event":{"type":"step.end","step":1,"usage":{"inputOther":100,"output":20,"inputCacheRead":9000,"inputCacheCreation":5},"finishReason":"tool_use"},"time":1793002973800}"#,
            r#"{"type":"usage.record","model":"kimi-code/k3","usage":{"inputOther":100,"output":20,"inputCacheRead":9000,"inputCacheCreation":5},"usageScope":"turn","time":1793002973800}"#,
            r#"{"type":"llm.request","kind":"loop","provider":"kimi","model":"k3","time":1793002973900}"#,
            // A step that was cut off is billed, but its step.end carries no usage.
            r#"{"type":"usage.record","model":"kimi-code/k3","usage":{"inputOther":30,"output":4,"inputCacheRead":500,"inputCacheCreation":0},"usageScope":"turn","time":1793002974000}"#,
            r#"{"type":"context.append_loop_event","event":{"type":"step.end","step":2,"finishReason":"interrupted"},"time":1793002974000}"#,
            r#"{"type":"llm.request","kind":"loop","provider":"kimi","model":"k3","time":1793002974100}"#,
            r#"{"type":"context.append_loop_event","event":{"type":"content.part","step":3,"stepUuid":"s3","part":{"type":"text","text":"Done."}},"time":1793002974200}"#,
            r#"{"type":"context.append_loop_event","event":{"type":"step.end","step":3,"usage":{"inputOther":10,"output":1,"inputCacheRead":9100,"inputCacheCreation":0},"finishReason":"end_turn"},"time":1793002974300}"#,
            r#"{"type":"usage.record","model":"kimi-code/k3","usage":{"inputOther":10,"output":1,"inputCacheRead":9100,"inputCacheCreation":0},"usageScope":"turn","time":1793002974300}"#,
            r#"{"type":"turn.ended","agentId":"main","turnId":0,"reason":"completed","time":1793002974400}"#,
            // A finished background task is fed back as a prompt; nobody typed it.
            r#"{"type":"turn.prompt","input":[{"type":"text","text":"task bash-1 completed"}],"origin":{"kind":"task","taskId":"bash-1"},"time":1793002975000}"#,
            r#"{"type":"llm.request","kind":"loop","provider":"kimi","model":"k3","time":1793002975100}"#,
            r#"{"type":"context.append_loop_event","event":{"type":"step.end","step":1,"finishReason":"error"},"time":1793002975200}"#,
            r#"{"type":"turn.ended","agentId":"main","turnId":1,"reason":"failed","error":{"code":"provider.api_error","message":"You've reached your 5-hour usage limit.","name":"APIProviderQuotaExhaustedError","details":{"statusCode":429}},"time":1793002975300}"#,
        ]
        .join("\n");
        write(&sdir.join("agents").join("main").join("wire.jsonl"), &wire);
        // What the sub-agent spent is added to the conversation it worked for.
        let sub = [
            r#"{"type":"turn.prompt","input":[{"type":"text","text":"Explore the animations"}],"origin":{"kind":"system_trigger","name":"subagent"},"time":1793002973750}"#,
            r#"{"type":"context.append_loop_event","event":{"type":"step.end","step":1,"usage":{"inputOther":1000,"output":200,"inputCacheRead":70000,"inputCacheCreation":0},"finishReason":"end_turn"},"time":1793002973760}"#,
            r#"{"type":"usage.record","model":"kimi-code/k3","usage":{"inputOther":1000,"output":200,"inputCacheRead":70000,"inputCacheCreation":0},"usageScope":"turn","time":1793002973760}"#,
        ]
        .join("\n");
        write(&sdir.join("agents").join("agent-0").join("wire.jsonl"), &sub);

        let sfs = SafeFs::new([tmp.path().to_path_buf()]);
        let out = read_kimi(&sfs, &cur, &leg, "", &mut SessionCache::new()).unwrap();
        assert_eq!(out.len(), 1);
        let a = &out[0];
        assert_eq!(a.cwd.as_deref(), Some("d:/Repos/Game"));
        assert_eq!(a.workspace_roots, vec!["d:/Repos/Game".to_string()]);
        assert_eq!(a.started_at.as_deref(), Some("2026-10-26T08:22:53.000Z"));
        assert_eq!(a.title.as_deref(), Some("Add the head look"));
        assert_eq!((a.user_messages, a.assistant_messages), (1, 2));
        assert_eq!(a.prompts, vec!["Add the head look".to_string()]);
        assert_eq!(a.models.get("k3"), Some(&4));
        assert_eq!(a.tool_calls.get("Read"), Some(&1));
        // 125 + 34 + 11 of its own (cache reads left out) and 1200 of the sub-agent.
        assert_eq!(a.tokens, Some(1370));
        assert_eq!(a.last_reply.as_deref(), Some("Done."));
        assert_eq!(a.turn, Some(TurnState::Done));
        let limit = a.limit.as_ref().unwrap();
        assert_eq!(limit.text.as_deref(), Some("You've reached your 5-hour usage limit."));
        assert_eq!(limit.at, "2026-10-26T08:22:55.300Z");
        let turns = kimi_turns(&sfs, Path::new(&a.source_file)).unwrap();
        assert_eq!(turns, vec![person("Add the head look"), assistant("Looking.\n\nDone.")]);
    }

    #[test]
    fn folder_from_the_bound_profile_when_state_has_none() {
        let tmp = tempfile::tempdir().unwrap();
        let cur = tmp.path().join("sessions");
        let sdir = cur.join("wd_x_0123456789").join("session_b");
        write(&sdir.join("state.json"), r#"{"id":"session_b","version":2,"createdAt":1793002973475}"#);
        let wire = [
            r#"{"type":"profile.bind","agentId":"main","environmentDisclosure":{"cwd":"C:\\work\\x"},"time":1793002973100}"#,
            r#"{"type":"turn.prompt","input":[{"type":"text","text":"hi"}],"origin":{"kind":"user"},"time":1793002973300}"#,
            // Without usage records the totals on the steps are used.
            r#"{"type":"context.append_loop_event","event":{"type":"step.end","usage":{"inputOther":7,"output":3,"inputCacheRead":50,"inputCacheCreation":0},"finishReason":"end_turn"},"time":1793002973800}"#,
        ]
        .join("\n");
        write(&sdir.join("agents").join("main").join("wire.jsonl"), &wire);
        let sfs = SafeFs::new([tmp.path().to_path_buf()]);
        let out = read_kimi(&sfs, &cur, &tmp.path().join("none"), "", &mut SessionCache::new()).unwrap();
        assert_eq!(out[0].cwd.as_deref(), Some("C:\\work\\x"));
        assert_eq!(out[0].workspace_roots, vec!["C:\\work\\x".to_string()]);
        assert_eq!(out[0].tokens, Some(10));
        assert!(out[0].limit.is_none());
    }

    #[test]
    fn an_open_turn_is_running_only_while_fresh() {
        let mut s = empty_session("a", ToolId::Kimi, Path::new("wire.jsonl"));
        s.turn = Some(TurnState::Running);
        s.modified_at = iso_from_ms(1_700_000_000_000.0);
        let mut fresh = s.clone();
        settle(&mut fresh, 1_700_000_000_000.0 + STALE_MS - 1.0);
        assert_eq!(fresh.turn, Some(TurnState::Running));
        settle(&mut s, 1_700_000_000_000.0 + STALE_MS + 1.0);
        assert_eq!(s.turn, Some(TurnState::Done));
    }

    fn legacy_fixture(leg: &Path) -> PathBuf {
        let dir = leg.join("f567d3d5").join("685d8228");
        let prompt = serde_json::json!({"role": "_system_prompt", "content": "You are Kimi Code CLI.\nThe current working directory is `d:\\Repos\\web`. This should be considered as the project root."});
        // The context was compacted: only the last question is left of the two that were asked.
        write(
            &dir.join("context.jsonl"),
            &[
                prompt.to_string(),
                r#"{"role":"_checkpoint","id":0}"#.to_string(),
                r#"{"role":"user","content":[{"type":"text","text":"<system>Previous context has been compacted.</system>"}]}"#.to_string(),
                r#"{"role":"user","content":"Now the dark mode"}"#.to_string(),
                r#"{"role":"assistant","content":[{"type":"think","think":"hm"},{"type":"text","text":"Dark mode is in."}],"tool_calls":[]}"#.to_string(),
                r#"{"role":"_usage","token_count":6417}"#.to_string(),
            ]
            .join("\n"),
        );
        write(
            &dir.join("wire.jsonl"),
            &[
                r#"{"type": "metadata", "protocol_version": "1.10"}"#,
                r#"{"timestamp": 1783775937.25, "message": {"type": "TurnBegin", "payload": {"user_input": "Fix the home page"}}}"#,
                r#"{"timestamp": 1783775938.0, "message": {"type": "StepBegin", "payload": {"n": 1}}}"#,
                r#"{"timestamp": 1783775939.0, "message": {"type": "ContentPart", "payload": {"type": "think", "think": "hm", "encrypted": null}}}"#,
                r#"{"timestamp": 1783775940.0, "message": {"type": "ToolCall", "payload": {"type": "function", "id": "t1", "function": {"name": "ReadFile", "arguments": "{}"}, "extras": null}}}"#,
                r#"{"timestamp": 1783775940.5, "message": {"type": "ToolCallPart", "payload": {"arguments_part": "x"}}}"#,
                r#"{"timestamp": 1783775941.0, "message": {"type": "StatusUpdate", "payload": {"context_tokens": 12394, "token_usage": {"input_other": 2922, "output": 270, "input_cache_read": 9472, "input_cache_creation": 8}}}}"#,
                r#"{"timestamp": 1783775942.0, "message": {"type": "SubagentEvent", "payload": {"agent_id": "a8f", "event": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 500, "output": 100, "input_cache_read": 4000, "input_cache_creation": 0}}}}}}"#,
                r#"{"timestamp": 1783775943.0, "message": {"type": "ContentPart", "payload": {"type": "text", "text": "The home page is fixed."}}}"#,
                r#"{"timestamp": 1783775944.0, "message": {"type": "TurnEnd", "payload": {}}}"#,
                r#"{"timestamp": 1783779000.0, "message": {"type": "TurnBegin", "payload": {"user_input": [{"type": "text", "text": "Now the dark mode"}]}}}"#,
                r#"{"timestamp": 1783779001.0, "message": {"type": "ContentPart", "payload": {"type": "text", "text": "Dark mode is in."}}}"#,
                r#"{"timestamp": 1783779002.0, "message": {"type": "StatusUpdate", "payload": {"token_usage": {"input_other": 100, "output": 50, "input_cache_read": 9999, "input_cache_creation": 0}}}}"#,
                r#"{"timestamp": 1783779003.5, "message": {"type": "TurnEnd", "payload": {}}}"#,
            ]
            .join("\n"),
        );
        write(&dir.join("state.json"), r#"{"version":1,"custom_title":"Home page","archived":false}"#);
        // A helper's context and a start where nothing was said are not conversations.
        write(&dir.join("subagents").join("a8f").join("context.jsonl"), "{\"role\":\"user\",\"content\":\"Explore the views\"}\n{\"role\":\"assistant\",\"content\":\"found\"}\n");
        write(&leg.join("f567d3d5").join("empty-1").join("context.jsonl"), &prompt.to_string());
        dir
    }

    #[test]
    fn kimi_cli_wire_gives_every_turn_folder_and_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        let leg = tmp.path().join("kimi").join("sessions");
        let dir = legacy_fixture(&leg);
        let sfs = SafeFs::new([tmp.path().to_path_buf()]);
        let out = read_kimi(&sfs, &tmp.path().join("none"), &leg, "", &mut SessionCache::new()).unwrap();
        assert_eq!(out.len(), 1, "{:?}", out.iter().map(|s| &s.id).collect::<Vec<_>>());
        let a = &out[0];
        assert_eq!(a.id, "685d8228");
        assert_eq!(a.origin.as_deref(), Some("kimi-cli"));
        assert_eq!(a.cwd.as_deref(), Some("d:\\Repos\\web"));
        assert_eq!(a.workspace_roots, vec!["d:\\Repos\\web".to_string()]);
        assert_eq!(a.title.as_deref(), Some("Home page"));
        assert_eq!(a.prompts, vec!["Fix the home page".to_string(), "Now the dark mode".to_string()]);
        assert_eq!((a.user_messages, a.assistant_messages), (2, 2));
        assert_eq!(a.tool_calls.get("ReadFile"), Some(&1));
        assert_eq!(a.tool_calls.len(), 1);
        // 3200 + 150 of its own and 600 of the helper; cache reads left out.
        assert_eq!(a.tokens, Some(3950));
        assert_eq!(a.last_reply.as_deref(), Some("Dark mode is in."));
        assert_eq!(a.last_reply_at.as_deref(), Some("2026-07-11T14:10:01.000Z"));
        assert_eq!(a.started_at.as_deref(), Some("2026-07-11T13:18:57.250Z"));
        assert_eq!(a.ended_at.as_deref(), Some("2026-07-11T14:10:03.500Z"));
        assert_eq!(a.turn, Some(TurnState::Done));
        // Kimi CLI never wrote the model into a session.
        assert!(a.models.is_empty());
        assert_eq!(a.source_file, dir.join("wire.jsonl").to_string_lossy());
        let turns = kimi_turns(&sfs, Path::new(&a.source_file)).unwrap();
        assert_eq!(turns, vec![person("Fix the home page"), assistant("The home page is fixed."), person("Now the dark mode"), assistant("Dark mode is in.")]);
    }

    #[test]
    fn a_session_copied_into_kimi_code_is_listed_once() {
        let tmp = tempfile::tempdir().unwrap();
        let cur = tmp.path().join("kimi-code").join("sessions");
        let leg = tmp.path().join("kimi").join("sessions");
        let old = legacy_fixture(&leg);
        let sdir = cur.join("wd_web_835478319916").join("ses_685d8228");
        write(
            &sdir.join("state.json"),
            r#"{"createdAt":"2026-07-11T23:16:47.109Z","updatedAt":"2026-07-11T23:16:47.109Z","title":"Home page","isCustomTitle":true,"custom":{"imported_from_kimi_cli":true,"kimi_cli_session_id":"685d8228","kimi_cli_wire_protocol":"1.10"}}"#,
        );
        let wire = [
            r#"{"type":"metadata","protocol_version":"1.0","created_at":1783811807109}"#,
            r#"{"type":"context.append_message","message":{"role":"user","content":[{"type":"text","text":"<system>Previous context has been compacted.</system>"}],"toolCalls":[]}}"#,
            r#"{"type":"context.append_message","message":{"role":"user","content":[{"type":"text","text":"Now the dark mode"}],"toolCalls":[]}}"#,
            r#"{"type":"context.append_message","message":{"role":"assistant","content":[{"type":"think","think":"hm"}],"toolCalls":[{"type":"function","id":"t1","function":{"name":"ReadFile","arguments":"{}"}}]}}"#,
            r#"{"type":"context.append_message","message":{"role":"tool","content":[{"type":"text","text":"file text"}],"toolCalls":[],"toolCallId":"t1"}}"#,
            r#"{"type":"context.append_message","message":{"role":"assistant","content":[{"type":"think","think":"hm"},{"type":"text","text":"Dark mode is in."}],"toolCalls":[]}}"#,
        ]
        .join("\n");
        let copy = sdir.join("agents").join("main").join("wire.jsonl");
        write(&copy, &wire);

        let sfs = SafeFs::new([tmp.path().to_path_buf()]);
        let mut cache = SessionCache::new();
        let out = read_kimi(&sfs, &cur, &leg, "", &mut cache).unwrap();
        assert_eq!(out.len(), 1, "{:?}", out.iter().map(|s| &s.id).collect::<Vec<_>>());
        let a = &out[0];
        // The id `kimi -S` resumes, with everything the original knows.
        assert_eq!(a.id, "ses_685d8228");
        assert_eq!(a.origin.as_deref(), Some("kimi-code"));
        assert_eq!(a.title.as_deref(), Some("Home page"));
        assert_eq!(a.cwd.as_deref(), Some("d:\\Repos\\web"));
        assert_eq!(a.workspace_roots, vec!["d:\\Repos\\web".to_string()]);
        assert_eq!(a.prompts, vec!["Fix the home page".to_string(), "Now the dark mode".to_string()]);
        assert_eq!((a.user_messages, a.assistant_messages), (2, 2));
        assert_eq!(a.tokens, Some(3950));
        assert_eq!(a.last_reply.as_deref(), Some("Dark mode is in."));
        assert_eq!(a.started_at.as_deref(), Some("2026-07-11T13:18:57.250Z"));
        assert_eq!(a.turn, Some(TurnState::Done));
        assert_eq!(a.source_file, old.join("wire.jsonl").to_string_lossy());
        assert_eq!(read_kimi(&sfs, &cur, &leg, "", &mut cache).unwrap().len(), 1);

        // The original is gone: the copy is read from the messages it kept.
        fs::remove_dir_all(&leg).unwrap();
        let out = read_kimi(&sfs, &cur, &leg, "", &mut SessionCache::new()).unwrap();
        assert_eq!(out.len(), 1);
        let b = &out[0];
        assert_eq!(b.id, "ses_685d8228");
        assert_eq!(b.prompts, vec!["Now the dark mode".to_string()]);
        assert_eq!((b.user_messages, b.assistant_messages), (1, 1));
        assert_eq!(b.tool_calls.get("ReadFile"), Some(&1));
        assert_eq!(b.last_reply.as_deref(), Some("Dark mode is in."));
        assert_eq!(b.workspace_roots, vec!["web".to_string()]);
        assert_eq!(b.tokens, None);
        assert_eq!(b.turn, Some(TurnState::Done));
        assert_eq!(b.source_file, copy.to_string_lossy());
        assert_eq!(kimi_turns(&sfs, &copy).unwrap(), vec![person("Now the dark mode"), assistant("Dark mode is in.")]);
    }
}
