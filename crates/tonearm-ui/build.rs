/// The windows' source: app.slint and the files it is made of, read as one,
/// each after those it imports, for the checks below.
struct Ui {
    text: String,
    /// Each file's first line in `text`, counted from 0, and its name.
    files: Vec<(usize, String)>,
}

impl Ui {
    fn read(folder: &str, file: &str) -> Ui {
        let mut ui = Ui { text: String::new(), files: Vec::new() };
        ui.add(folder, file);
        ui
    }

    fn add(&mut self, folder: &str, file: &str) {
        // Slint's own, and the icon list `write_icons` makes.
        if matches!(file, "std-widgets.slint" | "icons.slint") || self.files.iter().any(|(_, f)| f == file) {
            return;
        }
        let path = format!("{folder}/{file}");
        println!("cargo:rerun-if-changed={path}");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        for (_, from) in text.lines().filter_map(|l| l.split_once("} from \"")) {
            self.add(folder, from.trim_end_matches("\";"));
        }
        self.files.push((self.text.lines().count(), file.to_string()));
        for line in text.lines() {
            // Exported to the other files; the checks look for the bare name.
            let bare = if file == "app.slint" { line } else { line.strip_prefix("export ").unwrap_or(line) };
            self.text.push_str(bare);
            self.text.push('\n');
        }
    }

    /// Where line `n` of `text`, counted from 1, is: "ui/rows.slint:12".
    fn at(&self, n: usize) -> String {
        let (first, file) = self.files.iter().rev().find(|(first, _)| *first < n).expect("a line of a file");
        format!("ui/{file}:{}", n - first)
    }
}

fn main() {
    write_icons("../../assets/icons/icons.json", "../../ui/icons.slint");
    let ui = Ui::read("../../ui", "app.slint");
    check_icons(&ui);
    check_page_edge(&ui);
    check_list_edges(&ui);
    check_overlays(&ui);
    check_settings_rows(&ui);
    check_centred(&ui);
    check_hover_fades(&ui);
    check_scrollers(&ui);
    check_song_columns(&ui);
    check_bones(&ui);
    check_cover_rows(&ui);
    check_play_signs(&ui);
    check_opening(&ui);
    check_components(&ui, "components.txt");
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("../../ui/app.slint", config).expect("slint build failed");
}

/// Stops the build when a row or card works out its own play sign: they are
/// all `PlayFace`, its face from `Now.face`, so each spins while its song
/// loads and none says pause before it is heard.
fn check_play_signs(ui: &Ui) {
    let text = ui.text.as_str();
    let mut inside = "";
    let mut wrong = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if let Some(name) = line.strip_prefix("component ") {
            inside = name.split_whitespace().next().unwrap_or_default();
        }
        let own = line.contains("running: Now.playing") || (line.contains("Now.playing") && line.contains("Icons."));
        if own && inside != "PlayFace" {
            wrong.push(format!("  {}: {}", ui.at(i + 1), line.trim()));
        }
    }
    if !wrong.is_empty() {
        panic!("a play sign of its own; use PlayFace, its face from Now.face:\n{}", wrong.join("\n"));
    }
}

