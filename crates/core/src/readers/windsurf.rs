//! Windsurf (Codeium / Cognition, Cascade agent; reportedly renamed "Devin Desktop").
//!
//! STATUS: the real storage of Cascade conversations could NOT be verified. This machine had no
//! Windsurf data, and the public sources disagree:
//! - agent-sessions-doc.pages.dev/session-format says Cascade chats are JSON files under
//!   `<User>/globalStorage/codeium.windsurf/cascade/` with fields `conversationId`, `title`,
//!   `workspace`, `cwd`, `messages[{role, content}]`. This is the only layout implemented here,
//!   and it is unverified against a real install.
//! - Windsurf feedback posts say the Cascade backend keeps trajectories as encrypted/opaque
//!   protobuf `.pb` files (`~/.codeium/windsurf/cascade/*.pb`). Those are NOT decoded; inventorying
//!   them only (as r3nzsec.github.io/irflow-timeline does) gives no content.
//! - cursor-conversations-mcp's windsurf-reader.ts reads `ItemTable` keys (`cascade.chatdata`,
//!   `aiChat.chatdata`, ...) and `cursorDiskKV` rows copied from Cursor's layout; its own code
//!   never names Cascade, so it is a guess. `state.vscdb` is therefore never opened here (it also
//!   holds auth tokens). The Cline/Roo extensions inside Windsurf are covered by readers/cline.rs.
//!
//! What is missing: any decoder for the `.pb` trajectories, and confirmation of the JSON layout.
//! Windsurf is an IDE: there is no resume command. Files that are not JSON of the documented
//! shape, or hold no messages, are skipped individually.
use super::common::{add_prompt, empty_session, iso, read_cached, text_of, track_time, SessionCache, Turn, GroupCache};
use crate::model::{Session, ToolId, Turn as Live};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The tools this reader produces sessions for.
pub const TOOLS: &[ToolId] = &[ToolId::Windsurf];

const MAX_MESSAGES: usize = 5000;

fn user_dir(home: &Path) -> PathBuf {
    if cfg!(windows) {
        home.join("AppData").join("Roaming").join("Windsurf").join("User")
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support").join("Windsurf").join("User")
    } else {
        home.join(".config").join("Windsurf").join("User")
    }
}

fn cascade_dir(home: &Path) -> PathBuf {
    user_dir(home).join("globalStorage").join("codeium.windsurf").join("cascade")
}

/// Folders this reader may open (added to the read allow-list). Only the conversation folder,
/// never `state.vscdb` or other credential-bearing storage.
pub fn roots(home: &Path) -> Vec<PathBuf> {
    vec![cascade_dir(home)]
}

/// ("person" | "assistant", text) pairs, oldest first.
fn messages_of(v: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for m in v["messages"].as_array().into_iter().flatten().take(MAX_MESSAGES) {
        let role = match m["role"].as_str() {
            Some("user") => "person",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let text = text_of(&m["content"], &["text"]).trim().to_string();
        if !text.is_empty() {
            out.push((role.to_string(), text));
        }
    }
    out
}

fn parse(fs: &SafeFs, file: &Path, home: &str) -> Result<Session> {
    let v: Value = serde_json::from_str(&fs.read_text(file)?)?;
    let msgs = messages_of(&v);
    let id = v["conversationId"]
        .as_str()
        .map(String::from)
        .or_else(|| file.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let mut s = empty_session(&id, ToolId::Windsurf, file);
    s.origin = Some("windsurf-ide".into());
    s.turn = Some(Live::Done);
    for (role, text) in &msgs {
        if role == "person" {
            add_prompt(&mut s, text, home);
        } else {
            s.assistant_messages += 1;
            s.last_reply = Some(text.chars().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect());
        }
    }
    if let Some(cwd) = v["cwd"].as_str().or_else(|| v["workspace"].as_str()).filter(|c| !c.is_empty()) {
        s.cwd = Some(cwd.to_string());
        s.workspace_roots = vec![cwd.to_string()];
    }
    s.title = v["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
    let start = iso(&v["createdAt"]);
    let end = iso(&v["updatedAt"]).or_else(|| start.clone());
    track_time(&mut s, start.as_deref());
    track_time(&mut s, end.as_deref());
    Ok(s)
}

/// Every conversation of this tool on this computer.
pub fn read(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, _groups: &mut GroupCache) -> Result<Vec<Session>> {
    let mut out = Vec::new();
    for f in fs.list_files(&cascade_dir(home_dir), true, Some(&|n: &str| n.ends_with(".json"))) {
        let Ok(s) = read_cached(fs, &f, files, || parse(fs, &f, home)) else { continue };
        if s.user_messages == 0 && s.assistant_messages == 0 {
            continue;
        }
        out.push(s);
    }
    Ok(out)
}

/// What the person and the assistant said, for handoff notes and the archive.
pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    let v: Value = serde_json::from_str(&fs.read_text(Path::new(&s.source_file))?)?;
    Ok(messages_of(&v).into_iter().map(|(role, text)| Turn { role, text }).collect())
}

/// The shell command that reopens a conversation of `tool`, if the tool can.
pub fn resume(_tool: ToolId, _id: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_documented_json_and_skips_bad_files() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let dir = cascade_dir(home);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a.json"),
            r#"{"conversationId":"c1","title":"Fix bug","cwd":"D:\\proj","createdAt":1700000000000,"messages":[
               {"role":"user","content":"Fix it"},{"role":"assistant","content":[{"type":"text","text":"Done."}]},{"role":"tool","content":"x"}]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("empty.json"), r#"{"messages":[]}"#).unwrap();
        std::fs::write(dir.join("bad.json"), "not json").unwrap();
        std::fs::write(dir.join("x.pb"), [1u8, 2, 3]).unwrap();
        let fs = SafeFs::new(roots(home));
        let mut files = SessionCache::new();
        let s = read(&fs, home, "", &mut files, &mut GroupCache::new()).unwrap();
        assert_eq!(s.len(), 1);
        let a = &s[0];
        assert_eq!((a.id.as_str(), a.tool), ("c1", ToolId::Windsurf));
        assert_eq!(a.origin.as_deref(), Some("windsurf-ide"));
        assert_eq!(a.title.as_deref(), Some("Fix bug"));
        assert_eq!(a.prompts, vec!["Fix it".to_string()]);
        assert_eq!(a.assistant_messages, 1);
        assert_eq!(a.last_reply.as_deref(), Some("Done."));
        assert_eq!(a.cwd.as_deref(), Some("D:\\proj"));
        assert_eq!(read(&fs, home, "", &mut files, &mut GroupCache::new()).unwrap().len(), 1);
        let t = turns(&fs, a).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0], Turn { role: "person".into(), text: "Fix it".into() });
    }

    #[test]
    fn missing_folder_and_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let fs = SafeFs::new(roots(tmp.path()));
        assert!(read(&fs, tmp.path(), "", &mut SessionCache::new(), &mut GroupCache::new()).unwrap().is_empty());
        assert_eq!(resume(ToolId::Windsurf, "c1"), None);
        assert_eq!(roots(Path::new("/h")).len(), 1);
    }
}
