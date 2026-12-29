# UI Redesign Implementation Plan

> **Changed in parts by the [Redesign](2026-12-29-redesign.md)** (R167 to R180, 2026-12-29), built for 0.9.0: one blue instead of the accent colour, no Mica, blue bars, another map, and the details below instead of at the right (R66, R67, R69 to R72). This plan stays as it was carried out.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Space Hunter looks and feels like a well-made Windows 11 app: the Volumes are always at hand in a sidebar, sizes can be compared at a glance, and what can be done with an entry is visible.

**Architecture:** Only the app crate's `ui` changes, plus three small things in the core that are pure or tiny: the Windows build number, folder headings in the treemap layout, and the rows of the details panel. The colours, sizes and fonts live in one place, `ui/theme.rs`; the pieces that several pages share live in a new `ui/parts.rs`. `Session`, jobs, cleanup and every rule about safety stay as they are.

**Tech Stack:** As before. gpui-component 1.1.0 has what is needed (sidebar, tabs, tags, resizable panels, bundled Lucide icons). No new crate.

**Spec:** [docs/superpowers/specs/2026-12-18-space-hunter-design.md](../specs/2026-12-18-space-hunter-design.md), sections "Views" and "Platform". Terms: [GLOSSARY.md](../../../GLOSSARY.md).

**Mockup:** [picture](2026-12-24-ui-redesign/mockup.png), and a [page to click through](2026-12-24-ui-redesign/mockup.html) (open it in a browser). Direction A is the one that is built; the details panel is drawn in C. The data is made up. Where the mockup and this text differ, this text counts.

This plan is built **before** the [Snapshots plan](2026-12-24-snapshots.md).

## Rulings (confirmed 2026-12-24)

All were accepted as written on 2026-12-24 and are recorded in the spec. Chosen before that by the owner, from pictures of three directions: "Windows native" (A), the Windows accent colour, and a details panel that can be hidden.

- **R64 The frame:** a sidebar with "All Volumes", every Volume with its fill, and "Settings and About"; next to it one raised content area. A click on a Volume opens its page. It never starts a Scan by itself.
- **R65 Every scanned Volume keeps its place.** Going to another Volume and back finds the same tab, folder and selection. Today that is lost, and with a sidebar people will switch often. It ends with a new Scan.
- **R66 Windows 11's Mica backdrop** lies behind the title bar and the sidebar, but only from Windows 11 22H2 and only when the app is as light or dark as Windows. Mica follows Windows and not the app's own setting, so otherwise the text would be unreadable. In all other cases a solid colour is there.
- **R67 Colour has jobs.** The accent colour is for the main button, the selection, ticks and keyboard focus, and nothing else. Bars are neutral grey. A Volume turns to the warning colour from 90% full and to the danger colour from 95%, and says "Almost full" there, never by colour alone. At most one accent-coloured button per page.
- **R68 Table and treemap side by side**, table left, with a divider that can be dragged. The table's first columns are Name, Share of folder (with a bar) and Allocated Size; Logical Size, Files and Last modified follow. The Name column takes the width that is left, so the sizes are never out of sight, as they were in the test with today's widths.
- **R69 The treemap gets folder headings:** the folders directly inside the shown one get a strip with name and size, if they are large enough. That takes a little area from their files, so the areas within a folder stay true to each other, but two folders can differ slightly from their true ratio. The cushions become flatter, because "System" and "Other" look almost black in the dark theme now. A legend names the nine kinds.
- **R70 The details panel** on the right shows the selected entry: name, Allocated and Logical Size, share, files, date, path, the largest kinds in a folder, and buttons "Add to Cleanup Plan", "Show in File Explorer" and "Copy path". A button and Ctrl+I hide and show it. The app still doesn't write settings (R42), so the choice lasts until the window closes.
- **R71 Narrow windows give up the least important first:** below 1240 px the details panel starts hidden, below 960 px the sidebar shrinks to icons, below 820 px the treemap goes under the table. Nothing is lost, everything can still be reached. The minimum stays 720 × 480. The window opens at 1360 × 860, or smaller if the screen is.
- **R72 Type and density:** Segoe UI Variable on Windows 11, Segoe UI on Windows 10. Body 14 px, small 12, part headings 16, page titles 22, one large figure 28. Table rows 32 px. Text has a contrast of at least 4.5 : 1.
- **R73 Same behaviour, new clothes.** No question, warning, tick or confirmation is dropped, merged or worded more softly (R38 to R43). During a cleanup the sidebar is off. Keys keep working as they do.
- **R74 No version of its own.** *(Changed by the owner on 2026-12-24: it is released as 0.2.0, before the Snapshots.)* The redesign goes out together with the Snapshots as 0.2.0 (R63).

