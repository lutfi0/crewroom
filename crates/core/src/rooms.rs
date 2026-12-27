//! Rooms: crew members who share their work. An open room's work, like the common area's, can be read by
//! everyone; a look into another room is written down so the person sees who went where and what they read.
//! A locked room is closed: nobody outside it can look in or ask anyone in it.
use crate::redact::{redact, RedactOpts};
use crate::staff::crew::{now_iso, Crew, CrewMember};
use crate::staff::staffing::slug;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub created_at: String,
    /// Private to the people in it: nothing is read and nobody is asked from outside.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The room a member works in, when it still exists. None is the common area.
pub fn room_of<'a>(crew: &'a Crew, m: &CrewMember) -> Option<&'a Room> {
    // The crew's manager sits in a corner of the common area, never in a room.
    if m.is_lead() {
        return None;
    }
    let id = m.room_id()?;
    crew.rooms.iter().find(|r| r.id == id)
}

/// Everyone working in a room.
pub fn mates<'a>(crew: &'a Crew, room_id: &str) -> Vec<&'a CrewMember> {
    crew.members.iter().filter(|m| room_of(crew, m).map_or(false, |r| r.id == room_id)).collect()
}

/// Everyone in the common area.
pub fn common(crew: &Crew) -> Vec<&CrewMember> {
    crew.members.iter().filter(|m| room_of(crew, m).is_none()).collect()
}

/// The manager's work goes one way: the manager reaches others, nobody else reaches the manager's work,
/// by searching, reading or asking.
pub fn private_to_lead(who: Option<&CrewMember>, target: &CrewMember) -> bool {
    target.is_lead() && who.map_or(true, |w| w.id != target.id)
}

/// Whether `who` may see `target`'s work: everything but the manager's and another locked room's. `who`
/// is None for a conversation Crewroom could not place.
pub fn can_reach(crew: &Crew, who: Option<&CrewMember>, target: &CrewMember) -> bool {
    if private_to_lead(who, target) {
        return false;
    }
    match room_of(crew, target).filter(|r| r.locked) {
        None => true,
        Some(room) => who.and_then(|w| room_of(crew, w)).map_or(false, |mine| mine.id == room.id),
    }
}

/// Everyone `who` may see the work of: their own room first, then the rest.
pub fn reach<'a>(crew: &'a Crew, who: Option<&CrewMember>) -> Vec<&'a CrewMember> {
    let mine = who.and_then(|w| room_of(crew, w)).map(|r| r.id.as_str());
    let mut out: Vec<&CrewMember> = crew.members.iter().filter(|m| can_reach(crew, who, m)).collect();
    out.sort_by_key(|m| mine.is_none() || room_of(crew, m).map(|r| r.id.as_str()) != mine);
    out
}

/// The rooms closed to `who`: every locked room but their own.
pub fn closed_rooms<'a>(crew: &'a Crew, who: Option<&CrewMember>) -> Vec<&'a Room> {
    let mine = who.and_then(|w| room_of(crew, w)).map(|r| r.id.as_str());
    crew.rooms.iter().filter(|r| r.locked && Some(r.id.as_str()) != mine).collect()
}

fn clean_name(name: &str) -> Result<String> {
    let n: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
    if n.is_empty() {
        return Err(anyhow!("A room needs a name."));
    }
    Ok(n)
}

/// Opens a new, empty room. Returns the crew and the room's id.
pub fn add_room(crew: &Crew, name: &str, now: Option<&str>) -> Result<(Crew, String)> {
    add_room_avoiding(crew, name, now, &|_| false)
}

/// Like [`add_room`], never giving an id that is `taken`: a closed room's notes stay behind under its id,
/// and a new room must not pick them up.
pub fn add_room_avoiding(crew: &Crew, name: &str, now: Option<&str>, taken: &dyn Fn(&str) -> bool) -> Result<(Crew, String)> {
    let name = clean_name(name)?;
    let now = now.map(str::to_string).unwrap_or_else(now_iso);
    let base = Some(slug(&name)).filter(|s| !s.is_empty()).unwrap_or_else(|| "room".into());
    let mut id = base.clone();
    let mut i = 2;
    while crew.rooms.iter().any(|r| r.id == id) || taken(&id) {
        id = format!("{base}-{i}");
        i += 1;
    }
    let mut next = crew.clone();
    next.rooms.push(Room { id: id.clone(), name, created_at: now.clone(), locked: false, extra: Map::new() });
    next.updated_at = now;
    Ok((next, id))
}

