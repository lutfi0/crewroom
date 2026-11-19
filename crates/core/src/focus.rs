//! Brings the window that holds a session to the front (Windows only), through an embedded
//! PowerShell script.
use crate::model::{LiveSession, Session, ToolId};
use crate::staff::digest::folder_label;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// PowerShell that finds the window a session lives in and brings it to the front.
pub const FOCUS_SCRIPT: &str = include_str!("focus.ps1");

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusRequest {
    pub session_id: String,
    /// Processes known to run the session (Claude Code's live files give these).
    pub pids: Vec<u32>,
    /// Processes known to run a different conversation: never guessed to be this one.
    #[serde(default)]
    pub other_pids: Vec<u32>,
    /// Command-line tools to use when exactly one copy is running and nothing names the session.
    pub cli_names: Vec<String>,
    /// Desktop apps the session may live in, as process names without .exe.
    pub app_names: Vec<String>,
    /// Words a matching window title may contain (project folder, session title).
    pub title_hints: Vec<String>,
    /// Words a Windows Terminal tab title may contain (session title, live session name).
    pub tab_hints: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusResult {
    /// The session's window was found.
    pub ok: bool,
    /// Windows allowed bringing it to the front.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front: Option<bool>,
    /// How the window was found: "process", "console" or "app".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how: Option<String>,
    /// Process that owns the window, for example WindowsTerminal.exe or Code.exe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Windows Terminal tab that was selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn failure(msg: impl Into<String>) -> FocusResult {
    FocusResult { ok: false, error: Some(msg.into()), ..Default::default() }
}

/// Where each origin's sessions usually live, when no process names the session.
fn apps_for(origin: &str) -> Option<&'static [&'static str]> {
    Some(match origin {
        "claude-desktop" => &["Claude"],
        "claude-vscode" | "codex_vscode" | "vscode-chat" => &["Code"],
        "codex_work_desktop" | "codex-desktop" => &["ChatGPT", "Codex"],
        "antigravity" => &["Antigravity"],
        "zcode" => &["ZCode"],
        _ => return None,
    })
}

fn clis_for(tool: ToolId) -> &'static [&'static str] {
    match tool {
        ToolId::ClaudeCode => &["claude.exe"],
        ToolId::Codex => &["codex.exe"],
        ToolId::Kimi => &["kimi.exe"],
        ToolId::Antigravity => &["agy.exe"],
        ToolId::Zcode => &[],
        ToolId::GeminiCli => &["gemini.exe"],
        ToolId::Qwen => &["qwen.exe"],
        ToolId::Copilot => &["copilot.exe"],
        ToolId::Cursor => &["cursor-agent.exe", "agent.exe"],
        ToolId::OpenCode => &["opencode.exe"],
        ToolId::Goose => &["goose.exe"],
        ToolId::Amp => &["amp.exe"],
        ToolId::MiniMax => &["mcode.exe"],
        ToolId::Mimo => &["mimo.exe"],
        ToolId::Muse => &["muse.exe"],
        ToolId::OpenClaw => &["openclaw.exe"],
        ToolId::Hermes => &["hermes.exe"],
        ToolId::Grok => &["grok.exe"],
        ToolId::Windsurf => &[],
        ToolId::Cline | ToolId::Roo => &[],
    }
}

/// Strips the spinner Claude Code puts in front of a terminal title.
fn hint(s: Option<&str>) -> Option<String> {
    let t = s?.trim_start_matches(|c: char| !c.is_alphanumeric()).trim();
    if t.is_empty() {
        None
    } else {
        Some(t.chars().take(60).collect())
    }
}

pub fn focus_request(session: &Session, live: &[LiveSession]) -> FocusRequest {
    // The same session can be open in two places; try the most recently active first.
    let mut mine: Vec<&LiveSession> = live.iter().filter(|l| l.process_alive && l.session_id == session.id && l.pid > 0).collect();
    let busy = |l: &LiveSession| (l.status.as_deref() == Some("busy")) as i32;
    mine.sort_by(|a, b| {
        busy(b)
            .cmp(&busy(a))
            .then_with(|| b.updated_at.as_deref().unwrap_or("").cmp(a.updated_at.as_deref().unwrap_or("")))
    });
    let folder = folder_label(session);
    let is_cli = match session.origin.as_deref() {
        None | Some("") => true,
        Some(o) => ["cli", "terminal", "exec", "kimi-code"].iter().any(|k| o.contains(k)),
    };
    let app_names: Vec<String> = match apps_for(session.origin.as_deref().unwrap_or("")) {
        Some(a) => a.iter().map(|s| s.to_string()).collect(),
        None => match session.tool {
            ToolId::Antigravity => vec!["Antigravity".into()],
            ToolId::Zcode => vec!["ZCode".into()],
            _ => vec![],
        },
    };
    let mut title_hints = vec![];
    if folder != "-" {
        title_hints.push(folder);
    }
    title_hints.extend(hint(session.title.as_deref()));
    let mut tab_hints: Vec<String> = hint(session.title.as_deref()).into_iter().collect();
    tab_hints.extend(mine.iter().filter_map(|l| hint(l.name.as_deref())));
    FocusRequest {
        session_id: session.id.clone(),
        pids: mine.iter().map(|l| l.pid).collect(),
        other_pids: live.iter().filter(|l| l.process_alive && l.session_id != session.id && l.pid > 0).map(|l| l.pid).collect(),
        cli_names: if is_cli { clis_for(session.tool).iter().map(|s| s.to_string()).collect() } else { vec![] },
        app_names,
        title_hints,
        tab_hints,
    }
}

