//! A conversation as the desk shows it: what was said, plus what the tool did in between (the steps
//! it took) and the pictures that came up. Claude Code keeps all of that in its history; for the
//! other tools the desk gets what was said, as `handoff::read_turns` reads it.
use crate::handoff::{read_turns, ReadTurnsOpts};
use crate::model::{Session, ToolId};
use crate::paths::{read_roots, tool_paths};
use crate::readers::common::{parse_line, str_of};
use crate::redact::{redact, RedactOpts};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// Text a person did not type: command wrappers, reminders, interrupt markers.
static NOT_TYPED: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(<|\[Request interrupted|Caveat:)").unwrap());
/// A full path to a picture, as it appears in an answer or a command.
static PICTURE_PATH: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?i)(?:[A-Za-z]:[\\/]|/(?:Users|home|tmp|var|mnt)/)[^\s"'`<>|*?\r\n]*\.(?:png|jpe?g|gif|webp|bmp)"#).unwrap());
static PICTURE_NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\.(png|jpe?g|gif|webp|bmp)$").unwrap());

/// Pictures kept inside a history file are shown up to this size; larger ones are only mentioned.
const MAX_INLINE_PICTURE: usize = 3_000_000;
const MAX_PICTURES: usize = 8;

/// One thing the tool did while answering: which of its tools it used and on what.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub name: String,
    /// The command, file or search it was about. Redacted and shortened.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub what: String,
    /// The file it touched, as a full path, so the person can be taken to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// A picture in the conversation: a file on this computer, or one the tool kept inside its history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Picture {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// A `data:` address holding the picture itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

/// One message of a conversation. `role` is "person" or "assistant".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TalkTurn {
    pub role: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<Picture>,
}

impl TalkTurn {
    fn new(role: &str, text: String) -> Self {
        TalkTurn { role: role.to_string(), text, steps: vec![], pictures: vec![] }
    }
}

fn is_picture(path: &str) -> bool {
    PICTURE_NAME.is_match(path)
}

fn add_picture(list: &mut Vec<Picture>, p: Picture) {
    if list.len() < MAX_PICTURES && !list.contains(&p) {
        list.push(p);
    }
}

/// Full paths to pictures mentioned in a piece of text.
fn pictures_in(text: &str, into: &mut Vec<Picture>) {
    for m in PICTURE_PATH.find_iter(text) {
        add_picture(into, Picture { path: Some(m.as_str().trim_end_matches(['.', ',', ')', ']']).to_string()), data: None });
    }
}

/// A picture part of a message (`{"type":"image","source":{...}}`), when it is small enough to show.
fn inline_picture(part: &Value) -> Option<Picture> {
    let src = &part["source"];
    let (kind, data) = (str_of(&src["media_type"])?, str_of(&src["data"])?);
    if src["type"] != "base64" || !kind.starts_with("image/") || data.len() > MAX_INLINE_PICTURE {
        return None;
    }
    Some(Picture { path: None, data: Some(format!("data:{kind};base64,{data}")) })
}

/// What a step was about, from the tool's input: the fields tools commonly name their subject with.
fn step_of(part: &Value, home: &str) -> Step {
    let input = &part["input"];
    let path = ["file_path", "notebook_path", "path"].iter().find_map(|k| str_of(&input[*k])).map(String::from);
    let subject = ["command", "file_path", "notebook_path", "pattern", "query", "url", "description", "prompt", "path", "skill"].iter().find_map(|k| str_of(&input[*k])).unwrap_or("");
    Step {
        name: str_of(&part["name"]).unwrap_or("").to_string(),
        what: redact(subject, RedactOpts { home: Some(home), max_length: Some(160), keep_lines: false }),
        // Only a real file can be shown to the person; a folder or a pattern is left as text.
        path: path.filter(|p| Path::new(p).is_absolute()),
    }
}

