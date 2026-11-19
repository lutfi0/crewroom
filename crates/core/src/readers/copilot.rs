//! GitHub Copilot CLI (npm @github/copilot). Each conversation is a folder
//! ~/.copilot/session-state/<session-id>/ with events.jsonl (one JSON event per line: session.start,
//! user.message, assistant.message, tool.execution_start, ..., session.shutdown), workspace.yaml (folder,
//! summary or name) and, for sessions that VS Code opened, vscode.metadata.json. Only session-state is read;
//! the sibling config, settings, logs, ide and pkg folders are never opened.
//!
//! Token usage, by version: 1.0.1xx writes a `session.usage_record` event per model call; every version
//! writes per-model totals of the run in `session.shutdown` (`modelMetrics`); 1.0.3x also puts
//! `outputTokens` on each assistant.message. A session that never got an answer has none of these.
//!
//! Copilot Chat inside VS Code (and VS Code Insiders) is a second source. VS Code keeps one file per chat in
//! `<User>/workspaceStorage/<hash>/chatSessions/` (the `workspace.json` beside that folder names the project)
//! and, for windows without a folder, in `<User>/globalStorage/emptyWindowChatSessions/`. Two layouts, both
//! "version 3" of the same object (sessionId, creationDate, customTitle, requests[]):
//! - `<id>.json`: the whole object, rewritten on every save (VS Code up to early 2026).
//! - `<id>.jsonl`: a log of changes to that object (`chat.useLogSessionStorage`, the default since). Each line
//!   is `{kind, k, v, i}`: 0 = the whole object, 1 = set the value at path `k`, 2 = append `v` to the array
//!   at `k` after cutting it to length `i`, 3 = delete the value at `k`. Replaying the lines gives the object.
//! A request holds what was typed (`message.text`), the model (`modelId`), who answered (`agent`), the answer
//! as a list of parts (text, thinking, tool calls, edits, ...) and `modelState` (0 pending, 1 complete,
//! 2 cancelled, 3 failed, 4 waiting for the person). Only the chatSessions folders and the workspace.json
//! files are opened; the state databases in the same folders are not.
//!
//! Tokens of these chats: VS Code stores `promptTokens`/`completionTokens` of the latest model call only
//! (it feeds the context-window meter), which is not what a request used. Whole-request totals exist only
//! as `modelTotals`, which few sessions have; without them the token count stays empty.
use super::common::*;
use crate::launch::is_safe_id;
use crate::model::{Limit, Session, ToolId, Turn as TurnState};
use crate::redact::redact_home;
use crate::safe_fs::SafeFs;
use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Copilot];

/// A turn with no event for this long is treated as finished (the tool may have been closed).
const STALE_MS: i64 = 15 * 60 * 1000;

fn session_state(home: &Path) -> PathBuf {
    home.join(".copilot").join("session-state")
}

/// Folders and files this reader may open (added to the read allow-list). For VS Code that is each
/// chatSessions folder and the workspace.json beside it, never the whole storage folder.
pub fn roots(home: &Path) -> Vec<PathBuf> {
    let mut out = vec![session_state(home)];
    for (dir, workspace) in chat_dirs(home) {
        out.push(dir);
        out.extend(workspace);
    }
    out
}

fn name_of(p: Option<&Path>) -> String {
    p.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The last `n` characters of a text.
fn tail(text: &str, n: usize) -> String {
    text.chars().rev().take(n).collect::<Vec<_>>().into_iter().rev().collect()
}

/// Every conversation of these tools on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, _groups: &mut GroupCache) -> Result<Vec<Session>> {
    let root = session_state(home_dir);
    let now = chrono::Utc::now().timestamp_millis();
    let mut out = Vec::new();
    for file in fs.list_files(&root, true, Some(&|n: &str| n == "events.jsonl")) {
        // Only <root>/<session>/events.jsonl; deeper copies (checkpoints, files) are not sessions.
        if file.parent().and_then(|p| p.parent()) != Some(root.as_path()) {
            continue;
        }
        let s = read_cached(fs, &file, files, || read_session(fs, &file, home, now))?;
        if s.user_messages > 0 || s.assistant_messages > 0 {
            out.push(s);
        }
    }
    out.extend(read_chats(fs, home_dir, home, files, now));
    Ok(out)
}

// ---- Copilot Chat in VS Code -------------------------------------------------------------------

const CHAT_ORIGIN: &str = "vscode-chat";

/// Put before the chat's own id, so it can never be taken for a CLI session id (and never resumed as one).
const CHAT_ID_PREFIX: &str = "vscode-chat-";

/// The `User` folders of VS Code and VS Code Insiders on this operating system.
fn code_user_dirs(home: &Path) -> Vec<PathBuf> {
    let base = if cfg!(windows) {
        home.join("AppData").join("Roaming")
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        home.join(".config")
    };
    ["Code", "Code - Insiders"].iter().map(|name| base.join(name).join("User")).collect()
}

/// Every folder that can hold chat files, with the workspace.json that names its project (none for the
/// chats of a window without a folder). Only folder names are looked at here; nothing is opened.
fn chat_dirs(home: &Path) -> Vec<(PathBuf, Option<PathBuf>)> {
    let mut out = Vec::new();
    for user in code_user_dirs(home) {
        out.push((user.join("globalStorage").join("emptyWindowChatSessions"), None));
        let Ok(entries) = std::fs::read_dir(user.join("workspaceStorage")) else { continue };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().map_or(false, |t| t.is_dir()))
            .map(|e| e.path().join("chatSessions"))
            .filter(|p| std::fs::symlink_metadata(p).map_or(false, |m| m.is_dir()))
            .collect();
        found.sort();
        for dir in found {
            let workspace = dir.with_file_name("workspace.json");
            out.push((dir, Some(workspace)));
        }
    }
    out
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

/// The project folder a workspace.json names (`{"folder":"file:///d%3A/proj"}`). A multi-folder
/// workspace or a remote one (WSL, SSH) has no local folder here.
fn workspace_folder(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    let p = percent_decode(v["folder"].as_str()?.strip_prefix("file://")?);
    let bytes = p.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[2] == b':' && bytes[1].is_ascii_alphabetic() {
        let drive = (bytes[1] as char).to_ascii_uppercase();
        let sep = if cfg!(windows) { "\\" } else { "/" };
        return Some(format!("{drive}:{}", p[3..].replace('/', sep)));
    }
    p.starts_with('/').then_some(p)
}

fn is_chat_file(file: &Path) -> bool {
    matches!(name_of(file.parent()).as_str(), "chatSessions" | "emptyWindowChatSessions")
}

