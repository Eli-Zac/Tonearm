//! Live check of `tonearm_core::artist_mix` with the saved session.
//! Read-only: the Mix page, `next`, and `music/radio_availability`.
//!
//! `artist_mix artists` — the suggested artists, named
//! `artist_mix make <code> <code> ... [--style iX ...]` — a mix's playlist id

fn main() {
    let client = tonearm_core::innertube::Client::new();
    match tonearm_core::store::load("session") {
        Some(cookie) => println!("signed in: {}", client.set_session(Some(&cookie), false)),
        None => println!("not signed in"),
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("artists") => {
            let started = std::time::Instant::now();
            match client.mix_artists() {
                Ok(list) => {
                    for a in &list {
                        println!("{:12} {:30} {}", a.code, a.name, a.styles.join(" "));
                    }
                    println!("{} artists in {:?}", list.len(), started.elapsed());
                }
                Err(e) => println!("error: {e}"),
            }
        }
        Some("make") => {
            let mut codes = Vec::new();
            let mut styles = Vec::new();
            let mut rest = args[1..].iter();
            while let Some(a) = rest.next() {
                if a == "--style" {
                    styles.extend(rest.next().cloned());
                } else {
                    codes.push(a.clone());
                }
            }
            let styles: Vec<&str> = styles.iter().map(String::as_str).collect();
            let all = client.mix_artists().unwrap_or_default();
            let picked: Vec<_> = all.into_iter().filter(|a| codes.contains(&a.code)).collect();
            println!("{:?}", client.make_mix(&picked, &styles));
        }
        // page <browse id>: what the core reads of a page's header.
        Some("page") => match client.browse(&args[1], None) {
            Ok(page) => println!("{:#?}", page.header.map(|h| (h.title, h.label, h.thumb, h.banner))),
            Err(e) => println!("error: {e}"),
        },
        _ => println!("artists | make <code>... [--style iX] | page <browse id>"),
    }
}
