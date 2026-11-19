use super::common::{iso_from_ms, str_of};
use crate::model::{LiveSession, ToolId};
use crate::safe_fs::SafeFs;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::path::Path;

static PID_FILE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\d+\.json$").unwrap());

/// Reads the per-process files Claude Code keeps in ~/.claude/sessions while a session is open.
/// These files are not a documented interface, so every field is optional and unknown shapes are skipped.
/// The .key files beside them are never opened.
pub fn read_claude_live(fs: &SafeFs, dir: &Path) -> (Vec<LiveSession>, Vec<String>) {
    let files = fs.list_files(dir, false, Some(&|n: &str| PID_FILE.is_match(n)));
    let (mut live, mut warnings) = (Vec::new(), Vec::new());
    for file in files {
        let parsed = fs.read_text(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let Some(j) = parsed.filter(Value::is_object) else {
            warnings.push(format!("Unreadable live session file skipped: {}", file.display()));
            continue;
        };
        let (Some(pid), Some(session_id)) = (j["pid"].as_u64(), str_of(&j["sessionId"])) else { continue };
        let pid = pid as u32;
        live.push(LiveSession {
            tool: ToolId::ClaudeCode,
            session_id: session_id.to_string(),
            pid,
            process_alive: is_alive(pid),
            status: str_of(&j["status"]).map(String::from),
            origin: str_of(&j["entrypoint"]).map(String::from),
            name: str_of(&j["name"]).map(String::from),
            cwd: str_of(&j["cwd"]).map(String::from),
            updated_at: j["updatedAt"].as_f64().filter(|n| *n > 0.0).and_then(iso_from_ms),
            tool_version: str_of(&j["version"]).map(String::from),
        });
    }
    (live, warnings)
}

/// Whether a process with this id is still running.
#[cfg(windows)]
pub fn is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return false;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return windows_sys::Win32::Foundation::GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok != 0 && code == 259 // STILL_ACTIVE
    }
}

#[cfg(unix)]
pub fn is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let r = unsafe { libc::kill(pid as i32, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(test)]
mod tests {
    #[test]
    fn own_process_is_alive() {
        assert!(super::is_alive(std::process::id()));
    }
}
