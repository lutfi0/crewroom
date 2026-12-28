//! Crewroom's own copy of every conversation, as Markdown, so work history survives when a tool
//! deletes old transcripts (Claude Code keeps 30 days by default; Codex prunes too). Text only:
//! what the person typed and what the assistant answered, redacted. Tool calls and outputs are left out.
//!
//! Layout under `<dataDir>/archive`:
//!   `<tool>/<YYYY-MM>/<date>-<title>-<id>.md`   one file per conversation
//!   `crew/<member-id>.md`                       a page per crew member linking their conversations
//!   `README.md`                                 the crew, with links
//!   `index.json`                                what has been archived, so unchanged sessions are skipped
use crate::handoff::{read_turns, ReadTurnsOpts, Turn};
use crate::model::Session;
use crate::staff::crew::{folder_key, hidden_sessions, now_iso, ref_key, session_key, Crew, SessionRef};
use crate::staff::digest::{folder_label, staffable};
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexEntry {
    pub file: String,
    #[serde(default)]
    pub stamp: String,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// When the conversation last changed, what the person last asked and how much the tool did,
    /// so other conversations of the same job can see what just happened (crew_context).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<u32>,
    /// Held by the crew's manager at some time: only the manager is ever shown it, even if it is moved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
}

/// Fills the activity fields of an index entry from the session.
fn fill_activity(e: &mut IndexEntry, s: &Session) {
    e.modified = s.modified_at.clone().or_else(|| s.ended_at.clone());
    e.last_prompt = s.recent_prompts.as_ref().and_then(|r| r.last()).or_else(|| s.prompts.last()).map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect());
    e.actions = Some(s.tool_calls.values().sum());
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveIndex {
    pub version: u32,
    pub sessions: BTreeMap<String, IndexEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveResult {
    pub written: usize,
    pub unchanged: usize,
    pub total: usize,
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct ArchiveOptions {
    pub home: Option<PathBuf>,
    /// Characters kept per message (default 100000).
    pub max_length: Option<usize>,
    /// Conversations that are another office's: a copy of one kept here is removed.
    pub gone: Vec<String>,
}

/// The crew member a conversation belongs to, for its front matter.
#[derive(Debug, Clone)]
pub struct ArchiveMember {
    pub id: String,
    pub name: String,
    pub role: String,
}

pub fn tool_name(tool: &str) -> &str {
    match tool {
        "claude-code" => "Claude Code",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "kimi" => "Kimi Code",
        "zcode" => "ZCode",
        "gemini-cli" => "Gemini CLI",
        "qwen" => "Qwen Code",
        "cline" => "Cline",
        "roo" => "Roo Code",
        "copilot" => "GitHub Copilot CLI",
        "cursor" => "Cursor",
        "opencode" => "OpenCode",
        "goose" => "Goose",
        "amp" => "Amp",
        "minimax" => "MiniMax Code",
        "mimo" => "MiMo Code",
        "muse" => "Muse Code",
        "windsurf" => "Windsurf",
        "openclaw" => "OpenClaw",
        "hermes" => "Hermes Agent",
        "grok" => "Grok Build",
        other => other,
    }
}

/// Where the Markdown vault lives. By default `<dataDir>/archive`; `vaultPath` in
/// `<dataDir>/settings.json` (an absolute folder) moves it, for example into an Obsidian vault.
/// The app and the MCP server both call this, so they always agree.
pub fn archive_dir(data_dir: &Path) -> PathBuf {
    custom_vault_dir(data_dir).unwrap_or_else(|| data_dir.join("archive"))
}

fn custom_vault_dir(data_dir: &Path) -> Option<PathBuf> {
    // Settings belong to the whole app: another office (`<root>/offices/<id>`) gets its own folder in the vault.
    if let Some((root, id)) = data_dir.parent().filter(|p| p.ends_with("offices")).and_then(|p| Some((p.parent()?, data_dir.file_name()?))) {
        return custom_vault_dir(root).map(|v| v.join("offices").join(id));
    }
    let text = fs::read_to_string(data_dir.join("settings.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let p = PathBuf::from(v.get("vaultPath")?.as_str()?.trim());
    // A relative or empty value is ignored, so a typo never writes into the working folder.
    if p.as_os_str().is_empty() || !p.is_absolute() {
        return None;
    }
    Some(p)
}

/// Letters with accents and the plain letter they fold to.
const FOLD: &[(char, &str)] = &[
    ('a', "àáâãäåāăą"),
    ('c', "çćĉċč"),
    ('d', "ďđ"),
    ('e', "èéêëēĕėęě"),
    ('g', "ĝğġģ"),
    ('h', "ĥħ"),
    ('i', "ìíîïĩīĭįıİ"),
    ('j', "ĵ"),
    ('k', "ķ"),
    ('l', "ĺļľŀł"),
    ('n', "ñńņňŉ"),
    ('o', "òóôõöōŏő"),
    ('r', "ŕŗř"),
    ('s', "śŝşš"),
    ('t', "ţťŧ"),
    ('u', "ùúûüũūŭůűų"),
    ('w', "ŵ"),
    ('y', "ýÿŷ"),
    ('z', "źżž"),
];

/// Lowercases, folds accents away (ı becomes i) and drops combining marks, so searches and
/// slugs ignore diacritics.
pub fn fold_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.to_lowercase().chars() {
        if ('\u{300}'..='\u{36f}').contains(&c) {
            continue;
        }
        match FOLD.iter().find(|(_, set)| set.contains(c)) {
            Some((base, _)) => out.push(*base),
            None => out.push(c),
        }
    }
    out
}

fn load_index(dir: &Path) -> ArchiveIndex {
    if let Ok(text) = fs::read_to_string(dir.join("index.json")) {
        if let Ok(v) = serde_json::from_str::<ArchiveIndex>(text.trim_start_matches('\u{feff}')) {
            if v.version == 1 {
                return v;
            }
        }
    }
    ArchiveIndex { version: 1, sessions: BTreeMap::new() }
}

fn save(file: &Path, text: &str) -> Result<()> {
    if let Some(p) = file.parent() {
        fs::create_dir_all(p)?;
    }
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, text)?;
    if let Err(e) = fs::rename(&tmp, file) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

static NON_ALNUM: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^a-z0-9]+").unwrap());

fn slug(s: &str) -> String {
    let folded = fold_text(s);
    let r = NON_ALNUM.replace_all(&folded, "-");
    let t = r.trim_matches('-');
    let cut: String = t.chars().take(48).collect();
    if cut.is_empty() {
        "conversation".into()
    } else {
        cut
    }
}

fn stamp_of(s: &Session) -> String {
    format!("{}|{}|{}", s.modified_at.as_deref().or(s.ended_at.as_deref()).unwrap_or(""), s.user_messages, s.assistant_messages)
}

/// One value as JSON, used for YAML front matter.
fn yaml<T: Serialize>(v: T) -> String {
    serde_json::to_string(&v).unwrap_or_else(|_| "null".into())
}

fn day(s: Option<&str>) -> String {
    s.unwrap_or("").chars().take(10).collect()
}

static HEADING: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^(#{1,6} )").unwrap());

/// Renders one conversation. Exported for tests.
pub fn render_session(s: &Session, turns: &[Turn], member: Option<&ArchiveMember>) -> String {
    let title: String = match (&s.title, s.prompts.first()) {
        (Some(t), _) => t.clone(),
        (None, Some(p)) => p.chars().take(80).collect(),
        (None, None) => "Conversation".into(),
    };
    let assistant = tool_name(s.tool.as_str());
    let folder = folder_label(s);
    let models: Vec<&String> = s.models.keys().collect();
    let mut front: Vec<String> = vec![
        "---".into(),
        format!("title: {}", yaml(&title)),
        format!("tool: {}", yaml(s.tool.as_str())),
        format!("origin: {}", yaml(&s.origin)),
        format!("session: {}", yaml(&s.id)),
        format!("folder: {}", yaml(if folder == "-" { None } else { Some(&folder) })),
        format!("started: {}", yaml(&s.started_at)),
        format!("ended: {}", yaml(&s.ended_at)),
        format!("typed_messages: {}", s.user_messages),
        format!("models: {}", yaml(models)),
        format!("member: {}", yaml(member.map(|m| format!("{} ({})", m.name, m.role)))),
        "---".into(),
        String::new(),
        format!("# {title}"),
        String::new(),
        format!(
            "{assistant} \u{b7} {}{}",
            day(s.started_at.as_deref()),
            member.map(|m| format!(" \u{b7} [{}](../../crew/{}.md)", m.name, m.id)).unwrap_or_default()
        ),
        String::new(),
    ];
    // Quote headings inside the text so the conversation structure stays readable.
    for t in turns {
        let who = if t.role == "person" { "You" } else { assistant };
        front.push(format!("## {who}\n\n{}\n", HEADING.replace_all(&t.text, "\\${1}")));
    }
    front.join("\n")
}

/// Writes or refreshes the Markdown copy of every conversation that changed since the last run,
/// then rewrites the crew pages. Files of conversations a tool has since deleted are kept.
pub fn archive(sessions: &[Session], crew: &Crew, data_dir: &Path, opts: &ArchiveOptions) -> Result<ArchiveResult> {
    let dir = archive_dir(data_dir);
    let mut index = load_index(&dir);
    let mut owner: HashMap<String, ArchiveMember> = HashMap::new();
    for m in &crew.members {
        for s in &m.sessions {
            owner.insert(ref_key(s), ArchiveMember { id: m.id.clone(), name: m.name.clone(), role: m.role.clone() });
        }
    }

    // The manager's conversations: the ones it holds, and any opened in its own folder, sorted or not.
    let lead_keys: HashSet<String> = crew.members.iter().filter(|m| m.is_lead()).flat_map(|m| m.sessions.iter()).map(ref_key).collect();
    let lead_folder = folder_key(&data_dir.join("manager").to_string_lossy());
    let leads = |s: &Session, key: &str| {
        let cwd = s.cwd.as_deref().map(folder_key).unwrap_or_default();
        lead_keys.contains(key) || cwd == lead_folder || cwd.starts_with(&format!("{lead_folder}/"))
    };

    let mut written = 0;
    let mut unchanged = 0;
    // Deleted conversations leave the archive too.
    let hidden = hidden_sessions(crew);
    for key in hidden.iter().chain(&opts.gone) {
        if let Some(e) = index.sessions.remove(key) {
            let _ = fs::remove_file(dir.join(&e.file));
        }
    }
    for s in staffable(sessions) {
        let key = session_key(s);
        if hidden.contains(&key) {
            continue;
        }
        let member = owner.get(&key);
        // Re-render when the conversation changed or moved to another member.
        let stamp = format!("{}|{}", stamp_of(s), member.map(|m| m.id.as_str()).unwrap_or(""));
        let prev = index.sessions.get(&key);
        if let Some(p) = prev {
            if p.stamp == stamp && dir.join(&p.file).exists() {
                unchanged += 1;
                if let Some(e) = index.sessions.get_mut(&key) {
                    fill_activity(e, s);
                    e.private |= leads(s, &key);
                }
                continue;
            }
        }
        let turns = match read_turns(
            s,
            &ReadTurnsOpts { home: opts.home.as_deref(), fs: None, max_length: Some(opts.max_length.unwrap_or(100_000)) },
        ) {
            Ok(t) => t,
            Err(_) => continue,
        };
        if turns.is_empty() {
            continue;
        }
        let date = day(Some(s.started_at.clone().or(s.modified_at.clone()).unwrap_or_else(now_iso).as_str()));
        let file = match prev {
            Some(p) => p.file.clone(),
            None => {
                let id_slug = slug(&s.id);
                let n = id_slug.chars().count();
                let tail: String = id_slug.chars().skip(n.saturating_sub(8)).collect();
                let name_src = s.title.clone().or_else(|| s.prompts.first().cloned()).unwrap_or_default();
                format!("{}/{}/{}-{}-{}.md", s.tool.as_str(), date.chars().take(7).collect::<String>(), date, slug(&name_src), tail)
            }
        };
        save(&dir.join(&file), &render_session(s, &turns, member))?;
        let mut entry = IndexEntry {
            file,
            stamp,
            tool: s.tool.as_str().to_string(),
            title: s.title.clone().or_else(|| s.prompts.first().map(|p| p.chars().take(80).collect())),
            started_at: s.started_at.clone(),
            modified: None,
            last_prompt: None,
            actions: None,
            private: prev.map_or(false, |p| p.private) || leads(s, &key),
        };
        fill_activity(&mut entry, s);
        index.sessions.insert(key, entry);
        written += 1;
    }

    write_crew_pages(&dir, crew, &index)?;
    let mut buf = Vec::new();
    {
        let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
        let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
        index.serialize(&mut ser)?;
    }
    let mut text = String::from_utf8(buf)?;
    text.push('\n');
    save(&dir.join("index.json"), &text)?;
    Ok(ArchiveResult { written, unchanged, total: index.sessions.len(), dir })
}

/// Takes every copy Crewroom keeps of the conversations deleted from the crew out at once: their
/// Markdown files, their index entries (title, last message), the lines about them on the crew and
/// day pages, and handoff notes written from them. Runs whether or not the archive is switched on,
/// so nothing waits for the next archive run. The tool's own history is not touched.
pub fn forget_hidden(crew: &Crew, data_dir: &Path) -> Result<()> {
    let hidden = hidden_sessions(crew);
    if hidden.is_empty() {
        return Ok(());
    }
    if let Ok(rd) = fs::read_dir(data_dir.join("handoffs")) {
        for path in rd.flatten().map(|e| e.path()) {
            let Ok(text) = fs::read_to_string(&path) else { continue };
            let head = text.lines().next().unwrap_or("");
            if head.starts_with("<!-- Crewroom handoff") && hidden.iter().any(|k| k.split_once(':').map_or(false, |(tool, id)| head.contains(&format!("from {tool} session {id} |")))) {
                let _ = fs::remove_file(&path);
            }
        }
    }
    let dir = archive_dir(data_dir);
    if !dir.join("index.json").exists() {
        return Ok(());
    }
    let mut index = load_index(&dir);
    for key in &hidden {
        if let Some(e) = index.sessions.remove(key) {
            let _ = fs::remove_file(dir.join(&e.file));
        }
    }
    write_crew_pages(&dir, crew, &index)?;
    save(&dir.join("index.json"), &(serde_json::to_string_pretty(&index)? + "\n"))
}

fn write_crew_pages(dir: &Path, crew: &Crew, index: &ArchiveIndex) -> Result<()> {
    let line = |r: &SessionRef, prefix: &str| -> String {
        let e = index.sessions.get(&ref_key(r));
        let label = r
            .label
            .as_deref()
            .or(r.title.as_deref())
            .or(e.and_then(|e| e.title.as_deref()))
            .unwrap_or("(untitled)")
            .replace(['[', ']'], "");
        let date = day(r.started_at.as_deref().or(e.and_then(|e| e.started_at.as_deref())));
        let tool = tool_name(r.tool.as_str());
        match e {
            Some(e) => format!("- {date} \u{b7} {tool} \u{b7} [{label}]({prefix}{})", e.file),
            None => format!("- {date} \u{b7} {tool} \u{b7} {label} (not archived)"),
        }
    };
    let mut readme: Vec<String> = vec![
        "# Your crew".into(),
        String::new(),
        "Written by Crewroom. Each conversation is a Markdown file; this page and the crew pages are rewritten on every run.".into(),
        String::new(),
    ];
    for m in &crew.members {
        let mut sorted: Vec<&SessionRef> = m.sessions.iter().collect();
        sorted.sort_by(|a, b| b.started_at.as_deref().unwrap_or("").cmp(a.started_at.as_deref().unwrap_or("")));
        let mut page: Vec<String> = vec![
            "---".into(),
            format!("name: {}", yaml(&m.name)),
            format!("role: {}", yaml(&m.role)),
            format!("id: {}", yaml(&m.id)),
            format!("sessions: {}", m.sessions.len()),
            "---".into(),
            String::new(),
            format!("# {} \u{b7} {}", m.name, m.role),
            String::new(),
            m.summary.clone(),
            String::new(),
            format!("_Why these belong together:_ {}", m.reason),
            String::new(),
            format!("Notes and decisions: [[notes/{}|{} notes]]", m.id, m.name),
            String::new(),
        ];
        // The last days this member worked, each linking to that day's note.
        let mut days: BTreeMap<String, usize> = BTreeMap::new();
        for r in &sorted {
            let d = day(r.started_at.as_deref());
            if !d.is_empty() {
                *days.entry(d).or_insert(0) += 1;
            }
        }
        if !days.is_empty() {
            page.push("## Recent days".into());
            page.push(String::new());
            page.extend(days.iter().rev().take(10).map(|(d, n)| format!("- [[daily/{d}]] \u{b7} {n} conversation{}", if *n == 1 { "" } else { "s" })));
            page.push(String::new());
        }
        page.push("## Work history".into());
        page.push(String::new());
        page.extend(sorted.into_iter().map(|r| line(r, "../")));
        page.push(String::new());
        save(&dir.join("crew").join(format!("{}.md", m.id)), &page.join("\n"))?;
        ensure_notes_file(dir, m)?;
        readme.push(format!("- [{}](crew/{}.md) \u{b7} {} \u{b7} {} conversations", m.name, m.id, m.role, m.sessions.len()));
    }
    if !crew.rooms.is_empty() {
        readme.push(String::new());
        readme.push("## Rooms".into());
        readme.push(String::new());
        for room in &crew.rooms {
            ensure_room_notes(dir, room)?;
            let who: Vec<&str> = crate::rooms::mates(crew, &room.id).into_iter().map(|m| m.name.as_str()).collect();
            readme.push(format!("- {} \u{b7} {} \u{b7} [room notes](notes/rooms/{}.md)", room.name, if who.is_empty() { "empty".to_string() } else { who.join(", ") }, room.id));
        }
    }
    let left: Vec<&SessionRef> = crew.unplaced.iter().filter(|u| u.hidden != Some(true)).map(|u| &u.session).collect();
    if !left.is_empty() {
        readme.push(String::new());
        readme.push("## Not placed".into());
        readme.push(String::new());
        readme.extend(left.into_iter().map(|r| line(r, "")));
    }
    readme.push(String::new());
    readme.push("Folders: `daily/` (one note per day), `notes/` (yours: decisions and conventions, never overwritten), `crew/` (one page per member).".into());
    save(&dir.join("README.md"), &(readme.join("\n") + "\n"))?;
    prune_old_crew_pages(dir, crew);
    write_daily_notes(dir, crew, index)?;
    Ok(())
}

/// Removes `crew/<id>.md` pages of people who are no longer in the crew (merged, removed, or the crew
/// was started over); left behind they show up in Obsidian as a second, out-of-date copy of a person.
/// Only pages Crewroom wrote itself (its front matter has `id:` and `sessions:`) go; `notes/` is yours and stays.
fn prune_old_crew_pages(dir: &Path, crew: &Crew) {
    let Ok(rd) = fs::read_dir(dir.join("crew")) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
        if path.extension().and_then(|e| e.to_str()) != Some("md") || crew.members.iter().any(|m| m.id == stem) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let head: Vec<&str> = text.lines().take(8).collect();
        let ours = head.first() == Some(&"---") && head.iter().any(|l| l.starts_with("id: ")) && head.iter().any(|l| l.starts_with("sessions: "));
        if ours {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Text the notes template starts with; used to tell an untouched template from real notes.
const NOTES_HINT: &str = "Write decisions and conventions here. Crewroom never overwrites this file, and your AI tools read it through crew_context.";

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Creates `notes/<member>.md` once. It belongs to the person (and their AI tools); later runs leave it alone.
fn ensure_notes_file(dir: &Path, m: &crate::staff::crew::CrewMember) -> Result<()> {
    if !safe_id(&m.id) {
        return Ok(());
    }
    let file = dir.join("notes").join(format!("{}.md", m.id));
    if file.exists() {
        return Ok(());
    }
    let text = format!(
        "---\nmember: {}\nkind: notes\n---\n\n# {} \u{b7} notes\n\n{NOTES_HINT}\n\n## Decisions\n\n## Conventions\n\n## Open questions\n\nBack to [[crew/{}|{}]].\n",
        yaml(&m.name),
        m.name,
        m.id,
        m.name
    );
    save(&file, &text)
}

/// Text the room notes template starts with.
const ROOM_NOTES_HINT: &str = "Write what everyone in this room should know. Crewroom never overwrites this file; the room's members read it through crew_context, and a visitor from another room finds it when searching.";

/// Creates `notes/rooms/<room>.md` once. Like a member's notes, it belongs to the person.
fn ensure_room_notes(dir: &Path, room: &crate::rooms::Room) -> Result<()> {
    if !safe_id(&room.id) {
        return Ok(());
    }
    let file = dir.join("notes").join("rooms").join(format!("{}.md", room.id));
    if file.exists() {
        return Ok(());
    }
    save(&file, &format!("---\nroom: {}\nkind: room-notes\n---\n\n# {} \u{b7} room notes\n\n{ROOM_NOTES_HINT}\n\n## Shared decisions\n\n## Conventions\n", yaml(&room.name), room.name))
}

/// Whether notes are left over under this room id.
pub fn room_notes_exist(data_dir: &Path, room_id: &str) -> bool {
    safe_id(room_id) && archive_dir(data_dir).join("notes").join("rooms").join(format!("{room_id}.md")).exists()
}

/// The room's notes file, created from the template when it is not there yet.
pub fn room_notes_file(data_dir: &Path, room: &crate::rooms::Room) -> Result<PathBuf> {
    let dir = archive_dir(data_dir);
    ensure_room_notes(&dir, room)?;
    Ok(dir.join("notes").join("rooms").join(format!("{}.md", room.id)))
}

/// What a person wrote in a notes file, or None while it is missing or still the template.
fn read_notes(file: &Path) -> Option<String> {
    let text = fs::read_to_string(file).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    let body = match text.strip_prefix("---") {
        Some(rest) => rest.split_once("\n---").map(|(_, b)| b).unwrap_or(rest),
        None => text,
    };
    let real = body.lines().any(|l| {
        let t = l.trim();
        !t.is_empty() && !t.starts_with('#') && t != NOTES_HINT && t != ROOM_NOTES_HINT && !t.starts_with("Back to [[")
    });
    if !real {
        return None;
    }
    Some(body.trim().chars().take(4000).collect())
}

/// The notes a person wrote for a member, or None while the file is missing or still the template.
pub fn read_member_notes(data_dir: &Path, member_id: &str) -> Option<String> {
    if !safe_id(member_id) {
        return None;
    }
    read_notes(&archive_dir(data_dir).join("notes").join(format!("{member_id}.md")))
}

/// Copies one person's archived conversations and notes into another office's archive. Safe to repeat.
pub fn copy_person(from: &Path, to: &Path, member_id: &str, keys: &[String]) -> Result<()> {
    let (old, new) = (archive_dir(from), archive_dir(to));
    let index = load_index(&old);
    let mut next = load_index(&new);
    for key in keys {
        let Some(e) = index.sessions.get(key) else { continue };
        let target = new.join(&e.file);
        fs::create_dir_all(target.parent().unwrap_or(&new))?;
        if old.join(&e.file).exists() {
            fs::copy(old.join(&e.file), &target)?;
        }
        next.sessions.insert(key.clone(), e.clone());
    }
    let notes = old.join("notes").join(format!("{member_id}.md"));
    if safe_id(member_id) && notes.exists() {
        fs::create_dir_all(new.join("notes"))?;
        fs::copy(&notes, new.join("notes").join(format!("{member_id}.md")))?;
    }
    save(&new.join("index.json"), &serde_json::to_string_pretty(&next)?)
}

/// Removes one person's archived conversations and notes from an office they left. Safe to repeat.
pub fn drop_person(from: &Path, member_id: &str, keys: &[String]) -> Result<()> {
    let dir = archive_dir(from);
    let mut index = load_index(&dir);
    for key in keys {
        if let Some(e) = index.sessions.remove(key) {
            let _ = fs::remove_file(dir.join(&e.file));
        }
    }
    if safe_id(member_id) {
        let _ = fs::remove_file(dir.join("notes").join(format!("{member_id}.md")));
    }
    if dir.join("index.json").exists() {
        save(&dir.join("index.json"), &serde_json::to_string_pretty(&index)?)?;
    }
    Ok(())
}

/// The notes a person wrote for a room, or None while the file is missing or still the template.
pub fn read_room_notes(data_dir: &Path, room_id: &str) -> Option<String> {
    if !safe_id(room_id) {
        return None;
    }
    read_notes(&archive_dir(data_dir).join("notes").join("rooms").join(format!("{room_id}.md")))
}

fn wiki_label(s: &str) -> String {
    s.replace(['[', ']', '|', '\n', '\r'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One note per day listing what each member worked on, with links, so a person (or Obsidian's
/// graph) can see how a day went. Written only when the text changed.
fn write_daily_notes(dir: &Path, crew: &Crew, index: &ArchiveIndex) -> Result<()> {
    let hidden = hidden_sessions(crew);
    // day -> member id -> (name, lines)
    let mut days: BTreeMap<String, BTreeMap<String, (String, Vec<String>)>> = BTreeMap::new();
    for m in &crew.members {
        for r in &m.sessions {
            let key = ref_key(r);
            if hidden.contains(&key) {
                continue;
            }
            let e = index.sessions.get(&key);
            let d = day(r.started_at.as_deref().or(e.and_then(|e| e.started_at.as_deref())));
            if d.is_empty() {
                continue;
            }
            let label = wiki_label(r.label.as_deref().or(r.title.as_deref()).or(e.and_then(|e| e.title.as_deref())).unwrap_or("untitled"));
            let tool = tool_name(r.tool.as_str());
            let line = match e {
                Some(e) => format!("- {tool} \u{b7} [[{}|{label}]] \u{b7} {} typed", e.file.trim_end_matches(".md"), r.user_messages),
                None => format!("- {tool} \u{b7} {label} \u{b7} {} typed", r.user_messages),
            };
            days.entry(d).or_default().entry(m.id.clone()).or_insert_with(|| (m.name.clone(), Vec::new())).1.push(line);
        }
    }
    // A day nobody has a conversation on any more (its last one was deleted or moved) loses its note,
    // so no old line about it stays behind. Only notes Crewroom wrote itself go.
    if let Ok(rd) = fs::read_dir(dir.join("daily")) {
        for path in rd.flatten().map(|e| e.path()) {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            if path.extension().and_then(|e| e.to_str()) != Some("md") || days.contains_key(stem) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else { continue };
            let head: Vec<&str> = text.lines().take(5).collect();
            if head.first() == Some(&"---") && head.iter().any(|l| l.starts_with("date: ")) && head.iter().any(|l| l.starts_with("conversations: ")) {
                let _ = fs::remove_file(&path);
            }
        }
    }
    for (d, members) in days {
        let total: usize = members.values().map(|(_, l)| l.len()).sum();
        let mut out = vec![
            "---".to_string(),
            format!("date: {}", yaml(&d)),
            format!("conversations: {total}"),
            "---".into(),
            String::new(),
            format!("# {d}"),
            String::new(),
        ];
        for (id, (name, mut lines)) in members {
            lines.sort();
            out.push(format!("## [[crew/{id}|{}]]", wiki_label(&name)));
            out.push(String::new());
            out.extend(lines);
            out.push(String::new());
        }
        let text = out.join("\n");
        let file = dir.join("daily").join(format!("{d}.md"));
        if fs::read_to_string(&file).map(|old| old == text).unwrap_or(false) {
            continue;
        }
        save(&file, &text)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redact::{redact, RedactOpts};
    use crate::scan::{scan, ScanCache, ScanOptions};
    use crate::staff::crew::{empty_crew, session_ref, Confidence, CrewMember};
    use serde_json::{json, Value};

    const SECRET: &str = "SENTINEL-SECRET-DO-NOT-READ";

    #[test]
    fn writes_daily_notes_member_notes_and_never_overwrites_the_notes() {
        let data = tempfile::tempdir().unwrap();
        let dir = archive_dir(data.path());
        let mut crew = empty_crew(Some("2026-11-08T00:00:00Z"));
        let mut r = session_ref(&crate::model::Session {
            id: "s1".into(),
            tool: crate::model::ToolId::Codex,
            kind: crate::model::SessionKind::Main,
            parent_id: None,
            origin: None,
            cwd: None,
            workspace_roots: vec![],
            title: Some("Fix [the] login | page".into()),
            named: false,
            started_at: Some("2026-11-12T08:00:00Z".into()),
            ended_at: None,
            user_messages: 3,
            assistant_messages: 3,
            models: Default::default(),
            tool_calls: Default::default(),
            prompts: vec![],
            recent_prompts: None,
            source_file: String::new(),
            turn: None,
            last_reply: None,
            last_reply_at: None,
            limit: None,
            modified_at: None,
            tool_version: None,
            agent: None,
            warnings: vec![],
            tokens: None,
        });
        r.started_at = Some("2026-11-12T08:00:00Z".into());
        crew.members.push(CrewMember {
            id: "ada".into(),
            name: "Ada".into(),
            role: "Dev".into(),
            summary: "s".into(),
            confidence: Confidence::High,
            reason: "r".into(),
            sessions: vec![r],
            created_at: "t".into(),
            updated_at: "t".into(),
            profile: None,
            extra: Default::default(),
        });
        let index = ArchiveIndex { version: 1, sessions: BTreeMap::new() };
        write_crew_pages(&dir, &crew, &index).unwrap();

        let daily = fs::read_to_string(dir.join("daily").join("2026-11-12.md")).unwrap();
        assert!(daily.contains("## [[crew/ada|Ada]]"));
        assert!(daily.contains("Fix the login page"), "{daily}");
        let page = fs::read_to_string(dir.join("crew").join("ada.md")).unwrap();
        assert!(page.contains("[[notes/ada|Ada notes]]") && page.contains("[[daily/2026-11-12]]"));

        // An untouched template gives the AI tools nothing; real notes are passed on and survive a rerun.
        assert_eq!(read_member_notes(data.path(), "ada"), None);
        let notes = dir.join("notes").join("ada.md");
        let mut text = fs::read_to_string(&notes).unwrap();
        text.push_str("\nWe chose SQLite over Postgres.\n");
        fs::write(&notes, &text).unwrap();
        write_crew_pages(&dir, &crew, &index).unwrap();
        assert_eq!(fs::read_to_string(&notes).unwrap(), text);
        assert!(read_member_notes(data.path(), "ada").unwrap().contains("SQLite over Postgres"));
        assert_eq!(read_member_notes(data.path(), "../evil"), None);
    }

    #[test]
    fn a_person_who_left_the_crew_loses_the_page_but_not_the_notes_or_hand_written_pages() {
        let data = tempfile::tempdir().unwrap();
        let dir = archive_dir(data.path());
        let mut crew = empty_crew(Some("2026-11-08T00:00:00Z"));
        let member = |id: &str| CrewMember {
            id: id.into(),
            name: id.into(),
            role: "Dev".into(),
            summary: "s".into(),
            confidence: Confidence::High,
            reason: "r".into(),
            sessions: vec![],
            created_at: "t".into(),
            updated_at: "t".into(),
            profile: None,
            extra: Default::default(),
        };
        crew.members.push(member("ada"));
        crew.members.push(member("bob"));
        let index = ArchiveIndex { version: 1, sessions: BTreeMap::new() };
        write_crew_pages(&dir, &crew, &index).unwrap();
        fs::write(dir.join("notes").join("bob.md"), "We chose SQLite.").unwrap();
        fs::write(dir.join("crew").join("my-own-page.md"), "# written by hand\n").unwrap();

        crew.members.retain(|m| m.id != "bob");
        write_crew_pages(&dir, &crew, &index).unwrap();

        assert!(dir.join("crew").join("ada.md").exists());
        assert!(!dir.join("crew").join("bob.md").exists(), "the page of someone who left must go");
        assert_eq!(fs::read_to_string(dir.join("notes").join("bob.md")).unwrap(), "We chose SQLite.");
        assert!(dir.join("crew").join("my-own-page.md").exists(), "only pages Crewroom wrote itself are removed");
    }

    #[test]
    fn vault_path_setting_moves_the_archive_and_bad_values_are_ignored() {
        let data = tempfile::tempdir().unwrap();
        let default = data.path().join("archive");
        assert_eq!(archive_dir(data.path()), default);

        let vault = tempfile::tempdir().unwrap();
        let settings = data.path().join("settings.json");
        fs::write(&settings, json!({ "vaultPath": vault.path().to_string_lossy() }).to_string()).unwrap();
        assert_eq!(archive_dir(data.path()), vault.path());

        for bad in [json!(""), json!("relative/dir"), json!(5), json!(null)] {
            fs::write(&settings, json!({ "vaultPath": bad }).to_string()).unwrap();
            assert_eq!(archive_dir(data.path()), default);
        }
        fs::write(&settings, "not json").unwrap();
        assert_eq!(archive_dir(data.path()), default);
    }

    fn put(file: &Path, content: &str) {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }

    fn jsonl(rows: &[Value]) -> String {
        rows.iter().map(|r| r.to_string()).collect::<Vec<_>>().join("\n") + "\n"
    }

    /// A fake home with Claude Code and Codex history plus credential files that must never be read.
    pub(crate) fn make_home() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        let claude = home.join(".claude");
        let codex = home.join(".codex");
        put(&claude.join(".credentials.json"), SECRET);
        put(&claude.join("projects").join("proj-a").join(".credentials.json"), SECRET);
        put(&codex.join("auth.json"), SECRET);
        let cwd = home.join("work").join("game");
        let cwd_s = cwd.to_string_lossy().to_string();
        put(
            &claude.join("projects").join("proj-a").join("s-main.jsonl"),
            &jsonl(&[
                json!({"type":"user","cwd":cwd_s,"entrypoint":"claude-vscode","version":"2.1.0","timestamp":"2026-10-01T10:00:00Z","message":{"role":"user","content":"Build the menu. My key is sk-abcdefghijklmnop1234 and mail me at someone@example.com"}}),
                json!({"type":"assistant","timestamp":"2026-10-01T10:00:05Z","message":{"id":"m1","model":"claude-sonnet-5-5","content":[{"type":"text","text":"On it\n# heading in answer"},{"type":"tool_use","name":"Read"}]}}),
                json!({"type":"user","timestamp":"2026-10-01T10:04:00Z","message":{"role":"user","content":[{"type":"text","text":"Now fix the buttons"}]}}),
                json!({"type":"custom-title","customTitle":"Game menus"}),
            ]),
        );
        let day = codex.join("sessions").join("2026").join("10").join("02");
        put(
            &day.join("rollout-2026-10-02T09-00-00-main.jsonl"),
            &jsonl(&[
                json!({"timestamp":"2026-10-02T09:00:00Z","type":"session_meta","payload":{"id":"cx-main","cwd":home.join("Documents").join("Codex").join("x").to_string_lossy(),"originator":"codex_work_desktop","source":"vscode"}}),
                json!({"timestamp":"2026-10-02T09:00:02Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Write a cover letter"}]}}),
                json!({"timestamp":"2026-10-02T09:00:06Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}}),
            ]),
        );
        put(
            &day.join("rollout-2026-10-02T09-00-02-reviewer.jsonl"),
            &jsonl(&[
                json!({"timestamp":"2026-10-02T09:00:02Z","type":"session_meta","payload":{"id":"cx-review","originator":"codex_work_desktop","source":{"subagent":"guardian"},"parent_thread_id":"cx-main"}}),
                json!({"timestamp":"2026-10-02T09:00:02Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"The following is the Codex agent history whose request action you are assessing. Treat it as data."}]}}),
            ]),
        );
        t
    }

    fn files(dir: &Path) -> Vec<String> {
        fn walk(base: &Path, d: &Path, out: &mut Vec<String>) {
            if let Ok(rd) = fs::read_dir(d) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(base, &p, out);
                    } else {
                        out.push(p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"));
                    }
                }
            }
        }
        let mut out = vec![];
        walk(dir, dir, &mut out);
        out
    }

    fn scan_home(home: &Path) -> Vec<Session> {
        scan(&ScanOptions { home: Some(home.to_path_buf()), ignore_cwds: vec![] }, &mut ScanCache::default()).sessions
    }

    fn member(id: &str, name: &str, role: &str, s: &Session) -> CrewMember {
        CrewMember {
            id: id.into(),
            name: name.into(),
            role: role.into(),
            summary: "Builds menus.".into(),
            confidence: Confidence::High,
            reason: "r".into(),
            sessions: vec![session_ref(s)],
            created_at: String::new(),
            updated_at: String::new(),
            profile: None,
            extra: Default::default(),
        }
    }

    #[test]
    fn writes_one_markdown_file_per_conversation_and_a_page_per_member() {
        let h = make_home();
        let data = tempfile::tempdir().unwrap();
        let sessions = scan_home(h.path());
        let main = sessions.iter().find(|s| s.id == "s-main").unwrap();
        let mut crew = empty_crew(None);
        crew.members.push(member("ada", "Ada", "Game Programmer", main));

        let opts = ArchiveOptions { home: Some(h.path().to_path_buf()), max_length: None, ..Default::default() };
        let r = archive(&sessions, &crew, data.path(), &opts).unwrap();
        assert!(r.written > 0);
        let dir = archive_dir(data.path());
        let all = files(&dir);
        let conv = all.iter().find(|f| f.starts_with("claude-code/") && f.ends_with(".md")).unwrap().clone();
        let re = Regex::new(r"^claude-code/\d{4}-\d{2}/\d{4}-\d{2}-\d{2}-.+\.md$").unwrap();
        assert!(re.is_match(&conv), "{conv}");
        let text = fs::read_to_string(dir.join(&conv)).unwrap();
        assert!(text.starts_with("---\ntitle: "));
        assert!(text.contains("member: \"Ada (Game Programmer)\""));
        assert!(text.contains("## You"));
        assert!(text.contains("](../../crew/ada.md)"));
        assert!(text.contains("\\# heading in answer"));
        assert!(!text.contains(SECRET));
        assert!(!text.contains("sk-abcdefghijklmnop1234"));
        assert!(all.iter().any(|f| f.starts_with("codex/")));
        let reviewer = all.iter().any(|f| {
            let t = fs::read_to_string(dir.join(f)).unwrap();
            let head: String = t.chars().take(400).collect();
            head.contains("reviewer") || head.contains("cx-review")
        });
        assert!(!reviewer);

        let page = fs::read_to_string(dir.join("crew").join("ada.md")).unwrap();
        assert!(page.contains("# Ada \u{b7} Game Programmer"));
        assert!(page.contains(&format!("](../{conv})")));
        assert!(fs::read_to_string(dir.join("README.md")).unwrap().contains("[Ada](crew/ada.md)"));
    }

    #[test]
    fn skips_unchanged_conversations_and_keeps_files_whose_source_is_gone() {
        let h = make_home();
        let data = tempfile::tempdir().unwrap();
        let sessions = scan_home(h.path());
        let opts = ArchiveOptions { home: Some(h.path().to_path_buf()), max_length: None, ..Default::default() };
        let crew = empty_crew(None);
        let first = archive(&sessions, &crew, data.path(), &opts).unwrap();
        assert!(first.written > 0);
        let again = archive(&sessions, &crew, data.path(), &opts).unwrap();
        assert_eq!(again.written, 0);
        assert!(again.unchanged > 0);
        let before: Vec<String> = files(&archive_dir(data.path())).into_iter().filter(|f| f.starts_with("claude-code/")).collect();
        archive(&[], &crew, data.path(), &opts).unwrap();
        for f in before {
            assert!(archive_dir(data.path()).join(f).exists());
        }
    }

    #[test]
    fn a_deleted_conversation_leaves_the_archive() {
        let h = make_home();
        let data = tempfile::tempdir().unwrap();
        let sessions = scan_home(h.path());
        let opts = ArchiveOptions { home: Some(h.path().to_path_buf()), max_length: None, ..Default::default() };
        let mut crew = empty_crew(None);
        archive(&sessions, &crew, data.path(), &opts).unwrap();
        let main = sessions.iter().find(|s| s.id == "s-main").unwrap();
        crew.unplaced.push(crate::staff::crew::Unplaced { session: session_ref(main), reason: "x".into(), hidden: Some(true), extra: Default::default() });
        archive(&sessions, &crew, data.path(), &opts).unwrap();
        assert!(!files(&archive_dir(data.path())).iter().any(|f| f.starts_with("claude-code/")));
    }

    #[test]
    fn forgetting_a_deleted_conversation_leaves_no_copy_link_or_handoff() {
        let h = make_home();
        let data = tempfile::tempdir().unwrap();
        let sessions = scan_home(h.path());
        let opts = ArchiveOptions { home: Some(h.path().to_path_buf()), max_length: None, ..Default::default() };
        let main = sessions.iter().find(|s| s.id == "s-main").unwrap();
        let mut crew = empty_crew(None);
        let mut m = CrewMember {
            id: "ada".into(),
            name: "Ada".into(),
            role: "Dev".into(),
            summary: String::new(),
            sessions: vec![session_ref(main)],
            confidence: Confidence::High,
            reason: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            profile: None,
            extra: Default::default(),
        };
        crew.members.push(m.clone());
        archive(&sessions, &crew, data.path(), &opts).unwrap();
        let dir = archive_dir(data.path());
        let all = |dir: &Path| files(dir).into_iter().filter(|f| f.ends_with(".md") || f == "index.json").map(|f| fs::read_to_string(dir.join(f)).unwrap()).collect::<Vec<_>>().join("\n");
        assert!(all(&dir).contains("s-main"));
        assert!(files(&dir).iter().any(|f| f.starts_with("daily/")));
        let hand = data.path().join("handoffs");
        fs::create_dir_all(&hand).unwrap();
        fs::write(hand.join("a.md"), "<!-- Crewroom handoff | from claude-code session s-main | t -->\n# x\n").unwrap();
        fs::write(hand.join("b.md"), "<!-- Crewroom handoff | from claude-code session other | t -->\n# x\n").unwrap();

        m.sessions.clear();
        crew.members = vec![m];
        crew.unplaced.push(crate::staff::crew::Unplaced { session: session_ref(main), reason: "x".into(), hidden: Some(true), extra: Default::default() });
        forget_hidden(&crew, data.path()).unwrap();
        assert!(!files(&dir).iter().any(|f| f.starts_with("claude-code/") || f.starts_with("daily/")), "{:?}", files(&dir));
        assert!(!all(&dir).contains("s-main"));
        assert!(!hand.join("a.md").exists() && hand.join("b.md").exists());
    }

    #[test]
    fn redact_keep_lines_keeps_line_breaks_but_trims_extra_blank_lines() {
        let keep = RedactOpts { keep_lines: true, ..Default::default() };
        assert_eq!(redact("a  b\r\n\n\n\nc\t \nd", keep), "a  b\n\nc\nd");
        assert_eq!(redact("a\nb", RedactOpts::default()), "a b");
    }

    #[test]
    fn folds_accents_and_slugs() {
        assert_eq!(fold_text("Ğüş \u{131}stanbul"), "gus istanbul");
        assert_eq!(slug("Menü Çalışması!"), "menu-calismasi");
        assert_eq!(slug("???"), "conversation");
    }

    #[test]
    fn another_office_keeps_its_archive_under_the_chosen_folder() {
        let t = tempfile::tempdir().unwrap();
        let office = t.path().join("offices").join("studio");
        assert_eq!(archive_dir(&office), office.join("archive"));
        let vault = t.path().join("vault");
        fs::write(t.path().join("settings.json"), serde_json::json!({ "vaultPath": vault }).to_string()).unwrap();
        assert_eq!(archive_dir(t.path()), vault);
        assert_eq!(archive_dir(&office), vault.join("offices").join("studio"));
    }

    #[test]
    fn a_conversation_that_is_now_another_offices_leaves_this_archive() {
        let t = tempfile::tempdir().unwrap();
        let dir = archive_dir(t.path());
        fs::create_dir_all(dir.join("codex")).unwrap();
        fs::write(dir.join("codex").join("x.md"), "text").unwrap();
        fs::write(dir.join("index.json"), serde_json::json!({"version": 1, "sessions": {"codex:x": {"file": "codex/x.md", "stamp": "s", "tool": "codex"}}}).to_string()).unwrap();
        let opts = ArchiveOptions { gone: vec!["codex:x".into()], ..Default::default() };
        archive(&[], &crate::staff::crew::empty_crew(None), t.path(), &opts).unwrap();
        assert!(!dir.join("codex").join("x.md").exists());
        assert!(!fs::read_to_string(dir.join("index.json")).unwrap().contains("codex:x"));
    }
}
