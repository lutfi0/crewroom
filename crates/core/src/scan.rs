use crate::model::{LiveSession, ScanResult, Session, SessionKind};
use crate::paths::{read_roots, tool_paths};
use crate::readers::antigravity::read_antigravity;
use crate::readers::claude_code::read_claude_code;
use crate::readers::claude_live::read_claude_live;
use crate::readers::codex::read_codex;
use crate::readers::kimi::read_kimi;
use crate::readers::zcode::read_zcode;
use crate::readers::{GroupCache, SessionCache, CREWROOM_MARK};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use std::collections::HashMap;
use std::path::PathBuf;

/// Reuse across scans so only new or changed files are read.
#[derive(Default)]
pub struct ScanCache {
    pub files: SessionCache,
    pub groups: GroupCache,
}

#[derive(Default)]
pub struct ScanOptions {
    /// Home folder to read from. Defaults to the current user's. Tests point it at a fixture.
    pub home: Option<PathBuf>,
    /// Folders Crewroom runs its own AI calls in; anything open there is Crewroom itself, not a visitor.
    pub ignore_cwds: Vec<String>,
}

fn norm(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// One tool failing (a locked database, a format change) must not hide the others.
fn safely<T>(name: &str, warnings: &mut Vec<String>, fallback: T, f: impl FnOnce() -> Result<T>) -> T {
    match f() {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("{name}: {e}"));
            fallback
        }
    }
}

/// Reads every supported tool's local history. Read-only; opens nothing outside the tool history folders.
pub fn scan(opts: &ScanOptions, cache: &mut ScanCache) -> ScanResult {
    let paths = tool_paths(opts.home.as_deref());
    let fs = SafeFs::new(read_roots(&paths));
    let home = paths.home.to_string_lossy().into_owned();
    let mut warnings = Vec::new();
    let ScanCache { files, groups } = cache;

    let claude = safely("Claude Code", &mut warnings, vec![], || read_claude_code(&fs, &paths.claude_projects, &home, files));
    let codex = safely("Codex", &mut warnings, vec![], || read_codex(&fs, &[&paths.codex_sessions, &paths.codex_archived], &home, files));
    let (live_claude, live_warnings) = read_claude_live(&fs, &paths.claude_live_sessions);
    let antigravity = safely("Antigravity", &mut warnings, vec![], || {
        let app = read_antigravity(&fs, &paths.antigravity_db, &home, groups, None)?;
        let cli = read_antigravity(&fs, &paths.antigravity_cli_db, &home, groups, Some("antigravity-cli"))?;
        Ok(merge_antigravity(app, cli))
    });
    let kimi = safely("Kimi", &mut warnings, vec![], || read_kimi(&fs, &paths.kimi_sessions, &paths.kimi_legacy_sessions, &home, files));
    let (zcode, zcode_live) = safely("ZCode", &mut warnings, (vec![], vec![]), || read_zcode(&fs, &paths.zcode_db, &home, groups));
    warnings.extend(live_warnings);
    let extra = crate::readers::extra::read_all(&fs, &paths.home, &home, files, groups, &mut warnings);

    let mut sessions: Vec<Session> = [claude, codex, antigravity, kimi, zcode, extra].into_iter().flatten().collect();
    for s in &mut sessions {
        if s.prompts.first().map_or(false, |p| p.starts_with(CREWROOM_MARK)) {
            s.kind = SessionKind::Internal;
        }
    }
    sessions.sort_by(|a, b| a.started_at.as_deref().unwrap_or("").cmp(b.started_at.as_deref().unwrap_or("")));
    let ignored: Vec<String> = opts.ignore_cwds.iter().map(|d| norm(d)).collect();
    let in_ignored = |cwd: Option<&str>| {
        cwd.map_or(false, |c| {
            let c = norm(c);
            ignored.iter().any(|d| c == *d || c.starts_with(&format!("{d}/")))
        })
    };
    for s in &mut sessions {
        if in_ignored(s.cwd.as_deref()) {
            s.kind = SessionKind::Internal;
        }
    }
    let live: Vec<LiveSession> = live_claude.into_iter().chain(zcode_live).filter(|l| !in_ignored(l.cwd.as_deref())).collect();
    ScanResult { sessions, live, warnings, files_opened: fs.opened() }
}

/// The Antigravity app and its command line can both list the same conversation. Each one is kept
/// once: the newer copy, keeping the agent either copy recorded.
pub fn merge_antigravity(app: Vec<Session>, cli: Vec<Session>) -> Vec<Session> {
    let mut order: Vec<String> = Vec::new();
    let mut by: HashMap<String, Session> = HashMap::new();
    for s in app.into_iter().chain(cli) {
        match by.remove(&s.id) {
            None => {
                order.push(s.id.clone());
                by.insert(s.id.clone(), s);
            }
            Some(had) => {
                let id = s.id.clone();
                // On a tie the copy listed first (the app's own) stays: the command line also lists the
                // app's conversations, as bare entries.
                let s_newer = s.modified_at.as_deref().unwrap_or("") > had.modified_at.as_deref().unwrap_or("");
                let (mut newer, other) = if s_newer { (s, had) } else { (had, s) };
                newer.agent = newer.agent.or(other.agent);
                by.insert(id, newer);
            }
        }
    }
    order.into_iter().filter_map(|id| by.remove(&id)).collect()
}
