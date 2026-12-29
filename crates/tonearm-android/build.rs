fn main() {
    check_lines();
    // Oboe, which plays the sound on Android, is C++. Its runtime is linked
    // in whole, so the app ships no libc++_shared.so beside ours. No kind
    // given: the NDK's linker finds these in its own sysroot.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-lib=c++_static");
        println!("cargo:rustc-link-lib=c++abi");
    }
}

/// An item's line is read and worded in one place (tonearm-core's
/// `item_line`): cut up anywhere else, the same song says different things in
/// different lists.
fn check_lines() {
    println!("cargo:rerun-if-changed=src");
    let mut folders = vec![std::path::PathBuf::from("src")];
    let mut wrong = Vec::new();
    while let Some(folder) = folders.pop() {
        for path in std::fs::read_dir(&folder).expect("src").map(|e| e.unwrap().path()) {
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let source = std::fs::read_to_string(&path).expect("source");
                let cuts = |l: &str| l.contains("subtitle") && l.contains("split") && !l.contains("// not shown: ");
                wrong.extend(source.lines().enumerate().filter(|(_, l)| cuts(l)).map(|(i, l)| format!("{}:{}: {}", path.display(), i + 1, l.trim())));
            }
        }
    }
    assert!(wrong.is_empty(), "an item's line cut up by hand; take what it says from item_line (Parts, line):\n{}", wrong.join("\n"));
}
