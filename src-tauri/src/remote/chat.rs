//! The phone's conversation with the manager, and with nobody else: what it says is read from the
//! manager's history, and a message is typed into the manager's terminal here the way the desk does.
use super::pictures;
use super::screen::{choice_on_screen, Choice};
use crate::state::{now_ms, AppState};
use crewroom_core::staff::crew::{ref_key, session_key, Crew, CrewMember};
use crewroom_core::handoff::ReadTurnsOpts;
use crewroom_core::office::parse_ms;
use crewroom_core::talk::{read_talk, Picture, TalkTurn};
use crewroom_core::Session;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// The AI tools a manager conversation can be started in; the first installed one is used (as on the desk).
const TOOLS: &[&str] = &["claude", "codex", "agy", "gemini", "qwen", "cursor-agent", "devin"];
pub const MAX_MESSAGE: usize = 4000;
/// Turns the phone is given: the latest of a long conversation.
const TURNS: usize = 40;
const TURN_CHARS: usize = 6000;
const COLS: u16 = 120;
const ROWS: u16 = 40;

/// The message on its way. One at a time.
#[derive(Default)]
struct Outgoing {
    text: String,
    typed: bool,
    /// Turns the conversation had when the message was sent.
    before: usize,
    at: i64,
    error: Option<String>,
}

