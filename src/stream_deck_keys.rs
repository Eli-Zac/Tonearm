//! What the Stream Deck's keys look like: each is written as an SVG, then
//! drawn to a picture the size of a key.

use resvg::usvg::fontdb::Database;
use resvg::{tiny_skia, usvg};
use std::fmt::Write;
use std::sync::{Arc, OnceLock};

/// A key's width and height, as a deck with sharp keys has them.
pub const SIZE: u32 = 144;
/// How many steps the progress bar has: its width.
pub const STEPS: f32 = 120.0;

const LETTERS: &[u8] = include_bytes!("../ui/Figtree-SemiBold.ttf");
const LOGO: &str = include_str!("../assets/logo-square.svg");
const TITLE: f32 = 23.0;
const TITLE_LINE: f32 = 25.0;
/// From the key's edge to its title and progress bar.
const EDGE: f32 = 12.0;

// The icon font's glyphs, as ui/icons.slint has them.
const PLAY: char = '\u{e3d0}';
const PAUSE: char = '\u{e39e}';
const REWIND: char = '\u{e6a8}';
const FAST_FORWARD: char = '\u{e6a6}';
const HEART: char = '\u{e2a8}';
const LIBRARY: char = '\u{e758}';

/// A cover, as a link with the picture in it.
pub type Cover = Option<Arc<str>>;

/// What a key shows.
#[derive(Clone, PartialEq)]
pub enum Face {
    /// Tonearm isn't open, or nothing is in it.
    Logo,
    Now { cover: Cover, title: String, place: u8, playing: bool },
    Skip { forward: bool, cover: Cover, faded: bool },
    Like { liked: bool, faded: bool },
    /// Play this: `playing` while it is what plays.
    List { cover: Cover, title: String, playing: bool },
    /// Play this, with nothing chosen for it yet.
    Choose,
}

impl Face {
    /// The key as a PNG.
    pub fn draw(&self) -> Option<Vec<u8>> {
        self.draw_at(SIZE)
    }

