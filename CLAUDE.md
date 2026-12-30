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
- Before building anything new, find the shared pieces it is made of, and build
  from those from the start, not merged in afterwards. The Windows build's are
  listed in crates/tonearm-ui/components.txt, and its build refuses a new one
  that isn't there. Each is in the ui file for its kind (ui/overlays.slint,
  ui/rows.slint); ui/app.slint holds the windows alone.
- A shared component that lacks a form (upright, opened on hover) gets it as a
  setting of its own, never a copy beside it. The same goes for functions.
- A loading state never moves other elements on the page.
- On Windows a page, row or card draws its own loading look: the real
  component with `bones` set, its made-up words laid out by `Words`
  (src/bones.rs, `Blank` in ui/loading.slint). The UI crate's build refuses a
  component made to stand in for another. A picture is a Bone until it shows,
  and every request for one ends in a picture or a stand-in.
- Everything on a page lines up on one edge: text, art and filled boxes
  start exactly on it, and only a hover fill reaches past. A row's hover does
  so at the left only: at the right it ends on the edge, in line with the
  heading's buttons. On Windows, place page rows from the `Edge` global in
  ui/look.slint (`row-x`, `row-width`), never with a number of their own; the
  UI crate's build refuses a row placed by hand.
- An overlay has one edge, `Edge.overlay`, at both sides: its title, fields,
  art, words, ticks and buttons all start or end on it, and only a row's hover
  reaches past. A row with a hover goes in an `OverlayRow`, which does that;
  the UI crate's build refuses one outside it, or an overlay with an edge of
  its own.
- On Windows a heading with buttons is `Heading`, large or small, and its
  buttons are small `PillButton`s. A button with words always shows its box,
  but for one in a card's heading (`CardHeader`), the card being a box
  already; an icon's shows only under the mouse.
- Slint centres an element given a width but no `x`, or a height but no
  `y`. Give each its place, or mark one meant to be centred `// centred` on
  its size line; the UI crate's build refuses any other.
- Tappable text keeps its normal look.
- Settings' first page shows each page's icon and name alone, never a line
  under it: its rows are `SettingsPageRow`, which has no subtitle, and both
  apps' builds refuse a subtitle or any other row there.
- Slint's Skia renderer snaps anything only moved (no rotation or scale) to
  whole pixels, so slow movement steps; `transform-rotation: 0.01deg` lets
  shapes and pictures draw between pixels. Text needs `Glide.turn`: at 0.01deg
  Skia still snaps it up and down. Pages scroll by whole pixels instead
  (`Whole` in src/wheel.rs), so everything on them moves together.

## Comments

Size a comment to the change: a one-line fix gets at most a one-line comment
saying why, or none when the code is clear. Longer comments belong to new
functions, components and non-obvious logic.
