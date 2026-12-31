//! The phone's conversations with the manager and the members: what they say is read from their
//! history, and a message is typed into their terminal here the way the desk does. The phone is shown
//! the conversation a message really went into, never one it only should have gone into.
use super::pictures;
use super::screen::{choice_on_screen, Choice};
use crate::state::{now_ms, AppState};
use crewroom_core::staff::crew::{ref_key, session_key, Crew, CrewMember};
use crewroom_core::office::parse_ms;
use crewroom_core::talk::{Picture, TalkTurn};
use crewroom_core::Session;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// The AI tools a manager without a tool of its own is started in; the first installed one is used (as on the desk).
const TOOLS: &[&str] = &["claude", "codex", "agy", "gemini", "qwen", "cursor-agent", "devin"];
pub const MAX_MESSAGE: usize = 4000;
/// Turns the phone is given: the latest of a long conversation.
const TURNS: usize = 40;
const TURN_CHARS: usize = 6000;
const COLS: u16 = 120;
const ROWS: u16 = 40;

/// Pictures the phone may have sent and not yet sent on with a message.
const MAX_WAITING_PICTURES: usize = 20;

/// A member's message on its way. One at a time for each member.
#[derive(Default)]
struct Outgoing {
    text: String,
    pictures: usize,
    typed: bool,
    /// Turns the conversation had when the message was sent.
    before: usize,
    at: i64,
    error: Option<String>,
    /// A new conversation was asked for. Until it is open, no conversation is shown, least of all the one before.
    fresh: bool,
    /// The conversation it went into, once that is known.
    into: Option<Followed>,
}

/// The conversation a message from the phone went into. A new conversation of a tool that is not
/// told its id has a stand-in key until its history shows up; it is known by when it was started.
#[derive(Clone, Debug, PartialEq)]
enum Followed {
    Key(String),
    New(i64),
}

#[derive(Default)]
pub struct Chat {
    /// By member id.
    out: Mutex<HashMap<String, Outgoing>>,
    /// The conversation each member's last message from the phone went into, by member id.
    followed: Mutex<HashMap<String, Followed>>,
    /// The pictures of the conversation the phone was last given, by id.
    pictures: Mutex<HashMap<String, Picture>>,
    /// Pictures the phone sent, by the id it was given, until a message takes them along.
    sent: Mutex<HashMap<String, PathBuf>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn lead(crew: &Crew) -> Option<&CrewMember> {
    crew.members.iter().find(|m| m.is_lead())
}

/// A member by id, or the manager when no id is given.
fn member<'a>(crew: &'a Crew, id: Option<&str>) -> Option<&'a CrewMember> {
    match id {
        Some(id) => crew.members.iter().find(|m| m.id == id),
        None => lead(crew),
    }
}

/// The key that conversation goes by now, while its terminal is still open here.
fn resolve(f: &Followed, member: &str) -> Option<String> {
    let key = match f {
        Followed::Key(k) => k.clone(),
        Followed::New(at) => crate::term::new_talks().into_iter().find(|(_, n)| n.at == *at && n.member.as_deref() == Some(member)).map(|(k, _)| k)?,
    };
    crate::term::is_open(&key).then_some(key)
}

fn follow(key: &str) -> Followed {
    match crate::term::new_talks().into_iter().find(|(k, n)| k == key && n.placeholder) {
        Some((_, n)) => Followed::New(n.at),
        None => Followed::Key(key.to_string()),
    }
}

/// What the phone is told about a conversation, so the person can see which one it is.
fn about(app: &AppHandle, key: &str) -> Value {
    let last = app.state::<AppState>().lock().scanned.clone();
    if let Some(s) = last.as_ref().and_then(|l| l.sessions.iter().find(|s| session_key(s) == key)) {
        // Crewroom's own first message (the brief) does not name a conversation.
        let said = s.prompts.iter().find(|p| !p.starts_with("Read ") && !p.starts_with("Re-read "));
        let title = s.title.clone().filter(|t| !t.trim().is_empty()).or_else(|| said.map(|p| p.chars().take(80).collect()));
        return json!({ "title": title, "started": s.started_at, "tool": s.tool.as_str(), "new": false });
    }
    let n = crate::term::new_talks().into_iter().find(|(k, _)| k == key).map(|(_, n)| n);
    let started = n.as_ref().and_then(|n| chrono::DateTime::from_timestamp_millis(n.at)).map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    json!({ "title": null, "started": started, "tool": n.map(|n| n.tool), "new": true })
}

