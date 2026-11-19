//! Reader for Meta Muse Code (`muse`). Read-only.
//!
//! Layout, from Meta's own documentation as of November 2026 (Muse Code 0.1.0 in its samples):
//! - https://dev.meta.ai/docs/cookbook/audit-agent-sessions.md and .../deterministic-replay.md:
//!   one append-only log per session at
//!   `${XDG_DATA_HOME:-$HOME/.local/share}/muse/sessions/YYYY/MM/DD/<session-id>/session.jsonl`;
//!   subagents and observers write their own log under `<session-id>/subagent/<child-id>/`.
//!   Each line is an envelope `{sequence, recorded_at, record_type, durability, payload_type, payload}`.
//!   `recorded_at` is microseconds since 1970 (the exported sample
//!   github.com/meta-models/meta-model-cookbook 04_muse_code/01_append_only_audit_log/artifacts/approval_slice.json
//!   has 1785704083894205 for a run of 2026-08-02).
//! - Orderly end and resume are lines with `payload_type` "session.end" and "session.resumed".
//! - A tool run starts with `payload_type` "tool_batch.effect.started", whose `payload.record.tool_name`
//!   names the tool (same sample).
//! - Lines with `payload.kind` "run" carry the run events in `payload.event`. The documentation shows
//!   the event kinds only in their normalised fixture form: `started` with `prompt` (what the person
//!   asked) and `assistant_message_committed` with `text` (the answer). It does not show a raw log
//!   line of either, so text is read only from an event that has exactly those names; anything else
//!   leaves the text fields empty.
//!
//! Not stored in any documented field, so left empty: the working folder, the model, and a token
//! count (`model_completed.usage` has `input_tokens`, `output_tokens` and `cached_tokens`, but not
//! whether the input count already includes the cached ones). The location of the logs on Windows
//! is not documented either; only the two folders above are looked at.
use super::common::{add_prompt, bump, empty_session, iso_from_ms, parse_line, read_cached, str_of, track_time, GroupCache, SessionCache, Turn};
use crate::model::{Session, SessionKind, ToolId, Turn as TurnState};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Muse];

const LOG_NAME: &str = "session.jsonl";

/// The `sessions` folders (they may not exist).
fn session_roots(home: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        v.push(PathBuf::from(x).join("muse").join("sessions"));
    }
    let default = home.join(".local").join("share").join("muse").join("sessions");
    if !v.contains(&default) {
        v.push(default);
    }
    v
}

/// Folders this reader may open (added to the read allow-list).
pub fn roots(home: &Path) -> Vec<PathBuf> {
    session_roots(home)
}

/// Session ids are UUIDs; anything else is not passed to a shell or used as an id.
fn safe_id(s: &str) -> bool {
    s.len() == 36 && s.chars().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() })
}

fn dir_name(p: Option<&Path>) -> Option<String> {
    p.and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned())
}

/// The id a log belongs to, and its parent's id for `<parent>/subagent/<child>/session.jsonl`.
fn ids_of(file: &Path) -> Option<(String, Option<String>)> {
    let dir = file.parent()?;
    let id = dir_name(Some(dir)).filter(|n| safe_id(n))?;
    let up = dir.parent();
    if dir_name(up).as_deref() == Some("subagent") {
        let parent = dir_name(up.and_then(Path::parent)).filter(|n| safe_id(n))?;
        return Some((id, Some(parent)));
    }
    Some((id, None))
}

/// `recorded_at` in microseconds to ISO text.
fn time_of(v: &Value) -> Option<String> {
    let n = v.as_f64().filter(|n| n.is_finite() && *n > 0.0)?;
    iso_from_ms(n / 1000.0)
}

/// One log line that has the documented envelope.
fn envelope(line: &str) -> Option<Value> {
    let j = parse_line(line)?;
    (j["sequence"].is_number() && j["recorded_at"].is_number() && j.get("payload").is_some()).then_some(j)
}

/// What one line says, if it is one of the few kinds this reader uses.
enum Said {
    Prompt(String),
    Answer(String),
    Tool(String),
    End,
    Resumed,
}

