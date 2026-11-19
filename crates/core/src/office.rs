//! Who is at their desk: presence of every crew member, worked out from the scan.
use crate::model::{LiveSession, Session, SessionKind, ToolId, Turn};
use crate::staff::crew::{known_sessions, ref_key, session_key, Crew, CrewMember};
use crate::staff::native::{accepts_tool, bound_tool};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// working: the tool is busy on this member's job right now.
/// waiting: the assistant asked the person something (a question, an approval) and is waiting.
/// done: the assistant finished and reported back; nothing is asked, the person may want to look.
/// off: no open session, or the person already dealt with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    Working,
    Waiting,
    Done,
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub presence: Presence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Live session name or session title, for the speech bubble.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
    /// When the assistant last answered; "waiting" and "done" count from here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

impl Activity {
    fn off() -> Self {
        Activity { presence: Presence::Off, tool: None, origin: None, session_id: None, label: None, last_seen: None, since: None }
    }
}

/// Set when the member's latest session stopped because the tool's usage limit was hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberLimit {
    pub tool: ToolId,
    pub session_id: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberView {
    #[serde(flatten)]
    pub member: CrewMember,
    pub activity: Activity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<MemberLimit>,
    /// Helper agents the tool started for this member that are active right now.
    pub helpers: u32,
    /// Whole days since anything of theirs moved, when nobody is working or waiting. None while active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_days: Option<u32>,
    /// What the last week took, from the tools' own history.
    pub usage: MemberUsage,
}

/// The member's last seven days. Tokens come only from tools that record them (Claude Code, Codex).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberUsage {
    pub conversations: u32,
    pub messages: u32,
    /// None when none of this week's conversations is in a tool that records tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// Conversations this week in tools that do not record tokens, so the total is known to be partial.
    pub tokens_unknown: u32,
    pub models: Vec<String>,
}

fn last_touched(s: &Session) -> f64 {
    parse_ms(s.modified_at.as_deref().or(s.ended_at.as_deref()).or(s.started_at.as_deref()).unwrap_or(""))
}

/// Seven-day usage of one member's conversations as of `now_ms`.
pub fn member_usage(own: &[&Session], now_ms: f64) -> MemberUsage {
    let week = 7.0 * 24.0 * 3_600_000.0;
    let mut u = MemberUsage::default();
    let mut models: BTreeMap<String, u32> = BTreeMap::new();
    for s in own.iter().filter(|s| last_touched(s) > 0.0 && now_ms - last_touched(s) < week) {
        u.conversations += 1;
        u.messages += s.user_messages;
        match s.tokens {
            Some(t) => u.tokens = Some(u.tokens.unwrap_or(0) + t),
            None => u.tokens_unknown += 1,
        }
        for (m, n) in &s.models {
            *models.entry(m.clone()).or_insert(0) += n;
        }
    }
    let mut by: Vec<(String, u32)> = models.into_iter().collect();
    by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    u.models = by.into_iter().take(3).map(|(m, _)| m).collect();
    u
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Visitor {
    pub key: String,
    pub activity: Activity,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeState {
    pub members: Vec<MemberView>,
    /// Active sessions that belong to nobody yet. They wait in the lobby until staffing places them.
    pub visitors: Vec<Visitor>,
    /// Sessions with typed messages that the crew has not seen yet.
    pub pending_count: usize,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenceRules {
    /// Without turn records: a history file written this recently means the tool is working.
    pub working_ms: f64,
    /// A finished turn this recent counts as waiting for the person; older ones as off shift.
    pub recent_ms: f64,
    /// A turn still marked running but silent this long is treated as stalled (the tool was closed or crashed).
    pub stale_ms: f64,
    /// An answer nobody reacted to for this long stops asking for attention.
    pub attention_ms: f64,
}

pub const DEFAULT_RULES: PresenceRules = PresenceRules { working_ms: 90_000.0, recent_ms: 15.0 * 60_000.0, stale_ms: 10.0 * 60_000.0, attention_ms: 2.0 * 3_600_000.0 };

impl Default for PresenceRules {
    fn default() -> Self {
        DEFAULT_RULES
    }
}

fn rank(p: Presence) -> u8 {
    match p {
        Presence::Working => 3,
        Presence::Waiting => 2,
        Presence::Done => 1,
        Presence::Off => 0,
    }
}

/// Phrases that ask the person for something, in the languages people here use.
static ASKS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\?|\b(should i|shall i|do you want|would you like|let me know|which (one|option)|can you (confirm|check)|ister misin|ister misiniz|onaylıyor musun|onaylar mısın|hangisi|söyler misin|karar ver)").unwrap()
});
static CODE_BLOCK: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)```.*?```").unwrap());