    fn draw_at(&self, size: u32) -> Option<Vec<u8>> {
        if *self == Face::Logo {
            return png(LOGO, size);
        }
        let mut body = String::from(r##"<rect width="144" height="144" fill="#17171a"/>"##);
        match self {
            Face::Logo => {}
            Face::Now { cover, title, place, playing } => {
                picture(&mut body, cover, if *playing { 0.0 } else { 0.5 });
                words(&mut body, title, 118.0);
                let width = 144.0 - 2.0 * EDGE;
                let done = width * f32::from(*place) / STEPS;
                let _ = write!(
                    body,
                    r##"<rect x="{EDGE}" y="128" width="{width}" height="5" rx="2.5" fill="#fff" opacity="0.35"/><rect x="{EDGE}" y="128" width="{done}" height="5" rx="2.5" fill="#fff"/>"##
                );
                if !playing {
                    icon(&mut body, PLAY, true, (72.0, 40.0), 52.0, "#fff", 1.0);
                }
            }
            Face::Skip { forward, cover, faded } => {
                picture(&mut body, cover, 0.5);
                let glyph = if *forward { FAST_FORWARD } else { REWIND };
                icon(&mut body, glyph, true, (72.0, 72.0), 76.0, "#fff", if *faded { 0.35 } else { 1.0 });
            }
            Face::Like { liked, faded } => {
                icon(&mut body, HEART, *liked, (72.0, 72.0), 88.0, if *liked { "#ff4a4a" } else { "#fff" }, if *faded { 0.35 } else { 1.0 });
            }
            Face::List { cover, title, playing } => {
                picture(&mut body, cover, if *playing { 0.5 } else { 0.0 });
                words(&mut body, title, 130.0);
                if *playing {
                    icon(&mut body, PAUSE, true, (72.0, 40.0), 52.0, "#fff", 1.0);
                }
            }
            Face::Choose => {
                icon(&mut body, LIBRARY, false, (72.0, 58.0), 70.0, "#fff", 1.0);
                let _ = write!(body, r##"<text x="72" y="122" font-family="Figtree" font-weight="600" font-size="{TITLE}" text-anchor="middle" fill="#fff">Choose</text>"##);
            }
        }
        png(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144" width="144" height="144">{body}</svg>"#), size)
    }
}

/// The pictures the Stream Deck app lists the plugin and its keys with, by
/// file name.
pub fn listed() -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    let mut add = |name: &str, svg: &str, size: u32| {
        for (name, size) in [(format!("{name}.png"), size), (format!("{name}@2x.png"), size * 2)] {
            files.extend(png(svg, size).map(|bytes| (name, bytes)));
        }
    };
    let glyph = |glyph: char, fill: bool| {
        let mut body = String::new();
        icon(&mut body, glyph, fill, (72.0, 72.0), 150.0, "#fff", 1.0);
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144" width="144" height="144">{body}</svg>"#)
    };
    add("plugin", LOGO, 256);
    // The logo's bars alone, as the app asks for one white shape.
    let bars = LOGO.replace(r##"<rect width="64" height="64" fill="url(#red)"/>"##, "").replace(r#"viewBox="0 0 64 64""#, r#"viewBox="8 8 48 48""#);
    add("category", &bars, 28);
    add("now", &bars, 20);
    add("next", &glyph(FAST_FORWARD, true), 20);
    add("previous", &glyph(REWIND, true), 20);
    add("like", &glyph(HEART, true), 20);
    add("list", &glyph(LIBRARY, false), 20);
    for (name, face) in [
        ("now-key", Face::Logo),
        ("next-key", Face::Skip { forward: true, cover: None, faded: false }),
        ("previous-key", Face::Skip { forward: false, cover: None, faded: false }),
        ("like-key", Face::Like { liked: false, faded: false }),
        ("list-key", Face::Choose),
    ] {
        for (name, size) in [(format!("{name}.png"), SIZE / 2), (format!("{name}@2x.png"), SIZE)] {
            files.extend(face.draw_at(size).map(|bytes| (name, bytes)));
        }
    }
    files
}

/// A PNG as a link with the picture in it.
pub fn link_to(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", tonearm_core::services::base64(png))
}

/// A cover from its pixels, as a key draws it.
pub fn cover(pixels: &crate::images::Pixels) -> Cover {
    Some(link_to(&encode(pixels.as_bytes(), pixels.width(), pixels.height())?).into())
}

fn encode(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    encoder.write_image(rgba, width, height, image::ExtendedColorType::Rgba8).ok()?;
    Some(out)
}

/// The cover across the key, darkened by `dim`.
fn picture(body: &mut String, cover: &Cover, dim: f32) {
    if let Some(cover) = cover {
        let _ = write!(body, r##"<image href="{cover}" width="144" height="144"/><rect width="144" height="144" opacity="{dim}"/>"##);
    }
}

/// An icon with its middle at `at`.
fn icon(body: &mut String, glyph: char, fill: bool, at: (f32, f32), size: f32, color: &str, opacity: f32) {
    let family = if fill { "Phosphor-Fill" } else { "Phosphor" };
    // The glyphs' box goes from 1/16 under the line to 15/16 over it.
    let y = at.1 + size * 0.4375;
    let _ = write!(
        body,
        r#"<text x="{}" y="{y}" font-family="{family}" font-size="{size}" text-anchor="middle" fill="{color}" opacity="{opacity}">{glyph}</text>"#,
        at.0
    );
}

/// A title in up to two lines over a shade, the last one's foot at `foot`.
fn words(body: &mut String, title: &str, foot: f32) {
    let lines = wrapped(title, 144.0 - 2.0 * EDGE);
    if lines.is_empty() {
        return;
    }
    let top = foot - TITLE_LINE * lines.len() as f32 - 26.0;
    let _ = write!(
        body,
        r##"<linearGradient id="shade" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-opacity="0"/><stop offset="0.5" stop-opacity="0.65"/><stop offset="1" stop-opacity="0.85"/></linearGradient><rect y="{top}" width="144" height="{}" fill="url(#shade)"/>"##,
        144.0 - top
    );
    for (n, line) in lines.iter().rev().enumerate() {
        let y = foot - TITLE_LINE * n as f32;
        let _ = write!(body, r##"<text x="{EDGE}" y="{y}" font-family="Figtree" font-weight="600" font-size="{TITLE}" fill="#fff">{}</text>"##, escaped(line));
    }
}

fn escaped(text: &str) -> String {
    let kept: String = text.chars().filter(|c| !c.is_control()).collect();
    kept.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn width_of(text: &str) -> f32 {
    let Some(font) = swash::FontRef::from_index(LETTERS, 0) else { return 0.0 };
    let (map, sizes) = (font.charmap(), font.glyph_metrics(&[]).scale(TITLE));
    // A letter from another font is taken to be as wide as it is tall.
    text.chars().map(|c| match map.map(c) { 0 => TITLE, glyph => sizes.advance_width(glyph) }).sum()
}

/// As much of `text` as fits, ending in … when that isn't all of it.
fn shortened(text: &str, width: f32) -> String {
    if width_of(text) <= width {
        return text.to_string();
    }
    let mut kept: Vec<char> = text.chars().collect();
    loop {
        kept.pop();
        let line = format!("{}…", kept.iter().collect::<String>().trim_end());
        if kept.is_empty() || width_of(&line) <= width {
            return line;
        }
    }
}

/// `text` in at most two lines, broken between words where it can be.
fn wrapped(text: &str, width: f32) -> Vec<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return Vec::new();
    }
    if width_of(&text) <= width {
        return vec![text];
    }
    let breaks = text.match_indices(' ').map(|(at, _)| at).take_while(|&at| width_of(&text[..at]) <= width);
    match breaks.last() {
        Some(at) => vec![text[..at].to_string(), shortened(&text[at + 1..], width)],
        // One long word, or a language without spaces: broken where it fills
        // the line.
        None => {
            let fits = text.char_indices().map(|(at, c)| at + c.len_utf8()).take_while(|&end| width_of(&text[..end]) <= width).last().unwrap_or(text.len());
            let rest = if fits < text.len() { shortened(&text[fits..], width) } else { String::new() };
            [text[..fits].to_string(), rest].into_iter().filter(|line| !line.is_empty()).collect()
        }
    }
}

fn png(svg: &str, size: u32) -> Option<Vec<u8>> {
    let foreign = svg.chars().any(|c| (c as u32) > 0x2ff && !('\u{2010}'..='\u{2027}').contains(&c) && !('\u{e000}'..='\u{f8ff}').contains(&c));
    let options = usvg::Options { fontdb: fonts(foreign), ..usvg::Options::default() };
    let tree = usvg::Tree::from_str(svg, &options).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let scale = size as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let rgba: Vec<u8> = pixmap.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect();
    encode(&rgba, size, size)
}

/// Our fonts, and for a title in letters they lack (`foreign`) the
/// computer's too, which are only read when first needed.
fn fonts(foreign: bool) -> Arc<Database> {
    static OURS: OnceLock<Arc<Database>> = OnceLock::new();
    static ALL: OnceLock<Arc<Database>> = OnceLock::new();
    let ours = OURS.get_or_init(|| {
        let mut fonts = Database::new();
        for font in [LETTERS, include_bytes!("../ui/phosphor.ttf"), include_bytes!("../ui/phosphor-fill.ttf")] {
            fonts.load_font_data(font.to_vec());
        }
        Arc::new(fonts)
    });
    if !foreign {
        return ours.clone();
    }
    ALL.get_or_init(|| {
        let mut fonts = Database::clone(ours);
        let folder = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_default()).join("Fonts");
        // Latin, Greek, Cyrillic, Arabic and Hebrew; Japanese; Korean;
        // Chinese; Thai; Indian languages; symbols and emoji.
        for name in ["segoeuib.ttf", "YuGothB.ttc", "malgunbd.ttf", "msyhbd.ttc", "LeelaUIb.ttf", "Nirmala.ttc", "NirmalaB.ttf", "seguisym.ttf"] {
            if let Ok(font) = std::fs::read(folder.join(name)) {
                fonts.load_font_data(font);
            }
        }
        Arc::new(fonts)
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_fit_two_lines() {
        let width = 120.0;
        for title in ["Tour", "Everything In Its Right Place", "Supercalifragilisticexpialidocious", "Don't Stop Me Now - Remastered 2011", "夜に駆ける夜に駆ける夜に駆ける", "  "] {
            let lines = wrapped(title, width);
            assert!(lines.len() <= 2 && lines.iter().all(|line| width_of(line) <= width), "{title}: {lines:?}");
        }
        assert_eq!(wrapped("Guide Light", width), ["Guide", "Light"]);
        assert_eq!(wrapped("Tour", width), ["Tour"]);
        assert!(wrapped("", width).is_empty());
    }

    /// Every look is drawn, whatever is in a title. `TONEARM_KEYS=folder`
    /// keeps the pictures, to look at.
    #[test]
    fn keys_are_drawn() {
        let red = crate::images::Pixels::clone_from_slice(&[200u8, 80, 40, 255].repeat(4), 2, 2);
        let keep = std::env::var_os("TONEARM_KEYS").map(std::path::PathBuf::from);
        let now = |title: &str, playing| Face::Now { cover: cover(&red), title: title.into(), place: 40, playing };
        let faces = [
            Face::Logo,
            now("Guide Light", true),
            now("Everything <In> Its Right & Wrong Place", false),
            now("夜に駆ける", true),
            Face::Skip { forward: true, cover: cover(&red), faded: false },
            Face::Skip { forward: false, cover: None, faded: true },
            Face::Like { liked: true, faded: false },
            Face::Like { liked: false, faded: false },
            Face::List { cover: cover(&red), title: "Upbeat Trap".into(), playing: false },
            Face::List { cover: cover(&red), title: "Upbeat Trap".into(), playing: true },
            Face::Choose,
        ];
        let mut pictures: Vec<_> = faces.iter().enumerate().map(|(n, face)| (format!("face{n}.png"), face.draw().expect("drawn"))).collect();
        assert_eq!(listed().len(), 7 * 2 + 5 * 2);
        pictures.extend(listed());
        for (name, bytes) in pictures {
            assert!(image::load_from_memory(&bytes).is_ok(), "{name}");
            if let Some(folder) = &keep {
                std::fs::write(folder.join(name), bytes).unwrap();
            }
        }
    }
}
