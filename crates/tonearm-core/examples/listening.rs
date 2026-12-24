//! Tries the listening stats from a terminal, in a profile folder of its own
//! (sign in there with the `account` example first, for the account's side):
//!
//!   cargo run -p tonearm-core --example listening -- <profile folder> play <video id> <title> <artist> <seconds>
//!   cargo run -p tonearm-core --example listening -- <profile folder> show | catch-up | clear

use tonearm_core::innertube::model::Item;
use tonearm_core::lastfm_stats::Period;
use tonearm_core::{listen, listening, store, words};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or("");
    store::set_home(std::path::PathBuf::from(arg(0)));
    match arg(1) {
        "play" => {
            let seconds: f32 = arg(5).parse().unwrap_or(180.0);
            let item = Item {
                title: arg(3).into(),
                subtitle: arg(4).into(),
                artists: vec![(arg(4).into(), None)],
                duration: words::clock_seconds(seconds),
                video_id: Some(arg(2).into()),
                ..Item::default()
            };
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let mut play = listen::Play::new(arg(2), at);
            play.heard.push((0.0, seconds / 2.0));
            listening::counted(&play, &item);
            play.heard[0].1 = seconds;
            listening::heard(&play);
        }
        "clear" => {
            listening::clear();
            // The account is told on a thread of its own.
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
        "catch-up" => listening::catch_up(|| println!("more")),
        _ => {}
    }
    let stats = listening::stats(Period::Week);
    println!("{} plays, {} minutes, {} songs, {} artists", stats.plays, stats.minutes, stats.songs, stats.artists);
    for top in &stats.top_songs {
        println!("  {} - {}: {} plays, {} min", top.item.title, top.item.subtitle, top.plays, top.minutes);
    }
}
