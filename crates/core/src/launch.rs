//! Opening the person's AI tools: terminal commands, desktop apps and the commands that start or
//! resume a conversation as one of Crewroom's agents. Crewroom only starts a tool; the tool signs
//! in itself.
use crate::agent_marks::codex_instructions;
use crate::handoff::HandoffNote;
use crate::model::ToolId;
use crate::readers::extra;
use crate::paths::home_dir;
use crate::staff::start::{start_plan, StartPlan};
use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Windows: do not flash a console window for a helper process.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Windows: DETACHED_PROCESS, so a started tool outlives Crewroom.
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LauncherKind {
    Cli,
    App,
}

/// An AI tool Crewroom can open: a command-line tool in a terminal, or a desktop app. Crewroom only
/// starts it; the tool signs in itself. The command builders are not serialized.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Launcher {
    pub id: &'static str,
    pub label: &'static str,
    /// Command on PATH (terminal tools), or the app's executable name (desktop apps).
    pub command: &'static str,
    pub kind: LauncherKind,
    /// Desktop apps: where the program may be installed. %VARS% and ~ are expanded.
    pub paths: &'static [&'static str],
    /// Desktop apps that open a project folder given on the command line (editors).
    pub opens_folder: bool,
    /// Where to get it, for the "not installed" list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<&'static str>,
    /// The history tool whose sessions this launcher can resume.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resumes: Option<ToolId>,
    #[serde(skip)]
    pub resume: Option<fn(&str) -> String>,
    /// Resumes a session and sends it a first message, for tools that take one on the command line.
    #[serde(skip)]
    pub resume_with: Option<fn(&str, &str) -> String>,
    /// Starts the tool on a prompt. Tools without an interactive start-with-prompt option leave it out.
    #[serde(skip)]
    pub start: Option<fn(&str) -> String>,
    /// Starts the tool as one of Crewroom's agents, as the tool's own agent (see staff/native.rs).
    #[serde(skip)]
    pub agent_start: Option<fn(&AgentRun) -> String>,
    /// Resumes a conversation as that agent, with a first message when given and the tool takes one.
    #[serde(skip)]
    pub agent_resume: Option<fn(&str, &AgentRun, Option<&str>) -> String>,
}

/// What a tool needs to run a member as its own agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRun {
    pub id: String,
    /// Crewroom's Claude Code plugin folder, holding every agent.
    pub plugin_dir: String,
    /// This agent's definition (front matter plus brief), for Claude Code and Kimi.
    pub file: String,
    /// The plain brief, for Codex to read.
    pub brief: String,
    /// Crewroom's folder holding this agent for Antigravity (.agents/agents/<id>.md).
    pub agy_dir: String,
    /// The agent is installed in its own tool's agents folder, so the tool finds it by name
    /// anywhere. Otherwise Crewroom hands it over from its own folders for that session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<bool>,
}

/// What a new agent conversation says first, so the person sees who answered.
const HELLO: &str = "Introduce yourself in one line and wait for my first task.";

fn then(p: Option<&str>) -> String {
    match p {
        Some(p) if !p.is_empty() => format!(" \"{p}\""),
        _ => String::new(),
    }
}

fn is_installed_agent(a: &AgentRun) -> bool {
    a.installed == Some(true)
}

fn claude_agent(a: &AgentRun) -> String {
    if is_installed_agent(a) {
        format!("--agent {}", a.id)
    } else {
        format!("--plugin-dir \"{}\" --agent crewroom:{}", a.plugin_dir, a.id)
    }
}

fn agy_agent(a: &AgentRun) -> String {
    if is_installed_agent(a) {
        format!("--agent {}", a.id)
    } else {
        format!("--add-dir \"{}\" --agent {}", a.agy_dir, a.id)
    }
}

fn base(id: &'static str, label: &'static str, command: &'static str, site: &'static str) -> Launcher {
    Launcher {
        id,
        label,
        command,
        kind: LauncherKind::Cli,
        paths: &[],
        opens_folder: false,
        site: Some(site),
        resumes: None,
        resume: None,
        resume_with: None,
        start: None,
        agent_start: None,
        agent_resume: None,
    }
}

