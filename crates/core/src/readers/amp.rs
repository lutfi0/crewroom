//! Amp (Sourcegraph). Threads are kept as one JSON file each in ~/.local/share/amp/threads/T-<id>.json.
//! The login lives in ~/.local/share/amp/secrets.json, which is outside the folder read here.
//! The format is taken from community parsers, not from Amp's own documentation.
use super::common::*;
use crate::model::{Session, ToolId, Turn as TurnState};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Amp];

fn threads_dir(home: &Path) -> PathBuf {
    home.join(".local").join("share").join("amp").join("threads")
}

/// Folders this reader may open (added to the read allow-list).
pub fn roots(home: &Path) -> Vec<PathBuf> {
    vec![threads_dir(home)]
}

fn is_thread_file(n: &str) -> bool {
    n.starts_with("T-") && n.ends_with(".json")
}

/// Every conversation of these tools on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, _groups: &mut GroupCache) -> Result<Vec<Session>> {
    let mut out = Vec::new();
    for file in fs.list_files(&threads_dir(home_dir), false, Some(&is_thread_file)) {
        match read_cached(fs, &file, files, || read_thread(fs, &file, home)) {
            Ok(s) if s.user_messages + s.assistant_messages > 0 => out.push(s),
            _ => {}
        }
    }
    Ok(out)
}

fn load(fs: &SafeFs, file: &Path) -> Result<Value> {
    let text = fs.read_text(file)?;
    let v: Value = serde_json::from_str(&text)?;
    if !v.is_object() {
        anyhow::bail!("not a thread object");
    }
    Ok(v)
}

/// file:///C:/x or file:///home/x to a plain path.
fn path_of_uri(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.replace("%20", " ");
    let b = rest.as_bytes();
    // file:///C:/dir on Windows keeps no leading slash.
    let p = if b.len() > 2 && b[0] == b'/' && b[2] == b':' { &rest[1..] } else { &rest[..] };
    if p.is_empty() { None } else { Some(p.to_string()) }
}

fn text_parts(m: &Value) -> String {
    text_of(&m["content"], &["text"]).trim().to_string()
}