fn read_chats(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, now_ms: i64) -> Vec<Session> {
    let mut out: Vec<Session> = Vec::new();
    for (dir, workspace) in chat_dirs(home_dir) {
        let found = fs.list_files(&dir, false, Some(&|n: &str| n.ends_with(".jsonl") || n.ends_with(".json")));
        // workspace.json is opened only when a chat of this folder has to be read again.
        let folder = std::cell::OnceCell::new();
        for file in &found {
            // VS Code reads the log first and the old file only without one; so does this.
            if file.extension().map_or(false, |e| e == "json") && found.contains(&file.with_extension("jsonl")) {
                continue;
            }
            let project = || folder.get_or_init(|| workspace.as_ref().and_then(|w| fs.read_text(w).ok()).and_then(|t| workspace_folder(&t))).clone();
            // A broken chat file is skipped; it must not hide the other conversations.
            let Ok(mut s) = read_cached(fs, file, files, || read_chat(fs, file, home, project())) else { continue };
            if s.user_messages == 0 && s.assistant_messages == 0 {
                continue;
            }
            settle(&mut s, now_ms);
            // VS Code copies chats when a window changes workspace: keep the copy that changed last.
            match out.iter_mut().find(|o| o.id == s.id) {
                Some(old) if old.modified_at < s.modified_at => *old = s,
                Some(_) => {}
                None => out.push(s),
            }
        }
    }
    out
}

/// An answer still marked as running in a file that stopped changing was cut off (VS Code was closed).
fn settle(s: &mut Session, now_ms: i64) {
    let fresh = s.modified_at.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(false, |t| now_ms - t.timestamp_millis() < STALE_MS);
    if s.turn == Some(TurnState::Running) && !fresh {
        s.turn = Some(TurnState::Done);
    }
}

fn step<'a>(v: &'a mut Value, key: &Value) -> Option<&'a mut Value> {
    match key {
        Value::String(k) => v.get_mut(k.as_str()),
        Value::Number(n) => v.get_mut(n.as_u64()? as usize),
        _ => None,
    }
}

/// Applies one line of a chat log to the object built so far. A line that does not fit is ignored.
fn apply_entry(state: &mut Value, mut e: Value) -> Option<()> {
    let kind = e["kind"].as_u64()?;
    if kind == 0 {
        *state = e["v"].take();
        return Some(());
    }
    let path = e["k"].as_array()?.clone();
    let (last, parents) = path.split_last()?;
    let mut at = state;
    for key in parents {
        at = step(at, key)?;
    }
    match kind {
        // Set, or delete (which VS Code does by storing nothing at that place).
        1 | 3 => {
            let v = if kind == 1 { e["v"].take() } else { Value::Null };
            match last {
                Value::String(k) => {
                    at.as_object_mut()?.insert(k.clone(), v);
                }
                _ => {
                    let i = last.as_u64()? as usize;
                    let list = at.as_array_mut()?;
                    if i < list.len() {
                        list[i] = v;
                    } else if i == list.len() {
                        list.push(v);
                    }
                }
            }
        }
        // Append to a list; with `i`, everything from that index on is dropped first.
        2 => {
            let slot = match last {
                Value::String(k) => at.as_object_mut()?.entry(k.clone()).or_insert(Value::Null),
                _ => step(at, last)?,
            };
            if !slot.is_array() {
                *slot = Value::Array(vec![]);
            }
            let list = slot.as_array_mut()?;
            if let Some(i) = e["i"].as_u64() {
                list.truncate(i as usize);
            }
            if let Value::Array(more) = e["v"].take() {
                list.extend(more);
            }
        }
        _ => {}
    }
    Some(())
}

/// The chat object of a file, in either layout.
fn chat_object(fs: &SafeFs, file: &Path) -> Result<Value> {
    if file.extension().map_or(false, |e| e == "jsonl") {
        let mut state = Value::Null;
        for line in fs.lines(file)? {
            if let Some(e) = parse_line(&line) {
                apply_entry(&mut state, e);
            }
        }
        return Ok(state);
    }
    Ok(serde_json::from_str(&fs.read_text(file)?)?)
}

fn requests_of(chat: &Value) -> &[Value] {
    chat["requests"].as_array().map_or(&[], Vec::as_slice)
}

/// Requests that VS Code keeps but does not show in the conversation.
fn is_hidden(r: &Value) -> bool {
    r["isHidden"].as_bool() == Some(true) || r["hiddenFromTranscript"].as_bool() == Some(true)
}

/// True when the participant that answered a request comes from the Copilot extension.
fn is_copilot_agent(agent: &Value) -> bool {
    let ext = agent["extensionId"]["value"].as_str().unwrap_or("").to_lowercase();
    ext == "github.copilot-chat" || ext == "github.copilot" || agent["id"].as_str().map_or(false, |id| id.starts_with("github.copilot."))
}

/// What the person typed. Very old files keep the text itself under `message`.
fn request_text(r: &Value) -> &str {
    r["message"]["text"].as_str().or_else(|| r["message"].as_str()).unwrap_or("").trim()
}

fn response_parts(r: &Value) -> &[Value] {
    r["response"].as_array().map_or(&[], Vec::as_slice)
}

/// The name shown for a file or symbol link inside an answer.
fn reference_name(part: &Value) -> Option<String> {
    let target = &part["inlineReference"];
    if let Some(n) = str_of(&part["name"]).or_else(|| str_of(&target["name"])) {
        return Some(n.to_string());
    }
    let path = str_of(&target["path"]).or_else(|| str_of(&target["uri"]["path"]))?;
    path.rsplit('/').next().filter(|n| !n.is_empty()).map(String::from)
}

/// The answer text of a request: the text parts and the names of the links between them. Thinking, tool
/// calls, edits and progress notes are left out.
fn reply_text(r: &Value) -> String {
    let mut out = String::new();
    let mut gap = false;
    for p in response_parts(r) {
        let piece = match p["kind"].as_str() {
            None => p["value"].as_str().or_else(|| p.as_str()).map(String::from),
            Some("markdownContent") => p["content"]["value"].as_str().map(String::from),
            Some("inlineReference") => reference_name(p).map(|n| format!("`{n}`")),
            _ => None,
        };
        // A part that is only a code fence wraps a file edit, which is not text.
        match piece.filter(|t| !t.is_empty() && t.trim() != "```") {
            Some(t) => {
                if gap && !out.is_empty() {
                    out.truncate(out.trim_end().len());
                    out.push_str("\n\n");
                    out.push_str(t.trim_start());
                } else {
                    out.push_str(&t);
                }
                gap = false;
            }
            // Something else stood between two pieces of text (a tool call, an edit): start a new paragraph.
            None => gap = true,
        }
    }
    out.trim().to_string()
}

/// The model that answered a request. `copilot/` is the vendor of the built-in models and is dropped, so
/// the names match the CLI's. For "auto" the model VS Code picked is used.
fn request_model(r: &Value) -> Option<String> {
    let id = str_of(&r["modelId"]).map(|m| m.strip_prefix("copilot/").unwrap_or(m));
    if let Some(m) = id.filter(|m| *m != "auto") {
        return Some(m.to_string());
    }
    let result = &r["result"];
    response_parts(r)
        .iter()
        .find(|p| p["kind"].as_str() == Some("autoModeResolution"))
        .and_then(|p| str_of(&p["resolvedModel"]))
        .or_else(|| str_of(&result["metadata"]["resolvedModel"]))
        // The label under the answer, like "Claude Haiku 4.5 • 0.3x".
        .or_else(|| str_of(&result["details"]).and_then(|d| d.split('\u{2022}').next()).map(str::trim).filter(|d| !d.is_empty()))
        .map(String::from)
}