/// Writes ui/icons.slint from the icon list both apps share: the glyphs,
/// each role's size on Windows, and the marks drawn as paths. Written only
/// when it changes, so an unchanged list rebuilds nothing.
fn write_icons(source: &str, out: &str) {
    println!("cargo:rerun-if-changed={source}");
    let text = std::fs::read_to_string(source).expect("assets/icons/icons.json");
    let json: serde_json::Value = serde_json::from_str(&text).expect("assets/icons/icons.json is not JSON");
    let mut s = String::from(
        "// Made from assets/icons/icons.json by crates/tonearm-ui/build.rs:\n// change that file, not this one.\n\n",
    );
    let sizes = json["sizes"].as_object().expect("icons.json: sizes");
    let roles: Vec<&String> = sizes.keys().filter(|k| *k != "about").collect();
    s += "// What an icon is for, which sets how big it is drawn.\nexport enum IconRole {\n";
    for role in &roles {
        s += &format!("    // {}\n    {role},\n", sizes[*role]["use"].as_str().unwrap_or_default());
    }
    s += "}\n\n// Each role's size: the icon font's size, which Phosphor inks about 81% of.\nexport global IconSize {\n";
    for role in &roles {
        let px = sizes[*role]["windows"].as_f64().unwrap_or_else(|| panic!("icons.json: {role} has no windows size"));
        s += &format!("    out property <length> {role}: {px}px;\n");
    }
    let pick: Vec<String> = roles.iter().map(|r| format!("role == IconRole.{r} ? self.{r}")).collect();
    s += &format!("    public pure function of(role: IconRole) -> length {{\n        {} : 0px\n    }}\n}}\n\n", pick.join("\n            : "));
    let m = &json["metrics"];
    let num = |font: &str, key: &str| m[font][key].as_f64().unwrap_or_else(|| panic!("icons.json: metrics.{font}.{key}"));
    s += &format!(
        "// Where the fonts draw, as parts of their size: IconBeside places an icon from these.\n\
         export global FontMetrics {{\n\
         \x20   out property <float> text-line: {lh};\n\
         \x20   out property <float> text-ascent: {ta};\n\
         \x20   out property <float> text-cap-middle: {cap};\n\
         \x20   out property <float> icon-ascent: {ia};\n\
         \x20   out property <float> icon-middle: {mid};\n}}\n\n",
        lh = num("text", "ascent") + num("text", "descent"),
        ta = num("text", "ascent"),
        cap = num("text", "cap") / 2.0,
        mid = num("icon", "middle"),
        ia = num("icon", "ascent"),
    );
    s += "// Both apps' base colours: Theme reads these.\nexport global Palette {\n";
    for (name, value) in json["palette"].as_object().expect("icons.json: palette") {
        if let Some(hex) = value.as_str() {
            s += &format!("    out property <color> {name}: {hex};\n");
        }
    }
    let tones = json["tones"].as_object().expect("icons.json: tones");
    let names: Vec<&String> = tones.keys().filter(|k| *k != "about").collect();
    s += "}\n\n// What an icon is showing, which sets its colour.\nexport enum IconTone {\n";
    for tone in &names {
        s += &format!("    // {}\n    {tone},\n", tones[*tone]["use"].as_str().unwrap_or_default());
    }
    s += "}\n\n// Each tone's colour.\nexport global IconColor {\n";
    for tone in &names {
        let colour = tones[*tone]["color"].as_str().unwrap_or_else(|| panic!("icons.json: {tone} has no color"));
        assert!(json["palette"][colour].is_string(), "icons.json: {tone}'s colour {colour} is not in the palette");
        s += &format!("    out property <color> {tone}: Palette.{colour};\n");
    }
    let pick: Vec<String> = names.iter().map(|t| format!("tone == IconTone.{t} ? self.{t}")).collect();
    s += &format!("    public pure function of(tone: IconTone) -> color {{\n        {} : transparent\n    }}\n}}\n\n", pick.join("\n            : "));
    s += "// The icon font's glyphs, drawn by `Icon`.\nexport global Icons {\n";
    for glyph in json["glyphs"].as_array().expect("icons.json: glyphs") {
        let name = glyph["name"].as_str().expect("icons.json: a glyph has no name");
        if let Some(note) = glyph["note"].as_str() {
            s += &format!("    // {note}\n");
        }
        let code = glyph["code"].as_str().expect("icons.json: a glyph has no code");
        s += &format!("    out property <string> {name}: \"\\u{{{code}}}\";\n");
    }
    s += "}\n\n// Marks the icon font has none of: SVG paths, filled even-odd.\nexport global Shapes {\n";
    for (name, shape) in json["shapes"].as_object().expect("icons.json: shapes") {
        if name == "about" {
            continue;
        }
        let box_ = shape["box"].as_f64().expect("icons.json: a shape has no box");
        s += &format!("    // {} ({box_} across)\n", shape["note"].as_str().unwrap_or_default());
        s += &format!("    out property <string> {name}: \"{}\";\n", shape["path"].as_str().expect("icons.json: a shape has no path"));
        s += &format!("    out property <float> {name}-box: {box_};\n");
    }
    s += "}\n";
    if std::fs::read_to_string(out).ok().map(|o| o.replace("\r\n", "\n")) != Some(s.clone()) {
        std::fs::write(out, s).expect("ui/icons.slint");
    }
}

