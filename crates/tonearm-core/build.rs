/// Passes Tonearm's own service keys to the compiler, for `services.rs`,
/// and the id of Tonearm's Cast receiver, for `cast/session.rs`.
/// They come from the environment, or from the `keys.env` file of
/// NAME=value lines at the top of the repo, which stays out of git. A build
/// without them still works. It asks the user for keys.
fn main() {
    check_lines();
    const NAMES: [&str; 4] = [
        "TONEARM_DISCORD_APP",
        "TONEARM_LASTFM_KEY",
        "TONEARM_LASTFM_SECRET",
        "TONEARM_CAST_APP",
    ];
    const FILE: &str = "../../keys.env";
    println!("cargo:rerun-if-changed={FILE}");
    let file = std::fs::read_to_string(FILE).unwrap_or_default();
    for name in NAMES {
        println!("cargo:rerun-if-env-changed={name}");
        let from_file = file.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == name).then(|| value.trim().to_string())
        });
        let mut value = std::env::var(name).ok().or(from_file).unwrap_or_default();
        // Tonearm's receiver is public (it is in the README), so every build
        // has it. Without it a screen shows Google's Default Media Receiver.
        if value.is_empty() && name == "TONEARM_CAST_APP" {
            value = "79497171".into();
        }
        if !value.is_empty() {
            println!("cargo:rustc-env={name}={value}");
        }
    }
}

/// An item's line is read and worded in one place (`item_line`): cut up anywhere else, the same song says different things in
/// different lists.
fn check_lines() {
    println!("cargo:rerun-if-changed=src");
    let mut folders = vec![std::path::PathBuf::from("src")];
    let mut wrong = Vec::new();
    while let Some(folder) = folders.pop() {
        for path in std::fs::read_dir(&folder).expect("src").map(|e| e.unwrap().path()) {
            if path.is_dir() {
                folders.push(path);
            // Those two read what comes in and write the lines.
            } else if ["item_line.rs", "parse.rs"].iter().any(|own| path.ends_with(own)) {
            } else if path.extension().is_some_and(|e| e == "rs") {
                let source = std::fs::read_to_string(&path).expect("source");
                let cuts = |l: &str| l.contains("subtitle") && l.contains("split") && !l.contains("// rewrites the line");
                wrong.extend(source.lines().enumerate().filter(|(_, l)| cuts(l)).map(|(i, l)| format!("{}:{}: {}", path.display(), i + 1, l.trim())));
            }
        }
    }
    assert!(wrong.is_empty(), "an item's line cut up by hand; take what it says from item_line (Parts, said, line):\n{}", wrong.join("\n"));
}
