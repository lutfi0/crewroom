//! Agents in project folders. Tools read CLAUDE.md (Claude Code) and AGENTS.md (Codex and others)
//! by themselves in every conversation opened in a folder, including ones not started from
//! Crewroom. With the person's say-so, Crewroom keeps one marked block per agent in those files and
//! never touches the rest. In a git repository the files are kept out of commits.
use super::crew::{project_folder, ref_key, session_key, Crew, CrewMember, SessionRef};
use super::digest::folder_label;
use super::profile::profile_markdown;
use crate::model::Session;
use crate::office::parse_ms;
use anyhow::{anyhow, Result};
use regex::{NoExpand, Regex};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

pub const RULE_FILES: [&str; 2] = ["CLAUDE.md", "AGENTS.md"];

/// Tells whether a folder exists. `None` means the real file system.
pub type ExistsFn<'a> = &'a dyn Fn(&str) -> bool;

fn real_exists(dir: &str) -> bool {
    Path::new(dir).exists()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberFolder {
    pub path: String,
    pub label: String,
    pub conversations: usize,
}

/// Normal form for comparing folders: forward slashes, no trailing slash, lowercase.
pub(crate) fn norm_path(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

fn base_name(dir: &str) -> String {
    let d = dir.replace('\\', "/");
    d.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()
}

fn dir_of(s: &Session) -> Option<String> {
    crate::staff::digest::project_dir(s).map(|d| d.trim_end_matches(['\\', '/']).to_string())
}

/// The real project folders a member's conversations were opened in, most used first. A folder
/// that is gone from disk counts toward the folder of the same name it moved to (found among all
/// conversations); one that is gone for good is left out.
pub fn member_folders(refs: &[SessionRef], sessions: &[Session], exists: Option<ExistsFn>) -> Vec<MemberFolder> {
    let exists: ExistsFn = exists.unwrap_or(&real_exists);
    let mine: HashSet<String> = refs.iter().map(ref_key).collect();
    let mut known: HashMap<String, bool> = HashMap::new();
    let mut is_there = |dir: &str| -> bool { *known.entry(norm_path(dir)).or_insert_with(|| exists(dir)) };
    let moved = |dir: &str, is_there: &mut dyn FnMut(&str) -> bool| -> Option<String> {
        let name = base_name(dir).to_lowercase();
        for s in sessions {
            if let Some(d) = dir_of(s) {
                if norm_path(&d) != norm_path(dir) && base_name(&d).to_lowercase() == name && is_there(&d) {
                    return Some(d);
                }
            }
        }
        None
    };
    let mut order: Vec<String> = vec![];
    let mut by: HashMap<String, MemberFolder> = HashMap::new();
    for s in sessions {
        if !mine.contains(&session_key(s)) || project_folder(s).is_none() {
            continue;
        }
        let Some(at) = dir_of(s) else { continue };
        let dir = if is_there(&at) { Some(at) } else { moved(&at, &mut is_there) };
        let Some(dir) = dir else { continue };
        let k = norm_path(&dir);
        match by.get_mut(&k) {
            Some(hit) => hit.conversations += 1,
            None => {
                order.push(k.clone());
                by.insert(k, MemberFolder { path: dir, label: folder_label(s), conversations: 1 });
            }
        }
    }
    let mut out: Vec<MemberFolder> = order.into_iter().filter_map(|k| by.remove(&k)).collect();
    out.sort_by(|a, b| b.conversations.cmp(&a.conversations).then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then_with(|| a.label.cmp(&b.label))));
    out
}

/// Folders that more than one agent writes to: their rules would mix in every conversation there.
pub fn shared_folders(crew: &Crew) -> BTreeMap<String, Vec<String>> {
    let mut by: Vec<(String, Vec<String>)> = vec![];
    for m in &crew.members {
        for f in m.profile.as_ref().and_then(|p| p.folders.as_ref()).into_iter().flatten() {
            let k = norm_path(f);
            match by.iter_mut().find(|(x, _)| *x == k) {
                Some((_, ids)) => ids.push(m.id.clone()),
                None => by.push((k, vec![m.id.clone()])),
            }
        }
    }
    by.into_iter().filter(|(_, ids)| ids.len() > 1).collect()
}

fn start_mark(id: &str) -> String {
    format!("<!-- crewroom:agent:start {id} -->")
}
fn end_mark(id: &str) -> String {
    format!("<!-- crewroom:agent:end {id} -->")
}

/// Puts this agent's block in the text, replacing an older one; everything else stays as it was.
pub fn upsert_block(text: &str, id: &str, body: &str) -> String {
    let block = format!("{}\n{}\n{}", start_mark(id), body.trim(), end_mark(id));
    let re = Regex::new(&format!("(?s){}.*?{}", regex::escape(&start_mark(id)), regex::escape(&end_mark(id)))).unwrap();
    if re.is_match(text) {
        return re.replace(text, NoExpand(&block)).into_owned();
    }
    let head = if text.is_empty() {
        String::new()
    } else if text.ends_with('\n') {
        format!("{text}\n")
    } else {
        format!("{text}\n\n")
    };
    format!("{head}{block}\n")
}

/// Takes this agent's block out of the text.
pub fn remove_block(text: &str, id: &str) -> String {
    let re = Regex::new(&format!("(?s)\\n?{}.*?{}\\n?", regex::escape(&start_mark(id)), regex::escape(&end_mark(id)))).unwrap();
    let many = Regex::new(r"\n{3,}").unwrap();
    let out = re.replace(text, NoExpand("\n"));
    let out = many.replace_all(&out, "\n\n").into_owned();
    if out.trim().is_empty() {
        String::new()
    } else {
        format!("{}\n", out.trim_end())
    }
}

/// The file the agent's own tool reads in a project folder: CLAUDE.md for Claude Code, AGENTS.md for the rest.
pub fn rule_files_for(m: &CrewMember) -> Vec<&'static str> {
    match m.profile.as_ref().and_then(|p| p.tool.as_deref()).filter(|t| !t.is_empty()) {
        Some("claude") => vec!["CLAUDE.md"],
        Some(_) => vec!["AGENTS.md"],
        None => RULE_FILES.to_vec(),
    }
}

