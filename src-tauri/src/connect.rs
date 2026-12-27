//! "Connect conversations": registers the crewroom-mcp server in the person's AI tools.
use crewroom_core::launch::is_installed;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub struct McpTool {
    pub id: &'static str,
    pub command: &'static str,
    pub remove: &'static [&'static str],
    /// How the environment is passed: `-e K=V` (Claude) or `--env K=V` (Codex, Antigravity).
    pub env_flag: &'static str,
    pub scope_user: bool,
}

pub const MCP_TOOLS: [McpTool; 3] = [
    McpTool { id: "claude", command: "claude", remove: &["mcp", "remove", "-s", "user", "crewroom"], env_flag: "-e", scope_user: true },
    McpTool { id: "codex", command: "codex", remove: &["mcp", "remove", "crewroom"], env_flag: "--env", scope_user: false },
    McpTool { id: "agy", command: "agy", remove: &["mcp", "remove", "crewroom"], env_flag: "--env", scope_user: false },
];

impl McpTool {
    pub fn add_args(&self, cmd: &[String], env: &[String]) -> Vec<String> {
        let mut a: Vec<String> = vec!["mcp".into(), "add".into()];
        if self.scope_user {
            a.extend(["-s".into(), "user".into()]);
        }
        for e in env {
            a.push(self.env_flag.into());
            a.push(e.clone());
        }
        a.push("crewroom".into());
        a.push("--".into());
        a.extend(cmd.iter().cloned());
        a
    }
}

/// Quotes an argument for the shell when it has whitespace or a double quote.
pub fn quote(s: &str) -> String {
    if s.chars().any(|c| c.is_whitespace() || c == '"') {
        format!("\"{}\"", s.replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

/// Runs a tool through the shell (Codex is a .cmd shim on Windows), with a 60 s timeout.
pub fn run_tool(command: &str, args: &[String]) -> bool {
    let line = std::iter::once(command.to_string()).chain(args.iter().map(|a| quote(a))).collect::<Vec<_>>().join(" ");
    #[cfg(windows)]
    let mut c = {
        let mut c = Command::new("cmd.exe");
        c.raw_arg("/d /s /c").raw_arg(format!("\"{line}\""));
        c.creation_flags(0x0800_0000);
        c
    };
    #[cfg(not(windows))]
    let mut c = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(&line);
        c
    };
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let Ok(mut child) = c.spawn() else { return false };
    // Drain the pipes so a chatty tool cannot block on a full buffer.
    for p in [child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>)].into_iter().flatten() {
        std::thread::spawn(move || {
            let mut p = p;
            let mut sink = Vec::new();
            let _ = p.read_to_end(&mut sink);
        });
    }
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return s.success(),
            Ok(None) if start.elapsed() > Duration::from_secs(60) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(_) => return false,
        }
    }
}

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "crewroom-mcp.exe"
    } else {
        "crewroom-mcp"
    }
}

/// The crewroom-mcp binary: next to the app, else a sibling build folder (development: target/release, target/debug).
pub fn find_mcp_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut candidates = vec![dir.join(exe_name())];
    // Inside a macOS app bundle the executable is in Contents/MacOS and bundled files are in Contents/Resources.
    if let Some(contents) = dir.parent() {
        candidates.push(contents.join("Resources").join(exe_name()));
    }
    if let Some(up) = dir.parent() {
        candidates.push(up.join("release").join(exe_name()));
        candidates.push(up.join("debug").join(exe_name()));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Copies the server into the data folder (so it survives moving the app) and returns the path to register.
/// A copy that a tool is running is set aside and the new one takes its place.
pub fn install_mcp_binary(data_dir: &Path, source: &Path) -> PathBuf {
    let dir = data_dir.join("mcp");
    let target = dir.join(exe_name());
    if std::fs::create_dir_all(&dir).is_ok() {
        // Copies set aside earlier go once no tool runs them.
        for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if f.path().extension().is_some_and(|e| e == "old") {
                let _ = std::fs::remove_file(f.path());
            }
        }
        if std::fs::copy(source, &target).is_err() && target.is_file() && std::fs::read(source).ok() != std::fs::read(&target).ok() {
            // A running program cannot be written over, but it can be renamed.
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
            let aside = dir.join(format!("{}.{stamp}.old", exe_name()));
            if std::fs::rename(&target, &aside).is_ok() && std::fs::copy(source, &target).is_err() {
                let _ = std::fs::rename(&aside, &target);
            }
        }
    }
    if target.is_file() {
        target
    } else {
        source.to_path_buf()
    }
}

