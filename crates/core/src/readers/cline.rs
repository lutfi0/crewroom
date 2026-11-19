//! Reader for Cline and Roo Code.
//!
//! Formats handled (read-only):
//! - Cline SDK / CLI (also written by the VS Code build): `~/.cline/data/sessions/<id>/<id>.json`
//!   (metadata) plus `<id>.messages.json` (Anthropic-style messages with `ts`).
//! - Classic extension tasks in VS Code `globalStorage/<extension>/tasks/<taskId>/`:
//!   `api_conversation_history.json` (conversation), `ui_messages.json` (timeline with `ts`),
//!   `task_metadata.json` (models). Extensions: `saoudrizwan.claude-dev` (Cline) and
//!   `rooveterinaryinc.roo-cline` (Roo Code), in VS Code and its forks.
//! Only the task folders are on the allow-list, never settings or secrets next to them.
//!
//! Token usage: the SDK format keeps session totals in the metadata file (`metadata.usage`, and
//! `metadata.aggregateUsage` which also covers sub-agents); classic tasks keep them per request in
//! the `api_req_started` entries of `ui_messages.json` (`tokensIn`, `tokensOut`, `cacheWrites`,
//! `cacheReads`). Both list cache tokens apart from the input, and cache reads are not counted.
use super::common::*;
use crate::model::{Limit, Session, ToolId, Turn as TurnState};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Cline, ToolId::Roo];

const CLINE_EXT: &str = "saoudrizwan.claude-dev";
const ROO_EXT: &str = "rooveterinaryinc.roo-cline";
/// A conversation counts as running only if its file changed this recently (ms).
const FRESH_MS: f64 = 120_000.0;

static BLOCK: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)^<(?:task|feedback|user_message|answer|user_input)(?:\s[^>]*)?>\s*(.*?)\s*(?:</(?:task|feedback|user_message|answer|user_input)>)?\s*$").unwrap());
static CWD: Lazy<Regex> = Lazy::new(|| Regex::new(r"# Current (?:Working|Workspace) Directory \((.+?)\)").unwrap());
static THINK: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<thinking>.*?</thinking>").unwrap());
static RESULT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<(?:result|question)>\s*(.*?)\s*</(?:result|question)>").unwrap());
static TOOL_TAG: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"<(read_file|write_to_file|replace_in_file|apply_diff|execute_command|list_files|search_files|list_code_definition_names|browser_action|use_mcp_server|access_mcp_resource|ask_followup_question|attempt_completion|new_task|plan_mode_respond|act_mode_respond|switch_mode|insert_content|search_and_replace|codebase_search|fetch_instructions|new_rule|load_mcp_documentation|condense|web_fetch|use_skill|update_todo_list|run_slash_command)>",
    )
    .unwrap()
});
static LIMIT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)rate.?limit|\b429\b|quota|usage limit|too many requests|insufficient.{0,12}(credits|balance)").unwrap());

fn home_candidates(home: &Path) -> Vec<PathBuf> {
    // Application-data folders of VS Code and the forks that run these extensions.
    let apps = ["Code", "Code - Insiders", "VSCodium", "Cursor", "Windsurf", "Windsurf - Next", "Trae", "Positron", "Antigravity"];
    let base = if cfg!(windows) {
        home.join("AppData").join("Roaming")
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        home.join(".config")
    };
    let mut out = Vec::new();
    for app in apps {
        for ext in [CLINE_EXT, ROO_EXT] {
            out.push(base.join(app).join("User").join("globalStorage").join(ext).join("tasks"));
        }
    }
    out.push(home.join(".cline").join("data").join("sessions"));
    out
}

/// Folders this reader may open (added to the read allow-list).
pub fn roots(home: &Path) -> Vec<PathBuf> {
    home_candidates(home).into_iter().filter(|p| p.is_dir()).collect()
}

fn name_of(p: Option<&Path>) -> String {
    p.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn is_session_file(n: &str) -> bool {
    n == "api_conversation_history.json" || n.ends_with(".messages.json")
}

/// Every conversation of these tools on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, _groups: &mut GroupCache) -> Result<Vec<Session>> {
    let mut out = Vec::new();
    for root in roots(home_dir) {
        for file in fs.list_files(&root, true, Some(&|n: &str| is_session_file(n))) {
            let s = read_cached(fs, &file, files, || Ok(read_one(fs, &file, home)))?;
            if s.user_messages > 0 || s.assistant_messages > 0 {
                out.push(s);
            }
        }
    }
    Ok(out)
}