/// The AI tool a new conversation of this member opens in: their own, else the one they were last
/// talked to in (the manager: the first installed of `TOOLS`).
fn tool_for(app: &AppHandle, m: &CrewMember) -> Result<String, String> {
    let installed: Vec<String> = app.state::<AppState>().lock().tools.iter().map(|t| t.id.to_string()).collect();
    if let Some(own) = m.profile.as_ref().and_then(|p| p.tool.clone()).filter(|t| installed.contains(t)) {
        return Ok(own);
    }
    let found = if m.is_lead() { TOOLS.iter().copied().find(|id| installed.iter().any(|i| i == id)) } else { crewroom_core::staff::start::job_tool(m, &installed) };
    found.map(str::to_string).ok_or_else(|| "no-tool".into())
}

/// The message as typed: the text, then where each picture from the phone is, so the tool can open it.
fn with_pictures(text: &str, files: &[PathBuf]) -> String {
    let mut out = text.to_string();
    for f in files {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("[{PICTURE_NOTE} {}]", f.display()));
    }
    out
}

/// How a picture from the phone is pointed to in a message; the phone hides these lines.
pub const PICTURE_NOTE: &str = "Picture from my phone:";

/// The manager's conversation the phone is in: the one with a terminal open here, else the latest.
pub(crate) fn current(app: &AppHandle, m: &CrewMember) -> Option<String> {
    let mine: Vec<String> = m.sessions.iter().map(ref_key).collect();
    let started_for_it = crate::term::new_talks().into_iter().filter(|(_, n)| n.member.as_deref() == Some(m.id.as_str())).max_by_key(|(_, n)| n.at).map(|(k, _)| k);
    if started_for_it.is_some() {
        return started_for_it;
    }
    let open: Vec<String> = crate::term::open_keys().into_iter().filter(|k| mine.contains(k)).collect();
    let state = app.state::<AppState>();
    let last = state.lock().scanned.clone();
    let theirs = last.iter().flat_map(|l| l.sessions.iter()).filter(|s| mine.contains(&session_key(s)));
    latest(theirs.clone().filter(|s| open.contains(&session_key(s))))
        .or_else(|| open.first().cloned())
        .or_else(|| latest(theirs))
}

/// The conversation something was said in last. Not the file's time: a tool touches the files of
/// old conversations when it closes.
fn latest<'a>(sessions: impl Iterator<Item = &'a Session>) -> Option<String> {
    let said = |s: &Session| s.last_reply_at.as_deref().map(parse_ms).unwrap_or(0.0).max(s.started_at.as_deref().map(parse_ms).unwrap_or(0.0));
    sessions.max_by(|a, b| said(a).total_cmp(&said(b))).map(session_key)
}

/// The conversation as its history has it.
fn talk(app: &AppHandle, key: &str) -> Vec<TalkTurn> {
    let state = app.state::<AppState>();
    let Some(last) = state.lock().scanned.clone() else { return vec![] };
    let Some(s) = last.sessions.iter().find(|s| session_key(s) == key) else { return vec![] };
    crate::talks::read(s, &state.home, &crate::commands::picture_cache(app)).map(|t| t.to_vec()).unwrap_or_default()
}

/// The latest turns as the phone is given them: pictures by id, kept in `kept` for when it asks.
fn for_phone(all: &[TalkTurn], kept: &mut HashMap<String, Picture>) -> Vec<Value> {
    kept.clear();
    all.iter()
        .skip(all.len().saturating_sub(TURNS))
        .map(|t| {
            let pics: Vec<Value> = t
                .pictures
                .iter()
                .map(|p| {
                    let id = pictures::id_of(p);
                    kept.insert(id.clone(), p.clone());
                    json!({ "id": id, "name": pictures::name_of(p) })
                })
                .collect();
            // What Crewroom typed to the manager is not something the person said.
            let role = if t.role == "person" && t.text.starts_with(crate::away::NOTE) { "note" } else { t.role.as_str() };
            let text: String = t.text.chars().take(TURN_CHARS).collect();
            json!({ "role": role, "text": text, "steps": t.steps.len(), "pictures": pics })
        })
        .collect()
}