pub fn rename_room(crew: &Crew, id: &str, name: &str, now: Option<&str>) -> Result<Crew> {
    let name = clean_name(name)?;
    let mut next = crew.clone();
    let room = next.rooms.iter_mut().find(|r| r.id == id).ok_or_else(|| anyhow!("Unknown room."))?;
    room.name = name;
    next.updated_at = now.map(str::to_string).unwrap_or_else(now_iso);
    Ok(next)
}

/// Locks a room, so nobody outside it can look in or ask anyone in it, or opens it again.
pub fn lock_room(crew: &Crew, id: &str, locked: bool, now: Option<&str>) -> Result<Crew> {
    let mut next = crew.clone();
    let room = next.rooms.iter_mut().find(|r| r.id == id).ok_or_else(|| anyhow!("Unknown room."))?;
    room.locked = locked;
    next.updated_at = now.map(str::to_string).unwrap_or_else(now_iso);
    Ok(next)
}

/// The locked room `target` works in, when `who` is not in it too: then nothing of `target`'s is reachable.
pub fn locked_out<'a>(crew: &'a Crew, who: Option<&CrewMember>, target: &CrewMember) -> Option<&'a Room> {
    room_of(crew, target).filter(|r| r.locked && !can_reach(crew, who, target))
}

/// Closes a room. Its members go back to the common area; the room's notes file is left where it is.
pub fn remove_room(crew: &Crew, id: &str, now: Option<&str>) -> Result<Crew> {
    if !crew.rooms.iter().any(|r| r.id == id) {
        return Err(anyhow!("Unknown room."));
    }
    let mut next = crew.clone();
    next.rooms.retain(|r| r.id != id);
    for m in next.members.iter_mut().filter(|m| m.room_id() == Some(id)) {
        m.set_room(None);
    }
    next.updated_at = now.map(str::to_string).unwrap_or_else(now_iso);
    Ok(next)
}

/// Seats a member in a room, or in the common area (`room` None). A member has one seat.
pub fn seat_member(crew: &Crew, member_id: &str, room: Option<&str>, now: Option<&str>) -> Result<Crew> {
    if let Some(r) = room {
        if !crew.rooms.iter().any(|x| x.id == r) {
            return Err(anyhow!("Unknown room."));
        }
    }
    let now = now.map(str::to_string).unwrap_or_else(now_iso);
    let mut next = crew.clone();
    let m = next.members.iter_mut().find(|m| m.id == member_id).ok_or_else(|| anyhow!("Unknown crew member."))?;
    if m.is_lead() && room.is_some() {
        return Err(anyhow!("lead-private"));
    }
    m.set_room(room);
    m.updated_at = now.clone();
    next.updated_at = now;
    Ok(next)
}

/// One trip, as it happened. Either a look into another room (who went, where, what they looked for and
/// what they read), or a question put to a colleague at their desk (`to`, `ask`), which is written down
/// twice under one `id`: when the visitor arrives, and when the colleague has answered or could not.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Visit {
    pub at: String,
    /// Ties the two lines of one question together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The visiting member; None when the conversation belongs to nobody Crewroom knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The visitor's own room; None when they came from the common area.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_room: Option<String>,
    /// The visitor's office, by name, when the look came from another office.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_office: Option<String>,
    /// Set with `from_office`: that office's people are unknown in this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_name: Option<String>,
    /// The room that was visited; empty when a colleague in the common area was asked.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub room: String,
    /// The member who was asked a question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The question, in the visitor's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    /// How the colleague's answer begins; set on the second line of a question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// Why there was no answer; set on the second line of a question that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// The visitor's conversation (`tool:id`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What was searched for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// The conversation that was read in full (`tool:id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<String>,
    /// Conversations whose passages the search handed over (`tool:id`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found: Vec<String>,
    /// Whether the room's notes were handed over.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notes: bool,
    /// Why the visitor went, in its own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

pub fn visits_file(data_dir: &Path) -> PathBuf {
    data_dir.join("visits.jsonl")
}

/// The log is trimmed to its newest lines once it grows past this.
const MAX_LOG_BYTES: u64 = 512 * 1024;
const KEEP_LINES: usize = 1000;

/// Shortens and redacts words an AI wrote before they are kept.
pub fn tidy(text: &str) -> Option<String> {
    let t = redact(text.trim(), RedactOpts { home: None, max_length: Some(200), keep_lines: false });
    Some(t).filter(|t| !t.is_empty())
}

