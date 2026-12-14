//! What the person can do from the phone beyond talking: answer a permission question, start or
//! decline a job, and stop work.
use super::screen::{choice_on_screen, Choice};
use crate::state::AppState;
use crewroom_core::jobs::{self, JobState};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// A question some conversation here is waiting on.
struct Ask {
    id: String,
    who: String,
    key: String,
    choice: Choice,
}

/// The id stands for the question as it is: another question, or the same one elsewhere, has another.
fn ask_id(key: &str, c: &Choice) -> String {
    let what = format!("{key}\n{}\n{}", c.lines.join("\n"), c.options.join("\n"));
    Sha256::digest(what.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Answers that stop the tool from asking again are given at the computer only.
pub fn lasting(option: &str) -> bool {
    let o = option.to_lowercase();
    ["don't ask", "don’t ask", "never ask", "always", "allow all", "all edits", "all commands", "session", "auto-accept", "auto-approve", "bir daha sorma", "her zaman"].iter().any(|w| o.contains(w))
}

/// Who is asking: the manager's terminal and those of jobs at work.
fn asks(app: &AppHandle) -> Vec<Ask> {
    let state = app.state::<AppState>();
    let crew = state.lock().crew.clone();
    let name = |id: &str| crew.members.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_default();
    let mut keys: Vec<(String, String)> = jobs::all_jobs(&state.dir)
        .into_iter()
        .filter(|j| matches!(j.state, JobState::Running | JobState::Stuck | JobState::Done))
        .filter_map(|j| j.key.map(|k| (k, name(&j.to))))
        .collect();
    if let Some(m) = crew.members.iter().find(|m| m.is_lead()) {
        if let Some(k) = super::chat::current(app, m) {
            keys.push((k, m.name.clone()));
        }
    }
    let mut seen = std::collections::HashSet::new();
    keys.into_iter()
        .filter(|(k, _)| seen.insert(k.clone()))
        .filter_map(|(key, who)| {
            let choice = choice_on_screen(&crate::term::screen(&key)?.lines)?;
            Some(Ask { id: ask_id(&key, &choice), who, key, choice })
        })
        .collect()
}

/// The questions on screens here and, when jobs do not start by themselves, those waiting for Start.
pub fn view(app: &AppHandle) -> Value {
    let state = app.state::<AppState>();
    let crew = state.lock().crew.clone();
    let name = |id: &str| crew.members.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_default();
    let by_hand = !crate::away::auto_start(app);
    let waiting: Vec<Value> = jobs::all_jobs(&state.dir)
        .iter()
        .filter(|j| by_hand && j.state == JobState::Asked)
        .map(|j| json!({ "id": j.id, "to": name(&j.to), "task": j.task, "why": j.why, "folder": j.folder, "carriesOn": j.session.is_some() }))
        .collect();
    json!({ "asks": asks_view(app, None), "waiting": waiting })
}

/// The permission questions as the phone shows them: all of them, or one conversation's.
pub fn asks_view(app: &AppHandle, only: Option<&str>) -> Vec<Value> {
    asks(app)
        .iter()
        .filter(|a| only.map_or(true, |k| a.key == k))
        .map(|a| json!({ "id": a.id, "who": a.who, "lines": a.choice.lines, "options": a.choice.options.iter().map(|o| json!({ "text": o, "here": !lasting(o) })).collect::<Vec<_>>() }))
        .collect()
}

/// Moves the tool's cursor to the answer and takes it, when the question is still the same one.
fn answer(app: &AppHandle, id: &str, option: usize) -> Result<(), String> {
    let ask = asks(app).into_iter().find(|a| a.id == id).ok_or("question-gone")?;
    let text = ask.choice.options.get(option).ok_or("question-gone")?.clone();
    if lasting(&text) {
        return Err("at-computer".into());
    }
    let step = if option > ask.choice.marked { "\x1b[B" } else { "\x1b[A" };
    for _ in 0..option.abs_diff(ask.choice.marked) {
        crate::term::write(&ask.key, step)?;
        std::thread::sleep(Duration::from_millis(80));
    }
    std::thread::sleep(Duration::from_millis(200));
    // Enter only on the answer that was asked for.
    let now = crate::term::screen(&ask.key).and_then(|s| choice_on_screen(&s.lines)).ok_or("question-gone")?;
    if ask_id(&ask.key, &now) != id || now.marked != option {
        return Err("question-gone".into());
    }
    crate::term::write(&ask.key, "\r")?;
    let dir = app.state::<AppState>().dir.clone();
    crate::away::note(&dir, format!("The person answered {}'s question from their phone with \"{text}\".", ask.who));
    Ok(())
}

/// Whether doing this needs the PIN. Stopping and declining only hold things back.
pub fn needs_pin(kind: &str) -> bool {
    !matches!(kind, "refuse" | "stop" | "stopAll")
}

pub fn act(app: &AppHandle, what: &Value) -> Result<(), String> {
    let dir = app.state::<AppState>().dir.clone();
    let id = what["id"].as_str().unwrap_or("");
    fn err<E: std::fmt::Display>(e: E) -> String {
        e.to_string()
    }
    let stop = |id: &str| -> Result<(), String> {
        let j = jobs::advance(&dir, id, &[JobState::Running, JobState::Stopping, JobState::Stuck], JobState::Stopped, None, None).map_err(err)?;
        if let Some(k) = &j.key {
            crate::term::close(k);
        }
        Ok(())
    };
    match what["kind"].as_str().unwrap_or("") {
        "answer" => answer(app, id, what["option"].as_u64().ok_or("question-gone")? as usize)?,
        "start" => {
            crate::commands::start_job(app, id, 120, 40, true)?;
        }
        "refuse" => {
            jobs::advance(&dir, id, &[JobState::Asked], JobState::Refused, None, None).map_err(err)?;
        }
        "stop" => stop(id)?,
        "stopAll" => {
            for j in jobs::all_jobs(&dir) {
                match j.state {
                    JobState::Asked => drop(jobs::advance(&dir, &j.id, &[JobState::Asked], JobState::Refused, None, None)),
                    JobState::Running | JobState::Stopping | JobState::Stuck => drop(stop(&j.id)),
                    _ => {}
                }
            }
        }
        _ => return Err("unknown".into()),
    }
    crate::engine::push(app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lasting_permissions_are_not_given_from_the_phone() {
        for o in ["Yes, and don't ask again for npm test commands", "Yes, allow all edits during this session (shift+tab)", "Allow always", "Evet, bir daha sorma"] {
            assert!(lasting(o), "{o}");
        }
        for o in ["Yes", "No", "No, and tell Claude what to do differently (esc)", "Yes, I trust this folder"] {
            assert!(!lasting(o), "{o}");
        }
        assert!(needs_pin("answer") && needs_pin("start") && needs_pin("anything new"));
        assert!(!needs_pin("stopAll") && !needs_pin("refuse"));
    }

    #[test]
    fn another_question_has_another_id() {
        let c = Choice { lines: vec!["Run npm test?".into()], options: vec!["Yes".into(), "No".into()], marked: 0 };
        assert_eq!(ask_id("a", &c), ask_id("a", &Choice { marked: 1, ..c.clone() }), "where the cursor is does not matter");
        assert_ne!(ask_id("a", &c), ask_id("b", &c));
        assert_ne!(ask_id("a", &c), ask_id("a", &Choice { lines: vec!["Delete everything?".into()], ..c.clone() }));
    }
}
