//! Several offices: each has its own data folder, crew and records. The first one stays in the data
//! folder itself; the others live in `offices/<id>/`. This module is the only place that looks across them.
use crate::mcp::{detect_member, Caller};
use crate::archive::{copy_person, drop_person};
use crate::model::Session;
use crate::rooms::can_reach;
use crate::staff::crew::{empty_crew, folder_key, now_iso, project_folder, ref_key, session_key, work_folder_owner, Confidence, Crew, CrewMember, SessionRef, Unplaced};
use crate::staff::staffing::slug;
use crate::store::{load_crew, save_crew};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const MAIN: &str = "main";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Office {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// Whether other offices may look in, ask and hand work over.
    #[serde(default)]
    pub open: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Offices {
    pub offices: Vec<Office>,
    #[serde(default)]
    pub current: String,
    /// The list could not be read: nothing is written and every other office counts as closed.
    #[serde(skip)]
    pub damaged: bool,
}

/// An office with its folder and crew. No crew means its file cannot be read, so it is closed.
#[derive(Debug, Clone)]
pub struct OfficeData {
    pub office: Office,
    pub dir: PathBuf,
    pub crew: Option<Crew>,
    /// Someone half way between two offices: nobody is shown their work meanwhile.
    pub moving: Option<String>,
}

pub fn office_dir(root: &Path, id: &str) -> PathBuf {
    if id == MAIN { root.to_path_buf() } else { root.join("offices").join(id) }
}

pub fn load_offices(root: &Path) -> Offices {
    let main = || Office { id: MAIN.into(), name: String::new(), open: false };
    let read = match fs::read_to_string(root.join("offices.json")) {
        Ok(text) => serde_json::from_str::<Offices>(text.trim_start_matches('\u{feff}')).map_err(|_| ()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Offices { offices: vec![], current: MAIN.into(), damaged: false }),
        Err(_) => Err(()),
    };
    let mut list = read.unwrap_or_else(|()| {
        let mut ids: Vec<String> = fs::read_dir(root.join("offices")).into_iter().flatten().flatten()
            .filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.')).collect();
        ids.sort();
        let offices = ids.into_iter().map(|id| Office { name: id.clone(), id, open: false }).collect();
        Offices { offices, current: MAIN.into(), damaged: true }
    });
    // An id is a folder name: anything else in the file is not followed out of the offices folder.
    list.offices.retain(|o| o.id == MAIN || (!o.id.is_empty() && slug(&o.id) == o.id));
    match list.offices.iter().position(|o| o.id == MAIN) {
        Some(i) => list.offices.swap(0, i),
        None => list.offices.insert(0, main()),
    }
    if !list.offices.iter().any(|o| o.id == list.current) {
        list.current = MAIN.into();
    }
    list
}

pub fn load_all(root: &Path) -> Vec<OfficeData> {
    let moving = fs::read_to_string(record_file(root)).ok().and_then(|t| serde_json::from_str::<Move>(&t).ok()).map(|m| m.member);
    load_offices(root).offices.into_iter().map(|office| {
        let dir = office_dir(root, &office.id);
        // A listed office whose folder lost its file is not an empty office: it cannot be judged.
        let crew = if office.id != MAIN && !dir.join("crew.json").exists() { None } else { load_crew(&dir).ok() };
        OfficeData { office, dir, crew, moving: moving.clone() }
    }).collect()
}

fn clean(name: &str) -> Result<String> {
    let n: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
    if n.is_empty() {
        return Err(anyhow!("An office needs a name."));
    }
    Ok(n)
}

fn writable(root: &Path) -> Result<Offices> {
    let list = load_offices(root);
    if list.damaged {
        return Err(anyhow!("The list of offices could not be read, so nothing is changed."));
    }
    Ok(list)
}

fn save(root: &Path, list: &Offices) -> Result<()> {
    fs::create_dir_all(root)?;
    let tmp = root.join("offices.json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(list)? + "\n")?;
    fs::rename(&tmp, root.join("offices.json"))?;
    Ok(())
}

fn change(root: &Path, id: &str, f: impl FnOnce(&mut Office)) -> Result<()> {
    let mut list = writable(root)?;
    f(list.offices.iter_mut().find(|o| o.id == id).ok_or_else(|| anyhow!("Unknown office."))?);
    save(root, &list)
}

pub fn create_office(root: &Path, name: &str) -> Result<String> {
    let name = clean(name)?;
    let mut list = writable(root)?;
    let base = Some(slug(&name)).filter(|s| !s.is_empty() && s != MAIN).unwrap_or_else(|| "office".into());
    let mut id = base.clone();
    let mut i = 2;
    while list.offices.iter().any(|o| o.id == id) || office_dir(root, &id).exists() {
        id = format!("{base}-{i}");
        i += 1;
    }
    save_crew(&office_dir(root, &id), &crate::staff::crew::empty_crew(None))?;
    list.offices.push(Office { id: id.clone(), name, open: false });
    save(root, &list)?;
    Ok(id)
}

pub fn rename_office(root: &Path, id: &str, name: &str) -> Result<()> {
    let name = clean(name)?;
    change(root, id, |o| o.name = name)
}

pub fn set_open(root: &Path, id: &str, open: bool) -> Result<()> {
    change(root, id, |o| o.open = open)
}

pub fn set_current(root: &Path, id: &str) -> Result<()> {
    let mut list = writable(root)?;
    if !list.offices.iter().any(|o| o.id == id) {
        return Err(anyhow!("Unknown office."));
    }
    list.current = id.into();
    save(root, &list)
}

pub fn delete_office(root: &Path, id: &str) -> Result<()> {
    let mut list = writable(root)?;
    if id == MAIN || !list.offices.iter().any(|o| o.id == id) {
        return Err(anyhow!("This office cannot be deleted."));
    }
    let dir = office_dir(root, id);
    let crew = load_crew(&dir)?;
    if !crew.members.is_empty() {
        return Err(anyhow!("Move the people out of this office first."));
    }
    // What was deleted or left out there stays out: the first office keeps the list.
    if !crew.unplaced.is_empty() {
        let mut main = load_crew(root)?;
        let listed: HashSet<String> = main.members.iter().flat_map(|m| m.sessions.iter()).chain(main.unplaced.iter().map(|u| &u.session)).map(ref_key).collect();
        main.unplaced.extend(crew.unplaced.into_iter().filter(|u| !listed.contains(&ref_key(&u.session))));
        save_crew(root, &main)?;
    }
    let trash = root.join("offices").join(".trash");
    fs::create_dir_all(&trash)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    list.offices.retain(|o| o.id != id);
    if list.current == id {
        list.current = MAIN.into();
    }
    save(root, &list)?;
    fs::rename(&dir, trash.join(format!("{id}-{stamp}")))?;
    Ok(())
}

/// How closely `dir` is assigned to someone here: the length of the folder that covers it, or 0.
fn assigned_depth(crew: &Crew, dir: &str) -> usize {
    let d = folder_key(dir);
    let Some(m) = work_folder_owner(crew, dir) else { return 0 };
    m.work_folders().iter().map(|f| folder_key(f)).filter(|k| d == *k || d.starts_with(&format!("{k}/"))).map(|k| k.len()).max().unwrap_or(0)
}

/// The office a conversation belongs to. Empty when nobody may take it for now.
pub fn owner_of<'a>(all: &'a [OfficeData], s: &Session) -> &'a str {
    let same = |r: &SessionRef| r.id == s.id && r.tool == s.tool;
    for o in all {
        let Some(crew) = &o.crew else { continue };
        if crew.members.iter().any(|m| m.sessions.iter().any(same)) || crew.unplaced.iter().any(|u| same(&u.session)) {
            return &o.office.id;
        }
    }
    // With an office that cannot be read, this may be one of its own: nobody takes it.
    if all.iter().any(|o| o.crew.is_none()) {
        return "";
    }
    let folders = s.cwd.iter().chain(s.workspace_roots.iter());
    for dir in folders {
        let best = all.iter().map(|o| (o.crew.as_ref().map_or(0, |c| assigned_depth(c, dir)), o)).max_by_key(|(d, _)| *d);
        if let Some((_, o)) = best.filter(|(d, _)| *d > 0) {
            return &o.office.id;
        }
    }
    if let Some(folder) = project_folder(s) {
        let has = |c: &Crew| c.members.iter().filter(|m| !m.is_lead()).any(|m| m.sessions.iter().any(|r| r.folder.as_deref().map_or(false, |f| f.eq_ignore_ascii_case(&folder))));
        let mut hits = all.iter().filter(|o| o.crew.as_ref().map_or(false, has));
        if let (Some(o), None) = (hits.next(), hits.next()) {
            return &o.office.id;
        }
    }
    MAIN
}

