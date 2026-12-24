//! Turns a streaming M4A into samples for rodio.
//!
//! Two rodio 0.20 problems make us do this ourselves.
//!
//! First, rodio's own symphonia decoder tells symphonia the stream length
//! is unknown. symphonia's MP4 reader needs the length to walk YouTube's
//! fragmented files, fails with a seek error, and rodio panics on it.
//!
//! Second, rodio converts sample rates in short spans and starts a fresh
//! converter for each one. Every restart nudges the timing, dozens of times
//! a second, and that is audible as crackle. So we resample here, in one
//! continuous pass, to the output device's own rate. rodio then sees
//! matching rates and passes the samples straight through.

use crate::karaoke::VoiceDown;
use rodio::source::SeekError;
use rodio::Source;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use symphonia::core::audio::{SampleBuffer, SignalSpec};
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{Time, TimeBase};

/// Bad packets in a row before we give up on a track.
const MAX_BAD_PACKETS: usize = 8;

/// How long a track blends into its stand-in, in seconds. The two are the same
/// sound, so this only hides where they differ.
const BLEND: f64 = 0.03;

/// The longest a track that has run out waits for a stand-in on its way.
const STAND_IN_WAIT: Duration = Duration::from_secs(20);

/// Another file of the same song, at another quality, to carry a track on
/// with when its own can't be had to the end: opened off the audio thread,
/// and taken over from inside the track, so what plays it never knows.
#[derive(Default)]
pub struct StandIn {
    /// Something is in `slot`: read on every frame, so kept out of the lock.
    here: AtomicBool,
    slot: Mutex<Slot>,
    changed: Condvar,
}

#[derive(Default)]
enum Slot {
    #[default]
    None,
    /// For the song streaming from this link.
    Coming(String),
    Ready(Box<Ready>),
}

/// A stand-in ready to take over.
pub struct Ready {
    /// Stands where the track it is for is at `from`, both in seconds; its
    /// own times are `shift` later.
    pub track: Track,
    pub from: f64,
    pub shift: f64,
    /// The links the song leaves and goes over to.
    pub links: (String, String),
}

impl StandIn {
    /// One is on its way: a track that runs out waits for it.
    pub fn coming(&self, url: String) {
        *self.slot.lock().unwrap() = Slot::Coming(url);
        self.here.store(true, Ordering::SeqCst);
    }

    /// It is here, or with None, can't be had.
    pub fn arrive(&self, ready: Option<Ready>) {
        let here = ready.is_some();
        *self.slot.lock().unwrap() = ready.map_or(Slot::None, |ready| Slot::Ready(Box::new(ready)));
        self.here.store(here, Ordering::SeqCst);
        self.changed.notify_all();
    }

    /// The stand-in once the track is at `now`; with `wait`, whatever the
    /// time, waiting for one on its way.
    fn take(&self, now: f64, wait: bool) -> Option<Box<Ready>> {
        if !self.here.load(Ordering::Relaxed) {
            return None;
        }
        let mut slot = self.slot.lock().unwrap();
        if let (true, Slot::Coming(url)) = (wait, &*slot) {
            let url = url.clone();
            crate::play_status::starved(&url, true);
            slot = self.changed.wait_timeout_while(slot, STAND_IN_WAIT, |slot| matches!(slot, Slot::Coming(_))).unwrap().0;
            crate::play_status::starved(&url, false);
        }
        match &*slot {
            Slot::Ready(ready) if wait || now >= ready.from => {}
            _ => return None,
        }
        self.here.store(false, Ordering::SeqCst);
        match std::mem::take(&mut *slot) {
            Slot::Ready(ready) => Some(ready),
            _ => None,
        }
    }
}

/// How far into `later` the sound of `this` starts, in samples: where the two
/// are most alike. None when nowhere is (silence, or another recording).
pub fn lines_up(this: &[f32], later: &[f32]) -> Option<usize> {
    let power = |x: &[f32]| x.iter().map(|s| s * s).sum::<f32>();
    let whole = power(this);
    if this.is_empty() || later.len() < this.len() || whole < 1e-4 {
        return None;
    }
    let alike = |at: usize| {
        let there = &later[at..at + this.len()];
        let both = (whole * power(there)).sqrt();
        if both <= 0.0 { 0.0 } else { this.iter().zip(there).map(|(a, b)| a * b).sum::<f32>() / both }
    };
    let best = (0..=later.len() - this.len()).map(|at| (at, alike(at))).max_by(|a, b| a.1.total_cmp(&b.1))?;
    (best.1 > 0.8).then_some(best.0)
}

