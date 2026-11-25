//! LLM runners: something that answers one prompt with JSON matching a schema, by spawning the
//! person's own installed AI CLIs. Crewroom never sees or stores credentials.
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const MARK: &str = "[crewroom]";
const DEFAULT_TIMEOUT_MS: u64 = 10 * 60_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct RunnerError(pub String);

impl RunnerError {
    pub fn new(msg: impl Into<String>) -> Self {
        RunnerError(msg.into())
    }
}

#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub system: String,
    pub prompt: String,
    pub schema: Value,
}

/// Something that answers one prompt with JSON matching a schema. Blocking.
pub trait LlmRunner: Send + Sync {
    fn name(&self) -> &str;
    fn run_json(&self, req: &LlmRequest) -> Result<Value, RunnerError>;
}

pub fn default_work_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("llm-workdir")
}

// ---------------------------------------------------------------------------------------------
// Process helpers
// ---------------------------------------------------------------------------------------------

/// The file endings Windows can start as a program.
const WINDOWS_PROGRAMS: [&str; 4] = [".exe", ".cmd", ".bat", ".com"];

/// The endings to try for a command: on Windows only the ones that can be started. A tool installed
/// with npm has a file with no ending next to its `.cmd` (a script for Unix shells); starting that
/// one fails with "not a valid Win32 application" (os error 193), so it is never picked.
fn command_endings(command: &str, windows: bool) -> Vec<String> {
    if !windows {
        return vec![String::new()];
    }
    let lower = command.to_lowercase();
    if WINDOWS_PROGRAMS.iter().any(|e| lower.ends_with(e)) {
        return vec![String::new()];
    }
    WINDOWS_PROGRAMS.iter().map(|e| e.to_string()).collect()
}

/// Finds an executable on PATH (trying .exe/.cmd/.bat/.com on Windows). A path with a separator is
/// checked as is.
pub fn resolve_command(command: &str) -> Option<PathBuf> {
    resolve_in(command, std::env::var_os("PATH").as_deref(), cfg!(windows))
}

fn resolve_in(command: &str, path: Option<&std::ffi::OsStr>, windows: bool) -> Option<PathBuf> {
    let exts = command_endings(command, windows);
    let try_dir = |dir: &Path| -> Option<PathBuf> {
        for e in &exts {
            let p = dir.join(format!("{command}{e}"));
            if p.is_file() {
                return Some(p);
            }
        }
        None
    };
    if command.contains('/') || command.contains('\\') {
        let p = Path::new(command);
        return exts.iter().map(|e| PathBuf::from(format!("{command}{e}"))).find(|p| p.is_file()).or_else(|| (!windows && p.is_file()).then(|| p.to_path_buf()));
    }
    std::env::split_paths(path?).find_map(|d| try_dir(&d))
}

static SHIM_TARGET: Lazy<Regex> = Lazy::new(|| Regex::new(r#""%dp0%\\([^"]+)"\s+%\*"#).unwrap());

/// What an npm launcher (`tool.cmd`) really starts: the program, and the script it is given first.
/// Starting that directly keeps cmd.exe out of it, which cannot take an argument of several lines
/// (a system prompt is one). None when the file is not such a launcher.
fn npm_shim_target(shim: &Path) -> Option<(PathBuf, Vec<String>)> {
    let ext = shim.extension()?.to_string_lossy().to_lowercase();
    if ext != "cmd" && ext != "bat" {
        return None;
    }
    let text = fs::read_to_string(shim).ok()?;
    let rel = SHIM_TARGET.captures_iter(&text).last()?.get(1)?.as_str().to_string();
    let dir = shim.parent()?;
    let target = dir.join(rel);
    if !target.is_file() {
        return None;
    }
    let kind = target.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match kind.as_str() {
        "exe" => Some((target, vec![])),
        "js" | "mjs" | "cjs" => {
            let own = dir.join("node.exe");
            let node = if own.is_file() { own } else { resolve_command("node")? };
            Some((node, vec![target.to_string_lossy().into_owned()]))
        }
        _ => None,
    }
}

/// The program to start for a command, and the arguments that go before the caller's own.
fn launch_plan(command: &str) -> (PathBuf, Vec<String>) {
    let program = resolve_command(command).unwrap_or_else(|| PathBuf::from(command));
    if cfg!(windows) {
        if let Some(plan) = npm_shim_target(&program) {
            return plan;
        }
    }
    (program, vec![])
}

/// True when the command can be found on PATH.
pub fn command_exists(command: &str) -> bool {
    resolve_command(command).is_some()
}

struct CliOutput {
    code: Option<i32>,
    out: String,
    err: String,
}

fn secs(ms: u64) -> u64 {
    (ms as f64 / 1000.0).round() as u64
}

/// Runs a command, feeds it stdin, collects stdout and stderr, kills it after the timeout.
/// `label` is how the command is named in errors.
fn run_cli(command: &str, label: &str, args: &[String], cwd: &Path, stdin: &str, timeout_ms: u64) -> Result<CliOutput, RunnerError> {
    let (program, first) = launch_plan(command);
    let mut cmd = Command::new(&program);
    cmd.args(&first).args(args).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            RunnerError::new(format!("{label} was not found on PATH."))
        } else if e.raw_os_error() == Some(193) {
            RunnerError::new(format!("{label} could not be started: {} is not a program Windows can run.", program.display()))
        } else {
            RunnerError::new(e.to_string())
        }
    })?;
    if let Some(mut si) = child.stdin.take() {
        let data = stdin.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = si.write_all(&data);
        });
    }
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let h_out = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let h_err = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RunnerError::new(format!("{label} did not answer within {} s", secs(timeout_ms))));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(RunnerError::new(e.to_string())),
        }
    };
    let out = String::from_utf8_lossy(&h_out.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&h_err.join().unwrap_or_default()).into_owned();
    Ok(CliOutput { code: status.code(), out, err })
}