/// The conversations one office may sort, build from and place.
pub fn sessions_for(all: &[OfficeData], office: &str, sessions: &[Session]) -> Vec<Session> {
    if all.len() < 2 {
        return sessions.to_vec();
    }
    sessions.iter().filter(|s| owner_of(all, s) == office).cloned().collect()
}

/// The conversations no other office lists: what one office may claim for a start it made itself.
pub fn unclaimed(all: &[OfficeData], office: &str, sessions: &[Session]) -> Vec<Session> {
    let listed = listed_elsewhere(all, office);
    sessions.iter().filter(|s| !listed.contains(&session_key(s))).cloned().collect()
}

/// The keys of every conversation some other office lists.
pub fn listed_elsewhere(all: &[OfficeData], office: &str) -> HashSet<String> {
    all.iter()
        .filter(|o| o.office.id != office)
        .filter_map(|o| o.crew.as_ref())
        .flat_map(|c| c.members.iter().flat_map(|m| m.sessions.iter()).chain(c.unplaced.iter().map(|u| &u.session)))
        .map(ref_key)
        .collect()
}

/// Renames people new to `next` whose id someone in another office already has.
pub fn unique_ids(all: &[OfficeData], office: &str, before: &Crew, next: &mut Crew) {
    let mut taken: std::collections::HashSet<String> = all.iter().filter(|o| o.office.id != office).filter_map(|o| o.crew.as_ref()).flat_map(|c| c.members.iter().map(|m| m.id.clone())).collect();
    taken.extend(before.members.iter().map(|m| m.id.clone()));
    let own: std::collections::HashSet<String> = next.members.iter().map(|m| m.id.clone()).collect();
    let others: std::collections::HashSet<&str> = all.iter().filter(|o| o.office.id != office).filter_map(|o| o.crew.as_ref()).flat_map(|c| c.members.iter().map(|m| m.id.as_str())).collect();
    for m in next.members.iter_mut() {
        if before.members.iter().any(|b| b.id == m.id) || !others.contains(m.id.as_str()) {
            continue;
        }
        let base = m.id.clone();
        let mut i = 2;
        while taken.contains(&format!("{base}-{i}")) || own.contains(&format!("{base}-{i}")) {
            i += 1;
        }
        m.id = format!("{base}-{i}");
        taken.insert(m.id.clone());
    }
}

/// A person added by hand to an office, with an empty history. Returns that office's crew and their id.
pub fn add_member(all: &[OfficeData], office: usize, name: &str, role: &str, folder: Option<&str>) -> Result<(Crew, String)> {
    let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
    if name.is_empty() {
        return Err(anyhow!("A person needs a name."));
    }
    let mut next = all.get(office).and_then(|o| o.crew.clone()).ok_or_else(|| anyhow!("Unknown office."))?;
    let base = Some(slug(&name)).filter(|s| !s.is_empty()).unwrap_or_else(|| "person".into());
    let used = |id: &str| all.iter().filter_map(|o| o.crew.as_ref()).any(|c| c.members.iter().any(|m| m.id == id));
    let mut id = base.clone();
    let mut i = 2;
    while used(&id) {
        id = format!("{base}-{i}");
        i += 1;
    }
    let now = now_iso();
    let mut m = CrewMember {
        id: id.clone(),
        name,
        role: role.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect(),
        summary: String::new(),
        confidence: Confidence::High,
        reason: String::new(),
        sessions: vec![],
        created_at: now.clone(),
        updated_at: now.clone(),
        profile: None,
        extra: Default::default(),
    };
    if let Some(folder) = folder {
        drop_folders(&mut next, &[folder.to_string()]);
        m.set_work_folders(&[folder.to_string()]);
    }
    next.members.push(m);
    next.updated_at = now;
    Ok((next, id))
}

/// Takes these folders from everyone outside `office`: a folder belongs to one person across all offices.
pub fn take_folders(root: &Path, office: &str, folders: &[String]) -> Result<()> {
    for o in load_all(root).into_iter().filter(|o| o.office.id != office) {
        if let Some(mut crew) = o.crew.filter(|_| !folders.is_empty()) {
            if drop_folders(&mut crew, folders) {
                save_crew(&o.dir, &crew)?;
            }
        }
    }
    Ok(())
}

fn drop_folders(crew: &mut Crew, folders: &[String]) -> bool {
    let mut changed = false;
    for m in &mut crew.members {
        let had = m.work_folders();
        let keep: Vec<String> = had.iter().filter(|f| !folders.iter().any(|g| folder_key(g) == folder_key(f))).cloned().collect();
        if keep.len() != had.len() {
            m.set_work_folders(&keep);
            changed = true;
        }
    }
    changed
}

