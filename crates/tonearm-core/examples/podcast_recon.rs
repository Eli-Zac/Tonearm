//! A podcast's page as YouTube Music sends it and as Tonearm reads it,
//! signed out: `cargo run -p tonearm-core --example podcast_recon -- "<search>" <out.json>`

fn main() {
    let mut args = std::env::args().skip(1);
    let query = args.next().unwrap_or_else(|| "podcast".into());
    let out = args.next().unwrap_or_else(|| "podcast.json".into());
    let client = tonearm_core::innertube::Client::new();
    let found = client.search_in(&query, 6).expect("search");
    let show = found
        .shelves
        .iter()
        .flat_map(|s| s.items.iter())
        .find_map(|i| i.browse_id.clone().filter(|id| id.starts_with("MPSP")))
        .expect("no podcast found");
    println!("show {show}");
    let raw = client
        .post("browse", serde_json::json!({ "browseId": show }))
        .expect("browse");
    std::fs::write(&out, serde_json::to_string_pretty(&raw).unwrap()).unwrap();
    let page = client.browse(&show, None).expect("page");
    println!("title {:?}", page.title);
    for shelf in &page.shelves {
        println!("shelf {:?}: {} items", shelf.title, shelf.items.len());
        for item in shelf.items.iter().take(3) {
            println!("   {} | {} | {:?}", item.title, item.subtitle, item.video_id);
        }
    }
}
