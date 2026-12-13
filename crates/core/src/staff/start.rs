//! Starting new work for a member, as plain decisions with no side effects: which tool, what gets
//! run, and which new conversation then belongs to the member.
use super::crew::{project_folder, ref_key, session_key, Crew, CrewMember, PlacedBy, SessionRef};
use super::manage::move_session;
use super::native::agent_tool;
use super::placement::pending_sessions;
use crate::launch::{profile_prompt, suggested_launcher, Launcher, LauncherKind, LAUNCHERS};
use crate::model::{Session, ToolId};
use crate::office::parse_ms;
use crate::readers::common::empty_session;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The history tool whose conversations a launcher creates, when Crewroom can read them.
/// Desktop apps from the same family as a history tool count too.
pub fn history_tool_of(launcher_id: &str) -> Option<ToolId> {
    if let Some(t) = LAUNCHERS.iter().find(|l| l.id == launcher_id).and_then(|l| l.resumes) {
        return Some(t);
    }
    match launcher_id {
        "claude-app" => Some(ToolId::ClaudeCode),
        "chatgpt-app" => Some(ToolId::Codex),
        "kimi-app" => Some(ToolId::Kimi),
        "antigravity-app" => Some(ToolId::Antigravity),
        "gemini" => Some(ToolId::GeminiCli),
        "qwen" => Some(ToolId::Qwen),
        "copilot" => Some(ToolId::Copilot),
        "cursor-agent" => Some(ToolId::Cursor),
        "opencode" => Some(ToolId::OpenCode),
        "goose" => Some(ToolId::Goose),
        "amp" => Some(ToolId::Amp),
        "minimax" => Some(ToolId::MiniMax),
        "mimo" => Some(ToolId::Mimo),
        "muse" => Some(ToolId::Muse),
        "openclaw" => Some(ToolId::OpenClaw),
        "hermes" => Some(ToolId::Hermes),
        "grok" => Some(ToolId::Grok),
        _ => None,
    }
}

/// The tool to start a member in: the one the person picked this time, else the agent's own tool.
/// Errors with "no-tool" when there is neither, and "not-installed:<name>" when it is not on this computer.
pub fn launcher_for(member: &CrewMember, requested: Option<&str>, installed: &[String]) -> Result<Launcher> {
    let requested = requested.filter(|r| !r.is_empty());
    let own = member.profile.as_ref().and_then(|p| p.tool.as_deref()).filter(|t| !t.is_empty());
    // An agent works in the AI it was hired for; it is not moved to another one.
    // (Agents from older versions on a tool without agents of its own are not bound.)
    if let (Some(own), Some(req)) = (own, requested) {
        if agent_tool(own).is_some() && req != own {
            return Err(anyhow!("bound"));
        }
    }
    let id = requested.or(own).ok_or_else(|| anyhow!("no-tool"))?;
    let l = LAUNCHERS.iter().find(|x| x.id == id).ok_or_else(|| anyhow!("Unknown tool: {id}"))?;
    if !installed.iter().any(|i| i == l.id) {
        return Err(anyhow!("not-installed:{}", l.label));
    }
    Ok(l.clone())
}

/// The terminal tool a job opens in for someone who has no AI of their own (a freelancer): the one
/// they were last talked to in, among those here that can be handed a task, else the first such one.
pub fn job_tool(member: &CrewMember, installed: &[String]) -> Option<&'static str> {
    let can = |l: &&Launcher| l.kind == LauncherKind::Cli && l.id != "ollama" && l.start.is_some() && installed.iter().any(|i| i == l.id);
    let mut recent: Vec<&SessionRef> = member.sessions.iter().collect();
    recent.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    recent
        .iter()
        .find_map(|s| LAUNCHERS.iter().filter(can).find(|l| history_tool_of(l.id) == Some(s.tool)))
        .or_else(|| LAUNCHERS.iter().find(can))
        .map(|l| l.id)
}

/// What starting a tool means: a terminal command, or an app plus text to paste.
#[derive(Debug, Clone)]
pub enum StartPlan {
    Terminal { command: String, paste: Option<String> },
    App { launcher: Launcher, paste: Option<String> },
    Ollama { paste: Option<String> },
}

impl StartPlan {
    pub fn paste(&self) -> Option<&str> {
        match self {
            StartPlan::Terminal { paste, .. } | StartPlan::App { paste, .. } | StartPlan::Ollama { paste } => paste.as_deref(),
        }
    }
}