/// A move under way, written down so a stop halfway can be finished or undone.
#[derive(Debug, Serialize, Deserialize)]
struct Move {
    member: String,
    from: String,
    to: String,
}

fn record_file(root: &Path) -> PathBuf {
    root.join("offices").join("move.json")
}

fn write_record(root: &Path, record: &Move) -> Result<()> {
    fs::create_dir_all(root.join("offices"))?;
    fs::write(record_file(root), serde_json::to_string(record)?)?;
    Ok(())
}

fn write_destination(root: &Path, record: &Move) -> Result<()> {
    let (from, to) = (office_dir(root, &record.from), office_dir(root, &record.to));
    let source = load_crew(&from)?;
    let mut dest = load_crew(&to)?;
    let Some(mut m) = source.members.iter().find(|m| m.id == record.member).cloned() else { return Ok(()) };
    let keys: Vec<String> = m.sessions.iter().map(ref_key).collect();
    copy_person(&from, &to, &m.id, &keys)?;
    m.set_room(None);
    // The manager works in a folder of its own inside its office.
    if m.is_lead() {
        let folder = to.join("manager");
        fs::create_dir_all(&folder)?;
        let old = folder_key(&from.join("manager").to_string_lossy());
        let mut folders: Vec<String> = m.work_folders().into_iter().filter(|f| folder_key(f) != old).collect();
        folders.insert(0, folder.to_string_lossy().into_owned());
        m.set_work_folders(&folders);
    }
    if let Some(turn) = source.extra.get("floor").and_then(|f| f["turns"].get(&m.id)).cloned() {
        let floor = dest.extra.entry("floor").or_insert_with(|| serde_json::json!({ "desks": {} }));
        floor["turns"][m.id.as_str()] = turn;
    }
    // What the destination had set aside of theirs is theirs again.
    dest.unplaced.retain(|u| !keys.contains(&ref_key(&u.session)));
    dest.members.retain(|x| x.id != m.id);
    dest.members.push(m);
    dest.updated_at = now_iso();
    save_crew(&to, &dest)
}

fn remove_source(root: &Path, record: &Move) -> Result<()> {
    let from = office_dir(root, &record.from);
    let mut source = load_crew(&from)?;
    let arrived = load_crew(&office_dir(root, &record.to))?;
    let Some(m) = arrived.members.iter().find(|m| m.id == record.member) else { return Err(anyhow!("The move did not arrive, so nothing is removed.")) };
    let keys: Vec<String> = m.sessions.iter().map(ref_key).collect();
    if source.members.iter().any(|x| x.id == record.member) {
        source.members.retain(|x| x.id != record.member);
        if let Some(floor) = source.extra.get_mut("floor") {
            for part in ["desks", "turns"] {
                if let Some(map) = floor.get_mut(part).and_then(|v| v.as_object_mut()) {
                    map.remove(&record.member);
                }
            }
        }
        source.updated_at = now_iso();
        save_crew(&from, &source)?;
    }
    drop_person(&from, &record.member, &keys)
}

/// Moves a person, with their conversations, notes and desk turn, into another office. Their room stays behind.
pub fn move_member(root: &Path, id: &str, to: &str) -> Result<()> {
    finish_moves(root)?;
    let all = load_all(root);
    let from = all
        .iter()
        .find(|o| o.crew.as_ref().map_or(false, |c| c.members.iter().any(|m| m.id == id)))
        .ok_or_else(|| anyhow!("Unknown crew member."))?;
    let dest = all.iter().find(|o| o.office.id == to).and_then(|o| o.crew.as_ref()).ok_or_else(|| anyhow!("Unknown office."))?;
    if from.office.id == to {
        return Ok(());
    }
    if from.crew.as_ref().map_or(false, |c| c.members.iter().any(|m| m.id == id && m.is_lead())) {
        if crate::jobs::open_count(root, id) > 0 {
            return Err(anyhow!("lead-busy"));
        }
        if dest.members.iter().any(CrewMember::is_lead) {
            return Err(anyhow!("lead-exists"));
        }
    }
    let record = Move { member: id.into(), from: from.office.id.clone(), to: to.into() };
    write_record(root, &record)?;
    write_destination(root, &record)?;
    remove_source(root, &record)?;
    fs::remove_file(record_file(root))?;
    Ok(())
}

/// Finishes a move that stopped halfway, or drops it when nothing had arrived yet.
pub fn finish_moves(root: &Path) -> Result<()> {
    if let Some(take) = fs::read_to_string(take_file(root)).ok().and_then(|t| serde_json::from_str::<Take>(&t).ok()) {
        take_sessions(root, &take)?;
        fs::remove_file(take_file(root))?;
    }
    let Ok(text) = fs::read_to_string(record_file(root)) else { return Ok(()) };
    if let Ok(record) = serde_json::from_str::<Move>(&text) {
        if load_crew(&office_dir(root, &record.to))?.members.iter().any(|m| m.id == record.member) {
            remove_source(root, &record)?;
        }
    }
    fs::remove_file(record_file(root))?;
    Ok(())
}

/// What building an office from history would take, shown before anything is done.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Preview {
    /// Every folder with conversations that could be taken, with how many.
    pub folders: Vec<(String, usize)>,
    /// Who would lose how many, by name, for the chosen folders.
    pub losing: Vec<(String, usize)>,
    /// The keys of the conversations in the chosen folders.
    pub sessions: Vec<String>,
}

type Kept<'a> = (std::collections::HashSet<String>, std::collections::HashMap<String, &'a str>, Vec<String>);

/// What a build of `to` never takes, who holds each conversation it could take, and the managers' folders.
fn never_offered<'a>(all: &'a [OfficeData], to: &str) -> Kept<'a> {
    // Never offered: what is already there, what was deleted, the manager's and locked rooms' work.
    let mut kept = std::collections::HashSet::new();
    let mut held: std::collections::HashMap<String, &'a str> = Default::default();
    let mut lead_folders: Vec<String> = vec![];
    for o in all {
        let Some(crew) = &o.crew else { continue };
        lead_folders.push(folder_key(&o.dir.join("manager").to_string_lossy()));
        kept.extend(crew.unplaced.iter().filter(|u| u.hidden == Some(true)).map(|u| ref_key(&u.session)));
        for m in &crew.members {
            let locked = crate::rooms::room_of(crew, m).map_or(false, |r| r.locked);
            if m.is_lead() {
                lead_folders.extend(m.work_folders().iter().map(|f| folder_key(f)));
            }
            for r in &m.sessions {
                if o.office.id == to || m.is_lead() || locked {
                    kept.insert(ref_key(r));
                } else {
                    held.insert(ref_key(r), &m.name);
                }
            }
        }
    }
    (kept, held, lead_folders)
}