pub struct Track {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    spec: SignalSpec,
    channels: usize,
    duration: Option<Duration>,
    /// Decoded input, interleaved. Starts one frame before `position` so
    /// the interpolator always has a frame behind it.
    input: Vec<f32>,
    /// Where the next output frame falls, in input frames from the start
    /// of `input`.
    position: f64,
    /// Input frames per output frame.
    step: f64,
    /// Input frames per output frame at normal speed, and the speed the
    /// track plays at. `step` is their product.
    base_step: f64,
    speed: f64,
    /// The track's time base, to turn packet times into frames.
    time_base: Option<TimeBase>,
    /// When the first packet decoded since the last restart starts.
    first_ts: Option<u64>,
    output_rate: u32,
    /// The output frame being handed out, and how far through it we are.
    frame: Vec<f32>,
    channel: usize,
    ended: bool,
    /// Where in the song the frame at 1 in `input` is, in seconds.
    at: f64,
    stand_in: Option<Arc<StandIn>>,
    /// The track this one stands in for, still heard for the blend, and how
    /// many frames of it are left.
    leaving: Option<(Box<Track>, usize)>,
    /// Turns the singing down, for a song that plays, and how many frames of
    /// `input` it is done with. Those after are not to be played yet.
    voice: Option<Box<VoiceDown>>,
    clean: usize,
}

impl Track {
    /// Where another file to carry on with is put, should this one's fail.
    pub fn stand_by(&mut self, stand_in: Arc<StandIn>) {
        self.stand_in = Some(stand_in);
    }

    /// Lets its singing be turned down, from its first sample on: call it
    /// before the track plays. Blocks for a moment if it is down already.
    pub fn sing_along(&mut self, mut voice: VoiceDown) {
        voice.get_ready();
        self.voice = Some(Box::new(voice));
        self.clean = 0;
        self.quieten();
    }

    /// Takes the singing out between two of the song's own seconds, until
    /// it seeks.
    pub fn quieten_between(&mut self, from: f64, to: f64) {
        if let Some(voice) = &mut self.voice {
            voice.quieten_between(from, to);
        }
    }

    /// Turns the singing down in what has been decoded since.
    fn quieten(&mut self) {
        self.clean = match &mut self.voice {
            Some(voice) => {
                let start = self.at - 1.0 / self.spec.rate as f64;
                voice.run(&mut self.input, self.channels, self.spec.rate, start, self.clean, self.ended)
            }
            None => self.frames(),
        };
    }

    /// Where in the song the next frame is, in seconds.
    fn now(&self) -> f64 {
        self.at + (self.position - 1.0) / self.spec.rate as f64
    }

    /// Whether `other` can stand in: a player told the shape of the sound
    /// once isn't told again.
    pub fn same_shape(&self, other: &Track) -> bool {
        (self.channels, self.output_rate) == (other.channels, other.output_rate)
    }

    #[cfg(test)]
    pub(crate) fn stand_in_ready(&self) -> bool {
        self.stand_in.as_ref().is_some_and(|s| matches!(*s.slot.lock().unwrap(), Slot::Ready(_)))
    }

    /// Goes on as its stand-in if it is time to. `out`: this one has no more,
    /// so whatever the time.
    fn hand_over(&mut self, out: bool) -> bool {
        let now = self.now();
        let Some(ready) = self.stand_in.as_ref().and_then(|s| s.take(now, out)) else {
            return false;
        };
        let Ready { track, from, shift, links } = *ready;
        let mut next = Box::new(track);
        // It waits at `from`. Further on (sought there, or it came late), it
        // has to go there too.
        if (now - from).abs() > 0.001 && next.try_seek(Duration::from_secs_f64((now + shift).max(0.0))).is_err() {
            return false;
        }
        next.set_speed(self.speed);
        if let Some((from, to)) = self.voice.as_ref().and_then(|voice| voice.quiet()) {
            next.quieten_between(from + shift, to + shift);
        }
        std::mem::swap(self, &mut *next);
        crate::play_status::switched(&links.0, &links.1);
        crate::audio::note(&format!("audio: the song carries on in another file from {now:.1} s"));
        if !out {
            let frames = (BLEND * self.output_rate as f64) as usize;
            self.leaving = Some((next, frames));
        }
        true
    }

