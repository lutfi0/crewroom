//! Work the crew's manager hands to someone on the crew. The manager only asks: a job waits until the
//! person starts it in Crewroom, and then runs as an ordinary conversation in a terminal on the desk,
//! where the worker's own AI tool asks the person before anything risky, as it always does. Nothing
//! here starts a program; the app does that, on the person's click.
//!
//! Every change of a job is one line in `jobs.jsonl` holding the whole job, so the AI tools' Crewroom
//! connection and the app can both write without rewriting each other's lines. The last line of a job wins.
use crate::staff::crew::now_iso;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// How many jobs one manager can have waiting or at work at once.
pub const MAX_OPEN: usize = 3;
/// The longest task a job can carry, in characters.
pub const MAX_TASK: usize = 4000;
/// The shortest task that says anything.
pub const MIN_TASK: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    /// Waiting for the person to start it.
    Asked,
    /// Its conversation was started on the desk.
    Running,
    /// Its terminal was closed: the conversation holds the outcome.
    Ended,
    /// The person declined it.
    Refused,
    /// The manager took it back before it started.
    Withdrawn,
    /// The manager asked for it to stop; the app closes its terminal.
    Stopping,
    Stopped,
    /// It could not be started.
    Failed,
    /// Whoever did it says it is finished, or its turn ended.
    Done,
    /// Whoever does it says it cannot go on without the person.
    Stuck,
}

