//! Crewroom's MCP server over stdio (newline-delimited JSON-RPC). AI tools start it themselves once
//! the person turns on "Connect conversations" in Crewroom. It reads; it writes down only visits and the
//! manager's job requests, which wait for the person. The tool logic lives in
//! `crewroom_core::mcp`.
use crewroom_core::mcp::{handle_line, Caller, Ctx};
use crewroom_core::store::data_dir;
use std::io::{BufRead, Write};

#[cfg(unix)]
fn parent_pid() -> u32 {
    unsafe { libc::getppid() as u32 }
}

#[cfg(windows)]
fn parent_pid() -> u32 {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS};
    let me = std::process::id();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return 0;
        }
        let mut entry: PROCESSENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32>() as u32;
        let mut parent = 0;
        let mut ok = Process32First(snap, &mut entry);
        while ok != 0 {
            if entry.th32ProcessID == me {
                parent = entry.th32ParentProcessID;
                break;
            }
            ok = Process32Next(snap, &mut entry);
        }
        CloseHandle(snap);
        parent
    }
}

#[cfg(not(any(unix, windows)))]
fn parent_pid() -> u32 {
    0
}

/// `crewroom-mcp session-start`: the start-up hook of an AI tool. The tool passes `{"session_id", "cwd", ...}` on
/// stdin; the answer is the conversation's Crewroom context in the form the tool adds to the conversation. It must
/// never fail or hang a start-up, so any problem (and "nothing to add") prints nothing and exits 0.
fn session_start() {
    use std::io::Read;
    let args: Vec<String> = std::env::args().collect();
    // `--format claude|flat|antigravity|plain`: the form the calling tool reads (default: Claude Code's).
    let format = args.iter().position(|a| a == "--format").and_then(|i| args.get(i + 1)).map(String::as_str).unwrap_or("claude");
    let mut input = String::new();
    let _ = std::io::stdin().take(1 << 20).read_to_string(&mut input);
    let v: serde_json::Value = serde_json::from_str(input.trim_start_matches('\u{feff}')).unwrap_or_default();
    let (session, cwd) = crewroom_core::mcp::hook_input(&v);
    let cwd = cwd.or_else(|| std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned())).unwrap_or_default();
    let text = crewroom_core::mcp::hook_context(&Ctx { data_dir: data_dir(), home: None }, session.as_deref(), &cwd);
    if !text.is_empty() {
        println!("{}", crewroom_core::mcp::hook_output(format, &text));
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("session-start") {
        session_start();
        return;
    }
    let ctx = Ctx { data_dir: data_dir(), home: None };
    let caller = Caller { ppid: parent_pid(), cwd: std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(), session: None };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    // The tool closes stdin when the conversation ends; every line read so far is answered first.
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if let Some(msg) = handle_line(&ctx, &caller, &line) {
            let mut out = stdout.lock();
            if writeln!(out, "{msg}").is_err() || out.flush().is_err() {
                break;
            }
        }
    }
}
