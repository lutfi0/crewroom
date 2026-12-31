//! Terminals that run inside Crewroom: the person's own AI tool, started the usual way, in a
//! pseudo-terminal whose screen the window shows. Crewroom never reads meaning out of that screen;
//! it only carries bytes between the tool and the window, so a tool can change how it looks freely.
//!
//! One terminal per conversation, kept by its `tool:id` key. A terminal lives until its tool exits,
//! the person closes it, or Crewroom quits.

use crewroom_core::launch::{is_safe_command, process_clean_env};
use portable_pty::{native_pty_system, Child, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter};

/// How much of a terminal's past output is kept, so its screen can be drawn again when the person comes back to it.
const KEEP_BYTES: usize = 400_000;

/// Output already sent to the window. `end` counts every byte ever sent, so the window can tell
/// which pieces it has drawn.
#[derive(Default)]
struct Back {
    text: String,
    end: u64,
    /// Which terminal this is: a conversation can get a new one after its tool closed, and what the
    /// earlier one still says must not be taken for the new one's.
    id: u64,
}

/// A terminal started for a conversation that did not exist yet.
#[derive(Clone, Debug)]
pub struct NewTalk {
    /// The history tool the conversation will show up in (`claude-code`), or the launcher's id when Crewroom cannot read it.
    pub tool: String,
    pub member: Option<String>,
    /// When it was started, in ms since the epoch.
    pub at: i64,
    pub cwd: String,
    /// Its key is a placeholder until the tool has written the conversation; then the terminal takes the real one.
    pub placeholder: bool,
}

struct Term {
    /// The conversation's key. It changes once, when a new conversation gets its real one.
    key: Arc<Mutex<String>>,
    new: Option<NewTalk>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    back: Arc<Mutex<Back>>,
    shown: Arc<Mutex<Shown>>,
}

/// The screen as the tool has drawn it, for reading it where no window does.
struct Shown {
    screen: vt100::Parser,
    last: Option<std::time::Instant>,
    /// No window is drawing this terminal, so the questions a tool asks of its screen are answered here.
    unattended: bool,
}

/// What a tool's screen says now.
pub struct Screen {
    pub lines: Vec<String>,
    /// The tool takes pasted text as one piece: its input box is on.
    pub pastes: bool,
    /// How long since it last printed anything. None before the first output.
    pub quiet: Option<std::time::Duration>,
}

/// Where the cursor is, the question Windows asks before a program in a terminal prints anything.
const WHERE_IS_THE_CURSOR: &str = "\x1b[6n";

fn cursor_report(s: &vt100::Parser) -> String {
    let (row, col) = s.screen().cursor_position();
    format!("\x1b[{};{}R", row + 1, col + 1)
}

pub fn screen(key: &str) -> Option<Screen> {
    let shown = lock(terms()).get(key)?.shown.clone();
    let s = lock(&shown);
    let (_, cols) = s.screen.screen().size();
    Some(Screen {
        lines: s.screen.screen().rows(0, cols).collect(),
        pastes: s.screen.screen().bracketed_paste(),
        quiet: s.last.map(|l| l.elapsed()),
    })
}

/// Says that no window draws this terminal, until one joins it.
pub fn set_unattended(key: &str) {
    let answer = lock(terms()).get(key).and_then(|t| {
        let mut s = lock(&t.shown);
        s.unattended = true;
        let asked = lock(&t.back).text.contains(WHERE_IS_THE_CURSOR);
        asked.then(|| cursor_report(&s.screen))
    });
    if let Some(a) = answer {
        let _ = write(key, &a);
    }
}

fn terms() -> &'static Mutex<HashMap<String, Term>> {
    static TERMS: OnceLock<Mutex<HashMap<String, Term>>> = OnceLock::new();
    TERMS.get_or_init(Default::default)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize { rows: rows.clamp(5, 500), cols: cols.clamp(20, 1000), pixel_width: 0, pixel_height: 0 }
}

