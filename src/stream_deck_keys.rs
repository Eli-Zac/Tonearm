//! What the Stream Deck's keys look like: each is written as an SVG, then
//! drawn to a picture the size of a key.

use resvg::usvg::fontdb::Database;
use resvg::{tiny_skia, usvg};
use std::fmt::Write;
use std::sync::{Arc, OnceLock};
use tonearm_core::playing_bars;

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
const ACROSS: f32 = SIZE as f32 - 2.0 * EDGE;
/// Where the title stands on Now playing, over its progress bar, and on Up next.
const NOW_FOOT: f32 = 118.0;
const COMING_FOOT: f32 = 130.0;
/// A scrolling title's picture: how tall it is, and where in it the title
/// stands.
const STRIP: u32 = 34;
const STRIP_FOOT: f32 = 24.0;

// The icon font's glyphs, as ui/icons.slint has them.
const PLAY: char = '\u{e3d0}';
const PAUSE: char = '\u{e39e}';
const REWIND: char = '\u{e6a8}';
const FAST_FORWARD: char = '\u{e6a6}';
const HEART: char = '\u{e2a8}';
const LIBRARY: char = '\u{e758}';
const PLUS: char = '\u{e3d4}';
const CLOCK: char = '\u{e19a}';
const SPEAKER: char = '\u{e44a}';
const MUTED: char = '\u{e45c}';
pub const RECORD: char = '\u{ecac}';
pub const SHUFFLE: char = '\u{e422}';
pub const REPEAT: char = '\u{e3f6}';
pub const REPEAT_ONE: char = '\u{e3f8}';
pub const VOCALS: char = '\u{e75c}';
pub const MOON: char = '\u{e330}';
pub const DEVICE: char = '\u{ea08}';
pub const TV: char = '\u{e754}';
pub const LYRICS: char = VOCALS;
pub const QUEUE: char = '\u{e6ac}';
pub const EXPAND: char = '\u{e0a6}';
pub const NOW_PLAYING: char = '\u{e64c}';
pub const GRID: char = '\u{e464}';
pub const FRIENDS: char = '\u{e4d6}';
/// In the filled font alone.
pub const PHONE: char = '\u{e1e0}';
pub const COMPUTER: char = '\u{e560}';

/// How many pictures the moving bars' loop has, and how long each shows.
pub const FRAMES: u32 = 9;
pub const FRAME: std::time::Duration = std::time::Duration::from_millis((playing_bars::LOOP_MS / FRAMES) as u64);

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
    /// The song after this one, and how long until it comes in.
    Coming { cover: Cover, title: String, left: String, playing: bool },
    /// An icon over a word. `lit`, black on white, while what it is for is on.
    Sign { glyph: char, word: String, lit: bool },
    /// Louder or quieter: the volume in percent, None where it is fixed.
    Volume { louder: bool, level: Option<u8> },
    /// Play this, with nothing chosen for it yet.
    Choose,
}

/// A key with something moving on it, drawn once but for that.
pub struct Moving {
    still: tiny_skia::Pixmap,
    /// The song's bars, while it plays.
    bars: bool,
    /// A title too long for the key, and where its foot goes.
    title: Option<(tiny_skia::Pixmap, f32)>,
}

impl Moving {
    /// The key as a PNG: `at` this picture of the bars' loop, `shown`
    /// pictures after its title came.
    pub fn frame(&self, at: u32, shown: u32) -> Option<Vec<u8>> {
        let mut picture = self.still.clone();
        if self.bars {
            draw_bars(&mut picture, at);
        }
        if let Some((letters, foot)) = &self.title {
            scroll(&mut picture, letters, *foot, shown);
        }
        to_png(&picture)
    }
}

