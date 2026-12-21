//! Both apps part the pieces of a line with one dot, "•", as song rows do.

use std::path::Path;

/// Where YouTube's own text, which uses "·", is read: the only place it
/// may appear.
const READS_YOUTUBE: &str = "youtube_songs.rs";

fn walk(dir: &Path, found: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, found);
            continue;
        }
        let shown = matches!(path.extension().and_then(|e| e.to_str()), Some("rs" | "slint" | "kt" | "html"));
        if !shown || path.file_name().is_some_and(|n| n == READS_YOUTUBE) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for (line, words) in text.lines().enumerate() {
            if words.contains('\u{b7}') {
                found.push(format!("{}:{}", path.display(), line + 1));
            }
        }
    }
}

#[test]
fn lines_are_parted_by_one_dot() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    for dir in ["src", "ui", "crates/tonearm-core/src", "crates/tonearm-android/src", "crates/tonearm-ui/src", "android/app/src/main/java"] {
        walk(&root.join(dir), &mut found);
    }
    assert!(found.is_empty(), "use \"\u{2022}\", not \"\u{b7}\", at:\n{}", found.join("\n"));
}
