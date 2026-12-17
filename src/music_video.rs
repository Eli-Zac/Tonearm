//! A music video in the cover's place, in step with the song.
//!
//! YouTube serves the picture alone as H.264 in fragmented MP4, which
//! Windows' own MP4 reader does not read. So the start of the file and then
//! one fragment at a time are fetched here (`tonearm_core::fmp4` reads
//! them), and the frames go to Windows' H.264 decoder. The song's audio
//! plays as always; the video only follows its place, holding while it is
//! paused and fetching the fragment a seek lands in.

use crate::canvas::Clip;
use crate::images::Pixels;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use tonearm_core::fmp4::{self, Init, InitError, Sample};

/// Where the song is, in milliseconds, and whether it plays. None while the
/// engine has not opened this video's song yet.
pub type Clock = Box<dyn Fn() -> Option<(u64, bool)> + Send>;

/// How far the picture may be from the song before it jumps to it.
const DRIFT_MS: u64 = 1500;

/// Whether this computer's connection is paid by the amount, as Windows
/// marks a phone's hotspot or a capped plan. Not metered when it can't
/// tell.
pub fn metered() -> bool {
    #[cfg(windows)]
    {
        use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
        let cost = NetworkInformation::GetInternetConnectionProfile().and_then(|p| p.GetConnectionCost());
        if let Ok(cost) = cost {
            let kind = cost.NetworkCostType().unwrap_or(NetworkCostType::Unrestricted);
            return kind != NetworkCostType::Unrestricted && kind != NetworkCostType::Unknown
                || cost.Roaming().unwrap_or(false)
                || cost.OverDataLimit().unwrap_or(false);
        }
    }
    false
}

/// Plays the video at `url` (fetched with `headers`) in step with `clock`,
/// handing each frame to `show` with a blur of it for the background, no
/// wider than `width`. `failed` runs once if it cannot play at all.
pub fn play(
    url: String,
    headers: Vec<(String, String)>,
    width: u32,
    clock: Clock,
    show: impl Fn(Pixels, Pixels) + Send + 'static,
    failed: impl FnOnce(String) + Send + 'static,
) -> Clip {
    Clip::spawn("music-video", move |stop, paused| {
        if let Err(message) = run(&url, &headers, width, &clock, stop, paused, &show) {
            if !stop.load(Ordering::SeqCst) {
                failed(message);
            }
        }
    })
}

/// What a frame shows: `Some(true)` for a still cover, a square picture in
/// the middle with black down both sides; `Some(false)` for anything else;
/// `None` for a dark frame that can't tell yet, as many videos fade in.
pub fn square_cover(frame: &Pixels) -> Option<bool> {
    let (w, h) = (frame.width() as usize, frame.height() as usize);
    let side = w.saturating_sub(h) / 2;
    if h == 0 || side < w / 10 {
        return Some(false);
    }
    let bytes = frame.as_bytes();
    let light = |x: usize, y: usize| {
        let p = &bytes[(y * w + x) * 4..(y * w + x) * 4 + 3];
        p[0].max(p[1]).max(p[2])
    };
    // Every 4th pixel, keeping clear of the square's edge, where scaling
    // blurs the two together.
    let edge = (side / 20).max(2);
    let mut band = (0usize, 0usize);
    let mut middle = 0u64;
    let mut middle_count = 0u64;
    for y in (0..h).step_by(4) {
        for x in (0..side.saturating_sub(edge)).step_by(4).chain((w - side + edge..w).step_by(4)) {
            band.0 += 1;
            if light(x, y) > 24 {
                band.1 += 1;
            }
        }
        for x in (side + edge..w - side - edge).step_by(8) {
            middle += light(x, y) as u64;
            middle_count += 1;
        }
    }
    if middle_count == 0 || middle / middle_count < 24 {
        return None;
    }
    Some(band.0 > 0 && band.1 * 100 <= band.0)
}

fn fetch(http: &ureq::Agent, url: &str, headers: &[(String, String)], from: u64, to: u64) -> Result<Vec<u8>, String> {
    let mut request = http.get(url).set("Range", &format!("bytes={from}-{to}"));
    for (key, value) in headers {
        request = request.set(key, value);
    }
    let response = request.call().map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut response.into_reader(), &mut body).map_err(|e| e.to_string())?;
    Ok(body)
}