/// Registers the server with each installed tool that supports MCP; one `{tool, ok}` per tool.
pub fn connect(data_dir: &Path) -> Result<Vec<(String, bool)>, String> {
    let source = find_mcp_binary().ok_or_else(|| format!("{} was not found next to Crewroom.", exe_name()))?;
    let bin = install_mcp_binary(data_dir, &source);
    let cmd = vec![bin.to_string_lossy().into_owned()];
    let env: Vec<String> = std::env::var("CREWROOM_HOME").ok().filter(|h| !h.is_empty()).map(|h| format!("CREWROOM_HOME={h}")).into_iter().collect();
    let mut out = vec![];
    for t in MCP_TOOLS.iter().filter(|t| is_installed(t.command)) {
        let remove: Vec<String> = t.remove.iter().map(|s| s.to_string()).collect();
        run_tool(t.command, &remove);
        out.push((t.id.to_string(), run_tool(t.command, &t.add_args(&cmd, &env))));
    }
    set_auto_allow(true);
    set_guidance(true);
    set_hook(true, &bin);
    Ok(out)
}

/// The tools that only look or report; all they write is the record of a visit or a job's report.
pub const HELPER_TOOLS: [&str; 5] = ["crew_members", "crew_context", "crew_search", "crew_read", "crew_report"];

/// Claude Code: adds (or removes) the rule `mcp__crewroom` to `permissions.allow`, which lets that server's
/// tools run without asking each time. Everything else in the file is kept as it is. None: not a JSON object.
pub fn claude_allow(text: &str, on: bool) -> Option<String> {
    use serde_json::{json, Value};
    let mut v: Value = if text.trim().is_empty() { json!({}) } else { serde_json::from_str(text).ok()? };
    let root = v.as_object_mut()?;
    let rule = Value::String("mcp__crewroom".into());
    if on {
        let perms = root.entry("permissions").or_insert_with(|| json!({})).as_object_mut()?;
        let allow = perms.entry("allow").or_insert_with(|| json!([])).as_array_mut()?;
        if !allow.contains(&rule) {
            allow.push(rule);
        }
    } else if let Some(perms) = root.get_mut("permissions").and_then(Value::as_object_mut) {
        if let Some(allow) = perms.get_mut("allow").and_then(Value::as_array_mut) {
            allow.retain(|x| x != &rule);
            if allow.is_empty() {
                perms.remove("allow");
            }
        }
        if perms.is_empty() {
            root.remove("permissions");
        }
    }
    Some(serde_json::to_string_pretty(&v).ok()? + "\n")
}

/// Codex: one `approval_mode = "approve"` table per helper tool, so they run without asking. Our own tables are
/// replaced each time and removed when `on` is false; the rest of the file is untouched.
pub fn codex_allow(text: &str, on: bool) -> String {
    let mut out: Vec<&str> = vec![];
    let mut skipping = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            skipping = t.starts_with("[mcp_servers.crewroom.tools.");
        }
        if !skipping {
            out.push(line);
        }
    }
    while out.last().map_or(false, |l| l.trim().is_empty()) {
        out.pop();
    }
    let mut s = out.join("\n");
    // Without the server itself these tables make a server with no command, and Codex then loads nothing.
    if on && out.iter().any(|l| l.trim() == "[mcp_servers.crewroom]") {
        for name in HELPER_TOOLS {
            s.push_str(&format!("\n\n[mcp_servers.crewroom.tools.{name}]\napproval_mode = \"approve\""));
        }
    }
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

fn config_dir(env: &str, dot: &str) -> PathBuf {
    std::env::var_os(env).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| crewroom_core::paths::home_dir().join(dot))
}