fn is_new(file: &Path) -> bool {
    name_of(Some(file)).ends_with(".messages.json")
}

fn tool_of(file: &Path) -> ToolId {
    let p = file.to_string_lossy().to_lowercase();
    if p.contains("roo-cline") {
        ToolId::Roo
    } else {
        ToolId::Cline
    }
}

/// "vscode", "cursor", ... from `<app>/User/globalStorage/...`.
fn fork_of(file: &Path) -> Option<String> {
    let comps: Vec<String> = file.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let i = comps.iter().position(|c| c == "globalStorage")?;
    let app = comps.get(i.checked_sub(2)?)?;
    Some(match app.as_str() {
        "Code" => "vscode".to_string(),
        other => other.to_lowercase().replace(' ', "-"),
    })
}

fn json_of(fs: &SafeFs, file: &Path) -> Option<Value> {
    serde_json::from_str::<Value>(&fs.read_text(file).ok()?).ok()
}

fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

fn fresh(fs: &SafeFs, file: &Path) -> bool {
    fs.stat(file).map(|(m, _)| now_ms() - m < FRESH_MS).unwrap_or(false)
}

/// Task ids are often a millisecond timestamp, alone or followed by `_suffix`.
fn id_time(id: &str) -> Option<String> {
    let digits: String = id.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() == 13 {
        iso_from_ms(digits.parse::<f64>().ok()?)
    } else {
        None
    }
}

/// Input, output and cache-write tokens of a usage object under the three given keys.
fn tokens_of(u: &Value, keys: [&str; 3]) -> u64 {
    keys.iter().map(|k| u[*k].as_f64().filter(|v| *v > 0.0).unwrap_or(0.0) as u64).sum()
}

/// What one message holds, reduced to what Crewroom needs.
#[derive(Default)]
struct Parsed {
    person: Vec<String>,
    assistant: Option<String>,
    tools: Vec<String>,
    cwd: Option<String>,
}

fn parts(content: &Value) -> Vec<Value> {
    match content {
        Value::String(s) => vec![serde_json::json!({"type":"text","text":s})],
        Value::Array(a) => a.clone(),
        _ => vec![],
    }
}

fn clean_assistant(text: &str) -> String {
    let t = THINK.replace_all(text, "").into_owned();
    if let Some(m) = TOOL_TAG.find(&t) {
        let (before, tool) = (t[..m.start()].trim().to_string(), &t[m.start()..]);
        if let Some(c) = RESULT.captures(tool) {
            return format!("{}\n{}", before, &c[1]).trim().to_string();
        }
        return before;
    }
    t.trim().to_string()
}

fn parse_message(role: &str, content: &Value) -> Parsed {
    let mut p = Parsed::default();
    let mut texts = Vec::new();
    let mut tool_result = false;
    for part in parts(content) {
        match part["type"].as_str().unwrap_or("") {
            "text" => {
                let t = part["text"].as_str().unwrap_or("").trim().to_string();
                if t.is_empty() {
                    continue;
                }
                if role == "user" {
                    if let Some(c) = CWD.captures(&t) {
                        if p.cwd.is_none() {
                            p.cwd = Some(c[1].trim().to_string());
                        }
                    }
                    if t.starts_with('[') {
                        tool_result = true; // the plain text after it is the tool's output
                    }
                    if t.starts_with("<environment_details>") || t.starts_with('[') {
                        continue;
                    }
                    if let Some(c) = BLOCK.captures(&t) {
                        let inner = c[1].trim();
                        if !inner.is_empty() {
                            p.person.push(inner.to_string());
                        }
                    } else if !t.starts_with('<') && !tool_result {
                        p.person.push(t);
                    }
                } else {
                    texts.push(t);
                }
            }
            "tool_use" => {
                if let Some(n) = part["name"].as_str().filter(|n| !n.is_empty()) {
                    p.tools.push(n.to_string());
                }
            }
            _ => {}
        }
    }
    if role == "assistant" {
        let t = clean_assistant(&texts.join("\n"));
        if !t.is_empty() {
            p.assistant = Some(t);
        }
    }
    p
}

