//! Shared helpers for the unit tests of the staffing layer (a fixture and the small
//! builders the tests repeat).
use crate::model::{Session, ToolId};
use crate::readers::common::empty_session;
use crate::staff::crew::{session_ref, Confidence, CrewMember, MemberProfile};
use serde_json::Map;
use std::path::Path;

/// A session a person typed into: three messages, a title and one prompt, all named after `id`.
pub fn sess(id: &str, tool: ToolId) -> Session {
    let mut s = empty_session(id, tool, Path::new(&format!("/x/{id}")));
    s.user_messages = 3;
    s.title = Some(id.to_string());
    s.prompts = vec![id.to_string()];
    s
}

/// A session in a folder (cwd and workspace root).
pub fn sess_in(id: &str, tool: ToolId, cwd: &str) -> Session {
    let mut s = sess(id, tool);
    s.cwd = Some(cwd.to_string());
    s.workspace_roots = vec![cwd.to_string()];
    s
}

/// A freelancer holding the given sessions.
pub fn member(id: &str, sessions: &[Session]) -> CrewMember {
    CrewMember {
        id: id.to_string(),
        name: id.to_uppercase(),
        role: "r".into(),
        summary: String::new(),
        confidence: Confidence::High,
        reason: String::new(),
        sessions: sessions.iter().map(session_ref).collect(),
        created_at: String::new(),
        updated_at: String::new(),
        profile: None,
        extra: Map::new(),
    }
}

/// A member with an approved profile bound to a launcher id (`tool`), or none.
pub fn agent(id: &str, tool: Option<&str>, sessions: &[Session]) -> CrewMember {
    let mut m = member(id, sessions);
    let mut chars = id.chars();
    m.name = chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default() + chars.as_str();
    m.role = "App developer".into();
    m.summary = "Builds Notebook.".into();
    m.profile = Some(MemberProfile {
        rules: vec!["Never push.".into()],
        notes: "Halfway.".into(),
        approved_at: "2026-11-01T00:00:00Z".into(),
        tool: tool.map(str::to_string),
        persona: None,
        folders: None,
        changed_at: None,
        extra: Map::new(),
    });
    m
}
