# Multiple offices (design, awaiting approval)

## Intent
A person runs more than one "company". Each office has its own building, rooms, crew and records. A new office starts empty or with people moved from another one, and fills up by adding people by hand or by building them from AI history. Each office has its own switch: open to other offices, or closed.

## Goals
- Create, switch, rename, open/close and delete offices.
- Each office's data lives in its own folder.
- Move selected people to another office with everything that is theirs.
- Add a person by hand; build people from chosen history folders.
- A closed office cannot be searched, read, asked or given work from outside, including by a mistake or a half-finished operation.
- Someone with one office sees no change at all.

## Non-goals
A person in two offices at once. Copying people. Multiple managers. Per-office theme, language or AI settings. Offices shared between computers. Office switching from the phone or the CLI.

## Approaches
1. One `crew.json`, everything tagged with an office. Least code; separation rests on every reader filtering correctly.
2. **One data folder per office (chosen by the owner):** separation is physical and matches "a separate company". Costs: everything that looks across offices (conversation ownership, access, agent files, background work) must loop over folders, and moving a person is a copy between folders.
3. Offices as groups of rooms. Cheap, no separate building or fresh start.

## Storage
```
~/.crewroom/                 the first office, exactly where it is today (no migration)
  crew.json archive/ visits.jsonl jobs/ handoffs/ ...
  offices.json               {offices: [{id, name, open}], current}; the first office has id "main"
  offices/<id>/              crew.json archive/ visits.jsonl handoffs/ ...
  offices/.trash/            deleted offices, never erased by Crewroom
```
| Stays global | Per office |
|---|---|
| settings.json (all current fields), offices.json, helper binary, focus, llm-workdir, remote/phone, jobs (all of them, in the root folder where they are today) | crew.json (members, rooms, floor, unplaced), archive and notes, visits, handoffs |

- With a custom notes folder (`vault_path`), other offices archive into `<vault>/offices/<id>/`.
- The office name is its wall sign. The first office keeps the company name.
- A work folder belongs to one person across all offices; assigning it takes it from whoever had it.
- A missing `offices.json` means one office: today's behaviour. An unreadable one means: show the first office, treat every other folder as closed, change nothing.

## Who owns a conversation
History is one scan of the whole computer, so ownership must be exactly one office.
1. Listed anywhere in an office (member, left out, deleted): that office owns it. Others never see it as new.
2. Otherwise, the office with the member whose **assigned folder** holds it.
3. Otherwise, an unambiguous project-folder match (one office only).
4. Otherwise the first office's "new conversations".

Sorting, building and auto-placing receive only the sessions their office owns or nobody owns. A new office never grabs anything on its own.

## Filling an office
- **Empty:** just the building.
- **Move people:** pick them when creating the office, or later from a person's page ("Move to office…").
- **Add by hand:** name, role, work folder (optional). New conversations in that folder go to them.
- **Build from history:** choose folders, preview "these conversations become these people; Sam loses 12", confirm. Conversations in chosen folders **move** out of the office that has them. A person left with none stays where they are. Uses the same AI/folder sorting as the first welcome. Never takes the manager's conversations.

## Moving a person
Travels: member record (profile, rules, work folders), their conversations, archive copies, their notes, their desk turn. Does not travel: room (they arrive in the common area), room notes.
- Refused while they have a running job or open terminal.
- Leaving a locked room asks first; so does moving into an open office from a closed one (their work becomes visible to others).
- Order: write a move record → write the destination → verify → remove from the source → delete the record. On start, a leftover record finishes or rolls back the move. While it exists, the person's work is treated as closed.
- Member ids are unique across all offices (agent files and jobs key on them).

## Access
The helper loads every office to find the caller: session id first, then assigned folder, then project-folder name. A name that matches in two offices identifies nobody.

| Caller | Sees |
|---|---|
| Member of office A | A, under today's room rules; plus each **open** office, minus its locked rooms |
| Unplaced or unknown, two or more offices | open offices only, minus locked rooms |
| Unplaced or unknown, one office | as today |
| Manager | as any member; a closed office is closed to the manager too |

- Applies to `crew_context`, `crew_members`, `crew_search`, `crew_read`, `crew_ask`, `crew_assign` and job start. One function answers "may this caller see this person", used by all of them.
- Naming a person does not open a closed office. A closed office is not listed to outsiders.
- A look into another office is written into **that office's** visit log first, naming the visitor and their office (they are not on its crew); if it cannot be written, it does not happen.
- An office whose `crew.json` cannot be read is closed.
- New offices start closed. The first office starts closed once a second one exists.
- An older installed helper only knows the first folder, so it cannot leak new offices; it can read a closed first office. Creating a second office therefore installs the new helper first and is refused if that fails.

## The app
- Office tabs above the scene with "+ New office"; each tab shows its waiting/working count. Switching changes the scene, panel and rooms.
- Office menu: rename, open/closed (with a line saying what it means), delete.
- Delete is offered only for an empty office (move people out first). Its folder goes to `.trash`. The first office cannot be deleted.
- "Reset crew" resets the current office only.
- Background work (scan, sort, archive, notifications, jobs) runs for every office. A task remembers the office it started in and saves there, even if the person has switched.
- Installing and removing agent files uses the people of **all** offices. If any office cannot be read, nothing is removed.
- The phone shows the office open on the computer.

## Code
| Where | What |
|---|---|
| `crates/core/src/offices.rs` (new) | list, create, folders, ownership, move, "may see"; pure where possible |
| `crates/core/src/mcp.rs` | tools ask `offices` instead of one crew |
| `src-tauri` | state holds all offices and the current one; office commands; loops in the engine |
| `ui/src/offices.ts` (new) | tabs, new-office and move dialogs |

Existing functions keep taking a folder, so they are not rewritten.

## Stages (each shippable and tested)
1. `offices.rs`, ownership and access in the helper, with tests. No UI; one office behaves as today.
2. Tabs: create empty, switch, rename, open/closed, delete; add a person by hand; background loops.
3. Move people.
4. Build from history.

## Testing
Core tests for ownership, every tool against open/closed/unreadable offices, and a move interrupted at each step. UI scenarios for tabs, adding, moving. Manual checks on a temporary `CREWROOM_HOME`, never on real data.

## Calls made here that the owner can overturn
1. A moved person leaves the old office.
2. Building from history moves conversations out of the office that has them.
3. One manager; closed offices are closed to it too.
4. Offices are closed by default.
5. Delete only when empty; folders go to `.trash`.