/// Messages of a conversation file as (role, content, ts). None when the file is unreadable.
fn messages_of(fs: &SafeFs, file: &Path) -> Option<Vec<(String, Value, Option<String>)>> {
    let j = json_of(fs, file)?;
    let arr = if is_new(file) { j["messages"].as_array()?.clone() } else { j.as_array()?.clone() };
    Some(
        arr.iter()
            .filter(|m| m.is_object())
            .map(|m| (m["role"].as_str().unwrap_or("").to_string(), m["content"].clone(), iso(&m["ts"])))
            .collect(),
    )
}

fn read_one(fs: &SafeFs, file: &Path, home: &str) -> Session {
    let tool = tool_of(file);
    let new = is_new(file);
    let dir = file.parent();
    let id = if new {
        name_of(Some(file)).trim_end_matches(".messages.json").to_string()
    } else {
        name_of(dir)
    };
    let mut s = empty_session(&id, tool, file);
    s.origin = fork_of(file);
    track_time(&mut s, id_time(&id).as_deref());
    let Some(messages) = messages_of(fs, file) else {
        return s; // malformed: no messages, so the caller drops it
    };
    let mut meta_status = None;
    let mut meta_ended = false;
    if new {
        if let Some(m) = dir.map(|d| d.join(format!("{id}.json"))).and_then(|f| json_of(fs, &f)) {
            s.cwd = str_of(&m["workspace_root"]).or_else(|| str_of(&m["cwd"])).map(String::from);
            bump(&mut s.models, str_of(&m["model"]));
            if s.origin.is_none() {
                s.origin = str_of(&m["source"]).map(String::from);
            }
            s.title = str_of(&m["metadata"]["title"]).map(String::from);
            // The totals with sub-agents are at least the lead agent's own; all zero means no request got through.
            let keys = ["inputTokens", "outputTokens", "cacheWriteTokens"];
            let used = tokens_of(&m["metadata"]["aggregateUsage"], keys).max(tokens_of(&m["metadata"]["usage"], keys));
            s.tokens = (used > 0).then_some(used);
            track_time(&mut s, iso(&m["started_at"]).as_deref());
            if let Some(e) = iso(&m["ended_at"]) {
                track_time(&mut s, Some(&e));
                meta_ended = true;
            }
            meta_status = str_of(&m["status"]).map(String::from);
        }
    } else if let Some(m) = dir.map(|d| d.join("task_metadata.json")).and_then(|f| json_of(fs, &f)) {
        for u in m["model_usage"].as_array().into_iter().flatten() {
            bump(&mut s.models, str_of(&u["model_id"]));
        }
    }
    let mut saw_tool_use = false;
    let mut last_role = "";
    for (role, content, ts) in &messages {
        track_time(&mut s, ts.as_deref());
        let p = parse_message(role, content);
        if s.cwd.is_none() {
            s.cwd = p.cwd.clone();
        }
        last_role = if role == "assistant" { "assistant" } else { "user" };
        for t in p.person {
            add_prompt(&mut s, &t, home);
        }
        if let Some(a) = p.assistant {
            s.assistant_messages += 1;
            s.last_reply = Some(a.chars().take(500).collect());
            s.last_reply_at = ts.clone();
        }
        for t in &p.tools {
            saw_tool_use = true;
            bump(&mut s.tool_calls, Some(t));
        }
    }
    if let Some(c) = &s.cwd {
        s.workspace_roots = vec![c.clone()];
    }
    if !new {
        legacy_timeline(fs, dir, &mut s, saw_tool_use, file);
    } else {
        let running = meta_status.as_deref() == Some("running") && !meta_ended && fresh(fs, file);
        s.turn = Some(if running || (last_role == "user" && fresh(fs, file) && !meta_ended) { TurnState::Running } else { TurnState::Done });
    }
    if s.title.is_none() {
        s.title = s.prompts.first().map(|p| p.chars().take(80).collect());
    }
    s
}