fn read_thread(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let j = load(fs, file)?;
    let stem = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let id = str_of(&j["id"]).map(String::from).unwrap_or(stem);
    let mut s = empty_session(&id, ToolId::Amp, file);
    s.origin = Some("cli".into());
    s.title = str_of(&j["title"]).map(String::from);
    s.tool_version = str_of(&j["env"]["initial"]["platform"]["clientVersion"]).map(String::from);
    track_time(&mut s, iso(&j["created"]).as_deref());
    if let Some(trees) = j["env"]["initial"]["trees"].as_array() {
        s.workspace_roots = trees.iter().filter_map(|t| str_of(&t["uri"]).and_then(path_of_uri)).collect();
        s.cwd = s.workspace_roots.first().cloned();
    }
    let mut last_role = "";
    let mut last_state_done = false;
    for m in j["messages"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let role = m["role"].as_str().unwrap_or("");
        let text = text_parts(m);
        if role == "user" {
            track_time(&mut s, iso(&m["meta"]["sentAt"]).as_deref());
            if !text.is_empty() {
                add_prompt(&mut s, &text, home);
                last_role = "user";
            }
        } else if role == "assistant" {
            let at = iso(&m["usage"]["timestamp"]);
            track_time(&mut s, at.as_deref());
            bump(&mut s.models, str_of(&m["usage"]["model"]));
            if let Some(parts) = m["content"].as_array() {
                for p in parts.iter().filter(|p| p["type"].as_str() == Some("tool_use")) {
                    bump(&mut s.tool_calls, str_of(&p["name"]));
                }
            }
            if !text.is_empty() {
                s.assistant_messages += 1;
                s.last_reply = Some(text.chars().take(500).collect());
                s.last_reply_at = at;
            }
            last_role = "assistant";
            last_state_done = m["state"]["type"].as_str() == Some("complete") && m["state"]["stopReason"].as_str() == Some("end_turn");
        }
    }
    s.turn = match last_role {
        "user" => Some(TurnState::Running),
        "assistant" if last_state_done => Some(TurnState::Done),
        _ => None,
    };
    if s.title.is_none() {
        s.title = s.prompts.first().map(|p| p.chars().take(80).collect());
    }
    Ok(s)
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    let j = load(fs, Path::new(&s.source_file))?;
    let mut out = Vec::new();
    for m in j["messages"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let role = match m["role"].as_str() {
            Some("user") => "person",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let text = text_parts(m);
        if !text.is_empty() {
            out.push(Turn { role: role.into(), text });
        }
    }
    Ok(out)
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    let ok = id.len() > 2 && id.starts_with("T-") && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if tool == ToolId::Amp && ok {
        Some(format!("amp threads continue {id}"))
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

    const THREAD: &str = r#"{"v":235,"id":"T-abc-123","created":1767225600000,"title":"Fix login",
      "env":{"initial":{"trees":[{"displayName":"proj","uri":"file:///C:/work/proj"}],"platform":{"clientVersion":"0.1.2"}}},
      "messages":[
        {"role":"user","messageId":0,"content":[{"type":"text","text":"Fix the bug"}],"meta":{"sentAt":1767225601000}},
        {"role":"assistant","messageId":1,"content":[{"type":"thinking","thinking":"hm"},{"type":"tool_use","id":"t1","name":"Bash","input":{}}],"usage":{"model":"claude-x","timestamp":"2026-01-01T00:00:02Z"},"state":{"type":"complete","stopReason":"tool_use"}},
        {"role":"user","messageId":2,"content":[{"type":"tool_result","toolUseID":"t1"}]},
        {"role":"assistant","messageId":3,"content":[{"type":"text","text":"Fixed it."}],"usage":{"model":"claude-x","timestamp":"2026-01-01T00:00:05Z"},"state":{"type":"complete","stopReason":"end_turn"}}
      ]}"#;

    fn setup() -> (tempfile::TempDir, PathBuf, SafeFs) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = threads_dir(tmp.path());
        let sfs = SafeFs::new(roots(tmp.path()));
        (tmp, dir, sfs)
    }

    #[test]
    fn reads_threads_and_skips_bad_ones() {
        let (tmp, dir, sfs) = setup();
        write(&dir.join("T-abc-123.json"), THREAD);
        write(&dir.join("T-empty.json"), r#"{"id":"T-empty","created":1,"messages":[]}"#);
        write(&dir.join("T-bad.json"), "not json");
        write(&dir.join("other.json"), THREAD);
        let mut c = SessionCache::new();
        let mut g = GroupCache::new();
        let out = read(&sfs, tmp.path(), "", &mut c, &mut g).unwrap();
        assert_eq!(out.len(), 1);
        let s = &out[0];
        assert_eq!(s.id, "T-abc-123");
        assert_eq!(s.tool, ToolId::Amp);
        assert_eq!(s.title.as_deref(), Some("Fix login"));
        assert_eq!(s.cwd.as_deref(), Some("C:/work/proj"));
        assert_eq!(s.user_messages, 1);
        assert_eq!(s.assistant_messages, 1);
        assert_eq!(s.models.get("claude-x"), Some(&2));
        assert_eq!(s.tool_calls.get("Bash"), Some(&1));
        assert_eq!(s.prompts, vec!["Fix the bug".to_string()]);
        assert_eq!(s.last_reply.as_deref(), Some("Fixed it."));
        assert_eq!(s.turn, Some(TurnState::Done));
        assert_eq!(s.origin.as_deref(), Some("cli"));
        assert!(s.started_at.is_some() && s.ended_at.is_some());
        assert_eq!(read(&sfs, tmp.path(), "", &mut c, &mut g).unwrap().len(), 1);
    }

    #[test]
    fn missing_folder_is_empty() {
        let (tmp, _dir, sfs) = setup();
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn turns_skip_tool_parts() {
        let (tmp, dir, sfs) = setup();
        write(&dir.join("T-abc-123.json"), THREAD);
        let out = read(&sfs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap();
        let t = turns(&sfs, &out[0]).unwrap();
        assert_eq!(t, vec![Turn { role: "person".into(), text: "Fix the bug".into() }, Turn { role: "assistant".into(), text: "Fixed it.".into() }]);
    }

    #[test]
    fn resume_command() {
        assert_eq!(resume(ToolId::Amp, "T-abc-123").as_deref(), Some("amp threads continue T-abc-123"));
        assert_eq!(resume(ToolId::Amp, "T-x; rm -rf /"), None);
        assert_eq!(resume(ToolId::Amp, "abc"), None);
    }
}