fn said(j: &Value) -> Option<Said> {
    let p = &j["payload"];
    match j["payload_type"].as_str() {
        Some("session.end") => return Some(Said::End),
        Some("session.resumed") => return Some(Said::Resumed),
        Some("tool_batch.effect.started") => return str_of(&p["record"]["tool_name"]).map(|t| Said::Tool(t.to_string())),
        _ => {}
    }
    if p["kind"].as_str() != Some("run") {
        return None;
    }
    let e = &p["event"];
    let text = |k: &str| str_of(&e[k]).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    match e["kind"].as_str() {
        Some("started") => text("prompt").map(Said::Prompt),
        Some("assistant_message_committed") => text("text").map(Said::Answer),
        _ => None,
    }
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

fn read_file(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let (id, parent) = ids_of(file).ok_or_else(|| anyhow::anyhow!("not a Muse Code session folder"))?;
    let mut s = empty_session(&id, ToolId::Muse, file);
    s.origin = Some("cli".into());
    if let Some(p) = parent {
        s.kind = SessionKind::Subagent;
        s.parent_id = Some(p);
    }
    let mut records = 0u32;
    let mut ended = false;
    for line in fs.lines(file)? {
        let Some(j) = envelope(&line) else { continue };
        records += 1;
        let at = time_of(&j["recorded_at"]);
        track_time(&mut s, at.as_deref());
        match said(&j) {
            Some(Said::Prompt(t)) => add_prompt(&mut s, &t, home),
            Some(Said::Answer(t)) => {
                s.assistant_messages += 1;
                s.last_reply = Some(tail(&t, 500));
                s.last_reply_at = at;
            }
            Some(Said::Tool(t)) => bump(&mut s.tool_calls, Some(&t)),
            Some(Said::End) => ended = true,
            Some(Said::Resumed) => ended = false,
            None => {}
        }
    }
    if records == 0 {
        // Kept as a placeholder so the cache does not re-read it; read() counts and drops it.
        s.warnings.push("unknown".into());
        return Ok(s);
    }
    s.title = s.prompts.first().map(|p| p.chars().take(80).collect());
    // Without an orderly end the log does not say whether a turn is still going, so nothing is claimed.
    if ended {
        s.turn = Some(TurnState::Done);
    }
    Ok(s)
}

/// Every conversation of this tool on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, _groups: &mut GroupCache) -> Result<Vec<Session>> {
    let mut out = Vec::new();
    let mut unknown = 0usize;
    for root in session_roots(home_dir) {
        for file in fs.list_files(&root, true, Some(&|n: &str| n == LOG_NAME)) {
            let Ok(s) = read_cached(fs, &file, files, || read_file(fs, &file, home)) else { continue };
            if s.warnings.iter().any(|w| w == "unknown") {
                unknown += 1;
                continue;
            }
            // A session is listed even when no text could be read from it. Child logs are the
            // exception: one is written per helper step, so only those with a message are kept.
            if s.kind == SessionKind::Subagent && s.user_messages == 0 && s.assistant_messages == 0 {
                continue;
            }
            if out.iter().all(|x: &Session| x.id != s.id) {
                out.push(s);
            }
        }
    }
    // Logs that exist but have none of the documented lines are said, not passed over.
    if out.is_empty() && unknown > 0 {
        anyhow::bail!("{unknown} Muse Code session logs were found, but none has the line format Crewroom knows");
    }
    Ok(out)
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    let mut out = Vec::new();
    for line in fs.lines(Path::new(&s.source_file))? {
        let Some(j) = envelope(&line) else { continue };
        match said(&j) {
            Some(Said::Prompt(text)) => out.push(Turn { role: "person".into(), text }),
            Some(Said::Answer(text)) => out.push(Turn { role: "assistant".into(), text }),
            _ => {}
        }
    }
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can:
/// `muse resume <session-uuid>` (audit-agent-sessions.md, "Resume after a crash").
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    if tool != ToolId::Muse || !safe_id(id) {
        return None;
    }
    Some(format!("muse resume {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const ID: &str = "c7dfaecc-adf6-4348-87df-95576e15136e";
    const CHILD: &str = "0b1e2d3c-0000-4000-8000-00000000c0de";

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn sessions(home: &Path) -> PathBuf {
        home.join(".local").join("share").join("muse").join("sessions")
    }

    /// One log line with the envelope of the exported sample (approval_slice.json).
    fn line(seq: u64, at: u64, payload_type: &str, payload: &str) -> String {
        let pt = if payload_type.is_empty() { "null".to_string() } else { format!("\"{payload_type}\"") };
        format!(
            r#"{{"schema_version":1,"id":"9bf5c543-8752-4fd2-ba7a-{seq:012}","stream":{{"kind":"session","id":"{ID}"}},"sequence":{seq},"recorded_at":{at},"record_type":"event","durability":"durable","causation_id":null,"payload_type":{pt},"payload_schema_version":2,"payload":{payload}}}"#
        )
    }

    const T0: u64 = 1_785_704_083_894_205;

    fn fixture(home: &Path) -> PathBuf {
        let file = sessions(home).join("2026").join("08").join("02").join(ID).join(LOG_NAME);
        let lines = [
            line(1, T0, "runtime.session", r#"{"kind":"run","run_id":"r1","source_run_record_sequence":1,"event":{"kind":"started","prompt":" Delete the stale cache "}}"#),
            line(2, T0 + 1_000_000, "runtime.session", r#"{"kind":"run","run_id":"r1","source_run_record_sequence":2,"event":{"kind":"model_response_created","response_id":"resp_0"}}"#),
            // Copied in shape from the sample: an approval, a task event and the start of a tool run.
            line(3, T0 + 2_000_000, "runtime.session", r#"{"kind":"approval","run_id":"r1","event":{"kind":"requested","tool_name":"bash","raw_args":"{}"}}"#),
            line(4, T0 + 3_000_000, "runtime.session", r#"{"kind":"task","run_id":"r1","task_id":"t1","event":{"kind":"side_effect_intent","task_id":"t1","operation":"tool:bash","policy_decision":"allow:llm_judge"}}"#),
            line(5, T0 + 4_000_000, "tool_batch.effect.started", r#"{"kind":"tool_batch_effect","run_id":"r1","record":{"kind":"started","effect_id":"t1","model_call_index":0,"call_id":"call_1","tool_name":"bash"}}"#),
            line(6, T0 + 5_000_000, "runtime.session", r#"{"kind":"run","run_id":"r1","source_run_record_sequence":3,"event":{"kind":"assistant_message_committed","message_id":"m1","response_id":"resp_1","text":"Deleted stale_cache.txt."}}"#),
            line(7, T0 + 6_000_000, "runtime.session", r#"{"kind":"run","run_id":"r1","source_run_record_sequence":4,"event":{"kind":"model_completed","usage":{"input_tokens":41,"output_tokens":18,"cached_tokens":0}}}"#),
            line(8, T0 + 7_000_000, "session.end", r#"{"kind":"session_end","record":{"exit_reason":"clean","uptime_ms":7000}}"#),
            "not json".to_string(),
            r#"{"sequence":"x"}"#.to_string(),
        ]
        .join("\n");
        write(&file, &lines);
        file
    }

    #[test]
    fn reads_a_session_log() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let file = fixture(home);
        // A child log with a message is listed as a subagent; one without is not.
        let child = file.parent().unwrap().join("subagent").join(CHILD).join(LOG_NAME);
        write(&child, &line(1, T0 + 2_500_000, "runtime.session", r#"{"kind":"run","run_id":"r2","event":{"kind":"started","prompt":"scan the folder"}}"#));
        let silent = file.parent().unwrap().join("subagent").join("0b1e2d3c-0000-4000-8000-00000000beef").join(LOG_NAME);
        write(&silent, &line(1, T0, "runtime.session", r#"{"kind":"task","event":{"kind":"accepted"}}"#));
        // Other files of a session folder are never opened.
        write(&file.parent().unwrap().join("HEAD.json"), "{}");

        let sfs = SafeFs::new(roots(home));
        let (mut files, mut groups) = (SessionCache::new(), GroupCache::new());
        let out = read(&sfs, home, "", &mut files, &mut groups).unwrap();
        assert_eq!(out.len(), 2);
        let a = out.iter().find(|s| s.id == ID).unwrap();
        assert_eq!(a.tool, ToolId::Muse);
        assert_eq!(a.kind, SessionKind::Main);
        assert_eq!(a.source_file, file.to_string_lossy());
        assert_eq!(a.started_at.as_deref(), Some("2026-08-02T20:54:43.894Z"));
        assert_eq!(a.ended_at.as_deref(), Some("2026-08-02T20:54:50.894Z"));
        assert_eq!(a.prompts, vec!["Delete the stale cache".to_string()]);
        assert_eq!(a.title.as_deref(), Some("Delete the stale cache"));
        assert_eq!((a.user_messages, a.assistant_messages), (1, 1));
        assert_eq!(a.last_reply.as_deref(), Some("Deleted stale_cache.txt."));
        assert_eq!(a.tool_calls.get("bash"), Some(&1));
        assert_eq!(a.turn, Some(TurnState::Done));
        // Nothing documented says these, so they stay empty.
        assert_eq!((a.cwd.clone(), a.tokens, a.models.len()), (None, None, 0));
        let b = out.iter().find(|s| s.id == CHILD).unwrap();
        assert_eq!(b.kind, SessionKind::Subagent);
        assert_eq!(b.parent_id.as_deref(), Some(ID));
        assert_eq!(b.turn, None);
        assert_eq!(turns(&sfs, a).unwrap(), vec![Turn { role: "person".into(), text: "Delete the stale cache".into() }, Turn { role: "assistant".into(), text: "Deleted stale_cache.txt.".into() }]);
        // Second read comes from the cache.
        assert_eq!(read(&sfs, home, "", &mut files, &mut groups).unwrap().len(), 2);
        assert!(sfs.opened().iter().all(|p| p.ends_with(LOG_NAME)));
    }

    #[test]
    fn lists_a_session_whose_messages_are_not_in_the_documented_form() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let file = sessions(home).join("2026").join("08").join("03").join(ID).join(LOG_NAME);
        let lines = [
            line(1, T0, "runtime.session", r#"{"kind":"run","event":{"kind":"user_turn","input":[{"text":"hello"}]}}"#),
            line(2, T0 + 1_000_000, "session.end", r#"{"kind":"session_end","record":{"exit_reason":"crash_inferred"}}"#),
            line(3, T0 + 2_000_000, "session.resumed", r#"{"kind":"session_resumed","record":{"session_id":"x","prior_turn_count":1,"resumed_from_sequence":1}}"#),
        ]
        .join("\n");
        write(&file, &lines);
        let sfs = SafeFs::new(roots(home));
        let out = read(&sfs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert_eq!(out.len(), 1);
        let a = &out[0];
        assert_eq!(a.id, ID);
        assert_eq!((a.user_messages, a.assistant_messages, a.title.clone()), (0, 0, None));
        assert_eq!(a.started_at.as_deref(), Some("2026-08-02T20:54:43.894Z"));
        // Resumed after the end record: the log no longer says it is over.
        assert_eq!(a.turn, None);
        assert!(turns(&sfs, a).unwrap().is_empty());
    }

    #[test]
    fn says_so_when_no_log_has_the_known_format() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        write(&sessions(home).join("2027").join("01").join("01").join(ID).join(LOG_NAME), "{\"v\":2,\"type\":\"turn\"}\n{\"v\":2}\n");
        let sfs = SafeFs::new(roots(home));
        assert!(read(&sfs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).is_err());
        // With a readable log beside it, that one is listed.
        fixture(home);
        assert_eq!(read(&sfs, home, "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap().len(), 1);
    }

    #[test]
    fn missing_folder_resume_and_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let sfs = SafeFs::new(roots(tmp.path()));
        assert!(read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap().is_empty());
        assert!(roots(Path::new("/home/someone")).iter().any(|p| p.ends_with(".local/share/muse/sessions")));
        assert_eq!(TOOLS, &[ToolId::Muse]);
        assert_eq!(resume(ToolId::Muse, ID), Some(format!("muse resume {ID}")));
        assert_eq!(resume(ToolId::Muse, "x; rm -rf /"), None);
        assert_eq!(resume(ToolId::Muse, "abc"), None);
        assert_eq!(resume(ToolId::Zcode, ID), None);
        // A log that is not inside a session-id folder is not a session.
        assert_eq!(ids_of(Path::new("/x/sessions/session.jsonl")), None);
        assert_eq!(ids_of(&Path::new("/x").join(ID).join("subagent").join(CHILD).join(LOG_NAME)), Some((CHILD.to_string(), Some(ID.to_string()))));
    }
}