pub fn build_preview(all: &[OfficeData], to: &str, folders: &[String], sessions: &[Session]) -> Preview {
    let (kept, held, lead_folders) = never_offered(all, to);
    // With an office that cannot be read, what is whose is not known.
    if all.iter().any(|o| o.crew.is_none()) {
        return Preview::default();
    }
    let within = |dir: &str, folder: &str| dir == folder || dir.starts_with(&format!("{folder}/"));
    let chosen: Vec<String> = folders.iter().map(|f| folder_key(f)).collect();
    let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut losing: std::collections::BTreeMap<String, usize> = Default::default();
    let mut picked = vec![];
    for x in sessions {
        let key = session_key(x);
        let Some(cwd) = x.cwd.as_deref().filter(|d| !d.is_empty()) else { continue };
        let dir = folder_key(cwd);
        if kept.contains(&key) || lead_folders.iter().any(|f| within(&dir, f)) {
            continue;
        }
        *counts.entry(cwd).or_default() += 1;
        if chosen.iter().any(|f| within(&dir, f)) {
            if let Some(name) = held.get(&key) {
                *losing.entry(name.to_string()).or_default() += 1;
            }
            picked.push(key);
        }
    }
    Preview { folders: counts.into_iter().map(|(f, n)| (f.to_string(), n)).collect(), losing: losing.into_iter().collect(), sessions: picked }
}

/// Conversations on their way into an office built from history.
#[derive(Debug, Serialize, Deserialize)]
struct Take {
    to: String,
    keys: Vec<String>,
}

fn take_file(root: &Path) -> PathBuf {
    root.join("offices").join("take.json")
}

fn write_take(root: &Path, take: &Take) -> Result<()> {
    fs::create_dir_all(root.join("offices"))?;
    fs::write(take_file(root), serde_json::to_string(take)?)?;
    Ok(())
}

/// Takes conversations now held by `to` out of every other office, with their archived copies.
fn take_sessions(root: &Path, take: &Take) -> Result<()> {
    let to = office_dir(root, &take.to);
    let arrived: Vec<String> = load_crew(&to)?.members.iter().flat_map(|m| m.sessions.iter()).map(ref_key).filter(|k| take.keys.contains(k)).collect();
    for o in load_all(root).into_iter().filter(|o| o.office.id != take.to) {
        let Some(mut crew) = o.crew else { continue };
        let theirs = |r: &SessionRef| arrived.contains(&ref_key(r));
        let mine: Vec<String> = crew.members.iter().flat_map(|m| m.sessions.iter()).chain(crew.unplaced.iter().map(|u| &u.session)).filter(|r| theirs(r)).map(ref_key).collect();
        if mine.is_empty() {
            continue;
        }
        // Copied first: the history file may be gone, and then this is the only copy.
        copy_person(&o.dir, &to, "", &mine)?;
        for m in &mut crew.members {
            m.sessions.retain(|r| !theirs(r));
        }
        crew.unplaced.retain(|u| !theirs(&u.session));
        crew.updated_at = now_iso();
        save_crew(&o.dir, &crew)?;
        drop_person(&o.dir, "", &mine)?;
    }
    Ok(())
}

/// Adds what a sorting found to the crew as it is by now: it was worked out from `before`, minutes ago,
/// and nothing done since is undone. `skip` holds the conversations that may not be taken.
pub fn apply_placed(fresh: &mut Crew, before: &Crew, built: &Crew, skip: &HashSet<String>) {
    let was: HashSet<String> = before.members.iter().flat_map(|m| m.sessions.iter().map(ref_key)).collect();
    let aside: HashSet<String> = before.unplaced.iter().map(|u| ref_key(&u.session)).collect();
    // Taken meanwhile: someone holds it, or the person set it aside or deleted it.
    let mut taken: HashSet<String> = fresh.members.iter().flat_map(|m| m.sessions.iter().map(ref_key)).collect();
    taken.extend(fresh.unplaced.iter().filter(|u| u.hidden == Some(true) || !aside.contains(&ref_key(&u.session))).map(|u| ref_key(&u.session)));
    let free = |r: &SessionRef| !taken.contains(&ref_key(r)) && !skip.contains(&ref_key(r));
    let mut placed = HashSet::new();
    let mut changed = false;
    for m in &built.members {
        let new: Vec<SessionRef> = m.sessions.iter().filter(|r| !was.contains(&ref_key(r)) && free(r)).cloned().collect();
        placed.extend(new.iter().map(ref_key));
        if let Some(old) = before.members.iter().find(|x| x.id == m.id) {
            // Removed meanwhile: they stay removed.
            let Some(now) = fresh.members.iter_mut().find(|x| x.id == m.id) else { continue };
            changed |= !new.is_empty();
            now.sessions.extend(new);
            if m.summary != old.summary && now.summary == old.summary {
                now.summary = m.summary.clone();
                changed = true;
            }
        } else if !new.is_empty() || m.sessions.is_empty() {
            let mut m = m.clone();
            let base = m.id.clone();
            let mut i = 2;
            while fresh.members.iter().any(|x| x.id == m.id) {
                m.id = format!("{base}-{i}");
                i += 1;
            }
            m.sessions = new;
            fresh.members.push(m);
            changed = true;
        }
    }
    for u in &built.unplaced {
        let key = ref_key(&u.session);
        if !aside.contains(&key) && free(&u.session) && !fresh.unplaced.iter().any(|x| ref_key(&x.session) == key) {
            fresh.unplaced.push(u.clone());
            changed = true;
        }
    }
    let had = fresh.unplaced.len();
    fresh.unplaced.retain(|u| !placed.contains(&ref_key(&u.session)));
    if changed || had != fresh.unplaced.len() {
        fresh.updated_at = now_iso();
    }
}

/// An office emptied by a reset: its conversations stay listed, so no other office takes them.
pub fn emptied(crew: &Crew) -> Crew {
    let mut next = empty_crew(None);
    next.unplaced = crew.unplaced.clone();
    next.unplaced.extend(crew.members.iter().flat_map(|m| m.sessions.iter()).map(|r| Unplaced { session: r.clone(), reason: "reset".into(), hidden: None, extra: Default::default() }));
    next
}