fn body(m: &CrewMember) -> String {
    let profile = m.profile.as_ref().expect("an agent has a profile");
    let md = profile_markdown(m, profile);
    let first = Regex::new(r"(?m)^# ").unwrap();
    format!(
        "Crewroom keeps this section for the agent {n}. It is rewritten when {n}'s rules or character change; edit them in Crewroom.\n\n{}",
        first.replacen(&md, 1, "## "),
        n = m.name
    )
}

fn read(file: &Path) -> String {
    fs::read(file).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

/// Writes the agent's block into the rule file its own tool reads in that folder, and takes it out
/// of the other one (an agent of Claude Code has no business in Codex's AGENTS.md).
/// The member must have a profile.
pub fn write_project_rules(dir: &Path, m: &CrewMember) -> Result<()> {
    if !dir.is_dir() {
        return Err(anyhow!("Folder not found: {}", dir.display()));
    }
    if m.profile.is_none() {
        return Err(anyhow!("{} is not an agent.", m.name));
    }
    let mine = rule_files_for(m);
    for name in RULE_FILES {
        let file = dir.join(name);
        if mine.contains(&name) {
            fs::write(&file, upsert_block(&read(&file), &m.id, &body(m)))?;
        } else if file.exists() {
            let out = remove_block(&read(&file), &m.id);
            if !out.is_empty() {
                fs::write(&file, out)?;
            } else {
                fs::remove_file(&file)?;
            }
        }
    }
    if dir.join(".git").exists() {
        ignore_in_git(dir, &mine)?;
    }
    Ok(())
}

/// Adds the rule files to the repository's .gitignore, once.
fn ignore_in_git(dir: &Path, files: &[&str]) -> Result<()> {
    let file = dir.join(".gitignore");
    let text = read(&file);
    let have: HashSet<String> = text.split('\n').map(|l| l.trim().to_string()).collect();
    let missing: Vec<&str> = files.iter().copied().filter(|f| !have.contains(*f) && !have.contains(&format!("/{f}"))).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let head = if !text.is_empty() && !text.ends_with('\n') { format!("{text}\n") } else { text };
    let sep = if head.is_empty() { "" } else { "\n" };
    fs::write(&file, format!("{head}{sep}# AI assistant instructions (kept local)\n{}\n", missing.join("\n")))?;
    Ok(())
}

/// Takes the agent's block out again; a rule file left empty is deleted.
pub fn remove_project_rules(dir: &Path, id: &str) -> Result<()> {
    for name in RULE_FILES {
        let file = dir.join(name);
        if !file.exists() {
            continue;
        }
        let out = remove_block(&read(&file), id);
        if !out.is_empty() {
            fs::write(&file, out)?;
        } else {
            fs::remove_file(&file)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BriefNeed {
    None,
    Never,
    Changed,
}

/// Whether a conversation must be handed the agent's brief before it carries on. "never": it has
/// not seen the brief at all, say it was opened straight in a tool, outside the agent's project
/// folders. "changed": the rules or character changed after it last saw them. A conversation in one
/// of the agent's project folders is fine: the tool reads the folder's files again as it resumes.
pub fn brief_need(m: &CrewMember, r: &SessionRef, s: Option<&Session>) -> BriefNeed {
    let Some(p) = m.profile.as_ref() else { return BriefNeed::None };
    // Started as the tool's own agent: the tool loads the current definition every time it resumes.
    if s.and_then(|s| s.agent.as_deref()).map_or(false, |a| m.goes_by(a)) {
        return BriefNeed::None;
    }
    let dirs: Vec<&str> = s.map(|s| [s.workspace_roots.first().map(String::as_str), s.cwd.as_deref()].into_iter().flatten().filter(|d| !d.is_empty()).collect()).unwrap_or_default();
    if p.folders.iter().flatten().any(|f| dirs.iter().any(|d| norm_path(d) == norm_path(f))) {
        return BriefNeed::None;
    }
    let file = Regex::new(&format!(r"(?i)agents[\\/]{}\.md", regex::escape(&m.id))).unwrap();
    let read = s.map_or(false, |s| s.prompts.iter().chain(s.recent_prompts.iter().flatten()).any(|x| file.is_match(x)));
    let saw: Option<String> = match &r.brief_at {
        Some(b) => Some(b.clone()),
        None if r.placed_by == Some(super::crew::PlacedBy::Launch) || read => Some(r.started_at.clone().unwrap_or_default()),
        None => None,
    };
    let Some(saw) = saw else { return BriefNeed::Never };
    let changed = p.changed_at.clone().filter(|c| !c.is_empty()).or_else(|| Some(p.approved_at.clone()).filter(|a| !a.is_empty()));
    let Some(changed) = changed else { return BriefNeed::None };
    if saw.is_empty() {
        return BriefNeed::Changed;
    }
    if parse_ms(&changed) > parse_ms(&saw) {
        BriefNeed::Changed
    } else {
        BriefNeed::None
    }
}

/// The first message a resumed conversation gets, so it works from the agent's current brief.
/// `BriefNeed::None` has no message and gives an empty string.
pub fn continue_prompt(profile_path: &str, need: BriefNeed) -> String {
    match need {
        BriefNeed::Never => format!("Read {profile_path}: it describes who you are on this project and the rules to follow. Work that way from now on, then carry on where we left off."),
        BriefNeed::Changed => format!("Re-read {profile_path}: your rules or character changed since this conversation began. Follow the new version from now on, then carry on where we left off."),
        BriefNeed::None => String::new(),
    }
}

/// Where new work for a member opens: the project folder most of its conversations were in, so a
/// one-off chat somewhere else does not pull new work away from the project. Without any project
/// folder, the latest conversation's folder.
pub fn start_folder(refs: &[SessionRef], sessions: &[Session], exists: Option<ExistsFn>) -> Option<String> {
    let ex: ExistsFn = exists.unwrap_or(&real_exists);
    if let Some(top) = member_folders(refs, sessions, exists).into_iter().next() {
        return Some(top.path);
    }
    let mine: HashSet<String> = refs.iter().map(ref_key).collect();
    let mut own: Vec<&Session> = sessions.iter().filter(|s| mine.contains(&session_key(s)) && s.workspace_roots.first().or(s.cwd.as_ref()).map_or(false, |d| !d.is_empty() && ex(d))).collect();
    own.sort_by(|a, b| b.started_at.as_deref().unwrap_or("").cmp(a.started_at.as_deref().unwrap_or("")));
    own.first().and_then(|s| s.workspace_roots.first().or(s.cwd.as_ref())).map(|d| d.trim_end_matches(['\\', '/']).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ToolId;
    use crate::staff::crew::{empty_crew, session_ref, PlacedBy};
    use crate::testutil::{agent, member, sess};

    fn s(id: &str, cwd: &str, tool: ToolId, started: &str) -> Session {
        let mut x = sess(id, tool);
        x.cwd = Some(cwd.to_string());
        x.started_at = Some(started.to_string());
        x
    }
    fn c(id: &str, cwd: &str) -> Session {
        s(id, cwd, ToolId::ClaudeCode, "2026-11-01T10:00:00Z")
    }
    fn refs(list: &[Session]) -> Vec<SessionRef> {
        list.iter().map(session_ref).collect()
    }
    fn yes(_: &str) -> bool {
        true
    }
    fn mindy() -> CrewMember {
        let mut m = agent("mindy", Some("claude"), &[]);
        let p = m.profile.as_mut().unwrap();
        p.tool = None;
        p.persona = Some(crate::staff::persona::Persona { traits: vec!["pessimist".into()], custom: None, extra: Default::default() });
        m
    }

    #[test]
    fn lists_real_project_folders_by_use_leaving_out_generic_places() {
        let sessions = vec![c("a", "D:/Projects/Notebook"), c("b", "D:/Projects/Notebook"), c("c", "D:/Projects/site"), c("d", "C:/Users/me/Desktop"), c("e", "C:/Users/me")];
        let got = member_folders(&refs(&sessions), &sessions, Some(&yes));
        assert_eq!(
            got,
            vec![
                MemberFolder { path: "D:/Projects/Notebook".into(), label: "Notebook".into(), conversations: 2 },
                MemberFolder { path: "D:/Projects/site".into(), label: "site".into(), conversations: 1 },
            ]
        );
    }

    #[test]
    fn only_counts_the_members_own_conversations() {
        let sessions = vec![c("a", "D:/Projects/Notebook"), c("x", "D:/Projects/Other")];
        let labels: Vec<String> = member_folders(&refs(&sessions[0..1]), &sessions, Some(&yes)).into_iter().map(|f| f.label).collect();
        assert_eq!(labels, vec!["Notebook"]);
    }

    #[test]
    fn warns_about_folders_two_agents_both_write_to() {
        let mut crew = empty_crew(None);
        let m = |id: &str, folders: &[&str]| {
            let mut x = agent(id, None, &[]);
            x.profile.as_mut().unwrap().folders = Some(folders.iter().map(|f| f.to_string()).collect());
            x
        };
        crew.members = vec![m("a", &["D:/P/One", "D:/P/Two"]), m("b", &["d:\\p\\two\\"]), m("c", &[])];
        assert_eq!(shared_folders(&crew), BTreeMap::from([("d:/p/two".to_string(), vec!["a".to_string(), "b".to_string()])]));
    }

    #[test]
    fn adds_its_own_block_and_leaves_the_persons_text_alone() {
        let mine = "# My notes\n\nUse tabs.\n";
        let out = upsert_block(mine, "mindy", "Rules here.");
        assert!(out.starts_with(mine));
        assert!(out.contains("<!-- crewroom:agent:start mindy -->\nRules here.\n<!-- crewroom:agent:end mindy -->"));
    }

    #[test]
    fn replaces_only_its_block_when_the_brief_changes() {
        let once = upsert_block("Top.\n", "mindy", "Old.");
        let twice = upsert_block(&format!("{once}\nBottom.\n"), "mindy", "New.");
        assert!(twice.contains("New."));
        assert!(!twice.contains("Old."));
        assert!(twice.starts_with("Top.\n"));
        assert!(twice.trim_end().ends_with("Bottom."));
        assert_eq!(twice.matches("crewroom:agent:start").count(), 1);
    }

    #[test]
    fn keeps_each_agents_block_separate_and_removes_only_the_right_one() {
        let both = upsert_block(&upsert_block("", "a", "A rules"), "b", "B rules");
        let left = remove_block(&both, "a");
        assert!(!left.contains("A rules"));
        assert!(left.contains("B rules"));
        assert_eq!(remove_block(&remove_block(&left, "b"), "b").trim(), "");
    }

    #[test]
    fn writes_claude_md_and_agents_md_with_rules_and_character() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plain");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("CLAUDE.md"), "# Mine\n").unwrap();
        write_project_rules(&dir, &mindy()).unwrap();
        let claude = fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
        let agents = fs::read_to_string(dir.join("AGENTS.md")).unwrap();
        for f in [&claude, &agents] {
            assert!(f.contains("Never push."));
            assert!(f.contains("Character traits: Pessimist"));
        }
        assert!(claude.starts_with("# Mine\n"));
        assert!(claude.contains("## You are Mindy, App developer"));
        assert!(!dir.join(".gitignore").exists());
    }

    #[test]
    fn keeps_the_files_out_of_git_without_repeating_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("repo");
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".gitignore"), "node_modules/\nAGENTS.md\n").unwrap();
        write_project_rules(&dir, &mindy()).unwrap();
        write_project_rules(&dir, &mindy()).unwrap();
        let ignore = fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert_eq!(ignore.lines().filter(|l| *l == "AGENTS.md").count(), 1);
        assert_eq!(ignore.lines().filter(|l| *l == "CLAUDE.md").count(), 1);
        assert!(ignore.starts_with("node_modules/\n"));
    }

    #[test]
    fn removes_only_its_block_and_deletes_a_file_it_made_that_is_now_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("remove");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("CLAUDE.md"), "# Mine\n").unwrap();
        write_project_rules(&dir, &mindy()).unwrap();
        remove_project_rules(&dir, "mindy").unwrap();
        assert_eq!(fs::read_to_string(dir.join("CLAUDE.md")).unwrap().trim(), "# Mine");
        assert!(!dir.join("AGENTS.md").exists());
    }

    #[test]
    fn refuses_a_folder_that_does_not_exist() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(write_project_rules(&tmp.path().join("nope"), &mindy()).is_err());
    }

    fn agent_with(approved: &str, changed: Option<&str>, folders: Option<&[&str]>) -> CrewMember {
        let mut m = agent("mindy", None, &[]);
        let p = m.profile.as_mut().unwrap();
        p.approved_at = approved.into();
        p.changed_at = changed.map(str::to_string);
        p.folders = folders.map(|f| f.iter().map(|x| x.to_string()).collect());
        m
    }
    fn ref_of(started: &str, by: PlacedBy, brief_at: Option<&str>) -> SessionRef {
        let mut r = session_ref(&sess("x", ToolId::Codex));
        r.started_at = Some(started.into());
        r.placed_by = Some(by);
        r.brief_at = brief_at.map(str::to_string);
        r
    }
    fn chat(cwd: &str, prompts: &[&str]) -> Session {
        let mut x = sess("x", ToolId::ClaudeCode);
        x.cwd = Some(cwd.into());
        x.prompts = prompts.iter().map(|p| p.to_string()).collect();
        x
    }

    #[test]
    fn reminds_a_conversation_that_saw_the_brief_only_when_it_changed_after_that() {
        let launched = ref_of("2026-11-05T10:00:00Z", PlacedBy::Launch, None);
        let old = "2026-11-01T00:00:00Z";
        assert_eq!(brief_need(&agent_with(old, Some("2026-11-06T00:00:00Z"), None), &launched, Some(&chat("D:/x", &["fix the login"]))), BriefNeed::Changed);
        assert_eq!(brief_need(&agent_with(old, Some("2026-11-04T00:00:00Z"), None), &launched, Some(&chat("D:/x", &["fix the login"]))), BriefNeed::None);
        assert_eq!(brief_need(&member("mindy", &[]), &launched, Some(&chat("D:/x", &[]))), BriefNeed::None);
    }

    #[test]
    fn knows_a_conversation_read_the_brief_from_its_first_message() {
        let r = ref_of("2026-11-05T10:00:00Z", PlacedBy::Ai, None);
        let a = agent_with("2026-11-01T00:00:00Z", None, None);
        assert_eq!(brief_need(&a, &r, Some(&chat("D:/x", &["Read C:\\Users\\me\\.crewroom\\agents\\mindy.md: it describes…"]))), BriefNeed::None);
        assert_eq!(brief_need(&a, &r, Some(&chat("D:/x", &["Read ~/.crewroom/agents/mindy-2.md"]))), BriefNeed::Never);
    }

    #[test]
    fn catches_a_conversation_opened_straight_in_a_tool_outside_the_project_folders() {
        let r = ref_of("2026-11-05T10:00:00Z", PlacedBy::Ai, None);
        let a = agent_with("2026-11-01T00:00:00Z", None, Some(&["D:/Projects/Notebook"]));
        assert_eq!(brief_need(&a, &r, Some(&chat("C:/Users/me/Documents/Codex/chat", &["fix the login"]))), BriefNeed::Never);
        assert_eq!(brief_need(&a, &r, Some(&chat("d:\\projects\\notebook\\", &["fix the login"]))), BriefNeed::None);
    }

    #[test]
    fn does_not_hand_the_same_brief_twice() {
        let r = ref_of("2026-11-05T10:00:00Z", PlacedBy::Ai, Some("2026-11-07T00:00:00Z"));
        let ch = chat("D:/x", &["fix the login"]);
        assert_eq!(brief_need(&agent_with("2026-11-01T00:00:00Z", Some("2026-11-06T00:00:00Z"), None), &r, Some(&ch)), BriefNeed::None);
        assert_eq!(brief_need(&agent_with("2026-11-01T00:00:00Z", Some("2026-11-08T00:00:00Z"), None), &r, Some(&ch)), BriefNeed::Changed);
    }

    #[test]
    fn points_the_conversation_at_the_brief() {
        assert!(continue_prompt("C:/x/agents/mindy.md", BriefNeed::Changed).starts_with("Re-read C:/x/agents/mindy.md"));
        assert!(continue_prompt("C:/x/agents/mindy.md", BriefNeed::Never).starts_with("Read C:/x/agents/mindy.md: it describes who you are"));
    }

    #[test]
    fn new_work_opens_in_the_folder_the_member_works_in_most() {
        let sessions = vec![
            s("a", "D:/Projects/Notebook", ToolId::ClaudeCode, "2026-11-01T10:00:00Z"),
            s("b", "D:/Projects/Notebook", ToolId::ClaudeCode, "2026-11-02T10:00:00Z"),
            s("c", "C:/Users/me/Documents/Codex/2026-11-02/random-chat", ToolId::ClaudeCode, "2026-11-10T10:00:00Z"),
        ];
        assert_eq!(start_folder(&refs(&sessions), &sessions, Some(&yes)).as_deref(), Some("D:/Projects/Notebook"));
    }

    #[test]
    fn new_work_falls_back_to_the_latest_conversations_folder() {
        let sessions = vec![s("a", "C:/Users/me", ToolId::ClaudeCode, "2026-11-01T10:00:00Z"), s("b", "C:/Users/me/Desktop", ToolId::ClaudeCode, "2026-11-02T10:00:00Z")];
        assert_eq!(start_folder(&refs(&sessions), &sessions, Some(&yes)).as_deref(), Some("C:/Users/me/Desktop"));
        assert_eq!(start_folder(&[], &sessions, None), None);
    }

    #[test]
    fn follows_a_moved_project_and_drops_a_deleted_one() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let live = root.join("moved").join("Project Repositories").join("Notebook");
        fs::create_dir_all(&live).unwrap();
        let live = live.to_string_lossy().into_owned();
        let gone = root.join("moved").join("Notebook").to_string_lossy().into_owned();
        let deleted = root.join("moved").join("OldThing").to_string_lossy().into_owned();

        let own = vec![c("a", &gone), c("b", &gone), c("c", &live)];
        let other = c("x", &live);
        let all = [own.clone(), vec![other]].concat();
        let folders = member_folders(&refs(&own), &all, None);
        assert_eq!(folders, vec![MemberFolder { path: live.clone(), label: "Notebook".into(), conversations: 3 }]);
        assert_eq!(start_folder(&refs(&own[0..2]), &all, None), Some(live.clone()));

        let own = vec![c("a", &deleted), c("b", &live)];
        assert_eq!(member_folders(&refs(&own), &own, None).into_iter().map(|f| f.label).collect::<Vec<_>>(), vec!["Notebook"]);
    }
}
