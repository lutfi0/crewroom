use std::path::{Path, PathBuf};

/// The only folders Crewroom reads. Tool config folders and credential files sit outside them.
#[derive(Debug, Clone)]
pub struct ToolPaths {
    pub home: PathBuf,
    pub claude_projects: PathBuf,
    pub claude_live_sessions: PathBuf,
    pub codex_sessions: PathBuf,
    pub codex_archived: PathBuf,
    /// Antigravity summary database; the transcripts themselves are encrypted.
    pub antigravity_db: PathBuf,
    /// The Antigravity command line (agy) keeps its own summary database.
    pub antigravity_cli_db: PathBuf,
    pub kimi_sessions: PathBuf,
    pub kimi_legacy_sessions: PathBuf,
    /// ZCode (Z.ai's GLM desktop agent).
    pub zcode_db: PathBuf,
}

pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub fn tool_paths(home: Option<&Path>) -> ToolPaths {
    let home = home.map(Path::to_path_buf).unwrap_or_else(home_dir);
    ToolPaths {
        claude_projects: home.join(".claude").join("projects"),
        claude_live_sessions: home.join(".claude").join("sessions"),
        codex_sessions: home.join(".codex").join("sessions"),
        codex_archived: home.join(".codex").join("archived_sessions"),
        antigravity_db: home.join(".gemini").join("antigravity").join("conversation_summaries.db"),
        antigravity_cli_db: home.join(".gemini").join("antigravity-cli").join("conversation_summaries.db"),
        kimi_sessions: home.join(".kimi-code").join("sessions"),
        kimi_legacy_sessions: home.join(".kimi").join("sessions"),
        zcode_db: home.join(".zcode").join("cli").join("db").join("db.sqlite"),
        home,
    }
}

pub fn read_roots(p: &ToolPaths) -> Vec<PathBuf> {
    let parent = |x: &Path| x.parent().map(Path::to_path_buf).unwrap_or_else(|| x.to_path_buf());
    let mut roots = vec![
        p.claude_projects.clone(),
        p.claude_live_sessions.clone(),
        p.codex_sessions.clone(),
        p.codex_archived.clone(),
        // The names Codex gives its conversations (id and name only), kept beside the sessions folder.
        parent(&p.codex_sessions).join("session_index.jsonl"),
        parent(&p.antigravity_db),
        parent(&p.antigravity_cli_db),
        p.kimi_sessions.clone(),
        p.kimi_legacy_sessions.clone(),
        parent(&p.zcode_db),
    ];
    roots.extend(crate::readers::extra::all_roots(&p.home));
    // Codex's own thread database and its history (newest version of each), with their -wal files.
    roots.extend(crate::readers::codex::db_roots(&parent(&p.codex_sessions)));
    roots
}
