//! Tonearm Mixes' covers (docs/tonearm-dj.md, "The cover: strips"): three of
//! the mix's artists side by side in strips, a thin gap of the scene's deep
//! colour between, each photo a duotone, shadows the deep colour and
//! highlights light, mid, light, with the mix's number at the top right.
//! Drawn on each device from the mix, so every device draws the same. The
//! numbers are drawn by assets/render_dj_covers.py; the site has a cover
//! with no photos for each number (STILL), for Cast and Discord, which need
//! an address, and for when the photos can't be had.

use std::path::{Path, PathBuf};

/// The cover's side, in pixels.
pub const PX: u32 = 640;
/// The gap between strips.
const GAP: u32 = 6;
/// A strip as kept for the moving header: 15% taller than it shows, so it
/// can slide 7% either way, as the mock-up's (docs/dj-covers).
pub const STRIP_W: u32 = 360;
pub const STRIP_H: u32 = 1268;

/// Where a cover's strip `n` is kept, beside the cover.
fn strip_file(cover: &Path, n: u32) -> PathBuf {
    cover.with_extension(format!("s{n}.jpg"))
}
/// Where the site keeps the covers with no photos: `01.png`, `radio.png`.
pub const STILL: &str = "https://tonearm.eli-zac.dev/dj/";

/// Each number, see-through around it, 640 square.
const NUMBERS: [(&str, &[u8]); 6] = [
    ("01", include_bytes!("../../../assets/dj/num-01.png")),
    ("02", include_bytes!("../../../assets/dj/num-02.png")),
    ("03", include_bytes!("../../../assets/dj/num-03.png")),
    ("04", include_bytes!("../../../assets/dj/num-04.png")),
    ("05", include_bytes!("../../../assets/dj/num-05.png")),
    ("radio", include_bytes!("../../../assets/dj/num-radio.png")),
];

/// Tonearm DJ's cover, put beside the drawn ones the first time it's asked
/// for. Empty where there is no folder for it.
pub fn live() -> String {
    const COVER: &[u8] = include_bytes!("../../../assets/dj/live.png");
    let Some(folder) = crate::store::data_dir().map(|d| d.join("dj")) else { return String::new() };
    // By its size too, so a new drawing replaces the old.
    let file = folder.join(format!("live-{}.png", COVER.len()));
    if !file.exists() && std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&file, COVER)).is_err() {
        return String::new();
    }
    format!("file:{}", file.display())
}

/// What a cover is drawn from.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// "01" to "05", or "radio".
    pub label: String,
    /// Up to three artist photos.
    pub photos: Vec<String>,
    /// The scene's colours, "#rrggbb": deep, mid, light.
    pub deep: String,
    pub mid: String,
    pub light: String,
}

impl Look {
    /// The cover with no photos, on the site.
    pub fn still(&self) -> String {
        format!("{STILL}{}.png", self.label)
    }

