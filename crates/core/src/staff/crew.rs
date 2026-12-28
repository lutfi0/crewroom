//! The crew: persistent members, their sessions and the left-out list.
use super::digest::folder_label;
use super::persona::Persona;
use crate::model::{Session, ToolId};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// ISO timestamp for "now", like JavaScript's `new Date().toISOString()`.
pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlacedBy {
    Ai,
    Folder,
    You,
    Launch,
    Agent,
}

/// A pointer to one session, plus enough of it to stay readable after the tool deletes its history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRef {
    pub tool: ToolId,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Title, or the start of the first prompt when the tool keeps no title. Already redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Project folder name (not the full path), for placing later sessions from the same project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default)]
    pub user_messages: u32,
    /// When and how this session joined the member, so recent automatic placements can be reviewed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placed_by: Option<PlacedBy>,
    /// When Crewroom last handed this conversation the agent's brief (as it was resumed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_at: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

/// A persistent crew member. Sessions are its past work; the tool used for each is just equipment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewMember {
    pub id: String,
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub summary: String,
    pub confidence: Confidence,
    /// Why these sessions belong together, in the model's words.
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub sessions: Vec<SessionRef>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    /// Set once the person approved this member's rules: the member is then an agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<MemberProfile>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl CrewMember {
    /// Folders the person assigned to this member: any conversation opened in one (or inside it), in any tool,
    /// belongs to them. Kept in `extra` so every member can have them, staff or not.
    pub fn work_folders(&self) -> Vec<String> {
        self.extra.get("workFolders").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
    }

    /// The room this member is seated in. A room that no longer exists counts as none: see `rooms::room_of`.
    pub fn room_id(&self) -> Option<&str> {
        self.extra.get("room").and_then(Value::as_str).filter(|r| !r.is_empty())
    }

    pub fn set_room(&mut self, room: Option<&str>) {
        match room.filter(|r| !r.is_empty()) {
            Some(r) => self.extra.insert("room".into(), Value::String(r.to_string())),
            None => self.extra.remove("room"),
        };
    }

    /// The crew's manager: its conversations can hand work to the others, each job started by the person.
    pub fn is_lead(&self) -> bool {
        self.extra.get("lead") == Some(&Value::Bool(true))
    }

    pub fn set_lead(&mut self, on: bool) {
        if on {
            self.extra.insert("lead".into(), Value::Bool(true));
        } else {
            self.extra.remove("lead");
        }
    }

    /// The name this member's agent goes by in its AI: its name and role, kept up to date as they
    /// change (see `manage::fix_agent_names`). Agents made before that go by their id.
    pub fn agent_name(&self) -> &str {
        self.extra.get("agentName").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or(&self.id)
    }

    /// Every name this member's agent has gone by, the current one first: conversations started
    /// under an earlier name still belong to it.
    pub fn agent_names(&self) -> Vec<&str> {
        let mut out = vec![self.agent_name(), self.id.as_str()];
        for n in self.extra.get("agentNamesBefore").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
        out.dedup();
        out
    }

    /// Whether a tool's record of an agent name means this member's agent.
    pub fn goes_by(&self, agent: &str) -> bool {
        self.agent_names().contains(&agent)
    }

    /// Gives the agent a new name and remembers the one it had.
    pub fn set_agent_name(&mut self, name: &str) {
        let was = self.agent_name().to_string();
        if was == name {
            return;
        }
        let mut before: Vec<Value> = self.extra.get("agentNamesBefore").and_then(Value::as_array).cloned().unwrap_or_default();
        if was != self.id && !before.iter().any(|v| v.as_str() == Some(&was)) {
            before.push(Value::String(was));
        }
        before.retain(|v| v.as_str() != Some(name));
        if before.is_empty() {
            self.extra.remove("agentNamesBefore");
        } else {
            self.extra.insert("agentNamesBefore".into(), Value::Array(before));
        }
        if name == self.id {
            self.extra.remove("agentName");
        } else {
            self.extra.insert("agentName".into(), Value::String(name.to_string()));
        }
    }

    pub fn set_work_folders(&mut self, folders: &[String]) {
        if folders.is_empty() {
            self.extra.remove("workFolders");
        } else {
            self.extra.insert("workFolders".into(), Value::Array(folders.iter().cloned().map(Value::String).collect()));
        }
    }
}