/// Tokens of a request, known only when it carries totals for the whole request (`modelTotals`).
fn request_tokens(r: &Value) -> Option<u64> {
    let totals = r["modelTotals"].as_array().filter(|t| !t.is_empty())?;
    let n = |v: &Value| v.as_f64().filter(|x| *x > 0.0).unwrap_or(0.0) as u64;
    Some(totals.iter().map(|t| n(&t["inputTokens"]).saturating_sub(n(&t["cachedTokens"])) + n(&t["outputTokens"])).sum())
}

fn read_chat(fs: &SafeFs, file: &Path, home: &str, folder: Option<String>) -> Result<Session> {
    let chat = chat_object(fs, file)?;
    let stem = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let id = str_of(&chat["sessionId"]).unwrap_or(&stem);
    let mut s = empty_session(&format!("{CHAT_ID_PREFIX}{id}"), ToolId::Copilot, file);
    s.origin = Some(CHAT_ORIGIN.into());
    if let Some(f) = folder {
        s.workspace_roots = vec![f.clone()];
        s.cwd = Some(f);
    }
    let requests = requests_of(&chat);
    // A chat answered only by another extension's participant is not a Copilot conversation: it is
    // returned empty, which the caller drops.
    let agents: Vec<&Value> = requests.iter().map(|r| &r["agent"]).filter(|a| a.is_object()).collect();
    if !agents.is_empty() && !agents.iter().any(|a| is_copilot_agent(a)) {
        return Ok(s);
    }
    track_time(&mut s, iso(&chat["creationDate"]).as_deref());
    let mut tokens: Option<u64> = None;
    let mut first_line: Option<String> = None;
    for r in requests.iter().filter(|r| !is_hidden(r)) {
        let asked = iso(&r["timestamp"]);
        let answered = iso(&r["modelState"]["completedAt"]).or_else(|| iso(&r["responseTimestamp"])).or_else(|| asked.clone());
        track_time(&mut s, asked.as_deref());
        track_time(&mut s, answered.as_deref());
        let text = request_text(r);
        if !text.is_empty() {
            if first_line.is_none() {
                first_line = text.lines().next().map(|l| redact_home(l, home));
            }
            add_prompt(&mut s, text, home);
        }
        bump(&mut s.models, request_model(r).as_deref());
        for p in response_parts(r).iter().filter(|p| matches!(p["kind"].as_str(), Some("toolInvocationSerialized" | "toolInvocation"))) {
            bump(&mut s.tool_calls, str_of(&p["toolId"]));
        }
        if let Some(n) = request_tokens(r) {
            *tokens.get_or_insert(0) += n;
        }
        if let Some(v) = str_of(&r["agent"]["extensionVersion"]) {
            s.tool_version = Some(v.to_string());
        }
        let reply = reply_text(r);
        let error = if r["result"]["errorDetails"].is_object() { &r["result"]["errorDetails"] } else { &r["responseErrorDetails"] };
        let code = error["code"].as_str().unwrap_or("").to_lowercase();
        if error["isQuotaExceeded"].as_bool() == Some(true) || error["isRateLimited"].as_bool() == Some(true) || code.contains("quota") || code.contains("ratelimit") {
            s.limit = Some(Limit { at: answered.clone().unwrap_or_default(), resets_at: None, text: None });
        } else if !reply.is_empty() {
            s.limit = None;
        }
        if !reply.is_empty() {
            s.assistant_messages += 1;
            s.last_reply = Some(tail(&reply, 500));
            s.last_reply_at = answered;
        }
        // Pending, or waiting for the person to confirm or answer a question.
        let open = matches!(r["modelState"]["value"].as_u64(), Some(0 | 4));
        s.turn = Some(if open { TurnState::Running } else { TurnState::Done });
    }
    // The old layout also stores when the last message was sent.
    if s.user_messages > 0 {
        track_time(&mut s, iso(&chat["lastMessageDate"]).as_deref());
    }
    s.tokens = tokens.filter(|t| *t > 0);
    // The name the person or VS Code gave the chat; otherwise VS Code shows the first line typed.
    let named = str_of(&chat["customTitle"]).or_else(|| str_of(&chat["computedTitle"])).map(String::from);
    let title = named.or(first_line);
    s.title = title.map(|t| t.trim().chars().take(80).collect::<String>()).filter(|t| !t.is_empty());
    Ok(s)
}

fn chat_turns(fs: &SafeFs, file: &Path) -> Result<Vec<Turn>> {
    let chat = chat_object(fs, file)?;
    let mut out = Vec::new();
    for r in requests_of(&chat).iter().filter(|r| !is_hidden(r)) {
        let text = request_text(r);
        if !text.is_empty() {
            out.push(Turn { role: "person".into(), text: text.to_string() });
        }
        let reply = reply_text(r);
        if !reply.is_empty() {
            out.push(Turn { role: "assistant".into(), text: reply });
        }
    }
    Ok(out)
}

/// Value of a top-level `key: value` line of workspace.yaml.
fn yaml_value(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(key).and_then(|r| r.strip_prefix(':')) {
            let v = rest.trim().trim_matches(|c| c == '"' || c == '\'').trim();
            if v.is_empty() || v == "|" || v == ">" || v == "|-" || v == ">-" {
                return None;
            }
            return Some(v.to_string());
        }
    }
    None
}

/// Tokens of a `usage` object (one model call, or one model's total for a run). `inputTokens` already
/// holds the cache writes and `outputTokens` the reasoning; tokens read back from the cache are left out.
fn usage_tokens(u: &Value) -> u64 {
    let n = |k: &str| u[k].as_f64().filter(|v| *v > 0.0).unwrap_or(0.0) as u64;
    n("inputTokens").saturating_sub(n("cacheReadTokens")) + n("outputTokens")
}

