//! The `crewroom-cli` command line: scan, staff, crew, handoff, archive and office.
use anyhow::{anyhow, Result};
use crewroom_core::archive::{archive, ArchiveOptions};
use crewroom_core::handoff::{write_handoff, HandoffMember, HandoffOpts};
use crewroom_core::launch::{is_installed, save_handoff};
use crewroom_core::model::{ScanResult, Session, SessionKind};
use crewroom_core::office::office_state;
use crewroom_core::staff::crew::{empty_crew, ref_key, session_key, Crew};
use crewroom_core::staff::runner::{available_runners, default_work_dir, FallbackRunner, LlmRunner};
use crewroom_core::staff::staffing::{pending_entries, staff, system_prompt, user_prompt, StaffOptions};
use crewroom_core::store::{crew_file, data_dir, load_crew, save_crew};
use crewroom_core::{scan, ScanCache, ScanOptions};
use std::collections::HashSet;
use std::path::Path;

const HELP: &str = "Usage: crewroom-cli <command> [options]

Commands:
  scan    Read local AI tool history and print what was found. Nothing is written or sent.
            --json   Print the full result as JSON
            --all    Also list subagent and reviewer sessions
            --files  List every file that was opened
  staff   Place sessions the crew has not seen yet into crew members, using your own
          AI tools (Claude Code, Codex, Antigravity or Kimi Code)
          on your own plan, or by project folder if none is installed. Saves the crew to ~/.crewroom/crew.json.
            --dry-run        Print exactly what would be sent, send nothing
            --no-save        Show the result without saving it
            --reset          Start a new crew (the old file is kept as crew.prev.json)
            --lang <name>    Language for names and roles (default: English)
  crew    Print the saved crew.
  office  Print who is working, waiting for you or off shift right now.
  archive Save every conversation as Markdown under ~/.crewroom/archive, with a page per
          crew member. Only conversations that changed since the last run are rewritten.
  handoff <member-id>
          Write a shift note from the member's latest session (uses your own AI tools),
          save it under ~/.crewroom/handoffs and print it.
";

/// First `n` characters.
fn take(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn pad_end(s: &str, n: usize) -> String {
    let len = s.chars().count();
    format!("{s}{}", " ".repeat(n.saturating_sub(len)))
}

fn pad_start(s: &str, n: usize) -> String {
    let len = s.chars().count();
    format!("{}{s}", " ".repeat(n.saturating_sub(len)))
}

/// "key count" pairs, most frequent first (ties keep first-seen order).
fn count<T>(items: &[T], key: impl Fn(&T) -> String) -> String {
    let mut m: Vec<(String, usize)> = vec![];
    for i in items {
        let k = key(i);
        match m.iter_mut().find(|(x, _)| *x == k) {
            Some(e) => e.1 += 1,
            None => m.push((k, 1)),
        }
    }
    m.sort_by(|a, b| b.1.cmp(&a.1));
    if m.is_empty() {
        "none".into()
    } else {
        m.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ")
    }
}

fn kind_str(k: SessionKind) -> &'static str {
    match k {
        SessionKind::Main => "main",
        SessionKind::Subagent => "subagent",
        SessionKind::Reviewer => "reviewer",
        SessionKind::Internal => "internal",
    }
}