    /// `output_rate` is the device rate. Zero keeps the track's own rate.
    /// A source that says it cannot seek opens from the head of the file
    /// alone. A seekable one has every fragment header read first.
    pub fn open(source: Box<dyn MediaSource>, output_rate: u32) -> Result<Track, String> {
        let stream = MediaSourceStream::new(source, Default::default());
        let mut hint = Hint::new();
        hint.with_extension("m4a").mime_type("audio/mp4");
        let options = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let probed = symphonia::default::get_probe()
            .format(&hint, stream, &options, &MetadataOptions::default())
            .map_err(describe)?;
        let format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or("The stream has no audio track")?;
        let track_id = track.id;
        let time_base = track.codec_params.time_base;
        let duration = track
            .codec_params
            .time_base
            .zip(track.codec_params.n_frames)
            .map(|(base, frames)| {
                let time = base.calc_time(frames);
                Duration::from_secs_f64(time.seconds as f64 + time.frac)
            })
            // A file put together as it was made says 0.
            .filter(|length| !length.is_zero());
        let decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(describe)?;
        let mut track = Track {
            format,
            decoder,
            track_id,
            spec: SignalSpec::new(44_100, Default::default()),
            channels: 0,
            duration,
            input: Vec::new(),
            position: 1.0,
            step: 1.0,
            base_step: 1.0,
            speed: 1.0,
            time_base,
            first_ts: None,
            output_rate,
            frame: Vec::new(),
            channel: 0,
            ended: false,
            at: 0.0,
            stand_in: None,
            leaving: None,
            voice: None,
            clean: 0,
        };
        if !track.restart(0)? {
            return Err("The stream has no audio".into());
        }
        Ok(track)
    }

    /// Decodes the next packet that ends after `skip_before` (in track
    /// time base units) and appends it to `input`. False at the end.
    fn decode_more(&mut self, skip_before: u64) -> Result<bool, String> {
        let mut bad = 0;
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                // symphonia reports the end of a stream as an EOF IO error.
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false)
                }
                Err(Error::ResetRequired) => return Ok(false),
                Err(e) => return Err(describe(e)),
            };
            if packet.track_id() != self.track_id || packet.ts() + packet.dur() <= skip_before {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    if decoded.frames() == 0 {
                        continue;
                    }
                    self.first_ts.get_or_insert(packet.ts());
                    let mut samples = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                    samples.copy_interleaved_ref(decoded);
                    if self.channels == 0 {
                        self.spec = spec;
                        self.channels = spec.channels.count().max(1);
                        let rate = if self.output_rate == 0 {
                            spec.rate
                        } else {
                            self.output_rate
                        };
                        self.output_rate = rate;
                        self.base_step = spec.rate as f64 / rate as f64;
                        self.step = self.base_step * self.speed;
                    }
                    let channels = spec.channels.count().max(1);
                    if channels == self.channels {
                        self.input.extend_from_slice(samples.samples());
                    } else {
                        // A track that changes layout midway. Not seen on
                        // YouTube, but keep the frame size steady anyway.
                        for frame in samples.samples().chunks(channels) {
                            for c in 0..self.channels {
                                self.input.push(frame[c.min(channels - 1)]);
                            }
                        }
                    }
                    return Ok(true);
                }
                Err(Error::DecodeError(_)) if bad < MAX_BAD_PACKETS => bad += 1,
                Err(e) => return Err(describe(e)),
            }
        }
    }

    /// Clears the resampler and fills it from the next packet on. The
    /// first frame is repeated once so there is a frame behind the start.
    fn restart(&mut self, skip_before: u64) -> Result<bool, String> {
        self.input.clear();
        self.frame.clear();
        self.channel = 0;
        self.ended = false;
        self.first_ts = None;
        self.leaving = None;
        self.clean = 0;
        if let Some(voice) = &mut self.voice {
            voice.restart();
        }
        if !self.decode_more(skip_before)? {
            self.ended = true;
            return Ok(false);
        }
        // The packet starts at or before `skip_before`. Drop the frames
        // ahead of it, so a seek lands on the very frame asked for. Beat
        // matching lines songs up by these positions.
        if let (Some(base), Some(first)) = (self.time_base, self.first_ts) {
            let start = base.calc_time(first.max(skip_before));
            self.at = start.seconds as f64 + start.frac;
            if skip_before > first {
                let early = base.calc_time(skip_before - first);
                let frames = ((early.seconds as f64 + early.frac) * self.spec.rate as f64).round() as usize;
                let frames = frames.min(self.frames().saturating_sub(1));
                self.input.drain(..frames * self.channels);
            }
        }
        let first = self.input[..self.channels].to_vec();
        self.input.splice(0..0, first);
        self.position = 1.0;
        self.quieten();
        Ok(true)
    }

    /// Plays faster or slower, by `speed` times. The pitch moves with it,
    /// as on a turntable. Takes effect from the next frame.
    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed.clamp(0.5, 2.0);
        self.step = self.base_step * self.speed;
    }

    /// The rate the track was recorded at, in frames a second.
    pub fn source_rate(&self) -> u32 {
        self.spec.rate
    }

    fn frames(&self) -> usize {
        self.input.len() / self.channels.max(1)
    }

    /// Computes the next output frame into `self.frame`. False at the end.
    fn next_frame(&mut self) -> bool {
        self.hand_over(false);
        // The interpolator reads frames i - 1 to i + 2.
        while !self.ended && self.position as usize + 2 >= self.clean {
            match self.decode_more(0) {
                Ok(true) => {}
                Ok(false) => self.ended = true,
                Err(_) => {
                    if !self.hand_over(true) {
                        self.ended = true;
                    }
                }
            }
            self.quieten();
        }
        let i = self.position as usize;
        let frames = self.frames();
        if i + 1 >= frames {
            return false;
        }
        let t = (self.position - i as f64) as f32;
        let n = self.channels;
        self.frame.clear();
        for c in 0..n {
            let at = |k: usize| self.input[k.min(frames - 1) * n + c];
            let (y0, y1, y2, y3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
            // 4 point, 3rd order Hermite.
            let c1 = 0.5 * (y2 - y0);
            let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
            let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
            self.frame.push(((c3 * t + c2) * t + c1) * t + y1);
        }
        if let Some((mut old, left)) = self.leaving.take() {
            if left > 0 && old.next_frame() {
                let old_part = left as f32 / (BLEND * self.output_rate as f64) as f32;
                for (new, old) in self.frame.iter_mut().zip(&old.frame) {
                    *new += (old - *new) * old_part;
                }
                self.leaving = Some((old, left - 1));
            }
        }
        self.position += self.step;
        // Drop frames we no longer need, keeping one behind.
        let used = self.position as usize;
        if used > 4096 {
            let drop = used - 1;
            self.input.drain(..drop * n);
            self.clean -= drop;
            self.position -= drop as f64;
            self.at += drop as f64 / self.spec.rate as f64;
        }
        true
    }
}

