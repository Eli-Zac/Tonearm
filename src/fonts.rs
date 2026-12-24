//! Letters the window's own font lacks.

use slint::fontique_011::fontique::{FallbackKey, Script};

/// Gives styled letters (𝕬, ⓐ, ᴀ) and symbols Windows' fonts for them.
/// Slint picks a font by script, and these belong to none, so they were drawn
/// as empty boxes. The Han fonts are the ones it tries last for any text.
pub fn install() {
    let mut fonts = slint::fontique_011::shared_collection();
    let last = FallbackKey::new(Script::from_bytes(*b"Hani"), None);
    let mut families: Vec<_> = fonts.fallback_families(last).collect();
    families.extend(["Segoe UI", "Segoe UI Symbol"].iter().filter_map(|name| fonts.family_id(name)));
    fonts.set_fallbacks(last, families.into_iter());
}
