# Multiple Offices Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Several offices, each with its own data folder, crew and building, with people added, built or moved, and each office open or closed to the others.

**Architecture:** A new core module `offices.rs` owns the registry, ownership, access and moving. Existing functions keep taking a data folder and are called once per office. The app holds every office and a current one.

**Tech Stack:** Rust (`crates/core`, `src-tauri`, Tauri 2), TypeScript canvas UI, `cargo test`, `npm --prefix ui test`.

**Spec:** `docs/superpowers/specs/2026-12-27-multiple-offices-design.md`

## Global Constraints
- The first office stays in the data folder itself (id `"main"`); no migration. Others live in `offices/<id>/`; deleted ones go to `offices/.trash/`.
- Missing `offices.json` = one office, behaviour as today. Unreadable = show the first office, treat every other as closed, write nothing.
- New offices start closed; the first one is closed once a second exists.
- A look that cannot be written to the visited office's log does not happen.
- Member ids are unique across all offices. One manager. No new dependencies.
- UI texts in English and Turkish (`ui/src/i18n.ts`).
- Tests use temporary folders; manual runs use a temporary `CREWROOM_HOME`, never the real data.
- Work on `main`. **No commits unless the owner asks** (replaces the usual commit step).
- Full UI suite can time out launching Chrome in parallel; rerun failures with `node test/run.mjs <names>` in groups of four.

## Review Focus
1. Two offices have a project folder with the same name: the caller is identified as nobody, never as the closed office's person. (Task 3)
2. One office's `crew.json` is broken: it is closed, no agent files are removed, the rest works. (Tasks 3, 5)
3. The app is killed mid-move: after restart the person is in exactly one office with every conversation. (Task 8)
4. The person switches office while sorting or building runs: the result is saved in the office it started in. (Task 5)
5. A conversation deleted or left out in office A never reappears as new in office B. (Task 2)

---

### Task 1: Registry and folders
**Files:** Create `crates/core/src/offices.rs`; modify `crates/core/src/lib.rs` (`pub mod offices;`). Tests in the module.

**Produces:**
```rust
pub const MAIN: &str = "main";
pub struct Office { pub id: String, pub name: String, pub open: bool }
pub struct Offices { pub offices: Vec<Office>, pub current: String, pub damaged: bool }
pub struct OfficeData { pub office: Office, pub dir: PathBuf, pub crew: Option<Crew> } // None: unreadable
pub fn office_dir(root: &Path, id: &str) -> PathBuf;
pub fn load_offices(root: &Path) -> Offices;
pub fn load_all(root: &Path) -> Vec<OfficeData>;            // MAIN first
pub fn create_office(root: &Path, name: &str) -> Result<String>;
pub fn rename_office(root: &Path, id: &str, name: &str) -> Result<()>;
pub fn set_open(root: &Path, id: &str, open: bool) -> Result<()>;
pub fn delete_office(root: &Path, id: &str) -> Result<()>;  // Err for MAIN or with members
```
- [ ] Tests: `no_file_is_one_main_office` (ids `["main"]`, dir == root); `create_makes_a_closed_office_in_its_folder` (dir `offices/<slug>`, `open == false`, main closed); `broken_registry_closes_the_others_and_is_not_overwritten` (`damaged`, `create_office` is `Err`, file bytes unchanged); `delete_refuses_main_and_occupied_and_trashes_empty`.
- [ ] Run `cargo test -p crewroom-core offices` → fails. Implement (atomic write as `store::save_crew` does; slug as `rooms::add_room` ids). Run → passes.

### Task 2: Who owns a conversation
**Files:** Modify `offices.rs`.