fn rewrite(path: &Path, f: impl Fn(&str) -> Option<String>) {
    let old = std::fs::read_to_string(path).unwrap_or_default();
    if let Some(new) = f(&old) {
        if new != old {
            let tmp = path.with_extension("crewroom-tmp");
            if std::fs::write(&tmp, new).is_ok() && std::fs::rename(&tmp, path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

/// Lets Crewroom's read-only helper run without a question in every new chat (or takes that back).
/// Claude Code and Codex can do this from a file; Antigravity has no such setting and keeps asking.
pub fn set_auto_allow(on: bool) {
    if is_installed("claude") {
        let dir = config_dir("CLAUDE_CONFIG_DIR", ".claude");
        let _ = std::fs::create_dir_all(&dir);
        rewrite(&dir.join("settings.json"), |t| claude_allow(t, on));
    }
    if is_installed("codex") {
        let file = config_dir("CODEX_HOME", ".codex").join("config.toml");
        if file.is_file() {
            rewrite(&file, |t| Some(codex_allow(t, on)));
        }
    }
}

const BLOCK_START: &str = "<!-- crewroom:start (managed by Crewroom: edits between these lines are overwritten; use Disconnect to remove) -->";
const BLOCK_END: &str = "<!-- crewroom:end -->";

/// The person's own instruction file with Crewroom's block added, replaced or removed. Only the lines between
/// our two markers are ever touched. None: the markers are damaged (a start without an end), so leave the file alone.
pub fn guidance_block(text: &str, on: bool) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| l.trim().starts_with("<!-- crewroom:start"));
    let end = lines.iter().position(|l| l.trim() == BLOCK_END);
    let mut kept: Vec<&str> = match (start, end) {
        (None, None) => lines,
        (Some(s), Some(e)) if s < e => lines[..s].iter().chain(lines[e + 1..].iter()).copied().collect(),
        _ => return None,
    };
    while kept.last().map_or(false, |l| l.trim().is_empty()) {
        kept.pop();
    }
    let mut out = kept.join("\n");
    if on {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("{BLOCK_START}\n# Crewroom\n\n{}\n{BLOCK_END}", crewroom_core::mcp::RULES));
    }
    if !out.is_empty() {
        out.push('\n');
    }
    Some(out)
}

/// Writes (or removes) how the AI should use Crewroom in each connected tool's own instruction file:
/// Claude Code reads `CLAUDE.md`, Codex reads `AGENTS.md`. Antigravity has no such file; it gets the same text
/// from the server itself. The person's own lines are kept, and an emptied file that we made is removed.
pub fn set_guidance(on: bool) {
    let mut files: Vec<PathBuf> = vec![];
    if is_installed("claude") {
        files.push(config_dir("CLAUDE_CONFIG_DIR", ".claude").join("CLAUDE.md"));
    }
    if is_installed("codex") {
        files.push(config_dir("CODEX_HOME", ".codex").join("AGENTS.md"));
    }
    for file in files {
        if on {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
        } else if !file.is_file() {
            continue;
        }
        rewrite(&file, |t| guidance_block(t, on));
        if !on && std::fs::read_to_string(&file).map_or(false, |t| t.trim().is_empty()) {
            let _ = std::fs::remove_file(&file);
        }
    }
}

/// Where the helper lives once installed, whatever the app's own folder is.
pub fn installed_mcp_path(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp").join(exe_name())
}

/// The start-up hook's command: the installed helper in its `session-start` mode. Forward slashes, so it
/// runs the same in the shells a tool may use.
pub fn hook_command(bin: &Path) -> String {
    format!("\"{}\" session-start", bin.to_string_lossy().replace('\\', "/"))
}

fn is_our_hook(h: &serde_json::Value) -> bool {
    h["command"].as_str().map_or(false, |c| c.contains("crewroom-mcp") && c.contains("session-start"))
}

/// Claude Code: puts Crewroom's `SessionStart` hook in `settings.json` (or takes it out with `None`), so every new
/// conversation starts with its job's context whatever the model decides to do first. Only our own entry is touched.
/// None: not a JSON object.
pub fn claude_hook(text: &str, command: Option<&str>) -> Option<String> {
    session_start_hook(text, command, None)
}

/// Codex: the same shape in `~/.codex/hooks.json`, run for new, resumed and cleared conversations.
pub fn codex_hook(text: &str, command: Option<&str>) -> Option<String> {
    session_start_hook(text, command, Some("startup|resume|clear"))
}

/// The `hooks.SessionStart` list of Claude Code's and Codex's JSON files: our entry added or replaced (or removed
/// with `None`), the person's own entries and every other key kept.
fn session_start_hook(text: &str, command: Option<&str>, matcher: Option<&str>) -> Option<String> {
    use serde_json::{json, Value};
    let mut v: Value = if text.trim().is_empty() { json!({}) } else { serde_json::from_str(text).ok()? };
    let root = v.as_object_mut()?;
    let hooks = root.entry("hooks").or_insert_with(|| json!({})).as_object_mut()?;
    let list = hooks.entry("SessionStart").or_insert_with(|| json!([])).as_array_mut()?;
    for entry in list.iter_mut() {
        if let Some(inner) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
            inner.retain(|h| !is_our_hook(h));
        }
    }
    list.retain(|e| e.get("hooks").and_then(Value::as_array).map_or(true, |h| !h.is_empty()));
    if let Some(cmd) = command {
        let mut entry = json!({ "hooks": [{ "type": "command", "command": cmd, "timeout": 10 }] });
        if let Some(m) = matcher {
            entry["matcher"] = json!(m);
        }
        list.push(entry);
    }
    if list.is_empty() {
        hooks.remove("SessionStart");
    }
    if hooks.is_empty() {
        root.remove("hooks");
    }
    Some(serde_json::to_string_pretty(&v).ok()? + "\n")
}

/// A command every shell a tool may use runs the same way: the helper's path as it is. A path that needs quoting
/// (spaces and the like) has no such form, so None: those tools are left alone rather than given a command that
/// might not run.
pub fn portable_command(bin: &Path, args: &str) -> Option<String> {
    let p = bin.to_string_lossy().replace('\\', "/");
    if p.is_empty() || p.chars().any(|c| c.is_whitespace() || "\"'`$&;()<>|^%!#".contains(c)) {
        return None;
    }
    Some(format!("{p} {args}"))
}

/// Antigravity: our entry, named `crewroom`, in `~/.gemini/config/hooks.json` (hook name -> events). The person's
/// own hooks stay; `None` takes ours out. None: not a JSON object.
pub fn agy_hook(text: &str, command: Option<&str>) -> Option<String> {
    use serde_json::{json, Value};
    let mut v: Value = if text.trim().is_empty() { json!({}) } else { serde_json::from_str(text).ok()? };
    let root = v.as_object_mut()?;
    root.remove("crewroom");
    if let Some(cmd) = command {
        root.insert("crewroom".into(), json!({ "SessionStart": [{ "type": "command", "command": cmd, "timeout": 10 }] }));
    }
    Some(serde_json::to_string_pretty(&v).ok()? + "\n")
}