/// Milliseconds since the epoch of an ISO timestamp, like JavaScript's `Date.parse`: NaN when it is not a date.
pub fn parse_ms(s: &str) -> f64 {
    let s = s.trim();
    if s.is_empty() {
        return f64::NAN;
    }
    if let Ok(d) = chrono::DateTime::parse_from_rfc3339(s) {
        return d.timestamp_millis() as f64;
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M"] {
        if let Ok(d) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return d.and_utc().timestamp_millis() as f64;
        }
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0).map(|x| x.and_utc().timestamp_millis() as f64).unwrap_or(f64::NAN);
    }
    f64::NAN
}

/// `Date.parse(x ?? "")`.
pub(crate) fn parse_opt(s: Option<&str>) -> f64 {
    parse_ms(s.unwrap_or(""))
}

fn iso_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)).unwrap_or_default()
}

/// Whether an answer asks the person something, judged by its last lines.
pub fn asks_person(reply: &str) -> bool {
    let stripped = CODE_BLOCK.replace_all(reply, " ");
    let chars: Vec<char> = stripped.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(400)..].iter().collect();
    ASKS.is_match(&tail)
}

/// Turns a plain "waiting" into "waiting" (asked something), "done" (reported back) or "off" (long ignored).
fn refine(a: Activity, s: Option<&Session>, now: f64, rules: &PresenceRules) -> Activity {
    let Some(s) = s else { return a };
    if a.presence != Presence::Waiting {
        return a;
    }
    let since = s.last_reply_at.clone().or_else(|| s.modified_at.clone()).or_else(|| a.last_seen.clone());
    let age = now - parse_opt(since.as_deref());
    if age.is_finite() && age > rules.attention_ms {
        return Activity { presence: Presence::Off, since, ..a };
    }
    match &s.last_reply {
        None => Activity { since, ..a },
        Some(r) => Activity { presence: if asks_person(r) { Presence::Waiting } else { Presence::Done }, since, ..a },
    }
}

fn from_live(l: &LiveSession) -> Activity {
    Activity {
        presence: if l.status.as_deref() == Some("busy") { Presence::Working } else { Presence::Waiting },
        tool: Some(l.tool),
        origin: l.origin.clone(),
        session_id: Some(l.session_id.clone()),
        label: l.name.clone(),
        last_seen: l.updated_at.clone(),
        since: None,
    }
}

fn from_history(s: &Session, now: f64, rules: &PresenceRules) -> Activity {
    let at = parse_ms(s.modified_at.as_deref().or(s.ended_at.as_deref()).unwrap_or(""));
    let age = if at.is_finite() { now - at } else { f64::INFINITY };
    // The tool's own turn records are the best evidence; file age is the fallback.
    let presence = match s.turn {
        Some(Turn::Running) => {
            if age <= rules.stale_ms {
                Presence::Working
            } else {
                Presence::Off
            }
        }
        Some(Turn::Done) => {
            if age <= rules.recent_ms {
                Presence::Waiting
            } else {
                Presence::Off
            }
        }
        None => {
            if age <= rules.working_ms {
                Presence::Working
            } else if age <= rules.recent_ms {
                Presence::Waiting
            } else {
                Presence::Off
            }
        }
    };
    Activity {
        presence,
        tool: Some(s.tool),
        origin: s.origin.clone(),
        session_id: Some(s.id.clone()),
        label: s.title.clone().or_else(|| s.prompts.first().cloned()),
        last_seen: s.modified_at.clone().or_else(|| s.ended_at.clone()),
        since: None,
    }
}