/// The lowercase name serde gives an enum value.
fn enum_str<T: serde::Serialize>(v: T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn row(s: &Session) -> String {
    let date = pad_end(&take(s.started_at.as_deref().unwrap_or(""), 10), 10);
    let tool = pad_end(s.tool.as_str(), 11);
    let origin = pad_end(&take(s.origin.as_deref().unwrap_or("?"), 20), 20);
    let msgs = pad_start(&s.user_messages.to_string(), 4);
    let label = s.title.as_deref().or(s.prompts.first().map(String::as_str)).unwrap_or("");
    format!("{date}  {tool} {origin} {msgs}  {}", take(label, 70))
}

fn print_scan(r: &ScanResult, all: bool, files: bool) {
    let main: Vec<&Session> = r.sessions.iter().filter(|s| s.kind == SessionKind::Main && s.user_messages > 0).collect();
    let mut dates: Vec<&str> = r.sessions.iter().filter_map(|s| s.started_at.as_deref()).filter(|d| !d.is_empty()).collect();
    dates.sort();
    println!("Sessions: {} ({})", r.sessions.len(), count(&r.sessions, |s| kind_str(s.kind).to_string()));
    println!("Crew-relevant sessions: {}, typed messages: {}", main.len(), main.iter().map(|s| s.user_messages as u64).sum::<u64>());
    println!("By tool: {}", count(&main, |s| s.tool.as_str().to_string()));
    println!("By origin: {}", count(&main, |s| s.origin.clone().unwrap_or_else(|| "unknown".into())));
    if let (Some(first), Some(last)) = (dates.first(), dates.last()) {
        println!("History on disk: {} to {}", take(first, 10), take(last, 10));
    }
    println!();
    println!("Date        Tool        Origin               Msgs  Title or first prompt");
    let shown: Vec<&Session> = if all { r.sessions.iter().collect() } else { main };
    for s in shown {
        let tag = if all && s.kind != SessionKind::Main { format!("  [{}]", kind_str(s.kind)) } else { String::new() };
        println!("{}{tag}", row(s));
    }
    println!();
    let alive: Vec<_> = r.live.iter().filter(|l| l.process_alive).collect();
    println!("Open right now: {}", alive.len());
    for l in alive {
        println!("  {} {} {}", pad_end(l.status.as_deref().unwrap_or("?"), 6), pad_end(l.origin.as_deref().unwrap_or("?"), 16), l.name.as_deref().unwrap_or(&l.session_id));
    }
    if !r.warnings.is_empty() {
        println!("\nWarnings:\n  {}", r.warnings.join("\n  "));
    }
    if files {
        println!("\nFiles opened: {}\n  {}", r.files_opened.len(), r.files_opened.join("\n  "));
    } else {
        println!("\nFiles opened: {} (use --files to list them)", r.files_opened.len());
    }
}

fn print_crew(crew: &Crew, highlight: &[String]) {
    if crew.members.is_empty() {
        println!("No crew yet. Run: crewroom-cli staff");
        return;
    }
    for m in &crew.members {
        let tools = count(&m.sessions, |s| s.tool.as_str().to_string());
        let msgs: u64 = m.sessions.iter().map(|s| s.user_messages as u64).sum();
        let mark = if highlight.contains(&m.id) { "  [new]" } else { "" };
        println!("{}, {}{mark}", m.name, m.role);
        println!("  {}", m.summary);
        println!("  {} sessions, {msgs} typed messages ({tools}), confidence {}", m.sessions.len(), enum_str(m.confidence));
        println!("  Why: {}", m.reason);
        for s in &m.sessions {
            let label = s.label.as_deref().or(s.title.as_deref()).unwrap_or("(untitled)");
            println!("    {}  {}", take(s.started_at.as_deref().unwrap_or(""), 10), take(label, 70));
        }
        println!();
    }
    if !crew.unplaced.is_empty() {
        println!("Not placed: {}", crew.unplaced.len());
        for u in &crew.unplaced {
            let label = u.session.label.as_deref().or(u.session.title.as_deref()).unwrap_or("(untitled)");
            println!("  {}  {}", pad_end(&take(label, 50), 50), u.reason);
        }
    }
}

fn default_runner(dir: &Path) -> Option<FallbackRunner> {
    let list = available_runners(&|c| is_installed(c), &default_work_dir(dir));
    if list.is_empty() {
        None
    } else {
        Some(FallbackRunner::new(list))
    }
}

fn option<'a>(argv: &'a [String], name: &str) -> Option<&'a str> {
    let i = argv.iter().position(|a| a == name)?;
    argv.get(i + 1).map(String::as_str)
}

fn run_scan() -> ScanResult {
    scan(&ScanOptions::default(), &mut ScanCache::default())
}

/// The conversations of the first office, which is the one this command line works on.
fn main_sessions(dir: &std::path::Path, sessions: &[Session]) -> Vec<Session> {
    crewroom_core::offices::sessions_for(&crewroom_core::offices::load_all(dir), crewroom_core::offices::MAIN, sessions)
}

