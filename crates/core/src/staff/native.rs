//! Agents as the tools' own agents. A hired agent is bound to one AI tool and runs there as a real
//! agent of that tool, not as an ordinary chat told to read a file:
//! - Claude Code: a Claude Code agent, loaded from Crewroom's own plugin folder for that session
//!   (`--plugin-dir ... --agent crewroom:<id>`). The conversation records it as `agentSetting`.
//! - Codex: Codex has no agent files; the agent goes in as developer instructions
//!   (`-c developer_instructions=...`), recorded in the conversation as a developer message.
//! - Kimi Code: a Kimi agent file (`--agent-file`); Kimi records it as the conversation's profile.
//! - Antigravity (agy): an Antigravity agent in Crewroom's own folder, attached for that session
//!   (`--add-dir ... --agent <id>`); Antigravity records the agent name and the folder.
//!
//! The agent is also installed in its own tool's agents folder (see global_agents.rs), so it shows up
//! there everywhere; when it is, the tool is started with the agent's name alone.
use super::crew::{ref_key, session_key, Crew, CrewMember, MemberProfile, PlacedBy};
use super::manage::move_session;
use super::profile::profile_markdown;
use super::project_rules::norm_path;
use crate::agent_marks::{agent_file_mark, ANTIGRAVITY_AGENTS_DIR};
use crate::launch::AgentRun;
use crate::model::{Session, SessionKind, ToolId};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

pub use crate::agent_marks::{antigravity_agent_of, claude_agent_of, codex_agent_of, codex_instructions, kimi_agent_of};

/// Launchers that can run a Crewroom agent as their own agent, and where their conversations are read from.
pub const AGENT_TOOLS: [(&str, ToolId); 4] = [("claude", ToolId::ClaudeCode), ("codex", ToolId::Codex), ("kimi", ToolId::Kimi), ("agy", ToolId::Antigravity)];

/// The history tool of a launcher that can run agents (`AGENT_TOOLS[id]`).
pub fn agent_tool(launcher_id: &str) -> Option<ToolId> {
    AGENT_TOOLS.iter().find(|(id, _)| *id == launcher_id).map(|(_, t)| *t)
}

/// The tool an agent is bound to, as a history tool. None for freelancers and older agents on other tools.
pub fn bound_tool(m: &CrewMember) -> Option<ToolId> {
    m.profile.as_ref().and_then(|p| p.tool.as_deref()).filter(|t| !t.is_empty()).and_then(agent_tool)
}

/// Whether a conversation in `tool` may join this member. Agents only take their own tool's conversations.
pub fn accepts_tool(m: &CrewMember, tool: ToolId) -> bool {
    match bound_tool(m) {
        None => true,
        Some(own) => own == tool,
    }
}

fn empty_profile() -> MemberProfile {
    MemberProfile { rules: vec![], notes: String::new(), approved_at: String::new(), tool: None, persona: None, folders: None, changed_at: None, extra: Default::default() }
}

/// The agent as a Markdown agent file, the format Claude Code, Kimi Code and Antigravity read.
/// A member without a profile is written with an empty one.
pub fn agent_definition(m: &CrewMember) -> String {
    let empty;
    let profile = match m.profile.as_ref() {
        Some(p) => p,
        None => {
            empty = empty_profile();
            &empty
        }
    };
    let body = profile_markdown(m, profile);
    let description = format!("{}, {}. {}", m.name, m.role, m.summary).split_whitespace().collect::<Vec<_>>().join(" ");
    let description = serde_json::to_string(&description).unwrap_or_else(|_| "\"\"".into());
    let name = m.agent_name();
    format!("---\nname: {}\ndescription: {}\n---\n\n{}\n{}\n", name, description, body, agent_file_mark(name))
}