impl JobState {
    /// Waiting or at work: it counts against the manager's open jobs.
    pub fn is_open(self) -> bool {
        matches!(self, JobState::Asked | JobState::Running | JobState::Stopping)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    /// When the manager asked.
    pub at: String,
    /// The manager: a crew member's id.
    pub from: String,
    /// Who is to do it: a crew member's id.
    pub to: String,
    /// What to do, in the manager's words.
    pub task: String,
    /// The folder to work in, when the manager named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// One short line for the person: why this is needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// A conversation of the worker's to carry on, instead of starting a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What the worker said came of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// The manager has been told how it went.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
    pub state: JobState,
    /// The conversation doing it (`tool:id`), once started. A new conversation's key is a placeholder
    /// (`new:…`) until the tool has written it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// When this line was written.
    pub updated: String,
    /// Why it failed or stopped, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

pub fn jobs_file(data_dir: &Path) -> PathBuf {
    data_dir.join("jobs.jsonl")
}

/// The file a job's task is written to, for the worker to read.
pub fn task_file(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("jobs").join(format!("{id}.md"))
}

/// The log is compacted to the newest line of each job once it grows past this.
const MAX_LOG_BYTES: u64 = 512 * 1024;
/// Jobs kept when compacting, newest first.
const KEEP_JOBS: usize = 300;

/// A new job id: safe to pass to a terminal and to use as a file name.
pub fn new_id() -> String {
    format!("j{:x}{:x}", chrono::Utc::now().timestamp_millis(), std::process::id())
}

/// Every job, in the order they were first asked, each as its last line says.
pub fn all_jobs(data_dir: &Path) -> Vec<Job> {
    let Ok(text) = fs::read_to_string(jobs_file(data_dir)) else { return vec![] };
    let mut out: Vec<Job> = vec![];
    for j in text.lines().filter_map(|l| serde_json::from_str::<Job>(l).ok()) {
        match out.iter_mut().find(|x| x.id == j.id) {
            Some(x) => *x = j,
            None => out.push(j),
        }
    }
    out
}

pub fn get(data_dir: &Path, id: &str) -> Option<Job> {
    all_jobs(data_dir).into_iter().find(|j| j.id == id)
}

/// The jobs a manager handed out that are still waiting or at work.
pub fn open_count(data_dir: &Path, manager: &str) -> usize {
    all_jobs(data_dir).iter().filter(|j| j.from == manager && j.state.is_open()).count()
}

/// Writes one job down as it is now.
pub fn write(data_dir: &Path, j: &Job) -> Result<()> {
    fs::create_dir_all(data_dir)?;
    let file = jobs_file(data_dir);
    if fs::metadata(&file).map(|m| m.len() > MAX_LOG_BYTES).unwrap_or(false) {
        let mut all = all_jobs(data_dir);
        let from = all.len().saturating_sub(KEEP_JOBS);
        let kept: String = all.drain(from..).filter_map(|x| serde_json::to_string(&x).ok()).map(|l| l + "\n").collect();
        let tmp = data_dir.join("jobs.jsonl.tmp");
        fs::write(&tmp, kept)?;
        fs::rename(&tmp, &file)?;
    }
    let mut f = fs::OpenOptions::new().create(true).append(true).open(&file)?;
    writeln!(f, "{}", serde_json::to_string(j)?)?;
    Ok(())
}

/// Moves a job on, when it is in one of the states `from` allows. Returns the job as written.
pub fn advance(data_dir: &Path, id: &str, from: &[JobState], to: JobState, key: Option<&str>, note: Option<&str>) -> Result<Job> {
    let mut j = get(data_dir, id).ok_or_else(|| anyhow!("unknown-job"))?;
    if !from.contains(&j.state) {
        return Err(anyhow!("job-is-{}", serde_json::to_value(j.state)?.as_str().unwrap_or("")));
    }
    j.state = to;
    if let Some(k) = key {
        j.key = Some(k.to_string());
    }
    j.note = note.map(str::to_string).or(j.note);
    j.updated = now_iso();
    write(data_dir, &j)?;
    Ok(j)
}

/// A new conversation got its real key: the jobs that pointed at its placeholder follow it.
pub fn rekey(data_dir: &Path, from: &str, to: &str) -> Result<()> {
    for mut j in all_jobs(data_dir).into_iter().filter(|j| j.key.as_deref() == Some(from)) {
        j.key = Some(to.to_string());
        j.updated = now_iso();
        write(data_dir, &j)?;
    }
    Ok(())
}

/// Writes the task where the worker reads it: who asked, for whom, and what.
pub fn write_task_file(data_dir: &Path, j: &Job, manager: &str, worker: &str) -> Result<PathBuf> {
    let file = task_file(data_dir, &j.id);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut text = format!("# Task from {manager}\n\nFor: {worker}\nAsked: {}\n", j.at);
    if let Some(f) = &j.folder {
        text.push_str(&format!("Folder: {f}\n"));
    }
    if let Some(w) = &j.why {
        text.push_str(&format!("Why: {w}\n"));
    }
    text.push_str(&format!("\n## The task\n\n{}\n\n## When you are done\n\nEnd with a short summary: what you did, what you changed, and anything left open. Then tell {manager} with the crew_report tool (job {}); call it too when you cannot go on without the person.\n", j.task.trim(), j.id));
    fs::write(&file, text)?;
    Ok(file)
}

/// The first message a worker's conversation starts with. It only points at the task file, so the
/// task itself never passes through a command line.
pub fn job_prompt(manager: &str, task_file: &str) -> String {
    let who = if crate::launch::is_safe_text(manager) && !manager.trim().is_empty() { format!("Your manager {}", manager.trim()) } else { "Your manager".to_string() };
    format!("{who} gave you a task. Read it in {task_file} and do it. When you are done, end with a short summary of what you did and what is left.")
}

/// What is typed into a conversation the job carries on, so the person finds there what was asked.
pub fn session_prompt(manager: &str, j: &Job) -> String {
    format!(
        "{manager} (your manager) passes this on from the person:\n\n{}\n\nWhen you are done, or cannot go on without the person, tell {manager} with the crew_report tool (job {}).",
        j.task.trim(),
        j.id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, from: &str, state: JobState) -> Job {
        Job { id: id.into(), at: "t".into(), from: from.into(), to: "kerem".into(), task: "Fix the failing test".into(), folder: None, why: None, session: None, report: None, told: false, state, key: None, updated: "t".into(), note: None }
    }

    #[test]
    fn the_last_line_of_a_job_wins_and_bad_lines_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(all_jobs(tmp.path()).is_empty());
        write(tmp.path(), &job("a", "ada", JobState::Asked)).unwrap();
        write(tmp.path(), &job("b", "ada", JobState::Asked)).unwrap();
        fs::OpenOptions::new().append(true).open(jobs_file(tmp.path())).unwrap().write_all(b"not json\n").unwrap();
        advance(tmp.path(), "a", &[JobState::Asked], JobState::Running, Some("new:claude:1"), None).unwrap();
        let all = all_jobs(tmp.path());
        assert_eq!(all.iter().map(|j| (j.id.as_str(), j.state)).collect::<Vec<_>>(), vec![("a", JobState::Running), ("b", JobState::Asked)]);
        assert_eq!(all[0].key.as_deref(), Some("new:claude:1"));
        assert_eq!(open_count(tmp.path(), "ada"), 2);
        assert_eq!(open_count(tmp.path(), "someone"), 0);
    }

    #[test]
    fn a_job_moves_on_only_from_the_states_allowed() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), &job("a", "ada", JobState::Asked)).unwrap();
        advance(tmp.path(), "a", &[JobState::Asked], JobState::Refused, None, None).unwrap();
        let e = advance(tmp.path(), "a", &[JobState::Asked], JobState::Running, Some("k"), None).unwrap_err();
        assert_eq!(e.to_string(), "job-is-refused");
        assert_eq!(advance(tmp.path(), "nope", &[JobState::Asked], JobState::Running, None, None).unwrap_err().to_string(), "unknown-job");
        assert_eq!(open_count(tmp.path(), "ada"), 0);
    }

    #[test]
    fn a_placeholder_key_follows_the_conversation() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), &job("a", "ada", JobState::Asked)).unwrap();
        advance(tmp.path(), "a", &[JobState::Asked], JobState::Running, Some("new:codex:5"), None).unwrap();
        rekey(tmp.path(), "new:codex:5", "codex:abc").unwrap();
        assert_eq!(get(tmp.path(), "a").unwrap().key.as_deref(), Some("codex:abc"));
    }

    #[test]
    fn the_log_is_compacted_to_the_newest_line_of_each_job() {
        let tmp = tempfile::tempdir().unwrap();
        let mut j = job("a", "ada", JobState::Asked);
        j.task = "x".repeat(MAX_TASK);
        while fs::metadata(jobs_file(tmp.path())).map(|m| m.len()).unwrap_or(0) <= MAX_LOG_BYTES {
            write(tmp.path(), &j).unwrap();
        }
        write(tmp.path(), &job("b", "ada", JobState::Asked)).unwrap();
        let lines = fs::read_to_string(jobs_file(tmp.path())).unwrap().lines().count();
        assert_eq!(lines, 2);
        assert_eq!(all_jobs(tmp.path()).len(), 2);
    }

    #[test]
    fn the_task_is_written_to_a_file_and_the_prompt_only_points_at_it() {
        let tmp = tempfile::tempdir().unwrap();
        let mut j = job("j1", "ada", JobState::Asked);
        j.task = "Make the \"save\" button work; then run `npm test`!".into();
        j.folder = Some("D:\\work\\shop".into());
        let file = write_task_file(tmp.path(), &j, "Ada", "Kerem").unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("# Task from Ada") && text.contains("For: Kerem") && text.contains("Folder: D:\\work\\shop") && text.contains("then run `npm test`!"));
        let p = job_prompt("Ada", "C:\\Users\\x\\.crewroom\\jobs\\j1.md");
        assert_eq!(p, "Your manager Ada gave you a task. Read it in C:\\Users\\x\\.crewroom\\jobs\\j1.md and do it. When you are done, end with a short summary of what you did and what is left.");
        assert!(crate::launch::is_safe_text(&p));
        assert!(job_prompt("Ada \"x\"", "f").starts_with("Your manager gave you"));
        assert!(new_id().chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