fn describe(error: Error) -> String {
    match error {
        Error::Unsupported(what) => format!("Cannot decode this track: unsupported {what}"),
        // Download errors already read well. Others get the same prefix.
        Error::IoError(e) => {
            let text = e.to_string();
            if text.starts_with(crate::audio::STREAM_FAILED) {
                text
            } else {
                format!("{}: {e}", crate::audio::STREAM_FAILED)
            }
        }
        e => format!("Cannot decode this track: {e}"),
    }
}

impl Iterator for Track {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.channel >= self.frame.len() {
            if !self.next_frame() {
                return None;
            }
            self.channel = 0;
        }
        let sample = self.frame[self.channel];
        self.channel += 1;
        Some(sample)
    }

    /// A lower bound from what is already decoded. rodio's channel
    /// converter underflows if this drops to zero midway through a frame.
    fn size_hint(&self) -> (usize, Option<usize>) {
        let ahead = (self.clean as f64 - self.position - 2.0) / self.step;
        let frames = if ahead > 0.0 { ahead as usize } else { 0 };
        (
            self.frame.len() - self.channel + frames * self.channels,
            None,
        )
    }
}

impl Source for Track {
    fn current_frame_len(&self) -> Option<usize> {
        // The format never changes midway, so there are no spans to report.
        None
    }

    fn channels(&self) -> u16 {
        self.channels.max(1) as u16
    }

    fn sample_rate(&self) -> u32 {
        self.output_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.duration
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        let sought = self.seek_here(position);
        if sought.is_ok() && !self.ended {
            return sought;
        }
        // Past where its own file goes: the stand-in has the rest.
        self.at = position.as_secs_f64();
        self.position = 1.0;
        if self.hand_over(true) { Ok(()) } else { sought }
    }
}

impl Track {
    fn seek_here(&mut self, position: Duration) -> Result<(), SeekError> {
        let mut position = position;
        if let Some(total) = self.duration {
            position = position.min(total.saturating_sub(Duration::from_millis(50)));
        }
        let time = Time::new(position.as_secs(), position.subsec_nanos() as f64 / 1e9);
        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| SeekError::Other(Box::new(e)))?;
        self.decoder.reset();
        // Seeks land on a packet boundary at or before the target. Skip the
        // packets that end before it. AAC packets are about 23 ms long, so
        // this is accurate enough to hear.
        self.restart(seeked.required_ts)
            .map_err(|e| SeekError::Other(Box::new(std::io::Error::other(e))))?;
        Ok(())
    }
}