/// Copilot CLI: a hook file of our own (`~/.copilot/hooks/crewroom.json`), so nothing of the person's is touched. It
/// has a PowerShell and a shell form of the same command. Copilot reads the camelCase event and answers in
/// `additionalContext`.
pub fn copilot_hook_file(bin: &Path) -> String {
    let p = bin.to_string_lossy().replace('\\', "/");
    let v = serde_json::json!({
        "version": 1,
        "hooks": { "sessionStart": [{
            "type": "command",
            "powershell": format!("& \"{p}\" session-start --format flat"),
            "bash": format!("\"{p}\" session-start --format flat"),
            "timeoutSec": 10
        }] }
    });
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

const KIMI_START: &str = "# crewroom:start (managed by Crewroom; edits between these lines are overwritten, use Disconnect to remove)";
const KIMI_END: &str = "# crewroom:end";

/// Kimi Code: one `[[hooks]]` rule in `config.toml` between our two comment lines. Kimi accepts only `event`,
/// `matcher`, `command` and `timeout` there, and a file that fails to load stops Kimi, so nothing else is written
/// and a command that cannot sit in a TOML literal string is refused (None). The rest of the file is kept as it is.
pub fn kimi_hook(text: &str, command: Option<&str>) -> Option<String> {
    if command.map_or(false, |c| c.contains('\'') || c.contains('\n')) {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| l.trim().starts_with("# crewroom:start"));
    let end = lines.iter().position(|l| l.trim() == KIMI_END);
    let mut kept: Vec<&str> = match (start, end) {
        (None, None) => lines,
        (Some(s), Some(e)) if s < e => lines[..s].iter().chain(lines[e + 1..].iter()).copied().collect(),
        _ => return None,
    };
    while kept.last().map_or(false, |l| l.trim().is_empty()) {
        kept.pop();
    }
    let mut out = kept.join("\n");
    if let Some(cmd) = command {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("{KIMI_START}\n[[hooks]]\nevent = \"SessionStart\"\nmatcher = \"startup|resume\"\ncommand = '{cmd}'\ntimeout = 10\n{KIMI_END}"));
    }
    if !out.is_empty() {
        out.push('\n');
    }
    Some(out)
}

/// Removes a JSON file when nothing of the person's is left in it (it is `{}`).
fn remove_if_empty_object(file: &Path) {
    let empty = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok()).map_or(false, |v| v.as_object().map_or(false, |o| o.is_empty()));
    if empty {
        let _ = std::fs::remove_file(file);
    }
}

/// Adds (or removes) the start-up hook in every AI tool that has one: Claude Code, Codex, Copilot CLI, Kimi Code and
/// Antigravity. `bin` is the installed helper. Each tool is only touched when it is installed.
pub fn set_hook(on: bool, bin: &Path) {
    set_claude_hook(on, bin);
    set_other_hooks(on, bin);
}

fn set_claude_hook(on: bool, bin: &Path) {
    if !is_installed("claude") {
        return;
    }
    let file = config_dir("CLAUDE_CONFIG_DIR", ".claude").join("settings.json");
    if on {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
    } else if !file.is_file() {
        return;
    }
    let cmd = hook_command(bin);
    rewrite(&file, |t| claude_hook(t, on.then_some(cmd.as_str())));
}

fn set_other_hooks(on: bool, bin: &Path) {
    // Off needs no command; on needs one every shell runs (None: leave that tool alone).
    let plain = |format: Option<&str>| -> Option<String> {
        if !on {
            return None;
        }
        portable_command(bin, &format.map_or("session-start".to_string(), |f| format!("session-start --format {f}")))
    };
    let usable = |cmd: &Option<String>| !on || cmd.is_some();
    if is_installed("codex") {
        let file = config_dir("CODEX_HOME", ".codex").join("hooks.json");
        let cmd = plain(None);
        if usable(&cmd) && (on || file.is_file()) {
            if on {
                let _ = file.parent().map(std::fs::create_dir_all);
            }
            rewrite(&file, |t| codex_hook(t, cmd.as_deref()));
            if !on {
                remove_if_empty_object(&file);
            }
        }
    }
    if is_installed("agy") {
        let file = crewroom_core::paths::home_dir().join(".gemini").join("config").join("hooks.json");
        let cmd = plain(Some("antigravity"));
        if usable(&cmd) && (on || file.is_file()) {
            if on {
                let _ = file.parent().map(std::fs::create_dir_all);
            }
            rewrite(&file, |t| agy_hook(t, cmd.as_deref()));
            if !on {
                remove_if_empty_object(&file);
            }
        }
    }
    if is_installed("kimi") {
        // Only an existing config: Kimi writes its defaults on first run and a file of our own would hide that.
        let file = config_dir("KIMI_CODE_HOME", ".kimi-code").join("config.toml");
        let cmd = plain(Some("plain"));
        if usable(&cmd) && file.is_file() {
            rewrite(&file, |t| kimi_hook(t, cmd.as_deref()));
        }
    }
    if is_installed("copilot") {
        let file = config_dir("COPILOT_HOME", ".copilot").join("hooks").join("crewroom.json");
        if on {
            let _ = file.parent().map(std::fs::create_dir_all);
            rewrite(&file, |_| Some(copilot_hook_file(bin)));
        } else if std::fs::read_to_string(&file).map_or(false, |t| t.contains("crewroom-mcp")) {
            let _ = std::fs::remove_file(&file);
        }
    }
}

