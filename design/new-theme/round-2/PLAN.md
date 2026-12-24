# New theme, round 2: build plan

Four changes to the **New** theme only. **Classic and Y2K must not change by a
pixel or a behaviour**, and neither may New on macOS for part 4.

Approved mockup: `before-after.html` in this folder. Build only the "After" of
section 1 (queue card), section 4 (artist Play), and the sidebar that every
"After" picture shows. Sections 2 (album) and 3 (Home tiles) were NOT chosen:
leave those pages alone. The songs and covers are invented.

Read first: `../PLAN.md`, `src/app/new_look.rs`, `src/app/workspace.rs` (render),
`chrome.rs`, `sidebar.rs`, `.claude/skills/gpui-feasibility/SKILL.md` and its
`references/known-limits.md`.

## 1. The queue is its own card

- Two cards side by side in the frame, 12px (`CARD_MARGIN`) apart: page, then queue. Queue card: 22rem wide, radius 20, surface colour, no border line, no shadow, same height as the page card. Each card has its own `card_corners`.
- Title 30px, Close at the right, "Now playing", then the list, as in the mockup but with what the queue shows today. Add no features.
- **The page gets narrower and re-lays out.** Many places take the *window* width to choose a layout (`is_compact_content_layout`, `PAGE_CHROME` in `home.rs`, `track_list.rs`, artist shelves, search, settings, lyrics page). Give them one shared "width available to the page" helper that knows the queue card is there. No cut-off columns, no sideways overflow. The Album column may drop or truncate with an ellipsis; Time always shows.
- **Not enough room:** when the page card would be under 35rem, fall back to today's drawer over the page. Take the collapsed/expanded sidebar into account. Resizing the window across the limit while the queue is open must be clean.
- **Motion:** never animate the page's width. The page re-lays out once, and the queue card fades in (existing `PANEL_ENTER` timing) inside its slot. On close the card goes and the page re-lays out once. Reduced motion snaps. The page's scroll position survives opening and closing.
- Escape, focus, the player's queue button, "queue and lyrics panel share the right edge" and track menus keep working. The lyrics panel stays as it is.

## 2. Play and Shuffle on the artist page

- Under the name and the monthly listeners line: a primary pill "Play" (48px high, play glyph) and a 48px round secondary Shuffle button. Same materials as the rest of New. The name block moves up so that name, listeners and buttons sit beside the portrait, buttons near its bottom edge; keep the free line for listeners so nothing jumps when it arrives. The portrait stays 240px.
- Play: plays the artist's popular songs from the first one, the **full** loaded list, not only the rows showing. Shuffle: turns shuffle on and starts the same list at a random song. Use the paths the album page and the player already have.
- While popular songs load, both are disabled at reduced opacity and hold their place; if there are none, hide them. Tooltips, aria labels, keyboard focus.
- They scroll and fade with the big identity and take no clicks once faded. Header math (`DOCK_DISTANCE`, dock progress) still lines up. Check long names and 720px windows.

## 3. Sidebar

Expanded:
- No "Library" label. Rows: Home, Liked Songs, Recently played (and Local Files or anything else that is there today, but not Playlists).
- **One "Playlists" heading** that opens the Playlists page (small chevron after the word, hover state, marked when that page is open), with a **+** button at its right end that makes a new playlist (tooltip "Create playlist"). The dashed Create button goes, except when the listener has no playlists.
- **What's new leaves the sidebar** for the account menu, between Settings and Logout, with the sparkle icon and the "New" badge while unseen. While unseen, a small dot sits on the avatar's top right edge (frame-coloured ring round it), and the avatar's aria label says so. Both clear when the page is opened, however it is opened. The playlists get the freed height. Other footer content (for example an update card) stays.
- **Collapse button:** a new "panel" icon (`assets/icons/cadence/`, same stroke style: rounded rectangle with a line near its left side), not a chevron. Only this icon toggles the expanded sidebar now; the mark and name do nothing (they are drag space on Windows, see 4).
- Collapsed rail: clicking the mark expands it. The rail keeps an icon for Playlists and a + as today. The glide between the two states stays smooth, with nothing popping.

## 4. Windows: no second title bar

Today Windows draws its own title bar above Sonder's top row. In New, remove the
system bar and put minimise, maximise/restore and close in Sonder's own top row.
Classic and Y2K keep the normal Windows bar. macOS is unchanged. Only the main
window: onboarding and the mini player keep theirs.