/// Saves an office built from history; only the conversations its people now hold leave where they were.
pub fn settle(root: &Path, to: &str, before: &Crew, built: &Crew) -> Result<()> {
    finish_moves(root)?;
    let all = load_all(root);
    let office = all.iter().find(|o| o.office.id == to).ok_or_else(|| anyhow!("Unknown office."))?;
    let fresh = office.crew.as_ref().ok_or_else(|| anyhow!("Unknown office."))?;
    let mut next = fresh.clone();
    // Deleted, locked or handed to a manager while the sorting ran: left where it is.
    apply_placed(&mut next, before, built, &never_offered(&all, to).0);
    let elsewhere: std::collections::HashSet<String> = all.iter().filter(|o| o.office.id != to).filter_map(|o| o.crew.as_ref()).flat_map(|c| c.members.iter().flat_map(|m| m.sessions.iter()).chain(c.unplaced.iter().map(|u| &u.session))).map(ref_key).collect();
    unique_ids(&all, to, fresh, &mut next);
    // What sorting set aside stays where it was; only what someone now holds is taken.
    next.unplaced.retain(|u| !elsewhere.contains(&ref_key(&u.session)));
    let keys: Vec<String> = next.members.iter().flat_map(|m| m.sessions.iter()).map(ref_key).filter(|k| elsewhere.contains(k)).collect();
    let take = Take { to: to.into(), keys };
    write_take(root, &take)?;
    save_crew(&office.dir, &next)?;
    take_sessions(root, &take)?;
    fs::remove_file(take_file(root))?;
    Ok(())
}

/// Who is calling, and from which office.
pub struct Who<'a> {
    pub office: usize,
    pub member: &'a CrewMember,
    pub how: String,
}

pub fn locate<'a>(all: &'a [OfficeData], caller: &Caller, home: Option<&Path>) -> Option<Who<'a>> {
    // How sure each office is: its own conversation, then a folder given to someone, then a folder's name.
    let found: Vec<((u8, usize), Who)> = all.iter().enumerate().filter_map(|(office, o)| {
        let d = detect_member(o.crew.as_ref()?, caller, home);
        let member = d.member?;
        let sure = if d.how.starts_with("this conversation") { 3 } else if d.how.ends_with("is assigned to them") { 2 } else { 1 };
        // Between two assigned folders the deeper one says more.
        let depth = if sure == 2 { std::iter::once(caller.cwd.as_str()).chain(home.and_then(Path::to_str)).map(|dir| assigned_depth(o.crew.as_ref().unwrap(), dir)).max().unwrap_or(0) } else { 0 };
        Some(((sure, depth), Who { office, member, how: d.how }))
    }).collect();
    let best = found.iter().map(|(s, _)| *s).max()?;
    // A folder or its name says nothing while some office cannot be read.
    if best.0 < 3 && all.len() > 1 && all.iter().any(|o| o.crew.is_none()) {
        return None;
    }
    let mut top = found.into_iter().filter(|(s, _)| *s == best);
    match (top.next(), top.next()) {
        (Some((_, who)), None) => Some(who),
        _ => None,
    }
}