/// Runs a tool through the shell and returns what it printed, or None when it failed or took over 30 s.
fn run_capture(command: &str, args: &[String]) -> Option<String> {
    let line = std::iter::once(command.to_string()).chain(args.iter().map(|a| quote(a))).collect::<Vec<_>>().join(" ");
    #[cfg(windows)]
    let mut c = {
        let mut c = Command::new("cmd.exe");
        c.raw_arg("/d /s /c").raw_arg(format!("\"{line}\""));
        c.creation_flags(0x0800_0000);
        c
    };
    #[cfg(not(windows))]
    let mut c = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(&line);
        c
    };
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = c.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let mut bytes = Vec::new();
        let _ = out.read_to_end(&mut bytes);
        s.push_str(&String::from_utf8_lossy(&bytes));
        let _ = tx.send(s);
    });
    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(s) => {
            let _ = child.wait();
            Some(s)
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// What a tool's own `mcp list` says about Crewroom: None when it is not listed.
/// `current` is true when the listed command is the copy in the data folder.
pub fn registered_in(tool: &McpTool, bin: &Path) -> Option<bool> {
    let text = run_capture(tool.command, &["mcp".to_string(), "list".to_string()])?;
    let line = text.lines().find(|l| l.to_lowercase().contains("crewroom"))?;
    let norm = |s: &str| s.to_lowercase().replace('\\', "/");
    Some(norm(line).contains(&norm(&bin.to_string_lossy())))
}

/// The result of starting the installed server and asking it the way a tool does.
#[derive(Debug, PartialEq)]
pub struct ServerCheck {
    pub tools: usize,
    pub members: usize,
    pub ms: u128,
}

/// Starts the copy of crewroom-mcp in the data folder, runs the protocol start-up, lists its tools
/// and asks it for the crew. Newline-delimited JSON over stdin/stdout, like a tool does.
pub fn test_server(data_dir: &Path) -> Result<ServerCheck, String> {
    let bin = data_dir.join("mcp").join(exe_name());
    if !bin.is_file() {
        return Err("The Crewroom helper is not installed yet. Connect first.".into());
    }
    let started = Instant::now();
    let mut cmd = Command::new(&bin);
    cmd.env("CREWROOM_HOME", data_dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn().map_err(|e| format!("It could not be started: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("It could not be started.")?;
    let mut stdout = child.stdout.take().ok_or("It could not be started.")?;
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"crewroom-check","version":"1"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"crew_members","arguments":{}}}"#,
    ];
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
    });
    use std::io::Write;
    for r in requests {
        if writeln!(stdin, "{r}").is_err() {
            break;
        }
    }
    drop(stdin); // the server ends when its input does
    let text = match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(t) => t,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("It started but did not answer within 10 seconds.".into());
        }
    };
    let _ = child.wait();
    parse_server_answers(&text).map(|(tools, members)| ServerCheck { tools, members, ms: started.elapsed().as_millis() })
}

/// Reads the three answers of [`test_server`]: how many tools it offers and how many crew members it sees.
pub fn parse_server_answers(text: &str) -> Result<(usize, usize), String> {
    let mut tools = None;
    let mut members = None;
    let mut init = false;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        match v["id"].as_i64() {
            Some(1) => init = v["result"]["serverInfo"].is_object() || v["result"].is_object(),
            Some(2) => tools = v["result"]["tools"].as_array().map(|t| t.len()),
            Some(3) => {
                if v["error"].is_object() || v["result"]["isError"] == true {
                    let why = v["result"]["content"][0]["text"].as_str().or(v["error"]["message"].as_str()).unwrap_or("the server reported an error");
                    return Err(format!("It started but could not read the crew: {why}"));
                }
                let body = v["result"]["content"][0]["text"].as_str().unwrap_or("");
                members = Some(body.lines().filter(|l| l.starts_with("- ")).count());
            }
            _ => {}
        }
    }
    match (init, tools, members) {
        (true, Some(t), Some(m)) if t > 0 => Ok((t, m)),
        (false, _, _) => Err("It started but did not answer the way a tool expects.".into()),
        _ => Err("It started but its answers were incomplete.".into()),
    }
}