/// A message has arrived once the history holds something the person said after it was sent. The
/// manager still writing its last answer does not count.
fn arrived(all: &[TalkTurn], before: usize) -> bool {
    all.iter().skip(before).any(|t| t.role == "person")
}

fn question(key: &str) -> Option<Choice> {
    choice_on_screen(&crate::term::screen(key)?.lines)
}

/// Line breaks and tabs stay; no other control character reaches the terminal, so a message cannot
/// end its own paste and type keys of its own.
pub fn clean(text: &str) -> String {
    let flat = text.replace("\r\n", "\n");
    flat.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).take(MAX_MESSAGE).collect::<String>().trim().to_string()
}

impl Chat {
    /// The conversation the phone shows for a member: the one its last message went into while that is
    /// open here, else the member's current one.
    fn key_for(&self, app: &AppHandle, m: &CrewMember) -> Option<String> {
        lock(&self.followed).get(&m.id).and_then(|f| resolve(f, &m.id)).or_else(|| current(app, m))
    }

    /// A member's conversation (the manager's when no id is given), to read and write in.
    pub fn view(&self, app: &AppHandle, id: Option<&str>) -> Option<Value> {
        let crew = app.state::<AppState>().lock().crew.clone();
        let m = member(&crew, id)?;
        let opening_new = lock(&self.out).get(&m.id).map_or(false, |o| o.fresh && o.into.is_none() && o.error.is_none());
        let key = if opening_new { None } else { self.key_for(app, m) };
        let all = key.as_deref().map(|k| talk(app, k)).unwrap_or_default();
        let turns = for_phone(&all, &mut lock(&self.pictures));
        let mut out = lock(&self.out);
        let landed = out.get(&m.id).map_or(false, |o| o.typed && o.into.as_ref().and_then(|f| resolve(f, &m.id)).is_some_and(|k| key.as_deref() == Some(k.as_str())) && arrived(&all, o.before));
        if landed {
            out.remove(&m.id);
        }
        let sending = out.get(&m.id).map(|o| json!({ "text": o.text, "pictures": o.pictures, "typed": o.typed, "error": o.error, "fresh": o.fresh, "since": now_ms() - o.at }));
        drop(out);
        Some(json!({
            "id": m.id,
            "who": m.name,
            "lead": m.is_lead(),
            "turns": turns,
            "talk": key.as_deref().map(|k| about(app, k)),
            "open": key.as_deref().map_or(false, crate::term::is_open),
            "question": key.as_deref().and_then(question),
            "asks": key.as_deref().map_or_else(Vec::new, |k| super::actions::asks_view(app, Some(k))),
            "sending": sending,
        }))
    }

    /// Keeps a picture the phone sent until a message takes it along; gives the id to send it with.
    pub fn take_picture(&self, dir: &Path, bytes: &[u8]) -> Result<String, String> {
        let file = pictures::keep(dir, bytes)?;
        let id = super::devices::new_key()[..24].to_string();
        let mut sent = lock(&self.sent);
        if sent.len() >= MAX_WAITING_PICTURES {
            sent.clear();
        }
        sent.insert(id.clone(), file);
        Ok(id)
    }

    /// What a colleague is doing, for reading only: a job's conversation, or a member's latest one.
    pub fn watch(&self, app: &AppHandle, id: &str) -> Option<Value> {
        let state = app.state::<AppState>();
        let members = crate::engine::everyone(app);
        let job = crewroom_core::jobs::get(&state.dir, id);
        let m = members.iter().find(|m| m.id == job.as_ref().map_or(id, |j| j.to.as_str()))?;
        let key = match &job {
            Some(j) => j.key.clone(),
            None => self.key_for(app, m),
        };
        let all = key.as_deref().map(|k| talk(app, k)).unwrap_or_default();
        Some(json!({
            "who": m.name,
            "task": job.as_ref().map(|j| j.task.clone()),
            "turns": for_phone(&all, &mut lock(&self.pictures)),
            "asks": key.as_deref().map_or_else(Vec::new, |k| super::actions::asks_view(app, Some(k))),
        }))
    }