fn run_staff(argv: &[String]) -> Result<()> {
    let flags: HashSet<&str> = argv.iter().map(String::as_str).collect();
    let dir = data_dir();
    let language = option(argv, "--lang").unwrap_or("English").to_string();
    let reset = flags.contains("--reset");
    let crew = if reset { empty_crew(None) } else { load_crew(&dir)? };
    let sessions = main_sessions(&dir, &run_scan().sessions);
    let entries = pending_entries(&crew, &sessions, None, None);

    if flags.contains("--dry-run") {
        let prompt = user_prompt(&crew, &entries);
        println!("=== System prompt ===\n{}", system_prompt(&language));
        println!("\n=== Message ===\n{prompt}");
        println!("\n{} sessions, {} characters. Nothing was sent.", entries.len(), prompt.chars().count());
        return Ok(());
    }
    if entries.is_empty() {
        println!("Every session is already placed. Nothing to do.");
        return Ok(());
    }

    println!("Placing {} sessions with your own AI tools. This usually takes under a minute...", entries.len());
    let runner = default_runner(&dir);
    if runner.is_none() {
        println!("No supported AI tool found (Claude Code, Codex, Antigravity, Kimi Code). Grouping by project folder.");
    }
    let result = staff(
        &crew,
        &sessions,
        &StaffOptions { runner: runner.as_ref().map(|r| r as &dyn LlmRunner), language: Some(language.as_str()), ..Default::default() },
    );
    println!();
    print_crew(&result.crew, &result.new_members);
    if !result.warnings.is_empty() {
        println!("\nWarnings:\n  {}", result.warnings.join("\n  "));
    }

    if flags.contains("--no-save") {
        println!("\nNot saved (--no-save).");
        return Ok(());
    }
    if reset {
        let file = crew_file(&dir);
        let prev = file.to_string_lossy().trim_end_matches(".json").to_string() + ".prev.json";
        let _ = std::fs::copy(&file, prev);
    }
    save_crew(&dir, &result.crew)?;
    println!(
        "\nSaved to {}: {} new members, {} sessions placed, {} not placed.",
        crew_file(&dir).display(),
        result.new_members.len(),
        result.assigned,
        result.unplaced
    );
    Ok(())
}

fn run_handoff(argv: &[String]) -> Result<()> {
    let dir = data_dir();
    let crew = load_crew(&dir)?;
    let wanted = argv.first().map(String::as_str);
    let Some(m) = crew.members.iter().find(|x| Some(x.id.as_str()) == wanted) else {
        return Err(anyhow!("Unknown member. Ids: {}", crew.members.iter().map(|x| x.id.as_str()).collect::<Vec<_>>().join(", ")));
    };
    let keys: HashSet<String> = m.sessions.iter().map(ref_key).collect();
    let mut own: Vec<Session> = run_scan().sessions.into_iter().filter(|s| keys.contains(&session_key(s))).collect();
    own.sort_by(|a, b| b.modified_at.as_deref().unwrap_or("").cmp(a.modified_at.as_deref().unwrap_or("")));
    let Some(latest) = own.first() else {
        return Err(anyhow!("None of this member's sessions are on disk any more."));
    };
    let Some(runner) = default_runner(&dir) else {
        return Err(anyhow!("A handoff note needs Claude Code, Codex, Antigravity or Kimi Code installed."));
    };
    let note = write_handoff(
        &HandoffMember::from(m),
        latest,
        &runner,
        &HandoffOpts { language: Some(option(argv, "--lang").unwrap_or("English").to_string()), ..Default::default() },
    )?;
    let file = save_handoff(&dir, &m.id, &note)?;
    println!("# {}\n\n{}\n\nSaved: {}", note.title, note.note, file.display());
    Ok(())
}

fn run_office() -> Result<()> {
    let crew = load_crew(&data_dir())?;
    let mut scanned = run_scan();
    scanned.sessions = main_sessions(&data_dir(), &scanned.sessions);
    let st = office_state(&crew, &scanned.sessions, &scanned.live, None, None, None);
    for m in &st.members {
        let tool = m.activity.tool.map(|t| t.as_str()).unwrap_or("");
        let line = format!("{} {} {} {}", pad_end(&enum_str(m.activity.presence), 8), pad_end(&m.member.id, 40), tool, m.activity.label.as_deref().unwrap_or(""));
        println!("{}", line.trim_end());
    }
    for v in &st.visitors {
        println!("visitor  {} {} {}", pad_end(&v.key, 40), enum_str(v.activity.presence), v.activity.label.as_deref().unwrap_or(""));
    }
    println!("Not placed yet: {}", st.pending_count);
    Ok(())
}

fn run(command: &str, argv: &[String]) -> Result<()> {
    let flags: HashSet<&str> = argv.iter().map(String::as_str).collect();
    match command {
        "scan" => {
            let result = run_scan();
            if flags.contains("--json") {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                print_scan(&result, flags.contains("--all"), flags.contains("--files"));
            }
        }
        "staff" => run_staff(argv)?,
        "crew" => print_crew(&load_crew(&data_dir())?, &[]),
        "archive" => {
            let dir = data_dir();
            let r = archive(&main_sessions(&dir, &run_scan().sessions), &load_crew(&dir)?, &dir, &ArchiveOptions::default())?;
            println!("Archived {} conversations ({} unchanged, {} in the archive): {}", r.written, r.unchanged, r.total, r.dir.display());
        }
        "office" => run_office()?,
        "handoff" => run_handoff(argv)?,
        _ => println!("{HELP}"),
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("help").to_string();
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };
    if let Err(e) = run(&command, rest) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
