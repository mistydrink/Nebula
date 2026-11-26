// Embeds the app icon into the Windows .exe itself (Explorer, taskbar, Alt-Tab),
// not just the runtime window icon main.rs sets. No-op on macOS/Linux.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Nebula");
        res.set("FileDescription", "Nebula - a tiny Spotify player");
        if let Err(e) = res.compile() {
            println!("cargo:warning=couldn't embed the Windows icon: {e}");
        }
    }
}
