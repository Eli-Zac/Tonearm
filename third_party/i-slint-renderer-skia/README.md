
**NOTE**: This library is an **internal** crate of the [Slint project](https://slint.dev).
This crate should **not be used directly** by applications using Slint.
You should use the `slint` crate instead.

**WARNING**: This crate does not follow the semver convention for versioning and can
only be used with `version = "=x.y.z"` in Cargo.toml.

## Tonearm's copy

Version 1.18.1 from crates.io with two changes in `itemrenderer.rs`, each
marked `Tonearm:`. In `draw_glyph_run`, large text that is turned or scaled is
drawn from distance fields, so its letters keep their spacing as a lyric line
grows. In `draw_image_impl`, a picture stretched to three times its size or more
is dithered, so a blurred background has no bands. When Slint is updated, copy
the new version here and make the changes again: Cargo leaves out
a copy of another version, and Tonearm's build.rs then refuses to build.
