//! Placing new sessions without any AI call.
use super::crew::{drop_unplaced, known_sessions, project_folder, ref_key, session_key, session_ref, Confidence, Crew, CrewMember};
use super::digest::staffable;
use super::native::accepts_tool;
use super::staffing::ApplyResult;
use crate::model::Session;
use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::{HashMap, HashSet};

/// Sessions with typed messages that the crew has not seen yet.
pub fn pending_sessions<'a>(crew: &Crew, sessions: &'a [Session]) -> Vec<&'a Session> {
    let known = known_sessions(crew, Some(sessions));
    staffable(sessions).into_iter().filter(|s| !known.contains(&session_key(s))).collect()
}

/// A folder counts as a member's project only after this many of their sessions were in it.
const MIN_FOLDER_SESSIONS: usize = 2;

/// Project folders each member has clearly worked in, from the crew file and the current scan.
/// One session is not enough: people often start unrelated chats from the same default folder.
fn member_folders(crew: &Crew, sessions: &[Session]) -> HashMap<String, HashMap<String, usize>> {
    let by_key: HashMap<String, &Session> = sessions.iter().map(|s| (session_key(s), s)).collect();
    let mut out = HashMap::new();
    for m in &crew.members {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for r in &m.sessions {
            let f = r.folder.clone().filter(|f| !f.is_empty()).or_else(|| by_key.get(&ref_key(r)).and_then(|s| project_folder(s)));
            if let Some(f) = f {
                *counts.entry(f).or_insert(0) += 1;
            }
        }
        out.insert(m.id.clone(), counts);
    }
    out
}

fn count(folders: &HashMap<String, HashMap<String, usize>>, member: &str, folder: &str) -> usize {
    folders.get(member).and_then(|c| c.get(folder)).copied().unwrap_or(0)
}

/// Places new sessions without any AI call when the answer is obvious: the session's project folder
/// belongs to exactly one crew member. A chat opened in a different tool on the same project goes
/// straight to that member's desk. Ambiguous ones are left for the AI.
pub fn quick_place(crew: &Crew, sessions: &[Session], now: Option<&str>) -> ApplyResult {
    let now = now.map(str::to_string).unwrap_or_else(super::crew::now_iso);
    let folders = member_folders(crew, sessions);
    let mut next = crew.clone();
    let mut assigned = 0usize;
    let mut placed_keys: HashSet<String> = HashSet::new();
    for s in pending_sessions(crew, sessions) {
        let Some(f) = project_folder(s) else { continue };
        // An agent only takes conversations from the AI it is bound to.
        let owners: Vec<usize> = (0..next.members.len())
            .filter(|&i| accepts_tool(&next.members[i], s.tool) && count(&folders, &next.members[i].id, &f) >= MIN_FOLDER_SESSIONS)
            .collect();
        // Someone else having worked in the folder even once makes it ambiguous.
        let touched = next.members.iter().filter(|m| count(&folders, &m.id, &f) > 0).count();
        if owners.len() != 1 || touched != 1 {
            continue;
        }
        let m = &mut next.members[owners[0]];
        m.sessions.push(session_ref(s));
        m.updated_at = now.clone();
        placed_keys.insert(session_key(s));
        assigned += 1;
    }
    next = drop_unplaced(&next, &placed_keys);
    ApplyResult {
        crew: if assigned > 0 {
            next.updated_at = now;
            next
        } else {
            crew.clone()
        },
        new_members: vec![],
        assigned,
        unplaced: 0,
        warnings: vec![],
    }
}

const NAMES_EN: [&str; 16] = ["Alex", "Sam", "Robin", "Jamie", "Riley", "Morgan", "Casey", "Taylor", "Jordan", "Quinn", "Avery", "Harper", "Rowan", "Blake", "Drew", "Charlie"];
const NAMES_TR: [&str; 16] = ["Deniz", "Ege", "Defne", "Aras", "Elif", "Kerem", "Selin", "Emre", "Nil", "Barış", "Ada", "Umut", "Derin", "Yiğit", "İpek", "Onur"];