fn code_text(code: Option<i32>) -> String {
    code.map(|c| c.to_string()).unwrap_or_else(|| "null".into())
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Creates a fresh, uniquely named folder under `base` (like mkdtemp).
fn make_temp_dir(base: &Path, prefix: &str) -> Result<PathBuf, RunnerError> {
    fs::create_dir_all(base).map_err(|e| RunnerError::new(e.to_string()))?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    for _ in 0..20 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("{prefix}{:x}-{:x}-{n}", std::process::id(), nanos));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(RunnerError::new(e.to_string())),
        }
    }
    Err(RunnerError::new("could not create a work folder"))
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Agentic CLIs take the prompt as an argument, which is too short for a digest; the request goes in a file instead.
fn with_prompt_file<T>(work_dir: &Path, body: &str, f: impl FnOnce(&Path) -> Result<T, RunnerError>) -> Result<T, RunnerError> {
    let dir = TempDir(make_temp_dir(work_dir, "job-")?);
    fs::write(dir.0.join("input.md"), body).map_err(|e| RunnerError::new(e.to_string()))?;
    f(&dir.0)
}

fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().map_or(true, |f| f != 0.0),
        Some(_) => true,
    }
}

// ---------------------------------------------------------------------------------------------
// Claude Code
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct ClaudeCliOptions {
    /// Executable name or path. Defaults to `claude` on PATH.
    pub command: Option<String>,
    pub model: Option<String>,
    /// Empty folder the CLI runs in, so no project instructions are picked up.
    pub work_dir: PathBuf,
    pub timeout_ms: Option<u64>,
}

/// Runs the person's own installed Claude Code (`claude -p`), so the call uses their own sign-in
/// and plan. The CLI runs with no tools, no MCP servers, no saved session, and in restricted mode
/// (user and project settings files ignored).
pub struct ClaudeCliRunner {
    pub opts: ClaudeCliOptions,
}

impl ClaudeCliRunner {
    pub fn new(opts: ClaudeCliOptions) -> Self {
        Self { opts }
    }

    pub fn args(&self, system: &str, schema: &Value) -> Vec<String> {
        [
            "-p",
            "--model",
            self.opts.model.as_deref().unwrap_or("sonnet"),
            "--no-session-persistence",
            "--restricted",
            "--tools",
            "",
            "--strict-mcp-config",
            "--output-format",
            "json",
            "--json-schema",
            &schema.to_string(),
            "--system-prompt",
            system,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }
}

impl LlmRunner for ClaudeCliRunner {
    fn name(&self) -> &str {
        "claude-code"
    }

