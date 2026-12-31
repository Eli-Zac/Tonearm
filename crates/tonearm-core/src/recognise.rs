//! Names a song heard through the microphone, as YouTube Music's song
//! search does for a song playing nearby.
//!
//! YouTube Music's own search goes to Google and is not open to us, so this
//! asks Shazam, as SongRec does (github.com/marin-m/SongRec, GPL-3.0): the
//! sound is cut down to its loudest peaks per frequency band, and those go
//! to Shazam's recognition endpoint in its signature format. The algorithm
//! and the format are SongRec's, ported here. Humming is not recognised;
//! only a recording playing.

use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The rate the samples must be at.
pub const RATE: u32 = 16_000;
/// Shazam looks at no more than this much sound.
const MAX_SECONDS: usize = 12;

/// A song Shazam named.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub title: String,
    pub artist: String,
    /// The cover's address, or empty.
    pub cover: String,
}

/// Names the song in `samples`, mono at 16 kHz. `None` when Shazam knows
/// no song in it, which a few more seconds of sound may change.
pub fn recognise(samples: &[i16]) -> Result<Option<Heard>, String> {
    // The latest twelve seconds: the song is the one playing now.
    let samples = &samples[samples.len().saturating_sub(MAX_SECONDS * RATE as usize)..];
    let signature = Signature::of(samples);
    let reply = ask_shazam(&signature)?;
    Ok(heard_in(&reply))
}

fn heard_in(reply: &Value) -> Option<Heard> {
    if reply.get("matches")?.as_array()?.is_empty() {
        return None;
    }
    let track = reply.get("track")?;
    let text = |key: &str| track.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let title = text("title");
    if title.is_empty() {
        return None;
    }
    let cover = track
        .get("images")
        .and_then(|i| i.get("coverarthq").or_else(|| i.get("coverart")))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(Heard { title, artist: text("subtitle"), cover })
}