    /// Where the drawn cover goes: named by what it is drawn from, so new
    /// photos or colours draw a new one.
    pub fn file(&self) -> Option<PathBuf> {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let all = [self.photos.join("|"), self.deep.clone(), self.mid.clone(), self.light.clone()].join("/");
        for b in all.bytes() {
            h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
        Some(crate::store::data_dir()?.join("dj").join(format!("{}-{h:016x}.png", self.label)))
    }

    /// The cover: drawn here once `draw` has, otherwise the one with no
    /// photos.
    pub fn cover(&self) -> String {
        match self.file().filter(|f| f.exists()) {
            Some(file) => format!("file:{}", file.display()),
            None => self.still(),
        }
    }

    /// The three strips for the moving header, as `file:` links; empty
    /// until `draw` has drawn them.
    pub fn strips(&self) -> Vec<String> {
        let Some(file) = self.file().filter(|f| f.exists()) else { return Vec::new() };
        let strips: Vec<PathBuf> = (0..3).map(|n| strip_file(&file, n)).collect();
        if strips.iter().all(|s| s.exists()) {
            strips.iter().map(|s| format!("file:{}", s.display())).collect()
        } else {
            Vec::new()
        }
    }
}

fn rgb(hex: &str) -> [f32; 3] {
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    [(n >> 16 & 255) as f32 / 255.0, (n >> 8 & 255) as f32 / 255.0, (n & 255) as f32 / 255.0]
}

fn download(http: &ureq::Agent, url: &str) -> Result<image::DynamicImage, String> {
    use std::io::Read;
    let url = crate::innertube::sized(url, 1080);
    let url = if url.starts_with("//") { format!("https:{url}") } else { url };
    let mut bytes = Vec::new();
    http.get(&url)
        .call()
        .map_err(|e| e.to_string())?
        .into_reader()
        .take(8 << 20)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    image::load_from_memory(&bytes).map_err(|e| e.to_string())
}

/// A photo cut to a `w` by `h` strip around where a face most often is in
/// an artist's photo: across the middle, a third of the way down, a little
/// closer in than the whole photo.
fn cut(photo: &image::DynamicImage, w: u32, h: u32) -> image::RgbImage {
    let (pw, ph) = (photo.width() as f32, photo.height() as f32);
    // The largest strip-shaped part of the photo.
    let scale = (pw / w as f32).min(ph / h as f32);
    let (cw, ch) = (w as f32 * scale, h as f32 * scale);
    // The strip is the photo's whole width or height, so rounding can make
    // it a hair larger than the photo: the room left is never below zero.
    let x = (pw * 0.5 - cw / 2.0).clamp(0.0, (pw - cw).max(0.0));
    // A round picture is cropped on the face already: its middle.
    let face_at = if pw / ph < 1.3 { 0.45 } else { 0.36 };
    let y = (ph * face_at - ch / 2.0).clamp(0.0, (ph - ch).max(0.0));
    photo
        .crop_imm(x as u32, y as u32, cw as u32, ch as u32)
        .resize_exact(w, h, image::imageops::FilterType::Triangle)
        .to_rgb8()
}

/// The duotone of one pixel: grey, a little more contrast, then multiplied
/// by the highlight and screened with the shadow, as the mock-up's CSS.
fn duotone(p: [u8; 3], high: [f32; 3], low: [f32; 3]) -> [u8; 3] {
    let grey = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0;
    let g = (((grey - 0.5) * 1.2 + 0.5) * 1.05).clamp(0.0, 1.0);
    let mut out = [0u8; 3];
    for i in 0..3 {
        let m = g * high[i];
        out[i] = ((1.0 - (1.0 - m) * (1.0 - low[i])) * 255.0).round() as u8;
    }
    out
}

/// Draws the cover to `file`. Blocks: a download for each photo. A photo
/// that can't be had leaves its strip in its colour.
pub fn draw(http: &ureq::Agent, look: &Look, file: &Path) -> Result<(), String> {
    let (deep, mid, light) = (rgb(&look.deep), rgb(&look.mid), rgb(&look.light));
    let to_u8 = |c: [f32; 3]| image::Rgb([(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8]);
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    // Each strip whole, taller than it shows, for the moving header to
    // slide up and down; the cover shows its middle.
    let mut strips = Vec::new();
    let mut drawn = 0;
    for n in 0..3u32 {
        let high = if n == 1 { mid } else { light };
        // A photo each, never one twice: short of three, a strip of colour.
        let photo = look.photos.get(n as usize).and_then(|url| download(http, url).ok());
        let strip = match photo {
            Some(photo) => {
                drawn += 1;
                let mut part = cut(&photo, STRIP_W, STRIP_H);
                for p in part.pixels_mut() {
                    *p = image::Rgb(duotone(p.0, high, deep));
                }
                part
            }
            None => image::RgbImage::from_fn(STRIP_W, STRIP_H, |_, y| {
                let t = y as f32 / STRIP_H as f32 * 0.6;
                to_u8([0, 1, 2].map(|i| high[i] * (0.6 - t) + deep[i] * (1.0 - 0.6 + t)))
            }),
        };
        let path = strip_file(file, n);
        let part = path.with_extension("part");
        strip.save_with_format(&part, image::ImageFormat::Jpeg).map_err(|e| e.to_string())?;
        std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
        strips.push(strip);
    }
    if drawn == 0 {
        return Err("no photos".into());
    }
    let mut cover = image::RgbImage::from_pixel(PX, PX, to_u8(deep));
    let width = (PX - 2 * GAP) / 3;
    // Each strip at the cover's strip width, its middle shown.
    let shown_h = (width as f32 * STRIP_H as f32 / STRIP_W as f32).round() as u32;
    for (n, strip) in strips.iter().enumerate() {
        let small = image::imageops::resize(strip, width, shown_h, image::imageops::FilterType::Triangle);
        let top = (shown_h.saturating_sub(PX)) / 2;
        let left = n as u32 * (width + GAP);
        for y in 0..PX.min(shown_h) {
            for x in 0..width {
                cover.put_pixel(left + x, y, *small.get_pixel(x, top + y));
            }
        }
    }
    let mut cover = image::DynamicImage::ImageRgb8(cover).into_rgba8();
    if let Some((_, png)) = NUMBERS.iter().find(|(l, _)| *l == look.label) {
        let number = image::load_from_memory(png).map_err(|e| e.to_string())?.into_rgba8();
        image::imageops::overlay(&mut cover, &number, 0, 0);
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    // Written aside and moved in, so a cover is never read half written.
    let part = file.with_extension("part");
    image::DynamicImage::ImageRgba8(cover).to_rgb8().save_with_format(&part, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    std::fs::rename(&part, file).map_err(|e| e.to_string())
}

/// Draws the covers of `looks` not drawn yet, and drops the others.
/// Blocks.
pub fn draw_all(looks: &[Look]) {
    draw_counting(looks, |_| {});
}

/// As `draw_all`, telling `done` how many are drawn after each.
pub fn draw_counting(looks: &[Look], done: impl Fn(usize)) {
    let http = crate::innertube::agent(std::time::Duration::from_secs(15));
    let again = REDRAW.swap(false, std::sync::atomic::Ordering::Relaxed);
    let mut keep = std::collections::HashSet::new();
    for (n, look) in looks.iter().enumerate() {
        let Some(file) = look.file() else { continue };
        let strips: Vec<PathBuf> = (0..3).map(|n| strip_file(&file, n)).collect();
        if again || !file.exists() || !strips.iter().all(|s| s.exists()) {
            if let Err(e) = draw(&http, look, &file) {
                eprintln!("Tonearm Mixes cover {}: {e}", look.label);
            }
        }
        keep.insert(file);
        keep.extend(strips);
        done(n + 1);
    }
    let Some(folder) = crate::store::data_dir().map(|d| d.join("dj")) else { return };
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if !keep.contains(&entry.path()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The next covers drawn are drawn again, even those already made, as
/// when the mixes are made again to test the card shown meanwhile.
pub fn redraw() {
    REDRAW.store(true, std::sync::atomic::Ordering::Relaxed);
}

static REDRAW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_the_strip_just_fits_is_cut_without_a_panic() {
        // A narrow photo: the strip is its whole width, which rounding makes
        // a hair wider than the photo for some widths.
        let (ph, tall) = (3000u32, |pw: u32| {
            let scale = pw as f32 / STRIP_W as f32;
            pw as f32 - STRIP_W as f32 * scale < 0.0
        });
        let rounded: Vec<u32> = (513..1024).filter(|&pw| tall(pw)).take(3).collect();
        assert!(!rounded.is_empty(), "no width rounds up here");
        for pw in rounded {
            let photo = image::DynamicImage::new_rgb8(pw, ph);
            assert_eq!(cut(&photo, STRIP_W, STRIP_H).dimensions(), (STRIP_W, STRIP_H));
        }
    }

    #[test]
    fn duotone_runs_from_shadow_to_highlight() {
        let (high, low) = (rgb("#f4b6d2"), rgb("#24123f"));
        let black = duotone([0, 0, 0], high, low);
        let white = duotone([255, 255, 255], high, low);
        assert_eq!(black, [0x24, 0x12, 0x3f]);
        // White comes out as the highlight screened with the shadow.
        assert!(white[0] > 0xf0 && white[2] > 0xd2);
    }
}