/// Brings the window that holds a session to the front: a terminal (selecting the right Windows
/// Terminal tab), VS Code, or a desktop app. Windows only; elsewhere it reports not found.
pub fn focus_session(req: &FocusRequest, work_dir: &Path) -> FocusResult {
    #[cfg(not(windows))]
    {
        let _ = (req, work_dir);
        failure("Only supported on Windows for now.")
    }
    #[cfg(windows)]
    {
        run_windows(req, work_dir)
    }
}

#[cfg(windows)]
fn run_windows(req: &FocusRequest, work_dir: &Path) -> FocusResult {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    let dir = work_dir.join("focus");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return failure(e.to_string());
    }
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let stamp = format!("{nanos}-{}", std::process::id());
    let script = dir.join("focus.ps1");
    let in_file = dir.join(format!("{stamp}.in.json"));
    let out_file = dir.join(format!("{stamp}.out.json"));

    let outcome = (|| -> Result<FocusResult, String> {
        let mut text = String::from("\u{feff}");
        text.push_str(FOCUS_SCRIPT);
        std::fs::write(&script, text).map_err(|e| e.to_string())?;
        std::fs::write(&in_file, serde_json::to_string(req).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let mut child = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .arg("-InFile")
            .arg(&in_file)
            .arg("-OutFile")
            .arg(&out_file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map_err(|e| e.to_string())?;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if started.elapsed() > Duration::from_secs(20) {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("Finding the window took too long.".into());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        let text = std::fs::read_to_string(&out_file).map_err(|e| e.to_string())?;
        let text = text.trim_start_matches('\u{feff}');
        serde_json::from_str::<FocusResult>(text).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_file(&in_file);
    let _ = std::fs::remove_file(&out_file);
    outcome.unwrap_or_else(failure)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readers::common::empty_session;

    #[test]
    fn script_is_embedded() {
        assert!(FOCUS_SCRIPT.contains("CrewroomWin"));
        assert!(FOCUS_SCRIPT.contains("param([string]$InFile"));
    }

    #[test]
    fn builds_a_request_from_a_live_session() {
        let mut s = empty_session("abc", ToolId::ClaudeCode, Path::new("/x"));
        s.title = Some("\u{2733} Game menus".into());
        s.origin = Some("cli".into());
        s.cwd = Some("D:\\Projects\\storyapp".into());
        let live = LiveSession {
            tool: ToolId::ClaudeCode,
            session_id: "abc".into(),
            pid: 42,
            process_alive: true,
            status: Some("busy".into()),
            origin: None,
            name: Some("game-menus".into()),
            cwd: None,
            updated_at: None,
            tool_version: None,
        };
        let r = focus_request(&s, &[live]);
        assert_eq!(r.pids, vec![42]);
        assert_eq!(r.cli_names, vec!["claude.exe"]);
        assert_eq!(r.title_hints, vec!["storyapp", "Game menus"]);
        assert_eq!(r.tab_hints, vec!["Game menus", "game-menus"]);
        assert!(r.app_names.is_empty());
        let json = serde_json::to_value(&r).unwrap();
        assert!(json.get("sessionId").is_some() && json.get("tabHints").is_some());
    }

    #[test]
    fn another_conversations_process_is_not_a_guess() {
        let s = empty_session("freelancer", ToolId::ClaudeCode, Path::new("/x"));
        let other = LiveSession {
            tool: ToolId::ClaudeCode,
            session_id: "other".into(),
            pid: 77,
            process_alive: true,
            status: None,
            origin: None,
            name: None,
            cwd: None,
            updated_at: None,
            tool_version: None,
        };
        let r = focus_request(&s, &[other]);
        assert!(r.pids.is_empty());
        assert_eq!(r.other_pids, vec![77]);
        assert!(FOCUS_SCRIPT.contains("otherPids"));
    }

    #[test]
    fn vscode_sessions_look_in_code() {
        let mut s = empty_session("x", ToolId::ClaudeCode, Path::new("/x"));
        s.origin = Some("claude-vscode".into());
        let r = focus_request(&s, &[]);
        assert_eq!(r.app_names, vec!["Code"]);
        assert!(r.cli_names.is_empty());
    }

    #[cfg(not(windows))]
    #[test]
    fn not_windows_reports_error() {
        let r = focus_session(&FocusRequest::default(), Path::new("."));
        assert!(!r.ok && r.error.is_some());
    }
}
