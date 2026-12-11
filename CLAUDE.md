# Tonearm

## Names

- Cross-device control is only ever called "Tonearm Connect"; a shared
  listening session is a "Party".
- The two apps are the "Windows build" and the "Android build".
- Code and comments credit the original source of borrowed ideas, never a
  third-party client built on them, and describe a design by its effect,
  never by the product it was seen in.

## UI

- Build from the shared components (sheets, overlays, shapes, rows) rather
  than hand-made ones; a hook refuses hand-made overlays.
- A loading state never moves other elements on the page.
- Everything on a page lines up on one edge: text, art and filled boxes
  start exactly on it, and only a hover fill reaches past. On Windows, place
  page rows from the `Edge` global in ui/app.slint, never with a number of
  their own; the UI crate's build refuses a row placed by hand.
- Tappable text keeps its normal look.
- Settings' first page shows each page's icon and name alone, never a line
  under it: its rows are `SettingsPageRow`, which has no subtitle, and both
  apps' builds refuse a subtitle or any other row there.
- Slint's Skia renderer snaps anything only moved (no rotation or scale) to
  whole pixels, so slow movement steps; `transform-rotation: 0.01deg` lets it
  draw between pixels.

## Comments

Size a comment to the change: a one-line fix gets at most a one-line comment
saying why, or none when the code is clear. Longer comments belong to new
functions, components and non-obvious logic.