    /// A picture of the conversation the phone is showing; no other file can be asked for.
    pub fn picture(&self, id: &str) -> Option<(&'static str, Vec<u8>)> {
        let p = lock(&self.pictures).get(id).cloned()?;
        pictures::load(&p)
    }

    /// A message from the phone is still being typed.
    pub fn busy(&self) -> bool {
        lock(&self.out).values().any(|o| !o.typed && o.error.is_none())
    }

    /// Takes a message for a member (the manager when no id is given) to deliver; the delivery goes
    /// on after the phone has been answered.
    pub fn send(app: &AppHandle, id: Option<&str>, text: &str, new_talk: bool, pictures: &[String]) -> Result<(), String> {
        let text = clean(text);
        let remote = app.state::<super::Remote>();
        let chat = &remote.chat;
        let files: Vec<PathBuf> = {
            let sent = lock(&chat.sent);
            pictures.iter().map(|p| sent.get(p).cloned().ok_or("picture-gone")).collect::<Result<_, _>>()?
        };
        if text.is_empty() && files.is_empty() {
            return Err("empty".into());
        }
        let crew = app.state::<AppState>().lock().crew.clone();
        let m = member(&crew, id).ok_or(if id.is_some() { "no-member" } else { "no-manager" })?.clone();
        let before = if new_talk { 0 } else { chat.key_for(app, &m).map_or(0, |k| talk(app, &k).len()) };
        {
            let mut out = lock(&chat.out);
            // A message still being typed is not joined by a second one.
            if out.get(&m.id).map_or(false, |o| !o.typed && o.error.is_none()) {
                return Err("busy".into());
            }
            out.insert(m.id.clone(), Outgoing { text: text.clone(), pictures: files.len(), before, at: now_ms(), fresh: new_talk, ..Default::default() });
        }
        {
            let mut sent = lock(&chat.sent);
            for p in pictures {
                sent.remove(p);
            }
        }
        let message = with_pictures(&text, &files);
        let app = app.clone();
        std::thread::spawn(move || {
            let remote = app.state::<super::Remote>();
            let chat = &remote.chat;
            let result = deliver(&app, &m, &message, new_talk, |key| {
                let f = follow(key);
                lock(&chat.followed).insert(m.id.clone(), f.clone());
                if let Some(o) = lock(&chat.out).get_mut(&m.id) {
                    o.into = Some(f);
                }
            });
            let mut out = lock(&chat.out);
            if let Some(o) = out.get_mut(&m.id) {
                match result {
                    Ok(()) => o.typed = true,
                    Err(e) => o.error = Some(e),
                }
            }
        });
        Ok(())
    }
}

/// Opens a member's conversation when it is not running (a new one when asked), waits for its input
/// box and types the message. `opened` is told which conversation it is as soon as that is known.
pub(crate) fn deliver(app: &AppHandle, m: &CrewMember, text: &str, new_talk: bool, opened: impl FnOnce(&str)) -> Result<(), String> {
    let known = if new_talk { None } else { app.state::<super::Remote>().chat.key_for(app, m) };
    let (key, fresh) = match known {
        Some(k) if crate::term::is_open(&k) => (k, false),
        Some(k) => {
            crate::commands::open_talk(app, &k, COLS, ROWS)?;
            (k, true)
        }
        None => {
            let started = crate::commands::new_term(app, Some(m.id.clone()), tool_for(app, m)?, COLS, ROWS, None, None, false)?;
            (started["key"].as_str().ok_or("no-key")?.to_string(), true)
        }
    };
    opened(&key);
    if fresh {
        // No window is drawing this terminal yet, so what the tool asks of its screen is answered here.
        crate::term::set_unattended(&key);
        crate::engine::push(app);
        settle(&key)?;
    }
    type_into(&key, text)
}

/// Types a message into a running conversation and sends it, unless a question is on its screen.
pub(crate) fn type_into(key: &str, text: &str) -> Result<(), String> {
    if question(key).is_some() {
        return Err("asking".into());
    }
    let pastes = crate::term::screen(key).ok_or("term-closed")?.pastes;
    let typed = if pastes { format!("\x1b[200~{}\x1b[201~", text.replace('\n', "\r")) } else { text.split_whitespace().collect::<Vec<_>>().join(" ") };
    crate::term::write(key, &typed)?;
    std::thread::sleep(Duration::from_millis(250));
    // A question may have come up while the text went in; Enter would answer it.
    if question(key).is_some() {
        return Err("asking".into());
    }
    crate::term::write(key, "\r")
}