/// The first names given to members no AI named, in the person's language ("Turkish" or anything else).
pub fn names_for(language: Option<&str>) -> &'static [&'static str; 16] {
    if language.map_or(false, |l| l.to_lowercase().contains("turk")) {
        &NAMES_TR
    } else {
        &NAMES_EN
    }
}

/// FNV-1a over UTF-16 code units, so a name stays the same for the same id.
fn hash(s: &str) -> u64 {
    let mut h: u32 = 2166136261;
    for c in s.encode_utf16() {
        h = (h ^ c as u32).wrapping_mul(16777619);
    }
    h as u64
}

static WORD_START: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?-u:\b)(?-u:\w)").unwrap());
static SEPARATORS: Lazy<Regex> = Lazy::new(|| Regex::new(r"[-_]+").unwrap());
static NOT_ID: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^a-z0-9]+").unwrap());

fn title(folder: &str) -> String {
    let spaced = SEPARATORS.replace_all(folder, " ");
    WORD_START.replace_all(&spaced, |c: &regex::Captures| c[0].to_uppercase()).into_owned()
}

/// Staffing without any AI tool: groups new sessions by project folder. Used when no supported CLI
/// is installed or all of them fail (for example every quota is used up). Sessions it cannot group
/// stay pending, so an AI can place them later.
pub fn folder_staff(crew: &Crew, sessions: &[Session], now: Option<&str>, language: Option<&str>) -> ApplyResult {
    let now = now.map(str::to_string).unwrap_or_else(super::crew::now_iso);
    let tr = language.map_or(false, |l| l.to_lowercase().contains("turk"));
    let names = names_for(language);
    let quick = quick_place(crew, sessions, Some(&now));
    let mut next = quick.crew.clone();
    let mut groups: Vec<(String, Vec<&Session>)> = vec![];
    for s in pending_sessions(&next, sessions) {
        let Some(f) = project_folder(s) else { continue };
        match groups.iter_mut().find(|(k, _)| *k == f) {
            Some((_, list)) => list.push(s),
            None => groups.push((f, vec![s])),
        }
    }
    let mut taken: HashSet<String> = next.members.iter().map(|m| m.id.clone()).collect();
    let mut used_names: HashSet<String> = next.members.iter().map(|m| m.name.clone()).collect();
    let mut new_members: Vec<String> = vec![];
    let mut assigned = quick.assigned;
    for (folder, list) in groups {
        let typed: u32 = list.iter().map(|s| s.user_messages).sum();
        if list.len() < 2 && typed < 15 {
            continue;
        }
        let h = hash(&folder);
        let mut name = names[(h % names.len() as u64) as usize].to_string();
        let mut i = 1u64;
        while used_names.contains(&name) {
            name = names[((h + i) % names.len() as u64) as usize].to_string();
            i += 1;
        }
        used_names.insert(name.clone());
        let base = NOT_ID.replace_all(&folder, "-").into_owned();
        let mut id = format!("{base}-crew");
        let mut n = 2;
        while taken.contains(&id) {
            id = format!("{base}-crew-{n}");
            n += 1;
        }
        taken.insert(id.clone());
        let t = title(&folder);
        let member = CrewMember {
            id: id.clone(),
            name,
            role: if tr { format!("{t} projesi") } else { format!("{t} project") },
            summary: if tr { format!("{t} projesi üzerinde çalışır.") } else { format!("Works on the {t} project.") },
            confidence: Confidence::Low,
            reason: if tr {
                "Proje klasörüne göre gruplandı, çünkü sohbetleri okuyacak bir yapay zekâ aracı kullanılmadı. Adını istediğin gibi değiştir.".into()
            } else {
                "Grouped by project folder because no AI tool was used to read the conversations. Rename freely.".into()
            },
            sessions: list.iter().map(|s| session_ref(s)).collect(),
            created_at: now.clone(),
            updated_at: now.clone(),
            profile: None,
            extra: Default::default(),
        };
        next.members.push(member);
        next = drop_unplaced(&next, &list.iter().map(|s| session_key(s)).collect());
        new_members.push(id);
        assigned += list.len();
    }
    ApplyResult {
        crew: if assigned > 0 {
            next.updated_at = now;
            next
        } else {
            crew.clone()
        },
        new_members,
        assigned,
        unplaced: 0,
        warnings: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ToolId;
    use crate::staff::crew::empty_crew;
    use crate::testutil::{member, sess_in};

    fn s(id: &str, tool: ToolId, cwd: &str) -> Session {
        sess_in(id, tool, cwd)
    }

    #[test]
    fn quick_place_goes_to_the_one_member_who_owns_the_folder() {
        let old = vec![s("o1", ToolId::Codex, "D:/P/Notebook"), s("o2", ToolId::Codex, "D:/P/Notebook")];
        let mut crew = empty_crew(None);
        crew.members = vec![member("ada", &old), member("bo", &[])];
        let mut all = old.clone();
        all.push(s("new", ToolId::ClaudeCode, "D:/P/Notebook"));
        all.push(s("other", ToolId::ClaudeCode, "D:/P/Elsewhere"));
        let r = quick_place(&crew, &all, Some("t"));
        assert_eq!(r.assigned, 1);
        assert_eq!(r.crew.members[0].sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["o1", "o2", "new"]);
        assert_eq!(r.crew.updated_at, "t");
        let none = quick_place(&crew, &old, Some("t"));
        assert_eq!(none.assigned, 0);
        assert_eq!(none.crew, crew);
    }

    #[test]
    fn quick_place_leaves_a_folder_two_members_touched_to_the_ai() {
        let a = vec![s("a1", ToolId::Codex, "D:/P/X"), s("a2", ToolId::Codex, "D:/P/X")];
        let b = vec![s("b1", ToolId::Codex, "D:/P/X")];
        let mut crew = empty_crew(None);
        crew.members = vec![member("ada", &a), member("bo", &b)];
        let mut all = [a, b].concat();
        all.push(s("new", ToolId::Codex, "D:/P/X"));
        assert_eq!(quick_place(&crew, &all, None).assigned, 0);
    }

    #[test]
    fn folder_staff_groups_by_project_folder() {
        let list = vec![s("a", ToolId::Codex, "D:/P/harbor-game"), s("b", ToolId::Codex, "D:/P/harbor-game"), s("c", ToolId::Codex, "D:/P/lonely")];
        let r = folder_staff(&empty_crew(None), &list, Some("t"), None);
        assert_eq!(r.new_members, vec!["harbor-game-crew"]);
        assert_eq!(r.assigned, 2);
        let m = &r.crew.members[0];
        assert_eq!((m.role.as_str(), m.summary.as_str()), ("Harbor Game project", "Works on the Harbor Game project."));
        assert_eq!(m.confidence, Confidence::Low);
        assert_eq!(m.sessions.len(), 2);
        let tr = folder_staff(&empty_crew(None), &list, Some("t"), Some("Turkish"));
        assert_eq!(tr.crew.members[0].role, "Harbor Game projesi");
        // The name is a stable function of the folder, taken from the list for the person's language.
        assert_eq!(r.crew.members[0].name, NAMES_EN[(hash("harbor-game") % 16) as usize]);
        assert_eq!(tr.crew.members[0].name, NAMES_TR[(hash("harbor-game") % 16) as usize]);
    }

    #[test]
    fn hash_matches_fnv1a() {
        // FNV-1a 32-bit of "a" is 0xe40c292c.
        assert_eq!(hash("a"), 0xe40c292c);
        assert_eq!(hash(""), 2166136261);
    }
}