/// How one conversation stands right now: what its running process says when the tool tells, its
/// history otherwise. `seen` is when the person last dealt with its member ("OK" or "Continue"): an
/// answer from before that no longer asks for attention, the same as in the office.
pub fn session_presence(s: &Session, live: &[LiveSession], now_ms: f64, seen: Option<&str>) -> Presence {
    let rules = PresenceRules::default();
    let running = live.iter().find(|l| l.process_alive && l.tool == s.tool && l.session_id == s.id);
    let a = match running {
        // Claude Code's own busy/idle flag is authoritative; history only fills in when it has none.
        Some(l) if l.status.as_deref().map_or(false, |x| !x.is_empty()) => from_live(l),
        Some(_) => {
            let mut h = from_history(s, now_ms, &rules);
            if h.presence == Presence::Off {
                h.presence = Presence::Waiting;
            }
            h
        }
        // Claude Code reports open sessions itself; without a live process its conversation is closed,
        // whatever its history ends on. The office reads it the same way.
        None if s.tool == ToolId::ClaudeCode => return Presence::Off,
        None => from_history(s, now_ms, &rules),
    };
    let a = refine(a, Some(s), now_ms, &rules);
    if matches!(a.presence, Presence::Waiting | Presence::Done) {
        if let (Some(sn), Some(since)) = (seen.filter(|x| !x.is_empty()), a.since.as_deref().filter(|x| !x.is_empty())) {
            if sn >= since {
                return Presence::Off;
            }
        }
    }
    a.presence
}

fn better(a: Option<&Activity>, b: Activity) -> Activity {
    let Some(a) = a else { return b };
    if rank(b.presence) != rank(a.presence) {
        return if rank(b.presence) > rank(a.presence) { b } else { a.clone() };
    }
    if b.last_seen.as_deref().unwrap_or("") > a.last_seen.as_deref().unwrap_or("") {
        b
    } else {
        a.clone()
    }
}

/// An insertion-ordered map (JavaScript `Map` semantics for `set` on an existing key).
struct OrderedMap<V> {
    keys: Vec<String>,
    map: HashMap<String, V>,
}

impl<V> OrderedMap<V> {
    fn new() -> Self {
        OrderedMap { keys: vec![], map: HashMap::new() }
    }
    fn get(&self, k: &str) -> Option<&V> {
        self.map.get(k)
    }
    fn set(&mut self, k: String, v: V) {
        if !self.map.contains_key(&k) {
            self.keys.push(k.clone());
        }
        self.map.insert(k, v);
    }
}

fn recency(s: &Session) -> &str {
    s.modified_at.as_deref().or(s.ended_at.as_deref()).unwrap_or("")
}

fn newest(list: Vec<&Session>) -> Option<&Session> {
    let mut v = list;
    v.sort_by(|a, b| recency(b).cmp(recency(a)));
    v.into_iter().next()
}