/// Stops the build at a component made to stand in for another while it
/// loads: a row, card or page draws its own bones, so the two can't drift.
fn check_bones(ui: &Ui) {
    let text = ui.text.as_str();
    let wrong: Vec<String> = text
        .lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let name = line.strip_prefix("export ").unwrap_or(line).strip_prefix("component ")?.split(' ').next()?;
            (name.contains("Skeleton") || name.ends_with("Bones")).then(|| format!("  {}: {name}", ui.at(i + 1)))
        })
        .collect();
    if !wrong.is_empty() {
        panic!("what is loading is drawn by its own component, given `bones` (Words, Blank, src/bones.rs):\n{}", wrong.join("\n"));
    }
}

/// Stops the build when a row with a cover sets its own height or place for
/// the cover: the shared row takes both from one `gap`, so the room round
/// the cover is the same before, above and under it. A row whose box isn't
/// round its cover says why on the line (`// uneven: no box`). A list page's
/// song, which isn't an ArtRow, must take both from the same globals.
fn check_cover_rows(ui: &Ui) {
    let text = ui.text.as_str();
    let lines: Vec<&str> = text.lines().collect();
    let kinds: Vec<&str> = lines
        .iter()
        .filter_map(|l| l.strip_prefix("export ").unwrap_or(l).strip_prefix("component ")?.strip_suffix(" inherits ArtRow {"))
        .chain(["ArtRow"])
        .collect();
    assert!(kinds.len() > 1, "the cover row check found no ArtRow: was it renamed?");
    let mut wrong = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(opens) = line.trim_end().strip_suffix(" {") else { continue };
        if line.starts_with("component ArtRow ") || !kinds.contains(&opens.rsplit(' ').next().unwrap_or("")) {
            continue;
        }
        let mut depth = 1i32;
        for (j, l) in lines.iter().enumerate().skip(i + 1) {
            let t = l.trim_start();
            if depth == 1 && (t.starts_with("height:") || t.starts_with("art-x:")) && !t.contains("// uneven: ") {
                wrong.push(format!("  {}: {t}", ui.at(j + 1)));
            }
            depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
            if depth <= 0 {
                break;
            }
        }
    }
    let song: Vec<&str> = lines.iter().skip_while(|l| !l.starts_with("component SongRow ")).skip(1).take_while(|l| **l != "}").copied().collect();
    let has = |start: &str, holds: &str| song.iter().any(|l| l.trim_start().starts_with(start) && l.contains(holds));
    if !has("property <length> base:", "CoverRows.song") || !has("padding-left:", "Edge.row") {
        wrong.push("  SongRow: its height is CoverRows.song and its padding-left Edge.row".into());
    }
    if !wrong.is_empty() {
        panic!("uneven room round a row's cover; set the row's `gap`, or say why on the line (`// uneven: `):\n{}", wrong.join("\n"));
    }
}

/// Stops the build when an icon is drawn at a size or in a colour of its
/// own. Every glyph goes through `Icon`, the one element that sets the icon
/// font, at the size of its `role` and the colour of its `tone`
/// (assets/icons/icons.json), so the same icon looks the same everywhere.
fn check_icons(ui: &Ui) {
    let text = ui.text.as_str();
    let lines: Vec<&str> = text.lines().collect();
    let mut wrong = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.contains("\"Phosphor") && !line.trim_start().starts_with("font-family: root.fill ? \"Phosphor-Fill\"") {
            wrong.push(format!("  {}: the icon font set outside Icon", ui.at(i + 1)));
        }
        // An icon element (not a component built on one) sets no size or
        // colour: `Icon {`, `name := ArtGlyph {` or `if …: SaveMark {`.
        let t = line.trim_start();
        let element = ["Icon {", "ArtGlyph {", "SaveMark {", "IconBeside {"].iter().any(|kind| {
            t.strip_suffix(kind).is_some_and(|head| head.is_empty() || head.ends_with(": ") || head.ends_with(":= "))
        });
        if element {
            let indent = line.len() - t.len() + 4;
            let mut depth = 1i32;
            for (j, l) in lines.iter().enumerate().skip(i + 1) {
                let lt = l.trim_start();
                let own = ["font-size:", "font-family:", "color:"].iter().any(|p| lt.starts_with(p));
                if depth == 1 && l.len() - lt.len() == indent && own {
                    wrong.push(format!("  {}: {lt}", ui.at(j + 1)));
                }
                depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
                if depth <= 0 {
                    break;
                }
            }
        }
    }
    if !wrong.is_empty() {
        panic!("icons take their size from a role and their colour from a tone, never their own (assets/icons/icons.json):\n{}", wrong.join("\n"));
    }
}

