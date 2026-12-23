# "New" theme: build plan

A third look in Settings > Themes, called **New**. The owner approved the
mockups in this folder. **Classic stays the default. Classic and Y2K must not
change by a single pixel**, apart from the Settings > Themes tab gaining a card.

Targets, in order of importance:

- `home.jpg` / `preview-home.html`: use **design A only** ("quiet black frame"). Ignore B and C, they were rejected.
- `artist.jpg` / `preview-artist.html`: artist page, its scrolled state, and the search dropdown.
- `search.jpg` / `preview-search.html`: search results page.

The HTML files are clickable and hold the exact CSS values (class `.A`). The
songs and covers are invented. Page contents stay what Sonder shows today: do
not add, remove or reorder features. (Example: the mockup's Play button on the
search page's Top result does not exist in the app. Leave it out.)

## The idea

One near-black **frame** holds the brand, sidebar, search bar, account and
player, with no lines or colour steps between them. The page sits inside it in
its own rounded **card**. Buttons are soft neutral gradients. No striped rows.

## 1. Plumbing

- `ThemeStyle::New` in `src/storage.rs`, stored as `new`. Follow `Y2k` end to end. Unknown values still read as Classic. Extend the existing storage tests.
- `CadencePalette::new_look()` beside `y2k()`.
- New module `src/app/new_look.rs` with this theme's palettes, materials, sizes and corner painting. Views call it and hold no colour values of their own. Reuse or share generic helpers from `y2k.rs` (vertical gradient, shadow, path code) instead of copying them.
- `appearance.rs`: today everything that is not Classic registers the Y2K fonts and loses the chosen selection colour. New uses **Inter**, registers no fonts, and keeps the user's **selection colour** setting. Project New's palette on the component library too (switch, slider, input, select).
- Audit every `palette.y2k()` / `!palette.y2k()` and `ThemeStyle::` use. New must land on the right side of each.

## 2. Palette and materials

Dark (exact, approved):

| Role | Value |
|---|---|
| canvas (the frame) | 0B0B0C |
| surface (the card) | 1F1F21 |
| card / tile, hover | 29292C, 333337 |
| text_primary / text / text_muted | F5F3EF / D5D1CB / A09D99 |
| primary button | gradient FFFFFF to C9C5BE, text 171717, inset 0 1 0 FFFFFF, drop 0 2 6 000000 35% |
| secondary button | gradient 434348 to 2B2B2F, text F5F3EF, inset 0 1 0 FFFFFF 18%, drop 0 1 4 000000 30% |
| selected sidebar row | gradient 343438 to 222225, inset 0 1 0 FFFFFF 14%, drop 0 1 3 000000 30% |
| search field | 1F1F22, 1px edge FFFFFF 10%, faint inset shadow; focused: 1.5px A8A5A1 |
| slider track / fill | 38383C / gradient C9C5BE to FFFFFF |
| menus, dropdown, dialogs | gradient 313135 to 29292C, 1px FFFFFF 11%, drop 0 18 44 000000 65%, radius 18 |
| row hover / playing row | FFFFFF 8% / FFFFFF 11% |

Light (not drawn in the mockup, so derive it with the same logic and check it by eye):
frame E9E7E3, card FFFFFF, tile F3F1ED / hover EAE7E1, text 171717 / 494440 /
6B6865, primary gradient 3C3C40 to 171717 with white text and a FFFFFF 20% top
line, secondary gradient FFFFFF to ECE9E4 with a 1px 000000 10% edge, selected
row like the secondary button, menus white with a soft shadow. Small text needs
4.5:1 contrast in both.

Materials: **primary**, **secondary**, **selected**, **field**, **menu**.

- Hover is a small lightness step. Pressed uses the app's existing press feedback plus a flatter gradient. GPUI has no element scaling.
- The keyboard focus ring joins the material's shadows and stays visible.
- Apply through the shared helpers in `components.rs` first (`pill`, `icon_pill`, `pending_pill`, `play_circle`, `settings_button`, `outlined_icon_button`, `icon_button`, `glass_frame`, `glass_search_frame`, `text_field_frame`, `solid_menu_surface`, dialogs), then one-off places. Plain icon buttons in the player (shuffle, next, heart...) stay flat glyphs with a hover circle, as in the mockup.
- "Show all" on Home and similar flat text links in a section heading become a small secondary button. "Show more" on the artist page stays text.

GPUI facts: gradients have 2 stops, inset shadows work, no element blur, scale or
rotation, and `overflow_hidden` clips to a **square**. Use
`.claude/skills/gpui-feasibility` for anything doubtful.

## 3. Layout (`workspace.rs`)

```
root (frame colour)
├ row
│ ├ sidebar (no background, no border line)
│ └ column
│   ├ toolbar (in the frame, on every page, never over the page)
│   └ card (radius 20, 12px margin on the right)
│     └ page, queue drawer, lyrics panel
├ lyrics strip
└ player bar (in the frame, no top line, same layout as Classic)
```

- **The card's corners.** Pages paint square backgrounds, so paint four corner caps in the frame colour on top (see `paint_sheet_corners` in `y2k.rs`). They must cover page, artist backdrop, cover wash, queue and lyrics panel, and must not take clicks. Menus and popovers paint above them.
- **Toolbar out of the page.** Artist, album and playlist pages today float the toolbar over their colour, and pad their content by `TOOLBAR_HEIGHT` to clear it. In New the toolbar is in the frame, so remove that padding, the toolbar scrim (`components::toolbar_scrim`, and the band in `artist_header.rs`) and any scroll or sticky-header arithmetic that assumes it. Use one shared helper for "how much toolbar overlaps the page" (0 in New) rather than scattered branches. The cover wash and artist backdrop start at the card's top edge and never reach the frame.
- **Artist name docking.** On scroll the small picture and name fade in beside the account, now in the frame. `ArtistHeader` draws in page coordinates, clipped to the page, so the dock must be drawn by the toolbar (or above it) in New. Keep one source of progress, no extra timers.
- Now playing, onboarding, mini player: palette and materials only; keep their layouts. The lyrics page fills the card.
- Search field starts exactly at the card's left edge region, as below, and the dropdown lines up with the search field.
- Check `PAGE_CHROME` in `home.rs` and other places that use the window width for column maths.
- Leave the Windows system title bar alone.

## 4. The back arrow must not move the search bar

The owner's one complaint: opening an artist adds the back arrow and pushes the
search bar to the right.

**Fix (New only):** the arrow has a **permanent place** at the left of the search bar,
on every page. With somewhere to go back to, it is a normal secondary round
button. With nowhere to go, it stays visible at about 35% opacity, is flat, takes no
clicks, no hover, no Tab stop, and is marked disabled for accessibility if GPUI
offers it. The search field therefore has the same x position on every page. Settings and What's new
titles start at that same x. Same id (`detail-back`) and same action. Do not
animate the slot; a short opacity fade is fine.

The arrow's left edge lines up with the card's left edge.

Add an interaction test: the search field's bounds are identical on Home, an
album and an artist, and pressing the arrow on Home does nothing.

## 5. No stripes

New never draws striped rows, whatever the two stripe settings say, and the stored
settings are kept for the other themes. While New is on, replace the stripe rows in Settings with
one line, in the way Y2K replaces "Selection color": "New has no striped rows."

## 6. Settings > Themes

A third card: name **New**, line "A quiet frame around your music", order Classic,
New, Y2K. It has a live miniature like the others (`y2k::sample`): black frame,
search bar, rounded page card, gradient play button. Three cards must wrap well at
narrow widths and at 130% zoom.

## 7. Checks

1. On the untouched commit, record references for **both** Classic (`CADENCE_UI_BASELINE=<scratch>/classic cargo test --test ui_rendering --locked -- --record`) and Y2K (`--y2k-preview`). Afterwards both must be identical except Settings > Themes and What's new.
2. Generalise the `--y2k-preview` harness so it can also render New (for example `--new-preview` to `target/new-review`), sharing the code.
3. Render **every** scene in New, dark and light, at 1280 and 900, plus 720 wide and zoom 130 for the main ones. **Open the images and look at them** next to the mockups. Fix what looks wrong: square corners, leftover lines, colour steps in the frame, gaps where the toolbar was, unreadable text, overlaps, clipped shadows.
4. Tests: storage round trip; switching New to Classic restores the look; no stripes in New; the arrow test; New asks for no animation frames when idle.
5. `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --locked` (the baseline pixel comparison may differ on this Mac; judge it by step 1).

## 8. Version

Bump `Cargo.toml` and `Cargo.lock` to **0.8.113** and add it at the top of
`src/app/whats_new.rs` (Dec 23, 2026), one plain sentence, tag New: a "New" theme in Settings,
Themes, with a black frame around a rounded page, soft gradient buttons and a search bar that stays put; off until you turn it on.

## Out of scope

New features, coloured buttons, changing the default theme, Mac baseline images.