    fn run_json(&self, req: &LlmRequest) -> Result<Value, RunnerError> {
        fs::create_dir_all(&self.opts.work_dir).map_err(|e| RunnerError::new(e.to_string()))?;
        let timeout = self.opts.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        let command = self.opts.command.as_deref().unwrap_or("claude");
        let args = self.args(&req.system, &req.schema);
        let stdin = format!("{MARK}\n{}", req.prompt);
        let label = if command == "claude" { "claude" } else { command };
        let r = match run_cli(command, label, &args, &self.opts.work_dir, &stdin, timeout) {
            Err(e) if e.0.ends_with("was not found on PATH.") => {
                return Err(RunnerError::new("Claude Code (claude) was not found on PATH. Install it and sign in once, then try again."))
            }
            other => other?,
        };
        parse_cli_result(&r.out).map_err(|e| {
            let detail = truncate(if r.err.trim().is_empty() { r.out.trim() } else { r.err.trim() }, 400);
            RunnerError::new(format!("claude exited with code {}: {}{}", code_text(r.code), e.0, if detail.is_empty() { String::new() } else { format!("\n{detail}") }))
        })
    }
}

/// Pulls the structured answer out of `claude -p --output-format json`.
pub fn parse_cli_result(stdout: &str) -> Result<Value, RunnerError> {
    let v: Value = serde_json::from_str(stdout).map_err(|_| RunnerError::new("the output was not JSON"))?;
    if truthy(v.get("is_error")) {
        let msg = match v.get("result").filter(|r| !r.is_null()).or_else(|| v.get("subtype").filter(|r| !r.is_null())) {
            Some(m) => js_string(m),
            None => "claude reported an error".into(),
        };
        return Err(RunnerError::new(msg));
    }
    if let Some(s) = v.get("structured_output") {
        return Ok(s.clone());
    }
    if let Some(text) = v.get("result").and_then(Value::as_str) {
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            return Ok(parsed);
        }
    }
    Err(RunnerError::new("no structured answer in the output"))
}

// ---------------------------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct CodexExecOptions {
    pub command: Option<String>,
    pub model: Option<String>,
    pub work_dir: PathBuf,
    pub timeout_ms: Option<u64>,
}

/// Runs the person's own installed Codex (`codex exec`) with a read-only sandbox and no saved session.
pub struct CodexExecRunner {
    pub opts: CodexExecOptions,
}

impl CodexExecRunner {
    pub fn new(opts: CodexExecOptions) -> Self {
        Self { opts }
    }
}

impl LlmRunner for CodexExecRunner {
    fn name(&self) -> &str {
        "codex"
    }

    fn run_json(&self, req: &LlmRequest) -> Result<Value, RunnerError> {
        let tmp = TempDir(make_temp_dir(&self.opts.work_dir, "codex-")?);
        let schema_file = tmp.0.join("schema.json");
        let out_file = tmp.0.join("answer.json");
        fs::write(&schema_file, req.schema.to_string()).map_err(|e| RunnerError::new(e.to_string()))?;
        let mut args: Vec<String> = ["exec", "--ephemeral", "--skip-git-repo-check", "--sandbox", "read-only", "--cd"].iter().map(|s| s.to_string()).collect();
        args.push(tmp.0.to_string_lossy().into_owned());
        args.push("--output-schema".into());
        args.push(schema_file.to_string_lossy().into_owned());
        args.push("--output-last-message".into());
        args.push(out_file.to_string_lossy().into_owned());
        if let Some(m) = &self.opts.model {
            args.push("--model".into());
            args.push(m.clone());
        }
        args.push("-".into());
        let timeout = self.opts.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        let command = self.opts.command.as_deref().unwrap_or("codex");
        let stdin = format!("{MARK}\n{}\n\n---\n\n{}", req.system, req.prompt);
        let r = run_cli(command, command, &args, &tmp.0, &stdin, timeout)?;
        if r.code != Some(0) {
            let lines: Vec<&str> = r.err.trim().split('\n').collect();
            let last = lines[lines.len().saturating_sub(3)..].join(" ");
            return Err(RunnerError::new(format!("codex exited with code {}: {}", code_text(r.code), truncate(&last, 400))));
        }
        let text = fs::read_to_string(&out_file).map_err(|e| RunnerError::new(e.to_string()))?;
        serde_json::from_str(&text).map_err(|_| RunnerError::new("codex did not return JSON"))
    }
}

// ---------------------------------------------------------------------------------------------
// Fallback
// ---------------------------------------------------------------------------------------------

/// Tries each runner in turn, so a tool that is out of quota does not block the job.
pub struct FallbackRunner {
    name: String,
    runners: Vec<Box<dyn LlmRunner>>,
}

impl FallbackRunner {
    pub fn new(runners: Vec<Box<dyn LlmRunner>>) -> Self {
        let name = runners.iter().map(|r| r.name().to_string()).collect::<Vec<_>>().join(" > ");
        Self { name, runners }
    }
}

