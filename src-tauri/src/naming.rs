//! Conversation names kept by Crewroom (see `crewroom_core::titles`): shown on every conversation
//! after each reading, given by hand from the desk, and given again by the person's AI now and then.
use crate::engine::{lang_of, make_runner, push, st};
use crate::state::{ai_language, office_last, Last};
use crewroom_core::offices::load_all;
use crewroom_core::model::Session;
use crewroom_core::staff::crew::{now_iso, session_key};
use crewroom_core::staff::runner::LlmRunner;
use crewroom_core::titles::{self, Titles};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::AppHandle;

/// How often conversations are looked at for a new name.
const ROUND: Duration = Duration::from_secs(10 * 60);
/// The most conversations named in one round.
const PER_ROUND: usize = 3;

fn kept() -> &'static Mutex<Option<Titles>> {
    static T: OnceLock<Mutex<Option<Titles>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

fn with<R>(dir: &Path, f: impl FnOnce(&mut Titles) -> R) -> R {
    let mut g = kept().lock().unwrap_or_else(|e| e.into_inner());
    let t = g.get_or_insert_with(|| titles::load(dir));
    f(t)
}

/// Puts the kept names on freshly read conversations.
pub fn apply(dir: &Path, sessions: &mut [Session]) {
    with(dir, |t| titles::apply(sessions, t));
}

/// Shows the kept names on what was read last, at once, in every office.
fn reapply(app: &AppHandle) {
    let s = st(app);
    let Some(scanned) = s.lock().scanned.clone() else { return };
    let mut sessions = scanned.sessions.clone();
    apply(&s.dir, &mut sessions);
    let scanned = Arc::new(Last { sessions, live: scanned.live.clone() });
    let all = load_all(&s.dir);
    {
        let mut g = s.lock();
        g.last = Some(office_last(&all, &g.office, &scanned));
        g.scanned = Some(scanned);
    }
    push(app);
}

/// The person names a conversation; an empty name gives it back the tool's own.
pub fn rename(app: &AppHandle, key: &str, title: &str) -> Result<(), String> {
    let s = st(app);
    let last = s.lock().scanned.clone().ok_or("still-reading")?;
    let messages = last.sessions.iter().find(|x| session_key(x) == key).map(|x| x.user_messages).ok_or("That conversation is not on this computer any more.")?;
    with(&s.dir, |t| {
        titles::name_by_hand(t, key, title, messages, &now_iso());
        titles::save(&s.dir, t)
    })
    .map_err(|e| e.to_string())?;
    if title.trim().is_empty() {
        // Its own name comes back with the next reading.
        crate::engine::refresh(app);
    } else {
        reapply(app);
    }
    Ok(())
}

/// Now and then, names again the conversations whose talk went on a while (when the person allows it).
pub fn tick(app: &AppHandle) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    static RUNNING: AtomicBool = AtomicBool::new(false);
    let s = st(app);
    let (on, last) = {
        let g = s.lock();
        (g.settings.auto_titles && g.settings.ai_source != "none" && g.settings.onboarded, g.scanned.clone())
    };
    let Some(last) = last else { return };
    if !on || RUNNING.load(Ordering::SeqCst) {
        return;
    }
    {
        let mut at = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if at.is_some_and(|t| t.elapsed() < ROUND) {
            return;
        }
        *at = Some(Instant::now());
    }
    let due: Vec<Session> = with(&s.dir, |t| titles::due(&last.sessions, t, chrono::Utc::now(), PER_ROUND).into_iter().cloned().collect());
    if due.is_empty() {
        return;
    }
    RUNNING.store(true, Ordering::SeqCst);
    let app = app.clone();
    std::thread::spawn(move || {
        let s = st(&app);
        let language = ai_language(lang_of(&app));
        if let Some(runner) = make_runner(&app) {
            for conv in &due {
                let answer = runner.run_json(&titles::request(conv, language)).ok();
                let title = answer.as_ref().and_then(|v| v.get("title")).and_then(|v| v.as_str()).map(str::to_string);
                with(&s.dir, |t| {
                    titles::name_by_ai(t, conv, title.as_deref(), &now_iso());
                    let _ = titles::save(&s.dir, t);
                });
            }
            reapply(&app);
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
}