/// Draws the part of a long title that shows now: it rests, goes by to the
/// left, and comes round again.
fn scroll(picture: &mut tiny_skia::Pixmap, letters: &tiny_skia::Pixmap, foot: f32, shown: u32) {
    const REST: u32 = 20;
    const STEP: u32 = 4;
    const GAP: u32 = 32;
    const FADE: f32 = 10.0;
    let round = (letters.width() + GAP).next_multiple_of(STEP);
    let gone = (shown % (REST + round / STEP)).saturating_sub(REST) * STEP;
    let (left, right) = (EDGE as u32, SIZE - EDGE as u32);
    let top = (foot - STRIP_FOOT) as u32;
    for x in left..right {
        let from = (x - left + gone) % round;
        if from >= letters.width() {
            continue;
        }
        // At rest its first letter is whole.
        let before = if gone == 0 { 1.0 } else { (x - left) as f32 / FADE };
        let seen = before.min((right - x) as f32 / FADE).min(1.0);
        for y in 0..letters.height().min(SIZE - top) {
            let over = f32::from(letters.pixels()[(y * letters.width() + from) as usize].alpha()) / 255.0 * seen;
            let under = &mut picture.pixels_mut()[((top + y) * SIZE + x) as usize];
            // White over a key that is never see-through.
            let mix = |c: u8| (f32::from(c) + (255.0 - f32::from(c)) * over).round() as u8;
            let mixed = tiny_skia::ColorU8::from_rgba(mix(under.red()), mix(under.green()), mix(under.blue()), 255);
            *under = mixed.premultiply();
        }
    }
}

/// Four bars in the top right corner, over a shade.
fn draw_bars(picture: &mut tiny_skia::Pixmap, at: u32) {
    const WIDE: f32 = 6.0;
    const GAP: f32 = 4.0;
    const TALL: f32 = 26.0;
    let mut fill = |x: f32, y: f32, w: f32, h: f32, round: f32, color: tiny_skia::Color| {
        let mut path = tiny_skia::PathBuilder::new();
        // A rounded box, its corners near enough to round.
        let r = round.min(w / 2.0).min(h / 2.0);
        path.move_to(x + r, y);
        path.line_to(x + w - r, y);
        path.quad_to(x + w, y, x + w, y + r);
        path.line_to(x + w, y + h - r);
        path.quad_to(x + w, y + h, x + w - r, y + h);
        path.line_to(x + r, y + h);
        path.quad_to(x, y + h, x, y + h - r);
        path.line_to(x, y + r);
        path.quad_to(x, y, x + r, y);
        path.close();
        let Some(path) = path.finish() else { return };
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(color);
        picture.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
    };
    let across = 4.0 * WIDE + 3.0 * GAP;
    let (left, foot) = (SIZE as f32 - EDGE - 2.0 - across, EDGE + 4.0 + TALL);
    fill(left - 8.0, EDGE - 4.0, across + 16.0, TALL + 16.0, 10.0, tiny_skia::Color::from_rgba8(0, 0, 0, 150));
    for (n, height) in playing_bars::heights((at % FRAMES) as f32 / FRAMES as f32).into_iter().enumerate() {
        let tall = TALL * height;
        fill(left + n as f32 * (WIDE + GAP), foot - tall, WIDE, tall, 3.0, tiny_skia::Color::WHITE);
    }
}

impl Face {
    /// The key as a PNG.
    pub fn draw(&self) -> Option<Vec<u8>> {
        self.draw_at(SIZE)
    }

    /// The song's title, on the keys that show one.
    pub fn title(&self) -> Option<&str> {
        match self {
            Face::Now { title, .. } | Face::Coming { title, .. } => Some(title),
            _ => None,
        }
    }

    /// The key ready to move, if anything on it does: only while a song plays.
    pub fn moving(&self) -> Option<Moving> {
        let (bars, foot) = match self {
            Face::Now { playing: true, .. } => (true, NOW_FOOT),
            Face::Coming { playing: true, .. } => (false, COMING_FOOT),
            _ => return None,
        };
        let title = self.title().map(joined).filter(|title| width_of(title) > ACROSS).and_then(|title| {
            let width = width_of(&title).ceil() as u32 + 2;
            let mut body = String::new();
            text(&mut body, &title, (0.0, STRIP_FOOT), TITLE, "start", "#fff");
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {STRIP}" width="{width}" height="{STRIP}">{body}</svg>"#);
            Some((drawn(&svg, width, STRIP)?, foot))
        });
        if !bars && title.is_none() {
            return None;
        }
        Some(Moving { still: drawn(&self.svg(), SIZE, SIZE)?, bars, title })
    }

    fn draw_at(&self, size: u32) -> Option<Vec<u8>> {
        png(&self.svg(), size)
    }