/// Stops the build when a component is not in the list of them, so a new one
/// is only made once the shared ones were looked through, or when the list
/// has one that is gone.
fn check_components(ui: &Ui, list: &str) {
    println!("cargo:rerun-if-changed={list}");
    let text = ui.text.as_str();
    let made: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("export ").unwrap_or(l).strip_prefix("component "))
        .filter_map(|l| l.split([' ', '{']).next())
        .collect();
    let list = std::fs::read_to_string(list).expect("components.txt");
    let listed: Vec<&str> = list.lines().filter(|l| !l.starts_with('#')).map(|l| l.split(':').next().unwrap_or(l).trim()).collect();
    if let Some(new) = made.iter().find(|c| !listed.contains(c)) {
        panic!("ui: {new} is a new component. Look in crates/tonearm-ui/components.txt for one that does its job or nearly does, and give that the setting it lacks. Only if there is none, add {new} there with what it is for.");
    }
    if let Some(gone) = listed.iter().find(|c| !made.contains(c)) {
        panic!("crates/tonearm-ui/components.txt: {gone} is no longer in ui/; take its line out");
    }
}

/// Stops the build when an `Overlay` is missing from `overlay-open` (one
/// left out could not be scrolled up: the page under it took the scroll),
/// leaves the one edge every overlay keeps, or opens from a button without
/// growing out of it. And when a raised card is made anywhere but in it.
fn check_overlays(ui: &Ui) {
    let text = ui.text.as_str();
    // An `Overlay`, or a component that is one.
    let made: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("component ")?.strip_suffix(" inherits Overlay {")).chain(["Overlay"]).collect();
    let opens = |l: &str| l.strip_suffix(" {").and_then(|l| l.rsplit(' ').next()).is_some_and(|name| made.contains(&name));
    // `overlay-open` and, right after it, the `dialog-open` it includes.
    let start = text.find("property <bool> overlay-open:").expect("ui/app.slint has no overlay-open");
    let dialogs = start + text[start..].find("property <bool> dialog-open:").expect("ui/app.slint has no dialog-open");
    let open = &text[start..dialogs + text[dialogs..].find(';').expect("dialog-open has no end")];
    let listed: Vec<&str> = open.split(|c: char| !(c.is_alphanumeric() || "-_.".contains(c))).collect();
    let missing: Vec<String> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| opens(l))
        .filter_map(|(i, l)| {
            let (condition, _) = l.trim_start().strip_prefix("if ")?.split_once(':')?;
            let open = match condition.strip_suffix("-pop.shown") {
                Some(name) => format!("root.{name}-open"),
                None => condition.to_string(),
            };
            (!listed.contains(&open.as_str())).then(|| format!("  {}: {open}", ui.at(i + 1)))
        })
        .collect();
    if !missing.is_empty() {
        panic!("overlays missing from overlay-open in ui/app.slint:\n{}", missing.join("\n"));
    }
    let shared = text.find("\ncomponent Overlay inherits").expect("ui/app.slint has no Overlay");
    let end = shared + text[shared..].find("\n}").expect("Overlay has no end");
    let mut at = 0;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if line.contains("RaisedCard {") && !line.contains("// no overlay") && !(shared..end).contains(&at) {
            panic!("{}: a raised card of its own; use Overlay, giving it the setting it lacks (CLAUDE.md, UI)", ui.at(i + 1));
        }
        at += line.len();
    }
    // Every overlay on the same edge (Edge.overlay): none of its own, and a
    // row with a hover in an OverlayRow, or what is in it sits further in.
    let lines: Vec<&str> = text.lines().collect();
    let mut wrong = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let is_use = opens(line) && line.trim_start().starts_with("if ");
        let is_made = line.starts_with("component ") && line.ends_with(" inherits Overlay {");
        if !is_use && !is_made {
            i += 1;
            continue;
        }
        let mut depth = 1i32;
        let mut j = i + 1;
        while depth > 0 && j < lines.len() {
            let inner = lines[j].trim_start();
            if depth == 1 {
                if inner.starts_with("anchored: ") {
                    let name = line.split(' ').nth(1).filter(|_| is_made);
                    let popless = |l: &&str| l.trim_start().starts_with("if ") && name.is_none_or(|n| l.ends_with(&format!(": {n} {{"))) && !l.contains("-pop.shown");
                    if if is_made { lines.iter().any(popless) } else { popless(&line) } {
                        wrong.push(format!("  {}: opens from a button without a Pop to grow out of it by", ui.at(j + 1)));
                    }
                }
                if inner.starts_with("inset: ") && inner != "inset: 0px;" {
                    wrong.push(format!("  {}: an edge of its own ({inner})", ui.at(j + 1)));
                }
                // `Row {`, `if …: Row {` or `for …: Row {` straight in the content.
                let element = inner.split(" {").next().unwrap_or(inner).rsplit(": ").next().unwrap_or(inner);
                if ["PlaylistPickRow", "SongPickRow", "CollabMemberRow", "OverlayLinkRow", "ChoiceSetting"].contains(&element) {
                    wrong.push(format!("  {}: a row outside an OverlayRow ({element})", ui.at(j + 1)));
                }
            }
            depth += lines[j].matches('{').count() as i32 - lines[j].matches('}').count() as i32;
            j += 1;
        }
        i = j;
    }
    if !wrong.is_empty() {
        panic!(
            "overlays keep all but a row's hover on Edge.overlay (CLAUDE.md, UI):\n{}",
            wrong.join("\n")
        );
    }
}

