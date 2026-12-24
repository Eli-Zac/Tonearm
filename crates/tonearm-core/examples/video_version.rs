//! The music video found for the top few songs of each search, signed out:
//! `cargo run -p tonearm-core --example video_version -- "<search>"...`

fn main() {
    let client = tonearm_core::innertube::Client::new();
    for query in std::env::args().skip(1) {
        let page = match client.search_in(&query, 1) {
            Ok(page) => page,
            Err(e) => {
                println!("{query}: error {e}");
                continue;
            }
        };
        for song in page.shelves.iter().flat_map(|s| s.items.iter()).filter(|i| i.video_id.is_some()).take(3) {
            println!("song: {} | {}", song.title, song.subtitle);
            match client.video_version(song) {
                Ok(Some(video)) => println!("   -> {} | {} | {}", video.title, video.subtitle, video.video_id.unwrap_or_default()),
                Ok(None) => println!("   -> no sure video"),
                Err(e) => println!("   -> error {e}"),
            }
        }
    }
}