/// Waits until a just started tool takes input: it turns pasting on for its input box; one that never
/// does is taken to be ready once it has printed something and then stayed quiet.
pub(crate) fn settle(key: &str) -> Result<(), String> {
    let from = Instant::now();
    let mut boxed: Option<Instant> = None;
    while from.elapsed() < Duration::from_secs(25) {
        std::thread::sleep(Duration::from_millis(250));
        let s = crate::term::screen(key).ok_or("term-closed")?;
        if s.pastes {
            if boxed.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(1) {
                return Ok(());
            }
        } else {
            boxed = None;
            if s.quiet.map_or(false, |q| q > Duration::from_secs(6)) {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crewrooms_own_notes_are_not_shown_as_the_persons_words() {
        let all = vec![turn("person", &format!("{}\n\nAda's job j1 is done.", crate::away::NOTE), vec![]), turn("person", "selam", vec![])];
        let given = for_phone(&all, &mut HashMap::new());
        assert_eq!((given[0]["role"].as_str(), given[1]["role"].as_str()), (Some("note"), Some("person")));
    }

    fn turn(role: &str, text: &str, pictures: Vec<Picture>) -> TalkTurn {
        TalkTurn { role: role.into(), text: text.into(), steps: vec![], pictures }
    }

    #[test]
    fn the_phone_gets_the_latest_turns_and_pictures_only_by_id() {
        let shot = Picture { path: Some(r"C:\Users\me\shot.png".into()), data: None };
        let inline = Picture { path: None, data: Some("data:image/png;base64,aGVsbG8=".into()) };
        let mut all: Vec<TalkTurn> = (0..TURNS + 5).map(|i| turn("person", &i.to_string(), vec![])).collect();
        all.push(turn("assistant", "bak", vec![shot.clone(), inline.clone()]));
        let mut kept = HashMap::from([("old".to_string(), shot.clone())]);
        let given = for_phone(&all, &mut kept);
        assert_eq!(given.len(), TURNS);
        assert_eq!(given[0]["text"], "6");
        let text = serde_json::to_string(&given).unwrap();
        assert!(text.contains("shot.png") && !text.contains("Users") && !text.contains("base64"), "{text}");
        assert_eq!(kept.len(), 2, "only what is on the screen can be asked for");
        assert_eq!(kept[given[TURNS - 1]["pictures"][1]["id"].as_str().unwrap()], inline);
    }

    #[test]
    fn a_message_has_arrived_when_the_history_shows_it_not_when_the_answer_before_grows() {
        let mut all = vec![turn("person", "a", vec![]), turn("assistant", "b", vec![])];
        all.push(turn("assistant", "still answering the one before", vec![]));
        assert!(!arrived(&all, 2));
        all.push(turn("person", "c", vec![]));
        assert!(arrived(&all, 2));
        assert!(!arrived(&[], 0));
    }

    #[test]
    fn pictures_from_the_phone_go_along_as_where_they_are() {
        let shot = PathBuf::from(r"C:\Users\me\.crewroom\remote\inbox\ab12.png");
        assert_eq!(with_pictures("bak", &[shot.clone()]), format!("bak\n[{PICTURE_NOTE} {}]", shot.display()));
        assert_eq!(with_pictures("", &[shot.clone()]), format!("[{PICTURE_NOTE} {}]", shot.display()), "a picture alone");
        assert_eq!(with_pictures("yalnız yazı", &[]), "yalnız yazı");
    }

    #[test]
    fn a_message_cannot_press_keys() {
        assert_eq!(clean("  merhaba\r\nikinci satır\t!  "), "merhaba\nikinci satır\t!");
        assert_eq!(clean("a\x1b[201~\r\x03b\u{9b}c"), "a[201~bc");
        assert_eq!(clean("\x1b\r"), "");
        assert_eq!(clean(&"ş".repeat(MAX_MESSAGE + 5)).chars().count(), MAX_MESSAGE);
    }
}