/// Stops the build when a part of Home's top is not in a `ComesIn`, or a
/// page's rows are not `PageRow`s, or a row's items take no turn: it would be there at once while the rest
/// of Home comes in. The greeting comes in its own way.
fn check_opening(ui: &Ui) {
    let text = ui.text.as_str();
    let (mut inside, mut found) = (false, 0);
    let mut wrong = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with("component ") {
            inside = line.starts_with("component HomeTopRow ");
        }
        let item = line.trim_start().starts_with("for ") && (line.contains(" in root.cards: ") || line.contains(" in root.chips: "));
        if item && lines.get(i + 1).is_none_or(|next| next.trim() != "opacity: Opening.at(self.absolute-position);") {
            wrong.push(format!("  {}: {}", ui.at(i + 1), line.trim()));
        }
        let row = line.trim_start().starts_with("for row[index] in root.rows: ");
        let part = inside && line.ends_with(" {") && line.starts_with("    ") && !line.starts_with("     ") && !line.contains("=>") && !line.contains("function ");
        if !row && !part {
            continue;
        }
        found += 1;
        let ok = if row { line.contains(": PageRow {") } else { line.contains("ComesIn {") || line.contains("HelloLine {") };
        if !ok {
            wrong.push(format!("  {}: {}", ui.at(i + 1), line.trim()));
        }
    }
    assert!(found > 4, "ui/app.slint: Home's top and the page's rows were not found");
    assert!(wrong.is_empty(), "put it in a ComesIn, or an item's opacity from Opening.at, to come in with the rest of Home:\n{}", wrong.join("\n"));
}

/// Stops the build when a scroll area is not a `Scroller`: a mouse held down
/// would scroll it, rather than drag what is under it.
fn check_scrollers(ui: &Ui) {
    let text = ui.text.as_str();
    let raw: Vec<String> = text
        .lines()
        .enumerate()
        .filter(|(_, line)| line.trim_end().ends_with("Flickable {") && !line.starts_with("component Scroller "))
        .map(|(i, line)| format!("  {}: {}", ui.at(i + 1), line.trim()))
        .collect();
    assert!(raw.is_empty(), "use Scroller for a scroll area, not Flickable:\n{}", raw.join("\n"));
}

