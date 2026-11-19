//! Crewroom's own folder (`~/.crewroom`), the only place Crewroom writes.
use crate::paths::home_dir;
use crate::staff::crew::{empty_crew, Crew};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// Crewroom's own folder. Override with CREWROOM_HOME (tests, portable installs).
pub fn data_dir() -> PathBuf {
    data_dir_with(std::env::var("CREWROOM_HOME").ok().as_deref(), &home_dir())
}

/// Like [`data_dir`], with the environment value and home folder given.
pub fn data_dir_with(crewroom_home: Option<&str>, home: &Path) -> PathBuf {
    match crewroom_home.filter(|h| !h.is_empty()) {
        Some(h) => PathBuf::from(h),
        None => home.join(".crewroom"),
    }
}

pub fn crew_file(dir: &Path) -> PathBuf {
    dir.join("crew.json")
}

/// Loads the crew; an empty crew when there is no file yet.
pub fn load_crew(dir: &Path) -> Result<Crew> {
    load_crew_checked(dir).map(|(crew, _)| crew)
}

fn known_tool(r: &Value) -> bool {
    r.get("tool").map_or(false, |t| serde_json::from_value::<crate::model::ToolId>(t.clone()).is_ok())
}

/// Drops the session pointers whose tool this version does not know (written by a newer version),
/// so one new tool never makes the whole crew unreadable. Returns how many were dropped.
fn drop_unknown_tools(v: &mut Value) -> usize {
    let mut dropped = 0;
    if let Some(members) = v["members"].as_array_mut() {
        for m in members {
            if let Some(list) = m["sessions"].as_array_mut() {
                let before = list.len();
                list.retain(known_tool);
                dropped += before - list.len();
            }
        }
    }
    if let Some(list) = v["unplaced"].as_array_mut() {
        let before = list.len();
        list.retain(|u| u.get("session").map_or(true, known_tool));
        dropped += before - list.len();
    }
    dropped
}

/// Like [`load_crew`], also saying how many session pointers were skipped because their tool is
/// unknown to this version (the file came from a newer one). Nothing is written here.
pub fn load_crew_checked(dir: &Path) -> Result<(Crew, usize)> {
    let file = crew_file(dir);
    let text = match fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((empty_crew(None), 0)),
        Err(e) => return Err(e.into()),
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut v: Value = serde_json::from_str(text)?;
    let ok = v["version"] == 1 && v["members"].is_array() && v["unplaced"].is_array();
    if !ok {
        return Err(anyhow!("{} is not a crew file this version understands.", file.display()));
    }
    let skipped = drop_unknown_tools(&mut v);
    let crew = serde_json::from_value(v).map_err(|e| anyhow!("{} is not a crew file this version understands: {e}", file.display()))?;
    Ok((crew, skipped))
}

/// Keeps one copy of a crew file that holds things this version cannot read, before anything saves over it.
pub fn keep_newer_copy(dir: &Path) {
    let from = crew_file(dir);
    let to = dir.join("crew.json.newer.bak");
    if from.exists() && !to.exists() {
        let _ = fs::copy(&from, &to);
    }
}

/// Writes atomically: a crash never leaves a half-written crew file.
pub fn save_crew(dir: &Path, crew: &Crew) -> Result<()> {
    fs::create_dir_all(dir)?;
    let file = crew_file(dir);
    let tmp = dir.join("crew.json.tmp");
    let mut text = serde_json::to_string_pretty(crew)?;
    text.push('\n');
    fs::write(&tmp, text)?;
    if let Err(e) = fs::rename(&tmp, &file) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ToolId;
    use crate::staff::crew::{SessionRef, Unplaced};

    #[test]
    fn uses_crewroom_home_when_set_else_dot_crewroom() {
        assert_eq!(data_dir_with(Some("/data"), Path::new("/home/x")), PathBuf::from("/data"));
        assert_eq!(data_dir_with(None, Path::new("/home/x")), Path::new("/home/x").join(".crewroom"));
        assert_eq!(data_dir_with(Some(""), Path::new("/home/x")), Path::new("/home/x").join(".crewroom"));
    }

    #[test]
    fn empty_crew_without_file_and_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("nested");
        assert!(load_crew(&dir).unwrap().members.is_empty());
        let mut crew = empty_crew(Some("2026-11-08T00:00:00Z"));
        crew.unplaced.push(Unplaced {
            session: SessionRef {
                tool: ToolId::Codex,
                id: "x".into(),
                title: None,
                label: None,
                folder: None,
                started_at: None,
                origin: None,
                user_messages: 1,
                placed_at: None,
                placed_by: None,
                brief_at: None,
                extra: Default::default(),
            },
            reason: "r".into(),
            hidden: None,
            extra: Default::default(),
        });
        save_crew(&dir, &crew).unwrap();
        assert_eq!(load_crew(&dir).unwrap(), crew);
        let raw = fs::read_to_string(crew_file(&dir)).unwrap();
        assert!(raw.ends_with("}\n"));
        assert!(!dir.join("crew.json.tmp").exists());
    }

    #[test]
    fn a_tool_this_version_does_not_know_skips_only_that_conversation() {
        let tmp = tempfile::tempdir().unwrap();
        let text = r#"{"version":1,"members":[{"id":"ada","name":"Ada","role":"Dev","summary":"s","confidence":"medium","reason":"r","sessions":[{"tool":"claude-code","id":"a","userMessages":2},{"tool":"brand-new-tool","id":"b","userMessages":1}],"createdAt":"t","updatedAt":"t"}],"unplaced":[{"session":{"tool":"brand-new-tool","id":"c","userMessages":1},"reason":"x"},{"session":{"tool":"codex","id":"d","userMessages":1},"reason":"y"}],"updatedAt":"t"}"#;
        fs::write(crew_file(tmp.path()), text).unwrap();
        let (crew, skipped) = load_crew_checked(tmp.path()).unwrap();
        assert_eq!(skipped, 2);
        assert_eq!(crew.members[0].sessions.len(), 1);
        assert_eq!(crew.unplaced.len(), 1);
        assert_eq!(load_crew(tmp.path()).unwrap(), crew);
        // Nothing is written by loading; the copy is made on request, once.
        assert!(!tmp.path().join("crew.json.newer.bak").exists());
        keep_newer_copy(tmp.path());
        fs::write(crew_file(tmp.path()), "{}").unwrap();
        keep_newer_copy(tmp.path());
        assert!(fs::read_to_string(tmp.path().join("crew.json.newer.bak")).unwrap().contains("brand-new-tool"));
    }

    #[test]
    fn rejects_foreign_files_and_reads_version_one() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(crew_file(tmp.path()), r#"{"version":2,"members":[],"unplaced":[]}"#).unwrap();
        assert!(load_crew(tmp.path()).is_err());
        fs::write(
            crew_file(tmp.path()),
            "{\n  \"version\": 1,\n  \"members\": [\n    {\"id\":\"ada\",\"name\":\"Ada\",\"role\":\"Dev\",\"summary\":\"s\",\"confidence\":\"medium\",\"reason\":\"r\",\"sessions\":[{\"tool\":\"claude-code\",\"id\":\"a\",\"userMessages\":2,\"placedBy\":\"ai\"}],\"createdAt\":\"t\",\"updatedAt\":\"t\"}\n  ],\n  \"unplaced\": [],\n  \"updatedAt\": \"t\"\n}\n",
        )
        .unwrap();
        let c = load_crew(tmp.path()).unwrap();
        assert_eq!(c.members[0].sessions[0].tool, ToolId::ClaudeCode);
    }
}