    fn svg(&self) -> String {
        if *self == Face::Logo {
            return LOGO.to_string();
        }
        let mut body = String::from(r##"<rect width="144" height="144" fill="#17171a"/>"##);
        match self {
            Face::Logo => {}
            Face::Now { cover, title, place, playing } => {
                picture(&mut body, cover, if *playing { 0.0 } else { 0.5 });
                one_line(&mut body, title, NOW_FOOT, *playing);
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
            Face::Coming { cover, title, left, playing } => {
                picture(&mut body, cover, 0.35);
                one_line(&mut body, title, COMING_FOOT, *playing);
                text(&mut body, left, (EDGE, 38.0), 28.0, "start", "#fff");
            }
            Face::Sign { glyph, word, lit } => {
                let color = if *lit { "#17171a" } else { "#fff" };
                if *lit {
                    body.push_str(r##"<rect width="144" height="144" fill="#fff"/>"##);
                }
                let filled = matches!(*glyph, PHONE | COMPUTER);
                let lines = wrapped(word, ACROSS);
                let up = if lines.len() > 1 { 12.0 } else { 0.0 };
                icon(&mut body, *glyph, filled, (72.0, 58.0 - up), 70.0 - up, color, 1.0);
                for (n, line) in lines.iter().rev().enumerate() {
                    text(&mut body, line, (72.0, 124.0 - TITLE_LINE * n as f32), TITLE, "middle", color);
                }
            }
            Face::Volume { louder, level } => {
                let opacity = if level.is_some() { 1.0 } else { 0.35 };
                icon(&mut body, if *level == Some(0) { MUTED } else { SPEAKER }, false, (54.0, 56.0), 66.0, "#fff", opacity);
                if *louder {
                    icon(&mut body, PLUS, false, (112.0, 56.0), 36.0, "#fff", opacity);
                } else {
                    let _ = write!(body, r##"<rect x="99" y="54.5" width="26" height="3.4" rx="1.7" fill="#fff" opacity="{opacity}"/>"##);
                }
                text(&mut body, &level.map_or("Fixed".into(), |level| format!("{level}%")), (72.0, 114.0), TITLE, "middle", "#fff");
                let width = 144.0 - 2.0 * EDGE;
                let done = width * f32::from(level.unwrap_or(0)) / 100.0;
                let _ = write!(
                    body,
                    r##"<rect x="{EDGE}" y="126" width="{width}" height="5" rx="2.5" fill="#fff" opacity="0.35"/><rect x="{EDGE}" y="126" width="{done}" height="5" rx="2.5" fill="#fff"/>"##
                );
            }
            Face::Choose => {
                icon(&mut body, LIBRARY, false, (72.0, 58.0), 70.0, "#fff", 1.0);
                text(&mut body, "Choose", (72.0, 124.0), TITLE, "middle", "#fff");
            }
        }
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144" width="144" height="144">{body}</svg>"#)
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
    let sign = |glyph: char, word: &str| Face::Sign { glyph, word: word.into(), lit: false };
    add("dj", &glyph(RECORD, false), 20);
    add("coming", &glyph(CLOCK, false), 20);
    add("vocals", &glyph(VOCALS, false), 20);
    add("louder", &glyph(SPEAKER, false), 20);
    add("quieter", &glyph('\u{e44c}', false), 20);
    add("shuffle", &glyph(SHUFFLE, false), 20);
    add("repeat", &glyph(REPEAT, false), 20);
    add("device", &glyph(DEVICE, false), 20);
    add("sleep", &glyph(MOON, false), 20);
    add("show", &glyph(EXPAND, false), 20);
    for (name, face) in [
        ("now-key", Face::Logo),
        ("next-key", Face::Skip { forward: true, cover: None, faded: false }),
        ("previous-key", Face::Skip { forward: false, cover: None, faded: false }),
        ("like-key", Face::Like { liked: false, faded: false }),
        ("list-key", Face::Choose),
        ("dj-key", sign(RECORD, "Tonearm DJ")),
        ("coming-key", sign(CLOCK, "Up next")),
        ("vocals-key", sign(VOCALS, "Vocals")),
        ("louder-key", Face::Volume { louder: true, level: Some(50) }),
        ("quieter-key", Face::Volume { louder: false, level: Some(50) }),
        ("shuffle-key", sign(SHUFFLE, "Shuffle")),
        ("repeat-key", sign(REPEAT, "Repeat")),
        ("device-key", sign(DEVICE, "Device")),
        ("sleep-key", sign(MOON, "Sleep")),
        ("show-key", sign(EXPAND, "Lyrics")),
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
    // Sent across this computer alone, so quick beats small.
    let encoder = image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Sub);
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

/// A line of text, `anchor` at `at`.
fn text(body: &mut String, words: &str, at: (f32, f32), size: f32, anchor: &str, color: &str) {
    let _ = write!(
        body,
        r#"<text x="{}" y="{}" font-family="Figtree" font-weight="600" font-size="{size}" text-anchor="{anchor}" fill="{color}">{}</text>"#,
        at.0,
        at.1,
        escaped(words)
    );
}

/// A title in up to two lines over a shade, the last one's foot at `foot`.
fn words(body: &mut String, title: &str, foot: f32) {
    let lines = wrapped(title, ACROSS);
    if lines.is_empty() {
        return;
    }
    shade(body, foot - TITLE_LINE * lines.len() as f32 - 26.0);
    for (n, line) in lines.iter().rev().enumerate() {
        text(body, line, (EDGE, foot - TITLE_LINE * n as f32), TITLE, "start", "#fff");
    }
}

/// A title on one line over a shade. One too long is cut short, or while
/// something plays left out, to scroll over this.
fn one_line(body: &mut String, title: &str, foot: f32, playing: bool) {
    shade(body, foot - TITLE_LINE - 26.0);
    let title = joined(title);
    if !playing || width_of(&title) <= ACROSS {
        text(body, &shortened(&title, ACROSS), (EDGE, foot), TITLE, "start", "#fff");
    }
}

/// Darkens the key from `top` down, for words to show on a cover.
fn shade(body: &mut String, top: f32) {
    let _ = write!(
        body,
        r##"<linearGradient id="shade" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-opacity="0"/><stop offset="0.5" stop-opacity="0.65"/><stop offset="1" stop-opacity="0.85"/></linearGradient><rect y="{top}" width="144" height="{}" fill="url(#shade)"/>"##,
        144.0 - top
    );
}

/// `text` with one space between words.
fn joined(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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
    let text = joined(text);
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
    to_png(&drawn(svg, size, size)?)
}

fn drawn(svg: &str, width: u32, height: u32) -> Option<tiny_skia::Pixmap> {
    let foreign = svg.chars().any(|c| (c as u32) > 0x2ff && !('\u{2010}'..='\u{2027}').contains(&c) && !('\u{e000}'..='\u{f8ff}').contains(&c));
    let options = usvg::Options { fontdb: fonts(foreign), ..usvg::Options::default() };
    let tree = usvg::Tree::from_str(svg, &options).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    let scale = width as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(pixmap)
}

fn to_png(pixmap: &tiny_skia::Pixmap) -> Option<Vec<u8>> {
    let rgba: Vec<u8> = pixmap.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect();
    encode(&rgba, pixmap.width(), pixmap.height())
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
            Face::Coming { cover: cover(&red), title: "Back In Black".into(), left: "1:12".into(), playing: false },
            Face::Sign { glyph: SHUFFLE, word: "Smart".into(), lit: true },
            Face::Sign { glyph: PHONE, word: "Eli's Galaxy S22 Ultra".into(), lit: false },
            Face::Volume { louder: true, level: Some(65) },
            Face::Volume { louder: false, level: None },
        ];
        let mut pictures: Vec<_> = faces.iter().enumerate().map(|(n, face)| (format!("face{n}.png"), face.draw().expect("drawn"))).collect();
        let moving = now("Guide Light", true).moving().expect("moves");
        pictures.extend((0..FRAMES).map(|at| (format!("moving{at}.png"), moving.frame(at, 0).expect("drawn"))));
        assert!(now("Guide Light", false).moving().is_none());
        let long = now("Everything In Its Right Place", true).moving().expect("moves");
        pictures.extend((0..120).step_by(8).map(|at| (format!("scroll{at:03}.png"), long.frame(at, at).expect("drawn"))));
        let coming = |title: &str, playing| Face::Coming { cover: None, title: title.into(), left: String::new(), playing };
        assert!(coming("Everything In Its Right Place", true).moving().is_some());
        assert!(coming("Everything In Its Right Place", false).moving().is_none() && coming("Tour", true).moving().is_none());
        // The plugin's two, and each key's two, in two sizes.
        assert_eq!(listed().len(), (2 + 2 * crate::stream_deck_plugin::ACTIONS.len()) * 2);
        pictures.extend(listed());
        for (name, bytes) in pictures {
            assert!(image::load_from_memory(&bytes).is_ok(), "{name}");
            if let Some(folder) = &keep {
                std::fs::write(folder.join(name), bytes).unwrap();
            }
        }
    }
}