pub fn start_plan(l: &Launcher, profile_path: Option<&str>, brief: Option<&str>) -> StartPlan {
    let profile_path = profile_path.filter(|p| !p.is_empty());
    let prompt: Option<String> = match profile_path {
        Some(p) => Some(profile_prompt(p)),
        None => brief.map(str::to_string),
    };
    if l.kind == LauncherKind::App {
        return StartPlan::App { launcher: l.clone(), paste: prompt };
    }
    if let (Some(p), Some(start)) = (profile_path, l.start) {
        return StartPlan::Terminal { command: start(&profile_prompt(p)), paste: None };
    }
    if l.id == "ollama" {
        return StartPlan::Ollama { paste: prompt };
    }
    StartPlan::Terminal { command: l.command.to_string(), paste: if profile_path.is_some() { prompt } else { None } }
}

/// A start Crewroom made, waiting for its new conversation to show up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Launch {
    pub member_id: String,
    pub tool: ToolId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// When the start happened, in ms since the epoch.
    pub at: i64,
}

pub fn launch_record(member_id: &str, launcher_id: &str, cwd: Option<&str>, at: i64) -> Option<Launch> {
    let tool = history_tool_of(launcher_id)?;
    let folder = cwd.filter(|c| !c.is_empty()).and_then(|c| {
        let mut s = empty_session("", tool, Path::new(""));
        s.cwd = Some(c.to_string());
        s.workspace_roots = vec![c.to_string()];
        project_folder(&s)
    });
    Some(Launch { member_id: member_id.to_string(), tool, folder, at })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Claimed {
    pub crew: Crew,
    pub launches: Vec<Launch>,
}

/// Conversations started from Crewroom belong to the member they were started for: a new
/// conversation in the launched tool (and folder), begun just after the start. Starts older than
/// ten minutes are given up. `now` is in ms since the epoch.
pub fn claim_launches(crew: &Crew, sessions: &[Session], launches: &[Launch], now: i64) -> Result<Claimed> {
    let mut open: Vec<Launch> = launches.iter().filter(|l| ((now - l.at) as f64) < 10.0 * 60_000.0).cloned().collect();
    let mut next = crew.clone();
    for s in pending_sessions(crew, sessions) {
        let started = parse_ms(s.started_at.as_deref().unwrap_or(""));
        let hit = open.iter().position(|x| x.tool == s.tool && started >= (x.at as f64) - 5_000.0 && (x.folder.as_deref().map_or(true, str::is_empty) || project_folder(s) == x.folder));
        let Some(i) = hit else { continue };
        let key = session_key(s);
        let member_id = open[i].member_id.clone();
        next = move_session(&next, &key, &member_id, sessions, None)?;
        for m in next.members.iter_mut() {
            for r in m.sessions.iter_mut().filter(|r| ref_key(r) == key) {
                r.placed_by = Some(PlacedBy::Launch);
            }
        }
        open.remove(i);
    }
    Ok(Claimed { crew: next, launches: open })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Filled {
    pub crew: Crew,
    pub changed: Vec<String>,
}

/// Agents hired before "Works in" existed have no tool. Each gets the one most of its conversations
/// used, once; a tool the person picked is never changed.
pub fn fill_missing_tools(crew: &Crew, installed: &[String]) -> Filled {
    let list: Vec<Launcher> = LAUNCHERS.iter().filter(|l| installed.iter().any(|i| i == l.id) && agent_tool(l.id).is_some()).cloned().collect();
    let mut changed: Vec<String> = vec![];
    let members: Vec<CrewMember> = crew
        .members
        .iter()
        .map(|m| {
            let Some(p) = m.profile.as_ref() else { return m.clone() };
            if p.tool.as_deref().map_or(false, |t| !t.is_empty()) {
                return m.clone();
            }
            let tools: Vec<ToolId> = m.sessions.iter().map(|s| s.tool).collect();
            let Some(tool) = suggested_launcher(&tools, &list) else { return m.clone() };
            changed.push(m.id.clone());
            let mut out = m.clone();
            out.profile.as_mut().unwrap().tool = Some(tool);
            out
        })
        .collect();
    if changed.is_empty() {
        Filled { crew: crew.clone(), changed }
    } else {
        Filled { crew: Crew { members, ..crew.clone() }, changed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staff::crew::{empty_crew, session_ref};
    use crate::testutil::{agent, member, sess_in};

    const BRIEF: &str = "C:/Users/me/.crewroom/agents/mindy.md";
    const AT: i64 = 1_794_304_800_000; // 2026-11-10T10:00:00Z

    fn all() -> Vec<String> {
        LAUNCHERS.iter().map(|l| l.id.to_string()).collect()
    }
    fn s(id: &str, tool: ToolId, cwd: &str, started: &str) -> Session {
        let mut x = sess_in(id, tool, cwd);
        x.started_at = Some(started.into());
        x
    }
    fn terminal(plan: &StartPlan) -> (&str, Option<&str>) {
        match plan {
            StartPlan::Terminal { command, paste } => (command.as_str(), paste.as_deref()),
            other => panic!("expected a terminal plan, got {other:?}"),
        }
    }

    #[test]
    fn the_agent_starts_in_its_own_tool_with_its_brief() {
        for (tool, prefix) in [("claude", "claude \""), ("codex", "codex \""), ("agy", "agy -i \""), ("gemini", "gemini -i \"")] {
            let l = launcher_for(&agent("mindy", Some(tool), &[]), None, &all()).unwrap();
            assert_eq!(l.id, tool);
            let plan = start_plan(&l, Some(BRIEF), None);
            let (command, paste) = terminal(&plan);
            assert!(command.starts_with(prefix), "{command}");
            assert!(command.contains(BRIEF));
            assert_eq!(paste, None);
        }
    }

    #[test]
    fn follows_a_change_of_tool_at_once() {
        let mut m = agent("mindy", Some("claude"), &[]);
        assert_eq!(launcher_for(&m, None, &all()).unwrap().id, "claude");
        m.profile.as_mut().unwrap().tool = Some("codex".into());
        let plan = start_plan(&launcher_for(&m, None, &all()).unwrap(), Some(BRIEF), None);
        assert!(terminal(&plan).0.starts_with("codex \""));
    }

    #[test]
    fn keeps_an_agent_in_the_ai_it_was_hired_into() {
        let m = agent("m", Some("codex"), &[]);
        assert_eq!(launcher_for(&m, Some("claude"), &all()).unwrap_err().to_string(), "bound");
        assert_eq!(launcher_for(&m, Some("codex"), &all()).unwrap().id, "codex");
        assert_eq!(launcher_for(&m, Some(""), &all()).unwrap().id, "codex");
        // A freelancer can still be started anywhere.
        assert_eq!(launcher_for(&member("f", &[]), Some("claude"), &all()).unwrap().id, "claude");
    }

    #[test]
    fn a_freelancers_job_opens_in_the_ai_they_were_last_talked_to_in() {
        let mut m = member("f", &[]);
        assert_eq!(job_tool(&m, &all()), Some("claude"));
        let talk = |tool, id: &str, at: &str| SessionRef { started_at: Some(at.into()), ..serde_json::from_value(serde_json::json!({ "tool": tool, "id": id })).unwrap() };
        m.sessions = vec![talk("claude-code", "a", "2026-11-01T00:00:00Z"), talk("codex", "b", "2026-12-01T00:00:00Z")];
        assert_eq!(job_tool(&m, &all()), Some("codex"));
        assert_eq!(job_tool(&m, &["claude".to_string()]), Some("claude"));
        assert_eq!(job_tool(&m, &[]), None);
    }

    #[test]
    fn says_so_when_the_agents_tool_is_gone() {
        assert_eq!(launcher_for(&agent("m", Some("codex"), &[]), None, &["claude".to_string()]).unwrap_err().to_string(), "not-installed:Codex");
        assert_eq!(launcher_for(&agent("m", None, &[]), None, &all()).unwrap_err().to_string(), "no-tool");
        assert_eq!(launcher_for(&member("f", &[]), Some("zzz"), &all()).unwrap_err().to_string(), "Unknown tool: zzz");
    }

    #[test]
    fn opens_a_desktop_app_and_hands_over_the_brief_to_paste() {
        let plan = start_plan(&launcher_for(&agent("m", Some("claude-app"), &[]), None, &all()).unwrap(), Some(BRIEF), None);
        match &plan {
            StartPlan::App { launcher, .. } => assert_eq!(launcher.id, "claude-app"),
            other => panic!("{other:?}"),
        }
        assert!(plan.paste().unwrap().contains(BRIEF));
    }

    #[test]
    fn asks_for_the_brief_to_be_pasted_in_tools_that_cannot_take_a_first_prompt() {
        let plan = start_plan(&launcher_for(&agent("m", Some("kimi"), &[]), None, &all()).unwrap(), Some(BRIEF), None);
        let (command, paste) = terminal(&plan);
        assert_eq!(command, "kimi");
        assert!(paste.unwrap().contains(BRIEF));
        // A plain start of a freelancer carries the pasted brief text only when given.
        let plain = start_plan(launcher_for(&member("f", &[]), Some("kimi"), &all()).as_ref().unwrap(), None, Some("hello"));
        assert_eq!(terminal(&plain), ("kimi", None));
        let ollama = start_plan(LAUNCHERS.iter().find(|l| l.id == "ollama").unwrap(), None, Some("hello"));
        assert_eq!(ollama.paste(), Some("hello"));
    }

    #[test]
    fn knows_which_history_each_tool_writes_to() {
        assert_eq!(history_tool_of("claude"), Some(ToolId::ClaudeCode));
        assert_eq!(history_tool_of("claude-app"), Some(ToolId::ClaudeCode));
        assert_eq!(history_tool_of("codex"), Some(ToolId::Codex));
        assert_eq!(history_tool_of("chatgpt-app"), Some(ToolId::Codex));
        assert_eq!(history_tool_of("agy"), Some(ToolId::Antigravity));
        assert_eq!(history_tool_of("zcode-app"), Some(ToolId::Zcode));
        assert_eq!(history_tool_of("gemini"), Some(ToolId::GeminiCli));
        assert_eq!(history_tool_of("aider"), None);
    }

    #[test]
    fn gives_the_agent_the_conversation_its_tool_started_and_not_one_from_another_tool() {
        let mut crew = empty_crew(None);
        crew.members = vec![agent("mindy", Some("codex"), &[])];
        let launch = launch_record("mindy", "codex", Some("D:/Projects/Notebook"), AT).unwrap();
        assert_eq!((launch.tool, launch.folder.as_deref()), (ToolId::Codex, Some("notebook")));
        let sessions = vec![
            s("other-tool", ToolId::ClaudeCode, "D:/Projects/Notebook", "2026-11-10T10:00:20Z"),
            s("before", ToolId::Codex, "D:/Projects/Notebook", "2026-11-10T09:50:00Z"),
            s("other-folder", ToolId::Codex, "D:/Projects/Elsewhere", "2026-11-10T10:00:10Z"),
            s("ours", ToolId::Codex, "D:/Projects/Notebook", "2026-11-10T10:00:30Z"),
        ];
        let r = claim_launches(&crew, &sessions, &[launch], AT + 60_000).unwrap();
        let mindy = &r.crew.members[0];
        assert_eq!(mindy.sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["ours"]);
        assert_eq!((mindy.sessions[0].tool, mindy.sessions[0].placed_by), (ToolId::Codex, Some(PlacedBy::Launch)));
        assert!(r.launches.is_empty());
    }

    #[test]
    fn files_a_desktop_app_start_under_its_familys_history() {
        let mut crew = empty_crew(None);
        crew.members = vec![agent("riley", Some("claude-app"), &[])];
        let launch = launch_record("riley", "claude-app", None, AT).unwrap();
        let r = claim_launches(&crew, &[s("app-chat", ToolId::ClaudeCode, "C:/Users/me/Documents/Letters", "2026-11-10T10:01:00Z")], &[launch], AT + 90_000).unwrap();
        assert_eq!(r.crew.members[0].sessions.iter().map(ref_key).collect::<Vec<_>>(), vec!["claude-code:app-chat"]);
    }

    #[test]
    fn gives_up_on_a_start_that_never_produced_a_conversation() {
        let launch = launch_record("mindy", "codex", None, AT).unwrap();
        assert!(claim_launches(&empty_crew(None), &[], &[launch], AT + 11 * 60_000).unwrap().launches.is_empty());
    }

    fn staff_member(id: &str, tool: Option<&str>, tools: &[ToolId]) -> CrewMember {
        let sessions: Vec<Session> = tools.iter().enumerate().map(|(i, t)| s(&format!("{id}{i}"), *t, "D:/P/x", "2026-11-01T00:00:00Z")).collect();
        let mut m = agent(id, tool, &[]);
        m.sessions = sessions.iter().map(session_ref).collect();
        m
    }

    #[test]
    fn agents_hired_before_works_in_get_the_tool_most_conversations_used_once() {
        let mut crew = empty_crew(None);
        crew.members = vec![staff_member("riley", None, &[ToolId::Codex, ToolId::Codex, ToolId::ClaudeCode]), staff_member("mindy", Some("claude"), &[ToolId::Codex])];
        let r = fill_missing_tools(&crew, &all());
        assert_eq!(r.changed, vec!["riley"]);
        assert_eq!(r.crew.members.iter().map(|m| m.profile.as_ref().and_then(|p| p.tool.clone())).collect::<Vec<_>>(), vec![Some("codex".to_string()), Some("claude".to_string())]);
    }

    #[test]
    fn never_changes_a_tool_the_person_picked_and_leaves_freelancers_alone() {
        let mut crew = empty_crew(None);
        let mut free = staff_member("free", None, &[ToolId::Codex]);
        free.profile = None;
        crew.members = vec![staff_member("mindy", Some("claude-app"), &[ToolId::Codex, ToolId::Codex]), free];
        let r = fill_missing_tools(&crew, &all());
        assert!(r.changed.is_empty());
        assert_eq!(r.crew, crew);
    }
}