/// Writes one visit down. A visit that cannot be written down must not happen, so the caller stops on an error.
pub fn log_visit(data_dir: &Path, v: &Visit) -> Result<()> {
    fs::create_dir_all(data_dir)?;
    let file = visits_file(data_dir);
    if fs::metadata(&file).map(|m| m.len() > MAX_LOG_BYTES).unwrap_or(false) {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let kept = lines[lines.len().saturating_sub(KEEP_LINES)..].join("\n") + "\n";
        let tmp = data_dir.join("visits.jsonl.tmp");
        fs::write(&tmp, kept)?;
        fs::rename(&tmp, &file)?;
    }
    let mut f = fs::OpenOptions::new().create(true).append(true).open(&file)?;
    writeln!(f, "{}", serde_json::to_string(v)?)?;
    Ok(())
}

/// The newest visits, oldest first, at most `limit`. Lines that cannot be read are skipped.
pub fn recent_visits(data_dir: &Path, limit: usize) -> Vec<Visit> {
    let Ok(text) = fs::read_to_string(visits_file(data_dir)) else { return vec![] };
    let all: Vec<Visit> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let from = all.len().saturating_sub(limit);
    all.into_iter().skip(from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staff::crew::empty_crew;
    use crate::testutil::member;

    fn crew() -> Crew {
        let mut c = empty_crew(Some("t"));
        c.members = vec![member("printer", &[]), member("blender", &[]), member("admin", &[]), member("writer", &[])];
        let (c, three_d) = add_room(&c, "3D Atölye", Some("t")).unwrap();
        let (c, video) = add_room(&c, "Video", Some("t")).unwrap();
        assert_eq!((three_d.as_str(), video.as_str()), ("3d-atolye", "video"));
        let c = seat_member(&c, "printer", Some("3d-atolye"), Some("t")).unwrap();
        let c = seat_member(&c, "blender", Some("3d-atolye"), Some("t")).unwrap();
        seat_member(&c, "writer", Some("video"), Some("t")).unwrap()
    }
    fn by<'a>(c: &'a Crew, id: &str) -> &'a CrewMember {
        c.members.iter().find(|m| m.id == id).unwrap()
    }
    fn ids(list: Vec<&CrewMember>) -> Vec<&str> {
        list.into_iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn only_a_locked_room_is_closed_to_those_outside_it() {
        let c = crew();
        assert_eq!(ids(mates(&c, "3d-atolye")), vec!["printer", "blender"]);
        assert_eq!(ids(common(&c)), vec!["admin"]);
        // Room mates come first, then everyone else in an open room or the common area.
        assert_eq!(ids(reach(&c, Some(by(&c, "writer")))), vec!["writer", "printer", "blender", "admin"]);
        assert!(can_reach(&c, Some(by(&c, "admin")), by(&c, "printer")));
        assert!(can_reach(&c, None, by(&c, "printer")));
        assert!(closed_rooms(&c, None).is_empty());

        let c = lock_room(&c, "3d-atolye", true, Some("t")).unwrap();
        assert_eq!(ids(reach(&c, Some(by(&c, "writer")))), vec!["writer", "admin"]);
        assert_eq!(ids(reach(&c, Some(by(&c, "blender")))), vec!["printer", "blender", "admin", "writer"]);
        assert!(!can_reach(&c, Some(by(&c, "admin")), by(&c, "printer")));
        assert!(!can_reach(&c, None, by(&c, "printer")));
        assert!(can_reach(&c, Some(by(&c, "blender")), by(&c, "printer")));
        assert_eq!(closed_rooms(&c, Some(by(&c, "writer"))).iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["3d-atolye"]);
        assert!(closed_rooms(&c, Some(by(&c, "blender"))).is_empty());
    }

    #[test]
    fn a_new_room_never_takes_the_id_of_left_over_notes() {
        let c = crew();
        let (_, id) = add_room_avoiding(&c, "Ofis", None, &|id| id == "ofis").unwrap();
        assert_eq!(id, "ofis-2");
    }

    #[test]
    fn rooms_are_named_once_renamed_and_closed_without_losing_anyone() {
        let c = crew();
        let (c, again) = add_room(&c, "video", None).unwrap();
        assert_eq!(again, "video-2");
        assert!(add_room(&c, "   ", None).is_err());
        let c = rename_room(&c, "video", "Kurgu", None).unwrap();
        assert_eq!(room_of(&c, by(&c, "writer")).unwrap().name, "Kurgu");
        assert!(seat_member(&c, "admin", Some("nowhere"), None).is_err());
        let c = remove_room(&c, "3d-atolye", None).unwrap();
        assert_eq!(c.members.len(), 4);
        assert_eq!(ids(common(&c)), vec!["printer", "blender", "admin"]);
        assert!(by(&c, "printer").room_id().is_none());
        let c = seat_member(&c, "writer", None, None).unwrap();
        assert!(room_of(&c, by(&c, "writer")).is_none());
    }

    #[test]
    fn a_locked_room_shuts_out_everyone_but_its_own_people_and_opens_again() {
        let c = lock_room(&crew(), "3d-atolye", true, Some("t")).unwrap();
        assert!(c.rooms[0].locked && !c.rooms[1].locked);
        assert!(locked_out(&c, Some(by(&c, "admin")), by(&c, "printer")).is_some());
        assert!(locked_out(&c, Some(by(&c, "writer")), by(&c, "printer")).is_some());
        assert!(locked_out(&c, None, by(&c, "printer")).is_some());
        assert!(locked_out(&c, Some(by(&c, "blender")), by(&c, "printer")).is_none());
        // Only the locked room: the other room and the common area are as before.
        assert!(locked_out(&c, Some(by(&c, "admin")), by(&c, "writer")).is_none());
        assert!(locked_out(&c, Some(by(&c, "printer")), by(&c, "admin")).is_none());
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["rooms"][0]["locked"], true);
        assert!(v["rooms"][1].get("locked").is_none());
        let c = lock_room(&c, "3d-atolye", false, None).unwrap();
        assert!(locked_out(&c, Some(by(&c, "admin")), by(&c, "printer")).is_none());
        assert!(lock_room(&c, "nowhere", true, None).is_err());
    }

    #[test]
    fn a_seat_in_a_room_that_is_gone_counts_as_the_common_area() {
        let mut c = crew();
        c.rooms.retain(|r| r.id != "video");
        assert!(room_of(&c, by(&c, "writer")).is_none());
        assert!(can_reach(&c, None, by(&c, "writer")));
    }

    #[test]
    fn rooms_survive_a_round_trip_and_an_old_file_has_none() {
        let c = crew();
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["rooms"][0]["name"], "3D Atölye");
        assert_eq!(v["members"][0]["room"], "3d-atolye");
        assert_eq!(serde_json::from_value::<Crew>(v).unwrap(), c);
        let old: Crew = serde_json::from_value(serde_json::json!({"version": 1, "members": [], "unplaced": [], "updatedAt": "t"})).unwrap();
        assert!(old.rooms.is_empty());
        assert!(serde_json::to_value(&old).unwrap().get("rooms").is_none());
    }

    #[test]
    fn visits_are_written_down_and_read_back_newest_last() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(recent_visits(tmp.path(), 10).is_empty());
        for i in 0..3 {
            let v = Visit {
                at: format!("2026-11-20T10:0{i}:00Z"),
                from: Some("writer".into()),
                from_room: Some("video".into()),
                room: "3d-atolye".into(),
                query: tidy("  nozzle temperature  "),
                found: vec!["codex:a".into()],
                ..Default::default()
            };
            log_visit(tmp.path(), &v).unwrap();
        }
        fs::OpenOptions::new().append(true).open(visits_file(tmp.path())).unwrap().write_all(b"not json\n").unwrap();
        let got = recent_visits(tmp.path(), 2);
        assert_eq!(got.iter().map(|v| v.at.as_str()).collect::<Vec<_>>(), vec!["2026-11-20T10:01:00Z", "2026-11-20T10:02:00Z"]);
        assert_eq!(got[0].query.as_deref(), Some("nozzle temperature"));
        assert_eq!(tidy("   "), None);
        // A line from a version that knew only looks reads back, and a question keeps its own fields.
        let old: Visit = serde_json::from_str(r#"{"at":"t","room":"video","query":"x"}"#).unwrap();
        assert_eq!((old.room.as_str(), old.to, old.id), ("video", None, None));
        let asked = Visit { at: "t".into(), id: Some("q1".into()), to: Some("admin".into()), ask: tidy("which printer?"), ..Default::default() };
        let line = serde_json::to_string(&asked).unwrap();
        assert_eq!(line, r#"{"at":"t","id":"q1","to":"admin","ask":"which printer?"}"#);
        assert_eq!(serde_json::from_str::<Visit>(&line).unwrap(), asked);
    }
}
