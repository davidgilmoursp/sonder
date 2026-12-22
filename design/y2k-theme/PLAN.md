# Y2K theme: build plan

An optional look for Sonder, chosen in Settings. **Classic stays the default and
must not change by a single pixel** outside the new Settings tab.

Look at these first:

- `dark-home.jpg`, `dark-liked-queue.jpg`, `dark-album-lyrics-mini.jpg`: the target. The owner approved this dark version.
- `light-home.jpg`: the light version.
- `preview.html`: the same thing, clickable. All CSS values are in it (`data-c=bondi`, `.dark`).

The preview is the target for materials, type and shapes. Page contents stay
what Sonder shows today: do not add, remove or reorder features.

## 1. Settings: a Themes tab

- `ThemeStyle { #[default] Classic, Y2k }` in `src/storage.rs`, next to `ThemePreference`, in `AppPreferences`. Preference key `theme_style`, values `classic` / `y2k`; missing or unknown reads as Classic. Follow the path `ThemePreference` takes end to end: load, `set_*`, `services.rs`, `SettingsEvent`, `workspace.rs`, `Appearance`.
- It is independent of System / Light / Dark. Y2K has both a dark and a light palette. Choosing a theme never changes that preference.
- New `SettingsTab::Themes`, right after General. Heading "Themes", line "Change how Sonder looks. Everything works the same."
- Two large cards side by side (stacked when narrow): **Classic** ("Sonder as you know it") and **Y2K** ("Glossy, blue and a little shiny").
- Each card holds a small live example of its theme, about 16:9, **drawn from GPUI elements, not a bitmap**: a sidebar with a selected row, a page with two shortcut tiles and three covers, and a player bar. The Y2K one shows the tab flowing into the page, the pill with the cover popping out, the round dial and the glossy play button. Covers are simple gradients. Each example uses its own theme's palette in the current light/dark mode, whichever theme is active, so both can be compared at once. No text in the example smaller than readable; use bars instead of fake words.
- The card is a real button: keyboard focus ring, `aria_selected`, a check mark and "On" when chosen. Clicking applies at once in every open window, with no restart.
- While Y2K is on, General's "Selection color" row is replaced by one line: "Y2K uses its own selection color." The stored choice is kept for Classic.

## 2. Palette and materials

- Add `style: ThemeStyle` and `dark: bool` to `CadencePalette`, plus `y2k()` returning bool. Every view already receives the palette, so this is how code branches. Replace the comparisons with `DARK.canvas` / `LIGHT.canvas` (`profile.rs:429`, `components.rs:598`, `home.rs:585`, `settings.rs:1050`, `whats_new.rs:1575`) with `palette.dark`.
- Add accent roles: `accent`, `accent_bottom`, `accent_edge`, `accent_glyph`, `accent_text`. In Classic they equal what is drawn today (`text_primary`, `text_primary`, `text_primary`, `on_accent`, `text_primary`).
- New module `src/app/y2k.rs` holds all Y2K materials, shapes and sizes. Views call it; they do not contain colour values.

| Role | Dark | Light |
|---|---|---|
| canvas (tray behind everything) | 070F14 | CFE2ED |
| surface (the sheet) | 1B242A | F5FAFD |
| pearl top / bottom | 3F4950 / 222D34 | FFFFFF / E6F2FA |
| pearl glow, inset along the bottom | 315265 at 55% | ABD8F3 at 60% |
| pearl top shine, inset | FFFFFF at 20% | FFFFFF at 95% |
| edge, 1px | 000101 at 90% | 455864 at 42% |
| hairline | E2F1FA at 13% | 455864 at 20% |
| well (search, grooves) | 0B1317 | D2E1EA |
| well inner shadow | 000000 at 60% | 253E4D at 28% |
| drop shadow | 000000 at 38% | 153F55 at 16% |
| text_primary / text / text_muted | F1F6F9 / BBC6CD / 93A1A9 | 0D181E / 3D4D56 / 4B5B65 |
| accent_text | 53BDDF | 007AA0 |
| accent wash | 053F4E | CBF3FF |

