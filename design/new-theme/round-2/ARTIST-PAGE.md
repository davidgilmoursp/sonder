# New theme, round 2, part 5: the artist page

Joins **0.8.114**. New theme only; Classic and Y2K stay pixel-identical. Do this
after parts 1 to 4 of `PLAN.md`. It replaces that plan's rule that the artist
portrait stays 240px and its line about header math; Play and Shuffle keep their
behaviour and move into this header.

The approved mockup is not in the repository, because it holds real artist
photos (keep it that way, the repository is public). Its location is in the
hand-over message, with the script that prepared its photo.
Never commit artist photos or renders containing them; tests use made-up images.

## Look (sizes at 1280px, page card 1036px wide)

- **Photo across the whole top of the card.** No square portrait any more. Header 452px of layout; the photo layer is 520px tall and fades out under the "Popular" heading.
- The photo is **about 66% of the card's width, pinned to the right**, height from its own proportions, cropped with the top 20% of its scaled height above the card's edge (clamped so it always fills). So a centred person lands right of the middle.
- **The left third continues the photo:** its leftmost 12%, mirrored, stretched over the gap and strongly blurred, with the blur easing in across the join so that no line shows. No line, step or banding at the join or at the bottom.
- **Page colour: a dark version of the photo's main colour, all the way down the page**, replacing the gray card on this page. Start from the existing `dominant_colour`; keep the hue and set lightness and chroma in OKLCH: about L 0.39 for the wash behind the name, about L 0.28 for the page, chroma capped near 0.09. Targets: blue 569ae3 gives 1f4776 / 10263f to 163458; yellow b2a945 gives 4d491a / 24220b. A colourless photo gives a neutral dark gray.
- A soft wash of the lighter tone lies over the left half so that text always reads, strongest behind the name.
- Bottom left, 32px in: the name (white, semibold, 96px; over 10 letters 72px, up to two lines, max 430px wide; still too long steps down to 56px, then an ellipsis), listeners line, Play and Shuffle. A lone long word must not break mid-word or run onto a face without the wash. Keep the free line for listeners so nothing jumps.
- Below: Popular, Discography and the rest as today, on the page colour. Muted text, dividers, row hover, playing row, chips, buttons, scrollbar and placeholders must suit the tint: small text at least 4.5:1 for any artist colour (test extremes: white, yellow, red, black photos). The page card's corners and the black frame are untouched, and the tint never reaches the queue card.

## Remove the disappearing effect on scroll

- In New, the photo, name, listeners and buttons **just scroll away with the page**. No fade, no shift, no shrinking tied to scrolling, and never two copies crossfading. Build them as ordinary content of the page's first list item, not the `ArtistHeader` overlay, so buttons, clicks and wheel work naturally. Delete the New-only code this leaves unused; Classic and Y2K keep theirs.
- The small picture and name in the top bar stay for finding your place, but only appear once the big name has fully left the view (short 120ms fade; reduced motion snaps).

## Behaviour

- **Loading:** neutral card with quiet placeholders; when photo and colour are ready they fade in once (200ms), together, with no layout change. Moving between artists never shows the last artist's photo or colour. No photo or a failed one: neutral card, same layout.
- The setting that turns cover colours off (`cover_gradient`) also gives the neutral page here. The photo stays.
- **Light mode:** same layout with a very light tint of the colour (about L 0.94, low chroma) and dark text, the wash light too. Check it by eye.
- **Widths:** the photo is `min(66% of the card, 1.75 x header height)`, and on big windows the header may grow to about 600px, so on a very wide window a face is not cropped away; the continuation fills the rest. In a narrow card (720px window, or beside the queue card) the photo may pass under the name with a stronger wash; no overflow. Check 720, 900, 1280, 1620, 2560 and 130% zoom, with and without the queue card.
- **Cost:** prepare the image once per artist on the background executor, never per frame or per resize step. Keep the blurred continuation small (about 160px, stretched) and the photo at its source size, both in the bounded image cache. The page is drawn by one background colour, images and two-stop gradients. GPUI cannot blur or mask elements: bake the side fade into the prepared image's alpha, and use a solid page colour so the bottom fade is a plain gradient to it.
- Ask for the largest picture Spotify already gives us. No new endpoints.

## Checks

As in `PLAN.md` section 5, plus: renders with a centred face-like test picture, a bright one, a black-and-white one, a very long name, no picture, loading; scrolled a little, half and far; a test that header opacity never changes with scroll; a test that the docked name shows only after the big name has left; a colour test over many hues for contrast. Add a line to the 0.8.114 What's new entry.