**Native side** (`vendor/gpui-pre-windows`, record it in `CADENCE_PATCH.md`):
- `hide_title_bar` is fixed at window creation. Make it a `Cell<bool>` that a registered window message can change (`RegisterWindowMessageW`, a Sonder-specific name). The handler sets the cell, calls `SetWindowPos` with `SWP_FRAMECHANGED` (no move, size, z-order or activation), refreshes `border_offset`, and makes sure the renderer and GPUI get the new client size even if Windows sends no `WM_SIZE`.
- Sonder sends it with **PostMessageW, never SendMessageW**: a sent message re-enters GPUI while the app is borrowed. `raw-window-handle` and `windows-sys` are already dependencies.
- On open, `appears_transparent` is true on Windows if New is the saved theme, so there is no flash. On a theme change post the message, so it switches live with no restart.
- Keep: resize from all edges and corners, Aero snap, Windows 11 snap layouts when hovering maximise (it needs `HTMAXBUTTON`), rounded window corners and shadow, a maximised window neither cut off at the top nor covering an auto-hide taskbar, moving between monitors of different scaling, saved size and position.

**Sonder side:**
- Three controls at the window's **top right corner**, in the 72px toolbar row. Each cell is 46px wide, runs the full 72px height and reaches the window's top edge, and close reaches the right edge, so throwing the mouse into the corner closes. The glyph (10px thin line, Windows style: line, square, overlapping squares when maximised, cross) and its hover shape (36px rounded) are centred on the same line as search and avatar. Hover: the frame's soft veil; close: C42B1C with a white glyph. Dimmed when the window is inactive. The avatar sits to their left with a 12px gap.
- Use `window_control_area(Min | Max | Close)` for hits. Give them ids, aria labels and no tab stop.
- **Drag space:** all empty parts of the toolbar row, and the sidebar's top strip including mark and name when expanded. Double-click maximises, right-click shows the system menu (Windows does both for `HTCAPTION`; verify).
- **GPUI trap:** the hit test returns the *first painted* control area whose hitbox is in `mouse_hit_test.ids`, and ids include everything not occluded. So make Drag a separate absolute layer painted first, and `.occlude()` every interactive thing over it (search, back, avatar, artist dock, sidebar toggle, the three controls), or clicks turn into window drags. Dropdowns and menus must also block it.
- **Controls stay usable under every scrim and dialog**, as the system bar's would: draw them in the workspace root above those layers; the toolbar only reserves their space.
- Notices, the update card, launch intro, docked artist name, account menu and search dropdown must not collide with the controls at 720, 900, 1280 and 1620 wide, or at 130% zoom. Search shrinks first.
- Close goes through the same path as the system button (`on_window_should_close`, tray behaviour).
- Put "does the main window have Sonder's own controls" in one function: Windows and New. Tests and preview renders can force it on, so the Mac can render it.

## 5. Checks

- Interaction tests (Mac, forced where needed): queue beside/overlay by width; page not cut; artist Play and Shuffle start the right list; Playlists heading and +; What's new from the account menu clears dot and badge; controls present only when they should be; search, back and avatar are not drag areas while the gap is.
- Preview renders of New in dark and light, at 720, 900, 1280, 1620 and 1280 with 130% zoom: Home, Liked Songs with queue, artist top/docked/long name/loading, album, search dropdown, account menu, dialog open, sidebar collapsed, settings; with the Windows controls forced on. **Look at the images**, compare with the mockup and fix what is off.
- Classic and Y2K: compare all renders with those made before your first change (record them first). Zero differences expected, apart from What's new content and the version number.
- `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. `ui_rendering` baselines are not chased.
- **Real Windows check.** The Mac cannot compile the Windows code. Add a Windows-only smoke test (or example plus workflow step in `windows.yml`) that opens a real main-like window, posts the message both ways, and asserts: client rect equals window rect at the top when hidden, caption returns when shown, and `WM_NCHITTEST` gives HTCAPTION, HTMINBUTTON, HTMAXBUTTON, HTCLOSE, HTCLIENT and HTTOP at the right points, normal and maximised. If the runner cannot open a window, say so plainly and keep what does work. Also upload a screenshot if it can take one.

## 6. Finish

- What's new entry for 0.8.114 in the usual plain style; version 0.8.114 in Cargo.toml and Cargo.lock; add what you learned to `known-limits.md`.
- Commit on `new-theme` in sensible steps, ending messages with `Co-Authored-By: Claude Code <noreply@anthropic.com>`.
- You may push the `new-theme` branch and run `gh workflow run windows.yml -R parentless/sonder --ref new-theme`. **Never push `main`, tag or release**: the owner's agent does that after review. Do not wait for Mac CI.
- Never use bd/Beads. No personal details in anything sent out.
