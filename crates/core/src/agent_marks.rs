//! How the tools record that a conversation was started as one of Crewroom's agents.
use once_cell::sync::Lazy;
use regex::Regex;

/// The marker Codex conversations carry, so Crewroom knows which agent one belongs to.
pub fn codex_instructions(id: &str, brief: &str) -> String {
    format!("You are the Crewroom agent {id}. Before anything else read {brief}: it says who you are, your rules and your character. Follow it for this whole conversation.")
}

// An earlier version made ids such as "-r-nler-crew" from Turkish folder names, hence the optional dash.
static CODEX_MARK: Lazy<Regex> = Lazy::new(|| Regex::new(r"\bYou are the Crewroom agent (-?[a-z0-9][a-z0-9-]*)\.").unwrap());
static CLAUDE_SETTING: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(?:crewroom:)?(-?[a-z0-9][a-z0-9-]*)$").unwrap());
static KIMI_MARK: Lazy<Regex> = Lazy::new(|| Regex::new(r"<!-- crewroom agent (-?[a-z0-9][a-z0-9-]*) -->").unwrap());
static AGY_ROOT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)[\\/]antigravity-agents[\\/](-?[a-z0-9][a-z0-9-]*)[\\/]?$").unwrap());
static AGENT_NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^-?[a-z0-9][a-z0-9-]*$").unwrap());

/// The agent a Codex developer message names, if it is one of Crewroom's.
pub fn codex_agent_of(text: &str) -> Option<String> {
    CODEX_MARK.captures(text).map(|c| c[1].to_string())
}

/// The agent a Claude Code conversation was started as, if it is one of Crewroom's.
/// "crewroom:<id>" from Crewroom's own plugin folder; a bare "<id>" once installed in ~/.claude/agents.
/// A bare name may be any agent of the person's own; it counts only if a crew agent has that id.
pub fn claude_agent_of(setting: Option<&str>) -> Option<String> {
    CLAUDE_SETTING.captures(setting?).map(|c| c[1].to_string())
}

/// A line every agent definition ends with, so tools that keep the definition (Kimi) show whose it is.
pub fn agent_file_mark(id: &str) -> String {
    format!("<!-- crewroom agent {id} -->")
}

/// The agent a Kimi conversation was bound to, from the system prompt Kimi recorded.
pub fn kimi_agent_of(system_prompt: Option<&str>) -> Option<String> {
    KIMI_MARK.captures(system_prompt?).map(|c| c[1].to_string())
}

/// Crewroom's own folder per Antigravity agent; Antigravity lists it among the conversation's folders.
pub const ANTIGRAVITY_AGENTS_DIR: &str = "antigravity-agents";

/// Whether a folder is one of Crewroom's agent folders (not a project).
pub fn is_agent_folder(dir: &str) -> bool {
    AGY_ROOT.is_match(dir)
}

/// The agent an Antigravity conversation runs as: its recorded agent name, lower-cased.
/// Like Claude Code's bare names, it counts only if a crew agent has that id.
pub fn antigravity_agent_of(agent_name: Option<&str>) -> Option<String> {
    let name = agent_name?.to_lowercase();
    AGENT_NAME.is_match(&name).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_round_trip_for_an_id_that_starts_with_a_dash() {
        let id = "-r-nler-crew";
        assert_eq!(codex_agent_of(&codex_instructions(id, "x.md")).as_deref(), Some(id));
        assert_eq!(claude_agent_of(Some(id)).as_deref(), Some(id));
        assert_eq!(kimi_agent_of(Some(&agent_file_mark(id))).as_deref(), Some(id));
        assert_eq!(antigravity_agent_of(Some(id)).as_deref(), Some(id));
        assert!(is_agent_folder(r"C:\x\antigravity-agents\-r-nler-crew"));
    }

    #[test]
    fn marks_round_trip() {
        assert_eq!(codex_agent_of(&codex_instructions("ada", "x.md")).as_deref(), Some("ada"));
        assert_eq!(claude_agent_of(Some("crewroom:ada")).as_deref(), Some("ada"));
        assert_eq!(claude_agent_of(Some("Not Valid")), None);
        assert_eq!(kimi_agent_of(Some(&format!("hi\n{}", agent_file_mark("bo")))).as_deref(), Some("bo"));
        assert!(is_agent_folder(r"C:\x\antigravity-agents\ada"));
    }
}