impl LlmRunner for FallbackRunner {
    fn name(&self) -> &str {
        &self.name
    }

    fn run_json(&self, req: &LlmRequest) -> Result<Value, RunnerError> {
        let mut errors: Vec<String> = vec![];
        for r in &self.runners {
            match r.run_json(req) {
                Ok(v) => return Ok(v),
                Err(e) => errors.push(format!("{}: {}", r.name(), e.0)),
            }
        }
        Err(RunnerError::new(if errors.is_empty() { "No AI tool available.".to_string() } else { errors.join("\n") }))
    }
}

// ---------------------------------------------------------------------------------------------
// Agy and Kimi
// ---------------------------------------------------------------------------------------------

const FILE_PROMPT: &str = "[crewroom] Read input.md in the current folder and do exactly what it says. Do not create, change or delete any files. Answer with the JSON only.";

static FENCED: Lazy<Regex> = Lazy::new(|| Regex::new(r"```(?:json)?\s*([\s\S]*?)```").unwrap());

/// Finds the first JSON object in free text (for tools without structured output).
pub fn extract_json(text: &str) -> Result<Value, RunnerError> {
    let fenced = FENCED.captures(text).map(|c| c[1].to_string());
    let candidates = [fenced, Some(text.to_string())];
    for c in candidates.iter().flatten() {
        if c.is_empty() {
            continue;
        }
        let (Some(start), Some(end)) = (c.find('{'), c.rfind('}')) else { continue };
        if end <= start {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(&c[start..=end]) {
            return Ok(v);
        }
    }
    Err(RunnerError::new("no JSON in the answer"))
}

fn request_body(req: &LlmRequest) -> String {
    format!("{MARK}\n\n{}\n\nAnswer with a single JSON object that matches this JSON Schema:\n{}\n\n---\n\n{}\n", req.system, req.schema, req.prompt)
}

#[derive(Debug, Clone, Default)]
pub struct CliOptions {
    pub command: Option<String>,
    pub work_dir: PathBuf,
    pub timeout_ms: Option<u64>,
}

/// Antigravity's CLI (`agy --print`) in plan mode, with structured output. Uses the person's own Google sign-in.
pub struct AgyRunner {
    pub opts: CliOptions,
}

impl AgyRunner {
    pub fn new(opts: CliOptions) -> Self {
        Self { opts }
    }
}

impl LlmRunner for AgyRunner {
    fn name(&self) -> &str {
        "antigravity"
    }

    fn run_json(&self, req: &LlmRequest) -> Result<Value, RunnerError> {
        with_prompt_file(&self.opts.work_dir, &request_body(req), |dir| {
            let command = self.opts.command.as_deref().unwrap_or("agy");
            let args: Vec<String> = vec![
                format!("--print={FILE_PROMPT}"),
                "--output-format".into(),
                "json".into(),
                "--json-schema".into(),
                req.schema.to_string(),
                "--mode".into(),
                "plan".into(),
            ];
            let r = run_cli(command, command, &args, dir, "", self.opts.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS))?;
            let v: Value = serde_json::from_str(&r.out).map_err(|_| {
                RunnerError::new(format!("agy exited with code {}: {}", code_text(r.code), truncate(if r.err.is_empty() { r.out.trim() } else { r.err.trim() }, 400)))
            })?;
            if truthy(v.get("status")) && v["status"].as_str() != Some("SUCCESS") {
                return Err(RunnerError::new(format!("agy: {} {}", js_string(&v["status"]), truncate(&v.get("response").filter(|x| !x.is_null()).map(js_string).unwrap_or_default(), 300))));
            }
            if let Some(s) = v.get("structured_output") {
                return Ok(s.clone());
            }
            extract_json(&v.get("response").filter(|x| !x.is_null()).map(js_string).unwrap_or_default())
        })
    }
}

/// Kimi Code (`kimi -p`). No structured output, so the JSON is taken from the reply text.
pub struct KimiRunner {
    pub opts: CliOptions,
}

impl KimiRunner {
    pub fn new(opts: CliOptions) -> Self {
        Self { opts }
    }
}

impl LlmRunner for KimiRunner {
    fn name(&self) -> &str {
        "kimi"
    }

