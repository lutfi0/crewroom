use super::common::*;
use crate::agent_marks::claude_agent_of;
use crate::model::{Limit, Session, SessionKind, ToolId, Turn};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

/// Text a person did not type: command wrappers, reminders, interrupt markers.
static NOT_TYPED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(<|\[Request interrupted|Caveat:)").unwrap());
static LIMIT_TEXT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)limit").unwrap());

/// Reads Claude Code transcripts from ~/.claude/projects. The terminal, the VS Code extension
/// and the desktop app's Code tab all write here; the entrypoint field tells them apart.
pub fn read_claude_code(fs: &SafeFs, projects_dir: &Path, home: &str, cache: &mut SessionCache) -> Result<Vec<Session>> {
    let files = fs.list_files(projects_dir, true, Some(&|n: &str| n.ends_with(".jsonl")));
    let mut sessions = Vec::new();
    for file in files {
        sessions.push(read_cached(fs, &file, cache, || read_one(fs, &file, home))?);
    }
    Ok(sessions)
}

fn now_iso() -> String {
    iso_from_ms(chrono::Utc::now().timestamp_millis() as f64).unwrap_or_default()
}

fn read_one(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let parts: Vec<String> = file.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let sub_idx = parts.iter().rposition(|p| p == "subagents");
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut s = empty_session(&stem, ToolId::ClaudeCode, file);
    if let Some(i) = sub_idx.filter(|i| *i > 0) {
        s.kind = SessionKind::Subagent;
        s.parent_id = Some(parts[i - 1].clone());
    }
    let mut assistant_ids: HashSet<String> = HashSet::new();
    let mut tokens_by_answer: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    let (mut custom_title, mut ai_title, mut summary): (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let mut bad_lines = 0;

    for line in fs.lines(file)? {
        let Some(j) = parse_line(&line) else {
            if !line.trim().is_empty() {
                bad_lines += 1;
            }
            continue;
        };
        track_time(&mut s, str_of(&j["timestamp"]));
        if s.cwd.is_none() {
            s.cwd = str_of(&j["cwd"]).map(String::from);
        }
        if s.origin.is_none() {
            s.origin = str_of(&j["entrypoint"]).map(String::from);
        }
        if s.tool_version.is_none() {
            s.tool_version = str_of(&j["version"]).map(String::from);
        }
        if j["isSidechain"] == Value::Bool(true) && s.kind == SessionKind::Main {
            s.kind = SessionKind::Subagent;
        }
        if s.agent.is_none() {
            s.agent = claude_agent_of(str_of(&j["agentSetting"]));
        }

        let ty = j["type"].as_str().unwrap_or("");
        match ty {
            "custom-title" => {
                custom_title = str_of(&j["customTitle"]).or(str_of(&j["title"])).map(String::from).or(custom_title)
            }
            "ai-title" => ai_title = str_of(&j["aiTitle"]).or(str_of(&j["title"])).map(String::from).or(ai_title),
            "summary" => {
                if summary.is_none() {
                    summary = str_of(&j["summary"]).map(String::from);
                }
            }
            _ => {}
        }

        let msg = &j["message"];
        if ty == "user" && j["isMeta"] != Value::Bool(true) {
            let text = text_of(&msg["content"], &["text"]);
            let text = text.trim();
            if !text.is_empty() && !NOT_TYPED.is_match(text) {
                add_prompt(&mut s, text, home);
                s.turn = Some(Turn::Running);
            }
        } else if ty == "assistant" && j["isApiErrorMessage"] == Value::Bool(true) {
            // "You've hit your session limit · resets 10:20am": the plan's limit, not a crash.
            let text = text_of(&msg["content"], &["text"]);
            if j["error"].as_str() == Some("rate_limit") || LIMIT_TEXT.is_match(&text) {
                s.limit = Some(Limit {
                    at: str_of(&j["timestamp"]).map(String::from).unwrap_or_else(now_iso),
                    resets_at: None,
                    text: Some(text.chars().take(120).collect()),
                });
            }
        } else if ty == "assistant" {
            let model = str_of(&msg["model"]);
            if model.map_or(false, |m| m != "<synthetic>") {
                s.limit = None;
            }
            let said = text_of(&msg["content"], &["text"]);
            let said = said.trim();
            if !said.is_empty() && j["isSidechain"] != Value::Bool(true) {
                let chars: Vec<char> = said.chars().collect();
                s.last_reply = Some(chars[chars.len().saturating_sub(500)..].iter().collect());
                if let Some(t) = str_of(&j["timestamp"]) {
                    s.last_reply_at = Some(t.to_string());
                }
            }
            if let Some(stop) = str_of(&msg["stop_reason"]) {
                s.turn = Some(if stop == "tool_use" { Turn::Running } else { Turn::Done });
            }
            let id = str_of(&msg["id"]).or(str_of(&j["uuid"])).map(String::from).unwrap_or_else(|| assistant_ids.len().to_string());
            // One answer is written several times while it streams; the last copy has the final count.
            // Cached re-reads of the conversation are left out: they are not new work.
            let usage = &msg["usage"];
            if usage.is_object() {
                let n = |k: &str| usage[k].as_u64().unwrap_or(0);
                tokens_by_answer.insert(id.clone(), n("input_tokens") + n("cache_creation_input_tokens") + n("output_tokens"));
            }
            if assistant_ids.insert(id) {
                if let Some(m) = model.filter(|m| *m != "<synthetic>") {
                    bump(&mut s.models, Some(m));
                }
            }
            if let Some(parts) = msg["content"].as_array() {
                for p in parts {
                    if p["type"].as_str() == Some("tool_use") {
                        bump(&mut s.tool_calls, str_of(&p["name"]));
                    }
                }
            }
        }
    }
    s.assistant_messages = assistant_ids.len() as u32;
    if !tokens_by_answer.is_empty() {
        s.tokens = Some(tokens_by_answer.values().sum());
    }
    s.named = custom_title.is_some();
    s.title = custom_title.or(ai_title).or(summary);
    if s.workspace_roots.is_empty() {
        if let Some(c) = &s.cwd {
            s.workspace_roots = vec![c.clone()];
        }
    }
    if bad_lines > 0 {
        s.warnings.push(format!("{bad_lines} unreadable lines skipped"));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_answer_once_at_its_final_size_and_skips_cached_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("abc.jsonl");
        // Answer m1 is written twice while it streams; m2 has no usage record.
        let lines = [
            r#"{"type":"user","timestamp":"2026-11-12T10:00:00Z","message":{"content":"hello"}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-12T10:00:01Z","message":{"id":"m1","model":"x","stop_reason":null,"content":[{"type":"text","text":"a"}],"usage":{"input_tokens":10,"cache_creation_input_tokens":5,"cache_read_input_tokens":9000,"output_tokens":1}}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-12T10:00:02Z","message":{"id":"m1","model":"x","stop_reason":"end_turn","content":[{"type":"text","text":"ab"}],"usage":{"input_tokens":10,"cache_creation_input_tokens":5,"cache_read_input_tokens":9000,"output_tokens":40}}}"#,
            r#"{"type":"assistant","timestamp":"2026-11-12T10:00:03Z","message":{"id":"m2","model":"x","stop_reason":"end_turn","content":[{"type":"text","text":"c"}]}}"#,
        ];
        std::fs::write(&file, lines.join("\n")).unwrap();
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        let s = read_one(&fs, &file, "").unwrap();
        assert_eq!(s.tokens, Some(55));
        assert_eq!(s.assistant_messages, 2);
    }

    #[test]
    fn no_usage_records_means_no_token_count() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("abc.jsonl");
        std::fs::write(&file, r#"{"type":"user","timestamp":"2026-11-12T10:00:00Z","message":{"content":"hello"}}"#).unwrap();
        let fs = SafeFs::new([tmp.path().to_path_buf()]);
        assert_eq!(read_one(&fs, &file, "").unwrap().tokens, None);
    }
}