fn read_session(fs: &SafeFs, file: &Path, home: &str, now_ms: i64) -> Result<Session> {
    let dir = file.parent().unwrap_or(file);
    let mut s = empty_session(&name_of(Some(dir)), ToolId::Copilot, file);
    s.origin = Some(if fs.exists(&dir.join("vscode.metadata.json")) { "vscode" } else { "cli" }.into());
    let mut summary = None;
    if let Ok(text) = fs.read_text(&dir.join("workspace.yaml")) {
        s.cwd = yaml_value(&text, "cwd");
        // Newer versions keep the conversation's name under `name`, older ones under `summary`.
        summary = yaml_value(&text, "name").or_else(|| yaml_value(&text, "summary"));
        track_time(&mut s, yaml_value(&text, "created_at").and_then(|t| iso_text(&t)).as_deref());
    }
    let mut state: Option<TurnState> = None;
    // The model answering right now, and every model named anywhere (for sessions without an answer).
    let mut model: Option<String> = None;
    let mut named: Vec<String> = Vec::new();
    // Tokens of the current run (start to shutdown), counted three ways; the fullest one is used.
    let (mut calls, mut outputs, mut total) = (0u64, 0u64, 0u64);
    for line in fs.lines(file)? {
        let Some(j) = parse_line(&line) else { continue };
        let at = iso(&j["timestamp"]);
        track_time(&mut s, at.as_deref());
        let d = &j["data"];
        match j["type"].as_str().unwrap_or("") {
            "session.start" => {
                if s.cwd.is_none() {
                    s.cwd = str_of(&d["context"]["cwd"]).map(String::from);
                }
                if let Some(v) = str_of(&d["copilotVersion"]) {
                    s.tool_version = Some(v.to_string());
                }
                if let Some(m) = str_of(&d["selectedModel"]) {
                    model = Some(m.to_string());
                    named.push(m.to_string());
                }
            }
            // "auto" is not a model; the choice made for it follows in session.auto_mode_resolved.
            "session.model_change" => {
                if let Some(m) = str_of(&d["newModel"]).filter(|m| *m != "auto") {
                    model = Some(m.to_string());
                }
            }
            "session.auto_mode_resolved" => {
                if let Some(m) = str_of(&d["chosenModel"]) {
                    model = Some(m.to_string());
                }
            }
            "session.usage_record" => calls += usage_tokens(&d["usage"]),
            "session.shutdown" => {
                if let Some(m) = str_of(&d["currentModel"]) {
                    named.push(m.to_string());
                }
                let metrics: u64 = d["modelMetrics"].as_object().map_or(0, |o| o.values().map(|m| usage_tokens(&m["usage"])).sum());
                total += metrics.max(calls).max(outputs);
                (calls, outputs) = (0, 0);
                state = Some(TurnState::Done);
            }
            "user.message" => {
                let text = d["content"].as_str().unwrap_or("").trim();
                if !text.is_empty() {
                    add_prompt(&mut s, text, home);
                    state = Some(TurnState::Running);
                }
            }
            "assistant.turn_start" => state = Some(TurnState::Running),
            "assistant.turn_end" | "abort" => state = Some(TurnState::Done),
            "assistant.message" => {
                // One event per model call, also when it only asks for tools.
                bump(&mut s.models, str_of(&d["model"]).or(model.as_deref()));
                outputs += d["outputTokens"].as_u64().unwrap_or(0);
                let text = d["content"].as_str().unwrap_or("").trim();
                if !text.is_empty() {
                    s.assistant_messages += 1;
                    s.last_reply = Some(text.chars().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect());
                    s.last_reply_at = at.clone();
                    // An answer after a quota error means the limit is no longer in the way.
                    s.limit = None;
                }
            }
            "tool.execution_start" => {
                bump(&mut s.tool_calls, str_of(&d["toolName"]));
                state = Some(TurnState::Running);
            }
            "tool.execution_complete" => {
                if let Some(m) = str_of(&d["model"]) {
                    named.push(m.to_string());
                }
            }
            "session.error" => {
                let ty = d["errorType"].as_str().unwrap_or("").to_lowercase();
                let msg = d["message"].as_str().unwrap_or("").to_lowercase();
                if ty.contains("quota") || ty.contains("rate") || msg.contains("quota exceeded") || msg.contains("rate limit") {
                    s.limit = Some(Limit { at: at.clone().unwrap_or_default(), resets_at: None, text: None });
                }
                state = Some(TurnState::Done);
            }
            _ => {}
        }
    }
    for m in named {
        s.models.entry(m).or_insert(1);
    }
    // A run that was not shut down (still open, or closed hard) has no totals: use what its events say.
    total += calls.max(outputs);
    s.tokens = (total > 0).then_some(total);
    if s.title.is_none() {
        let t = summary.or_else(|| s.prompts.first().cloned());
        s.title = t.map(|t| t.chars().take(80).collect());
    }
    if let Some(c) = &s.cwd {
        s.workspace_roots = vec![c.clone()];
    }
    // Be conservative: a turn counts as running only while the file is still fresh.
    let fresh = s.ended_at.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(false, |t| now_ms - t.timestamp_millis() < STALE_MS);
    s.turn = state.map(|st| if st == TurnState::Running && !fresh { TurnState::Done } else { st });
    Ok(s)
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    if is_chat_file(Path::new(&s.source_file)) {
        return chat_turns(fs, Path::new(&s.source_file));
    }
    let mut out: Vec<Turn> = Vec::new();
    for line in fs.lines(Path::new(&s.source_file))? {
        let Some(j) = parse_line(&line) else { continue };
        let role = match j["type"].as_str() {
            Some("user.message") => "person",
            Some("assistant.message") => "assistant",
            _ => continue,
        };
        let text = j["data"]["content"].as_str().unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if role == "assistant" && last.role == "assistant" => {
                last.text.push_str("\n\n");
                last.text.push_str(text);
            }
            _ => out.push(Turn { role: role.into(), text: text.to_string() }),
        }
    }
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can. Only CLI sessions can:
/// no command reopens a chat of the VS Code panel.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if tool != ToolId::Copilot || id.starts_with(CHAT_ID_PREFIX) || !is_safe_id(id) {
        return None;
    }
    Some(format!("copilot --resume={id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn ev(ty: &str, ts: &str, data: &str) -> String {
        format!(r#"{{"type":"{ty}","timestamp":"{ts}","data":{data}}}"#)
    }

    fn fixture(tmp: &Path) -> PathBuf {
        let root = tmp.join(".copilot").join("session-state");
        let a = root.join("sess-a");
        write(&a.join("workspace.yaml"), "id: sess-a\ncwd: D:\\proj\nsummary: Named chat\ncreated_at: 2026-01-01T00:00:00.000Z\n");
        let lines = [
            ev("session.start", "2026-01-01T00:00:00.000Z", r#"{"sessionId":"sess-a","copilotVersion":"1.2.3","selectedModel":"gpt-x","context":{"cwd":"D:\\other"}}"#),
            ev("user.message", "2026-01-01T00:00:01.000Z", r#"{"content":"Fix the bug"}"#),
            ev("assistant.turn_start", "2026-01-01T00:00:02.000Z", r#"{"turnId":"0"}"#),
            ev("session.error", "2026-01-01T00:00:03.000Z", r#"{"errorType":"quota","message":"Quota exceeded."}"#),
            ev("assistant.message", "2026-01-01T00:00:04.000Z", r#"{"content":"","toolRequests":[{"name":"view"}]}"#),
            ev("tool.execution_start", "2026-01-01T00:00:05.000Z", r#"{"toolName":"view"}"#),
            ev("tool.execution_complete", "2026-01-01T00:00:06.000Z", r#"{"model":"gpt-y","success":true}"#),
            ev("assistant.message", "2026-01-01T00:00:07.000Z", r#"{"content":"Part one."}"#),
            ev("assistant.message", "2026-01-01T00:00:08.000Z", r#"{"content":"Fixed it."}"#),
            ev("assistant.turn_end", "2026-01-01T00:00:09.000Z", r#"{"turnId":"0"}"#),
            ev("session.shutdown", "2026-01-01T00:00:09.000Z", r#"{"shutdownType":"routine","modelMetrics":{"gpt-x":{"requests":{"count":3},"usage":{"inputTokens":1000,"outputTokens":50,"cacheReadTokens":400,"cacheWriteTokens":100,"reasoningTokens":5}}},"currentModel":"gpt-x"}"#),
            "this is not json".to_string(),
            "[1,2]".to_string(),
        ]
        .join("\n");
        write(&a.join("events.jsonl"), &lines);
        write(&a.join("vscode.metadata.json"), "{}");
        // Nested copies are not sessions.
        write(&a.join("files").join("events.jsonl"), &ev("user.message", "2026-01-01T00:00:01.000Z", r#"{"content":"nested"}"#));
        // Running: last event is a user message. No workspace.yaml: cwd and title from events.
        let b = root.join("sess-b");
        write(&b.join("events.jsonl"), &[ev("session.start", "2026-01-02T00:00:00.000Z", r#"{"context":{"cwd":"D:\\b"}}"#), ev("user.message", "2026-01-02T00:00:01.000Z", r#"{"content":"Hello there"}"#)].join("\n"));
        // Empty session and a folder without history.
        write(&root.join("sess-c").join("events.jsonl"), &ev("session.start", "2026-01-03T00:00:00.000Z", r#"{}"#));
        write(&root.join("sess-d").join("workspace.yaml"), "id: sess-d\n");
        root
    }

    #[test]
    fn reads_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fixture(tmp.path());
        let sfs = SafeFs::new(roots(tmp.path()));
        let mut cache = SessionCache::new();
        let mut groups = GroupCache::new();
        let out = read(&sfs, tmp.path(), "", &mut cache, &mut groups).unwrap();
        assert_eq!(out.len(), 2);
        let a = out.iter().find(|s| s.id == "sess-a").unwrap();
        assert_eq!(a.tool, ToolId::Copilot);
        assert_eq!(a.origin.as_deref(), Some("vscode"));
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(a.workspace_roots, vec!["D:\\proj".to_string()]);
        assert_eq!(a.title.as_deref(), Some("Named chat"));
        assert_eq!(a.tool_version.as_deref(), Some("1.2.3"));
        assert_eq!(a.prompts, vec!["Fix the bug".to_string()]);
        assert_eq!((a.user_messages, a.assistant_messages), (1, 2));
        assert_eq!(a.tool_calls.get("view"), Some(&1));
        // One count per model call (three assistant events); the tool's model is only named.
        assert_eq!((a.models.get("gpt-x"), a.models.get("gpt-y")), (Some(&3), Some(&1)));
        // Input without the cache reads, plus output.
        assert_eq!(a.tokens, Some(650));
        assert_eq!(a.last_reply.as_deref(), Some("Fixed it."));
        assert_eq!(a.last_reply_at.as_deref(), Some("2026-01-01T00:00:08.000Z"));
        assert_eq!(a.started_at.as_deref(), Some("2026-01-01T00:00:00.000Z"));
        assert_eq!(a.ended_at.as_deref(), Some("2026-01-01T00:00:09.000Z"));
        assert_eq!(a.turn, Some(TurnState::Done));
        // The quota error was followed by an answer.
        assert!(a.limit.is_none());
        assert!(a.modified_at.is_some());
        assert_eq!(a.source_file, root.join("sess-a").join("events.jsonl").to_string_lossy());
        let b = out.iter().find(|s| s.id == "sess-b").unwrap();
        assert_eq!(b.origin.as_deref(), Some("cli"));
        assert_eq!(b.title.as_deref(), Some("Hello there"));
        assert_eq!(b.workspace_roots, vec!["D:\\b".to_string()]);
        assert_eq!(b.tokens, None);
        // Old timestamps: not running any more.
        assert_eq!(b.turn, Some(TurnState::Done));
        // Served from the cache the second time.
        assert_eq!(read(&sfs, tmp.path(), "", &mut cache, &mut groups).unwrap().len(), 2);
    }

    #[test]
    fn running_turn_and_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fixture(tmp.path());
        let sfs = SafeFs::new(roots(tmp.path()));
        let b = root.join("sess-b").join("events.jsonl");
        let at = chrono::DateTime::parse_from_rfc3339("2026-01-02T00:00:01.000Z").unwrap().timestamp_millis();
        assert_eq!(read_session(&sfs, &b, "", at + 60_000).unwrap().turn, Some(TurnState::Running));
        assert_eq!(read_session(&sfs, &b, "", at + STALE_MS + 1).unwrap().turn, Some(TurnState::Done));
        let q = root.join("sess-q").join("events.jsonl");
        write(&q, &[ev("user.message", "2026-01-04T00:00:00.000Z", r#"{"content":"hi"}"#), ev("session.error", "2026-01-04T00:00:01.000Z", r#"{"errorType":"quota","message":"Quota exceeded."}"#)].join("\n"));
        let s = read_session(&sfs, &q, "", 0).unwrap();
        assert_eq!(s.limit.as_ref().map(|l| l.at.as_str()), Some("2026-01-04T00:00:01.000Z"));
        assert_eq!(s.turn, Some(TurnState::Done));
    }

    #[test]
    fn tokens_from_usage_records_shutdown_totals_and_output_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".copilot").join("session-state");
        let sfs = SafeFs::new(roots(tmp.path()));
        let call = |ts: &str, input: u64, output: u64, read: u64| ev("session.usage_record", ts, &format!(r#"{{"usage":{{"model":"m","inputTokens":{input},"outputTokens":{output},"cacheReadTokens":{read},"cacheWriteTokens":7,"reasoningTokens":1}}}}"#));
        // 1.0.1xx: one record per call. The shutdown total of the same run is not added again, and
        // the calls of a second run that is still open count too.
        let new = root.join("new").join("events.jsonl");
        write(
            &new,
            &[
                ev("session.start", "2026-01-01T00:00:00.000Z", r#"{"copilotVersion":"1.0.112"}"#),
                ev("session.model_change", "2026-01-01T00:00:00.000Z", r#"{"newModel":"auto"}"#),
                ev("session.auto_mode_resolved", "2026-01-01T00:00:00.000Z", r#"{"chosenModel":"picked"}"#),
                ev("user.message", "2026-01-01T00:00:01.000Z", r#"{"content":"hi"}"#),
                call("2026-01-01T00:00:02.000Z", 100, 10, 0),
                ev("assistant.message", "2026-01-01T00:00:02.000Z", r#"{"content":"","toolRequests":[{"name":"view"}]}"#),
                call("2026-01-01T00:00:03.000Z", 200, 20, 150),
                ev("assistant.message", "2026-01-01T00:00:03.000Z", r#"{"model":"named","content":"Hello"}"#),
                ev("session.shutdown", "2026-01-01T00:00:04.000Z", r#"{"modelMetrics":{"picked":{"usage":{"inputTokens":300,"outputTokens":30,"cacheReadTokens":150}}},"currentModel":"named"}"#),
                ev("session.start", "2026-01-02T00:00:00.000Z", r#"{}"#),
                call("2026-01-02T00:00:01.000Z", 40, 2, 0),
            ]
            .join("\n"),
        );
        let s = read_session(&sfs, &new, "", 0).unwrap();
        assert_eq!(s.tokens, Some(110 + 70 + 42));
        assert_eq!((s.models.get("picked"), s.models.get("named"), s.models.get("auto")), (Some(&1), Some(&1), None));
        // 1.0.3x closed hard: only the output count on each answer is known.
        let old = root.join("old").join("events.jsonl");
        write(&old, &[ev("user.message", "2026-01-01T00:00:01.000Z", r#"{"content":"hi"}"#), ev("assistant.message", "2026-01-01T00:00:02.000Z", r#"{"content":"a","outputTokens":12}"#), ev("assistant.message", "2026-01-01T00:00:03.000Z", r#"{"content":"b","outputTokens":8}"#)].join("\n"));
        assert_eq!(read_session(&sfs, &old, "", 0).unwrap().tokens, Some(20));
        // Stopped before any answer, shut down with empty totals: nothing to count.
        let none = root.join("none").join("events.jsonl");
        write(&none, &[ev("user.message", "2026-01-01T00:00:01.000Z", r#"{"content":"hi"}"#), ev("abort", "2026-01-01T00:00:02.000Z", r#"{"reason":"user initiated"}"#), ev("session.shutdown", "2026-01-01T00:00:03.000Z", r#"{"modelMetrics":{}}"#)].join("\n"));
        let s = read_session(&sfs, &none, "", 0).unwrap();
        assert_eq!((s.tokens, s.last_reply.clone(), s.models.len()), (None, None, 0));
    }

    #[test]
    fn title_from_name_in_newer_workspace_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".copilot").join("session-state").join("sess-n");
        write(&dir.join("workspace.yaml"), "id: sess-n\ncwd: D:\\proj\nname: Renamed chat\nuser_named: true\nsummary_count: 0\n");
        write(&dir.join("events.jsonl"), &ev("user.message", "2026-01-01T00:00:01.000Z", r#"{"content":"First request"}"#));
        let sfs = SafeFs::new(roots(tmp.path()));
        let s = read_session(&sfs, &dir.join("events.jsonl"), "", 0).unwrap();
        assert_eq!(s.title.as_deref(), Some("Renamed chat"));
    }

    #[test]
    fn missing_root_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let sfs = SafeFs::new(roots(tmp.path()));
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn turns_join_assistant_parts() {
        let tmp = tempfile::tempdir().unwrap();
        fixture(tmp.path());
        let sfs = SafeFs::new(roots(tmp.path()));
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        let a = out.iter().find(|s| s.id == "sess-a").unwrap();
        let t = turns(&sfs, a).unwrap();
        assert_eq!(t, vec![Turn { role: "person".into(), text: "Fix the bug".into() }, Turn { role: "assistant".into(), text: "Part one.\n\nFixed it.".into() }]);
    }

    // ---- Copilot Chat in VS Code ----

    fn agent(ext: &str, id: &str) -> Value {
        json!({"extensionId": {"value": ext}, "extensionVersion": "0.37.1", "id": id, "name": "agent", "metadata": {}})
    }

    fn copilot() -> Value {
        agent("GitHub.copilot-chat", "github.copilot.editsAgent")
    }

    /// One workspace with a chat in the old layout, one in the log layout, and chats that are not listed.
    fn chat_fixture(home: &Path) -> PathBuf {
        let user = code_user_dirs(home).remove(0);
        let ws = user.join("workspaceStorage").join("abc123");
        write(&ws.join("workspace.json"), r#"{"folder":"file:///d%3A/My%20Proj/app"}"#);
        write(&ws.join("state.vscdb"), "not a chat");
        let dir = ws.join("chatSessions");
        // Old layout: the whole object.
        let old = json!({
            "version": 3,
            "sessionId": "11111111-aaaa",
            "creationDate": 1_700_000_000_000_i64,
            "lastMessageDate": 1_700_000_060_000_i64,
            "customTitle": "Header layout",
            "responderUsername": "GitHub Copilot",
            "requests": [{
                "requestId": "request_1",
                "message": {"text": "Remove the line under the header", "parts": [{"kind": "text", "text": "Remove the line under the header"}]},
                "agent": copilot(),
                "timestamp": 1_700_000_060_000_i64,
                "modelId": "copilot/gpt-5.2-codex",
                "modelState": {"value": 1, "completedAt": 1_700_000_090_000_i64},
                "result": {"details": "GPT-5.2-Codex \u{2022} 1x", "metadata": {"promptTokens": 5000, "outputTokens": 40}, "usage": {"promptTokens": 5000, "completionTokens": 40}},
                "response": [
                    {"kind": "mcpServersStarting", "didStartServerIds": []},
                    {"kind": "thinking", "value": "Inspecting the header", "id": "t1"},
                    {"kind": "toolInvocationSerialized", "toolId": "copilot_readFile", "toolCallId": "c1", "isComplete": true, "pastTenseMessage": {"value": "Read Header.tsx"}},
                    {"value": "I will edit ", "supportThemeIcons": false},
                    {"kind": "inlineReference", "inlineReference": {"path": "/d:/My Proj/app/src/Header.tsx", "scheme": "file"}},
                    {"value": ".", "supportThemeIcons": false},
                    {"kind": "toolInvocationSerialized", "toolId": "copilot_applyPatch", "toolCallId": "c2", "isComplete": true},
                    {"value": "\n```\n"},
                    {"kind": "codeblockUri", "uri": {"path": "/d:/My Proj/app/src/Header.tsx"}, "isEdit": true},
                    {"kind": "textEditGroup", "uri": {"path": "/d:/My Proj/app/src/Header.tsx"}, "edits": [], "done": true},
                    {"value": "\n```\n"},
                    {"value": "The line is gone."}
                ]
            }]
        });
        write(&dir.join("11111111-aaaa.json"), &old.to_string());
        // Log layout: the object, then changes to it. The answer is rewritten from index 1 on.
        let log = [
            json!({"kind": 0, "v": {"version": 3, "sessionId": "22222222-bbbb", "creationDate": 1_700_100_000_000_i64, "responderUsername": "", "requests": [], "pendingRequests": [], "inputState": {"inputText": "draft"}}}),
            json!({"kind": 1, "k": ["responderUsername"], "v": "GitHub Copilot"}),
            json!({"kind": 1, "k": ["customTitle"], "v": "Agent setup"}),
            json!({"kind": 2, "k": ["requests"], "v": [{
                "requestId": "request_a",
                "message": {"text": "@workspace explain the setup\nin short", "parts": []},
                "agent": copilot(),
                "timestamp": 1_700_100_010_000_i64,
                "modelId": "copilot/auto",
                "modelState": {"value": 0},
                "promptTokens": 37000,
                "completionTokens": 2500,
                "response": [{"kind": "autoModeResolution", "resolvedModel": "gpt-5.3-codex"}, {"value": "Draft that is replaced"}]
            }]}),
            json!({"kind": 2, "k": ["requests", 0, "response"], "i": 1, "v": [{"kind": "toolInvocationSerialized", "toolId": "run_in_terminal"}, {"value": "It has two parts."}]}),
            json!({"kind": 1, "k": ["requests", 0, "result"], "v": {"details": "GPT-5.3-Codex \u{2022} 1x"}}),
            json!({"kind": 1, "k": ["requests", 0, "modelState"], "v": {"value": 1, "completedAt": 1_700_100_040_000_i64}}),
            json!({"kind": 1, "k": ["requests", 0, "modelTotals"], "v": [{"model": "gpt-5.3-codex", "inputTokens": 1000, "cachedTokens": 400, "outputTokens": 50}]}),
            json!({"kind": 2, "k": ["requests"], "v": [{
                "requestId": "request_b",
                "message": {"text": "And the tests?", "parts": []},
                "agent": copilot(),
                "timestamp": 1_700_100_100_000_i64,
                "modelId": "copilot/claude-sonnet-4.5",
                "modelState": {"value": 0},
                "response": []
            }]}),
            json!({"kind": 3, "k": ["customTitle"]}),
            json!({"kind": 1, "k": ["customTitle"], "v": "Agent setup, renamed"}),
        ]
        .map(|e| e.to_string())
        .join("\n");
        write(&dir.join("22222222-bbbb.jsonl"), &format!("{log}\nnot json\n"));
        // An older copy of the same chat: the log wins.
        write(&dir.join("22222222-bbbb.json"), &json!({"version": 3, "sessionId": "22222222-bbbb", "creationDate": 1, "requests": [{"message": {"text": "stale"}, "response": [{"value": "stale"}]}]}).to_string());
        // Opened but never used: no requests.
        write(&dir.join("33333333-cccc.jsonl"), &json!({"kind": 0, "v": {"version": 3, "sessionId": "33333333-cccc", "creationDate": 1_700_200_000_000_i64, "requests": []}}).to_string());
        // Answered by another extension's participant only.
        let other = json!({"version": 3, "sessionId": "44444444-dddd", "creationDate": 1_700_300_000_000_i64, "requests": [{"message": {"text": "hi"}, "agent": agent("acme.other-chat", "acme.helper"), "timestamp": 1_700_300_000_000_i64, "response": [{"value": "hello"}]}]});
        write(&dir.join("44444444-dddd.json"), &other.to_string());
        write(&dir.join("broken.json"), "{ not json");
        // A window without a folder, and the oldest shape: text under `message`, no model, no state.
        let empty_window = json!({"sessionId": "55555555-eeee", "creationDate": 1_700_400_000_000_i64, "computedTitle": "Old chat", "requests": [{"message": "What is a monad?", "isCanceled": true, "response": [{"value": "A monoid in the category of endofunctors."}]}]});
        write(&user.join("globalStorage").join("emptyWindowChatSessions").join("55555555-eeee.json"), &empty_window.to_string());
        dir
    }

    fn read_all(home: &Path) -> (SafeFs, Vec<Session>) {
        let sfs = SafeFs::new(roots(home));
        let out = read(&sfs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        (sfs, out)
    }

    #[test]
    fn chat_old_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = chat_fixture(tmp.path());
        let (_, out) = read_all(tmp.path());
        let a = out.iter().find(|s| s.id == "vscode-chat-11111111-aaaa").unwrap();
        assert_eq!((a.tool, a.origin.as_deref()), (ToolId::Copilot, Some("vscode-chat")));
        assert_eq!(a.title.as_deref(), Some("Header layout"));
        let folder = if cfg!(windows) { "D:\\My Proj\\app" } else { "D:/My Proj/app" };
        assert_eq!(a.cwd.as_deref(), Some(folder));
        assert_eq!(a.workspace_roots, vec![folder.to_string()]);
        assert_eq!(a.prompts, vec!["Remove the line under the header".to_string()]);
        assert_eq!((a.user_messages, a.assistant_messages), (1, 1));
        assert_eq!(a.models.get("gpt-5.2-codex"), Some(&1));
        assert_eq!((a.tool_calls.get("copilot_readFile"), a.tool_calls.get("copilot_applyPatch")), (Some(&1), Some(&1)));
        // Text and link names only: no thinking, no tool output, no empty code fences around the edit.
        assert_eq!(a.last_reply.as_deref(), Some("I will edit `Header.tsx`.\n\nThe line is gone."));
        assert_eq!(a.last_reply_at.as_deref(), Some("2023-11-14T22:14:50.000Z"));
        assert_eq!(a.started_at.as_deref(), Some("2023-11-14T22:13:20.000Z"));
        assert_eq!(a.ended_at.as_deref(), Some("2023-11-14T22:14:50.000Z"));
        assert_eq!(a.turn, Some(TurnState::Done));
        assert_eq!(a.tool_version.as_deref(), Some("0.37.1"));
        // The stored figures describe the last model call only: not a total, so nothing is reported.
        assert_eq!(a.tokens, None);
        assert_eq!(a.source_file, dir.join("11111111-aaaa.json").to_string_lossy());
    }

    #[test]
    fn chat_log_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = chat_fixture(tmp.path());
        let (sfs, out) = read_all(tmp.path());
        let b = out.iter().find(|s| s.id == "vscode-chat-22222222-bbbb").unwrap();
        assert_eq!(b.source_file, dir.join("22222222-bbbb.jsonl").to_string_lossy());
        assert_eq!(b.title.as_deref(), Some("Agent setup, renamed"));
        assert_eq!(b.prompts, vec!["@workspace explain the setup in short".to_string(), "And the tests?".to_string()]);
        assert_eq!((b.user_messages, b.assistant_messages), (2, 1));
        // "auto" is replaced by the model that was picked.
        assert_eq!((b.models.get("gpt-5.3-codex"), b.models.get("claude-sonnet-4.5"), b.models.get("auto")), (Some(&1), Some(&1), None));
        assert_eq!(b.tool_calls.get("run_in_terminal"), Some(&1));
        assert_eq!(b.last_reply.as_deref(), Some("It has two parts."));
        assert_eq!(b.last_reply_at.as_deref(), Some("2023-11-16T02:00:40.000Z"));
        assert_eq!(b.started_at.as_deref(), Some("2023-11-16T02:00:00.000Z"));
        assert_eq!(b.ended_at.as_deref(), Some("2023-11-16T02:01:40.000Z"));
        // Whole-request totals: input without the cached part, plus output.
        assert_eq!(b.tokens, Some(650));
        // The second request is pending and the file was just written.
        assert_eq!(b.turn, Some(TurnState::Running));
        let mut later = b.clone();
        settle(&mut later, chrono::Utc::now().timestamp_millis() + STALE_MS + 1000);
        assert_eq!(later.turn, Some(TurnState::Done));
        let t = turns(&sfs, b).unwrap();
        assert_eq!(
            t,
            vec![
                Turn { role: "person".into(), text: "@workspace explain the setup\nin short".into() },
                Turn { role: "assistant".into(), text: "It has two parts.".into() },
                Turn { role: "person".into(), text: "And the tests?".into() },
            ]
        );
        assert_eq!(resume(ToolId::Copilot, &b.id), None);
    }

    #[test]
    fn chat_title_falls_back_to_first_line() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = code_user_dirs(tmp.path()).remove(0).join("workspaceStorage").join("h").join("chatSessions");
        let log = [
            json!({"kind": 0, "v": {"version": 3, "sessionId": "s", "creationDate": 1_700_000_000_000_i64, "requests": []}}),
            json!({"kind": 2, "k": ["requests"], "v": [{"message": {"text": "First line\nsecond line"}, "timestamp": 1_700_000_001_000_i64, "modelState": {"value": 4}, "response": []}]}),
        ]
        .map(|e| e.to_string())
        .join("\n");
        write(&dir.join("s.jsonl"), &log);
        let (_, out) = read_all(tmp.path());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title.as_deref(), Some("First line"));
        // No workspace.json: no folder. Waiting for the person counts as running.
        assert_eq!((out[0].cwd.clone(), out[0].turn), (None, Some(TurnState::Running)));
        assert_eq!((out[0].models.len(), out[0].tokens, out[0].last_reply.clone()), (0, None, None));
    }

    #[test]
    fn chat_listing_skips_empty_foreign_and_broken_files() {
        let tmp = tempfile::tempdir().unwrap();
        chat_fixture(tmp.path());
        fixture(tmp.path());
        let sfs = SafeFs::new(roots(tmp.path()));
        let mut cache = SessionCache::new();
        let mut groups = GroupCache::new();
        let out = read(&sfs, tmp.path(), "", &mut cache, &mut groups).unwrap();
        let mut ids: Vec<&str> = out.iter().map(|s| s.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, vec!["sess-a", "sess-b", "vscode-chat-11111111-aaaa", "vscode-chat-22222222-bbbb", "vscode-chat-55555555-eeee"]);
        // The oldest shape, from a window without a folder.
        let e = out.iter().find(|s| s.id == "vscode-chat-55555555-eeee").unwrap();
        assert_eq!((e.title.as_deref(), e.cwd.clone(), e.turn), (Some("Old chat"), None, Some(TurnState::Done)));
        assert_eq!((e.prompts.clone(), e.assistant_messages, e.models.len()), (vec!["What is a monad?".to_string()], 1, 0));
        // Every readable chat file is cached, also the ones that are not listed; the broken one is not.
        assert_eq!(cache.keys().filter(|f| is_chat_file(f)).count(), 5);
        assert_eq!(read(&sfs, tmp.path(), "", &mut cache, &mut groups).unwrap().len(), 5);
    }

    #[test]
    fn chat_roots_are_only_the_chat_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = chat_fixture(tmp.path());
        let ws = dir.parent().unwrap();
        // A workspace that never had a chat is not opened at all.
        let quiet = ws.with_file_name("nochat");
        write(&quiet.join("workspace.json"), r#"{"folder":"file:///d%3A/quiet"}"#);
        let sfs = SafeFs::new(roots(tmp.path()));
        assert!(sfs.is_allowed(&dir.join("11111111-aaaa.json")));
        assert!(sfs.is_allowed(&ws.join("workspace.json")));
        assert!(!sfs.is_allowed(&ws.join("state.vscdb")));
        assert!(!sfs.is_allowed(&quiet.join("workspace.json")));
        assert!(!sfs.is_allowed(&ws.parent().unwrap().parent().unwrap().join("globalStorage").join("state.vscdb")));
        assert!(!sfs.is_allowed(&ws.parent().unwrap().parent().unwrap().join("settings.json")));
    }

    #[test]
    fn chat_log_entries() {
        let mut v = Value::Null;
        // Lines before the first whole object, and lines that point nowhere, change nothing.
        assert_eq!(apply_entry(&mut v, json!({"kind": 1, "k": ["a"], "v": 1})), None);
        apply_entry(&mut v, json!({"kind": 0, "v": {"a": {"list": [1, 2, 3]}}}));
        apply_entry(&mut v, json!({"kind": 2, "k": ["a", "list"], "v": [4]}));
        apply_entry(&mut v, json!({"kind": 2, "k": ["a", "list"], "i": 1, "v": [9, 8]}));
        apply_entry(&mut v, json!({"kind": 2, "k": ["a", "list"], "i": 2}));
        apply_entry(&mut v, json!({"kind": 2, "k": ["a", "new"], "v": ["x"]}));
        apply_entry(&mut v, json!({"kind": 1, "k": ["a", "list", 0], "v": "first"}));
        apply_entry(&mut v, json!({"kind": 1, "k": ["b"], "v": true}));
        apply_entry(&mut v, json!({"kind": 3, "k": ["b"]}));
        assert_eq!(apply_entry(&mut v, json!({"kind": 1, "k": ["missing", "x"], "v": 1})), None);
        assert_eq!(v, json!({"a": {"list": ["first", 9], "new": ["x"]}, "b": null}));
        // A later whole object replaces everything (VS Code rewrites the log to compact it).
        apply_entry(&mut v, json!({"kind": 0, "v": {"fresh": true}}));
        assert_eq!(v, json!({"fresh": true}));
    }

    #[test]
    fn chat_model_names_and_limit() {
        assert_eq!(request_model(&json!({"modelId": "copilot/gpt-4.1"})).as_deref(), Some("gpt-4.1"));
        assert_eq!(request_model(&json!({"modelId": "ollama/Ollama/qwen3-coder:latest"})).as_deref(), Some("ollama/Ollama/qwen3-coder:latest"));
        assert_eq!(request_model(&json!({"modelId": "copilot/auto", "result": {"metadata": {"resolvedModel": "gpt-5.3-codex"}}})).as_deref(), Some("gpt-5.3-codex"));
        assert_eq!(request_model(&json!({"modelId": "copilot/auto", "result": {"details": "Claude Haiku 4.5 \u{2022} 0.3x"}})).as_deref(), Some("Claude Haiku 4.5"));
        assert_eq!(request_model(&json!({"modelId": "copilot/auto"})), None);
        assert_eq!(workspace_folder(r#"{"folder":"vscode-remote://wsl%2Bubuntu/mnt/c/x"}"#), None);
        assert_eq!(workspace_folder(r#"{"workspace":"file:///d%3A/a.code-workspace"}"#), None);
        assert_eq!(workspace_folder(r#"{"folder":"file:///home/me/proj"}"#).as_deref(), Some("/home/me/proj"));
        let tmp = tempfile::tempdir().unwrap();
        let dir = code_user_dirs(tmp.path()).remove(0).join("workspaceStorage").join("h").join("chatSessions");
        let request = |n: i64, result: Value, response: Value| json!({"message": {"text": "go"}, "timestamp": 1_700_000_000_000_i64 + n, "modelState": {"value": 3, "completedAt": 1_700_000_001_000_i64 + n}, "result": result, "response": response});
        let quota = json!({"errorDetails": {"message": "Quota reached", "isQuotaExceeded": true}});
        write(&dir.join("q.json"), &json!({"version": 3, "sessionId": "q", "creationDate": 1_700_000_000_000_i64, "requests": [request(0, quota.clone(), json!([]))]}).to_string());
        write(&dir.join("r.json"), &json!({"version": 3, "sessionId": "r", "creationDate": 1_700_000_000_000_i64, "requests": [request(0, quota, json!([])), request(5000, json!({}), json!([{"value": "Done."}]))]}).to_string());
        let (_, out) = read_all(tmp.path());
        let q = out.iter().find(|s| s.id == "vscode-chat-q").unwrap();
        assert_eq!(q.limit.as_ref().map(|l| l.at.as_str()), Some("2023-11-14T22:13:21.000Z"));
        // An answer after the limit clears it.
        assert!(out.iter().find(|s| s.id == "vscode-chat-r").unwrap().limit.is_none());
    }

    #[test]
    fn resume_command() {
        assert_eq!(resume(ToolId::Copilot, "23841ebd-f478-47af-94b0-b40c4aab5580").as_deref(), Some("copilot --resume=23841ebd-f478-47af-94b0-b40c4aab5580"));
        assert_eq!(resume(ToolId::Copilot, "a b; rm"), None);
        assert_eq!(resume(ToolId::Copilot, ""), None);
        assert_eq!(resume(ToolId::Codex, "abc"), None);
        assert_eq!(resume(ToolId::Copilot, "vscode-chat-23841ebd-f478-47af-94b0-b40c4aab5580"), None);
    }
}