pub(crate) fn folder_key(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// The member a folder was assigned to: the most specific assigned folder that is the folder itself or holds it.
/// None when nothing matches or two members tie.
pub fn work_folder_owner<'a>(crew: &'a Crew, dir: &str) -> Option<&'a CrewMember> {
    let d = folder_key(dir);
    if d.is_empty() {
        return None;
    }
    let mut best: Option<(usize, Vec<&CrewMember>)> = None;
    for m in &crew.members {
        for f in m.work_folders() {
            let k = folder_key(&f);
            if k.is_empty() || !(d == k || d.starts_with(&format!("{k}/"))) {
                continue;
            }
            match &mut best {
                Some((len, _)) if *len > k.len() => {}
                Some((len, who)) if *len == k.len() => {
                    if !who.iter().any(|w| w.id == m.id) {
                        who.push(m);
                    }
                }
                _ => best = Some((k.len(), vec![m])),
            }
        }
    }
    match best {
        Some((_, who)) if who.len() == 1 => Some(who[0]),
        _ => None,
    }
}

/// What turns a crew member into an agent: rules and context every new session starts with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberProfile {
    #[serde(default)]
    pub rules: Vec<String>,
    /// Where the work stands, in a few sentences.
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub approved_at: String,
    /// The AI tool (launcher id) this agent works in. Chosen by the person when hiring; never changed behind their back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// The agent's character: working habits on top of the rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<Persona>,
    /// Project folders whose CLAUDE.md and AGENTS.md carry this agent's block, as the person chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders: Option<Vec<String>>,
    /// When the rules, character or tool last changed, so old conversations can be reminded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unplaced {
    pub session: SessionRef,
    #[serde(default)]
    pub reason: String,
    /// The person deleted it from the crew: it is never placed, shown or archived again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Crew {
    pub version: u32,
    #[serde(default)]
    pub members: Vec<CrewMember>,
    /// Sessions looked at and deliberately left out (one-off questions, setup chores).
    #[serde(default)]
    pub unplaced: Vec<Unplaced>,
    /// Rooms members share their work in. A member in none of them is in the common area.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rooms: Vec<crate::rooms::Room>,
    #[serde(default)]
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// An empty crew. `now` defaults to the current time.
pub fn empty_crew(now: Option<&str>) -> Crew {
    Crew {
        version: 1,
        members: vec![],
        unplaced: vec![],
        rooms: vec![],
        updated_at: now.map(str::to_string).unwrap_or_else(now_iso),
        extra: Map::new(),
    }
}

pub fn session_ref(s: &Session) -> SessionRef {
    let label: String = s.title.as_deref().or(s.prompts.first().map(String::as_str)).unwrap_or("").chars().take(80).collect();
    SessionRef {
        tool: s.tool,
        id: s.id.clone(),
        title: s.title.clone(),
        label: if label.is_empty() { None } else { Some(label) },
        folder: project_folder(s),
        started_at: s.started_at.clone(),
        origin: s.origin.clone(),
        user_messages: s.user_messages,
        placed_at: None,
        placed_by: None,
        brief_at: None,
        extra: Map::new(),
    }
}

pub fn ref_key(r: &SessionRef) -> String {
    format!("{}:{}", r.tool.as_str(), r.id)
}

/// `tool:id` of a session.
pub fn session_key(s: &Session) -> String {
    format!("{}:{}", s.tool.as_str(), s.id)
}

/// Every session the crew has already seen, placed or not.
pub fn known_sessions(crew: &Crew, sessions: Option<&[Session]>) -> HashSet<String> {
    let mut keys = HashSet::new();
    for m in &crew.members {
        for s in &m.sessions {
            keys.insert(ref_key(s));
        }
    }
    let reopened = sessions.map(|s| grown_unplaced(crew, s)).unwrap_or_default();
    for u in &crew.unplaced {
        let k = ref_key(&u.session);
        if !reopened.contains(&k) {
            keys.insert(k);
        }
    }
    keys
}

/// Typed messages a left-out conversation must gain before it is looked at again.
pub const REOPEN_AFTER: u32 = 10;

/// Left-out conversations that have grown a lot since (a quick question that turned into a
/// project). They count as new again, so staffing can give them to someone.
pub fn grown_unplaced(crew: &Crew, sessions: &[Session]) -> HashSet<String> {
    let now: HashMap<String, u32> = sessions.iter().map(|s| (session_key(s), s.user_messages)).collect();
    let mut out = HashSet::new();
    for u in &crew.unplaced {
        if u.hidden == Some(true) {
            continue;
        }
        let key = ref_key(&u.session);
        if now.get(&key).copied().unwrap_or(0) >= u.session.user_messages + REOPEN_AFTER {
            out.insert(key);
        }
    }
    out
}