pub fn disconnect() {
    for t in MCP_TOOLS.iter().filter(|t| is_installed(t.command)) {
        let remove: Vec<String> = t.remove.iter().map(|s| s.to_string()).collect();
        run_tool(t.command, &remove);
    }
    set_auto_allow(false);
    set_guidance(false);
    set_hook(false, Path::new(""));
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn claude_gets_one_allow_rule_and_keeps_everything_else() {
        let before = "{\n  \"model\": \"sonnet\",\n  \"permissions\": {\"allow\": [\"Bash(ls)\"], \"deny\": []},\n  \"theme\": \"auto\"\n}";
        let on = claude_allow(before, true).unwrap();
        assert!(on.contains("mcp__crewroom") && on.contains("Bash(ls)"));
        assert!(on.find("model").unwrap() < on.find("permissions").unwrap() && on.find("permissions").unwrap() < on.find("theme").unwrap(), "order kept");
        assert_eq!(claude_allow(&on, true).unwrap(), on, "adding twice changes nothing");
        let off = claude_allow(&on, false).unwrap();
        assert!(!off.contains("mcp__crewroom") && off.contains("Bash(ls)") && off.contains("deny"));
        // A file that had no permissions gets none left behind.
        let empty = claude_allow(&claude_allow("{\"a\":1}", true).unwrap(), false).unwrap();
        assert!(!empty.contains("permissions"), "{empty}");
        assert_eq!(claude_allow("not json", true), None);
    }

    #[test]
    fn codex_approves_the_four_tools_and_leaves_the_rest_alone() {
        let before = "model = \"x\"\n\n[mcp_servers.crewroom]\ncommand = 'C:/m.exe'\n\n[other]\na = 1\n";
        let on = codex_allow(before, true);
        for name in HELPER_TOOLS {
            assert!(on.contains(&format!("[mcp_servers.crewroom.tools.{name}]")));
        }
        assert!(on.contains("[other]\na = 1") && on.contains("command = 'C:/m.exe'"));
        assert_eq!(codex_allow(&on, true), on, "running it twice changes nothing");
        assert_eq!(codex_allow(&on, false).trim_end(), before.trim_end());
    }

    #[test]
    fn codex_gets_no_approvals_without_the_server_they_belong_to() {
        // Codex refuses its whole config over a server table that names no command.
        let none = "model = \"x\"\n";
        assert_eq!(codex_allow(none, true), none);
        assert_eq!(codex_allow("model = \"x\"\n\n[mcp_servers.crewroom.tools.crew_read]\napproval_mode = \"approve\"\n", true), none);
    }

    #[test]
    fn guidance_is_added_once_replaced_in_place_and_removed_cleanly() {
        let mine = "# My rules\n\n- be brief\n";
        let on = guidance_block(mine, true).unwrap();
        assert!(on.starts_with("# My rules\n\n- be brief\n\n<!-- crewroom:start") && on.contains("crew_context") && on.trim_end().ends_with("<!-- crewroom:end -->"));
        assert_eq!(guidance_block(&on, true).unwrap(), on, "adding twice changes nothing");
        // A newer wording replaces the old block instead of piling up beside it.
        let stale = on.replace("crew_context", "OLD");
        assert_eq!(guidance_block(&stale, true).unwrap(), on);
        // Lines the person wrote after our block survive.
        let after = format!("{on}\n## Later\n- keep me\n");
        let cleaned = guidance_block(&after, false).unwrap();
        assert!(cleaned.contains("# My rules") && cleaned.contains("- keep me") && !cleaned.contains("crewroom"));
        assert_eq!(guidance_block(&on, false).unwrap(), "# My rules\n\n- be brief\n");
        // A file that was only ours ends up empty.
        assert_eq!(guidance_block(&guidance_block("", true).unwrap(), false).unwrap(), "");
        // Damaged markers: leave the file alone.
        assert_eq!(guidance_block("<!-- crewroom:start x -->\nhalf", true), None);
        assert_eq!(guidance_block("stray\n<!-- crewroom:end -->", true), None);
    }

    #[test]
    fn the_start_up_hook_is_added_once_moved_with_the_helper_and_removed_without_touching_others() {
        let before = "{\n  \"model\": \"sonnet\",\n  \"hooks\": {\"SessionStart\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"echo mine\"}]}], \"Stop\": []},\n  \"theme\": \"auto\"\n}";
        let cmd = hook_command(Path::new("C:\\Users\\me\\.crewroom\\mcp\\crewroom-mcp.exe"));
        assert_eq!(cmd, "\"C:/Users/me/.crewroom/mcp/crewroom-mcp.exe\" session-start");
        let on = claude_hook(before, Some(&cmd)).unwrap();
        assert!(on.contains("echo mine") && on.contains("session-start") && on.contains("\"Stop\"") && on.contains("\"theme\""));
        assert_eq!(on.matches("session-start").count(), 1);
        assert_eq!(claude_hook(&on, Some(&cmd)).unwrap(), on, "adding twice changes nothing");
        // The helper moved: the old command is replaced, not kept beside the new one.
        let moved = hook_command(Path::new("D:\\data\\mcp\\crewroom-mcp.exe"));
        let again = claude_hook(&on, Some(&moved)).unwrap();
        assert!(again.contains("D:/data/mcp") && !again.contains("C:/Users/me") && again.contains("echo mine"));
        let off = claude_hook(&on, None).unwrap();
        assert!(off.contains("echo mine") && !off.contains("session-start") && off.contains("\"Stop\""));
        // A file that had no hooks gets none left behind.
        let clean = claude_hook(&claude_hook("{\"a\":1}", Some(&cmd)).unwrap(), None).unwrap();
        assert!(!clean.contains("hooks"), "{clean}");
        assert_eq!(claude_hook("not json", Some(&cmd)), None);
    }

    #[test]
    fn codex_gets_the_hook_with_a_matcher_and_keeps_its_own_hooks() {
        let cmd = portable_command(Path::new("C:\\Users\\me\\.crewroom\\mcp\\crewroom-mcp.exe"), "session-start").unwrap();
        assert_eq!(cmd, "C:/Users/me/.crewroom/mcp/crewroom-mcp.exe session-start");
        let mine = "{\"hooks\":{\"SessionStart\":[{\"matcher\":\"startup\",\"hooks\":[{\"type\":\"command\",\"command\":\"echo mine\"}]}]}}";
        let on = codex_hook(mine, Some(&cmd)).unwrap();
        assert!(on.contains("echo mine") && on.contains("\"matcher\": \"startup|resume|clear\"") && on.contains("crewroom-mcp.exe session-start"));
        assert_eq!(codex_hook(&on, Some(&cmd)).unwrap(), on, "adding twice changes nothing");
        assert_eq!(codex_hook(&on, None).unwrap().replace(char::is_whitespace, ""), mine.replace(char::is_whitespace, ""));
        // Claude's own hook stays without a matcher.
        assert!(!claude_hook("", Some(&cmd)).unwrap().contains("matcher"));
    }

    #[test]
    fn a_path_that_needs_quoting_gets_no_portable_command() {
        for p in ["C:\\Users\\John Smith\\.crewroom\\mcp\\crewroom-mcp.exe", "C:\\Users\\a&b\\x.exe", "C:\\Users\\it's\\x.exe", ""] {
            assert_eq!(portable_command(Path::new(p), "session-start"), None, "{p}");
        }
    }

    #[test]
    fn antigravity_gets_a_named_entry_and_keeps_the_others() {
        let mine = "{\"my-hook\":{\"Stop\":[{\"type\":\"command\",\"command\":\"x.sh\"}]}}";
        let on = agy_hook(mine, Some("C:/h/crewroom-mcp.exe session-start --format antigravity")).unwrap();
        assert!(on.contains("my-hook") && on.contains("\"crewroom\"") && on.contains("\"SessionStart\"") && on.contains("--format antigravity"));
        assert_eq!(agy_hook(&on, Some("C:/h/crewroom-mcp.exe session-start --format antigravity")).unwrap(), on);
        let moved = agy_hook(&on, Some("D:/new/crewroom-mcp.exe session-start --format antigravity")).unwrap();
        assert!(moved.contains("D:/new") && !moved.contains("C:/h"));
        assert_eq!(agy_hook(&on, None).unwrap().replace(char::is_whitespace, ""), mine.replace(char::is_whitespace, ""));
        assert_eq!(agy_hook(&agy_hook("", Some("c")).unwrap(), None).unwrap().trim(), "{}");
        assert_eq!(agy_hook("[1]", Some("c")), None);
    }

    #[test]
    fn copilot_gets_a_file_of_its_own_with_both_shell_forms() {
        let t = copilot_hook_file(Path::new("C:\\Users\\John Smith\\.crewroom\\mcp\\crewroom-mcp.exe"));
        let v: serde_json::Value = serde_json::from_str(&t).unwrap();
        assert_eq!(v["version"], 1);
        let h = &v["hooks"]["sessionStart"][0];
        assert_eq!(h["powershell"], "& \"C:/Users/John Smith/.crewroom/mcp/crewroom-mcp.exe\" session-start --format flat");
        assert_eq!(h["bash"], "\"C:/Users/John Smith/.crewroom/mcp/crewroom-mcp.exe\" session-start --format flat");
        assert_eq!(h["timeoutSec"], 10);
    }

    #[test]
    fn kimi_gets_one_rule_between_comment_lines_and_keeps_the_rest() {
        let mine = "default_model = \"k\"\n\n[[hooks]]\nevent = \"Notification\"\ncommand = \"say hi\"\n";
        let cmd = "C:/h/crewroom-mcp.exe session-start --format plain";
        let on = kimi_hook(mine, Some(cmd)).unwrap();
        assert!(on.starts_with(mine.trim_end()) && on.contains("event = \"SessionStart\"") && on.contains("matcher = \"startup|resume\"") && on.contains(&format!("command = '{cmd}'")) && on.contains("timeout = 10"));
        // Only the four fields Kimi allows.
        let ours: String = on.lines().skip_while(|l| !l.starts_with("# crewroom:start")).skip(2).take_while(|l| !l.starts_with("# crewroom:end")).collect::<Vec<_>>().join("\n");
        assert_eq!(ours.lines().map(|l| l.split('=').next().unwrap().trim()).collect::<Vec<_>>(), ["event", "matcher", "command", "timeout"]);
        assert_eq!(kimi_hook(&on, Some(cmd)).unwrap(), on, "adding twice changes nothing");
        assert_eq!(kimi_hook(&on, None).unwrap(), mine);
        assert_eq!(kimi_hook("", None).unwrap(), "");
        // Refuses what cannot sit in a TOML literal string, and damaged markers.
        assert_eq!(kimi_hook("", Some("it's")), None);
        assert_eq!(kimi_hook("# crewroom:start x\nhalf", Some(cmd)), None);
    }

    #[test]
    fn quotes_only_what_needs_it() {
        assert_eq!(quote("crewroom"), "crewroom");
        assert_eq!(quote("C:\\a b\\x.exe"), "\"C:\\a b\\x.exe\"");
        assert_eq!(quote("a\"b"), "\"a\\\"b\"");
    }

    #[test]
    fn builds_the_add_commands_each_tool_expects() {
        let cmd = vec!["C:\\m\\crewroom-mcp.exe".to_string()];
        let env = vec!["CREWROOM_HOME=D:\\x".to_string()];
        assert_eq!(MCP_TOOLS[0].add_args(&cmd, &env), ["mcp", "add", "-s", "user", "-e", "CREWROOM_HOME=D:\\x", "crewroom", "--", "C:\\m\\crewroom-mcp.exe"]);
        assert_eq!(MCP_TOOLS[1].add_args(&cmd, &env), ["mcp", "add", "--env", "CREWROOM_HOME=D:\\x", "crewroom", "--", "C:\\m\\crewroom-mcp.exe"]);
        assert_eq!(MCP_TOOLS[2].add_args(&cmd, &[]), ["mcp", "add", "crewroom", "--", "C:\\m\\crewroom-mcp.exe"]);
    }

    #[test]
    fn reads_the_servers_answers() {
        let ok = [
            r#"{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"crewroom"}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"a"},{"name":"b"},{"name":"c"},{"name":"d"}]}}"#,
            r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"- Ada · Dev · 3 conversations\n  s\n- Bo · Dev · 1 conversations\n  s"}]}}"#,
        ]
        .join("\n");
        assert_eq!(parse_server_answers(&ok), Ok((4, 2)));
        let broken = [
            r#"{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"a"}]}}"#,
            r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"crew.json is not a crew file"}],"isError":true}}"#,
        ]
        .join("\n");
        assert!(parse_server_answers(&broken).unwrap_err().contains("crew.json is not a crew file"));
        assert!(parse_server_answers("").is_err());
        assert!(parse_server_answers("garbage\n").is_err());
    }

    /// Starts the real helper when it has been built (it is in target/release or target/debug) and runs the check on it.
    #[test]
    fn the_connection_test_works_against_the_real_helper() {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("target");
        let Some(src) = ["release", "debug"].iter().map(|p| target.join(p).join(exe_name())).find(|p| p.is_file()) else { return };
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let crew = r#"{"version":1,"members":[{"id":"ada","name":"Ada","role":"Dev","summary":"s","confidence":"medium","reason":"r","sessions":[{"tool":"claude-code","id":"a","userMessages":2},{"tool":"futuretool","id":"b","userMessages":1}],"createdAt":"t","updatedAt":"t"}],"unplaced":[],"updatedAt":"t"}"#;
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("crew.json"), crew).unwrap();
        install_mcp_binary(&data, &src);
        let c = test_server(&data).expect("the helper should answer");
        assert!(c.tools >= 3, "{c:?}");
        assert_eq!(c.members, 1);
        // Nothing installed yet gives a plain message instead of a crash.
        assert!(test_server(&tmp.path().join("empty")).unwrap_err().contains("not installed"));
        // A crew file nobody can read is reported, not hidden.
        std::fs::write(data.join("crew.json"), "not json").unwrap();
        assert!(test_server(&data).unwrap_err().contains("could not read the crew"));
    }

    /// A running program cannot be written over on Windows, but it can be renamed; this holds the file the same way.
    #[cfg(windows)]
    #[test]
    fn replaces_a_server_that_a_tool_is_running() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (src, data) = (tmp.path().join("src.exe"), tmp.path().join("data"));
        std::fs::write(&src, "old").unwrap();
        let p = install_mcp_binary(&data, &src);
        std::fs::write(&src, "new").unwrap();
        // Share read and delete, not write.
        let running = std::fs::OpenOptions::new().read(true).share_mode(1 | 4).open(&p).unwrap();
        assert_eq!(install_mcp_binary(&data, &src), p);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new");
        // Once the tool has let go, the next start removes what was set aside.
        drop(running);
        install_mcp_binary(&data, &src);
        assert_eq!(std::fs::read_dir(p.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn copies_the_server_into_the_data_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src.exe");
        std::fs::write(&src, "x").unwrap();
        let p = install_mcp_binary(&tmp.path().join("data"), &src);
        assert!(p.starts_with(tmp.path().join("data")));
        assert_eq!(std::fs::read_to_string(p).unwrap(), "x");
    }
}