/// Splits a command line built by `launch.rs` into its arguments. Those lines only ever quote with
/// double quotes and never escape, which `is_safe_command` guarantees.
pub fn split_args(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// The whole text that can be shown from `pending`, leaving the bytes of a character that has not fully arrived.
fn take_text(pending: &mut Vec<u8>) -> String {
    let keep = match std::str::from_utf8(pending) {
        Ok(_) => 0,
        // Bytes that can never become a character are shown as one, so the stream cannot stall on them.
        Err(e) if e.error_len().is_some() => 0,
        Err(e) => pending.len() - e.valid_up_to(),
    };
    let cut = pending.len() - keep;
    let text = String::from_utf8_lossy(&pending[..cut]).into_owned();
    pending.drain(..cut);
    text
}

fn remember(back: &mut Back, text: &str) {
    back.text.push_str(text);
    back.end += text.len() as u64;
    if back.text.len() > KEEP_BYTES {
        let mut cut = back.text.len() - KEEP_BYTES;
        while !back.text.is_char_boundary(cut) {
            cut += 1;
        }
        back.text.drain(..cut);
    }
}

/// What the window needs to draw a terminal it is joining: the output so far and where it ends.
fn snapshot(back: &Mutex<Back>, fresh: bool) -> Value {
    let b = lock(back);
    json!({ "replay": b.text, "end": b.end, "fresh": fresh, "id": b.id })
}

/// Whether a terminal is open for this conversation.
pub fn is_open(key: &str) -> bool {
    lock(terms()).contains_key(key) || lock(waiting()).contains_key(key)
}

/// A new conversation's tool that starts once a window shows its terminal.
struct Waiting {
    line: String,
    cwd: PathBuf,
    new: NewTalk,
}

/// New conversations started from a window wait here for it to say how big their terminal is.
/// A tool started at a guessed size and resized a moment later can leave part of its first screen
/// behind (Codex's welcome picture), so it is started at the size it will be shown at.
fn waiting() -> &'static Mutex<HashMap<String, Waiting>> {
    static W: OnceLock<Mutex<HashMap<String, Waiting>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Keeps a new conversation's tool until a window joins its terminal (`open` starts it then).
pub fn start_when_shown(key: &str, command_line: &str, cwd: &Path, new: NewTalk) -> Result<(), String> {
    if !is_safe_command(command_line) {
        return Err("Refusing to run a command with shell control characters.".into());
    }
    if lock(terms()).contains_key(key) {
        return Ok(());
    }
    lock(waiting()).insert(key.to_string(), Waiting { line: command_line.to_string(), cwd: cwd.to_path_buf(), new });
    Ok(())
}

/// The conversations that have a terminal open.
pub fn open_keys() -> Vec<String> {
    lock(terms()).keys().cloned().collect()
}

/// Starts `command_line` in a new pseudo-terminal.
fn start(command_line: &str, cwd: &Path, cols: u16, rows: u16) -> Result<(Box<dyn MasterPty + Send>, Box<dyn Child + Send + Sync>), String> {
    let pair = native_pty_system().openpty(size(cols, rows)).map_err(|e| e.to_string())?;
    // The tool is started through the shell, as a terminal would, so `claude` finds `claude.cmd` or `claude.exe`.
    let mut cmd = if cfg!(windows) {
        let mut c = CommandBuilder::new("cmd.exe");
        c.arg("/c");
        c.args(split_args(command_line));
        c
    } else {
        let mut c = CommandBuilder::new("/bin/sh");
        c.args(["-c", command_line]);
        c
    };
    cmd.cwd(cwd);
    cmd.env_clear();
    for (k, v) in process_clean_env() {
        cmd.env(k, v);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);
    Ok((pair.master, child))
}

/// The terminals started for conversations that were new, by key.
pub fn new_talks() -> Vec<(String, NewTalk)> {
    let mut out: Vec<(String, NewTalk)> = lock(terms()).iter().filter_map(|(k, t)| t.new.clone().map(|n| (k.clone(), n))).collect();
    out.extend(lock(waiting()).iter().map(|(k, w)| (k.clone(), w.new.clone())));
    out
}

/// Gives a new conversation's terminal its real key, once the tool has written the conversation.
pub fn rename(app: &AppHandle, from: &str, to: &str) -> bool {
    {
        let mut all = lock(terms());
        if all.contains_key(to) {
            return false;
        }
        let Some(mut t) = all.remove(from) else { return false };
        *lock(&t.key) = to.to_string();
        if let Some(n) = t.new.as_mut() {
            n.placeholder = false;
        }
        all.insert(to.to_string(), t);
    }
    // A terminal shown in a window of its own stays there under its new key.
    {
        let mut out = lock(popped());
        if let Some(label) = out.remove(from) {
            out.insert(to.to_string(), label);
        }
    }
    let _ = app.emit("term:moved", json!({ "from": from, "to": to }));
    emit_popped(app);
    true
}

/// Terminals the person moved into a window of their own: conversation key to window label. The tool
/// keeps running in the same terminal; only where it is shown changes.
pub fn popped() -> &'static Mutex<HashMap<String, String>> {
    static P: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The conversations whose terminal is in a window of its own.
pub fn popped_keys() -> Vec<String> {
    let mut keys: Vec<String> = lock(popped()).keys().cloned().collect();
    keys.sort();
    keys
}

/// Tells every window which terminals are in windows of their own now.
pub fn emit_popped(app: &AppHandle) {
    let _ = app.emit("term:popped", json!(popped_keys()));
}

/// Joins the conversation's terminal, starting `command_line` in `cwd` when there is none yet.
pub fn open(app: &AppHandle, key: &str, command_line: &str, cwd: &Path, cols: u16, rows: u16) -> Result<Value, String> {
    open_as(app, key, command_line, cwd, cols, rows, None)
}

/// `open`, saying the terminal is for a conversation that is new.
pub fn open_as(app: &AppHandle, key: &str, command_line: &str, cwd: &Path, cols: u16, rows: u16, new: Option<NewTalk>) -> Result<Value, String> {
    if let Some(t) = lock(terms()).get(key) {
        // A window is joining: it answers for the screen from now on.
        lock(&t.shown).unattended = false;
        return Ok(snapshot(&t.back, false));
    }
    // A new conversation that waited for a window to say its size starts now, at that size.
    let kept = lock(waiting()).remove(key);
    let (command_line, cwd, new) = match &kept {
        Some(w) => (w.line.as_str(), w.cwd.as_path(), Some(w.new.clone())),
        None => (command_line, cwd, new),
    };
    if command_line.trim().is_empty() {
        return Err("gone".into());
    }
    if !is_safe_command(command_line) {
        return Err("Refusing to run a command with shell control characters.".into());
    }
    let (master, mut child) = start(command_line, cwd, cols, rows)?;
    let mut reader = master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = master.take_writer().map_err(|e| e.to_string())?;
    let killer = child.clone_killer();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let back = Arc::new(Mutex::new(Back { id, ..Default::default() }));
    let started = back.clone();
    let shared = Arc::new(Mutex::new(key.to_string()));
    let pty = size(cols, rows);
    let shown = Arc::new(Mutex::new(Shown { screen: vt100::Parser::new(pty.rows, pty.cols, 0), last: None, unattended: false }));

    {
        let mut all = lock(terms());
        // Two requests for the same conversation at once: the first terminal wins, this one is closed.
        if let Some(t) = all.get(key) {
            let _ = child.kill();
            return Ok(snapshot(&t.back, false));
        }
        all.insert(key.to_string(), Term { key: shared.clone(), new, master, writer, killer, back: back.clone(), shown: shown.clone() });
    }

    let (app_r, key_r, back_r) = (app.clone(), shared.clone(), back.clone());
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut pending: Vec<u8> = vec![];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            pending.extend_from_slice(&buf[..n]);
            let text = take_text(&mut pending);
            if text.is_empty() {
                continue;
            }
            let end = {
                let mut b = lock(&back_r);
                remember(&mut b, &text);
                b.end
            };
            let key = lock(&key_r).clone();
            let answer = {
                let mut s = lock(&shown);
                s.screen.process(text.as_bytes());
                s.last = Some(std::time::Instant::now());
                (s.unattended && text.contains(WHERE_IS_THE_CURSOR)).then(|| cursor_report(&s.screen))
            };
            if let Some(a) = answer {
                let _ = write(&key, &a);
            }
            let _ = app_r.emit("term:data", json!({ "key": key, "data": text, "end": end, "id": id }));
        }
    });

    let (app_w, key_w) = (app.clone(), shared);
    std::thread::spawn(move || {
        let code = child.wait().ok().map(|s| s.exit_code());
        // Only this terminal is forgotten: a newer one opened for the same conversation stays.
        let mut all = lock(terms());
        let key_w = lock(&key_w).clone();
        if all.get(&key_w).map_or(false, |t| Arc::ptr_eq(&t.back, &back)) {
            all.remove(&key_w);
        }
        drop(all);
        let _ = app_w.emit("term:exit", json!({ "key": key_w, "code": code, "id": id }));
    });

    Ok(snapshot(&started, true))
}

