//! Signed out: opens a video's audio stream as the player does and seeks far
//! ahead, to see whether the seek lands, fails, or waits for the download.
//! `cargo run -p tonearm-core --example far_seek -- <video id> [seconds]`

use std::time::Instant;
use tonearm_core::audio::HttpSource;
use tonearm_core::decode::Track;

fn main() {
    let mut args = std::env::args().skip(1);
    let id = args.next().expect("a video id");
    let to: f64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(1500.0);
    let resolver = tonearm_core::resolver::default().expect("a resolver");
    let stream = resolver.resolve(&id).expect("a stream");
    println!("stream: {} s, {:?}", stream.duration, tonearm_core::resolver::quality(&stream.url));
    let source = HttpSource::open(stream.url, stream.headers, None);
    let started = Instant::now();
    let mut track = Track::open(Box::new(source), 48_000).expect("open");
    println!("opened in {:?}, duration {:?}", started.elapsed(), rodio::Source::total_duration(&track));
    let started = Instant::now();
    let result = rodio::Source::try_seek(&mut track, std::time::Duration::from_secs_f64(to));
    println!("seek to {to} s: {:?} after {:?}", result.map_err(|e| e.to_string()), started.elapsed());
}
