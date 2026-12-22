//! Conversations as read from their history files, kept for as long as the file stays the same.
//! A long conversation can be a history file of hundreds of MB; the desk and the phone ask for the
//! open conversation every couple of seconds, and it is read again only when the file changed.
//! Pictures kept inside the history are written out once (see `previews`), so what is kept here
//! holds where they are, not the pictures themselves.
use crewroom_core::handoff::ReadTurnsOpts;
use crewroom_core::staff::crew::session_key;
use crewroom_core::talk::{read_talk, TalkTurn};
use crewroom_core::Session;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Conversations kept, the latest read first.
const KEEP: usize = 3;
/// A conversation nobody asked for this long is let go.
const IDLE: Duration = Duration::from_secs(120);
/// The longest a single message is kept.
pub const MAX_TURN: usize = 100_000;

struct Kept {
    key: String,
    size: u64,
    at: Option<SystemTime>,
    turns: Arc<Vec<TalkTurn>>,
    used: Instant,
}

fn kept() -> MutexGuard<'static, Vec<Kept>> {
    static K: OnceLock<Mutex<Vec<Kept>>> = OnceLock::new();
    K.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The conversation's messages, from what was kept when its history file has not changed since.
/// `pictures` is where pictures kept inside the history are written out.
pub fn read(s: &Session, home: &Path, pictures: &Path) -> Option<Arc<Vec<TalkTurn>>> {
    let key = session_key(s);
    let meta = std::fs::metadata(&s.source_file).ok();
    let (size, at) = (meta.as_ref().map_or(0, |m| m.len()), meta.as_ref().and_then(|m| m.modified().ok()));
    if meta.is_some() {
        let mut list = kept();
        if let Some(i) = list.iter().position(|k| k.key == key && k.size == size && k.at == at) {
            let mut k = list.remove(i);
            k.used = Instant::now();
            let turns = k.turns.clone();
            list.insert(0, k);
            return Some(turns);
        }
    }
    let mut turns = read_talk(s, &ReadTurnsOpts { home: Some(home), fs: None, max_length: Some(MAX_TURN) }).ok()?;
    crate::previews::write_out(&mut turns, pictures);
    let turns = Arc::new(turns);
    let mut list = kept();
    list.retain(|k| k.key != key);
    list.insert(0, Kept { key, size, at, turns: turns.clone(), used: Instant::now() });
    list.truncate(KEEP);
    Some(turns)
}

/// Lets go of the conversations nobody has asked for in a while (none is open on the desk or the phone).
pub fn tidy() {
    kept().retain(|k| k.used.elapsed() < IDLE);
}
