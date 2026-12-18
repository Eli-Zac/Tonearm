//! Whether YouTube Music's `next` answer names a video's song (a `counterpart`), as
//! other clients ask it, signed out: `cargo run -p tonearm-core --example counterpart_recon -- <videoId>`

fn main() {
    let id = std::env::args().nth(1).unwrap_or_else(|| "dQw4w9WgXcQ".into());
    let client = tonearm_core::innertube::Client::new();
    let origin = "https://music.youtube.com";
    let clients = [
        ("WEB_REMIX", "1.20250101.01.00"),
        ("ANDROID_MUSIC", "7.27.52"),
        ("IOS_MUSIC", "7.27.0"),
        ("MWEB_REMIX", "1.20250101.01.00"),
    ];
    for (name, version) in clients {
        for playlist in [None, Some(format!("RDAMVM{id}"))] {
            let mut body = serde_json::json!({ "videoId": id, "isAudioOnly": true });
            if let Some(p) = &playlist {
                body["playlistId"] = serde_json::json!(p);
            }
            match client.post_as(origin, name, version, "next", body) {
                Ok(raw) => {
                    let text = raw.to_string();
                    println!(
                        "{name} {:?}: {} bytes, counterpart {}, wrapper {}",
                        playlist.is_some(),
                        text.len(),
                        text.contains("counterpart"),
                        text.contains("playlistPanelVideoWrapperRenderer")
                    );
                }
                Err(e) => println!("{name} {:?}: {e}", playlist.is_some()),
            }
        }
    }
}