/// Stops the build when a scrolling list places itself by hand. Its rows end
/// beside its scroll thumb, so a list given its own `x` or width ran its rows
/// under the thumb; it takes them from the `Edge` global, or says on the line
/// why it has an edge of its own (`// own edge`).
fn check_list_edges(ui: &Ui) {
    let text = ui.text.as_str();
    let lines: Vec<&str> = text.lines().collect();
    let mut wrong = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let opens = line.trim_end().ends_with("ListView {") || line.trim_end().ends_with("Scroller {");
        if !opens || line.trim_start().starts_with("//") {
            continue;
        }
        let indent = line.len() - line.trim_start().len() + 4;
        let mut depth = 1i32;
        for (j, l) in lines.iter().enumerate().skip(i + 1) {
            if depth == 1 && l.len() > indent && l.as_bytes()[indent] != b' ' {
                let rest = l.trim();
                let place = rest.starts_with("x: ") || rest.starts_with("width: ");
                let by_hand = place
                    && rest.contains("px")
                    && !rest.contains("Edge.")
                    && !rest.contains("// own edge")
                    && rest != "x: 0px;";
                if by_hand {
                    wrong.push(format!("{}: {rest}", ui.at(j + 1)));
                }
            }
            depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
            if depth <= 0 {
                break;
            }
        }
    }
    if !wrong.is_empty() {
        panic!(
            "scrolling lists placed by hand; take x and width from the Edge global, or mark the line `// own edge`:\n{}",
            wrong.join("\n")
        );
    }
}

/// Stops the build when a song's row decides its columns by its own song:
/// a part of `SongRow`'s line there only `if` its `item` has something, or a
/// row given `columns` from its item. The columns before one left out move
/// into its place, out of line with their titles and the other rows. A column
/// is there for the whole list, and empty where a song has nothing for it.
fn check_song_columns(ui: &Ui) {
    let text = ui.text.as_str();
    let mut wrong = Vec::new();
    let (mut inside, mut found) = (false, 0);
    for (i, line) in text.lines().enumerate() {
        if line.starts_with("component ") {
            inside = line.starts_with("component SongRow ");
        }
        // The line's parts sit two levels in.
        let part = inside && line.starts_with("        if ");
        let given = line.trim_start().starts_with("columns: ");
        found += usize::from(part || given);
        if (part || given) && line.contains("item.") {
            wrong.push(format!("  {}: {}", ui.at(i + 1), line.trim()));
        }
    }
    assert!(found > 3, "ui/app.slint: SongRow's columns were not found");
    if !wrong.is_empty() {
        panic!("a song's row decides its columns for itself, so they don't line up; ask the list (`columns-of`):\n{}", wrong.join("\n"));
    }
}

/// Stops the build when a page row places itself by hand. Every row in the
/// page's list (`if row.kind == N:`) takes its `x` from the `Edge` global,
/// and a `width` reaching across the page does too, so everything on a page
/// lines up on one edge (CLAUDE.md, UI).
///
/// A row's hover reaches past that edge at the left only (`Edge.row-x`,
/// `Edge.row-width`): one reaching past at both ends is refused anywhere, as
/// the buttons of the heading over it would end short of it.
fn check_page_edge(ui: &Ui) {
    let text = ui.text.as_str();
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
                            wrong.push(format!("{}: {}", ui.at(j + 1), rest.trim()));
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
    for (n, line) in lines.iter().enumerate() {
        if line.contains("2 * (Edge.page - Edge.row)") || line.contains("parent.width + 2 * Edge.row") {
            wrong.push(format!("{}: {} (ends past the page's edge)", ui.at(n + 1), line.trim()));
        }
    }
    assert!(found > 0, "the edge check found no page rows: has the page list moved?");
    if !wrong.is_empty() {
        panic!("page rows placed by hand; take x and width from the Edge global:\n{}", wrong.join("\n"));
    }
}

