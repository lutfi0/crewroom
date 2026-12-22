//! What a paired phone can ask for. Listens on this computer only; the helper (crewroom-remote) is
//! the one way in from the tailnet and proves itself with a secret made at every start.
use super::devices::{Devices, Unlock};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Request, Response, Server};

pub const SECRET_HEADER: &str = "X-Crewroom-Secret";
const HOST_HEADER: &str = "X-Forwarded-Host";
const COOKIE: &str = "crewroom";
const MAX_BODY: u64 = 32 * 1024;

const PAGE: &str = include_str!("../../../ui/remote/index.html");
const FORMAT: &str = include_str!("../../../ui/remote/format.js");
const SCRIPT: &str = include_str!("../../../ui/remote/app.js");
const STYLE: &str = include_str!("../../../ui/remote/style.css");
const MANIFEST: &str = include_str!("../../../ui/remote/manifest.json");
const ICON: &[u8] = include_bytes!("../../../ui/public/icon.png");

pub struct Gate {
    pub secret: String,
    pub devices: Arc<Mutex<Devices>>,
    /// What the phone's status screen shows.
    pub status: Box<dyn Fn() -> Value + Send + Sync>,
    /// A job's or a member's conversation, to read.
    pub watch: Box<dyn Fn(&str) -> Option<Value> + Send + Sync>,
    /// A member's conversation to write in, the manager's when no id is given; none for an unknown member.
    pub chat: Box<dyn Fn(Option<&str>) -> Option<Value> + Send + Sync>,
    /// Sends a message: the phone's id, the member (none: the manager), the text, whether to start a new
    /// conversation, and the ids of pictures sent before.
    pub send: Box<dyn Fn(&str, Option<&str>, &str, bool, &[String]) -> Result<(), String> + Send + Sync>,
    /// Keeps a picture the phone sent; gives the id a message takes it along by.
    pub upload: Box<dyn Fn(&str, &[u8]) -> Result<String, String> + Send + Sync>,
    /// A picture of that conversation by its id: its kind and bytes.
    pub picture: Box<dyn Fn(&str) -> Option<(&'static str, Vec<u8>)> + Send + Sync>,
    /// Does what the phone asked for; the second argument says what it is.
    pub act: Box<dyn Fn(&str, &Value) -> Result<(), String> + Send + Sync>,
    pub now: fn() -> i64,
}

/// Starts answering on a port of its own choosing. Stops when the returned server is unblocked.
pub fn start(gate: Gate) -> Result<(Arc<Server>, u16), String> {
    let server = Arc::new(Server::http("127.0.0.1:0").map_err(|e| e.to_string())?);
    let port = server.server_addr().to_ip().map(|a| a.port()).ok_or("no port")?;
    let running = server.clone();
    std::thread::spawn(move || {
        for request in running.incoming_requests() {
            answer(&gate, request);
        }
    });
    Ok((server, port))
}

fn header<'a>(r: &'a Request, name: &str) -> Option<&'a str> {
    r.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str())
}

fn cookie(r: &Request) -> Option<String> {
    header(r, "Cookie")?.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == COOKIE).map(|(_, v)| v.to_string())
}

/// A request that changes something must come from our own page, not from another site's.
fn same_origin(r: &Request) -> bool {
    match (header(r, "Origin"), header(r, HOST_HEADER)) {
        (Some(origin), Some(host)) => origin.strip_prefix("https://") == Some(host),
        _ => false,
    }
}

fn reply(request: Request, code: u16, kind: &str, body: Vec<u8>, extra: Option<(&str, String)>) {
    let mut response = Response::from_data(body).with_status_code(code);
    let fixed = [
        ("Content-Type", kind.to_string()),
        // A picture's id stands for what it shows, so the phone may keep it; nothing else is kept.
        ("Cache-Control", if kind.starts_with("image/") { "private, max-age=3600" } else { "no-store" }.to_string()),
        ("X-Content-Type-Options", "nosniff".to_string()),
        ("Referrer-Policy", "no-referrer".to_string()),
        ("Content-Security-Policy", "default-src 'self'; img-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'".to_string()),
    ];
    for (k, v) in fixed.into_iter().chain(extra) {
        if let Ok(h) = Header::from_bytes(k.as_bytes(), v.as_bytes()) {
            response.add_header(h);
        }
    }
    let _ = request.respond(response);
}