/// Times, tool counts, running state and limit hits from ui_messages.json next to the history.
fn legacy_timeline(fs: &SafeFs, dir: Option<&Path>, s: &mut Session, saw_tool_use: bool, file: &Path) {
    s.turn = Some(TurnState::Done);
    let Some(ui) = dir.map(|d| d.join("ui_messages.json")).and_then(|f| json_of(fs, &f)) else { return };
    let Some(arr) = ui.as_array() else { return };
    let mut limit: Option<Limit> = None;
    let mut last: Option<&Value> = None;
    let mut used = 0u64;
    for m in arr.iter().filter(|m| m.is_object()) {
        last = Some(m);
        let at = iso(&m["ts"]);
        track_time(s, at.as_deref());
        let say = m["say"].as_str().unwrap_or("");
        let text = m["text"].as_str().unwrap_or("");
        if say == "api_req_started" {
            // The entry is rewritten with the request's usage once the answer is in.
            if let Ok(req) = serde_json::from_str::<Value>(text) {
                used += tokens_of(&req, ["tokensIn", "tokensOut", "cacheWrites"]);
            }
        }
        if !saw_tool_use {
            match say {
                "tool" => {
                    let name = serde_json::from_str::<Value>(text).ok().and_then(|v| v["tool"].as_str().map(String::from));
                    bump(&mut s.tool_calls, Some(name.as_deref().unwrap_or("tool")));
                }
                "command" => bump(&mut s.tool_calls, Some("execute_command")),
                "use_mcp_server" => bump(&mut s.tool_calls, Some("use_mcp_server")),
                "browser_action_launch" => bump(&mut s.tool_calls, Some("browser_action")),
                _ => {}
            }
        }
        if matches!(say, "error" | "api_req_retry_delayed" | "api_req_failed") && LIMIT.is_match(text) {
            limit = at.map(|at| Limit { at, resets_at: None, text: Some(text.chars().take(200).collect()) });
        } else if matches!(say, "text" | "completion_result" | "tool" | "command") {
            limit = None; // something succeeded since
        }
    }
    s.limit = limit;
    s.tokens = (used > 0).then_some(used);
    // Running: the last event is a request still in flight, and the files changed just now.
    if let Some(m) = last {
        let in_flight = m["say"].as_str() == Some("api_req_started")
            && serde_json::from_str::<Value>(m["text"].as_str().unwrap_or("")).map_or(false, |v| v["cost"].is_null() && v["cancelReason"].is_null());
        if in_flight && fresh(fs, file) {
            s.turn = Some(TurnState::Running);
        }
    }
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    let file = Path::new(&s.source_file);
    let mut out = Vec::new();
    for (role, content, _) in messages_of(fs, file).unwrap_or_default() {
        let p = parse_message(&role, &content);
        for t in p.person {
            out.push(Turn { role: "person".into(), text: t });
        }
        if let Some(a) = p.assistant {
            out.push(Turn { role: "assistant".into(), text: a });
        }
    }
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
/// The Cline CLI resumes sessions by id (`cline --id`); the sessions it can list use ids like
/// `<ms>_<suffix>`. Old VS Code tasks (plain numeric ids) and Roo Code cannot be resumed from a terminal.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    let ok = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if tool == ToolId::Cline && ok && id.contains('_') {
        Some(format!("cline --id {id}"))
    } else {
        None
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

    fn run(tmp: &Path) -> Vec<Session> {
        let sfs = SafeFs::new(roots(tmp));
        read(&sfs, tmp, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap()
    }

    fn tasks(tmp: &Path, ext: &str) -> PathBuf {
        let base = if cfg!(windows) {
            tmp.join("AppData").join("Roaming")
        } else if cfg!(target_os = "macos") {
            tmp.join("Library").join("Application Support")
        } else {
            tmp.join(".config")
        };
        base.join("Code").join("User").join("globalStorage").join(ext).join("tasks")
    }

    fn legacy(dir: &Path, first: &str) {
        let api = serde_json::json!([
            {"role":"user","content":[{"type":"text","text":format!("<task>\n{first}\n</task>")},{"type":"text","text":"<environment_details>\n# Current Working Directory (/work/proj) Files\na.txt\n</environment_details>"}]},
            {"role":"assistant","content":[{"type":"text","text":"<thinking>hmm</thinking>I will read it.\n<read_file>\n<path>a.txt</path>\n</read_file>"}]},
            {"role":"user","content":[{"type":"text","text":"[read_file for 'a.txt'] Result:"},{"type":"text","text":"file body"}]},
            {"role":"assistant","content":[{"type":"text","text":"<attempt_completion>\n<result>\nAll done.\n</result>\n</attempt_completion>"}]},
            {"role":"user","content":[{"type":"text","text":"<feedback>\nThanks, one more thing\n</feedback>"}]}
        ]);
        write(&dir.join("api_conversation_history.json"), &api.to_string());
        let ui = serde_json::json!([
            {"ts":1_800_000_000_000_i64,"type":"say","say":"text","text":first},
            {"ts":1_800_000_001_000_i64,"type":"say","say":"api_req_started","text":"{\"request\":\"...\",\"tokensIn\":100,\"tokensOut\":20,\"cacheWrites\":30,\"cacheReads\":9000,\"cost\":0.01}"},
            {"ts":1_800_000_002_000_i64,"type":"say","say":"tool","text":"{\"tool\":\"readFile\"}"},
            {"ts":1_800_000_002_500_i64,"type":"say","say":"api_req_started","text":"{\"tokensIn\":5,\"tokensOut\":1,\"cost\":0.01}"},
            {"ts":1_800_000_002_600_i64,"type":"say","say":"api_req_started","text":"{\"request\":\"still waiting\"}"},
            {"ts":1_800_000_003_000_i64,"type":"say","say":"error","text":"429 rate limit exceeded"},
            {"ts":1_800_000_004_000_i64,"type":"ask","ask":"completion_result","text":""}
        ]);
        write(&dir.join("ui_messages.json"), &ui.to_string());
        write(&dir.join("task_metadata.json"), r#"{"model_usage":[{"model_id":"claude-x","ts":1}]}"#);
    }

    #[test]
    fn reads_classic_cline_task_with_tool_and_cwd() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tasks(tmp.path(), CLINE_EXT).join("1800000000000");
        legacy(&dir, "Fix the parser");
        let out = run(tmp.path());
        assert_eq!(out.len(), 1);
        let s = &out[0];
        assert_eq!(s.tool, ToolId::Cline);
        assert_eq!(s.id, "1800000000000");
        assert_eq!(s.origin.as_deref(), Some("vscode"));
        assert_eq!(s.cwd.as_deref(), Some("/work/proj"));
        assert_eq!(s.prompts, vec!["Fix the parser".to_string(), "Thanks, one more thing".to_string()]);
        assert_eq!(s.title.as_deref(), Some("Fix the parser"));
        assert_eq!(s.assistant_messages, 2);
        assert_eq!(s.last_reply.as_deref(), Some("All done."));
        assert_eq!(s.models.get("claude-x"), Some(&1));
        assert_eq!(s.tool_calls.get("readFile"), Some(&1));
        // Two finished requests: input, output and cache writes, without the cache reads.
        assert_eq!(s.tokens, Some(150 + 6));
        assert!(s.started_at.is_some() && s.ended_at.is_some());
        assert_eq!(s.turn, Some(TurnState::Done));
        // The limit error was recorded, nothing succeeded after it.
        assert!(s.limit.is_some());
    }

    #[test]
    fn roo_variant_and_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tasks(tmp.path(), ROO_EXT).join("task-roo-1");
        legacy(&dir, "Roo job");
        let out = run(tmp.path());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].tool, ToolId::Roo);
        let sfs = SafeFs::new(roots(tmp.path()));
        let t = turns(&sfs, &out[0]).unwrap();
        assert_eq!(t[0], Turn { role: "person".into(), text: "Roo job".into() });
        assert_eq!(t[1], Turn { role: "assistant".into(), text: "I will read it.".into() });
        assert_eq!(t.len(), 4);
        assert_eq!(t[3].text, "Thanks, one more thing");
    }

    #[test]
    fn reads_cli_session_format() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".cline").join("data").join("sessions").join("1800000000000_abcde");
        write(&dir.join("1800000000000_abcde.json"), r#"{"source":"cli","status":"completed","model":"m1","workspace_root":"/w/p","started_at":"2027-01-15T08:00:00.000Z","ended_at":"2027-01-15T08:01:00.000Z","metadata":{"title":"Named"}}"#);
        write(
            &dir.join("1800000000000_abcde.messages.json"),
            r#"{"messages":[{"role":"user","content":[{"type":"text","text":"<user_input mode=\"act\">Hello</user_input>"}],"ts":1800000000000},{"role":"assistant","content":[{"type":"text","text":"Hi there"},{"type":"tool_use","name":"bash"}],"ts":1800000001000}]}"#,
        );
        let out = run(tmp.path());
        assert_eq!(out.len(), 1);
        let s = &out[0];
        assert_eq!(s.tool, ToolId::Cline);
        assert_eq!(s.origin.as_deref(), Some("cli"));
        assert_eq!(s.title.as_deref(), Some("Named"));
        assert_eq!(s.cwd.as_deref(), Some("/w/p"));
        assert_eq!(s.models.get("m1"), Some(&1));
        assert_eq!(s.tool_calls.get("bash"), Some(&1));
        assert_eq!((s.user_messages, s.assistant_messages), (1, 1));
        assert_eq!(s.last_reply.as_deref(), Some("Hi there"));
        assert_eq!(s.turn, Some(TurnState::Done));
        // No usage in the metadata file.
        assert_eq!(s.tokens, None);
    }

    #[test]
    fn cli_session_tokens_from_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".cline").join("data").join("sessions");
        let messages = r#"{"messages":[{"role":"user","content":[{"type":"text","text":"Hello"}],"ts":1800000000000},{"role":"assistant","content":[{"type":"text","text":"Hi"}],"ts":1800000001000}]}"#;
        let meta = |usage: &str| format!(r#"{{"source":"cli","status":"completed","model":"m1","metadata":{{"title":"T",{usage}}}}}"#);
        // The totals with sub-agents win over the lead agent's own; cache reads are left out.
        write(&dir.join("1800000000000_aaaaa").join("1800000000000_aaaaa.messages.json"), messages);
        write(
            &dir.join("1800000000000_aaaaa").join("1800000000000_aaaaa.json"),
            &meta(r#""usage":{"inputTokens":100,"outputTokens":10,"cacheReadTokens":5000,"cacheWriteTokens":40,"totalCost":0.1},"aggregateUsage":{"inputTokens":300,"outputTokens":30,"cacheReadTokens":9000,"cacheWriteTokens":70,"totalCost":0.3}"#),
        );
        // A session whose only request failed has all zeros: unknown, not zero.
        write(&dir.join("1800000000001_bbbbb").join("1800000000001_bbbbb.messages.json"), messages);
        write(
            &dir.join("1800000000001_bbbbb").join("1800000000001_bbbbb.json"),
            &meta(r#""usage":{"inputTokens":0,"outputTokens":0,"cacheReadTokens":0,"cacheWriteTokens":0,"totalCost":0},"aggregateUsage":{"inputTokens":0,"outputTokens":0,"cacheReadTokens":0,"cacheWriteTokens":0,"totalCost":0}"#),
        );
        let out = run(tmp.path());
        let tokens = |id: &str| out.iter().find(|s| s.id == id).unwrap().tokens;
        assert_eq!(tokens("1800000000000_aaaaa"), Some(400));
        assert_eq!(tokens("1800000000001_bbbbb"), None);
    }

    #[test]
    fn skips_empty_and_malformed() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tasks(tmp.path(), CLINE_EXT);
        write(&t.join("1800000000001").join("api_conversation_history.json"), "[]");
        write(&t.join("1800000000002").join("api_conversation_history.json"), "{not json");
        write(&t.join("1800000000003").join("api_conversation_history.json"), r#"{"a":1}"#);
        assert!(run(tmp.path()).is_empty());
        let sfs = SafeFs::new(roots(tmp.path()));
        let ghost = empty_session("x", ToolId::Cline, &t.join("nope").join("api_conversation_history.json"));
        assert!(turns(&sfs, &ghost).is_err() || turns(&sfs, &ghost).unwrap().is_empty());
    }

    #[test]
    fn resume_only_for_cline_cli_ids() {
        assert_eq!(resume(ToolId::Cline, "1800000000000_abcde").as_deref(), Some("cline --id 1800000000000_abcde"));
        assert_eq!(resume(ToolId::Cline, "1800000000000"), None);
        assert_eq!(resume(ToolId::Roo, "1800000000000_abcde"), None);
        assert_eq!(resume(ToolId::Cline, "a_b; rm -rf"), None);
    }
}