/// The start of the file: its setup and fragment index.
fn fetch_init(http: &ureq::Agent, url: &str, headers: &[(String, String)]) -> Result<Init, String> {
    let mut want = 64 * 1024;
    for _ in 0..4 {
        let bytes = fetch(http, url, headers, 0, want as u64 - 1)?;
        match fmp4::parse_init(&bytes) {
            Ok(init) => return Ok(init),
            Err(InitError::NeedMore(n)) if bytes.len() >= want => want = n + 64 * 1024,
            Err(InitError::NeedMore(_)) => return Err("the video's start is cut short".into()),
            Err(InitError::Bad(why)) => return Err(why),
        }
    }
    Err("the video's start is too long".into())
}

/// Fetches fragments one after another from where it is told, on a thread
/// of its own, so a slow fetch never holds up the frames. A new place
/// (a seek) comes with a new number; what it sends carries the number.
fn fetcher(
    http: ureq::Agent,
    url: String,
    headers: Vec<(String, String)>,
    init: Init,
    places: mpsc::Receiver<(u64, usize)>,
    out: mpsc::SyncSender<(u64, Vec<Sample>)>,
) {
    let Ok((mut round, mut next)) = places.recv() else { return };
    loop {
        // The latest place asked for wins.
        while let Ok((r, at)) = places.try_recv() {
            (round, next) = (r, at);
        }
        let Some(fragment) = init.fragments.get(next).copied() else {
            // Past the end: wait for a seek.
            match places.recv() {
                Ok((r, at)) => (round, next) = (r, at),
                Err(_) => return,
            }
            continue;
        };
        let end = fragment.offset + fragment.size as u64 - 1;
        let samples = fetch(&http, &url, &headers, fragment.offset, end)
            .and_then(|bytes| fmp4::parse_fragment(&bytes, fragment.offset, &init));
        match samples {
            Ok(samples) => {
                if out.send((round, samples)).is_err() {
                    return;
                }
                next += 1;
            }
            // A dropped connection: a moment, then the same fragment again.
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    url: &str,
    headers: &[(String, String)],
    width: u32,
    clock: &Clock,
    stop: &AtomicBool,
    paused: &AtomicBool,
    show: &dyn Fn(Pixels, Pixels),
) -> Result<(), String> {
    let http = tonearm_core::innertube::agent(Duration::from_secs(15));
    let init = fetch_init(&http, url, headers)?;
    let (place_tx, place_rx) = mpsc::channel();
    let (frames_tx, frames_rx) = mpsc::sync_channel(2);
    {
        let (http, url, headers, init) = (http.clone(), url.to_string(), headers.to_vec(), init.clone());
        std::thread::Builder::new()
            .name("music-video-fetch".into())
            .spawn(move || fetcher(http, url, headers, init, place_rx, frames_tx))
            .map_err(|e| e.to_string())?;
    }
    let mut decoder = decode::Decoder::new(&init, width)?;
    let mut round = 0u64;
    let mut waiting: std::collections::VecDeque<Sample> = Default::default();
    // The last frame shown, in ms into the video. None before the first
    // since a seek, when where it sought stands in for it.
    let mut last: Option<u64> = None;
    let mut sought: Option<u64> = None;
    let mut blur: Option<Pixels> = None;
    let mut shown = 0usize;
    while !stop.load(Ordering::SeqCst) {
        let Some((now, playing)) = clock() else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        // Far from where the song is (a seek, or the start): fetch from
        // where the song is, and start the picture again there. Until the
        // first frame comes, where it sought counts, with time for a fetch.
        let far = match (last, sought) {
            (Some(at), _) => now.abs_diff(at) > DRIFT_MS,
            (None, Some(at)) => now.abs_diff(at) > DRIFT_MS * 4,
            (None, None) => true,
        };
        if far {
            if let Some(at) = last {
                eprintln!("music video: {} ms from the song, starting again there", now as i64 - at as i64);
            }
            round += 1;
            waiting.clear();
            decoder.flush()?;
            last = None;
            sought = Some(now);
            let _ = place_tx.send((round, init.fragment_at(now)));
        }
        // Frames due by now, decoded as they are needed.
        while decoder.ready() < 3 {
            let Some(sample) = waiting.pop_front().or_else(|| {
                // New samples, dropping any from before the last seek.
                loop {
                    match frames_rx.recv_timeout(Duration::from_millis(15)) {
                        Ok((r, samples)) if r == round => {
                            waiting.extend(samples);
                            return waiting.pop_front();
                        }
                        Ok(_) => continue,
                        Err(_) => return None,
                    }
                }
            }) else {
                break;
            };
            // After a seek, nothing decodes until a keyframe.
            if last.is_none() && decoder.ready() == 0 && !sample.key && !decoder.started() {
                continue;
            }
            decoder.feed(&sample)?;
        }
        if paused.load(Ordering::SeqCst) || !playing {
            std::thread::sleep(Duration::from_millis(30));
            // A paused song still shows the frame where it is, as after a seek.
            if last.is_some() {
                continue;
            }
        }
        match decoder.next_time() {
            Some(at) if at <= now + 15 => {
                // Too late to show: let it go, unless it is the only one.
                if at + 120 < now && decoder.ready() > 1 {
                    decoder.skip();
                    continue;
                }
                let Some(pixels) = decoder.take()? else { continue };
                // The background blur every second or so: it barely moves.
                if shown % 30 == 0 || blur.is_none() {
                    blur = Some(crate::blur::backdrop(&pixels));
                }
                shown += 1;
                last = Some(at);
                show(pixels, blur.clone().unwrap());
            }
            Some(at) => std::thread::sleep(Duration::from_millis((at - now).min(15))),
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    Ok(())
}

#[cfg(windows)]
mod decode {
    use super::*;
    use std::collections::VecDeque;
    use std::mem::ManuallyDrop;
    use windows::core::Interface;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

    /// MF_VERSION from mfapi.h.
    const MF_VERSION: u32 = (0x0002 << 16) | 0x0070;

    /// Windows' H.264 decoder, turning samples into NV12 frames, and those
    /// into RGBA at the width asked for.
    pub struct Decoder {
        mft: IMFTransform,
        /// Frames decoded and not shown yet, by time in ms.
        out: VecDeque<(u64, IMFSample)>,
        /// The decoded picture's coded size, and the part of it to show.
        coded: (u32, u32),
        shown: (u32, u32),
        /// How much each side is divided by for the width asked for.
        step: u32,
        provides_samples: bool,
        out_size: u32,
        fed: bool,
    }

    fn err(e: windows::core::Error) -> String {
        e.to_string()
    }

    impl Decoder {
        pub fn new(init: &Init, width: u32) -> Result<Decoder, String> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(err)?;
                let mft: IMFTransform =
                    CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER).map_err(err)?;
                let input = MFCreateMediaType().map_err(err)?;
                input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(err)?;
                input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).map_err(err)?;
                let size = (u64::from(init.width) << 32) | u64::from(init.height);
                input.SetUINT64(&MF_MT_FRAME_SIZE, size).map_err(err)?;
                input
                    .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                    .map_err(err)?;
                mft.SetInputType(0, &input, 0).map_err(err)?;
                let mut decoder = Decoder {
                    mft,
                    out: VecDeque::new(),
                    coded: (init.width as u32, init.height as u32),
                    shown: (init.width as u32, init.height as u32),
                    step: if init.width as u32 >= width * 2 { 2 } else { 1 },
                    provides_samples: false,
                    out_size: 0,
                    fed: false,
                };
                decoder.set_output()?;
                decoder.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(err)?;
                decoder.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(err)?;
                Ok(decoder)
            }
        }

        /// Picks NV12 out, and reads the size frames come in.
        unsafe fn set_output(&mut self) -> Result<(), String> {
            let mut index = 0;
            loop {
                let kind = self.mft.GetOutputAvailableType(0, index).map_err(|_| "the decoder gives no NV12".to_string())?;
                if kind.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12) {
                    self.mft.SetOutputType(0, &kind, 0).map_err(err)?;
                    break;
                }
                index += 1;
            }
            let current = self.mft.GetOutputCurrentType(0).map_err(err)?;
            if let Ok(size) = current.GetUINT64(&MF_MT_FRAME_SIZE) {
                self.coded = ((size >> 32) as u32, size as u32);
            }
            self.shown = (self.shown.0.min(self.coded.0), self.shown.1.min(self.coded.1));
            let info = self.mft.GetOutputStreamInfo(0).map_err(err)?;
            self.provides_samples = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
            self.out_size = info.cbSize.max(self.coded.0 * self.coded.1 * 3 / 2);
            Ok(())
        }

        pub fn started(&self) -> bool {
            self.fed
        }

        pub fn ready(&self) -> usize {
            self.out.len()
        }

        /// When the next frame shows, in ms into the video.
        pub fn next_time(&self) -> Option<u64> {
            self.out.front().map(|(t, _)| *t)
        }

        pub fn skip(&mut self) {
            self.out.pop_front();
        }

        /// Forgets everything in hand, for a seek.
        pub fn flush(&mut self) -> Result<(), String> {
            self.out.clear();
            self.fed = false;
            unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0).map_err(err) }
        }

        pub fn feed(&mut self, sample: &Sample) -> Result<(), String> {
            unsafe {
                let buffer = MFCreateMemoryBuffer(sample.data.len() as u32).map_err(err)?;
                let mut data: *mut u8 = std::ptr::null_mut();
                buffer.Lock(&mut data, None, None).map_err(err)?;
                std::ptr::copy_nonoverlapping(sample.data.as_ptr(), data, sample.data.len());
                buffer.Unlock().map_err(err)?;
                buffer.SetCurrentLength(sample.data.len() as u32).map_err(err)?;
                let input = MFCreateSample().map_err(err)?;
                input.AddBuffer(&buffer).map_err(err)?;
                input.SetSampleTime(sample.time_ms as i64 * 10_000).map_err(err)?;
                input.SetSampleDuration(sample.duration_ms as i64 * 10_000).map_err(err)?;
                loop {
                    match self.mft.ProcessInput(0, &input, 0) {
                        Ok(()) => break,
                        // Full: take what it has decoded, then try again.
                        Err(e) if e.code() == MF_E_NOTACCEPTING => {
                            if !self.drain()? {
                                return Ok(());
                            }
                        }
                        Err(e) => return Err(err(e)),
                    }
                }
                self.fed = true;
                self.drain()?;
                Ok(())
            }
        }

        /// Takes the frames the decoder has ready. Whether it gave any.
        unsafe fn drain(&mut self) -> Result<bool, String> {
            let mut any = false;
            loop {
                let given = if self.provides_samples {
                    None
                } else {
                    let buffer = MFCreateMemoryBuffer(self.out_size).map_err(err)?;
                    let sample = MFCreateSample().map_err(err)?;
                    sample.AddBuffer(&buffer).map_err(err)?;
                    Some(sample)
                };
                let mut out = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(given),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let result = self.mft.ProcessOutput(0, &mut out, &mut status);
                let sample = ManuallyDrop::take(&mut out[0].pSample);
                drop(ManuallyDrop::take(&mut out[0].pEvents));
                match result {
                    Ok(()) => {
                        if let Some(sample) = sample {
                            let time = sample.GetSampleTime().unwrap_or(0).max(0) as u64 / 10_000;
                            // In time order: the decoder gives them out in it.
                            self.out.push_back((time, sample));
                            any = true;
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(any),
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.set_output()?,
                    Err(e) => return Err(err(e)),
                }
            }
        }

        /// The next frame as RGBA, at the width asked for.
        pub fn take(&mut self) -> Result<Option<Pixels>, String> {
            let Some((_, sample)) = self.out.pop_front() else { return Ok(None) };
            let (step, (cw, ch), (sw, sh)) = (self.step as usize, self.coded, self.shown);
            let (ow, oh) = ((sw as usize / step) & !1, (sh as usize / step) & !1);
            let mut pixels = Pixels::new(ow as u32, oh as u32);
            unsafe {
                let buffer = sample.ConvertToContiguousBuffer().map_err(err)?;
                let out = pixels.make_mut_bytes();
                let mut convert = |base: *const u8, pitch: usize| {
                    let y_plane = std::slice::from_raw_parts(base, pitch * ch as usize);
                    let uv_plane = std::slice::from_raw_parts(base.add(pitch * ch as usize), pitch * ch as usize / 2);
                    nv12_to_rgba(y_plane, uv_plane, pitch, step, ow, oh, out);
                };
                if let Ok(two_d) = buffer.cast::<IMF2DBuffer>() {
                    let mut first: *mut u8 = std::ptr::null_mut();
                    let mut pitch = 0i32;
                    two_d.Lock2D(&mut first, &mut pitch).map_err(err)?;
                    convert(first, pitch.unsigned_abs() as usize);
                    two_d.Unlock2D().map_err(err)?;
                } else {
                    let mut data: *mut u8 = std::ptr::null_mut();
                    buffer.Lock(&mut data, None, None).map_err(err)?;
                    convert(data, cw as usize);
                    buffer.Unlock().map_err(err)?;
                }
            }
            Ok(Some(pixels))
        }
    }

    impl Drop for Decoder {
        fn drop(&mut self) {
            unsafe {
                let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
                let _ = MFShutdown();
            }
        }
    }

    /// NV12 (a full-size Y plane, then U and V interleaved at half size) to
    /// RGBA, BT.709 limited range as YouTube's video is, taking every
    /// `step`th pixel.
    fn nv12_to_rgba(y: &[u8], uv: &[u8], pitch: usize, step: usize, ow: usize, oh: usize, out: &mut [u8]) {
        for oy in 0..oh {
            let sy = oy * step;
            let y_row = &y[sy * pitch..];
            let uv_row = &uv[(sy / 2) * pitch..];
            let dest = &mut out[oy * ow * 4..(oy + 1) * ow * 4];
            for ox in 0..ow {
                let sx = ox * step;
                let c = 298 * (y_row[sx] as i32 - 16);
                let u = uv_row[sx & !1] as i32 - 128;
                let v = uv_row[(sx & !1) + 1] as i32 - 128;
                let r = (c + 459 * v + 128) >> 8;
                let g = (c - 55 * u - 136 * v + 128) >> 8;
                let b = (c + 541 * u + 128) >> 8;
                let px = &mut dest[ox * 4..ox * 4 + 4];
                px[0] = r.clamp(0, 255) as u8;
                px[1] = g.clamp(0, 255) as u8;
                px[2] = b.clamp(0, 255) as u8;
                px[3] = 255;
            }
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn grey_stays_grey_and_white_is_white() {
            // A 2x2 picture: Y 235 is white, 16 black; U and V at 128 are no colour.
            let y = [235, 16, 126, 126];
            let uv = [128, 128];
            let mut out = [0u8; 16];
            super::nv12_to_rgba(&y, &uv, 2, 1, 2, 2, &mut out);
            assert_eq!(&out[0..4], &[255, 255, 255, 255]);
            assert_eq!(&out[4..8], &[0, 0, 0, 255]);
            assert!(out[8..11].iter().all(|&c| (126..=130).contains(&c)), "{:?}", &out[8..12]);
        }
    }
}

#[cfg(not(windows))]
mod decode {
    use super::*;

    pub struct Decoder;

    impl Decoder {
        pub fn new(_: &Init, _: u32) -> Result<Decoder, String> {
            Err("Music videos play on Windows only".into())
        }
        pub fn started(&self) -> bool { false }
        pub fn ready(&self) -> usize { 0 }
        pub fn next_time(&self) -> Option<u64> { None }
        pub fn skip(&mut self) {}
        pub fn flush(&mut self) -> Result<(), String> { Ok(()) }
        pub fn feed(&mut self, _: &Sample) -> Result<(), String> { Ok(()) }
        pub fn take(&mut self) -> Result<Option<Pixels>, String> { Ok(None) }
    }
}
