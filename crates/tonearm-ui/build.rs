fn main() {
    check_page_edge("../../ui/app.slint");
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("../../ui/app.slint", config).expect("slint build failed");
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