fn app(id: &'static str, label: &'static str, command: &'static str, paths: &'static [&'static str], opens_folder: bool, resumes: Option<ToolId>, site: &'static str) -> Launcher {
    Launcher { kind: LauncherKind::App, paths, opens_folder, resumes, ..base(id, label, command, site) }
}

// Closures that capture nothing become plain function pointers at these call sites.
fn f1(f: fn(&str) -> String) -> Option<fn(&str) -> String> {
    Some(f)
}
fn f2(f: fn(&str, &str) -> String) -> Option<fn(&str, &str) -> String> {
    Some(f)
}
fn fa(f: fn(&AgentRun) -> String) -> Option<fn(&AgentRun) -> String> {
    Some(f)
}
fn fr(f: fn(&str, &AgentRun, Option<&str>) -> String) -> Option<fn(&str, &AgentRun, Option<&str>) -> String> {
    Some(f)
}

fn build_launchers() -> Vec<Launcher> {
    vec![
        Launcher {
            resumes: Some(ToolId::ClaudeCode),
            resume: f1(|id| format!("claude --resume {id}")),
            resume_with: f2(|id, p| format!("claude --resume {id} \"{p}\"")),
            agent_start: fa(|a| format!("claude {} \"{HELLO}\"", claude_agent(a))),
            agent_resume: fr(|id, a, p| format!("claude --resume {id} {}{}", claude_agent(a), then(p))),
            start: f1(|p| format!("claude \"{p}\"")),
            ..base("claude", "Claude Code", "claude", "https://docs.claude.com/en/docs/claude-code/overview")
        },
        Launcher {
            resumes: Some(ToolId::Codex),
            resume: f1(|id| format!("codex resume {id}")),
            resume_with: f2(|id, p| format!("codex resume {id} \"{p}\"")),
            agent_start: fa(|a| format!("codex -c \"developer_instructions='{}'\" \"{HELLO}\"", codex_instructions(&a.id, &a.brief))),
            agent_resume: fr(|id, a, p| format!("codex resume {id} -c \"developer_instructions='{}'\"{}", codex_instructions(&a.id, &a.brief), then(p))),
            start: f1(|p| format!("codex \"{p}\"")),
            ..base("codex", "Codex", "codex", "https://github.com/openai/codex")
        },
        Launcher {
            resumes: Some(ToolId::Antigravity),
            resume: f1(|id| format!("agy --conversation {id}")),
            agent_start: fa(|a| format!("agy {} -i \"{HELLO}\"", agy_agent(a))),
            agent_resume: fr(|id, a, p| format!("agy --conversation {id} {}{}", agy_agent(a), p.filter(|x| !x.is_empty()).map(|x| format!(" -i \"{x}\"")).unwrap_or_default())),
            start: f1(|p| format!("agy -i \"{p}\"")),
            ..base("agy", "Antigravity", "agy", "https://antigravity.google")
        },
        Launcher {
            resumes: Some(ToolId::Kimi),
            resume: f1(|id| format!("kimi -S {id}")),
            // Kimi takes an agent only for a new session; a resumed one keeps the agent it began with.
            agent_start: fa(|a| if is_installed_agent(a) { format!("kimi --agent {}", a.id) } else { format!("kimi --agent-file \"{}\"", a.file) }),
            agent_resume: fr(|id, _, _| format!("kimi -S {id}")),
            ..base("kimi", "Kimi Code", "kimi", "https://www.kimi.com/code")
        },
        Launcher { resumes: Some(ToolId::GeminiCli), resume: f1(|id| extra::resume(ToolId::GeminiCli, id).unwrap_or_default()), start: f1(|p| format!("gemini -i \"{p}\"")), ..base("gemini", "Gemini CLI", "gemini", "https://github.com/google-gemini/gemini-cli") },
        Launcher { resumes: Some(ToolId::Copilot), resume: f1(|id| extra::resume(ToolId::Copilot, id).unwrap_or_default()), ..base("copilot", "GitHub Copilot CLI", "copilot", "https://github.com/github/copilot-cli") },
        Launcher { resumes: Some(ToolId::Qwen), resume: f1(|id| extra::resume(ToolId::Qwen, id).unwrap_or_default()), start: f1(|p| format!("qwen -i \"{p}\"")), ..base("qwen", "Qwen Code", "qwen", "https://github.com/QwenLM/qwen-code") },
        Launcher { resumes: Some(ToolId::OpenCode), resume: f1(|id| extra::resume(ToolId::OpenCode, id).unwrap_or_default()), ..base("opencode", "OpenCode", "opencode", "https://opencode.ai") },
        base("aider", "Aider", "aider", "https://aider.chat"),
        Launcher { resumes: Some(ToolId::Cursor), resume: f1(|id| extra::resume(ToolId::Cursor, id).unwrap_or_default()), start: f1(|p| format!("cursor-agent \"{p}\"")), ..base("cursor-agent", "Cursor CLI", "cursor-agent", "https://cursor.com/cli") },
        base("crush", "Crush", "crush", "https://github.com/charmbracelet/crush"),
        // Cognition's terminal agent (the SWE models). It can be started and takes a first prompt after
        // `--`; its history is a database whose layout is not documented, so it is not read.
        Launcher { start: f1(|p| format!("devin -- \"{p}\"")), ..base("devin", "Devin CLI", "devin", "https://docs.devin.ai/cli") },
        // Baidu's terminal agent (the ERNIE models). Resuming is only offered inside it, and where it
        // keeps conversations is not documented, so it is started plain and not read.
        base("comatecli", "Comate CLI", "comatecli", "https://comate.baidu.com/zh/download"),
        Launcher { resumes: Some(ToolId::Goose), resume: f1(|id| extra::resume(ToolId::Goose, id).unwrap_or_default()), ..base("goose", "Goose", "goose", "https://block.github.io/goose") },
        Launcher { resumes: Some(ToolId::MiniMax), resume: f1(|id| extra::resume(ToolId::MiniMax, id).unwrap_or_default()), ..base("minimax", "MiniMax Code", "mcode", "https://agent.minimax.io") },
        Launcher { resumes: Some(ToolId::Mimo), resume: f1(|id| extra::resume(ToolId::Mimo, id).unwrap_or_default()), ..base("mimo", "MiMo Code", "mimo", "https://mimo.xiaomi.com/mimocode") },
        Launcher { resumes: Some(ToolId::Muse), resume: f1(|id| extra::resume(ToolId::Muse, id).unwrap_or_default()), ..base("muse", "Muse Code", "muse", "https://dev.meta.ai") },
        Launcher { resumes: Some(ToolId::OpenClaw), resume: f1(|id| extra::resume(ToolId::OpenClaw, id).unwrap_or_default()), ..base("openclaw", "OpenClaw", "openclaw", "https://github.com/openclaw/openclaw") },
        Launcher { resumes: Some(ToolId::Hermes), resume: f1(|id| extra::resume(ToolId::Hermes, id).unwrap_or_default()), ..base("hermes", "Hermes Agent", "hermes", "https://hermes-agent.nousresearch.com") },
        Launcher { resumes: Some(ToolId::Grok), resume: f1(|id| extra::resume(ToolId::Grok, id).unwrap_or_default()), ..base("grok", "Grok Build", "grok", "https://x.ai/cli") },
        Launcher { resumes: Some(ToolId::Amp), resume: f1(|id| extra::resume(ToolId::Amp, id).unwrap_or_default()), ..base("amp", "Amp", "amp", "https://ampcode.com") },
        base("ollama", "Ollama", "ollama", "https://ollama.com"),
        // Desktop apps. They cannot be handed a prompt, so Crewroom copies it for the person to paste.
        app("zcode-app", "ZCode", "ZCode.exe", &["%LOCALAPPDATA%\\Programs\\ZCode\\ZCode.exe", "%ProgramFiles%\\ZCode\\ZCode.exe"], false, Some(ToolId::Zcode), "https://z.ai"),
        app("kimi-app", "Kimi", "Kimi.exe", &["%LOCALAPPDATA%\\Programs\\kimi-desktop\\Kimi.exe", "/Applications/Kimi.app"], false, None, "https://www.kimi.com"),
        app(
            "chatgpt-app",
            "ChatGPT",
            "ChatGPT.exe",
            &["%LOCALAPPDATA%\\Microsoft\\WindowsApps\\chatgpt-desktop.exe", "%LOCALAPPDATA%\\Programs\\ChatGPT\\ChatGPT.exe", "/Applications/ChatGPT.app"],
            false,
            None,
            "https://chatgpt.com/download",
        ),
        app(
            "claude-app",
            "Claude",
            "claude.exe",
            &["%LOCALAPPDATA%\\Microsoft\\WindowsApps\\claude-desktop.exe", "%LOCALAPPDATA%\\AnthropicClaude\\claude.exe", "/Applications/Claude.app"],
            false,
            None,
            "https://claude.ai/download",
        ),
        app("antigravity-app", "Antigravity (IDE)", "Antigravity.exe", &["%LOCALAPPDATA%\\Programs\\Antigravity\\Antigravity.exe", "/Applications/Antigravity.app"], true, None, "https://antigravity.google"),
        app(
            "vscode-app",
            "VS Code (Copilot)",
            "Code.exe",
            &["%LOCALAPPDATA%\\Programs\\Microsoft VS Code\\Code.exe", "%ProgramFiles%\\Microsoft VS Code\\Code.exe", "/Applications/Visual Studio Code.app"],
            true,
            None,
            "https://code.visualstudio.com",
        ),
        app("cursor-app", "Cursor", "Cursor.exe", &["%LOCALAPPDATA%\\Programs\\cursor\\Cursor.exe", "/Applications/Cursor.app"], true, None, "https://cursor.com"),
        app("windsurf-app", "Windsurf", "Windsurf.exe", &["%LOCALAPPDATA%\\Programs\\Windsurf\\Windsurf.exe", "/Applications/Windsurf.app"], true, None, "https://windsurf.com"),
        app("trae-app", "Trae", "Trae.exe", &["%LOCALAPPDATA%\\Programs\\Trae\\Trae.exe", "/Applications/Trae.app"], true, None, "https://www.trae.ai"),
        app("kiro-app", "Kiro", "Kiro.exe", &["%LOCALAPPDATA%\\Programs\\Kiro\\Kiro.exe", "/Applications/Kiro.app"], true, None, "https://kiro.dev"),
        app(
            "lmstudio-app",
            "LM Studio",
            "LM Studio.exe",
            &["%LOCALAPPDATA%\\Programs\\LM Studio\\LM Studio.exe", "%LOCALAPPDATA%\\Programs\\lm-studio\\LM Studio.exe", "/Applications/LM Studio.app"],
            false,
            None,
            "https://lmstudio.ai",
        ),
    ]
}

/// Every tool Crewroom knows, in the order the UI lists them.
pub static LAUNCHERS: Lazy<Vec<Launcher>> = Lazy::new(build_launchers);

/// The launcher with this id.
pub fn launcher(id: &str) -> Option<&'static Launcher> {
    LAUNCHERS.iter().find(|l| l.id == id)
}

