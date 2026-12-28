use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Tools Crewroom can read today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ToolId {
    #[serde(rename = "claude-code")]
    ClaudeCode,
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "antigravity")]
    Antigravity,
    #[serde(rename = "kimi")]
    Kimi,
    #[serde(rename = "zcode")]
    Zcode,
    #[serde(rename = "gemini-cli")]
    GeminiCli,
    #[serde(rename = "qwen")]
    Qwen,
    #[serde(rename = "cline")]
    Cline,
    #[serde(rename = "roo")]
    Roo,
    #[serde(rename = "copilot")]
    Copilot,
    #[serde(rename = "cursor")]
    Cursor,
    #[serde(rename = "opencode")]
    OpenCode,
    #[serde(rename = "goose")]
    Goose,
    #[serde(rename = "amp")]
    Amp,
    #[serde(rename = "minimax")]
    MiniMax,
    #[serde(rename = "mimo")]
    Mimo,
    #[serde(rename = "muse")]
    Muse,
    #[serde(rename = "windsurf")]
    Windsurf,
    #[serde(rename = "openclaw")]
    OpenClaw,
    #[serde(rename = "hermes")]
    Hermes,
    #[serde(rename = "grok")]
    Grok,
}

impl ToolId {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolId::ClaudeCode => "claude-code",
            ToolId::Codex => "codex",
            ToolId::Antigravity => "antigravity",
            ToolId::Kimi => "kimi",
            ToolId::Zcode => "zcode",
            ToolId::GeminiCli => "gemini-cli",
            ToolId::Qwen => "qwen",
            ToolId::Cline => "cline",
            ToolId::Roo => "roo",
            ToolId::Copilot => "copilot",
            ToolId::Cursor => "cursor",
            ToolId::OpenCode => "opencode",
            ToolId::Goose => "goose",
            ToolId::Amp => "amp",
            ToolId::MiniMax => "minimax",
            ToolId::Mimo => "mimo",
            ToolId::Muse => "muse",
            ToolId::Windsurf => "windsurf",
            ToolId::OpenClaw => "openclaw",
            ToolId::Hermes => "hermes",
            ToolId::Grok => "grok",
        }
    }
}

/// main: a session a person talks to. subagent: spawned by another session.
/// reviewer: automatic approval check, never crew. internal: a call Crewroom made itself, never crew.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    Main,
    Subagent,
    Reviewer,
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Turn {
    Running,
    Done,
}

/// The tool's usage limit was hit and nothing has succeeded since.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limit {
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// One conversation with one tool, normalised across tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub tool: ToolId,
    pub kind: SessionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// Where it was started, as the tool reports it (claude-vscode, claude-desktop, cli, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub workspace_roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The person named it themselves (in the tool, or in Crewroom): it is never renamed for them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    /// Messages a person actually typed.
    pub user_messages: u32,
    pub assistant_messages: u32,
    pub models: BTreeMap<String, u32>,
    pub tool_calls: BTreeMap<String, u32>,
    /// First few prompts, redacted and shortened.
    pub prompts: Vec<String>,
    /// Latest few prompts, redacted and shortened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recent_prompts: Option<Vec<String>>,
    pub source_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<Turn>,
    /// End of the assistant's last answer. Not redacted; never shown or sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reply_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<Limit>,
    /// When the history file last changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_version: Option<String>,
    /// The Crewroom agent the tool says this conversation was started as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Tokens the tool recorded for this conversation (what was sent and written; cached re-reads are not counted).
    /// None when the tool keeps no such record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

/// A session that a running tool process says is open right now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSession {
    pub tool: ToolId,
    pub session_id: String,
    pub pid: u32,
    pub process_alive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_version: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub sessions: Vec<Session>,
    pub live: Vec<LiveSession>,
    pub warnings: Vec<String>,
    /// Every file the scan opened, so people can check what Crewroom read.
    pub files_opened: Vec<String>,
}