/// Writes the member's brief and agent definition; returns what the tools are given.
pub fn save_agent_files(data_dir: &Path, m: &CrewMember) -> Result<Option<AgentRun>> {
    let Some(profile) = m.profile.as_ref() else { return Ok(None) };
    let body = profile_markdown(m, profile);
    let brief_dir = data_dir.join("agents");
    fs::create_dir_all(&brief_dir)?;
    let brief = brief_dir.join(format!("{}.md", m.id));
    fs::write(&brief, body)?;

    let plugin_dir = data_dir.join("claude-plugin");
    fs::create_dir_all(plugin_dir.join(".claude-plugin"))?;
    fs::create_dir_all(plugin_dir.join("agents"))?;
    // Two-space indented JSON, the layout the agent files have always used.
    fs::write(
        plugin_dir.join(".claude-plugin").join("plugin.json"),
        "{\n  \"name\": \"crewroom\",\n  \"version\": \"1.0.0\",\n  \"description\": \"Agents hired in Crewroom.\"\n}\n",
    )?;
    let name = m.agent_name();
    let file = plugin_dir.join("agents").join(format!("{name}.md"));
    let definition = agent_definition(m);
    fs::write(&file, &definition)?;
    // Antigravity finds agents in a workspace's .agents/agents folder; Crewroom keeps one folder per agent and attaches it.
    let agy_dir = data_dir.join(ANTIGRAVITY_AGENTS_DIR).join(name);
    fs::create_dir_all(agy_dir.join(".agents").join("agents"))?;
    fs::write(agy_dir.join(".agents").join("agents").join(format!("{name}.md")), &definition)?;
    // Under a name it had before, it is not listed a second time.
    for was in m.agent_names().into_iter().skip(1).filter(|w| *w != name) {
        let old = plugin_dir.join("agents").join(format!("{was}.md"));
        if fs::read_to_string(&old).map_or(false, |t| t.contains(&agent_file_mark(was))) {
            let _ = fs::remove_file(&old);
        }
        let _ = fs::remove_dir_all(data_dir.join(ANTIGRAVITY_AGENTS_DIR).join(was));
    }
    let s = |p: &Path| p.to_string_lossy().into_owned();
    Ok(Some(AgentRun { id: name.to_string(), plugin_dir: s(&plugin_dir), file: s(&file), brief: s(&brief), agy_dir: s(&agy_dir), installed: None }))
}

/// Conversations a tool says were started as one of the crew's agents belong to that agent, from
/// the tool's own records: no time windows, no guessing. Only a person's own move overrides it.
pub fn claim_agent_sessions(crew: &Crew, sessions: &[Session]) -> Crew {
    let agents: Vec<&CrewMember> = crew.members.iter().filter(|m| m.profile.is_some()).collect();
    let agent_by_id = |id: &str| -> Option<&CrewMember> { agents.iter().rev().find(|m| m.goes_by(id)).copied() };
    let hidden: HashSet<String> = crew.unplaced.iter().filter(|u| u.hidden == Some(true)).map(|u| ref_key(&u.session)).collect();
    // key -> (member id, placed by the person)
    let mut at_map: HashMap<String, (String, bool)> = HashMap::new();
    for m in &crew.members {
        for r in &m.sessions {
            at_map.insert(ref_key(r), (m.id.clone(), r.placed_by == Some(PlacedBy::You)));
        }
    }
    let mut next = crew.clone();
    for s in sessions {
        let Some(agent_id) = s.agent.as_deref().filter(|a| !a.is_empty()) else { continue };
        if s.kind != SessionKind::Main {
            continue;
        }
        let Some(m) = agent_by_id(agent_id) else { continue };
        if !accepts_tool(m, s.tool) {
            continue;
        }
        let key = session_key(s);
        let at = at_map.get(&key);
        if hidden.contains(&key) || at.map_or(false, |(member, by_you)| member == &m.id || *by_you) {
            continue;
        }
        next = place(&next, &key, &m.id, PlacedBy::Agent, sessions);
        at_map.insert(key, (m.id.clone(), false));
    }

    // A new conversation, in any tool, opened in a folder the person assigned to a member joins that member.
    for s in sessions {
        let key = session_key(s);
        if s.kind != SessionKind::Main || s.user_messages == 0 || at_map.contains_key(&key) || hidden.contains(&key) {
            continue;
        }
        let Some(dir) = crate::staff::digest::project_dir(s) else { continue };
        let Some(m) = crate::staff::crew::work_folder_owner(&next, dir) else { continue };
        let id = m.id.clone();
        next = place(&next, &key, &id, PlacedBy::Folder, sessions);
        at_map.insert(key, (id, false));
    }

    // A new plain chat in a project folder an agent is written into, in that agent's AI, read the
    // agent's rules there: it works as that agent, so it joins it. Two agents in one folder: left to sorting.
    for s in sessions {
        let key = session_key(s);
        if s.agent.as_deref().map_or(false, |a| !a.is_empty()) || s.kind != SessionKind::Main || s.user_messages == 0 || at_map.contains_key(&key) || hidden.contains(&key) {
            continue;
        }
        let Some(dir) = crate::staff::digest::project_dir(s) else { continue };
        let owners: Vec<&CrewMember> = agents
            .iter()
            .copied()
            .filter(|m| accepts_tool(m, s.tool) && bound_tool(m).is_some() && m.profile.as_ref().and_then(|p| p.folders.as_ref()).map_or(false, |fs| fs.iter().any(|f| norm_path(f) == norm_path(dir))))
            .collect();
        if owners.len() != 1 {
            continue;
        }
        let id = owners[0].id.clone();
        next = place(&next, &key, &id, PlacedBy::Folder, sessions);
        at_map.insert(key, (id, false));
    }
    next
}