## Global Constraints

- `ui` keeps having no file access and no Windows calls; the core knows nothing of the UI (ADR 0002). Core stays at Rust 1.85 (no let-chains).
- No new crate and no new font file: `cargo xtask licenses` changes nothing, `.exe` < 20 MB.
- Start to Volume list < 400 ms, 60 fps at 4K while navigating (R44).
- All texts in `strings.rs`, in the words of the glossary. No colour or font size as a number outside `theme.rs`.
- Tests find elements by `debug_selector`. Keep the names that exist (`scan-C:\`, `open-C:\`, `scan-all`, `cancel-all`, `restart`, `settings`, `crumb-0`, `arrow-0`, …). Where an element goes away (`back`, `settings-back`), its tests are moved to what replaces it, not deleted.
- Every element that can be clicked can be reached with Tab, shows focus, and has a role and a name for screen readers.
- Each task leaves an app that works and can be used.

## Review Focus

1. **A safety step that got lost** in the new Clean up, review and report pages. → Task 7 lists each one; its present tests pass with unchanged assertions.
2. **The wrong Volume.** With several pages kept, an action must never reach the Volume that was shown before. → Task 2 `actions_go_to_the_volume_that_is_shown`.
3. **Unreadable text:** app light on dark Windows and the reverse, Windows 10, a light accent colour. → Task 1 `backdrop_only_when_windows_agrees`, `text_can_be_read_on_every_surface`.
4. **Memory:** a kept page holds a Tree, which a new Scan needs the memory of. → Task 2 `a_new_scan_lets_go_of_the_kept_page`.
5. **Treemap clicks that hit the wrong thing** next to the new headings. → Task 5 `every_pixel_has_one_cell`, `heading_selects_its_folder`.
6. **Leaving during a cleanup** through the sidebar. → Task 2 `sidebar_is_off_during_a_run`.

---

## What was checked before planning (2026-12-24)

With a throwaway build outside the repository (sidebar, Mica, table and treemap side by side, new font), on the author's PC with Windows 11, mostly with made-up data. The first run by mistake listed the real drives and started a Scan of `C:`, which only reads; it was stopped after a few seconds.

| Question | Answer |
|---|---|
| Does Mica work with gpui-component? | Yes, with `window_background: MicaBackdrop` and a see-through `theme.tokens.background`. |
| Light app on dark Windows? | **The sidebar was dark with black text: unreadable.** Mica follows Windows. This is why R66 has its condition. |
| See-through background without Mica? | White, with white text in the dark theme. A solid colour has to be painted. |
| Does it start slower? | Time to the first frame, seven starts each, taking turns: 371 ms before, 381 ms after (medians). The slowest were 423 and 410 ms, so there is no room to waste. |
| Table and map side by side with today's columns? | At 1200 px the size column is half cut off, at 960 px it is gone. This is why R68 orders and stretches them. |
| Contrast of the planned colours? | Lowest value 4.73 : 1 (green on the light sidebar), computed for ten text colours on eight surfaces. |

**Traps:**
- `theme.background` and `theme.tokens.background` are two things. Only the second may be see-through, and gpui-component's dialogs, sheets and some tabs paint with it as well. The app uses no dialogs today; one that is added later needs its own background.
- `WindowBackgroundAppearance::MicaBackdrop` does nothing below build 22621, and says so nowhere.
- `SidebarMenuItem` has one line. The Volumes need two (name, bar), so they are own elements in the sidebar.
- A `Slot` holds one job. A second page that draws its treemap at the same time would cancel the first; only the page on screen may ask for one.

Not checked: Windows 10, a contrast theme, 150% and 200% scaling, the cost of folder headings and of counting kinds for the details panel on a large drive (Tasks 5 and 6 measure them).

---

### Task 1: Colours, type and backdrop

**Files:**
- Modify: `crates/space-hunter-app/src/ui/theme.rs`, `src/app.rs`, `src/ui/mod.rs`, `crates/space-hunter-core/src/system.rs`
- Create: `crates/space-hunter-app/src/ui/parts.rs`

**Interfaces:**
- Core: `system::windows_build() -> u32`, from `RtlGetVersion` (the core has nothing like it yet), 0 if unknown.
- `Look` gets `build: u32`, read on the thread that already reads theme and accent.
- `theme::backdrop(look: Look, system: WindowAppearance) -> bool`: whether Mica may show. Pure.
- `theme::surfaces(cx) -> Surfaces { base, content, raised, line, hover, track, warning, danger, success }`; sizes as constants `SMALL 12, BODY 14, PART 16, TITLE 22, FIGURE 28`.
- `parts.rs`: `meter(share, level)`, `figure(value, caption)`, `section(title)`, `notice(kind, text, action)`, `risk_tag(RiskLevel)`, `size_share_cell(..)`, and `text`, `heading`, `button` moved here from `mod.rs` and `start.rs`.

| Surface or text | Dark | Light |
|---|---|---|
| base (sidebar, title bar without Mica) | `1b1e23` | `eef1f5` |
| content | `23272d` | `fbfcfd` |
| raised | `2a2f36` | `ffffff` |
| line | `373d46` | `dfe3e8` |
| text / muted | `eceff3` / `a3adb9` | `1b1f24` / `5c6570` |
| warning / danger / success | `f0b155` / `ff8078` / `6fce97` | `9a5b00` / `c0322b` / `1c7a45` |

- **Notes:**
  - The colours go through `ThemeConfig` as the accent does now, so gpui-component derives hover and pressed shades itself. `tokens.background` is cleared after `Theme::change`, and each time the appearance or the setting changes.
  - The window is always opened with `MicaBackdrop`. Whether it shows is decided by painting the base colour over it or not, so nothing has to be switched while running.
  - The new font's name is added to `look_up_fonts`, or start-up gets slower. Windows 10 gets "Segoe UI" by build number (< 22000), without asking for the list of fonts.
  - Risk Levels: Safe green, Review amber, Expert red, always with the word.

- [ ] **Step 1: Write the failing tests.** `backdrop_only_when_windows_agrees` (both modes, all three settings, builds 17763, 22000, 22621), `text_can_be_read_on_every_surface` (≥ 4.5 for all pairs in the table), `accent_text_can_be_read` for ten accent colours including yellow and white, `selection_can_be_told_from_hover`, `meter_changes_level_at_90_and_95`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.** The old pages stay, in new colours.
- [ ] **Step 4: Run tests, then measure the start** as above: seven starts each, taking turns with 0.1.0.
- [ ] **Step 5: Commit.** `git commit -m "feat(app): new colours, type and the Mica backdrop"`

---

### Task 2: Sidebar and pages that stay

**Files:**
- Create: `src/ui/sidebar.rs`
- Modify: `src/ui/mod.rs`, `src/ui/volume.rs`, `src/ui/settings.rs`, `src/strings.rs`

**Interfaces:**
- `enum Page { Volumes, Volume(String), Settings }` replaces `open: Option<String>` and `settings: Option<…>` in `Shell`.
- `views: HashMap<String, Entity<VolumeView>>` replaces `view`. `update_view` drops each one whose Scan is no longer the session's.
- **Notes:**
  - A Volume in the sidebar: icon by kind (fixed, removable, network), name, and below it the meter with the percentage. While it is scanned, the percentage becomes that of the Scan, and the meter its progress; "Queued" and "Failed" as icon with a tooltip and a spoken name.
  - One that doesn't answer is listed, muted, and can't be opened.
  - The session's stage covers the content area. The sidebar is then disabled, with `aria-disabled`, and Tab skips it.
  - If the drive of the open page is gone, "All Volumes" is shown, as now.
  - Shrunk to icons: width 48, tooltips with name and fill.
  - Only the visible page calls `TreemapView::want`; when a page is hidden its picture is dropped (it lies in graphics memory) and made again on return.
  - Up and Down move through the sidebar, Enter opens. Ctrl+1 is "All Volumes", Ctrl+2 to 9 the Volumes in order. Alt+Left goes back.

- [ ] **Step 1: Write the failing tests.** `sidebar_lists_volumes_with_their_fill`, `click_opens_but_does_not_scan`, `volume_keeps_tab_folder_and_selection`, `actions_go_to_the_volume_that_is_shown`, `a_new_scan_lets_go_of_the_kept_page` (with a `Weak` of the Tree), `sidebar_is_off_during_a_run`, `gone_drive_leads_to_all_volumes`, `sidebar_works_with_the_keyboard`, `narrow_sidebar_has_names`. Move the tests of `back` and `settings-back`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run tests, then the real window** with made-up data.
- [ ] **Step 5: Commit.** `git commit -m "feat(app): a sidebar with all Volumes"`

---

### Task 3: All Volumes

**Files:** Modify `src/ui/start.rs`, `src/strings.rs`

- **Notes:**
  - One row per Volume: icon, name, file system, "88 GiB free of 500 GiB", the meter, one line for the state, and one button at the right. The rows use the full width up to 1100 px.
  - The button is "Scan", "Cancel" or "Open"; "Scan again" is a quiet second one. "Scan all" and "Cancel all" are in the page's heading. No button here has the accent colour, except "Open" of the Volume scanned last.
  - Free space is the bold figure, because that is what people come for.
  - "Restart as administrator" is a `notice` with its reason, below the list. The other-account warning is one above it.
  - Looking for Volumes: three placeholder rows. None found: a sentence and what to try.
  - The state line keeps all it says today, errors in full length.

- [ ] **Step 1: Write the failing tests.** `free_space_is_shown`, `nearly_full_says_so`, `one_accent_button_at_most`, `states_offer_the_right_button` (idle, queued, scanning, ready, failed). The present tests pass.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement, run tests, look at it** with one, four and twelve Volumes, and with a very long label.
- [ ] **Step 4: Commit.** `git commit -m "feat(app): a clearer list of Volumes"`

---

### Task 4: The Volume page and its table

**Files:** Modify `src/ui/volume.rs`, `src/ui/tree_table.rs`, `src/ui/types.rs`, `src/strings.rs`

- **Notes:**
  - Heading: the Volume's name (22 px), one muted line "412 of 500 GiB used · 1.8M entries · MFT Scan, 1.9 s · 1.0 GiB unaccounted" with the explanation behind the last part, and "Scan again" at the right. That replaces four rows of today.
  - Tabs as an underlined `TabBar` with icons; "Clean up" shows how many items are in the plan. The Snapshots plan adds a fourth.
  - Notices (Scan is old, fell back to a Walk Scan, faster as administrator) use `parts::notice`, one line each.
  - `h_resizable` instead of `v_resizable`, 55 : 45 at first, least width 360 for the table and 240 for the treemap; `v_resizable` as now below 820 px.
  - Columns in the order of R68. Widths are kept as "chosen by the user" or "automatic"; automatic Name = what is left, at least 160. The columns that don't fit scroll sideways as now.
  - The bar in "Share of folder" is neutral, 6 px high, and the percentage stays as text. A further hard link has neither.
  - The heavy frame around the table goes. Focus is shown on the selected row (accent, 2 px) and only with the keyboard.
  - The Types tab gets the same bar, and the colour square of each kind.

- [ ] **Step 1: Write the failing tests.** `size_column_is_in_sight_at_every_width` (720 to 2560 px), `dragged_widths_stay`, `extra_link_has_no_bar`, `heading_says_all_that_the_old_one_did`, `tab_shows_the_number_of_picked_items`, `notices_keep_their_buttons`. Present tests of keys, sorting and menus pass unchanged.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run tests, then scroll** through a folder with 100,000 entries at 4K; at least 60 fps.
- [ ] **Step 5: Commit.** `git commit -m "feat(app): table and treemap side by side"`

---

### Task 5: The treemap

**Files:** Modify `crates/space-hunter-core/src/view/treemap.rs`, `src/view/cushion.rs`, `crates/space-hunter-app/src/ui/treemap.rs`, `src/ui/theme.rs`

**Interfaces:**
- `layout(tree, root, width, height, heading: u32, cancel)`: `heading` is the height of a strip in pixels, 0 for none. `CellKind::Heading(NodeId)` is a new kind of cell.
- **Notes:**
  - Only folders directly inside `root` get one, and only from 90 × 60 px (times the scale). The strip is taken off the folder's rectangle before its children are laid out.
  - Every pixel still belongs to exactly one cell. `rect_of(folder)` includes its heading.
  - A heading is flat, in the track colour. Clicking selects the folder, double-clicking goes into it, the menu is the folder's.
  - Name first, then the size if it fits, cut with "…".
  - `HEIGHT` and `SCALE` of the cushions are lowered, and shading may darken a colour by a third at most. The dark "Other" was to become `666d76`; the check said no (3.9 from "Video" with a red-green colour blindness, where 8 is the least), so it stays `505050`. Then the palette check of Plan 4 runs again (every pair, three kinds of colour blindness, both themes), with the shaded colours too. The mockup's palette is not taken over.
  - Labels: white or black by the lightest and darkest shade under them, not by the plain colour.
  - The legend stands above the treemap, wraps, and names the kinds in the order of `FileKind::ALL`.

- [ ] **Step 1: Write the failing tests.** In the core: `every_pixel_has_one_cell` (random trees, heading 0 and 20), `no_heading_on_small_folders`, `heading_zero_changes_nothing` (against today's layout), `areas_inside_a_folder_stay_true`, `shade_is_never_darker_than_two_thirds`. In the app: `heading_selects_its_folder`, `labels_can_be_read_on_their_shade`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Measure** layout and shading at 3840 × 2160 on the bench tree against `main`: at most 10% slower.
- [ ] **Step 5: Commit.** `git commit -m "feat: folder headings and calmer shading in the treemap"`

---

### Task 6: The details panel

**Files:**
- Create: `src/ui/details.rs`
- Modify: `src/ui/volume.rs`, `src/session/jobs.rs`, `src/strings.rs`

- **Notes:**
  - Shown next to the Files and Types tabs; Clean up has its own panel there.
  - What is known at once is drawn at once. The kinds inside a folder are counted by a job (`Slot::Details`), 150 ms after the selection stopped moving, and a late answer for another entry is thrown away. While counting there is a placeholder of the same height, so nothing jumps.
  - The four largest kinds and "Rest" as one bar with names and percentages.
  - The buttons call the same functions as the menu, so an old Scan or a Protected Path is treated here exactly as it is there. "Add to Cleanup Plan" turns to "Remove from Cleanup Plan", and is the page's one accent button.
  - Marks (no access, link, hard link, cloud, compressed) are written out as sentences here.
  - Below 1240 px the panel starts hidden; opening it then puts it in the treemap's place.
  - The path is wrapped at backslashes and never cut.

- [ ] **Step 1: Write the failing tests.** `details_follow_the_selection`, `late_answer_is_dropped`, `buttons_do_what_the_menu_does`, `an_old_scan_adds_nothing` (it says why, as the menu does), `hidden_panel_asks_for_nothing`, `ctrl_i_hides_and_shows`, `narrow_window_starts_without_it`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Measure** counting the kinds of a whole Volume with 1.6 million entries, and holding Down in the table: no frame over 16 ms.
- [ ] **Step 5: Commit.** `git commit -m "feat(app): a panel with details of the selected entry"`

---

### Task 7: Clean up, review and report

**Files:** Modify `src/ui/cleanup.rs`, `src/ui/review.rs`, `src/ui/run.rs`, `src/ui/revert.rs`, `src/strings.rs`

What must still be there afterwards, each with its present test:

- Nothing is ticked at first; "Select all Safe" leaves Custom Rules out (R39).
- What happens to an item (deleted for good, or Recycle Bin) is said before and in the review. The panel's line comes from the plan and never claims "caches" for hand-picked items.
- Each item that needs confirmation has its own tick box, there is no "confirm all", and a changed item loses its confirmation (R40).
- Blocked settings say why. A cleanup that can't be stopped says so.
- The report names what was skipped, failed or not verified, and offers "Scan again" (R41). Closing during a run asks first (R43).

- **Notes:**
  - The table keeps its rows, keys and columns; new are group headings with an icon, `risk_tag`, a right-aligned bold size and 32 px rows. "Unknown" is muted.
  - The Cleanup Plan at the right: one large figure for what is freed at once, a second line for what goes to the Recycle Bin, the items, and "Review and run…" at the bottom, always in sight.
  - Below 960 px the plan shrinks to a bar at the bottom with the figure and the button.
  - Review: one page as now, at most 860 px wide. Items that need confirmation come first, under their own heading with their number.
  - While running: one progress bar, the current item, "Cancel". The report: the large figure, then problems, then everything else folded up. Problems are never folded up.
  - Buttons that delete have the danger colour, not the accent; the harmless one has the focus, as now.

- [ ] **Step 1: Write the failing tests.** `hand_picked_items_are_not_called_caches`, `run_button_is_in_sight_at_720_by_480`, `problems_come_before_successes`, `confirmations_come_first`. Run all present tests of the four files; not one assertion is changed.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Go through one whole cleanup** with made-up data that deletes nothing: choose, review, run, report.
- [ ] **Step 5: Commit.** `git commit -m "feat(app): a clearer Clean up, review and report"`

---

### Task 8: Settings and About

**Files:** Modify `src/ui/settings.rs`, `src/strings.rs`

- **Notes:**
  - Sections "Appearance", "Files", "Protected Paths and rules", "Windows settings that were changed", "About". Each is one raised panel with rows: name left, value or button right.
  - Values that come from `space-hunter.toml` are shown, not edited (R42). The page says once where they can be changed, next to "Open in Notepad".
  - Paths are in a monospaced font with a "Copy" button. Problems in the file keep their line numbers and stand at the top.
  - Leave room for the Snapshots section of the next plan.

- [ ] **Step 1: Write the failing tests.** `nothing_here_looks_editable` (no switch, no text field), `problems_come_first`. Present tests pass.
- [ ] **Step 2: Implement, run tests, look at it.**
- [ ] **Step 3: Commit.** `git commit -m "feat(app): a tidier settings page"`

---

### Task 9: Narrow, large, and everything once

**Files:** Modify `src/app.rs`, `src/ui/mod.rs`, `docs/images/*.png`, `README.md`, `CHANGELOG.md`, `docs/roadmap.md`, the spec

- [ ] **Step 1: Write the failing tests.** `each_page_fits_from_720_by_480`: no button of a page lies outside the window, for all pages at 720, 820, 960, 1240 and 1920 px. `window_is_never_larger_than_the_screen`.
- [ ] **Step 2: Implement** what they find, and the new first size.
- [ ] **Step 3: Look at every page and state** with made-up data: light and dark; light app on dark Windows and the reverse; 100%, 150% and 200%; the accents yellow, grey and magenta; a contrast theme; Narrator through one whole way from Scan to review.
- [ ] **Step 4: Measure** the start (< 400 ms), frames at 4K, memory against 0.1.0, and the `.exe` (< 20 MB).
- [ ] **Step 5: New pictures** for the README, with made-up data only.
- [ ] **Step 6: Write up** the changes in the changelog and spec, and what is still open in the roadmap.
- [ ] **Step 7: Commit.** `git commit -m "docs: the new look"`

## Order

1, 2, then 3 and 4 in either order, then 5, 6, 7, 8, 9. After Task 4 the owner looks at the real window: that is the first point where the new look can be judged as a whole, and changing it is still cheap.

## Done when

- CI passes for x64 and ARM64 and the `fixtures` job.
- The owner has used the new window and likes it.
- No confirmation or warning is missing against 0.1.0 (list in Task 7), checked by someone or something other than who built it.
- Start, frame, memory and size figures are recorded.
- Windows 10 1809 has been looked at, or the roadmap says that it hasn't.

## Not in this plan

A choice of accent colour or density in the app; remembering window size, column widths or the panel (the app writes no settings, R42); own colours for Windows contrast themes; search; animation beyond what gpui-component does by itself; a new icon; other languages; the "What grew" tab, which comes with the Snapshots plan.