    fn run_json(&self, req: &LlmRequest) -> Result<Value, RunnerError> {
        with_prompt_file(&self.opts.work_dir, &request_body(req), |dir| {
            let command = self.opts.command.as_deref().unwrap_or("kimi");
            let args = vec!["-p".to_string(), FILE_PROMPT.to_string()];
            let r = run_cli(command, command, &args, dir, "", self.opts.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS))?;
            if r.code != Some(0) {
                let src = if r.err.is_empty() { &r.out } else { &r.err };
                let errs = src.trim().split('\n').filter(|l| l.to_lowercase().contains("error")).collect::<Vec<_>>().join(" ");
                let errs = truncate(&errs, 400);
                return Err(RunnerError::new(format!("kimi exited with code {}: {}", code_text(r.code), if errs.is_empty() { "no details" } else { &errs })));
            }
            extract_json(&r.out)
        })
    }
}

/// Every runner Crewroom knows, in order of preference, limited to the CLIs that are installed.
pub fn available_runners(installed: &dyn Fn(&str) -> bool, work_dir: &Path) -> Vec<Box<dyn LlmRunner>> {
    available_runners_within(installed, work_dir, None)
}

/// Like [`available_runners`], with each tool given at most `timeout_ms` to answer (None: the long default).
pub fn available_runners_within(installed: &dyn Fn(&str) -> bool, work_dir: &Path, timeout_ms: Option<u64>) -> Vec<Box<dyn LlmRunner>> {
    let mut list: Vec<Box<dyn LlmRunner>> = vec![];
    let wd = work_dir.to_path_buf();
    if installed("claude") {
        list.push(Box::new(ClaudeCliRunner::new(ClaudeCliOptions { work_dir: wd.clone(), timeout_ms, ..Default::default() })));
    }
    if installed("codex") {
        list.push(Box::new(CodexExecRunner::new(CodexExecOptions { work_dir: wd.clone(), timeout_ms, ..Default::default() })));
    }
    if installed("agy") {
        list.push(Box::new(AgyRunner::new(CliOptions { work_dir: wd.clone(), timeout_ms, ..Default::default() })));
    }
    if installed("kimi") {
        list.push(Box::new(KimiRunner::new(CliOptions { work_dir: wd, timeout_ms, ..Default::default() })));
    }
    list
}

