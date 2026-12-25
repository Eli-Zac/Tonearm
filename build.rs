fn main() {
    set_icon();
    link_clang_runtime();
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