/// Whether the caller may see this person's work: the one rule every tool goes by.
pub fn may_see(all: &[OfficeData], who: Option<&Who>, office: usize, target: &CrewMember) -> bool {
    let Some(o) = all.get(office) else { return false };
    if o.moving.as_deref() == Some(target.id.as_str()) {
        return false;
    }
    let Some(crew) = &o.crew else { return false };
    match who {
        Some(w) if w.office == office => can_reach(crew, Some(w.member), target),
        None if all.len() == 1 => can_reach(crew, None, target),
        _ => o.office.open && can_reach(crew, None, target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::archive_dir;
    use crate::model::ToolId;
    use crate::rooms::Room;
    use crate::staff::crew::session_ref;
    use crate::testutil::{member, sess, sess_in};

    fn caller(cwd: &str, session: Option<&str>) -> Caller {
        Caller { ppid: 1, cwd: cwd.into(), session: session.map(str::to_string) }
    }

    fn crew_of(members: Vec<CrewMember>) -> Crew {
        let mut c = empty_crew(Some("2026-12-27T00:00:00Z"));
        c.members = members;
        c
    }

    /// Two offices: "ann" works on D:\game in the first, "bo" on D:\shop in the second.
    fn two(open: bool) -> (tempfile::TempDir, Vec<OfficeData>) {
        let t = tempfile::tempdir().unwrap();
        save_crew(t.path(), &crew_of(vec![member("ann", &[sess_in("a1", ToolId::ClaudeCode, "D:\\game")])])).unwrap();
        let b = create_office(t.path(), "Studio").unwrap();
        save_crew(&office_dir(t.path(), &b), &crew_of(vec![member("bo", &[sess_in("b1", ToolId::ClaudeCode, "D:\\shop")])])).unwrap();
        set_open(t.path(), &b, open).unwrap();
        let all = load_all(t.path());
        (t, all)
    }

    fn see(all: &[OfficeData], who: Option<&Who>, office: usize) -> bool {
        may_see(all, who, office, &all[office].crew.as_ref().unwrap().members[0])
    }

    #[test]
    fn no_file_is_one_main_office() {
        let t = tempfile::tempdir().unwrap();
        let all = load_all(t.path());
        assert_eq!(all.iter().map(|o| o.office.id.as_str()).collect::<Vec<_>>(), [MAIN]);
        assert_eq!(all[0].dir, t.path());
    }

    #[test]
    fn create_makes_a_closed_office_in_its_folder() {
        let t = tempfile::tempdir().unwrap();
        let id = create_office(t.path(), "Web Studio").unwrap();
        let again = create_office(t.path(), "Web Studio").unwrap();
        assert_eq!((id.as_str(), again.as_str()), ("web-studio", "web-studio-2"));
        let all = load_all(t.path());
        assert!(all.iter().all(|o| !o.office.open));
        assert_eq!(all[1].dir, t.path().join("offices").join("web-studio"));
        assert!(create_office(t.path(), "  ").is_err());
    }

    #[test]
    fn broken_registry_closes_the_others_and_is_not_overwritten() {
        let (t, _) = two(true);
        fs::write(t.path().join("offices.json"), "{ nonsense").unwrap();
        let list = load_offices(t.path());
        assert!(list.damaged);
        assert_eq!(list.offices.len(), 2);
        assert!(list.offices.iter().all(|o| !o.open));
        assert!(create_office(t.path(), "New").is_err());
        assert_eq!(fs::read_to_string(t.path().join("offices.json")).unwrap(), "{ nonsense");
    }

    #[test]
    fn delete_refuses_main_and_occupied_and_trashes_empty() {
        let (t, _) = two(false);
        assert!(delete_office(t.path(), MAIN).is_err());
        assert!(delete_office(t.path(), "studio").is_err());
        save_crew(&office_dir(t.path(), "studio"), &crew_of(vec![])).unwrap();
        set_current(t.path(), "studio").unwrap();
        delete_office(t.path(), "studio").unwrap();
        assert!(!office_dir(t.path(), "studio").exists());
        assert!(t.path().join("offices").join(".trash").read_dir().unwrap().next().is_some());
        assert_eq!(load_offices(t.path()).current, MAIN);
    }

    #[test]
    fn listed_wins_over_folder() {
        let (_t, mut all) = two(false);
        all[1].crew.as_mut().unwrap().members[0].set_work_folders(&["D:\\game".to_string()]);
        assert_eq!(owner_of(&all, &sess_in("a1", ToolId::ClaudeCode, "D:\\game")), MAIN);
        assert_eq!(owner_of(&all, &sess_in("new", ToolId::ClaudeCode, "D:\\game")), "studio");
    }

    #[test]
    fn name_match_in_one_office_or_else_main() {
        let (_t, mut all) = two(false);
        assert_eq!(owner_of(&all, &sess_in("new", ToolId::Codex, "E:\\other\\shop")), "studio");
        assert_eq!(owner_of(&all, &sess_in("new", ToolId::Codex, "E:\\nothing")), MAIN);
        all[0].crew.as_mut().unwrap().members.push(member("cy", &[sess_in("c1", ToolId::Codex, "D:\\shop")]));
        assert_eq!(owner_of(&all, &sess_in("new", ToolId::Codex, "E:\\other\\shop")), MAIN);
    }

    #[test]
    fn deleted_in_one_office_is_not_offered_to_another() {
        let (_t, mut all) = two(false);
        let gone = sess("gone", ToolId::Codex);
        all[0].crew.as_mut().unwrap().unplaced.push(Unplaced { session: session_ref(&gone), reason: "Deleted by you.".into(), hidden: Some(true), extra: Default::default() });
        assert!(sessions_for(&all, "studio", &[gone.clone()]).is_empty());
        assert_eq!(sessions_for(&all, MAIN, &[gone]).len(), 1);
    }

    #[test]
    fn unreadable_office_stops_claiming() {
        let (_t, mut all) = two(false);
        all[1].crew = None;
        assert_eq!(owner_of(&all, &sess_in("new", ToolId::Codex, "E:\\nothing")), "");
        assert_eq!(owner_of(&all, &sess_in("a1", ToolId::ClaudeCode, "D:\\game")), MAIN);
    }

    #[test]
    fn a_closed_office_is_seen_only_from_inside() {
        let (_t, all) = two(false);
        let ann = locate(&all, &caller("D:\\x", Some("a1")), None).unwrap();
        let bo = locate(&all, &caller("D:\\shop", None), None).unwrap();
        assert_eq!((ann.office, ann.member.id.as_str()), (0, "ann"));
        assert_eq!((bo.office, bo.member.id.as_str()), (1, "bo"));
        assert!(see(&all, Some(&ann), 0) && !see(&all, Some(&ann), 1));
        assert!(see(&all, Some(&bo), 1) && !see(&all, Some(&bo), 0));
        assert!(!see(&all, None, 0) && !see(&all, None, 1));
    }

    #[test]
    fn an_open_office_shows_all_but_its_locked_rooms() {
        let (_t, mut all) = two(true);
        let ann = |all: &[OfficeData]| may_see(all, locate(all, &caller("x", Some("a1")), None).as_ref(), 1, &all[1].crew.as_ref().unwrap().members[0]);
        assert!(ann(&all));
        assert!(see(&all, None, 1));
        let crew = all[1].crew.as_mut().unwrap();
        crew.rooms.push(Room { id: "r".into(), name: "R".into(), created_at: String::new(), locked: true, extra: Default::default() });
        crew.members[0].set_room(Some("r"));
        assert!(!ann(&all));
    }

    #[test]
    fn with_one_office_an_unknown_caller_sees_as_before() {
        let t = tempfile::tempdir().unwrap();
        save_crew(t.path(), &crew_of(vec![member("ann", &[sess("a1", ToolId::Codex)])])).unwrap();
        let all = load_all(t.path());
        assert!(see(&all, None, 0));
    }

    #[test]
    fn the_same_folder_name_in_two_offices_is_nobody() {
        let (_t, mut all) = two(false);
        all[0].crew.as_mut().unwrap().members.push(member("cy", &[sess_in("c1", ToolId::Codex, "D:\\shop")]));
        assert!(locate(&all, &caller("E:\\other\\shop", None), None).is_none());
    }

    #[test]
    fn an_unreadable_office_is_closed_and_names_alone_identify_nobody() {
        let (t, _) = two(true);
        fs::write(office_dir(t.path(), "studio").join("crew.json"), "{ nonsense").unwrap();
        let all = load_all(t.path());
        assert!(all[1].crew.is_none());
        assert!(locate(&all, &caller("E:\\other\\game", None), None).is_none());
        assert!(locate(&all, &caller("x", Some("a1")), None).is_some());
    }

    #[test]
    fn the_manager_cannot_look_into_a_closed_office() {
        let (_t, mut all) = two(false);
        all[0].crew.as_mut().unwrap().members[0].extra.insert("lead".into(), true.into());
        let boss = locate(&all, &caller("x", Some("a1")), None).unwrap();
        assert!(boss.member.is_lead());
        assert!(!see(&all, Some(&boss), 1));
    }

    #[test]
    fn a_new_person_never_takes_an_id_used_in_another_office() {
        let (_t, all) = two(false);
        let before = all[0].crew.clone().unwrap();
        let mut next = before.clone();
        next.members.push(member("bo", &[]));
        next.members.push(member("bo-2", &[]));
        next.unplaced.clear();
        unique_ids(&all, MAIN, &before, &mut next);
        assert_eq!(next.members.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["ann", "bo-3", "bo-2"]);
    }

    #[test]
    fn what_another_office_lists_is_not_a_candidate() {
        let (_t, all) = two(false);
        let list = [sess("a1", ToolId::ClaudeCode), sess("b1", ToolId::ClaudeCode), sess("new", ToolId::Codex)];
        assert_eq!(unclaimed(&all, "studio", &list).iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b1", "new"]);
    }

    #[test]
    fn a_person_added_by_hand_gets_an_id_used_nowhere_else() {
        let (_t, all) = two(false);
        let (crew, id) = add_member(&all, 1, " Ann ", "Writer", Some("D:\\docs")).unwrap();
        assert_eq!(id, "ann-2");
        let m = crew.members.iter().find(|m| m.id == id).unwrap();
        assert_eq!((m.name.as_str(), m.role.as_str(), m.work_folders()), ("Ann", "Writer", vec!["D:\\docs".to_string()]));
        assert!(add_member(&all, 1, "  ", "x", None).is_err());
    }

    #[test]
    fn a_folder_belongs_to_one_person_in_all_offices() {
        let (t, mut all) = two(false);
        all[0].crew.as_mut().unwrap().members[0].set_work_folders(&["D:\\docs".to_string()]);
        let (crew, _) = add_member(&all, 1, "Cy", "", Some("d:/docs/")).unwrap();
        save_crew(&all[1].dir, &crew).unwrap();
        save_crew(t.path(), all[0].crew.as_ref().unwrap()).unwrap();
        take_folders(t.path(), "studio", &["d:/docs/".to_string()]).unwrap();
        assert!(load_all(t.path())[0].crew.as_ref().unwrap().members[0].work_folders().is_empty());
    }

    /// "ann" in the first office with an archived conversation, notes and a turned desk; "bo" in Studio.
    fn movable() -> tempfile::TempDir {
        let (t, _) = two(false);
        let mut crew = load_crew(t.path()).unwrap();
        crew.members[0].set_room(Some("r"));
        crew.extra.insert("floor".into(), serde_json::json!({"desks": {"ann": {"x": 1, "y": 2}}, "turns": {"ann": 1}}));
        save_crew(t.path(), &crew).unwrap();
        let dir = archive_dir(t.path());
        fs::create_dir_all(dir.join("claude-code")).unwrap();
        fs::create_dir_all(dir.join("notes")).unwrap();
        fs::write(dir.join("claude-code").join("a1.md"), "talk").unwrap();
        fs::write(dir.join("notes").join("ann.md"), "my note").unwrap();
        fs::write(dir.join("index.json"), serde_json::json!({"version": 1, "sessions": {"claude-code:a1": {"file": "claude-code/a1.md", "stamp": "s", "tool": "claude-code"}}}).to_string()).unwrap();
        t
    }

    /// Exactly one office has ann, with the conversation, its copy and the notes.
    fn arrived(root: &Path) {
        let all = load_all(root);
        let held: Vec<(&str, usize)> = all.iter().filter_map(|o| o.crew.as_ref()?.members.iter().find(|m| m.id == "ann").map(|m| (o.office.id.as_str(), m.sessions.len()))).collect();
        assert_eq!(held, [("studio", 1)]);
        let (old, new) = (archive_dir(root), archive_dir(&office_dir(root, "studio")));
        assert_eq!(fs::read_to_string(new.join("claude-code").join("a1.md")).unwrap(), "talk");
        assert_eq!(fs::read_to_string(new.join("notes").join("ann.md")).unwrap(), "my note");
        assert!(fs::read_to_string(new.join("index.json")).unwrap().contains("claude-code:a1"));
        assert!(!old.join("claude-code").join("a1.md").exists() && !old.join("notes").join("ann.md").exists());
        assert!(!fs::read_to_string(old.join("index.json")).unwrap().contains("claude-code:a1"));
        assert!(!root.join("offices").join("move.json").exists());
    }

    #[test]
    fn a_move_carries_everything_but_the_room() {
        let t = movable();
        move_member(t.path(), "ann", "studio").unwrap();
        arrived(t.path());
        let crew = load_crew(&office_dir(t.path(), "studio")).unwrap();
        assert_eq!(crew.members.iter().find(|m| m.id == "ann").unwrap().room_id(), None);
        assert_eq!(crew.extra["floor"]["turns"]["ann"], 1);
        assert!(load_crew(t.path()).unwrap().extra["floor"]["desks"].get("ann").is_none());
    }

    #[test]
    fn a_move_stopped_halfway_ends_in_one_office() {
        for steps in 0..3 {
            let t = movable();
            let record = Move { member: "ann".into(), from: MAIN.into(), to: "studio".into() };
            write_record(t.path(), &record).unwrap();
            if steps > 0 {
                write_destination(t.path(), &record).unwrap();
            }
            if steps > 1 {
                remove_source(t.path(), &record).unwrap();
            }
            finish_moves(t.path()).unwrap();
            if steps == 0 {
                assert_eq!(load_crew(t.path()).unwrap().members.len(), 1, "nothing was written yet, so nothing moves");
                assert!(!t.path().join("offices").join("move.json").exists());
            } else {
                arrived(t.path());
            }
        }
    }

    #[test]
    fn a_person_being_moved_is_hidden() {
        let t = movable();
        write_record(t.path(), &Move { member: "ann".into(), from: MAIN.into(), to: "studio".into() }).unwrap();
        let all = load_all(t.path());
        let ann = &all[0].crew.as_ref().unwrap().members[0];
        assert!(!may_see(&all, None, 0, ann));
    }

    #[test]
    fn a_manager_with_an_open_job_stays() {
        let t = movable();
        let mut crew = load_crew(t.path()).unwrap();
        crew.members[0].set_lead(true);
        save_crew(t.path(), &crew).unwrap();
        let job = crate::jobs::Job { id: "j1".into(), at: String::new(), from: "ann".into(), to: "bo".into(), task: "t".into(), folder: None, why: None, session: None, report: None, told: false, state: crate::jobs::JobState::Asked, key: None, updated: String::new(), note: None };
        crate::jobs::write(t.path(), &job).unwrap();
        assert_eq!(move_member(t.path(), "ann", "studio").unwrap_err().to_string(), "lead-busy");
        assert_eq!(load_crew(t.path()).unwrap().members.len(), 1);
    }

    fn work() -> Vec<Session> {
        vec![sess_in("a1", ToolId::ClaudeCode, "D:\\game"), sess_in("new", ToolId::Codex, "D:\\game\\ui"), sess_in("b1", ToolId::ClaudeCode, "D:\\shop")]
    }

    #[test]
    fn a_preview_counts_who_loses_what() {
        let (_t, all) = two(false);
        let p = build_preview(&all, "studio", &["D:\\game".to_string()], &work());
        assert_eq!(p.folders, [("D:\\game".to_string(), 1), ("D:\\game\\ui".to_string(), 1)]);
        assert_eq!(p.losing, [("ANN".to_string(), 1)]);
        assert_eq!(p.sessions, ["claude-code:a1", "codex:new"]);
    }

    #[test]
    fn the_managers_deleted_and_locked_conversations_are_not_offered() {
        let (_t, mut all) = two(false);
        let offered = |all: &[OfficeData]| build_preview(all, "studio", &["D:\\game".to_string()], &work()).sessions;
        let crew = all[0].crew.as_mut().unwrap();
        crew.unplaced.push(Unplaced { session: session_ref(&work()[1]), reason: "Deleted by you.".into(), hidden: Some(true), extra: Default::default() });
        assert_eq!(offered(&all), ["claude-code:a1"]);
        let crew = all[0].crew.as_mut().unwrap();
        crew.members[0].set_lead(true);
        assert!(offered(&all).is_empty());
        let crew = all[0].crew.as_mut().unwrap();
        crew.members[0].set_lead(false);
        crew.rooms.push(Room { id: "r".into(), name: "R".into(), created_at: String::new(), locked: true, extra: Default::default() });
        crew.members[0].set_room(Some("r"));
        assert!(offered(&all).is_empty());
    }

    /// Studio after sorting ann's conversation to a new person.
    fn built(root: &Path) -> Crew {
        let mut next = load_crew(&office_dir(root, "studio")).unwrap();
        next.members.push(member("ann", &[sess_in("a1", ToolId::ClaudeCode, "D:\\game")]));
        next
    }

    #[test]
    fn a_build_takes_the_conversations_and_the_emptied_person_stays() {
        let t = movable();
        build(t.path(), built(t.path()));
        let main = load_crew(t.path()).unwrap();
        assert_eq!(main.members.iter().map(|m| (m.id.as_str(), m.sessions.len())).collect::<Vec<_>>(), [("ann", 0)]);
        let studio = load_crew(&office_dir(t.path(), "studio")).unwrap();
        assert_eq!(studio.members.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["bo", "ann-2"]);
        assert!(archive_dir(&office_dir(t.path(), "studio")).join("claude-code").join("a1.md").exists());
        assert!(!archive_dir(t.path()).join("claude-code").join("a1.md").exists());
        assert!(!t.path().join("offices").join("take.json").exists());
    }

    #[test]
    fn a_sorting_that_placed_nothing_takes_nothing() {
        let t = movable();
        build(t.path(), load_crew(&office_dir(t.path(), "studio")).unwrap());
        assert_eq!(load_crew(t.path()).unwrap().members[0].sessions.len(), 1);
    }

    #[test]
    fn a_build_stopped_after_saving_is_finished() {
        let t = movable();
        let next = built(t.path());
        write_take(t.path(), &Take { to: "studio".into(), keys: vec!["claude-code:a1".into()] }).unwrap();
        save_crew(&office_dir(t.path(), "studio"), &next).unwrap();
        finish_moves(t.path()).unwrap();
        assert!(load_crew(t.path()).unwrap().members[0].sessions.is_empty());
    }

    fn build(root: &Path, built: Crew) {
        let before = load_crew(&office_dir(root, "studio")).unwrap();
        settle(root, "studio", &before, &built).unwrap();
    }

    fn deleted(s: &Session) -> Unplaced {
        Unplaced { session: session_ref(s), reason: "Deleted by you.".into(), hidden: Some(true), extra: Default::default() }
    }

    #[test]
    fn deleting_an_office_keeps_what_was_deleted_there_out() {
        let (t, _) = two(false);
        let mut studio = load_crew(&office_dir(t.path(), "studio")).unwrap();
        studio.members.clear();
        studio.unplaced.push(deleted(&work()[1]));
        save_crew(&office_dir(t.path(), "studio"), &studio).unwrap();
        delete_office(t.path(), "studio").unwrap();
        let main = load_crew(t.path()).unwrap();
        assert!(main.unplaced.iter().any(|u| u.session.id == "new" && u.hidden == Some(true)));
    }

    #[test]
    fn a_build_keeps_what_changed_while_it_was_sorting() {
        let t = movable();
        let before = load_crew(&office_dir(t.path(), "studio")).unwrap();
        let next = built(t.path());
        // Meanwhile: someone is added in Studio, and the conversation is deleted in the first office.
        let mut studio = before.clone();
        studio.members.push(member("cy", &[]));
        save_crew(&office_dir(t.path(), "studio"), &studio).unwrap();
        let mut main = load_crew(t.path()).unwrap();
        main.members[0].sessions.clear();
        main.unplaced.push(deleted(&sess_in("a1", ToolId::ClaudeCode, "D:\\game")));
        save_crew(t.path(), &main).unwrap();
        settle(t.path(), "studio", &before, &next).unwrap();
        let studio = load_crew(&office_dir(t.path(), "studio")).unwrap();
        assert_eq!(studio.members.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["bo", "cy"]);
        assert_eq!(load_crew(t.path()).unwrap().unplaced.len(), 1);
    }

    #[test]
    fn sorting_adds_to_the_crew_as_it_is_by_then() {
        let before = crew_of(vec![member("ann", &[])]);
        let mut built = before.clone();
        built.members[0].sessions.push(session_ref(&work()[0]));
        built.members.push(member("cy", &[work()[1].clone()]));
        let mut fresh = before.clone();
        fresh.members.push(member("cy", &[]));
        apply_placed(&mut fresh, &before, &built, &Default::default());
        assert_eq!(fresh.members.iter().map(|m| (m.id.as_str(), m.sessions.len())).collect::<Vec<_>>(), [("ann", 1), ("cy", 0), ("cy-2", 1)]);
        // Set aside meanwhile: it stays aside.
        let mut fresh = before.clone();
        fresh.unplaced.push(deleted(&work()[0]));
        apply_placed(&mut fresh, &before, &built, &["codex:new".to_string()].into_iter().collect());
        assert!(fresh.members.iter().all(|m| m.sessions.is_empty()));
    }

    #[test]
    fn a_deeper_folder_wins_across_offices() {
        let (_t, mut all) = two(false);
        all[0].crew.as_mut().unwrap().members[0].set_work_folders(&["D:\\work".to_string()]);
        all[1].crew.as_mut().unwrap().members[0].set_work_folders(&["D:\\work\\shop".to_string()]);
        assert_eq!(owner_of(&all, &sess_in("z", ToolId::Codex, "D:\\work\\shop\\ui")), "studio");
        let who = locate(&all, &caller("D:\\work\\shop\\ui", None), None).unwrap();
        assert_eq!(who.member.id, "bo");
    }

    #[test]
    fn a_reset_office_keeps_its_conversations_to_itself() {
        let mut crew = crew_of(vec![member("ann", &[work()[0].clone()])]);
        crew.unplaced.push(deleted(&work()[1]));
        let empty = emptied(&crew);
        assert!(empty.members.is_empty());
        assert_eq!(empty.unplaced.iter().map(|u| (u.session.id.as_str(), u.hidden)).collect::<Vec<_>>(), [("new", Some(true)), ("a1", None)]);
    }
}