Accent in both: top 00B6E1, bottom 71CCEB, edge 0081B4, glyph 002F47.

On `pearl` use `text`, not `text_muted`, for small dark-mode labels (muted is only 3.5:1 there). Aim for 4.5:1 on small text everywhere.

Materials:

- **pearl**: 2-stop vertical gradient; 1px edge; shadows: inset 0 2 2 shine, inset 0 -8 14 -4 glow, drop 0 3 8. Used for secondary buttons, cards, tiles, the selected song row, menus and dialogs.
- **candy**: 2-stop accent gradient; 1.5px accent edge; shadows: inset 0 3 5 white 50%, inset 0 -5 9 white 28%, drop 0 4 10 accent 32%. Used for Play, primary pills, the New badge, fills of sliders and switches. Glyph and text on it: `accent_glyph`.
- **well**: flat fill, inset 0 2 4 well shadow. Used for search, slider tracks, text fields.
- Hover: a small lightness change. Pressed: swap the top shine for an inset shadow, so it looks pushed in. No scaling.
- Keep the focus ring visible: combine it with the material's shadows instead of replacing them.

GPUI facts: gradients have 2 stops only; inset shadows work on Mac and Windows; no blur, no scale or rotate on elements, no text shadow; `overflow_hidden` clips to a square, so round the element that paints. More in `.claude/skills/gpui-feasibility/references/known-limits.md`.

Apply through the shared helpers in `components.rs` first (`pill`, `icon_pill`, `pending_pill`, `play_circle`, `settings_button`, `outlined_icon_button`, `icon_button`, `glass_frame`, `text_field_frame`, `solid_menu_surface`, `page_title`, artwork radius), then the one-off places (`grep -rn "bg(rgb(palette.text_primary))" src/app` lists 20). Project the palette onto the component library theme in `appearance.rs` too, so switches, sliders, selects and inputs match.

## 3. Fonts

`assets/fonts/y2k/` has ready-made static cuts (made by `make-fonts.py`):

| Family name | Weights | Use |
|---|---|---|
| `Archivo Y2K` | 500, 600, 700 | everything |
| `Archivo Y2K Wide` | 700 | page titles, section headings, selected sidebar row, brand |
| `Archivo Y2K Narrow` | 600 | times and the dial |

- Embed them, but register them the first time Y2K is used, not at launch. Classic must not pay for them.
- Three places set `font_family("Inter")` (`workspace.rs:811`, `mini_player.rs:322`, `onboarding.rs:128`); read the family from the theme.
- Wide text can overflow. Check titles at 70% and 130% zoom and in the narrow window.
- Add the Archivo licence to `THIRD_PARTY_NOTICES.md` and to whatever `scripts/package-windows.ps1` ships for Inter.

## 4. Window layout in Y2K

Classic keeps its element tree exactly. Y2K uses a second arrangement in `workspace.rs`:

```
root (canvas colour)
└ row
  ├ sidebar (no background of its own)
  └ sheet column (flex_1, small margin right and bottom, radius 28)
    ├ row: page body, queue drawer, lyrics panel
    ├ lyrics strip
    └ player pill (in the flow, inside margins, not floating over the page)
```