#[derive(Default)]
pub struct Chat {
    out: Mutex<Option<Outgoing>>,
    /// The pictures of the conversation the phone was last given, by id.
    pictures: Mutex<HashMap<String, Picture>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn lead(crew: &Crew) -> Option<&CrewMember> {
    crew.members.iter().find(|m| m.is_lead())
}

/// The manager's conversation the phone is in: the one with a terminal open here, else the latest.
pub(crate) fn current(app: &AppHandle, m: &CrewMember) -> Option<String> {
    let mine: Vec<String> = m.sessions.iter().map(ref_key).collect();
    let started_for_it = crate::term::new_talks().into_iter().filter(|(_, n)| n.member.as_deref() == Some(m.id.as_str())).max_by_key(|(_, n)| n.at).map(|(k, _)| k);
    if started_for_it.is_some() {
        return started_for_it;
    }
    let open: Vec<String> = crate::term::open_keys().into_iter().filter(|k| mine.contains(k)).collect();
    let state = app.state::<AppState>();
    let last = state.lock().last.clone();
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
    let Some(last) = state.lock().last.clone() else { return vec![] };
    let Some(s) = last.sessions.iter().find(|s| session_key(s) == key) else { return vec![] };
    read_talk(s, &ReadTurnsOpts { home: Some(&state.home), fs: None, max_length: Some(TURN_CHARS) }).unwrap_or_default()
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
            json!({ "role": role, "text": t.text, "steps": t.steps.len(), "pictures": pics })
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
    pub fn view(&self, app: &AppHandle) -> Value {
        let crew = app.state::<AppState>().lock().crew.clone();
        let Some(m) = lead(&crew) else { return json!({ "manager": null }) };
        let key = current(app, m);
        let all = key.as_deref().map(|k| talk(app, k)).unwrap_or_default();
        let turns = for_phone(&all, &mut lock(&self.pictures));
        let mut out = lock(&self.out);
        if out.as_ref().map_or(false, |o| o.typed && arrived(&all, o.before)) {
            *out = None;
        }
        json!({
            "manager": m.name,
            "turns": turns,
            "open": key.as_deref().map_or(false, crate::term::is_open),
            "question": key.as_deref().and_then(question),
            "sending": out.as_ref().map(|o| json!({ "text": o.text, "typed": o.typed, "error": o.error, "since": now_ms() - o.at })),
        })
    }

    /// What a colleague is doing, for reading only: a job's conversation, or a member's latest one.
    pub fn watch(&self, app: &AppHandle, id: &str) -> Option<Value> {
        let state = app.state::<AppState>();
        let crew = state.lock().crew.clone();
        let job = crewroom_core::jobs::get(&state.dir, id);
        let m = crew.members.iter().find(|m| m.id == job.as_ref().map_or(id, |j| j.to.as_str()))?;
        let key = match &job {
            Some(j) => j.key.clone(),
            None => current(app, m),
        };
        let all = key.as_deref().map(|k| talk(app, k)).unwrap_or_default();
        Some(json!({
            "who": m.name,
            "task": job.as_ref().map(|j| j.task.clone()),
            "turns": for_phone(&all, &mut lock(&self.pictures)),
            "asks": key.as_deref().map_or_else(Vec::new, |k| super::actions::asks_view(app, Some(k))),
        }))
    }

    /// A message from the phone is still being typed.
    pub fn busy(&self) -> bool {
        lock(&self.out).as_ref().map_or(false, |o| !o.typed && o.error.is_none())
    }

    /// A picture of the conversation the phone is showing; no other file can be asked for.
    pub fn picture(&self, id: &str) -> Option<(&'static str, Vec<u8>)> {
        let p = lock(&self.pictures).get(id).cloned()?;
        pictures::load(&p)
    }

    /// Takes a message to deliver; the delivery goes on after the phone has been answered.
    pub fn send(app: &AppHandle, text: &str, new_talk: bool) -> Result<(), String> {
        let text = clean(text);
        if text.is_empty() {
            return Err("empty".into());
        }
        let state = app.state::<AppState>();
        let crew = state.lock().crew.clone();
        let m = lead(&crew).ok_or("no-manager")?.clone();
        let before = if new_talk { 0 } else { current(app, &m).map_or(0, |k| talk(app, &k).len()) };
        {
            let remote = app.state::<super::Remote>();
            let mut out = lock(&remote.chat.out);
            // A message still being typed is not joined by a second one.
            if out.as_ref().map_or(false, |o| !o.typed && o.error.is_none()) {
                return Err("busy".into());
            }
            *out = Some(Outgoing { text: text.clone(), before, at: now_ms(), ..Default::default() });
        }
        let app = app.clone();
        std::thread::spawn(move || {
            let result = deliver(&app, &m, &text, new_talk);
            let remote = app.state::<super::Remote>();
            let mut out = lock(&remote.chat.out);
            if let Some(o) = out.as_mut() {
                match result {
                    Ok(()) => o.typed = true,
                    Err(e) => o.error = Some(e),
                }
            }
        });
        Ok(())
    }
}

/// Opens the manager's conversation when it is not running, waits for its input box and types the message.
pub(crate) fn deliver(app: &AppHandle, m: &CrewMember, text: &str, new_talk: bool) -> Result<(), String> {
    let known = if new_talk { None } else { current(app, m) };
    let (key, fresh) = match known {
        Some(k) if crate::term::is_open(&k) => (k, false),
        Some(k) => {
            crate::commands::open_talk(app, &k, COLS, ROWS)?;
            (k, true)
        }
        None => {
            let state = app.state::<AppState>();
            let installed: Vec<String> = state.lock().tools.iter().map(|t| t.id.to_string()).collect();
            let tool = TOOLS.iter().find(|id| installed.iter().any(|i| i == *id)).ok_or("no-tool")?;
            let opened = crate::commands::new_term(app, Some(m.id.clone()), tool.to_string(), COLS, ROWS, None, None)?;
            (opened["key"].as_str().ok_or("no-key")?.to_string(), true)
        }
    };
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
    fn a_message_cannot_press_keys() {
        assert_eq!(clean("  merhaba\r\nikinci satır\t!  "), "merhaba\nikinci satır\t!");
        assert_eq!(clean("a\x1b[201~\r\x03b\u{9b}c"), "a[201~bc");
        assert_eq!(clean("\x1b\r"), "");
        assert_eq!(clean(&"ş".repeat(MAX_MESSAGE + 5)).chars().count(), MAX_MESSAGE);
    }
}