**Consumes:** `staff::crew::{known_sessions, work_folder_owner, session_key}`.
**Produces:** `pub fn owner_of(all: &[OfficeData], s: &Session) -> &str;` and `pub fn sessions_for(all: &[OfficeData], office: &str, sessions: &[Session]) -> Vec<Session>;`
Order: listed anywhere (member, left out, deleted) → assigned folder → project-folder name matching members of exactly one office → `MAIN`. A conversation is never given away while some office is unreadable: unlisted ones go to nobody (`""`).
- [ ] Tests: `listed_wins_over_folder`, `assigned_folder_in_second_office`, `name_match_in_two_offices_goes_to_main`, `deleted_in_a_is_not_offered_to_b`, `unreadable_office_stops_claiming`.
- [ ] Red, implement, green.

### Task 3: Who may see whom
**Files:** Modify `offices.rs`.

**Consumes:** `mcp::Caller`, `mcp::detect_member`, `rooms::{can_reach, private_to_lead}`.
**Produces:**
```rust
pub struct Who<'a> { pub office: usize, pub member: &'a CrewMember, pub how: String }
pub fn locate<'a>(all: &'a [OfficeData], caller: &Caller, home: Option<&Path>) -> Option<Who<'a>>;
pub fn may_see(all: &[OfficeData], who: Option<&Who>, office: usize, target: &CrewMember) -> bool;
```
`locate`: session id in any office, then assigned folder, then folder name only if one office matches.
`may_see`: same office → `can_reach`; other office → it must be readable and `open`, then `can_reach(crew, None, target)`; no `who` with two or more offices → as "other office"; one office → `can_reach(crew, None, target)`.
- [ ] Tests: the four rows of the spec's Access table, `same_folder_name_in_two_offices_is_nobody`, `closed_office_hides_from_the_manager`, `unreadable_office_is_closed`.
- [ ] Red, implement, green.

### Task 4: The helper's tools use it
**Files:** Modify `crates/core/src/mcp.rs` (`crew_context`, `crew_members`, `crew_search`, `crew_read`, `crew_ask`, `crew_assign`, `hook_context`, `record_trip`), `crates/core/src/rooms.rs` (`Visit`).