/// The runner name (`claude-code`, `codex`, `antigravity`, `kimi`) behind a tool id as the app's "works in"
/// list or its settings write it, when that tool can answer a prompt without a window.
pub fn runner_name_of(tool: &str) -> Option<&'static str> {
    match tool {
        "claude" | "claude-app" | "claude-code" => Some("claude-code"),
        "codex" | "chatgpt-app" => Some("codex"),
        "agy" | "antigravity-app" | "antigravity" => Some("antigravity"),
        "kimi" | "kimi-app" => Some("kimi"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_runs_with_no_tools_no_mcp_no_saved_session_and_restricted_settings() {
        let args = ClaudeCliRunner::new(ClaudeCliOptions { work_dir: "x".into(), ..Default::default() }).args("sys", &json!({ "type": "object" }));
        for a in ["-p", "--no-session-persistence", "--restricted", "--strict-mcp-config"] {
            assert!(args.iter().any(|x| x == a), "{a}");
        }
        assert_eq!(args[args.iter().position(|a| a == "--tools").unwrap() + 1], "");
        assert_eq!(args[args.iter().position(|a| a == "--model").unwrap() + 1], "sonnet");
        assert!(!args.iter().any(|a| a == "--dangerously-skip-permissions"));
    }

    #[test]
    fn reads_structured_output_and_reports_errors() {
        assert_eq!(parse_cli_result(&json!({ "structured_output": { "a": 1 }, "result": "" }).to_string()).unwrap(), json!({ "a": 1 }));
        assert_eq!(parse_cli_result(&json!({ "result": "{\"b\":2}" }).to_string()).unwrap(), json!({ "b": 2 }));
        let e = parse_cli_result(&json!({ "is_error": true, "result": "limit reached" }).to_string()).unwrap_err();
        assert!(e.0.contains("limit reached"));
        assert!(parse_cli_result("not json").is_err());
        assert!(parse_cli_result("{}").is_err());
    }

    #[test]
    fn extracts_json_from_free_text() {
        assert_eq!(extract_json("Sure!\n```json\n{\"a\": 1}\n```").unwrap(), json!({ "a": 1 }));
        assert_eq!(extract_json("here: {\"a\": {\"b\": 2}} done").unwrap(), json!({ "a": { "b": 2 } }));
        assert!(extract_json("nothing").is_err());
    }

    struct Fake(&'static str, Option<Value>);
    impl LlmRunner for Fake {
        fn name(&self) -> &str {
            self.0
        }
        fn run_json(&self, _r: &LlmRequest) -> Result<Value, RunnerError> {
            self.1.clone().ok_or_else(|| RunnerError::new("quota reached"))
        }
    }

    #[test]
    fn fallback_tries_each_runner_in_turn() {
        let req = LlmRequest { system: "s".into(), prompt: "p".into(), schema: json!({}) };
        let ok = FallbackRunner::new(vec![Box::new(Fake("a", None)), Box::new(Fake("b", Some(json!({ "x": 1 }))))]);
        assert_eq!(ok.name(), "a > b");
        assert_eq!(ok.run_json(&req).unwrap(), json!({ "x": 1 }));
        let bad = FallbackRunner::new(vec![Box::new(Fake("a", None)), Box::new(Fake("b", None))]);
        assert_eq!(bad.run_json(&req).unwrap_err().0, "a: quota reached\nb: quota reached");
        assert_eq!(FallbackRunner::new(vec![]).run_json(&req).unwrap_err().0, "No AI tool available.");
    }

    #[test]
    fn lists_only_installed_runners() {
        let r = available_runners(&|c| c == "codex" || c == "kimi", Path::new("w"));
        assert_eq!(r.iter().map(|x| x.name()).collect::<Vec<_>>(), vec!["codex", "kimi"]);
        assert_eq!(default_work_dir(Path::new("d")), Path::new("d").join("llm-workdir"));
    }

    #[test]
    fn on_windows_never_picks_the_file_without_an_ending() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        // npm leaves a Unix script with no ending next to the .cmd; a real program sits later on PATH.
        fs::write(a.join("tool"), "#!/bin/sh\n").unwrap();
        fs::write(a.join("tool.cmd"), "@echo off\n").unwrap();
        fs::write(b.join("tool.exe"), "").unwrap();
        fs::write(b.join("only"), "#!/bin/sh\n").unwrap();
        let path = std::env::join_paths([&a, &b]).unwrap();
        assert_eq!(resolve_in("tool", Some(path.as_os_str()), true), Some(a.join("tool.cmd")));
        assert_eq!(resolve_in("tool.exe", Some(path.as_os_str()), true), Some(b.join("tool.exe")));
        assert_eq!(resolve_in("only", Some(path.as_os_str()), true), None);
        // Elsewhere the plain name is the program.
        assert_eq!(resolve_in("tool", Some(path.as_os_str()), false), Some(a.join("tool")));
    }

    #[test]
    fn reads_what_an_npm_launcher_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let script = dir.join("node_modules").join("@x").join("tool").join("bin").join("tool.js");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, "").unwrap();
        fs::write(dir.join("node.exe"), "").unwrap();
        let shim = dir.join("tool.cmd");
        fs::write(&shim, "@ECHO off\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n)\r\nendLocal & \"%_prog%\"  \"%dp0%\\node_modules\\@x\\tool\\bin\\tool.js\" %*\r\n").unwrap();
        let (program, first) = npm_shim_target(&shim).unwrap();
        assert_eq!(program, dir.join("node.exe"));
        assert_eq!(first, vec![dir.join("node_modules\\@x\\tool\\bin\\tool.js").to_string_lossy().into_owned()]);
        // Another kind of batch file, or a program, is started as it is.
        fs::write(dir.join("other.cmd"), "@echo hello %*\r\n").unwrap();
        assert_eq!(npm_shim_target(&dir.join("other.cmd")), None);
        assert_eq!(npm_shim_target(&dir.join("node.exe")), None);
    }

    #[test]
    fn reports_a_missing_command_and_runs_a_real_one() {
        let tmp = tempfile::tempdir().unwrap();
        let r = ClaudeCliRunner::new(ClaudeCliOptions { command: Some("crewroom-no-such-cli".into()), work_dir: tmp.path().to_path_buf(), ..Default::default() });
        let e = r.run_json(&LlmRequest { system: "s".into(), prompt: "p".into(), schema: json!({}) }).unwrap_err();
        assert!(e.0.contains("was not found on PATH"));
        if command_exists("cargo") {
            let out = run_cli("cargo", "cargo", &["--version".to_string()], tmp.path(), "", 60_000).unwrap();
            assert_eq!(out.code, Some(0));
            assert!(out.out.starts_with("cargo"));
        }
    }
}
