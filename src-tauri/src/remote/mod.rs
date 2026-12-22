//! Phone access: a small server on this computer and the helper that carries it, over the person's
//! own Tailscale network and nothing else, to their paired phone. Off until they turn it on.
pub mod actions;
pub mod awake;
pub mod chat;
pub mod devices;
pub mod pictures;
pub mod screen;
pub mod server;

use crate::state::{now_ms, office, AppState};
use crewroom_core::jobs;
use devices::{Config, Devices};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
struct Link {
    /// The sign-in page, while this computer is not yet on the person's tailnet.
    login: Option<String>,
    /// The page where HTTPS certificates are switched on, when they are not.
    need_https: Option<String>,
    /// The address the phone opens, once everything is up.
    url: Option<String>,
    error: Option<String>,
}

struct Running {
    helper: Child,
    /// Held open: the helper leaves when this closes, however Crewroom ends.
    _stdin: Option<ChildStdin>,
    server: Arc<tiny_http::Server>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.server.unblock();
        let _ = self.helper.kill();
        let _ = self.helper.wait();
    }
}

pub struct Remote {
    dir: PathBuf,
    config: Mutex<Config>,
    devices: Arc<Mutex<Devices>>,
    link: Arc<Mutex<Link>>,
    running: Mutex<Option<Running>>,
    pub(crate) chat: chat::Chat,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The helper: next to the app, else a sibling build folder (development).
fn find_helper() -> Option<PathBuf> {
    let name = if cfg!(windows) { "crewroom-remote.exe" } else { "crewroom-remote" };
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut candidates = vec![dir.join(name)];
    if let Some(up) = dir.parent() {
        candidates.push(up.join("Resources").join(name));
        candidates.push(up.join("release").join(name));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Keeps what was done from a phone, a line each.
fn record(file: &Path, line: &Value) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(f, "{line}");
    }
}

/// What the phone's status screen shows: the crew and the jobs still open.
fn status(app: &AppHandle) -> Value {
    let state = app.state::<AppState>();
    let (crew, members) = {
        let g = state.lock();
        let members = g.last.as_ref().map(|last| office(&g, last, now_ms()).members).unwrap_or_default();
        (g.crew.clone(), members)
    };
    let name = |id: &str| crew.members.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_default();
    let jobs: Vec<Value> = jobs::all_jobs(&state.dir)
        .iter()
        // What finished today stays, so what it did can still be read.
        .filter(|j| j.state.is_open() || j.state == jobs::JobState::Stuck || (matches!(j.state, jobs::JobState::Done | jobs::JobState::Ended) && crewroom_core::office::parse_ms(&j.updated) > (now_ms() - 86_400_000) as f64))
        .map(|j| json!({ "id": j.id, "to": name(&j.to), "task": j.task.chars().take(200).collect::<String>(), "state": j.state }))
        .collect();
    let members: Vec<Value> = members
        .iter()
        .map(|m| {
            json!({
                "id": m.member.id,
                "name": m.member.name,
                "lead": m.member.is_lead(),
                "presence": m.activity.presence,
                "label": m.activity.label,
                "limited": m.limit.is_some(),
            })
        })
        .collect();
    json!({ "members": members, "jobs": jobs })
}

impl Remote {
    pub fn new(data_dir: &Path) -> Remote {
        let dir = data_dir.join("remote");
        Remote {
            config: Mutex::new(devices::load_config(&dir)),
            devices: Arc::new(Mutex::new(Devices::load(&dir))),
            link: Default::default(),
            running: Mutex::new(None),
            chat: Default::default(),
            dir,
        }
    }

    /// Brings the server, the helper and the stay-awake request in line with the settings.
    pub fn apply(&self, app: &AppHandle) {
        let config = lock(&self.config).clone();
        awake::set(config.enabled && config.keep_awake, config.only_on_power);
        let mut running = lock(&self.running);
        // A helper that died is started again when the settings are applied.
        if running.as_mut().map_or(false, |r| !matches!(r.helper.try_wait(), Ok(None))) {
            *running = None;
        }
        if !config.enabled {
            *running = None;
            *lock(&self.link) = Link::default();
        } else if running.is_none() {
            *lock(&self.link) = Link::default();
            match self.start(app) {
                Ok(r) => *running = Some(r),
                Err(e) => lock(&self.link).error = Some(e),
            }
        }
    }