/// Types into the terminal.
pub fn write(key: &str, data: &str) -> Result<(), String> {
    let mut all = lock(terms());
    let t = all.get_mut(key).ok_or("term-closed")?;
    t.writer.write_all(data.as_bytes()).and_then(|_| t.writer.flush()).map_err(|e| e.to_string())
}

pub fn resize(key: &str, cols: u16, rows: u16) -> Result<(), String> {
    match lock(terms()).get(key) {
        Some(t) => {
            let s = size(cols, rows);
            lock(&t.shown).screen.screen_mut().set_size(s.rows, s.cols);
            t.master.resize(s).map_err(|e| e.to_string())
        }
        None => Ok(()),
    }
}

/// Stops the tool and closes its terminal. The conversation itself stays in the tool's history.
pub fn close(key: &str) {
    lock(waiting()).remove(key);
    if let Some(mut t) = lock(terms()).remove(key) {
        let _ = t.killer.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_command_line_on_spaces_outside_quotes() {
        assert_eq!(split_args("claude --resume abc-1"), vec!["claude", "--resume", "abc-1"]);
        assert_eq!(split_args(r#"claude --plugin-dir "C:\My Files\x" --agent crewroom:ada"#), vec!["claude", "--plugin-dir", r"C:\My Files\x", "--agent", "crewroom:ada"]);
        assert_eq!(split_args(r#"codex resume a -c "developer_instructions='Read it'"  "" "#), vec!["codex", "resume", "a", "-c", "developer_instructions='Read it'", ""]);
        assert!(split_args("   ").is_empty());
    }

    #[test]
    fn holds_back_a_character_that_arrived_in_two_pieces() {
        let bytes = "aş".as_bytes();
        let mut pending = bytes[..2].to_vec();
        assert_eq!(take_text(&mut pending), "a");
        pending.push(bytes[2]);
        assert_eq!(take_text(&mut pending), "ş");
        let mut broken = vec![b'x', 0xff, b'y'];
        assert_eq!(take_text(&mut broken), "x\u{fffd}y");
        assert!(broken.is_empty());
    }

    #[test]
    fn keeps_only_the_latest_output_but_counts_all_of_it() {
        let mut b = Back::default();
        remember(&mut b, &"ş".repeat(KEEP_BYTES));
        assert_eq!(b.end, 2 * KEEP_BYTES as u64);
        assert!(b.text.len() <= KEEP_BYTES && b.text.chars().all(|c| c == 'ş'));
    }

    #[test]
    fn a_new_conversation_waits_for_its_window_and_is_listed_meanwhile() {
        let new = NewTalk { tool: "codex".into(), member: None, at: 1, cwd: "C:/x".into(), placeholder: true };
        let key = "new:codex:test-waits";
        assert!(start_when_shown(key, "codex | evil", Path::new("."), new.clone()).is_err());
        assert!(!is_open(key));
        start_when_shown(key, "codex", Path::new("."), new).unwrap();
        // Listed as a new conversation open here, though its tool has not started.
        assert!(is_open(key));
        assert!(new_talks().iter().any(|(k, n)| k == key && n.placeholder));
        assert!(!lock(terms()).contains_key(key));
        // Closed before any window showed it: nothing is left.
        close(key);
        assert!(!is_open(key));
        assert!(!new_talks().iter().any(|(k, _)| k == key));
    }

    #[test]
    fn runs_a_command_in_a_real_terminal_and_reads_what_it_prints() {
        let line = if cfg!(windows) { r#"echo "pty says" hello"# } else { "echo pty says hello" };
        let (master, mut child) = start(line, &std::env::temp_dir(), 80, 24).unwrap();
        let mut reader = master.try_clone_reader().unwrap();
        let mut writer = master.take_writer().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                    break;
                }
            }
        });
        let mut seen = String::new();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !seen.contains("hello") && std::time::Instant::now() < until {
            if let Ok(piece) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                // Windows asks the screen where its cursor is before it prints anything. The window's
                // terminal answers that, so the test has to as well.
                if piece.contains("\u{1b}[6n") {
                    writer.write_all(b"\x1b[1;1R").unwrap();
                    writer.flush().unwrap();
                }
                seen.push_str(&piece);
            }
        }
        assert!(seen.contains("pty says") && seen.contains("hello"), "{seen:?}");
        let _ = child.wait();
    }
}
