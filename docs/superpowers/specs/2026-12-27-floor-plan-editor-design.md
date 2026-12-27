# Floor plan editor (approved design, not yet implemented)

## Intent
The office is the person's own space: they shape it like their real or imagined workplace. Crewroom is published on GitHub, so this is for every user. Simplicity comes first.

## Goals
- Any building shape (tall, L-shaped, wings).
- Paint rooms, name them, place doors.
- Move everything on the floor: desks (and their order), doors, plants, couch, other furniture. Break room and wall decor (windows, clock, company sign, lights) included.
- Choose textures: floor (wood, ceramic, carpet, checker) and wall style per area, break room included; window styles such as a full glass office front.
- The first layout stays automatic; editing is opt-in, in the current office (and later in new offices).
- Nobody is ever lost for lack of space: warn and offer to make room.
- Modular, small code. No duplicated drawing code, no new dependency.

## Non-goals (now)
Multiple offices, creating members by hand (separate later specs). Multiple floors. Free pixel placement. Sharing/importing layouts.

## Approaches
1. Rectangular rooms only: little code, cannot make L shapes.
2. **Tile grid (chosen):** each cell is outside, common, break, or a room. Walls are derived from borders between cells. Doors and items sit on cells.
3. Free vector walls: most flexible, too much code and UI.

## Model
- Cell = 16 px. A desk takes 4×5 cells. The cell under a back wall is wall face; nothing stands there.
- `FloorPlan { version, width, height, cells: string[], doors: {x,y,edge:"S"|"E"}[], items: {kind,x,y,style?,member?}[], styles: {area: {floor?,wall?}}, entrance }`, with a maximum size.
- **One renderer:** the automatic layout also produces a `FloorPlan`, and only plans are drawn. Editing copies the current one.
- Saved as an optional `floor` field on `Crew` (atomic save, covered by reset and backup). One command; null means automatic.
- Seating is worked out on every update, never stored as membership: a pinned desk counts only if its member exists and belongs to that area; the rest fill free desks in today's order.
- A member without a desk stands in their own area with their real status, name plate and click target (not the break room, which means "off"). The panel shows "No space in <room>" with **Make room**.
- Rooms stay the crew rooms (`rooms.rs`). Only a locked room limits reading (see Room access); the editor never removes a room silently. A room without cells shows "not on the plan yet"; unknown ids read as common area.
- Walls follow each wall run. Windows, clock, sign and lights are placed along them automatically at first, then are draggable items on walls.
- A missing style means the theme's own look. Each texture is one entry in one table.
- The scene fits or scrolls in both directions. Walk time grows with route length; without a route, walk straight.

## Editing
- One gesture: the area you press on is the area you extend (room grows or shrinks; the building grows or is cut). While dragging show "4 people, 6 desks".
- Click a wall to add or remove a door. Drag an object to move it, click for Remove. Desk onto desk swaps.
- Buttons: New room, Add item, Undo, Cancel, Save, Back to automatic (asks first). Arrows move, Delete removes, Esc cancels.
- Save is never blocked; a room without a door gets one. New rooms are created only on Save.

## Code
| File | Role | ~Lines |
|---|---|---|
| `ui/src/floor/plan.ts` | pure: types, auto plan (from `layout`), area fill, seating, route, checks | 220 |
| `ui/src/floor/items.ts` | one table: kind → size, draw | 60 |
| `ui/src/floor/editor.ts` | draft, pointer/keys, undo, panel | 220 |
| `ui/src/office.ts` | draws a plan; `wall`, `roomBox`, `breakRoom`, `deskCell` split into reusable parts | about even |
| Rust, bridge, demo, i18n | field, command, texts | 70 |

## Stages
1. One renderer, no new feature. Existing office scenarios pass; themes compared by eye. Today's automatic office may shift by a few pixels.
2. Building shape, rooms, doors, automatic desk filling, no-space warning, save.
3. Moving desks, furniture and wall decor.
4. Textures and window styles (~150 lines).

**Done first (2026-12-27), ahead of stage 1:** dragging desks on the open floor. It saves `floor` as `{version: 1, desks: {member: {x, y}}}`, not the `FloorPlan` above. As built, it stays `version: 1` and the drawn building is an optional `map` beside the desks.

## Room access (changes today's behaviour)
- Today a room's work is reached directly only by its members; others must visit.
- New: every unlocked room is open to everyone, like the common area. Rooms still set the default search scope, the room notes and the room-mate list, so moving a desk shows a toast saying which room the member joined.
- A locked room is readable only by its own members, the manager included in the ban (as today).
- The manager's own conversations stay private (as today).
- A lock must be clearly visible on the plan.
- Its own small change (`rooms.rs` and its callers, texts, README), shipped before the editor.

## Testing
Self-checks for `plan.ts`; editor scenarios in `office.harness.ts`; visual check with a temporary `CREWROOM_HOME`.

## Decisions (owner)
1. Dragging a person's desk into another room moves them there. This replaces the earlier "rules stay as they are, confirm first": no confirmation is needed, except when the move leaves or enters a locked room, where access changes (proposed).
2. Everything is draggable in edit mode, wall decor too.
3. A few pixels of shift in today's automatic look is fine.
4. Rooms that exist at update time come locked (once, before the new helper is installed), with a card offering "Open".
5. Trips stay visible: `crew_read` of another room's work logs a visit and shows the walk; the `crew_visit` tool goes away.

## Room access: details (from review)
- `can_reach` is true unless the target is the manager, or is in a locked room that is not the caller's. Update `reach`, `closed_rooms`, `mcp.rs` texts and rules, UI texts in both languages, README, tests. Do not edit `ROOM_NOTES_HINT`.
- `start_job` rechecks the lock (it may be added after the job was assigned).
- Closing a locked room, or merging or removing its member, says in the confirmation that the work becomes readable.
- A new room never reuses an id that already has a notes file.
- Known gap, documented now and fixed separately: a conversation in a folder with the same name counts as that member, also in a locked room.

## Edge cases
- `floor` is kept as raw JSON in Rust with a size limit and validated in `plan.ts`. Invalid or newer version: draw automatic, keep the saved plan, say so. Cells are one string per row plus a legend; at most 64x64.
- Save is one command: plan, new rooms and seat changes together; members or rooms that are gone are skipped.
- While editing, the draft holds plan edits only; seating follows live data. A removed room's cells become common.
- No cells for a member's room: stand in common, else at the entrance.
- Cutting floor removes items left outside (Undo restores); a lost entrance moves to the nearest outer edge.
- The manager's desk cannot be dropped in a room. Doors of locked rooms are drawn shut.
- Window resize cancels the drag, keeps the draft. Opening the desk keeps the draft; closing the app with unsaved edits asks.
- Items are neutral kinds drawn by the theme; unknown style: theme look. `demo.ts` and the harness get the save call.
