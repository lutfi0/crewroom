//! Turns sessions into the text block the staffing model reads.
use crate::model::Session;
use once_cell::sync::Lazy;
use regex::Regex;

/// A session as the staffing model sees it. `ref_` (JSON `ref`) is a short handle so ids never leave the machine.
#[derive(Debug, Clone)]
pub struct DigestEntry {
    pub ref_: String,
    pub session: Session,
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DigestOptions {
    /// Upper bound for the whole digest, in characters. Prompts are shortened first to fit. Default 60000.
    pub max_chars: Option<usize>,
    /// Prompts per session. Default 3.
    pub max_prompts: Option<usize>,
}

static SLUG: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-z0-9]+(-[a-z0-9]+){2,}$").unwrap());

/// Sessions worth staffing: ones a person started and typed into.
pub fn staffable(sessions: &[Session]) -> Vec<&Session> {
    sessions.iter().filter(|s| s.kind == crate::model::SessionKind::Main && s.user_messages > 0).collect()
}

fn basename(dir: &str) -> &str {
    let t = dir.trim_end_matches(['\\', '/']);
    t.rsplit(['\\', '/']).next().unwrap_or("")
}

/// The folder name, unless it is a generated slug (Codex Work names folders after the first prompt).
/// Returns "-" when there is none.
/// The folder a conversation counts as working in, for grouping it with others: its first project
/// root, else where it ran. A tool's own scratch folder is not a project: conversations started
/// without one all run there and have nothing else in common.
pub fn project_dir(s: &Session) -> Option<&str> {
    if let Some(root) = s.workspace_roots.first().filter(|d| !d.is_empty()) {
        return Some(root);
    }
    let dir = s.cwd.as_deref().filter(|d| !d.is_empty())?;
    if dir.replace('\\', "/").to_lowercase().contains("/.zcode/workspace") {
        return None;
    }
    Some(dir)
}

pub fn folder_label(s: &Session) -> String {
    let Some(dir) = project_dir(s) else { return "-".into() };
    let name = basename(dir);
    if name.is_empty() || SLUG.is_match(name) {
        "-".into()
    } else {
        name.to_string()
    }
}

fn top_tools(s: &Session, n: usize) -> String {
    let mut v: Vec<(&String, &u32)> = s.tool_calls.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1));
    let out = v.into_iter().take(n).map(|(k, c)| format!("{k}\u{d7}{c}")).collect::<Vec<_>>().join(", ");
    if out.is_empty() {
        "none".into()
    } else {
        out
    }
}

fn day(s: &Option<String>) -> String {
    s.as_deref().map(|d| d.chars().take(10).collect()).unwrap_or_else(|| "?".into())
}

fn cut(p: &str, len: usize) -> String {
    if p.chars().count() > len {
        let mut c: String = p.chars().take(len).collect();
        c.push('\u{2026}');
        c
    } else {
        p.to_string()
    }
}

fn render(r: &str, s: &Session, prompt_len: usize, max_prompts: usize) -> String {
    let mut lines = vec![
        format!("### {r}"),
        format!(
            "tool: {} ({}) | folder: {} | {} to {} | typed messages: {}",
            s.tool.as_str(),
            s.origin.as_deref().unwrap_or("unknown"),
            folder_label(s),
            day(&s.started_at),
            day(&s.ended_at),
            s.user_messages
        ),
    ];
    if let Some(t) = s.title.as_deref().filter(|t| !t.is_empty()) {
        lines.push(format!("title: {t}"));
    }
    lines.push(format!("tools used: {}", top_tools(s, 5)));
    for p in s.prompts.iter().take(max_prompts) {
        lines.push(format!("- {}", cut(p, prompt_len)));
    }
    if let Some(recent) = s.recent_prompts.as_ref().filter(|r| !r.is_empty()) {
        lines.push("latest messages:".into());
        for p in recent {
            lines.push(format!("- {}", cut(p, prompt_len)));
        }
    }
    lines.join("\n")
}

/// Turns sessions into the text block the staffing model reads.
/// Only what the readers already keep goes in: titles, redacted prompt excerpts, folder names
/// (never full paths), tool counts and dates.
pub fn build_digest(sessions: &[Session], opts: DigestOptions) -> Vec<DigestEntry> {
    let max_chars = opts.max_chars.unwrap_or(60_000);
    let max_prompts = opts.max_prompts.unwrap_or(3);
    let list = staffable(sessions);
    let mut prompt_len = 300usize;
    loop {
        let entries: Vec<DigestEntry> = list
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let r = format!("s{}", i + 1);
                let text = render(&r, s, prompt_len, max_prompts);
                DigestEntry { ref_: r, session: (*s).clone(), text }
            })
            .collect();
        let total: usize = entries.iter().map(|e| e.text.chars().count() + 2).sum();
        if total <= max_chars || prompt_len <= 40 {
            return entries;
        }
        prompt_len = (prompt_len as f64 * 0.7).floor() as usize;
    }
}

pub fn digest_text(entries: &[DigestEntry]) -> String {
    entries.iter().map(|e| e.text.as_str()).collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SessionKind, ToolId};
    use crate::readers::common::empty_session;
    use std::path::Path;

    pub fn session(id: &str) -> Session {
        let mut s = empty_session(id, ToolId::ClaudeCode, Path::new(&format!("/x/{id}.jsonl")));
        s.user_messages = 3;
        s.started_at = Some(format!("2026-10-0{}T10:00:00Z", id.len()));
        s.title = Some(format!("Title {id}"));
        s.prompts = vec![format!("prompt for {id}")];
        s
    }

    #[test]
    fn keeps_only_sessions_a_person_typed_into() {
        let mut b = session("b");
        b.kind = SessionKind::Subagent;
        let mut c = session("c");
        c.kind = SessionKind::Reviewer;
        let mut d = session("d");
        d.user_messages = 0;
        let entries = build_digest(&[session("a"), b, c, d], DigestOptions::default());
        assert_eq!(entries.iter().map(|e| e.session.id.as_str()).collect::<Vec<_>>(), vec!["a"]);
        assert_eq!(entries[0].ref_, "s1");
    }

    #[test]
    fn shows_folder_names_never_full_paths_and_hides_generated_slugs() {
        let mut a = session("a");
        a.cwd = Some("C:\\Users\\someone\\Projects\\HarborGame".into());
        let mut b = session("b");
        b.workspace_roots = vec!["/home/x/work/fix-the-login-page-bug".into()];
        let text = digest_text(&build_digest(&[a, b], DigestOptions::default()));
        assert!(text.contains("folder: HarborGame"));
        assert!(!text.contains("Users"));
        assert!(!text.contains("fix-the-login-page-bug"));
        assert!(!text.contains("a.jsonl"));
    }

    #[test]
    fn shortens_prompts_to_fit_the_budget() {
        let long = "word ".repeat(200);
        let many: Vec<Session> = (0..40)
            .map(|i| {
                let mut s = session(&format!("s{i}"));
                s.prompts = vec![long.clone(), long.clone(), long.clone()];
                s
            })
            .collect();
        let text = digest_text(&build_digest(&many, DigestOptions { max_chars: Some(20_000), max_prompts: None }));
        assert!(text.chars().count() <= 20_000);
        assert!(text.contains('\u{2026}'));
    }
}
