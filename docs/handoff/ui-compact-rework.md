# Handoff: compact UI rework (branch `ui-compact-rework`)

## Goal
Make the AgentBoard GUI denser and squarer. Keep every essential piece of information and
every behaviour listed below, but use much less padding, so more fits in a small window
(the user mostly uses a half-screen tile, 50 % width, sometimes a quarter tile).
Aesthetic: angular, flat, square-ish corners (currently 8-14 px rounding everywhere, make
it 2-4 px), thin borders, tight spacing, small but readable type.

## Hard constraints (do not break)
- Real content (titles, descriptions, report text, ids, paths, event log) must stay
  selectable and copyable. Only UI chrome is non-selectable (`no_select()` in theme.rs).
- No drag-to-scroll anywhere (`ScrollArea::...drag_to_scroll(false)`), it fights text selection.
- No nested scrollbars. Board in half-width mode: one vertical scroll; lanes with more than
  4 cards page in blocks of 4 with arrows in the lane header (not a scroll area).
- Wide mode (screen wide enough for all five lanes side by side): columns, one scroll.
- Button widgets must not grow on hover/click (`expansion = 0.0` in `theme::apply`).
- Lanes: Ideas | Ready | In progress | Review | Done. Blocked is a red flag on the card inside
  "In progress", not a lane. Keep the lane labels and the "Ideas"/"Ready" distinction.
- Card essentials: task type, title, run state (Pi working / idle your turn / exited /
  interrupted / failed), cage lock (uncaged must be visibly red), report state, one
  attention line (decision, blocked reason, failure note), status age, actions
  (Start Pi / Terminal / Open / Move). Overflow actions can move into a menu.
- Caged vs UNCAGED must always be visible. Never hide the "ended without report" state.
- Alacritty colours and font are read from `~/.config/alacritty/alacritty.toml`
  (`theme::pal()`); keep that. Nerd Font icons only when available (`ic()`), never tofu.
- Overview tab (`view_overview`) exists for projects; keep it.

## Where things are
- `crates/agentboard-gui/src/theme.rs`: palette, global style (`apply`), frames
  (`card_frame`, `panel_frame`: these set the padding and rounding, start here),
  components (`chip`, `primary`, `ghost`, `link_btn`, `banner`, `accent_bar`, `stat`, `tab`).
- `views.rs`: top bar, projects, board (lanes, card_ui, paging), agents, settings, overview.
- `taskview.rs`: task page (header, actions, verification block, sections, runs, reports).
- `dialogs.rs`: all dialogs (start dialog, new/edit task, decisions, help).
- `app.rs`: state, `Width` classes (`width_class`: Narrow < 700 px, Medium < 1250, Wide),
  `short_height` (< 700 px high => compact header and collapsed attention).
- Current spacing values to shrink: `item_spacing` (8/7 global, 10 in lanes), card margins
  (`card_frame` 18/12/11 px), lane margins (10 px), `add_space` values of 8-14 px between
  sections, page headers (26 px title). Target roughly half of current vertical space.

## How to work and check
- Build: `cargo build --release` (workspace root `~/neu`), install GUI with
  `cargo install --path crates/agentboard-gui --locked --force`.
- Tests: `cargo test` (core tests must stay green; GUI has no unit tests).
- Visual check without clicking: the GUI has a screenshot hook.
  `AGENTBOARD_GUI_SIZE=950x1050 AGENTBOARD_GUI_SHOT=/tmp/x.png AGENTBOARD_GUI_VIEW=board:<project-id> agentboard-gui`
  Views: `projects`, `board:<id>`, `agents`, `settings`, `task:<id>`. Read the PNG to inspect.
  Optional `AGENTBOARD_GUI_SCRIPT="move <task-id> ready; start <task-id>"` runs actions.
- **Do not point test runs at the user's real board.** Use `AGENTBOARD_DATA_DIR=/tmp/<scratch>`
  and `AGENTBOARD_CONFIG=/tmp/<scratch>/config.toml` for experiments, and seed some demo tasks
  there (`agentboard --actor script project create ...`). The real board is at
  `~/.local/share/agentboard/` and holds the user's live project and running Pi sessions.
- Launch the user's window like this (floating, right half of a 1920x1080 screen):
  `bspc rule -a agentboard-gui -o state=floating rectangle=950x1050+965+15; env -u AGENTBOARD_DATA_DIR -u AGENTBOARD_CONFIG setsid agentboard-gui &`
- Commit on this branch only. Do not merge to `main` (the user decides). Push the branch
  with `git push -u origin ui-compact-rework` once there are commits worth seeing.
- Co-author trailer for commits: `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`
  (or whichever model you are, if the user says otherwise).

## Done criteria
- All screenshots of the five views and the task page at 950x1050 (half tile) and
  1000x560 (quarter tile) look denser, with no clipped essential info and no overlaps.
- `cargo test` green, release build clean, no new warnings.
- A short list in the final message: what changed, what was checked by screenshot only,
  what was not checked (clicks, dialogs, keyboard).

## Known rough edges (fix while you are there)
- Dialog `Help` ("How AgentBoard works") is long; it can be tighter.
- Card attention line and report chips wrap onto several lines; prefer a single line with ellipsis.
- The top bar takes a full row even for the half tile; it can be a slimmer strip.
- Task page: the "Before you approve" block and the run block have large margins.