**Produces:** `Visit.from_office: Option<String>` (the visitor's office **name**, set only for a look across offices). `Ctx.data_dir` stays the root folder. Jobs stay in the root.
Each tool loads `load_all`, uses `locate`/`may_see`, reads notes and archive from the target office's `dir`, and logs to that `dir`. A closed office's people are answered with "Nobody on the crew is called …", and its conversation ids with "No archived conversation matches …".
- [ ] Tests (two-office fixture): `closed_office_is_invisible_to_every_tool`; `open_office_is_searched_and_the_look_is_logged_there` (`from_office == Some("Crewroom")`); `locked_room_in_open_office_stays_closed`; `blocked_log_blocks_the_look`; `assign_across_a_closed_office_is_refused`. All existing mcp tests stay unchanged and green.
- [ ] Red, implement, `cargo test --workspace` green.

### Task 5: The app holds every office
**Files:** Modify `src-tauri/src/{state.rs,engine.rs,commands.rs,main.rs}`.

**Produces:** `Inner.crew` stays the **current** office's crew; new `Inner.office: String`; `engine::office_crew_dir(app) -> (String, PathBuf)`; `engine::update_office<R>(app, id: &str, f) -> Result<R,String>` (`update_crew` = current office). Archive, auto-place, claim and presence loops run per office with `sessions_for`. `sync_agents` passes members of all offices and returns early if any office is unreadable. `start_job` uses `may_see`.
- [ ] Tests in `engine.rs`/`state.rs`: `a_task_saves_into_the_office_it_started_in`; `agents_are_not_removed_when_an_office_is_unreadable`; `one_office_saves_where_it_did`.
- [ ] Red, implement, `cargo test --workspace` green.

### Task 6: Tabs
**Files:** Create `ui/src/offices.ts`; modify `ui/src/{app.ts,bridge.ts,demo.ts,i18n.ts}`, `ui/public/style.css`, `src-tauri/src/{commands.rs,main.rs}`.

**Produces:** commands `office_add(name)`, `office_switch(id)`, `office_rename(id,name)`, `office_open(id,open)`, `office_remove(id)`; `View.offices: {id,name,open,current,waiting,working}[]`. `office_add` installs the current helper first when connected and fails if it cannot. The new office's name is its wall sign.
- [ ] Scenarios: `officeAdd` (tab appears, empty building, switching back shows the old crew); `officeRemove` (refused with people, asked when empty). With one office only "+ New office" shows.
- [ ] Red, implement, `npm --prefix ui test` green.

### Task 7: Add a person by hand
**Files:** Modify `offices.rs`, `ui/src/offices.ts`, `app.ts`, `bridge.ts`, `demo.ts`, `i18n.ts`, `commands.rs`.

**Produces:** `pub fn add_member(all: &[OfficeData], office: usize, name: &str, role: &str, folder: Option<&str>) -> Result<(Crew, String)>;` command `member_add(name, role, folder)`. The folder is taken from whoever had it in any office.
- [ ] Tests: `id_is_unique_across_offices` (second "Sam" gets `sam-2`); `folder_moves_to_the_new_person`; `empty_name_is_refused`; scenario `officeHire`.
- [ ] Red, implement, green.

### Task 8: Move a person (core)
**Files:** Modify `offices.rs`; `crates/core/src/archive.rs` if a helper to copy one person's entries is missing.

**Produces:** `pub fn move_member(root: &Path, id: &str, to: &str) -> Result<()>;` `pub fn finish_moves(root: &Path) -> Result<()>;` Record file `offices/move.json`: `{member, from, to}`. Order: record → write destination → reload and verify → remove from source → delete record. `finish_moves`: destination has the person → remove from source; else drop the record. While a record exists `may_see` is false for that person.
Travels: member record, sessions, archive files and index entries, member notes, desk turn. Room cleared. Manager allowed only with no open job.
- [ ] Tests: `move_carries_everything`; `interrupted_after_record`, `interrupted_after_destination`, `interrupted_after_source` (each ends with one copy, all sessions); `person_in_a_move_is_hidden`; `manager_with_open_job_stays`.
- [ ] Red, implement, green. Call `finish_moves` from `main.rs` at start.

### Task 9: Move from the app
**Files:** Modify `ui/src/{offices.ts,app.ts,bridge.ts,demo.ts,i18n.ts}`, `commands.rs`.

**Produces:** command `member_move(id, office)`; "Move to office…" on a person's page; a people checklist in the new-office dialog. Refused with a running job or open terminal. Asks first when leaving a locked room or going from a closed to an open office.
- [ ] Scenarios: `officeMove`, `officeMoveAsks` (no → nothing called).
- [ ] Red, implement, green.

### Task 10: Build from history
**Files:** Modify `offices.rs`, `commands.rs`, `ui/src/offices.ts`, `bridge.ts`, `demo.ts`, `i18n.ts`, `README.md`.

**Produces:** `pub struct Preview { pub folders: Vec<(String, usize)>, pub losing: Vec<(String /*name*/, usize)>, pub sessions: Vec<String> }` `pub fn build_preview(all: &[OfficeData], to: &str, folders: &[String], sessions: &[Session]) -> Preview;` `pub fn take_sessions(root: &Path, to: &str, keys: &[String]) -> Result<()>;` commands `office_build_preview(folders)`, `office_build(folders, mode, tool)`.
Never takes the manager's, deleted, or locked-room conversations. Staffing is today's `staff`/`folder_staff` on the taken sessions; new ids are made unique; nothing is taken until staffing succeeded.
- [ ] Tests: `preview_counts_who_loses`; `manager_deleted_and_locked_are_not_offered`; `failed_staffing_takes_nothing`; `emptied_person_stays`; scenario `officeBuild`.
- [ ] Red, implement, `cargo test --workspace` and `npm --prefix ui test` green; one bullet in `README.md`.
