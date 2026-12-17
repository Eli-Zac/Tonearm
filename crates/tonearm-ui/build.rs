fn main() {
    check_page_edge("../../ui/app.slint");
    check_overlays("../../ui/app.slint");
    check_settings_rows("../../ui/app.slint");
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("../../ui/app.slint", config).expect("slint build failed");
}

/// Stops the build when an `Overlay` is missing from `overlay-open`. One
/// left out could not be scrolled up: the page under it took the scroll.
fn check_overlays(path: &str) {
    let text = std::fs::read_to_string(path).expect("ui/app.slint");
    let start = text.find("property <bool> overlay-open:").expect("ui/app.slint has no overlay-open");
    let open = &text[start..start + text[start..].find(';').expect("overlay-open has no end")];
    let listed: Vec<&str> = open.split(|c: char| !(c.is_alphanumeric() || "-_.".contains(c))).collect();
    let missing: Vec<String> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.ends_with("Overlay {"))
        .filter_map(|(i, l)| {
            let (condition, _) = l.trim_start().strip_prefix("if ")?.split_once(':')?;
            (!listed.contains(&condition)).then(|| format!("  line {}: {condition}", i + 1))
        })
        .collect();
    if !missing.is_empty() {
        panic!("overlays missing from overlay-open in ui/app.slint:\n{}", missing.join("\n"));
    }
    // Boxes and buttons have no room of their own, so in an overlay of menu
    // rows (the default `inset`) they stood 12 pixels outside the title's edge.
    let mut rows_at: Option<usize> = None;
    // A layout around them with the 12 pixels itself puts them right.
    let lines: Vec<&str> = text.lines().collect();
    let padded = |i: usize| {
        lines[i.saturating_sub(4)..i].iter().any(|l| ["padding: 12px;", "padding-left: 12px;"].contains(&l.trim()))
    };
    let mut wrong = Vec::new();
    for (i, line) in lines.iter().copied().enumerate() {
        let inner = line.trim_start();
        if line.starts_with("    if ") && line.ends_with("Overlay {") {
            rows_at = Some(i + 1);
        } else if line == "    }" {
            rows_at = None;
        } else if line.starts_with("        inset: ") && rows_at.is_some() {
            // One edge for every overlay. 0 is for one drawing its own header.
            if !["inset: Edge.overlay;", "inset: 0px;"].contains(&inner) {
                wrong.push(format!("  line {}: an inset of its own", i + 1));
            }
            rows_at = None;
        } else if rows_at.is_some() && ["OverlayField {", "PillButton {"].iter().any(|c| inner.ends_with(c)) && !padded(i) {
            wrong.push(format!("  line {}", i + 1));
        }
    }
    if !wrong.is_empty() {
        panic!(
            "in an Overlay of rows, use its search, action and footer for boxes and buttons (or inset: Edge.overlay):\n{}",
            wrong.join("\n")
        );
    }
}

/// Stops the build when a page row places itself by hand. Every row in the
/// page's list (`if row.kind == N:`) takes its `x` from the `Edge` global,
/// and a `width` reaching across the page does too, so everything on a page
/// lines up on one edge (CLAUDE.md, UI).
fn check_page_edge(path: &str) {
    let text = std::fs::read_to_string(path).expect("ui/app.slint");
    let lines: Vec<&str> = text.lines().collect();
    // The page's rows sit two levels inside its list; other lists of rows
    // (lyrics) are not pages.
    let list = lines
        .iter()
        .find(|l| l.trim_start().starts_with("page-list := ListView {"))
        .expect("ui/app.slint has no page-list");
    let rows = list.len() - list.trim_start().len() + 8;
    let mut wrong = Vec::new();
    let mut found = 0;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let indent = line.len() - line.trim_start().len();
        if indent == rows && line.trim_start().starts_with("if row.kind == ") && line.ends_with('{') {
            found += 1;
            let inner = " ".repeat(indent + 4);
            let mut depth = 1i32;
            let mut j = i + 1;
            while depth > 0 && j < lines.len() {
                let l = lines[j];
                if depth == 1 {
                    if let Some(rest) = l.strip_prefix(&inner) {
                        let by_hand = match rest.split_once(": ") {
                            Some(("x", v)) => !v.contains("Edge."),
                            Some(("width", v)) => v.contains("parent.width") && v.trim() != "parent.width;" && !v.contains("Edge."),
                            _ => false,
                        };
                        if by_hand {
                            wrong.push(format!("ui/app.slint:{}: {}", j + 1, rest.trim()));
                        }
                    }
                }
                depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
                j += 1;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    println!("cargo:rerun-if-changed={path}");
    assert!(found > 0, "the edge check found no page rows: has the page list moved?");
    if !wrong.is_empty() {
        panic!("page rows placed by hand; take x and width from the Edge global:\n{}", wrong.join("\n"));
    }
}

/// Stops the build when Settings' first page has a row with a line under
/// its name: each is a `SettingsPageRow`, which has none to set, and
/// nothing there sets a `subtitle` (CLAUDE.md, UI).
fn check_settings_rows(path: &str) {
    let text = std::fs::read_to_string(path).expect("ui/app.slint");
    let lines: Vec<&str> = text.lines().collect();
    let first = lines
        .iter()
        .position(|l| l.contains("root.settings-page == 0: settings-flick := Flickable {"))
        .expect("ui/app.slint: Settings' first page not found; has it moved?");
    let indent = lines[first].len() - lines[first].trim_start().len();
    // The page ends at the closing brace at its own indent.
    let last = (first + 1..lines.len())
        .find(|&i| lines[i].len() - lines[i].trim_start().len() == indent && lines[i].trim() == "}")
        .unwrap_or(lines.len());
    let mut wrong = Vec::new();
    let mut rows = 0;
    for (i, line) in lines.iter().enumerate().take(last).skip(first) {
        let t = line.trim_start();
        rows += t.starts_with("SettingsPageRow {") as usize;
        if t.starts_with("subtitle:") || t.starts_with("SubpageRow") {
            wrong.push(format!("  ui/app.slint:{}: {t}", i + 1));
        }
    }
    assert!(rows > 0, "the settings row check found no rows: has Settings' first page moved?");
    if !wrong.is_empty() {
        panic!(
            "Settings' first page shows each page's name alone: use SettingsPageRow, with no subtitle (CLAUDE.md, UI).\n{}",
            wrong.join("\n")
        );
    }
}