fn say(request: Request, code: u16, value: Value) {
    reply(request, code, "application/json", value.to_string().into_bytes(), None);
}

/// What the phone sent with a request, when it is short enough and is JSON.
fn sent(request: &mut Request) -> Value {
    let mut body = String::new();
    let read = std::io::Read::read_to_string(&mut std::io::Read::take(request.as_reader(), MAX_BODY), &mut body);
    read.ok().and_then(|_| serde_json::from_str(&body).ok()).unwrap_or_default()
}

/// Compares in the same time whatever the input, so the secret cannot be guessed a letter at a time.
fn same_secret(sent: Option<&str>, secret: &str) -> bool {
    let Some(sent) = sent else { return false };
    sent.len() == secret.len() && sent.bytes().zip(secret.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

fn answer(gate: &Gate, mut request: Request) {
    // Another program on this computer may find the port; without the secret it gets nothing.
    if !same_secret(header(&request, SECRET_HEADER), &gate.secret) {
        return say(request, 403, json!({ "error": "forbidden" }));
    }
    let path = request.url().split(['?', '#']).next().unwrap_or("/").to_string();
    let method = request.method().clone();
    let devices = || gate.devices.lock().unwrap_or_else(|e| e.into_inner());
    match (method, path.as_str()) {
        (Method::Get, "/") => reply(request, 200, "text/html; charset=utf-8", PAGE.into(), None),
        (Method::Get, "/format.js") => reply(request, 200, "text/javascript; charset=utf-8", FORMAT.into(), None),
        (Method::Get, "/app.js") => reply(request, 200, "text/javascript; charset=utf-8", SCRIPT.into(), None),
        (Method::Get, "/style.css") => reply(request, 200, "text/css; charset=utf-8", STYLE.into(), None),
        (Method::Get, "/manifest.json") => reply(request, 200, "application/manifest+json", MANIFEST.into(), None),
        (Method::Get, "/icon.png") => reply(request, 200, "image/png", ICON.to_vec(), None),
        (Method::Post, "/api/pair") => {
            if !same_origin(&request) {
                return say(request, 403, json!({ "error": "forbidden" }));
            }
            let sent = sent(&mut request);
            let code = sent["code"].as_str().unwrap_or("");
            let name = sent["name"].as_str().unwrap_or("");
            let paired = devices().pair(code, name, (gate.now)());
            match paired {
                Some(key) => {
                    let set = format!("{COOKIE}={key}; Path=/; Max-Age=31536000; Secure; HttpOnly; SameSite=Strict");
                    reply(request, 200, "application/json", b"{}".to_vec(), Some(("Set-Cookie", set)))
                }
                None => say(request, 401, json!({ "error": "bad-code" })),
            }
        }
        (Method::Get, p) if p.starts_with("/api/talk/") => {
            if cookie(&request).and_then(|k| devices().check(&k, (gate.now)())).is_none() {
                return say(request, 401, json!({ "error": "not-paired" }));
            }
            match (gate.watch)(&p["/api/talk/".len()..]) {
                Some(talk) => say(request, 200, talk),
                None => say(request, 404, json!({ "error": "not-found" })),
            }
        }
        (method, p) if matches!(p, "/api/status" | "/api/manager" | "/api/unlock" | "/api/act" | "/api/upload") || p.starts_with("/api/member/") => {
            let known = cookie(&request).and_then(|k| devices().check(&k, (gate.now)()));
            let Some(phone) = known else { return say(request, 401, json!({ "error": "not-paired" })) };
            // Whose conversation: none for the manager.
            let whose: Option<String> = path.strip_prefix("/api/member/").map(str::to_string);
            let whose = whose.as_deref().filter(|id| !id.is_empty());
            let talking = path == "/api/manager" || whose.is_some();
            match (method, path.as_str()) {
                (Method::Get, "/api/status") => say(request, 200, (gate.status)()),
                (Method::Get, _) if talking => {
                    let Some(mut chat) = (gate.chat)(whose) else { return say(request, 404, json!({ "error": "not-found" })) };
                    let locks = devices();
                    chat["unlocked"] = json!(locks.unlocked(&phone.id, (gate.now)()));
                    chat["hasPin"] = json!(locks.has_pin());
                    drop(locks);
                    say(request, 200, chat)
                }
                (Method::Post, "/api/unlock") => {
                    if !same_origin(&request) {
                        return say(request, 403, json!({ "error": "forbidden" }));
                    }
                    let sent = sent(&mut request);
                    let result = devices().unlock(&phone.id, sent["pin"].as_str().unwrap_or(""), (gate.now)());
                    match result {
                        Unlock::Ok => say(request, 200, json!({})),
                        Unlock::NoPin => say(request, 409, json!({ "error": "no-pin" })),
                        Unlock::Wrong => say(request, 403, json!({ "error": "wrong-pin" })),
                        Unlock::Removed => say(request, 401, json!({ "error": "not-paired" })),
                    }
                }
                (Method::Post, "/api/act") => {
                    if !same_origin(&request) {
                        return say(request, 403, json!({ "error": "forbidden" }));
                    }
                    let what = sent(&mut request);
                    let unlocked = devices().unlocked(&phone.id, (gate.now)());
                    if super::actions::needs_pin(what["kind"].as_str().unwrap_or("")) && !unlocked {
                        return say(request, 423, json!({ "error": "locked" }));
                    }
                    match (gate.act)(&phone.id, &what) {
                        Ok(()) => say(request, 200, json!({})),
                        Err(e) => say(request, 409, json!({ "error": e })),
                    }
                }
                (Method::Post, _) if talking => {
                    if !same_origin(&request) {
                        return say(request, 403, json!({ "error": "forbidden" }));
                    }
                    let sent = sent(&mut request);
                    let pictures: Vec<String> = sent["pictures"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default();
                    match (gate.send)(&phone.id, whose, sent["text"].as_str().unwrap_or(""), sent["new"] == true, &pictures) {
                        Ok(()) => say(request, 200, json!({})),
                        Err(e) => say(request, 409, json!({ "error": e })),
                    }
                }
                (Method::Post, "/api/upload") => {
                    if !same_origin(&request) {
                        return say(request, 403, json!({ "error": "forbidden" }));
                    }
                    let mut bytes = vec![];
                    let read = std::io::Read::read_to_end(&mut std::io::Read::take(request.as_reader(), super::pictures::MAX_BYTES + 1), &mut bytes);
                    if read.is_err() {
                        return say(request, 400, json!({ "error": "unreadable" }));
                    }
                    match (gate.upload)(&phone.id, &bytes) {
                        Ok(id) => say(request, 200, json!({ "id": id })),
                        Err(e) => say(request, 409, json!({ "error": e })),
                    }
                }
                _ => say(request, 404, json!({ "error": "not-found" })),
            }
        }
        (Method::Get, path) if path.starts_with("/api/picture/") => {
            if cookie(&request).and_then(|k| devices().check(&k, (gate.now)())).is_none() {
                return say(request, 401, json!({ "error": "not-paired" }));
            }
            match (gate.picture)(&path["/api/picture/".len()..]) {
                Some((kind, bytes)) => reply(request, 200, kind, bytes, None),
                None => say(request, 404, json!({ "error": "not-found" })),
            }
        }
        _ => say(request, 404, json!({ "error": "not-found" })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn ask(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> String {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut text = format!("{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
        for (k, v) in headers {
            text += &format!("{k}: {v}\r\n");
        }
        text += "\r\n";
        text += body;
        c.write_all(text.as_bytes()).unwrap();
        let mut out = vec![];
        c.read_to_end(&mut out).unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    fn unpaired_of<'a>(headers: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        headers.iter().copied().filter(|(k, _)| *k != "Cookie").collect()
    }

    #[test]
    fn the_secret_must_match_exactly() {
        assert!(same_secret(Some("abc"), "abc"));
        assert!(!same_secret(Some("abd"), "abc") && !same_secret(Some("ab"), "abc") && !same_secret(Some("abcd"), "abc") && !same_secret(None, "abc"));
    }

    #[test]
    fn only_a_paired_phone_coming_through_the_helper_is_answered() {
        let dir = tempfile::tempdir().unwrap();
        let devices = Arc::new(Mutex::new(Devices::load(dir.path())));
        let code = devices.lock().unwrap().new_code(0);
        let phones = devices.clone();
        let taken: Arc<Mutex<Vec<String>>> = Default::default();
        let got = taken.clone();
        let done = taken.clone();
        let gate = Gate {
            secret: "s".into(),
            devices,
            status: Box::new(|| json!({ "hello": 1 })),
            chat: Box::new(|id| match id {
                None => Some(json!({ "who": "M" })),
                Some("pixel") => Some(json!({ "who": "Pixel" })),
                Some(_) => None,
            }),
            send: Box::new(move |_, to, text, fresh, pictures| {
                got.lock().unwrap().push(format!("{}:{text}{}{}", to.unwrap_or("manager"), if fresh { ":new" } else { "" }, pictures.iter().map(|p| format!(":{p}")).collect::<String>()));
                Ok(())
            }),
            upload: Box::new(|_, bytes| if bytes.starts_with(b"PNG") { Ok("p1".into()) } else { Err("not-a-picture".into()) }),
            picture: Box::new(|id| (id == "abc").then(|| ("image/png", b"PNGDATA".to_vec()))),
            watch: Box::new(|id| (id == "j1").then(|| json!({ "who": "Unity", "turns": [] }))),
            act: Box::new(move |_, what| {
                done.lock().unwrap().push(what["kind"].as_str().unwrap_or("").to_string());
                Ok(())
            }),
            now: || 1,
        };
        let (server, port) = start(gate).unwrap();
        let secret = (SECRET_HEADER, "s");
        let body = format!(r#"{{"code":"{code}","name":"phone"}}"#);
        let ours = [secret, ("Origin", "https://crewroom.example"), (HOST_HEADER, "crewroom.example")];
        let theirs = [secret, ("Origin", "https://evil.example"), (HOST_HEADER, "crewroom.example")];

        assert!(ask(port, "GET", "/", &[], "").starts_with("HTTP/1.1 403"), "no secret");
        assert!(ask(port, "GET", "/api/status", &[secret], "").starts_with("HTTP/1.1 401"), "not paired");
        assert!(ask(port, "POST", "/api/pair", &theirs, &body).starts_with("HTTP/1.1 403"), "another site");
        let paired = ask(port, "POST", "/api/pair", &ours, &body);
        assert!(paired.starts_with("HTTP/1.1 200") && paired.contains("HttpOnly"), "{paired}");
        let cookie = paired.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).and_then(|l| l.split(';').next()).unwrap().to_string();
        let status = ask(port, "GET", "/api/status", &[secret, ("Cookie", &cookie)], "");
        assert!(status.starts_with("HTTP/1.1 200") && status.contains("hello"), "{status}");
        assert!(ask(port, "GET", "/api/terminal", &[secret, ("Cookie", &cookie)], "").starts_with("HTTP/1.1 404"));
        let message = r#"{"text":"selam"}"#;
        assert!(ask(port, "POST", "/api/manager", &ours, message).starts_with("HTTP/1.1 401"), "not paired");
        let elsewhere = [theirs[0], theirs[1], theirs[2], ("Cookie", cookie.as_str())];
        assert!(ask(port, "POST", "/api/manager", &elsewhere, message).starts_with("HTTP/1.1 403"), "another site");
        let here = [ours[0], ours[1], ours[2], ("Cookie", cookie.as_str())];
        assert!(ask(port, "POST", "/api/manager", &here, message).starts_with("HTTP/1.1 200"));
        assert!(ask(port, "GET", "/api/manager", &here, "").contains(r#""who":"M""#));
        // A member is written to directly, in a new conversation when asked, with a picture sent before.
        assert!(ask(port, "GET", "/api/member/pixel", &here, "").contains("Pixel"));
        assert!(ask(port, "GET", "/api/member/nobody", &here, "").starts_with("HTTP/1.1 404"));
        assert!(ask(port, "GET", "/api/member/pixel", &unpaired_of(&here), "").starts_with("HTTP/1.1 401"));
        assert!(ask(port, "POST", "/api/upload", &elsewhere, "PNG...").starts_with("HTTP/1.1 403"), "another site");
        assert!(ask(port, "POST", "/api/upload", &unpaired_of(&here), "PNG...").starts_with("HTTP/1.1 401"));
        assert!(ask(port, "POST", "/api/upload", &here, "<svg/>").starts_with("HTTP/1.1 409"));
        assert!(ask(port, "POST", "/api/upload", &here, "PNG...").contains(r#""id":"p1""#));
        assert!(ask(port, "POST", "/api/member/pixel", &elsewhere, message).starts_with("HTTP/1.1 403"), "another site");
        let to_pixel = r#"{"text":"bak","new":true,"pictures":["p1"]}"#;
        assert!(ask(port, "POST", "/api/member/pixel", &here, to_pixel).starts_with("HTTP/1.1 200"));
        assert_eq!(*taken.lock().unwrap(), ["manager:selam", "pixel:bak:new:p1"]);
        taken.lock().unwrap().clear();
        taken.lock().unwrap().push("selam".into());

        // Nothing is allowed or started without the PIN; holding things back needs none.
        let start = r#"{"kind":"start","id":"j1"}"#;
        assert!(ask(port, "POST", "/api/act", &elsewhere, start).starts_with("HTTP/1.1 403"), "another site");
        assert!(ask(port, "POST", "/api/act", &here, start).starts_with("HTTP/1.1 423"), "locked");
        assert!(ask(port, "POST", "/api/act", &here, r#"{"kind":"stopAll"}"#).starts_with("HTTP/1.1 200"));
        assert!(ask(port, "POST", "/api/unlock", &here, r#"{"pin":"1234"}"#).starts_with("HTTP/1.1 409"), "no PIN set");
        phones.lock().unwrap().set_pin("2580").unwrap();
        assert!(ask(port, "POST", "/api/unlock", &here, r#"{"pin":"1111"}"#).starts_with("HTTP/1.1 403"));
        assert!(ask(port, "POST", "/api/unlock", &here, r#"{"pin":"2580"}"#).starts_with("HTTP/1.1 200"));
        assert!(ask(port, "GET", "/api/manager", &here, "").contains(r#""unlocked":true"#));
        assert!(ask(port, "POST", "/api/act", &here, start).starts_with("HTTP/1.1 200"));
        assert_eq!(*taken.lock().unwrap(), ["selam", "stopAll", "start"]);
        assert!(ask(port, "GET", "/api/talk/j1", &here, "").contains("Unity"));
        assert!(ask(port, "GET", "/api/talk/nobody", &here, "").starts_with("HTTP/1.1 404"));
        let unpaired: Vec<(&str, &str)> = here.iter().copied().filter(|(k, _)| *k != "Cookie").collect();
        assert!(ask(port, "GET", "/api/talk/j1", &unpaired, "").starts_with("HTTP/1.1 401"));

        assert!(ask(port, "GET", "/api/picture/abc", &[secret], "").starts_with("HTTP/1.1 401"), "not paired");
        let picture = ask(port, "GET", "/api/picture/abc", &here, "");
        assert!(picture.starts_with("HTTP/1.1 200") && picture.contains("image/png") && picture.ends_with("PNGDATA"), "{picture}");
        assert!(ask(port, "GET", "/api/picture/other", &here, "").starts_with("HTTP/1.1 404"));
        assert!(ask(port, "GET", "/api/picture/../../keys.txt", &here, "").starts_with("HTTP/1.1 404"));
        for page in ["/", "/app.js", "/format.js", "/style.css", "/manifest.json", "/icon.png"] {
            assert!(ask(port, "GET", page, &[secret], "").starts_with("HTTP/1.1 200"), "{page}");
        }
        server.unblock();
    }
}