- **Player in the flow.** The page ends above the pill, so no page needs extra bottom padding. Only the cover rises above the pill's top edge, over the page (use `deferred` or paint order; it must not steal clicks from the page beyond its own bounds).
- **Sheet outline and tab** are one path, painted by a `canvas` behind the sidebar and page. The selected sidebar row writes its bounds to an `Rc<Cell<Option<Bounds<Pixels>>>>` in prepaint; the outline's paint closure reads it, which is always after prepaint. The path maths, with the shoulder and end curves, is `tab.draw()` in `preview.html`. Fill `surface`, stroke edge.
- **Page corners.** Every page paints its own square background, so paint four corner caps over the page in `canvas` colour and redraw the arcs. This is why canvas and surface are flat colours here even though the preview has a faint gradient.
- **Tab rows:** the library rows and What's new. A selected playlist or album in the scrolling list gets a pearl capsule instead. With no row selected (album or artist opened from elsewhere) there is no tab.
- **Collapsed rail:** the tab wraps the icon. It must follow the sidebar's width spring.
- **Tab motion:** slides between rows with the spring in `src/app/motion.rs`, about 240 ms, no bounce. Reduced motion snaps. No animation frames when idle.
- macOS: keep clear of the traffic lights. Windows has a separate native title bar above; leave it.

**Player pill** (about 92px tall, radius full, pearl), left to right as in the image: cover about 118px rising out of the top, title and artist, heart, shuffle, previous, Play (68px candy), next, repeat, seek groove, time dial (68px), lyrics, queue, mini player, volume. Same buttons, ids, tooltips, skip card and behaviour as `player_bar.rs`; share the logic, do not copy it.

- **Dial:** 270 degree arc with the gap at the bottom, drawn with `PathBuilder`; shows time left; click toggles time left / time played. In memory only, no new preference. It repaints with the existing clock, with no extra timer.
- **Width.** `uses_compact_player_layout` and `compact_progress_slider_width` take the window width. In Y2K pass the pill's real width (window minus sidebar and margins). When tight, drop in this order: volume slider, mini player button, seek groove. Never let controls overlap at the 720px minimum.
- **Trap: volume drag.** `player.rs::drag_volume` works out the slider's place from the window width and `VOLUME_SLIDER_RIGHT_INSET`. That is wrong once the bar moves. Record the slider's real bounds (as `scrubber` does with `track_bounds`) and use them; keep Classic's result identical. Add a test.
- `Home` works out its columns from the window width less `PAGE_CHROME`; check it still fits.

**Mini player** and **sign-in window**: palette, fonts, pearl and candy only. Keep their layout.

## 5. Order of work

1. Record Classic references on the untouched commit: `CADENCE_UI_BASELINE=/tmp/classic-ref cargo test --test ui_rendering --locked -- --record`.
2. Preference, palette, fonts, Themes tab. Commit.
3. Materials in the shared helpers, then one-off places. Commit.
4. Sheet, tab, pill, dial. Commit.
5. Go through every page in Y2K. Commit.

## 6. Checks

- `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- **Classic is unchanged:** compare against step 1's references. Only Settings scenes may differ (one more tab), and What's new once the version changes.
- Add Y2K scenes to `src/app/test_support/rendering.rs`: home, liked songs, album, artist, queue open, lyrics, settings themes, now playing, collapsed sidebar, search dropdown, track menu, a dialog. Both appearances, regular and compact widths. **Open the images and look at them** beside the references; fix what looks wrong. Do not accept them into `tests/visual/baseline`: that is only done on the CI platform, and the owner does not want releases to wait on it.
- Unit tests: a new install is Classic; an unknown value is Classic; the choice survives a reload; switching back restores Classic's palette; volume drag at both layouts.
- Idle Y2K must not request animation frames while paused.
- Windows compile and tests: `gh workflow run windows.yml -R parentless/sonder --ref y2k-theme` (that workflow never publishes).

## 7. Release

- Bump `Cargo.toml` and `Cargo.lock` from 0.8.111 to 0.8.112, and add the entry at the top of `src/app/whats_new.rs` in its plain style: a Themes tab in Settings with an optional Y2K look, off by default.
- Commit style: `Release 0.8.112: ...`, matching the log.
- `scripts/ship.sh --main` publishes. The Mac CI check compares pixels and is allowed to be red; do not wait on it or chase it. The **Windows release** run must succeed and the GitHub release `v0.8.112` must be published with its files.

## Out of scope

The bigger "Sonder rethought" ideas (deck, clock queue, Calmer / Louder, one Library), other colours, and any feature change.