fn read_claude(fs: &SafeFs, file: &Path, home: &str, max: usize) -> Result<Vec<TalkTurn>> {
    let clean = |t: &str| redact(t, RedactOpts { home: Some(home), max_length: Some(max), keep_lines: true });
    let mut turns: Vec<TalkTurn> = vec![];
    for line in fs.lines(file)? {
        let Some(j) = parse_line(&line) else { continue };
        if j["isSidechain"] == true || j["isMeta"] == true {
            continue;
        }
        let who = match j["type"].as_str() {
            Some("user") => "person",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let content = &j["message"]["content"];
        let parts: Vec<Value> = match content {
            Value::String(s) => vec![serde_json::json!({ "type": "text", "text": s })],
            Value::Array(a) => a.clone(),
            _ => continue,
        };
        let mut text = String::new();
        let mut steps: Vec<Step> = vec![];
        let mut pictures: Vec<Picture> = vec![];
        for p in &parts {
            match p["type"].as_str() {
                Some("text") => {
                    if let Some(t) = p["text"].as_str() {
                        if !text.is_empty() {
                            text.push(' ');
                        }
                        text.push_str(t);
                    }
                }
                Some("image") => {
                    if let Some(pic) = inline_picture(p) {
                        add_picture(&mut pictures, pic);
                    }
                }
                Some("tool_use") if who == "assistant" => {
                    let s = step_of(p, home);
                    if let Some(path) = s.path.as_deref().filter(|x| is_picture(x)) {
                        add_picture(&mut pictures, Picture { path: Some(path.to_string()), data: None });
                    }
                    if let Some(cmd) = str_of(&p["input"]["command"]) {
                        pictures_in(cmd, &mut pictures);
                    }
                    steps.push(s);
                }
                // What a step gave back can hold a picture (a screenshot, a file that was looked at).
                Some("tool_result") => {
                    if let Some(inner) = p["content"].as_array() {
                        for x in inner.iter().filter(|x| x["type"] == "image") {
                            if let Some(pic) = inline_picture(x) {
                                add_picture(&mut pictures, pic);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let typed = text.trim();
        let said = if typed.is_empty() || (who == "person" && NOT_TYPED.is_match(typed)) { String::new() } else { clean(typed) };
        if who == "assistant" {
            pictures_in(typed, &mut pictures);
        }
        if who == "person" && !said.is_empty() {
            let mut t = TalkTurn::new("person", said);
            t.pictures = pictures;
            turns.push(t);
            continue;
        }
        if said.is_empty() && steps.is_empty() && pictures.is_empty() {
            continue;
        }
        // Steps and their results belong to the answer being worked on: they join the assistant's
        // current message until it says something, and what it says next starts a new one.
        match turns.last_mut().filter(|t| t.role == "assistant" && t.text.is_empty()) {
            Some(open) => {
                open.text = said;
                open.steps.extend(steps);
                for p in pictures {
                    add_picture(&mut open.pictures, p);
                }
            }
            None => {
                let mut t = TalkTurn::new("assistant", said);
                t.steps = steps;
                t.pictures = pictures;
                turns.push(t);
            }
        }
    }
    Ok(turns)
}

/// Reads one conversation for the desk. Secrets are redacted; `max_length` caps each message.
pub fn read_talk(session: &Session, opts: &ReadTurnsOpts) -> Result<Vec<TalkTurn>> {
    if session.tool != ToolId::ClaudeCode {
        return Ok(read_turns(session, opts)?.into_iter().map(|t| TalkTurn::new(&t.role, t.text)).collect());
    }
    let paths = tool_paths(opts.home);
    let owned;
    let fs: &SafeFs = match opts.fs {
        Some(f) => f,
        None => {
            owned = SafeFs::new(read_roots(&paths));
            &owned
        }
    };
    read_claude(fs, Path::new(&session.source_file), &paths.home.to_string_lossy(), opts.max_length.unwrap_or(4000))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readers::common::empty_session;
    use serde_json::json;

    #[test]
    fn reads_what_was_said_with_the_steps_and_pictures_in_between() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".claude").join("projects").join("p");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("s.jsonl");
        let shot = if cfg!(windows) { r"C:\work\out\shot.png" } else { "/home/me/out/shot.png" };
        let code = if cfg!(windows) { r"C:\work\src\menu.rs" } else { "/home/me/src/menu.rs" };
        let lines = [
            json!({"type":"user","message":{"content":[{"type":"text","text":"Fix the menu, key sk-abcdefghijklmnop"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}}]}}),
            json!({"type":"user","isMeta":true,"message":{"content":"meta"}}),
            json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":""},{"type":"tool_use","name":"Read","input":{"file_path":code}}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","content":"fn menu() {}"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":format!("shoot --out {shot}")}}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"Done, see the screenshot."}]}}),
            json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"side"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"Anything else?"}]}}),
        ];
        std::fs::write(&file, lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n")).unwrap();
        let s = empty_session("s", ToolId::ClaudeCode, &file);
        let turns = read_talk(&s, &ReadTurnsOpts { home: Some(tmp.path()), ..Default::default() }).unwrap();
        assert_eq!(turns.iter().map(|t| t.role.as_str()).collect::<Vec<_>>(), vec!["person", "assistant", "assistant"]);
        assert!(!turns[0].text.contains("abcdefghijklmnop"));
        assert_eq!(turns[0].pictures, vec![Picture { path: None, data: Some("data:image/png;base64,AAAA".into()) }]);
        assert_eq!(turns[1].text, "Done, see the screenshot.");
        assert_eq!(turns[1].steps.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["Read", "Bash"]);
        assert_eq!(turns[1].steps[0].path.as_deref(), Some(code));
        assert_eq!(turns[1].steps[1].path, None);
        assert_eq!(turns[1].pictures, vec![Picture { path: Some(shot.into()), data: None }]);
        assert_eq!((turns[2].text.as_str(), turns[2].steps.len()), ("Anything else?", 0));
    }

    #[test]
    fn other_tools_give_what_was_said() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".codex").join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("rollout.jsonl");
        let l = json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"OK"}]}});
        std::fs::write(&file, format!("{l}\n")).unwrap();
        let s = empty_session("cx", ToolId::Codex, &file);
        let turns = read_talk(&s, &ReadTurnsOpts { home: Some(tmp.path()), ..Default::default() }).unwrap();
        assert_eq!(turns, vec![TalkTurn::new("assistant", "OK".into())]);
    }
}