/// Stops the build when Settings' first page has a row with a line under
/// its name: each is a `SettingsPageRow`, which has none to set, and
/// nothing there sets a `subtitle` (CLAUDE.md, UI).
fn check_settings_rows(ui: &Ui) {
    let text = ui.text.as_str();
    let lines: Vec<&str> = text.lines().collect();
    let first = lines
        .iter()
        .position(|l| l.contains("root.settings-page == 0: settings-flick := Scroller {"))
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
            wrong.push(format!("  {}: {t}", ui.at(i + 1)));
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

/// Stops the build when a colour changes with the mouse (hover, press) and
/// does not ease: every hover fades over `Fade.hover`, so none lights up
/// instantly beside another that fades. The element takes an
/// `animate <property> { duration: Fade.hover; }`; one meant to snap says
/// `// instant` on its line.
fn check_hover_fades(ui: &Ui) {
    const PROPS: [&str; 6] = ["background", "color", "border-color", "stroke", "fill", "opacity"];
    let text = ui.text.as_str();
    let lines: Vec<&str> = text.lines().collect();
    let code = |i: usize| lines[i].split("//").next().unwrap_or("");
    let braces = |i: usize| code(i).matches('{').count() as i32 - code(i).matches('}').count() as i32;
    // A colour taken from a tone follows whatever sets the tone, the mouse
    // among it: fixed to one tone (`IconColor.of(IconTone.on)`) it does not.
    let mouse = |expr: &str| {
        (expr.contains("IconColor.of(") && !expr.contains("IconColor.of(IconTone."))
            || expr.contains("has-hover")
            || expr.contains("hovered")
            || expr.contains(".pressed")
            || expr.match_indices(".lit").any(|(at, m)| !expr[at + m.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '-'))
    };
    let mut wrong = Vec::new();
    for i in 0..lines.len() {
        let t = code(i).trim_start();
        let Some(prop) = PROPS.iter().find(|p| t.strip_prefix(**p).is_some_and(|rest| rest.starts_with(':'))) else {
            continue;
        };
        if lines[i].contains("// instant") {
            continue;
        }
        // The binding runs to its semicolon.
        let mut expr = t.to_string();
        let mut last = i;
        while !expr.contains(';') && last + 1 < lines.len() && !code(last + 1).contains('}') {
            last += 1;
            expr.push_str(code(last));
        }
        if !mouse(&expr) {
            continue;
        }
        // The element it is in, from its opening line to its closing one.
        let mut depth = 0;
        let mut start = i;
        while start > 0 {
            depth += -braces(start);
            if depth < 0 {
                break;
            }
            start -= 1;
        }
        let mut depth = 0;
        let mut end = start;
        while end < lines.len() {
            depth += braces(end);
            if depth <= 0 && end > start {
                break;
            }
            end += 1;
        }
        let eases = (start..=end.min(lines.len() - 1)).any(|k| {
            let s = code(k).trim_start();
            s.strip_prefix("animate ")
                .and_then(|rest| rest.split('{').next())
                .is_some_and(|names| names.split(',').any(|n| n.trim() == *prop))
        });
        if !eases {
            wrong.push(format!("  {}: {}", ui.at(i + 1), t.trim_end()));
        }
    }
    if !wrong.is_empty() {
        panic!(
            "a colour changes with the mouse and does not ease; add `animate <property> {{ duration: Fade.hover; }}` (or `// instant`):\n{}",
            wrong.join("\n")
        );
    }
}

/// Stops the build when an element is sized but not placed: given a width
/// and no `x`, or a height and no `y`, outside a layout, Slint centres it in
/// its parent, which is easy to miss (an underline drawn in the middle of
/// its column, a page's colour starting halfway down its header). One meant
/// to be centred says so with `// centred` on its size line; any other
/// takes its place.
fn check_centred(ui: &Ui) {
    struct Element {
        name: String,
        line: usize,
        // Placed by its parent's layout, and laying out its own children.
        laid_out: bool,
        lays_out: bool,
        sized: Vec<(&'static str, usize)>,
        placed: Vec<&'static str>,
    }
    let text = ui.text.as_str();
    let lines: Vec<&str> = text.lines().collect();
    let code = |l: &str| l.split("//").next().unwrap_or("").to_string();
    let declaration = |t: &str| {
        let t = t.strip_prefix("export ").unwrap_or(t);
        ["component ", "global ", "struct ", "enum "].iter().any(|d| t.starts_with(d))
    };
    // The element an opening line starts: `Name {`, `id := Name {`,
    // `if cond: Name {` or `for x in y: Name {`.
    let element = |l: &str| -> Option<String> {
        let t = code(l);
        let t = t.trim().strip_suffix('{')?.trim_end();
        let name = t.rsplit([':', ' ']).next()?;
        let ok = name.chars().next()?.is_ascii_uppercase() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        ok.then(|| name.to_string())
    };
    // Layouts, and the components that lay out their children: built on
    // a layout, or with `@children` straight in one.
    let mut layouts: Vec<String> =
        ["HorizontalLayout", "VerticalLayout", "GridLayout", "FlexboxLayout", "Row", "ListView"].iter().map(|s| s.to_string()).collect();
    let mut current: Option<String> = None;
    let mut open: Vec<(usize, String)> = Vec::new();
    for l in &lines {
        let t = l.trim();
        if declaration(t) {
            let t = t.strip_prefix("export ").unwrap_or(t);
            if let Some(rest) = t.strip_prefix("component ") {
                let mut words = rest.split_whitespace();
                let name = words.next().unwrap_or("").to_string();
                let base = words.nth(1).unwrap_or("").to_string();
                if layouts.contains(&base) {
                    layouts.push(name.clone());
                }
                current = Some(name);
                open.clear();
            }
            continue;
        }
        let indent = l.len() - l.trim_start().len();
        if let Some(name) = element(l) {
            open.retain(|(d, _)| *d < indent);
            open.push((indent, name));
        }
        if t == "@children" {
            let holder = open.iter().rev().find(|(d, _)| *d < indent).map(|(_, n)| n.clone());
            if let (Some(component), Some(holder)) = (&current, holder) {
                if layouts.contains(&holder) && !layouts.contains(component) {
                    layouts.push(component.clone());
                }
            }
        }
    }
    let mut stack: Vec<Option<Element>> = Vec::new();
    let mut wrong = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let c = code(l);
        let t = c.trim();
        if declaration(t) {
            // The component's own children: laid out if it is a layout.
            let base = t.split_whitespace().skip_while(|w| *w != "inherits").nth(1).unwrap_or("");
            let lays_out = layouts.iter().any(|n| n == base) || !t.contains("component ");
            stack.push(Some(Element { name: base.to_string(), line: i + 1, laid_out: true, lays_out, sized: Vec::new(), placed: Vec::new() }));
            continue;
        }
        if let Some(name) = element(l) {
            let laid_out = stack.iter().rev().find_map(|e| e.as_ref()).is_none_or(|p| p.lays_out);
            let lays_out = layouts.contains(&name);
            stack.push(Some(Element { name, line: i + 1, laid_out, lays_out, sized: Vec::new(), placed: Vec::new() }));
            continue;
        }
        if let Some(Some(e)) = stack.last_mut() {
            for (axis, place) in [("width", "x"), ("height", "y")] {
                if let Some(value) = t.strip_prefix(axis).and_then(|r| r.strip_prefix(':')) {
                    let full = ["100%", "parent.width", "parent.height", "root.width", "root.height"]
                        .iter()
                        .any(|f| value.trim().trim_end_matches(';').trim() == *f || value.trim().starts_with("100%"));
                    if !full && !l.contains("// centred") {
                        e.sized.push((axis, i + 1));
                    }
                }
                if t.starts_with(&format!("{place}:")) {
                    e.placed.push(place);
                }
            }
        }
        // Braces of callbacks and property bodies, not elements.
        for _ in 0..c.matches('{').count() {
            stack.push(None);
        }
        for _ in 0..c.matches('}').count() {
            match stack.pop() {
                Some(Some(e)) if !e.laid_out => {
                    for (axis, at) in &e.sized {
                        let place = if *axis == "width" { "x" } else { "y" };
                        if !e.placed.contains(&place) {
                            wrong.push(format!("  {}: {} ({}) has a {axis} and no {place}", ui.at(*at), e.name, ui.at(e.line)));
                        }
                    }
                }
                Some(_) => {}
                None => break,
            }
        }
    }
    if !wrong.is_empty() {
        panic!(
            "sized but not placed, so Slint centres them: give each its x or y, or mark one meant to be centred `// centred`:\n{}",
            wrong.join("\n")
        );
    }
}
