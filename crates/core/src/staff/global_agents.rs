//! Agents installed into their own AI tool, the way that tool keeps the agents a person writes
//! themselves, so they show up in that tool everywhere: in `/agents`, and for any conversation to
//! call. Only the AI an agent was hired into gets it; the other tools never see it.
//!
//! Crewroom touches only files it wrote (they carry its mark). A file of the person's own with the
//! same name is left alone, and the agent is reported as not installed.
use super::crew::CrewMember;
use super::native::{agent_definition, bound_tool};
use super::profile::profile_markdown;
use crate::model::ToolId;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Where each tool keeps agents for every project, under the home folder.
fn dirs_of(tool: ToolId) -> Option<&'static [&'static str]> {
    match tool {
        ToolId::ClaudeCode => Some(&[".claude", "agents"]),
        ToolId::Codex => Some(&[".codex", "agents"]),
        ToolId::Kimi => Some(&[".kimi-code", "agents"]),
        ToolId::Antigravity => Some(&[".gemini", "config", "agents"]),
        ToolId::Zcode | ToolId::GeminiCli | ToolId::Qwen | ToolId::Cline | ToolId::Roo | ToolId::Copilot | ToolId::Cursor | ToolId::OpenCode | ToolId::Goose | ToolId::Amp | ToolId::MiniMax | ToolId::Mimo | ToolId::Muse | ToolId::Windsurf | ToolId::OpenClaw | ToolId::Hermes | ToolId::Grok => None,
    }
}

/// Tools Crewroom installs agents into.
pub const GLOBAL_AGENT_TOOLS: [ToolId; 4] = [ToolId::ClaudeCode, ToolId::Codex, ToolId::Kimi, ToolId::Antigravity];

/// The file an agent lives in for a tool. Antigravity keeps one folder per agent.
pub fn global_agent_file(tool: ToolId, home: &Path, id: &str) -> Option<PathBuf> {
    let dir = dirs_of(tool)?;
    let mut base = home.to_path_buf();
    for d in dir {
        base.push(d);
    }
    Some(match tool {
        ToolId::Codex => base.join(format!("{id}.toml")),
        ToolId::Antigravity => base.join(id).join("agent.md"),
        _ => base.join(format!("{id}.md")),
    })
}

static MARK: Lazy<Regex> = Lazy::new(|| Regex::new(r"crewroom agent (-?[a-z0-9][a-z0-9-]*)").unwrap());

/// The Crewroom agent a file holds, if Crewroom wrote it.
fn mark_of(text: &str) -> Option<String> {
    MARK.captures(text).map(|c| c[1].to_string())
}

