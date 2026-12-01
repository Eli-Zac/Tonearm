//! The song found for the top few music videos of each search, signed in
//! as the desktop is (its saved sign in, never rotated or saved from here):
//! `cargo run -p tonearm-core --example song_version -- "<search>"...`

fn main() {
    let client = tonearm_core::innertube::Client::new();
    if let Some(cookie) = tonearm_core::store::load("session") {
        println!("signed in: {}", client.set_session(Some(&cookie), false));
    }
    for query in std::env::args().skip(1) {
        let page = match client.search_in(&query, 2) {
            Ok(page) => page,
            Err(e) => {
                println!("{query}: error {e}");
                continue;
            }
        };
        for video in page.shelves.iter().flat_map(|s| s.items.iter()).filter(|i| i.video_id.is_some()).take(3) {
            let found = client.song_version(video);
            println!("video: {} | {}", video.title, video.subtitle);
            match found {
                Ok(Some(song)) => println!("   -> {} | {} | {}", song.title, song.subtitle, song.video_id.unwrap_or_default()),
                Ok(None) => println!("   -> no sure song"),
                Err(e) => println!("   -> error {e}"),
            }
        }
    }
}