/// Works out who is at their desk from the scan. Pure, so the office view can be tested without a
/// disk. `seen` holds, per member, when the person last dealt with them ("OK" or "Continue"); an
/// answer older than that no longer asks for attention. `now` is in ms since the epoch.
pub fn office_state(
    crew: &Crew,
    sessions: &[Session],
    live: &[LiveSession],
    now: Option<i64>,
    rules: Option<&PresenceRules>,
    seen: Option<&HashMap<String, String>>,
) -> OfficeState {
    let now_ms = now.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    let nowf = now_ms as f64;
    let rules = rules.copied().unwrap_or(DEFAULT_RULES);
    let empty = HashMap::new();
    let seen = seen.unwrap_or(&empty);

    let mut owner: HashMap<String, String> = HashMap::new();
    for m in &crew.members {
        for s in &m.sessions {
            owner.insert(ref_key(s), m.id.clone());
        }
    }
    let placed = known_sessions(crew, Some(sessions));

    let by_key: HashMap<String, &Session> = sessions.iter().map(|s| (session_key(s), s)).collect();
    let mut activity: OrderedMap<Activity> = OrderedMap::new();
    let mut visitors: OrderedMap<Activity> = OrderedMap::new();

    // A conversation the person deleted from the crew is not shown anywhere, not even while it runs.
    let hidden = crate::staff::crew::hidden_sessions(crew);
    let mut note = |key: &str, a: Activity| {
        if a.presence == Presence::Off || hidden.contains(key) {
            return;
        }
        if let Some(member) = owner.get(key) {
            let b = better(activity.get(member), a);
            activity.set(member.clone(), b);
        } else {
            // Anything active that nobody owns waits in the lobby, even if it was left out before.
            let b = better(visitors.get(key), a);
            visitors.set(key.to_string(), b);
        }
    };

    let mut live_keys: HashSet<String> = HashSet::new();
    for l in live {
        if !l.process_alive {
            continue;
        }
        let key = format!("{}:{}", l.tool.as_str(), l.session_id);
        live_keys.insert(key.clone());
        let s = by_key.get(&key).copied();
        // Claude Code's own busy/idle flag is authoritative; history only fills in when it has none.
        let mut raw = if l.status.as_deref().map_or(false, |x| !x.is_empty()) {
            from_live(l)
        } else if let Some(s) = s {
            let mut h = from_history(s, nowf, &rules);
            if h.presence == Presence::Off {
                h.presence = Presence::Waiting;
            }
            h
        } else {
            from_live(l)
        };
        // The conversation's title reads better than the tool's short session name (e.g. "harbor-game-1e").
        raw.label = s.and_then(|x| x.title.clone()).or(raw.label).or_else(|| s.and_then(|x| x.prompts.first().cloned()));
        note(&key, refine(raw, s, nowf, &rules));
    }
    for s in sessions {
        if s.kind != SessionKind::Main {
            continue;
        }
        let key = session_key(s);
        if live_keys.contains(&key) {
            continue;
        }
        // Claude Code reports open sessions itself; without a live file its session is closed.
        if s.tool == ToolId::ClaudeCode {
            continue;
        }
        let a = refine(from_history(s, nowf, &rules), Some(s), nowf, &rules);
        if !owner.contains_key(&key) && s.user_messages == 0 {
            continue;
        }
        // A stranger's chat that is not open any more (no live process) leaves the lobby once it stops working.
        if !owner.contains_key(&key) && a.presence != Presence::Working {
            continue;
        }
        note(&key, a);
    }

    let pending_count = sessions.iter().filter(|s| s.kind == SessionKind::Main && s.user_messages > 0 && !placed.contains(&session_key(s))).count();

    let members = crew
        .members
        .iter()
        .map(|m| {
            let own: Vec<&Session> = m.sessions.iter().filter_map(|r| by_key.get(&ref_key(r)).copied()).collect();
            let ids: HashSet<&str> = own.iter().map(|s| s.id.as_str()).collect();
            let latest = newest(own.clone());
            // An agent is held up only by its own AI's limit; an old chat in another AI does not stop it.
            let working = if bound_tool(m).is_some() { newest(own.iter().copied().filter(|s| accepts_tool(m, s.tool)).collect()) } else { latest };
            let lim = working.and_then(|w| w.limit.as_ref());
            let fresh = lim.map_or(false, |l| {
                let age = nowf - parse_ms(&l.at);
                let no_reset = l.resets_at.as_deref().map_or(true, str::is_empty);
                age < 12.0 * 3_600_000.0 && (no_reset || parse_ms(l.resets_at.as_deref().unwrap_or("")) > nowf)
            });
            let helpers = sessions
                .iter()
                .filter(|s| {
                    s.kind == SessionKind::Subagent
                        && s.parent_id.as_deref().map_or(false, |p| !p.is_empty() && ids.contains(p))
                        && nowf - parse_ms(s.modified_at.as_deref().or(s.ended_at.as_deref()).unwrap_or("")) < 120_000.0
                })
                .count() as u32;
            let mut act = activity.get(&m.id).cloned().unwrap_or_else(Activity::off);
            // The person already dealt with this answer.
            if matches!(act.presence, Presence::Waiting | Presence::Done) {
                let since = act.since.clone().filter(|x| !x.is_empty());
                if let (Some(sn), Some(since)) = (seen.get(&m.id).filter(|x| !x.is_empty()), since) {
                    if sn.as_str() >= since.as_str() {
                        act = Activity { presence: Presence::Off, ..act };
                    }
                }
            }
            let limit = match (fresh, working, lim) {
                (true, Some(w), Some(l)) => Some(MemberLimit { tool: w.tool, session_id: w.id.clone(), at: l.at.clone(), resets_at: l.resets_at.clone(), text: l.text.clone() }),
                _ => None,
            };
            let idle_days = if matches!(act.presence, Presence::Off) {
                let last = own.iter().map(|s| last_touched(s)).fold(0.0, f64::max);
                (last > 0.0).then(|| ((nowf - last).max(0.0) / 86_400_000.0) as u32)
            } else {
                None
            };
            let usage = member_usage(&own, nowf);
            MemberView { member: m.clone(), activity: act, limit, helpers, idle_days, usage }
        })
        .collect();

    let visitors = visitors.keys.iter().map(|k| Visitor { key: k.clone(), activity: visitors.map[k].clone() }).collect();
    OfficeState { members, visitors, pending_count, updated_at: iso_ms(now_ms) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Limit, ToolId};
    use crate::readers::common::empty_session;
    use crate::staff::crew::{empty_crew, session_ref};
    use crate::testutil::{agent, member};
    use std::path::Path;

    const NOW: f64 = 1_794_139_200_000.0; // 2026-11-08T12:00:00Z

    fn now() -> i64 {
        parse_ms("2026-11-08T12:00:00Z") as i64
    }
    fn ago(ms: i64) -> String {
        iso_ms(now() - ms)
    }
    fn session(id: &str, tool: ToolId, modified: String) -> Session {
        let mut s = empty_session(id, tool, Path::new(&format!("/x/{id}")));
        s.user_messages = 2;
        s.modified_at = Some(modified);
        s
    }
    fn live(session_id: &str, status: &str, alive: bool) -> LiveSession {
        LiveSession {
            tool: ToolId::ClaudeCode,
            session_id: session_id.into(),
            pid: 1,
            process_alive: alive,
            status: Some(status.into()),
            origin: None,
            name: None,
            cwd: None,
            updated_at: None,
            tool_version: None,
        }
    }
    fn presences(st: &OfficeState) -> Vec<(String, Presence)> {
        st.members.iter().map(|m| (m.member.id.clone(), m.activity.presence)).collect()
    }
    fn p(id: &str, x: Presence) -> (String, Presence) {
        (id.to_string(), x)
    }

    #[test]
    fn one_conversation_stops_asking_once_the_person_dealt_with_it() {
        let mut s = session("a", ToolId::Codex, ago(60_000));
        s.turn = Some(Turn::Done);
        s.last_reply = Some("Which one do you want?".into());
        s.last_reply_at = Some(ago(60_000));
        let nowf = now() as f64;
        assert_eq!(session_presence(&s, &[], nowf, None), Presence::Waiting);
        assert_eq!(session_presence(&s, &[], nowf, Some(&ago(120_000))), Presence::Waiting);
        assert_eq!(session_presence(&s, &[], nowf, Some(&ago(10_000))), Presence::Off);
    }

    #[test]
    fn a_deleted_conversation_does_not_stand_in_the_lobby_while_it_runs() {
        let s = session("gone", ToolId::Codex, ago(10_000));
        let mut crew = empty_crew(None);
        crew.unplaced.push(crate::staff::crew::Unplaced { session: session_ref(&s), reason: "x".into(), hidden: Some(true), extra: Default::default() });
        let st = office_state(&crew, &[s], &[], Some(now()), None, None);
        assert!(st.visitors.is_empty());
    }

    #[test]
    fn a_closed_claude_code_conversation_is_not_at_work_whatever_its_history_says() {
        let nowf = now() as f64;
        for turn in [Turn::Running, Turn::Done] {
            let mut s = session("c", ToolId::ClaudeCode, ago(20_000));
            s.turn = Some(turn);
            s.last_reply = Some("Which one do you want?".into());
            s.last_reply_at = Some(ago(20_000));
            assert_eq!(session_presence(&s, &[], nowf, None), Presence::Off);
        }
    }

    #[test]
    fn idle_days_count_only_when_nobody_is_at_work_and_usage_covers_the_last_week() {
        let day = 86_400_000;
        let mut recent = session("r1", ToolId::Codex, ago(2 * day + 3_600_000));
        recent.tokens = Some(1_000);
        recent.models.insert("gpt-x".into(), 4);
        let mut other = session("r2", ToolId::ClaudeCode, ago(5 * day));
        other.user_messages = 3;
        other.tokens = Some(500);
        let old = session("r3", ToolId::Cursor, ago(20 * day));
        let busy = session("w1", ToolId::Codex, ago(10_000));
        let mut crew = empty_crew(None);
        crew.members.push(member("idle", &[recent.clone(), other.clone(), old.clone()]));
        crew.members.push(member("busy", &[busy.clone()]));
        let st = office_state(&crew, &[recent, other, old, busy], &[], Some(now()), None, None);
        let idle = &st.members[0];
        assert_eq!(idle.activity.presence, Presence::Off);
        assert_eq!(idle.idle_days, Some(2));
        assert_eq!(idle.usage.conversations, 2);
        assert_eq!(idle.usage.messages, 5);
        assert_eq!(idle.usage.tokens, Some(1_500));
        assert_eq!(idle.usage.tokens_unknown, 0);
        assert_eq!(idle.usage.models, vec!["gpt-x".to_string()]);
        let busy = &st.members[1];
        assert_ne!(busy.activity.presence, Presence::Off);
        assert_eq!(busy.idle_days, None);
        assert_eq!(busy.usage.tokens, None);
        assert_eq!(busy.usage.tokens_unknown, 1);
    }

    #[test]
    fn parses_like_date_parse() {
        assert_eq!(parse_ms("2026-11-08T12:00:00Z"), NOW);
        assert!(parse_ms("").is_nan());
        assert!(parse_ms("nope").is_nan());
    }

    #[test]
    fn maps_live_and_recent_sessions_to_presence() {
        let sessions = vec![
            session("c1", ToolId::ClaudeCode, ago(3_600_000)),
            session("c2", ToolId::ClaudeCode, ago(60_000)),
            session("x1", ToolId::Codex, ago(30_000)),
            session("x2", ToolId::Codex, ago(5 * 60_000)),
            session("new1", ToolId::Codex, ago(10_000)),
            session("old", ToolId::Codex, ago(86_400_000)),
        ];
        let mut crew = empty_crew(None);
        crew.members = vec![
            member("busy", &sessions[0..1]),
            member("idle", &sessions[1..2]),
            member("codexWorking", &sessions[2..3]),
            member("codexRecent", &sessions[3..4]),
            member("offShift", &sessions[5..6]),
        ];
        let lv = vec![live("c1", "busy", true), live("c2", "idle", true), live("gone", "busy", false)];
        let st = office_state(&crew, &sessions, &lv, Some(now()), None, None);
        assert_eq!(
            presences(&st),
            vec![p("busy", Presence::Working), p("idle", Presence::Waiting), p("codexWorking", Presence::Working), p("codexRecent", Presence::Waiting), p("offShift", Presence::Off)]
        );
        assert_eq!(st.visitors.iter().map(|v| v.key.as_str()).collect::<Vec<_>>(), vec!["codex:new1"]);
        assert_eq!(st.pending_count, 1);
    }

    #[test]
    fn a_strangers_chat_that_stopped_working_leaves_the_lobby() {
        let sessions = vec![session("busy", ToolId::Codex, ago(10_000)), session("finished", ToolId::Codex, ago(4 * 60_000))];
        let crew = empty_crew(None);
        let st = office_state(&crew, &sessions, &[], Some(now()), None, None);
        assert_eq!(st.visitors.iter().map(|v| v.key.as_str()).collect::<Vec<_>>(), vec!["codex:busy"]);
        // It still waits to be sorted, it just is not standing in the lobby.
        assert_eq!(st.pending_count, 2);
    }

    #[test]
    fn idle_live_session_is_waiting_and_closed_claude_session_is_off() {
        let s = vec![session("c3", ToolId::ClaudeCode, ago(10 * 60_000)), session("c4", ToolId::ClaudeCode, ago(5 * 60_000))];
        let mut crew = empty_crew(None);
        crew.members = vec![member("idle", &s[0..1]), member("closed", &s[1..2])];
        let st = office_state(&crew, &s, &[live("c3", "idle", true)], Some(now()), None, None);
        assert_eq!(presences(&st), vec![p("idle", Presence::Waiting), p("closed", Presence::Off)]);
    }

    #[test]
    fn trusts_turn_records_over_file_age() {
        let mk = |id: &str, turn: Turn, age: i64| {
            let mut s = session(id, ToolId::Codex, ago(age));
            s.turn = Some(turn);
            s
        };
        let list = vec![mk("thinking", Turn::Running, 5 * 60_000), mk("stalled", Turn::Running, 30 * 60_000), mk("answered", Turn::Done, 20_000), mk("old", Turn::Done, 60 * 60_000)];
        let mut crew = empty_crew(None);
        crew.members = list.iter().map(|s| member(&s.id, std::slice::from_ref(s))).collect();
        let st = office_state(&crew, &list, &[], Some(now()), None, None);
        assert_eq!(presences(&st), vec![p("thinking", Presence::Working), p("stalled", Presence::Off), p("answered", Presence::Waiting), p("old", Presence::Off)]);
    }

    #[test]
    fn tells_a_question_from_a_report_honours_ok_and_fades() {
        assert!(!asks_person("Done. Tests pass and the build is green."));
        assert!(asks_person("Done. Should I also update the README"));
        assert!(asks_person("Bitti. Testleri de ekleyeyim mi?"));
        assert!(!asks_person("Tamamlandı, hepsi geçti."));

        let mk = |id: &str, reply: &str, age: i64| {
            let mut s = session(id, ToolId::Codex, ago(age));
            s.turn = Some(Turn::Done);
            s.last_reply = Some(reply.into());
            s.last_reply_at = Some(ago(age));
            s
        };
        let list = vec![mk("asks", "Hangisini istersin?", 60_000), mk("reports", "Bitti, hepsi geçti.", 60_000), mk("seen", "Bitti.", 60_000)];
        let mut crew = empty_crew(None);
        crew.members = list.iter().map(|s| member(&s.id, std::slice::from_ref(s))).collect();
        let seen = HashMap::from([("seen".to_string(), ago(10_000))]);
        let st = office_state(&crew, &list, &[], Some(now()), None, Some(&seen));
        assert_eq!(presences(&st), vec![p("asks", Presence::Waiting), p("reports", Presence::Done), p("seen", Presence::Off)]);

        let mut idle = session("c9", ToolId::ClaudeCode, ago(3 * 3_600_000));
        idle.last_reply = Some("Ne yapayım?".into());
        idle.last_reply_at = Some(ago(3 * 3_600_000));
        let mut late = member("late", std::slice::from_ref(&idle));
        late.sessions = vec![session_ref(&idle)];
        crew.members = vec![late];
        let st2 = office_state(&crew, std::slice::from_ref(&idle), &[live("c9", "idle", true)], Some(now()), None, None);
        assert_eq!(st2.members[0].activity.presence, Presence::Off);
    }

    #[test]
    fn holds_an_agent_up_only_for_its_own_ais_limit() {
        let now_ms = parse_ms("2026-11-10T12:00:00Z") as i64;
        let own = session("own", ToolId::ClaudeCode, "2026-11-10T09:00:00Z".into());
        let mut old = session("old", ToolId::Codex, "2026-11-10T11:00:00Z".into());
        old.limit = Some(Limit { at: "2026-11-10T11:00:00Z".into(), resets_at: None, text: None });
        let mut crew = empty_crew(None);
        let both = [own.clone(), old.clone()];
        crew.members = vec![agent("mindy", Some("claude"), &both), member("free", std::slice::from_ref(&old))];
        let st = office_state(&crew, &both, &[], Some(now_ms), None, None);
        assert!(st.members.iter().find(|m| m.member.id == "mindy").unwrap().limit.is_none());
        assert_eq!(st.members.iter().find(|m| m.member.id == "free").unwrap().limit.as_ref().unwrap().tool, ToolId::Codex);
    }

    #[test]
    fn serializes_member_views_with_flattened_member_and_camel_case() {
        let s = session("a", ToolId::Codex, ago(1000));
        let mut crew = empty_crew(None);
        crew.members = vec![member("m", std::slice::from_ref(&s))];
        let st = office_state(&crew, &[s], &[], Some(now()), None, None);
        let v = serde_json::to_value(&st).unwrap();
        assert_eq!(v["members"][0]["id"], "m");
        assert_eq!(v["members"][0]["activity"]["presence"], "working");
        assert_eq!(v["members"][0]["activity"]["sessionId"], "a");
        assert!(v["members"][0].get("limit").is_none());
        assert_eq!(v["pendingCount"], 0);
        assert_eq!(v["updatedAt"], "2026-11-08T12:00:00.000Z");
    }
}