fn read(file: &Path) -> Option<String> {
    fs::read(file).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The agent as a Codex agent file. A JSON string is a valid TOML basic string.
pub fn agent_toml(m: &CrewMember) -> String {
    let description = format!("{}, {}. {}", m.name, m.role, m.summary).split_whitespace().collect::<Vec<_>>().join(" ");
    let json = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let instructions = match m.profile.as_ref() {
        Some(p) => profile_markdown(m, p),
        None => String::new(),
    };
    [
        format!("# crewroom agent {}: kept by Crewroom. Change this agent in Crewroom; edits here are overwritten.", m.agent_name()),
        format!("name = {}", json(m.agent_name())),
        format!("description = {}", json(&description)),
        format!("developer_instructions = {}", json(&instructions)),
        String::new(),
    ]
    .join("\n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GlobalAgentState {
    Installed,
    Taken,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlobalAgent {
    pub tool: ToolId,
    pub file: PathBuf,
    pub state: GlobalAgentState,
}

fn install(home: &Path, m: &CrewMember, tool: ToolId) -> Option<GlobalAgent> {
    let file = global_agent_file(tool, home, m.agent_name())?;
    let had = read(&file);
    if let Some(h) = &had {
        if mark_of(h).as_deref() != Some(m.agent_name()) {
            return Some(GlobalAgent { tool, file, state: GlobalAgentState::Taken });
        }
    }
    let text = if tool == ToolId::Codex { agent_toml(m) } else { agent_definition(m) };
    let write = || -> std::io::Result<()> {
        if had.as_deref() != Some(text.as_str()) {
            if let Some(dir) = file.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(&file, &text)?;
        }
        Ok(())
    };
    let state = if write().is_ok() { GlobalAgentState::Installed } else { GlobalAgentState::Failed };
    Some(GlobalAgent { tool, file, state })
}

/// Installs one agent into the tool it is bound to. None for freelancers and tools without agent folders.
pub fn install_global_agent(home: &Path, m: &CrewMember) -> Option<GlobalAgent> {
    let tool = if m.profile.is_some() { bound_tool(m) } else { None }?;
    install(home, m, tool)
}

fn remove(file: &Path, tool: ToolId) {
    let _ = fs::remove_file(file);
    if tool == ToolId::Antigravity {
        if let Some(dir) = file.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

/// The Crewroom agents a tool's folder holds, by id.
fn installed_in(home: &Path, tool: ToolId) -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    let Some(dir) = dirs_of(tool) else { return out };
    let mut base = home.to_path_buf();
    for d in dir {
        base.push(d);
    }
    if !base.exists() {
        return out;
    }
    let Ok(entries) = fs::read_dir(&base) else { return out };
    let mut names: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for name in names {
        let id = if tool == ToolId::Antigravity {
            name.clone()
        } else {
            name.strip_suffix(".md").or_else(|| name.strip_suffix(".toml")).unwrap_or(&name).to_string()
        };
        let Some(file) = global_agent_file(tool, home, &id) else { continue };
        let expected = if tool == ToolId::Antigravity { "agent.md".to_string() } else { name.clone() };
        if file.file_name().map(|f| f.to_string_lossy().into_owned()) != Some(expected) {
            continue;
        }
        if let Some(text) = read(&file) {
            if mark_of(&text).as_deref() == Some(id.as_str()) {
                out.push((id, file));
            }
        }
    }
    out
}

/// Puts every agent into the tool it is bound to, and takes Crewroom's agents out of everywhere
/// else: other tools, and agents that are no longer agents or no longer in the crew. Returns where
/// each agent ended up.
pub fn sync_global_agents(home: &Path, members: &[CrewMember]) -> BTreeMap<String, GlobalAgent> {
    let mut out = BTreeMap::new();
    let mut want: BTreeMap<String, ToolId> = BTreeMap::new();
    for m in members {
        let tool = if m.profile.is_some() { bound_tool(m) } else { None };
        let Some(tool) = tool else { continue };
        if dirs_of(tool).is_none() {
            continue;
        }
        want.insert(m.agent_name().to_string(), tool);
        if let Some(r) = install(home, m, tool) {
            out.insert(m.id.clone(), r);
        }
    }
    for tool in GLOBAL_AGENT_TOOLS {
        for (id, file) in installed_in(home, tool) {
            if want.get(&id) != Some(&tool) {
                remove(&file, tool);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{agent, member};

    #[test]
    fn goes_only_into_the_ai_the_agent_was_hired_into() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let out = sync_global_agents(home, &[agent("mindy", Some("claude"), &[])]);
        let file = global_agent_file(ToolId::ClaudeCode, home, "mindy").unwrap();
        assert_eq!(out["mindy"], GlobalAgent { tool: ToolId::ClaudeCode, file: file.clone(), state: GlobalAgentState::Installed });
        assert_eq!(file, home.join(".claude").join("agents").join("mindy.md"));
        assert!(fs::read_to_string(&file).unwrap().starts_with("---\nname: mindy\n"));
        for tool in [ToolId::Codex, ToolId::Kimi, ToolId::Antigravity] {
            assert!(!global_agent_file(tool, home, "mindy").unwrap().exists());
        }
    }

    #[test]
    fn writes_each_tools_own_format_and_place() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let codex = install_global_agent(home, &agent("quinn", Some("codex"), &[])).unwrap();
        assert_eq!(codex.file, home.join(".codex").join("agents").join("quinn.toml"));
        let toml = fs::read_to_string(&codex.file).unwrap();
        assert!(toml.contains("name = \"quinn\""));
        assert!(Regex::new(r#"developer_instructions = ".*Never push\..*""#).unwrap().is_match(&toml));
        // No Crewroom marker in the instructions: a Codex helper run is not the agent's own conversation.
        assert!(!toml.contains("You are the Crewroom agent"));
        assert_eq!(install_global_agent(home, &agent("riley", Some("agy"), &[])).unwrap().file, home.join(".gemini").join("config").join("agents").join("riley").join("agent.md"));
        assert_eq!(install_global_agent(home, &agent("kim", Some("kimi"), &[])).unwrap().file, home.join(".kimi-code").join("agents").join("kim.md"));
        assert!(install_global_agent(home, &member("free", &[])).is_none());
    }

    #[test]
    fn an_agent_whose_id_starts_with_a_dash_is_still_crewrooms_own() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let mut m = agent("-r-nler-crew", Some("codex"), &[]);
        sync_global_agents(home, &[m.clone()]);
        m.profile.as_mut().unwrap().rules = vec!["Ask before changing a price.".into()];
        let out = sync_global_agents(home, &[m]);
        assert_eq!(out["-r-nler-crew"].state, GlobalAgentState::Installed);
        let file = global_agent_file(ToolId::Codex, home, "-r-nler-crew").unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("Ask before changing a price."));
        sync_global_agents(home, &[]);
        assert!(!file.exists());
    }

    #[test]
    fn never_overwrites_an_agent_of_the_persons_own_with_the_same_name() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let file = global_agent_file(ToolId::ClaudeCode, home, "reviewer").unwrap();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "---\nname: reviewer\n---\nMine.\n").unwrap();
        let out = sync_global_agents(home, &[agent("reviewer", Some("claude"), &[])]);
        assert_eq!(out["reviewer"].state, GlobalAgentState::Taken);
        assert_eq!(fs::read_to_string(&file).unwrap(), "---\nname: reviewer\n---\nMine.\n");
    }

    #[test]
    fn takes_crewrooms_agents_out_once_they_are_no_longer_agents_and_leaves_everything_else() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let mine = global_agent_file(ToolId::ClaudeCode, home, "reviewer").unwrap();
        fs::create_dir_all(mine.parent().unwrap()).unwrap();
        fs::write(&mine, "---\nname: reviewer\n---\nMine.\n").unwrap();
        sync_global_agents(home, &[agent("mindy", Some("claude"), &[]), agent("riley", Some("agy"), &[]), agent("quinn", Some("codex"), &[])]);
        assert!(global_agent_file(ToolId::Codex, home, "quinn").unwrap().exists());
        sync_global_agents(home, &[member("mindy", &[])]);
        assert!(!global_agent_file(ToolId::ClaudeCode, home, "mindy").unwrap().exists());
        assert!(!global_agent_file(ToolId::Codex, home, "quinn").unwrap().exists());
        assert!(!home.join(".gemini").join("config").join("agents").join("riley").exists());
        assert!(mine.exists());
    }

    #[test]
    fn unchanged_files_are_not_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let m = agent("mindy", Some("claude"), &[]);
        let a = install_global_agent(tmp.path(), &m).unwrap();
        let before = fs::metadata(&a.file).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        install_global_agent(tmp.path(), &m).unwrap();
        assert_eq!(fs::metadata(&a.file).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn a_renamed_agent_moves_to_its_new_name() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let mut m = agent("tara-cv", Some("claude"), &[]);
        sync_global_agents(home, &[m.clone()]);
        let old = global_agent_file(ToolId::ClaudeCode, home, "tara-cv").unwrap();
        assert!(old.exists());
        m.set_agent_name("lena-cv");
        let out = sync_global_agents(home, &[m]);
        let new = global_agent_file(ToolId::ClaudeCode, home, "lena-cv").unwrap();
        assert_eq!(out["tara-cv"].file, new);
        assert!(new.exists() && !old.exists());
        assert!(fs::read_to_string(&new).unwrap().contains("name: lena-cv"));
    }
}
