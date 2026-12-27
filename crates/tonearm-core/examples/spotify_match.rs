//! What the Spotify matcher finds for one song, anonymous and with its notes
//! kept in a scratch profile (set TONEARM_PROFILE): `cargo run -p
//! tonearm-core --example spotify_match -- "<title>" "<artist>" "<album>" <seconds>...`
//! tries each length given, and lists the songs a search for it offers.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 4 {
        println!("usage: spotify_match <title> <artist> <album> <seconds>...");
        return;
    }
    let client = tonearm_core::innertube::Client::new();
    for seconds in &args[3..] {
        let secs: u64 = seconds.parse().unwrap_or(0);
        let track = tonearm_core::spotify::Track {
            id: format!("probe-{seconds}"),
            title: args[0].clone(),
            artists: vec![args[1].clone()],
            album: args[2].clone(),
            duration_ms: secs * 1000,
            ..Default::default()
        };
        match tonearm_core::spotify::find(&client, &track) {
            Some(item) => println!("{seconds}s -> {} | {} | {}", item.title, item.subtitle, item.video_id.unwrap_or_default()),
            None => println!("{seconds}s -> no match"),
        }
    }
    for tab in [1, 2] {
        if let Ok(page) = client.search_in(&format!("{} {}", args[0], args[1]), tab) {
            for item in page.shelves.iter().flat_map(|s| s.items.iter()).filter(|i| i.video_id.is_some()).take(6) {
                println!("tab {tab}: {} | {} | {}", item.title, item.subtitle, item.video_id.clone().unwrap_or_default());
            }
        }
    }
}