/// Characters that are safe inside a cmd.exe or sh double-quoted argument.
static SAFE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_ .,:;\\/~()'+@=-]*$").unwrap());
static SAFE_ID: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_-]+$").unwrap());
static SAFE_COMMAND: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^[A-Za-z0-9_ .,:;\\/~()'"+@=-]*$"#).unwrap());

/// Whether text may be placed inside a double-quoted terminal argument.
pub fn is_safe_text(s: &str) -> bool {
    SAFE.is_match(s)
}

/// Whether a command line built here has nothing a shell would treat as control characters.
pub fn is_safe_command(s: &str) -> bool {
    SAFE_COMMAND.is_match(s)
}

/// Whether text is a safe session or agent id.
pub fn is_safe_id(s: &str) -> bool {
    SAFE_ID.is_match(s)
}

/// Expands %VAR% and a leading ~ in an install path.
fn expand(p: &str) -> String {
    static VAR: Lazy<Regex> = Lazy::new(|| Regex::new(r"%([^%]+)%").unwrap());
    let s = VAR.replace_all(p, |c: &regex::Captures| std::env::var(&c[1]).unwrap_or_default()).into_owned();
    if s.starts_with("~/") || s.starts_with("~\\") {
        format!("{}{}", home_dir().to_string_lossy(), &s[1..])
    } else {
        s
    }
}

/// symlink_metadata sees Microsoft Store app aliases (zero-byte reparse points in WindowsApps) that `exists` misses.
fn present(p: &str) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// Where a desktop app is installed on this computer, if it is.
pub fn app_path(l: &Launcher) -> Option<PathBuf> {
    for p in l.paths {
        let mac = p.starts_with("/Applications/");
        if mac != cfg!(target_os = "macos") {
            continue;
        }
        let full = expand(p);
        if !full.is_empty() && present(&full) {
            return Some(PathBuf::from(full));
        }
    }
    None
}

/// A helper process that never opens a console window.
fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Runs a command and returns its output when it succeeds in time.
fn capture(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    quiet(&mut c);
    let mut child = c.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().ok()?;
                return if status.success() { Some(String::from_utf8_lossy(&bytes).into_owned()) } else { None };
            }
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
            Err(_) => return None,
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// The first local model Ollama has, so "ollama run" has something to run.
fn ollama_model() -> Option<String> {
    let out = capture("ollama", &["list"], Duration::from_millis(5000))?;
    let line = out.lines().skip(1).find(|x| !x.trim().is_empty())?;
    let model = line.split_whitespace().next()?;
    let flat: String = model.chars().map(|c| if matches!(c, ':' | '.' | '/') { '-' } else { c }).collect();
    SAFE_ID.is_match(&flat).then(|| model.to_string())
}

/// Puts `extra` (and what is already there) in order into a PATH value, without repeats.
pub fn merge_path(current: &str, extra: &[String]) -> String {
    let mut seen = std::collections::HashSet::new();
    current
        .split(':')
        .map(str::to_string)
        .chain(extra.iter().cloned())
        .filter(|p| !p.is_empty() && seen.insert(p.clone()))
        .collect::<Vec<_>>()
        .join(":")
}

/// The PATH a login shell would have, read from the end of its output (shells may print banners).
pub fn path_from_shell_output(out: &str) -> Option<String> {
    let start = out.find("__CREWROOM_PATH__")? + "__CREWROOM_PATH__".len();
    let end = out[start..].find("__CREWROOM_PATH__")? + start;
    let p = out[start..end].trim();
    (!p.is_empty()).then(|| p.to_string())
}

/// A desktop app started from Finder only has `/usr/bin:/bin:...`, so tools such as `claude`, `codex` or
/// `node` that live in the user's own folders are "not installed" to it. This adds what the person's login
/// shell sees, plus the usual install folders. Call it once at start, before other threads run.
#[cfg(unix)]
pub fn fix_path_for_gui() {
    let home = home_dir();
    let h = home.to_string_lossy().into_owned();
    let mut extra: Vec<String> = vec![];
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    let mut c = Command::new(&shell);
    c.args(["-ilc", "printf '__CREWROOM_PATH__%s__CREWROOM_PATH__' \"$PATH\""]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Ok(mut child) = c.spawn() {
        let mut out = child.stdout.take();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(o) = out.as_mut() {
                let _ = o.read_to_string(&mut s);
            }
            let _ = tx.send(s);
        });
        match rx.recv_timeout(Duration::from_secs(4)) {
            Ok(text) => {
                let _ = child.wait();
                if let Some(p) = path_from_shell_output(&text) {
                    extra.extend(p.split(':').map(str::to_string));
                }
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    for d in ["/opt/homebrew/bin", "/usr/local/bin", ".local/bin", ".claude/local", ".cargo/bin", ".bun/bin", ".npm-global/bin", ".volta/bin"] {
        extra.push(if d.starts_with('/') { d.to_string() } else { format!("{h}/{d}") });
    }
    let merged = merge_path(&std::env::var("PATH").unwrap_or_default(), &extra);
    std::env::set_var("PATH", merged);
}

#[cfg(not(unix))]
pub fn fix_path_for_gui() {}

static FOUND: Lazy<Mutex<HashMap<String, bool>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// Whether a command is on PATH. Cached for the life of the process.
pub fn is_installed(command: &str) -> bool {
    if let Some(v) = FOUND.lock().unwrap().get(command) {
        return *v;
    }
    let finder = if cfg!(windows) { "where" } else { "which" };
    let mut c = Command::new(finder);
    c.arg(command).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    quiet(&mut c);
    let ok = c.status().map(|s| s.success()).unwrap_or(false);
    FOUND.lock().unwrap().insert(command.to_string(), ok);
    ok
}

/// Cursor renamed its command-line tool from `cursor-agent` to `agent` (its documentation only
/// names the new one). True when this computer has only the new name. `agent` is a common word, so
/// the program is asked to say it is Cursor's before it is taken for it.
fn cursor_is_agent() -> bool {
    static ANSWER: Lazy<bool> = Lazy::new(|| {
        !is_installed("cursor-agent") && is_installed("agent") && capture("agent", &["--help"], Duration::from_millis(5000)).map_or(false, |out| out.to_lowercase().contains("cursor"))
    });
    *ANSWER
}

/// A Cursor command line as this computer's Cursor takes it.
fn cursor_line(line: String) -> String {
    match line.strip_prefix("cursor-agent") {
        Some(rest) if cursor_is_agent() => format!("agent{rest}"),
        _ => line,
    }
}

/// The launchers that are on this computer.
pub fn installed_launchers() -> Vec<Launcher> {
    LAUNCHERS
        .iter()
        .filter(|l| {
            if l.kind == LauncherKind::App {
                app_path(l).is_some()
            } else if l.id == "ollama" {
                is_installed("ollama") && ollama_model().is_some()
            } else if l.id == "cursor-agent" {
                is_installed(l.command) || cursor_is_agent()
            } else {
                is_installed(l.command)
            }
        })
        .cloned()
        .map(|l| if l.id == "cursor-agent" && cursor_is_agent() { Launcher { command: "agent", start: f1(|p| format!("agent \"{p}\"")), ..l } } else { l })
        .collect()
}

/// Opens a desktop app, in the project folder when it is an editor.
pub fn open_app(l: &Launcher, cwd: Option<&Path>) -> Result<()> {
    let exe = app_path(l).ok_or_else(|| anyhow!("not-installed:{}", l.label))?;
    let folder: Vec<PathBuf> = match cwd {
        Some(c) if l.opens_folder && c.exists() => vec![c.to_path_buf()],
        _ => vec![],
    };
    if cfg!(target_os = "macos") {
        Command::new("open").arg("-a").arg(&exe).args(&folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    } else {
        let mut c = Command::new(&exe);
        c.args(&folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        c.spawn()?;
    }
    Ok(())
}

/// Desktop apps from the same family as a history tool, for people who only have the app.
fn app_of_tool(t: ToolId) -> Option<&'static str> {
    match t {
        ToolId::ClaudeCode => Some("claude-app"),
        ToolId::Codex => Some("chatgpt-app"),
        ToolId::Kimi => Some("kimi-app"),
        ToolId::Antigravity => Some("antigravity-app"),
        ToolId::Zcode => None,
        ToolId::GeminiCli | ToolId::Qwen | ToolId::Cline | ToolId::Roo | ToolId::Copilot | ToolId::Cursor | ToolId::OpenCode | ToolId::Goose | ToolId::Amp | ToolId::MiniMax | ToolId::Mimo | ToolId::Muse | ToolId::Windsurf | ToolId::OpenClaw | ToolId::Hermes | ToolId::Grok => None,
    }
}

/// The tool an agent should work in by default: the one most of its conversations used, among the
/// tools on this computer. Terminal tools come before desktop apps of the same family.
pub fn suggested_launcher(session_tools: &[ToolId], installed: &[Launcher]) -> Option<String> {
    let mut count: Vec<(ToolId, usize)> = vec![];
    for t in session_tools {
        match count.iter_mut().find(|(x, _)| x == t) {
            Some((_, n)) => *n += 1,
            None => count.push((*t, 1)),
        }
    }
    count.sort_by(|a, b| b.1.cmp(&a.1));
    for (tool, _) in &count {
        let fits: Vec<&Launcher> = installed.iter().filter(|l| l.resumes == Some(*tool) || Some(l.id) == app_of_tool(*tool)).collect();
        if let Some(pick) = fits.iter().find(|l| l.kind != LauncherKind::App).or(fits.first()) {
            return Some(pick.id.to_string());
        }
    }
    installed.iter().find(|l| l.kind != LauncherKind::App).or(installed.first()).map(|l| l.id.to_string())
}

pub fn resume_command(tool: ToolId, session_id: &str) -> Option<String> {
    if !SAFE_ID.is_match(session_id) {
        return None;
    }
    LAUNCHERS.iter().find(|l| l.resumes == Some(tool))?.resume.map(|f| f(session_id)).filter(|c| !c.is_empty()).map(cursor_line)
}

/// Resumes a session with a message already sent to it, when the tool can take one on the command
/// line and the message is safe to pass to a shell. Otherwise None.
pub fn resume_with_prompt(tool: ToolId, session_id: &str, prompt: &str) -> Option<String> {
    if !SAFE_ID.is_match(session_id) || !SAFE.is_match(prompt) {
        return None;
    }
    LAUNCHERS.iter().find(|l| l.resumes == Some(tool))?.resume_with.map(|f| f(session_id, prompt))
}

fn paths_are_safe(a: &AgentRun) -> bool {
    [&a.plugin_dir, &a.file, &a.brief, &a.agy_dir].iter().all(|p| SAFE.is_match(p) && !p.contains('\''))
}

/// Starts a tool as one of Crewroom's agents. Errors when the tool has no agents of its own.
pub fn agent_start_command(launcher_id: &str, a: &AgentRun) -> Result<String> {
    let l = launcher(launcher_id);
    let Some(start) = l.and_then(|l| l.agent_start) else {
        return Err(anyhow!("no-agents:{}", l.map(|l| l.label).unwrap_or(launcher_id)));
    };
    if !paths_are_safe(a) {
        return Err(anyhow!("The agent's files are in a folder Crewroom cannot pass to a terminal safely."));
    }
    if !SAFE_ID.is_match(&a.id) {
        return Err(anyhow!("This agent's id cannot be passed to a terminal safely."));
    }
    Ok(start(a))
}

/// Starts a tool as one of Crewroom's agents with `prompt` as its first message, in place of the
/// usual hello. Errors when the tool cannot be handed a first message as an agent.
pub fn agent_start_with(launcher_id: &str, a: &AgentRun, prompt: &str) -> Result<String> {
    let line = agent_start_command(launcher_id, a)?;
    let hello = format!("\"{HELLO}\"");
    if !SAFE.is_match(prompt) || !line.ends_with(&hello) {
        return Err(anyhow!("no-prompt:{}", launcher(launcher_id).map(|l| l.label).unwrap_or(launcher_id)));
    }
    Ok(format!("{}\"{prompt}\"", &line[..line.len() - hello.len()]))
}

/// A command that resumes a conversation as an agent, and whether the first message went with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentResume {
    pub command: String,
    pub sent: bool,
}

/// Resumes a conversation as one of Crewroom's agents, with `prompt` as its first message where the
/// tool takes one (`sent`). None when the tool cannot resume as an agent.
pub fn agent_resume_command(tool: ToolId, session_id: &str, a: &AgentRun, prompt: Option<&str>) -> Option<AgentResume> {
    let l = LAUNCHERS.iter().find(|x| x.resumes == Some(tool) && x.agent_resume.is_some())?;
    if !SAFE_ID.is_match(session_id) || !SAFE_ID.is_match(&a.id) || !paths_are_safe(a) {
        return None;
    }
    let p = prompt.filter(|p| !p.is_empty() && SAFE.is_match(p));
    let command = (l.agent_resume?)(session_id, a, p);
    let sent = p.map_or(false, |p| command.ends_with(&format!("\"{p}\"")));
    Some(AgentResume { command, sent })
}

/// The environment a terminal opened for the person gets: Crewroom's own, without the markers an AI
/// tool sets for programs it runs. Started from inside Claude Code, Crewroom would otherwise hand them
/// on, and the Claude Code in the new terminal would take itself for a child session and not save
/// the conversation.
pub fn clean_env(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    static MARKERS: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^(CLAUDECODE|CLAUDE_CODE_.*|CLAUDE_PID|CLAUDE_EFFORT)$").unwrap());
    env.iter().filter(|(k, _)| !MARKERS.is_match(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// `clean_env` of this process's own environment.
pub fn process_clean_env() -> BTreeMap<String, String> {
    clean_env(&std::env::vars().collect())
}

/// Windows Terminal's launcher, when it is installed (it comes with Windows 11, and from the Store).
#[cfg(windows)]
fn windows_terminal() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Microsoft").join("WindowsApps").join("wt.exe");
    // An app alias: a link that metadata cannot follow, so only the link itself is checked.
    fs::symlink_metadata(&p).is_ok().then_some(p)
}

/// Opens a new terminal window in `cwd` running `command_line`: Windows Terminal on Windows when it is
/// installed, else the console; Terminal on macOS.
pub fn open_terminal(command_line: &str, cwd: Option<&Path>, keep_open: bool) -> Result<()> {
    let dir: PathBuf = match cwd {
        Some(c) if c.exists() => c.to_path_buf(),
        _ => home_dir(),
    };
    let dir_s = dir.to_string_lossy().into_owned();
    if !SAFE.is_match(&dir_s) {
        return Err(anyhow!("The project folder has characters Crewroom cannot pass to a terminal safely."));
    }
    if !SAFE_COMMAND.is_match(command_line) {
        return Err(anyhow!("Refusing to run a command with shell control characters."));
    }
    let env = process_clean_env();
    #[cfg(windows)]
    {
        let shell = format!("cmd.exe {} {command_line}", if keep_open { "/k" } else { "/c" });
        // Windows Terminal when it is installed: a window of its own. It reads ";" as the start of its
        // next command, so text with one goes to the plain console instead.
        if let Some(wt) = windows_terminal().filter(|_| !dir_s.contains(';') && !command_line.contains(';')) {
            // A trailing backslash would escape the closing quote.
            let d = if dir_s.ends_with('\\') { format!("{dir_s}.") } else { dir_s.clone() };
            let mut c = Command::new(wt);
            c.raw_arg(format!("-w new -d \"{d}\" {shell}"));
            c.env_clear().envs(&env).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
            if c.spawn().is_ok() {
                return Ok(());
            }
        }
        let mut c = Command::new("cmd.exe");
        c.raw_arg("/c").raw_arg(format!("start \"Crewroom\" /D \"{dir_s}\" {shell}"));
        c.env_clear().envs(&env).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        c.spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = keep_open;
        let script = format!("tell application \"Terminal\" to do script \"cd '{dir_s}' && {}\"", command_line.replace('"', "\\\""));
        Command::new("osascript").arg("-e").arg(script).env_clear().envs(&env).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = keep_open;
        Command::new("x-terminal-emulator")
            .arg("-e")
            .arg("sh")
            .arg("-c")
            .arg(format!("cd '{dir_s}' && {command_line}; exec sh"))
            .env_clear()
            .envs(&env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    Ok(())
}

pub fn save_handoff(data_dir: &Path, member_id: &str, h: &HandoffNote) -> Result<PathBuf> {
    let dir = data_dir.join("handoffs");
    fs::create_dir_all(&dir)?;
    let stamp: String = h.created_at.replace([':', '.'], "-").chars().take(19).collect();
    let id: String = member_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    let file = dir.join(format!("{stamp}-{id}.md"));
    let header = format!("<!-- Crewroom handoff | from {} session {} | {} -->\n# {}\n\n", h.from_tool, h.session_id, h.created_at, h.title);
    fs::write(&file, format!("{header}{}\n", h.note))?;
    Ok(file)
}

/// The short prompt that starts a tool as a crew member.
pub fn profile_prompt(profile_path: &str) -> String {
    format!("Read {profile_path}: it describes who you are on this project and the rules to follow. Then say hello in one line and wait for my first task.")
}

/// What `start_work` hands back for tools that cannot take a prompt: the text to paste as the first message.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedWork {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paste: Option<String>,
}

/// Opens a tool in the project folder to start new work for a member: with their brief when they
/// are an agent, or plain otherwise. Tools that cannot take a prompt (desktop apps, some CLIs)
/// get `paste` back: the text for the person to paste as their first message.
pub fn start_work(launcher_id: &str, cwd: Option<&Path>, profile_path: Option<&str>, brief: Option<&str>) -> Result<StartedWork> {
    let l = launcher(launcher_id).ok_or_else(|| anyhow!("Unknown tool: {launcher_id}"))?;
    if let Some(p) = profile_path.filter(|p| !p.is_empty()) {
        if l.kind != LauncherKind::App && l.start.is_some() && !SAFE.is_match(p) {
            return Err(anyhow!("The brief's path has characters Crewroom cannot pass to a terminal safely."));
        }
    }
    let plan = start_plan(l, profile_path, brief);
    let paste = match &plan {
        StartPlan::Terminal { paste, .. } | StartPlan::App { paste, .. } | StartPlan::Ollama { paste } => paste.clone(),
    };
    match plan {
        StartPlan::App { launcher, .. } => open_app(&launcher, cwd)?,
        StartPlan::Terminal { command, .. } => open_terminal(&command, cwd, true)?,
        StartPlan::Ollama { .. } => {
            let model = ollama_model().ok_or_else(|| anyhow!("not-installed:Ollama"))?;
            open_terminal(&format!("ollama run {model}"), cwd, true)?;
        }
    }
    Ok(StartedWork { paste })
}

/// The short prompt that points the next tool at the note.
pub fn handoff_prompt(note_path: &str) -> String {
    format!("Read the handoff note at {note_path} and continue the work it describes. Start with the first next step.")
}

pub fn start_with_handoff(launcher_id: &str, note_path: &str, cwd: Option<&Path>) -> Result<()> {
    let l = launcher(launcher_id);
    let Some(start) = l.and_then(|l| l.start) else {
        return Err(anyhow!("{} cannot be started with a note from Crewroom.", l.map(|l| l.label).unwrap_or(launcher_id)));
    };
    if !SAFE.is_match(note_path) {
        return Err(anyhow!("The note path has characters Crewroom cannot pass to a terminal safely."));
    }
    open_terminal(&start(&handoff_prompt(note_path)), cwd, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_paths_without_repeats_and_reads_the_shells_answer() {
        assert_eq!(merge_path("/usr/bin:/bin", &["/opt/x".into(), "/usr/bin".into(), "".into()]), "/usr/bin:/bin:/opt/x");
        assert_eq!(path_from_shell_output("Last login...
__CREWROOM_PATH__/a:/b__CREWROOM_PATH__"), Some("/a:/b".to_string()));
        assert_eq!(path_from_shell_output("no markers"), None);
    }

    #[test]
    fn an_agent_can_start_on_a_task_instead_of_the_hello() {
        let a = AgentRun { id: "kerem".into(), plugin_dir: "C:/p".into(), file: "C:/p/kerem.md".into(), brief: "C:/p/kerem.txt".into(), agy_dir: "C:/a".into(), installed: Some(true) };
        let task = "Your manager Ada gave you a task. Read it in C:/d/jobs/j1.md and do it.";
        assert_eq!(agent_start_with("claude", &a, task).unwrap(), format!("claude --agent kerem \"{task}\""));
        assert_eq!(agent_start_with("agy", &a, task).unwrap(), format!("agy --agent kerem -i \"{task}\""));
        assert!(agent_start_with("codex", &a, task).unwrap().ends_with(&format!("\"{task}\"")));
        assert!(!agent_start_with("codex", &a, task).unwrap().contains(HELLO));
        assert_eq!(agent_start_with("kimi", &a, task).unwrap_err().to_string(), "no-prompt:Kimi Code");
        assert!(agent_start_with("claude", &a, "say \"hi\"").is_err());
    }

    #[test]
    fn builds_resume_commands_only_for_safe_ids() {
        assert_eq!(resume_command(ToolId::ClaudeCode, "abc-123").as_deref(), Some("claude --resume abc-123"));
        assert_eq!(resume_command(ToolId::Codex, "abc").as_deref(), Some("codex resume abc"));
        assert_eq!(resume_command(ToolId::Codex, "a&b"), None);
        assert_eq!(resume_command(ToolId::Kimi, "k1").as_deref(), Some("kimi -S k1"));
        assert_eq!(resume_command(ToolId::Antigravity, "c1").as_deref(), Some("agy --conversation c1"));
    }

    #[test]
    fn resumes_with_a_first_message_only_where_the_tool_takes_one_and_only_safe_text() {
        let p = "Re-read C:/Users/me/.crewroom/agents/mindy.md: your rules changed.";
        assert_eq!(resume_with_prompt(ToolId::ClaudeCode, "abc-123", p), Some(format!("claude --resume abc-123 \"{p}\"")));
        assert_eq!(resume_with_prompt(ToolId::Codex, "abc", p), Some(format!("codex resume abc \"{p}\"")));
        assert_eq!(resume_with_prompt(ToolId::Kimi, "abc", p), None);
        assert_eq!(resume_with_prompt(ToolId::ClaudeCode, "abc", "say \"hi\" & del"), None);
        assert!(handoff_prompt("C:\\x\\note.md").contains("C:\\x\\note.md"));
    }

    #[test]
    fn terminals_do_not_inherit_an_ai_tools_session_markers() {
        let env: BTreeMap<String, String> = [("PATH", "x"), ("CLAUDECODE", "1"), ("CLAUDE_CODE_CHILD_SESSION", "1"), ("CLAUDE_CODE_SESSION_ID", "s"), ("CLAUDE_PID", "9"), ("CLAUDE_CONFIG_DIR", "c")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let want: BTreeMap<String, String> = [("PATH", "x"), ("CLAUDE_CONFIG_DIR", "c")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(clean_env(&env), want);
    }

    #[test]
    fn knows_every_tool_and_what_resumes() {
        assert_eq!(LAUNCHERS.len(), 33);
        assert_eq!(LAUNCHERS.iter().find(|l| l.id == "zcode-app").unwrap().resumes, Some(ToolId::Zcode));
        assert_eq!(launcher("agy").unwrap().label, "Antigravity");
        assert!(launcher("nope").is_none());
        let v = serde_json::to_value(launcher("vscode-app").unwrap()).unwrap();
        assert_eq!(v["kind"], "app");
        assert_eq!(v["opensFolder"], true);
        assert!(v.get("start").is_none());
    }

    #[test]
    fn suggests_the_tool_most_conversations_used() {
        let installed: Vec<Launcher> = LAUNCHERS.iter().filter(|l| ["claude", "codex", "claude-app", "chatgpt-app"].contains(&l.id)).cloned().collect();
        assert_eq!(suggested_launcher(&[ToolId::Codex, ToolId::Codex, ToolId::ClaudeCode], &installed).as_deref(), Some("codex"));
        // Terminal tools come before desktop apps of the same family.
        let only_apps: Vec<Launcher> = LAUNCHERS.iter().filter(|l| l.id == "claude-app").cloned().collect();
        assert_eq!(suggested_launcher(&[ToolId::ClaudeCode], &only_apps).as_deref(), Some("claude-app"));
        assert_eq!(suggested_launcher(&[], &installed).as_deref(), Some("claude"));
        assert_eq!(suggested_launcher(&[ToolId::Kimi], &[]), None);
    }

    #[test]
    fn saves_a_handoff_note_under_handoffs() {
        let tmp = tempfile::tempdir().unwrap();
        let h = HandoffNote { title: "Fix menus".into(), note: "## Goal\nx".into(), session_id: "s1".into(), from_tool: "claude-code".into(), cwd: None, created_at: "2026-11-09T10:11:12.345Z".into() };
        let f = save_handoff(tmp.path(), "ada/../x", &h).unwrap();
        assert_eq!(f.file_name().unwrap().to_string_lossy(), "2026-11-09T10-11-12-adax.md");
        let text = fs::read_to_string(&f).unwrap();
        assert!(text.starts_with("<!-- Crewroom handoff | from claude-code session s1 | 2026-11-09T10:11:12.345Z -->\n# Fix menus\n\n## Goal\nx\n"));
    }

    #[test]
    fn writes_the_profile_prompt() {
        assert_eq!(profile_prompt("C:/x/mindy.md"), "Read C:/x/mindy.md: it describes who you are on this project and the rules to follow. Then say hello in one line and wait for my first task.");
    }
}