fn ask_shazam(signature: &Signature) -> Result<Value, String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let body = json!({
        "geolocation": { "altitude": 300, "latitude": 45, "longitude": 2 },
        "signature": {
            "samplems": (signature.samples as u64 * 1000 / RATE as u64),
            "timestamp": now,
            "uri": format!("data:audio/vnd.shazam.sig;base64,{}", crate::services::base64(&signature.encode())),
        },
        "timestamp": now,
        "timezone": "Europe/Paris",
    });
    let url = format!(
        "https://amp.shazam.com/discovery/v5/en/US/android/-/tag/{}/{}\
         ?sync=true&webv3=true&sampling=true&connected=&shazamapiversion=v3&sharehub=true&video=v3",
        uuid().to_uppercase(),
        uuid(),
    );
    let http = crate::innertube::agent(Duration::from_secs(15));
    let reply = http
        .post(&url)
        .set("Content-Language", "en_US")
        .set("Content-Type", "application/json")
        .set("User-Agent", "Dalvik/2.1.0 (Linux; U; Android 13; Pixel 7 Build/TQ3A.230805.001)")
        .send_string(&body.to_string());
    match reply {
        Ok(r) => serde_json::from_str(&r.into_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string()),
        Err(ureq::Error::Status(429, _)) => Err("Too many songs looked up for now. Try again in a while.".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// A random version 4 UUID, written out with hyphens.
fn uuid() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut bytes = [0u8; 16];
    for (i, half) in bytes.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        h.write_usize(i);
        half.copy_from_slice(&h.finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

// ------------------------------------------------------------- signature

#[derive(Debug, Clone, Copy, PartialEq)]
struct Peak {
    /// Which 128 sample step it was found at.
    pass: u32,
    magnitude: u16,
    /// The FFT bin times 64, corrected between bins.
    bin: u16,
}

/// The peaks of some sound in Shazam's four frequency bands.
struct Signature {
    samples: u32,
    bands: [Vec<Peak>; 4],
}

const FFT: usize = 2048;
const BINS: usize = FFT / 2 + 1;

impl Signature {
    fn of(samples: &[i16]) -> Signature {
        let mut s = Generator::new();
        for chunk in samples.chunks_exact(128) {
            s.step(chunk);
        }
        Signature { samples: samples.len() as u32, bands: s.bands }
    }

    /// Shazam's binary form: a 48 byte header, then each band's peaks.
    fn encode(&self) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        let put = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
        put(&mut out, 0xcafe2580);
        put(&mut out, 0); // CRC, later
        put(&mut out, 0); // size after the header, later
        put(&mut out, 0x94119c00);
        for _ in 0..3 {
            put(&mut out, 0);
        }
        put(&mut out, 3 << 27); // 16 kHz
        put(&mut out, 0);
        put(&mut out, 0);
        put(&mut out, self.samples + (RATE as f32 * 0.24) as u32);
        put(&mut out, (15 << 19) + 0x40000);
        put(&mut out, 0x40000000);
        put(&mut out, 0); // size after the header again, later
        for (band, peaks) in self.bands.iter().enumerate() {
            if peaks.is_empty() {
                continue;
            }
            let mut body: Vec<u8> = Vec::new();
            let mut pass = 0u32;
            for p in peaks {
                if p.pass - pass >= 255 {
                    body.push(0xff);
                    body.extend_from_slice(&p.pass.to_le_bytes());
                    pass = p.pass;
                }
                body.push((p.pass - pass) as u8);
                body.extend_from_slice(&p.magnitude.to_le_bytes());
                body.extend_from_slice(&p.bin.to_le_bytes());
                pass = p.pass;
            }
            put(&mut out, 0x60030040 + band as u32);
            put(&mut out, body.len() as u32);
            let padding = (4 - body.len() % 4) % 4;
            out.extend_from_slice(&body);
            out.extend(std::iter::repeat_n(0u8, padding));
        }
        let size = (out.len() - 48) as u32;
        out[8..12].copy_from_slice(&size.to_le_bytes());
        out[52..56].copy_from_slice(&size.to_le_bytes());
        let crc = crc32(&out[8..]);
        out[4..8].copy_from_slice(&crc.to_le_bytes());
        out
    }
}

/// SongRec's signature generator: an FFT every 128 samples over the last
/// 2048, spread across neighbouring bins and steps, and the peaks that
/// stand out of that kept.
struct Generator {
    ring: Vec<i16>,
    ring_at: usize,
    window: Vec<f32>,
    fft: crate::analysis::Fft,
    outputs: Vec<[f32; BINS]>,
    outputs_at: u8,
    spread: Vec<[f32; BINS]>,
    spread_at: u8,
    done: u32,
    bands: [Vec<Peak>; 4],
}

impl Generator {
    fn new() -> Generator {
        Generator {
            ring: vec![0; FFT],
            ring_at: 0,
            // Hann, with its zeros at both ends left off.
            window: (0..FFT)
                .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * (i + 1) as f64 / (FFT + 1) as f64).cos() as f32)
                .collect(),
            fft: crate::analysis::Fft::new(FFT),
            outputs: vec![[0.0; BINS]; 256],
            outputs_at: 0,
            spread: vec![[0.0; BINS]; 256],
            spread_at: 0,
            done: 0,
            bands: Default::default(),
        }
    }

    fn step(&mut self, chunk: &[i16]) {
        self.do_fft(chunk);
        self.do_spread();
        self.done += 1;
        if self.done >= 46 {
            self.find_peaks();
        }
    }

    fn do_fft(&mut self, chunk: &[i16]) {
        self.ring[self.ring_at..self.ring_at + 128].copy_from_slice(chunk);
        self.ring_at = (self.ring_at + 128) & (FFT - 1);
        let mut re: Vec<f32> =
            (0..FFT).map(|i| self.ring[(i + self.ring_at) & (FFT - 1)] as f32 * self.window[i]).collect();
        let mut im = vec![0.0f32; FFT];
        self.fft.run(&mut re, &mut im);
        let out = &mut self.outputs[self.outputs_at as usize];
        for k in 0..BINS {
            out[k] = ((re[k] * re[k] + im[k] * im[k]) / (1 << 17) as f32).max(1e-10);
        }
        self.outputs_at = self.outputs_at.wrapping_add(1);
    }

    fn do_spread(&mut self) {
        let mut now = self.outputs[self.outputs_at.wrapping_sub(1) as usize];
        for k in 0..=1022 {
            now[k] = now[k].max(now[k + 1]).max(now[k + 2]);
        }
        self.spread[self.spread_at as usize] = now;
        for back in [1u8, 3, 6] {
            let former = &mut self.spread[self.spread_at.wrapping_sub(back) as usize];
            for k in 0..BINS {
                former[k] = former[k].max(now[k]);
            }
        }
        self.spread_at = self.spread_at.wrapping_add(1);
    }

    fn find_peaks(&mut self) {
        let fft = &self.outputs[self.outputs_at.wrapping_sub(46) as usize];
        let spread = &self.spread[self.spread_at.wrapping_sub(49) as usize];
        for bin in 10..=1014usize {
            let v = fft[bin];
            if v < 1.0 / 64.0 || v < spread[bin - 1] {
                continue;
            }
            // Above its neighbours in frequency...
            let mut around = 0.0f32;
            for off in [-10i32, -7, -4, -3, 1, 2, 5, 8] {
                around = around.max(spread[(bin as i32 + off) as usize]);
            }
            if v <= around {
                continue;
            }
            // ...and in time.
            for off in [-53i32, -45, 165, 172, 179, 186, 193, 200, 214, 221, 228, 235, 242, 249] {
                let other = &self.spread[((self.spread_at as i32 + off) & 255) as usize];
                around = around.max(other[bin - 1]);
            }
            if v <= around {
                continue;
            }
            let level = |x: f32| x.ln().max(1.0 / 64.0) * 1477.3 + 6144.0;
            let (mag, before, after) = (level(v), level(fft[bin - 1]), level(fft[bin + 1]));
            let curve = mag * 2.0 - before - after;
            let shift = (after - before) * 32.0 / curve;
            let corrected = ((bin as i32 * 64) + shift as i32) as u16;
            let hz = corrected as f32 * (RATE as f32 / 2.0 / 1024.0 / 64.0);
            let band = match hz as i32 {
                250..=519 => 0,
                520..=1449 => 1,
                1450..=3499 => 2,
                3500..=5500 => 3,
                _ => continue,
            };
            self.bands[band].push(Peak { pass: self.done - 46, magnitude: mag as u16, bin: corrected });
        }
    }
}

