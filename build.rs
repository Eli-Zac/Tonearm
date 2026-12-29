fn main() {
    check_renderer();
    check_lines();
    set_icon();
    link_clang_runtime();
}

/// Cargo only warns when it leaves out our copy of Slint's renderer, as after
/// a Slint update, and lyric letters would quietly space unevenly again.
fn check_renderer() {
    println!("cargo:rerun-if-changed=Cargo.lock");
    let lock = std::fs::read_to_string("Cargo.lock").expect("Cargo.lock").replace("\r\n", "\n");
    // A package from a folder has no `source`.
    let ours = lock
        .split("[[package]]")
        .filter(|p| p.contains("\nname = \"i-slint-renderer-skia\"\n"))
        .all(|p| !p.contains("\nsource = "));
    assert!(ours, "Slint was updated without our copy of its renderer: see third_party/i-slint-renderer-skia/README.md");
}

/// On a Mac, links Apple clang's own runtime. ONNX Runtime asks it which
/// macOS it runs on, and the release profile's whole program optimization
/// leaves that function to be found when linking.
fn link_clang_runtime() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = std::process::Command::new("clang").arg("--print-resource-dir").output().expect("clang not found");
    let folder = String::from_utf8_lossy(&out.stdout).trim().to_string();
    println!("cargo:rustc-link-arg-bins={folder}/lib/darwin/libclang_rt.osx.a");
}

/// Puts the logo in the exe, so Explorer, the taskbar, the Start menu
/// shortcut and the media flyout all show it. Redraw the file with
/// `python assets/render_logo.py` after changing assets/logo.svg.
fn set_icon() {
    println!("cargo:rerun-if-changed=assets/tonearm.ico");
    println!("cargo:rerun-if-changed=assets/tonearm-christmas.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/tonearm.ico");
        // The tray's at Christmas (src/taskbar.rs).
        res.set_icon_with_id("assets/tonearm-christmas.ico", "2");
        // The name Windows shows for the app: a browser's "Open Tonearm"
        // for a tonearm:// link, Task Manager, Open with. Left alone it is
        // the package's, lower case.
        res.set("FileDescription", "Tonearm");
        res.set("ProductName", "Tonearm");
        if let Err(e) = res.compile() {
            // A missing resource compiler should not stop the build.
            println!("cargo:warning=No app icon in the exe: {e}");
        }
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