    fn start(&self, app: &AppHandle) -> Result<Running, String> {
        let exe = find_helper().ok_or("no-helper")?;
        let secret = devices::new_key();
        let for_status = app.clone();
        let act_log = self.dir.parent().map(|d| d.join("remote.jsonl"));
        let (for_chat, for_send, for_picture, for_act, for_watch, for_upload, log) = (app.clone(), app.clone(), app.clone(), app.clone(), app.clone(), app.clone(), self.dir.parent().map(|d| d.join("remote.jsonl")));
        let inbox = self.dir.join("inbox");
        pictures::sweep(&inbox);
        let gate = server::Gate {
            secret: secret.clone(),
            devices: self.devices.clone(),
            status: Box::new(move || status(&for_status)),
            chat: Box::new(move |id| {
                let Some(mut view) = for_chat.state::<Remote>().chat.view(&for_chat, id) else {
                    // No manager yet: the phone says so. An unknown member is not found.
                    return id.is_none().then(|| json!({ "who": null }));
                };
                // The manager's screen also holds every question and job waiting for the person.
                if let (true, Some(v), Value::Object(more)) = (id.is_none(), view.as_object_mut(), actions::view(&for_chat)) {
                    v.extend(more);
                }
                Some(view)
            }),
            watch: Box::new(move |id| for_watch.state::<Remote>().chat.watch(&for_watch, id)),
            act: Box::new(move |phone, what| {
                let result = actions::act(&for_act, what);
                if let Some(log) = &act_log {
                    record(log, &json!({ "at": now_ms(), "phone": phone, "did": what["kind"], "id": what["id"], "ok": result.is_ok() }));
                }
                result
            }),
            send: Box::new(move |phone, to, text, new_talk, pictures| {
                chat::Chat::send(&for_send, to, text, new_talk, pictures)?;
                if let Some(log) = &log {
                    record(log, &json!({ "at": now_ms(), "phone": phone, "did": "message", "to": to, "new": new_talk, "pictures": pictures.len(), "text": chat::clean(text).chars().take(200).collect::<String>() }));
                }
                Ok(())
            }),
            upload: Box::new(move |_, bytes| for_upload.state::<Remote>().chat.take_picture(&inbox, bytes)),
            picture: Box::new(move |id| for_picture.state::<Remote>().chat.picture(id)),
            now: now_ms,
        };
        let (server, port) = server::start(gate)?;
        let mut command = Command::new(exe);
        command
            .arg("-watch-stdin")
            .arg("-dir")
            .arg(self.dir.join("ts"))
            .arg("-upstream")
            .arg(format!("127.0.0.1:{port}"))
            // The secret goes by environment, not on the command line, where other programs could read it.
            .env("CREWROOM_REMOTE_SECRET", &secret)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // no console window
        }
        let mut helper = command.spawn().map_err(|e| {
            server.unblock();
            e.to_string()
        })?;
        let stdin = helper.stdin.take();
        if let Some(out) = helper.stdout.take() {
            let link = self.link.clone();
            let app = app.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    let Ok(said) = serde_json::from_str::<Value>(&line) else { continue };
                    let url = said["url"].as_str().filter(|u| u.starts_with("https://")).map(str::to_string);
                    {
                        let mut l = lock(&link);
                        match said["event"].as_str() {
                            Some("login") => l.login = url,
                            Some("need-https") => (l.login, l.need_https) = (None, url),
                            Some("ready") => (l.login, l.need_https, l.error, l.url) = (None, None, None, url),
                            Some("error") => l.error = said["message"].as_str().map(str::to_string),
                            _ => continue,
                        }
                    }
                    let _ = app.emit("remote:changed", ());
                }
                let mut l = lock(&link);
                if l.url.take().is_some() && l.error.is_none() {
                    l.error = Some("helper-stopped".into());
                }
                drop(l);
                let _ = app.emit("remote:changed", ());
            });
        }
        Ok(Running { helper, _stdin: stdin, server })
    }

    pub fn configure(&self, app: &AppHandle, patch: &Value) -> Result<(), String> {
        {
            let mut c = lock(&self.config);
            let flag = |k: &str, now: bool| patch.get(k).and_then(Value::as_bool).unwrap_or(now);
            *c = Config {
                enabled: flag("enabled", c.enabled),
                keep_awake: flag("keepAwake", c.keep_awake),
                only_on_power: flag("onlyOnPower", c.only_on_power),
            };
            devices::save_config(&self.dir, &c).map_err(|e| e.to_string())?;
        }
        self.apply(app);
        Ok(())
    }

    pub fn view(&self) -> Value {
        let config = lock(&self.config).clone();
        let devices: Vec<Value> = lock(&self.devices).list().iter().map(|d| json!({ "id": d.id, "name": d.name, "added": d.added, "seen": d.seen })).collect();
        let link = lock(&self.link);
        json!({
            "config": config,
            "needsLogin": link.login.is_some(),
            "needsHttps": link.need_https.is_some(),
            "url": link.url,
            "error": link.error,
            "awake": awake::holding(),
            "devices": devices,
            "hasPin": lock(&self.devices).has_pin(),
        })
    }

    /// The Tailscale page the person has to visit next. Only the helper's own links come from here.
    pub fn setup_link(&self) -> Option<String> {
        let l = lock(&self.link);
        l.login.clone().or_else(|| l.need_https.clone()).filter(|u| u.starts_with("https://login.tailscale.com/"))
    }

    /// A new one-time code and the QR code that carries it to the phone.
    pub fn pairing(&self) -> Result<Value, String> {
        let url = lock(&self.link).url.clone().ok_or("remote-not-ready")?;
        let code = lock(&self.devices).new_code(now_ms());
        // After the # so the code stays on the phone and is in no request or log.
        let link = format!("{url}/#{code}");
        let qr = qrcode::QrCode::new(link.as_bytes()).map_err(|e| e.to_string())?;
        let svg = qr.render::<qrcode::render::svg::Color>().min_dimensions(220, 220).build();
        Ok(json!({ "code": code, "url": url, "svg": svg, "until": now_ms() + devices::CODE_MS }))
    }

    pub fn set_pin(&self, pin: &str) -> Result<(), String> {
        lock(&self.devices).set_pin(pin)
    }

    pub fn revoke(&self, id: &str) -> Result<(), String> {
        lock(&self.devices).revoke(id).map_err(|e| e.to_string())
    }
}