/// The usual CRC-32 (IEEE), as zip has it.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb88320 } else { crc >> 1 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_known_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
    }

    #[test]
    fn a_tone_makes_peaks_in_its_band() {
        // Two seconds of 440 Hz with a beat, which falls in the first band.
        let samples: Vec<i16> = (0..RATE as usize * 2)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let on = ((t * 4.0) as i32) % 2 == 0;
                if on { ((t * 440.0 * std::f32::consts::TAU).sin() * 12000.0) as i16 } else { 0 }
            })
            .collect();
        let s = Signature::of(&samples);
        assert!(!s.bands[0].is_empty());
        let bytes = s.encode();
        assert_eq!(&bytes[0..4], &0xcafe2580u32.to_le_bytes());
        assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize, bytes.len() - 48);
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), crc32(&bytes[8..]));
    }

    #[test]
    fn reads_a_match_out_of_a_reply() {
        let reply = json!({
            "matches": [{ "id": "1" }],
            "track": { "title": "Guide Light", "subtitle": "Wisp", "images": { "coverart": "https://x/c.jpg" } }
        });
        assert_eq!(
            heard_in(&reply),
            Some(Heard { title: "Guide Light".into(), artist: "Wisp".into(), cover: "https://x/c.jpg".into() })
        );
        assert_eq!(heard_in(&json!({ "matches": [] })), None);
    }

    /// Names a real recording. Run with a 16 kHz mono s16le file in
    /// TONEARM_HEARD: `cargo test -p tonearm-core recognises_a_file -- --ignored`.
    #[test]
    #[ignore]
    fn recognises_a_file() {
        let path = std::env::var("TONEARM_HEARD").unwrap();
        let bytes = std::fs::read(path).unwrap();
        let samples: Vec<i16> = bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let heard = recognise(&samples).unwrap();
        println!("{heard:?}");
        assert!(heard.is_some());
    }
}