fn place(crew: &Crew, key: &str, member_id: &str, by: PlacedBy, sessions: &[Session]) -> Crew {
    let Ok(mut next) = move_session(crew, key, member_id, sessions, None) else { return crew.clone() };
    for m in next.members.iter_mut().filter(|m| m.id == member_id) {
        for r in m.sessions.iter_mut().filter(|r| ref_key(r) == key) {
            r.placed_by = Some(by);
        }
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::{agent_resume_command, agent_start_command};
    use crate::staff::crew::empty_crew;
    use crate::staff::manage::merge_members;
    use crate::staff::placement::quick_place;
    use crate::staff::project_rules::write_project_rules;
    use crate::testutil::{agent, member, sess_in};

    const HELLO: &str = "Introduce yourself in one line and wait for my first task.";

    fn run() -> AgentRun {
        AgentRun {
            id: "mindy".into(),
            plugin_dir: "C:\\Users\\me\\.crewroom\\claude-plugin".into(),
            file: "C:\\Users\\me\\.crewroom\\claude-plugin\\agents\\mindy.md".into(),
            brief: "C:\\Users\\me\\.crewroom\\agents\\mindy.md".into(),
            agy_dir: "C:\\Users\\me\\.crewroom\\antigravity-agents\\mindy".into(),
            installed: None,
        }
    }

    fn s(id: &str, tool: ToolId, cwd: &str) -> Session {
        let mut x = sess_in(id, tool, cwd);
        x.started_at = Some("2026-11-10T10:00:00Z".into());
        x
    }

    #[test]
    fn starts_claude_code_with_plugin_and_agent() {
        let r = run();
        assert_eq!(agent_start_command("claude", &r).unwrap(), format!("claude --plugin-dir \"{}\" --agent crewroom:mindy \"{HELLO}\"", r.plugin_dir));
    }

    #[test]
    fn starts_an_installed_agent_by_name_alone() {
        let i = AgentRun { installed: Some(true), ..run() };
        assert_eq!(agent_start_command("claude", &i).unwrap(), format!("claude --agent mindy \"{HELLO}\""));
        assert_eq!(agent_resume_command(ToolId::ClaudeCode, "s1", &i, None).unwrap().command, "claude --resume s1 --agent mindy");
        assert_eq!(agent_start_command("agy", &i).unwrap(), format!("agy --agent mindy -i \"{HELLO}\""));
        assert_eq!(agent_start_command("kimi", &i).unwrap(), "kimi --agent mindy");
    }

    #[test]
    fn starts_codex_kimi_and_antigravity() {
        let r = run();
        assert!(agent_start_command("codex", &r).unwrap().contains(&format!("codex -c \"developer_instructions='You are the Crewroom agent mindy. Before anything else read {}:", r.brief)));
        assert_eq!(agent_start_command("kimi", &r).unwrap(), format!("kimi --agent-file \"{}\"", r.file));
        assert_eq!(agent_start_command("agy", &r).unwrap(), format!("agy --add-dir \"{}\" --agent mindy -i \"{HELLO}\"", r.agy_dir));
        let res = agent_resume_command(ToolId::Antigravity, "c-1", &r, Some("Re-read it.")).unwrap();
        assert_eq!(res.command, format!("agy --conversation c-1 --add-dir \"{}\" --agent mindy -i \"Re-read it.\"", r.agy_dir));
        assert!(res.sent);
    }

    #[test]
    fn refuses_tools_without_agents_and_unsafe_paths() {
        let r = run();
        assert_eq!(agent_start_command("gemini", &r).unwrap_err().to_string(), "no-agents:Gemini CLI");
        assert_eq!(agent_start_command("claude-app", &r).unwrap_err().to_string(), "no-agents:Claude");
        assert!(agent_start_command("codex", &AgentRun { brief: "C:\\Users\\o'neil\\.crewroom\\agents\\mindy.md".into(), ..r }).is_err());
    }

    #[test]
    fn resumes_as_the_agent_sending_a_message_only_where_the_tool_takes_one() {
        let r = run();
        let p = "Re-read C:\\x\\agents\\mindy.md: your rules changed.";
        let c = agent_resume_command(ToolId::ClaudeCode, "abc-1", &r, Some(p)).unwrap();
        assert_eq!(c.command, format!("claude --resume abc-1 --plugin-dir \"{}\" --agent crewroom:mindy \"{p}\"", r.plugin_dir));
        assert!(c.sent);
        assert!(agent_resume_command(ToolId::Codex, "abc", &r, None).unwrap().command.starts_with("codex resume abc -c \"developer_instructions='You are the Crewroom agent mindy."));
        let k = agent_resume_command(ToolId::Kimi, "abc", &r, Some(p)).unwrap();
        assert_eq!((k.command.as_str(), k.sent), ("kimi -S abc", false));
        assert!(agent_resume_command(ToolId::Zcode, "abc", &r, Some(p)).is_none());
    }

    #[test]
    fn reads_the_tools_own_agent_records() {
        assert_eq!(claude_agent_of(Some("crewroom:mindy")).as_deref(), Some("mindy"));
        assert_eq!(claude_agent_of(Some("mindy")).as_deref(), Some("mindy"));
        assert_eq!(claude_agent_of(Some("Not An Agent")), None);
        assert_eq!(claude_agent_of(None), None);
        let r = run();
        assert_eq!(codex_agent_of(&codex_instructions(&r.id, &r.brief)).as_deref(), Some("mindy"));
        assert_eq!(codex_agent_of("You are a helpful assistant."), None);
        assert_eq!(kimi_agent_of(Some("# You are Mindy\n...\n<!-- crewroom agent mindy -->\n")).as_deref(), Some("mindy"));
        assert_eq!(kimi_agent_of(Some("You are Zelda.")), None);
        assert_eq!(antigravity_agent_of(Some("mindy")).as_deref(), Some("mindy"));
        assert_eq!(antigravity_agent_of(Some("")), None);
    }

    #[test]
    fn files_a_conversation_started_as_the_agent_wherever_it_was_sorted_before() {
        let mut a = s("a", ToolId::ClaudeCode, "D:/x");
        a.agent = Some("mindy".into());
        let b = s("b", ToolId::ClaudeCode, "D:/x");
        let mut crew = empty_crew(None);
        crew.members = vec![agent("mindy", Some("claude"), &[]), member("other", std::slice::from_ref(&a))];
        let out = claim_agent_sessions(&crew, &[a, b]);
        let mindy = out.members.iter().find(|m| m.id == "mindy").unwrap();
        assert_eq!(mindy.sessions.iter().map(|r| (r.id.as_str(), r.placed_by)).collect::<Vec<_>>(), vec![("a", Some(PlacedBy::Agent))]);
        assert!(out.members.iter().find(|m| m.id == "other").unwrap().sessions.is_empty());
    }

    #[test]
    fn ignores_agents_no_crew_agent_is_called_and_hand_moves() {
        let mut a = s("a", ToolId::ClaudeCode, "D:/x");
        a.agent = Some("reviewer".into());
        let mut crew = empty_crew(None);
        crew.members = vec![agent("mindy", Some("claude"), &[])];
        assert_eq!(claim_agent_sessions(&crew, &[a]), crew);

        let mut a = s("a", ToolId::ClaudeCode, "D:/x");
        a.agent = Some("mindy".into());
        let mut other = member("other", &[]);
        let mut r = crate::staff::crew::session_ref(&a);
        r.placed_by = Some(PlacedBy::You);
        other.sessions = vec![r];
        let mut crew = empty_crew(None);
        crew.members = vec![agent("mindy", Some("claude"), &[]), other];
        assert_eq!(claim_agent_sessions(&crew, std::slice::from_ref(&a)), crew);
        let mut placed = empty_crew(None);
        placed.members = vec![agent("mindy", Some("claude"), std::slice::from_ref(&a))];
        assert_eq!(claim_agent_sessions(&placed, std::slice::from_ref(&a)), placed);
    }

    #[test]
    fn plain_chats_in_an_agents_folder_join_it_in_its_ai() {
        let mut m = agent("mindy", Some("claude"), &[]);
        m.profile.as_mut().unwrap().folders = Some(vec!["D:\\P\\Notebook".into()]);
        let mut crew = empty_crew(None);
        crew.members = vec![m];
        let sessions = vec![s("plain", ToolId::ClaudeCode, "d:/p/notebook/"), s("codex", ToolId::Codex, "D:/P/Notebook"), s("elsewhere", ToolId::ClaudeCode, "D:/P/Other")];
        let out = claim_agent_sessions(&crew, &sessions);
        assert_eq!(out.members[0].sessions.iter().map(|r| (r.id.as_str(), r.placed_by)).collect::<Vec<_>>(), vec![("plain", Some(PlacedBy::Folder))]);
    }

    #[test]
    fn conversations_in_an_assigned_folder_join_that_member_in_any_tool() {
        let mut m = member("crew", &[]);
        m.set_work_folders(&["D:\\Crewroom".to_string()]);
        let mut crew = empty_crew(None);
        crew.members = vec![m];
        let sessions = vec![s("a", ToolId::ClaudeCode, "d:/crewroom/"), s("b", ToolId::Codex, "D:/Crewroom/ui"), s("c", ToolId::Copilot, "D:/Crewroom2")];
        let out = claim_agent_sessions(&crew, &sessions);
        assert_eq!(out.members[0].sessions.iter().map(|r| (r.id.as_str(), r.placed_by)).collect::<Vec<_>>(), vec![("a", Some(PlacedBy::Folder)), ("b", Some(PlacedBy::Folder))]);
        assert_eq!(out.members[0].work_folders(), vec!["D:\\Crewroom"]);
    }

    #[test]
    fn the_most_specific_assigned_folder_wins_and_ties_belong_to_nobody() {
        let mut a = member("a", &[]);
        a.set_work_folders(&["D:/P".to_string()]);
        let mut b = member("b", &[]);
        b.set_work_folders(&["D:/P/app".to_string()]);
        let mut c = member("c", &[]);
        c.set_work_folders(&["D:/P/app".to_string()]);
        let mut crew = empty_crew(None);
        crew.members = vec![a, b.clone()];
        assert_eq!(crate::staff::crew::work_folder_owner(&crew, "D:\\P\\app\\src").map(|m| m.id.as_str()), Some("b"));
        assert_eq!(crate::staff::crew::work_folder_owner(&crew, "D:/P/other").map(|m| m.id.as_str()), Some("a"));
        crew.members = vec![b, c];
        assert!(crate::staff::crew::work_folder_owner(&crew, "D:/P/app").is_none());
    }

    #[test]
    fn two_agents_in_one_folder_are_left_to_sorting() {
        let mut a = agent("mindy", Some("claude"), &[]);
        let mut b = agent("bob", Some("claude"), &[]);
        a.profile.as_mut().unwrap().folders = Some(vec!["D:/P/Notebook".into()]);
        b.profile.as_mut().unwrap().folders = Some(vec!["D:/P/Notebook".into()]);
        let mut crew = empty_crew(None);
        crew.members = vec![a, b];
        assert_eq!(claim_agent_sessions(&crew, &[s("plain", ToolId::ClaudeCode, "D:/P/Notebook")]), crew);
    }

    #[test]
    fn knows_the_ai_each_agent_is_bound_to() {
        assert_eq!(bound_tool(&agent("m", Some("claude"), &[])), Some(ToolId::ClaudeCode));
        assert_eq!(bound_tool(&agent("m", Some("codex"), &[])), Some(ToolId::Codex));
        assert_eq!(bound_tool(&member("m", &[])), None);
        assert!(!accepts_tool(&agent("m", Some("claude"), &[]), ToolId::Codex));
        assert!(accepts_tool(&member("m", &[]), ToolId::Codex));
    }

    #[test]
    fn quick_place_does_not_drop_a_codex_chat_onto_a_claude_agent() {
        let old = vec![s("o1", ToolId::ClaudeCode, "D:/P/Notebook"), s("o2", ToolId::ClaudeCode, "D:/P/Notebook")];
        let mut crew = empty_crew(None);
        crew.members = vec![agent("mindy", Some("claude"), &old)];
        let mut all = old.clone();
        all.push(s("new-codex", ToolId::Codex, "D:/P/Notebook"));
        all.push(s("new-claude", ToolId::ClaudeCode, "D:/P/Notebook"));
        let r = quick_place(&crew, &all, None);
        assert_eq!(r.crew.members[0].sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["o1", "o2", "new-claude"]);
    }

    #[test]
    fn merging_respects_the_agents_ai() {
        let mut crew = empty_crew(None);
        crew.members = vec![agent("mindy", Some("claude"), &[]), member("free", &[s("c1", ToolId::Codex, "D:/x")]), member("cl", &[s("k1", ToolId::ClaudeCode, "D:/x")])];
        assert_eq!(merge_members(&crew, "free", "mindy", None).unwrap_err().to_string(), "other-ai:claude");
        assert_eq!(merge_members(&crew, "mindy", "free", None).unwrap_err().to_string(), "merge-agent");
        let merged = merge_members(&crew, "cl", "mindy", None).unwrap();
        assert_eq!(merged.members.iter().find(|m| m.id == "mindy").unwrap().sessions.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["k1"]);
    }

    #[test]
    fn writes_a_claude_plugin_with_the_agent_and_the_plain_brief() {
        let tmp = tempfile::tempdir().unwrap();
        let a = save_agent_files(tmp.path(), &agent("mindy", Some("claude"), &[])).unwrap().unwrap();
        let plugin = fs::read_to_string(Path::new(&a.plugin_dir).join(".claude-plugin").join("plugin.json")).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&plugin).unwrap()["name"], "crewroom");
        let def = fs::read_to_string(&a.file).unwrap();
        assert!(def.starts_with("---\nname: mindy\ndescription: \"Mindy, App developer. Builds Notebook.\"\n---\n"));
        assert!(def.contains("Never push."));
        assert!(fs::read_to_string(&a.brief).unwrap().contains("# You are Mindy"));
        assert!(def.trim_end().ends_with("<!-- crewroom agent mindy -->"));
        assert_eq!(fs::read_to_string(Path::new(&a.agy_dir).join(".agents").join("agents").join("mindy.md")).unwrap(), def);
        assert!(save_agent_files(tmp.path(), &member("free", &[])).unwrap().is_none());
    }

    #[test]
    fn writes_only_the_rule_file_the_agents_own_ai_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("project");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("AGENTS.md"), "# Team notes\n").unwrap();
        write_project_rules(&dir, &agent("mindy", Some("codex"), &[])).unwrap();
        assert!(fs::read_to_string(dir.join("AGENTS.md")).unwrap().contains("Never push."));
        assert!(!dir.join("CLAUDE.md").exists());
        // Hired into Claude Code instead: the block moves to CLAUDE.md, the person's AGENTS.md stays.
        write_project_rules(&dir, &agent("mindy", Some("claude"), &[])).unwrap();
        assert!(fs::read_to_string(dir.join("CLAUDE.md")).unwrap().contains("Never push."));
        assert_eq!(fs::read_to_string(dir.join("AGENTS.md")).unwrap().trim(), "# Team notes");
    }

    #[test]
    fn a_renamed_agent_keeps_its_conversations_and_is_listed_once() {
        let tmp = tempfile::tempdir().unwrap();
        let mut m = agent("tara-cv", Some("claude"), &[]);
        let first = save_agent_files(tmp.path(), &m).unwrap().unwrap();
        assert_eq!(first.id, "tara-cv");
        m.set_agent_name("lena-cv-assistant");
        let a = save_agent_files(tmp.path(), &m).unwrap().unwrap();
        assert_eq!(a.id, "lena-cv-assistant");
        assert!(fs::read_to_string(&a.file).unwrap().starts_with("---\nname: lena-cv-assistant\n"));
        assert!(!Path::new(&first.file).exists(), "the old name is not listed too");
        assert!(Path::new(&a.brief).ends_with("tara-cv.md"), "the brief stays where conversations read it");
        let mut s = crate::testutil::sess("s1", ToolId::ClaudeCode);
        s.agent = Some("tara-cv".into());
        let mut crew = crate::staff::crew::empty_crew(None);
        crew.members = vec![m];
        let next = claim_agent_sessions(&crew, &[s]);
        assert_eq!(next.members[0].sessions.len(), 1, "started under the old name, still its own");
    }
}