/// Removes these sessions from the left-out list (they were just placed or re-judged). Returns the new crew.
pub fn drop_unplaced(crew: &Crew, keys: &HashSet<String>) -> Crew {
    if keys.is_empty() {
        return crew.clone();
    }
    let mut c = crew.clone();
    c.unplaced.retain(|u| !keys.contains(&ref_key(&u.session)));
    c
}

/// Folder names that say nothing about the project.
static GENERIC: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(users?|home|desktop|documents|downloads|default|workspace|codex|tmp|temp|my drive|[a-z]:)$").unwrap());
static HOME_DIR: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)[\\/](?:users|home)[\\/]([^\\/]+)[\\/]?$").unwrap());

/// The project folder name of a session, or None when it is missing or generic.
pub fn project_folder(s: &Session) -> Option<String> {
    let f = folder_label(s);
    if f == "-" || GENERIC.is_match(&f) {
        return None;
    }
    if let Some(cwd) = s.cwd.as_deref() {
        if let Some(c) = HOME_DIR.captures(cwd) {
            if c[1].to_lowercase() == f.to_lowercase() {
                return None;
            }
        }
    }
    Some(f.to_lowercase())
}

/// Conversations the person deleted from the crew.
pub fn hidden_sessions(crew: &Crew) -> HashSet<String> {
    crew.unplaced.iter().filter(|u| u.hidden == Some(true)).map(|u| ref_key(&u.session)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readers::common::empty_session;
    use std::path::Path;

    fn s(id: &str, cwd: Option<&str>, msgs: u32) -> Session {
        let mut x = empty_session(id, ToolId::Codex, Path::new(&format!("/x/{id}")));
        x.cwd = cwd.map(str::to_string);
        x.workspace_roots = cwd.map(|c| vec![c.to_string()]).unwrap_or_default();
        x.user_messages = msgs;
        x.prompts = vec![format!("p {id}")];
        x
    }

    #[test]
    fn project_folder_skips_generic_and_home_folders() {
        assert_eq!(project_folder(&s("a", Some("D:\\Projects\\StoryApp"), 1)).as_deref(), Some("storyapp"));
        assert_eq!(project_folder(&s("b", Some("C:\\Users\\me"), 1)), None);
        assert_eq!(project_folder(&s("c", Some("C:\\Users\\Desktop"), 1)), None);
        assert_eq!(project_folder(&s("d", None, 1)), None);
    }

    #[test]
    fn session_ref_labels_from_title_or_first_prompt() {
        let r = session_ref(&s("a", Some("D:\\game"), 2));
        assert_eq!(r.label.as_deref(), Some("p a"));
        assert_eq!(ref_key(&r), "codex:a");
        assert_eq!(r.folder.as_deref(), Some("game"));
    }

    #[test]
    fn reopens_grown_unplaced_but_not_hidden_ones() {
        let mut crew = empty_crew(Some("t"));
        crew.unplaced.push(Unplaced { session: session_ref(&s("q", None, 1)), reason: "r".into(), hidden: None, extra: Map::new() });
        crew.unplaced.push(Unplaced { session: session_ref(&s("h", None, 1)), reason: "r".into(), hidden: Some(true), extra: Map::new() });
        let now = vec![s("q", None, 1 + REOPEN_AFTER), s("h", None, 50)];
        assert!(grown_unplaced(&crew, &now).contains("codex:q"));
        assert!(!grown_unplaced(&crew, &now).contains("codex:h"));
        assert!(!known_sessions(&crew, Some(&now)).contains("codex:q"));
        assert!(known_sessions(&crew, None).contains("codex:q"));
        assert_eq!(hidden_sessions(&crew), HashSet::from(["codex:h".to_string()]));
        let dropped = drop_unplaced(&crew, &HashSet::from(["codex:q".to_string()]));
        assert_eq!(dropped.unplaced.len(), 1);
        assert_eq!(crew.unplaced.len(), 2);
    }

    #[test]
    fn unknown_keys_survive_a_round_trip() {
        let v = serde_json::json!({
            "version": 1, "updatedAt": "t", "future": {"a": 1},
            "members": [{"id": "m", "name": "Ada", "role": "r", "summary": "", "confidence": "high", "reason": "",
                "sessions": [{"tool": "codex", "id": "x", "userMessages": 1, "novel": true}],
                "createdAt": "", "updatedAt": "", "profile": {"rules": [], "notes": "", "approvedAt": "", "other": 2}, "badge": "x"}],
            "unplaced": []
        });
        let c: Crew = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&c).unwrap(), v);
    }
}
