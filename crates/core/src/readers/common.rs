use crate::model::{Session, SessionKind, ToolId};
use crate::redact::redact_home;
use crate::safe_fs::SafeFs;
use anyhow::Result;
use chrono::{DateTime, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub const MAX_PROMPTS: usize = 5;

/// Crewroom starts every prompt it sends through a tool with this, so its own calls can be hidden.
pub const CREWROOM_MARK: &str = "[crewroom]";

pub fn empty_session(id: &str, tool: ToolId, source_file: &Path) -> Session {
    Session {
        id: id.to_string(),
        tool,
        kind: SessionKind::Main,
        parent_id: None,
        origin: None,
        cwd: None,
        workspace_roots: vec![],
        title: None,
        named: false,
        started_at: None,
        ended_at: None,
        user_messages: 0,
        assistant_messages: 0,
        models: BTreeMap::new(),
        tool_calls: BTreeMap::new(),
        prompts: vec![],
        recent_prompts: None,
        source_file: source_file.to_string_lossy().into_owned(),
        turn: None,
        last_reply: None,
        last_reply_at: None,
        limit: None,
        modified_at: None,
        tool_version: None,
        agent: None,
        warnings: vec![],
        tokens: None,
    }
}

pub fn bump(map: &mut BTreeMap<String, u32>, key: Option<&str>) {
    if let Some(k) = key.filter(|k| !k.is_empty()) {
        *map.entry(k.to_string()).or_insert(0) += 1;
    }
}

/// Widens the session's time range with an ISO timestamp.
pub fn track_time(s: &mut Session, ts: Option<&str>) {
    let Some(ts) = ts.filter(|t| !t.is_empty()) else { return };
    if s.started_at.as_deref().map_or(true, |a| ts < a) {
        s.started_at = Some(ts.to_string());
    }
    if s.ended_at.as_deref().map_or(true, |a| ts > a) {
        s.ended_at = Some(ts.to_string());
    }
}

pub fn add_prompt(s: &mut Session, text: &str, home: &str) {
    s.user_messages += 1;
    let clean = redact_home(text, home);
    if s.prompts.len() < MAX_PROMPTS {
        s.prompts.push(clean);
        return;
    }
    let recent = s.recent_prompts.get_or_insert_with(Vec::new);
    recent.push(clean);
    if recent.len() > 3 {
        recent.remove(0);
    }
}

/// Parses one JSONL line into an object. Anything else (blank, broken, array) is None.
pub fn parse_line(line: &str) -> Option<Value> {
    if line.trim().is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(v) if v.is_object() => Some(v),
        _ => None,
    }
}

/// A non-empty string field.
pub fn str_of(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

/// Joins the text parts of a message content field that is either a string or a list of parts.
pub fn text_of(content: &Value, part_types: &[&str]) -> String {
    if let Some(s) = content.as_str() {
        return s.to_string();
    }
    let Some(arr) = content.as_array() else { return String::new() };
    arr.iter()
        .filter(|p| p["type"].as_str().map_or(false, |t| part_types.contains(&t)))
        .map(|p| match &p["text"] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Millisecond (or second) timestamp to ISO text like JavaScript's toISOString.
pub fn iso_from_ms(ms: f64) -> Option<String> {
    if !ms.is_finite() {
        return None;
    }
    Utc.timestamp_millis_opt(ms as i64).single().map(|d| d.to_rfc3339_opts(SecondsFormat::Millis, true))
}

/// Milliseconds, seconds or date text to ISO text.
pub fn iso(v: &Value) -> Option<String> {
    if let Some(n) = v.as_f64() {
        if !n.is_finite() || n <= 0.0 {
            return None;
        }
        return iso_from_ms(if n < 1e12 { n * 1000.0 } else { n });
    }
    let s = v.as_str().filter(|s| !s.is_empty())?;
    iso_text(s)
}

pub fn iso_text(s: &str) -> Option<String> {
    let s = s.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.with_timezone(&Utc).to_rfc3339_opts(SecondsFormat::Millis, true));
    }
    let t = s.replacen(' ', "T", 1);
    if let Ok(d) = DateTime::parse_from_rfc3339(&t) {
        return Some(d.with_timezone(&Utc).to_rfc3339_opts(SecondsFormat::Millis, true));
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d"] {
        if let Ok(n) = NaiveDateTime::parse_from_str(&t, fmt) {
            return Some(Utc.from_utc_datetime(&n).to_rfc3339_opts(SecondsFormat::Millis, true));
        }
    }
    None
}

/// Parsed sessions keyed by file. A file whose size and change time match is not read again.
pub type SessionCache = HashMap<PathBuf, (f64, u64, Session)>;

pub fn read_cached(fs: &SafeFs, file: &Path, cache: &mut SessionCache, read: impl FnOnce() -> Result<Session>) -> Result<Session> {
    let st = fs.stat(file).ok();
    if let Some((mtime, size)) = st {
        if let Some((m, z, s)) = cache.get(file) {
            if *m == mtime && *z == size {
                return Ok(s.clone());
            }
        }
    }
    let mut session = read()?;
    if let Some((mtime, size)) = st {
        session.modified_at = iso_from_ms(mtime);
        cache.insert(file.to_path_buf(), (mtime, size, session.clone()));
    }
    Ok(session)
}

/// Cache for readers that read one database or index for many sessions: reuse the last result
/// while none of the given files changed.
pub type GroupCache = HashMap<String, (String, Vec<Session>)>;

pub fn stamp_of(fs: &SafeFs, files: &[&Path]) -> Option<String> {
    let parts: Vec<String> = files.iter().map(|f| fs.stat(f).map(|(m, z)| format!("{m}:{z}")).unwrap_or_else(|_| "-".into())).collect();
    if parts.iter().all(|p| p == "-") {
        None
    } else {
        Some(parts.join("|"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn iso_handles_seconds_millis_and_text() {
        assert_eq!(iso(&json!(1_700_000_000)).as_deref(), Some("2023-11-14T22:13:20.000Z"));
        assert_eq!(iso(&json!(1_700_000_000_000_i64)).as_deref(), Some("2023-11-14T22:13:20.000Z"));
        assert_eq!(iso(&json!("2023-11-14 22:13:20")).as_deref(), Some("2023-11-14T22:13:20.000Z"));
        assert_eq!(iso(&json!(0)), None);
    }

    #[test]
    fn text_of_joins_parts() {
        let c = json!([{"type":"text","text":"a"},{"type":"image"},{"type":"text","text":"b"}]);
        assert_eq!(text_of(&c, &["text"]), "a b");
        assert_eq!(text_of(&json!("hi"), &["text"]), "hi");
    }
}

/// One message of a conversation, for handoff notes and archives. `role` is "person" or "assistant".
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Turn {
    pub role: String,
    pub text: String,
}
