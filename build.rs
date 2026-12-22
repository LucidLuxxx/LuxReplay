// Embeds assets/icon.ico (and version info) into the .exe so Explorer, the taskbar and
// the tray show it. Runs only when building for Windows.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // (only used by my Linux-side type-check, where there is no resource compiler)
    if std::env::var_os("LUXREPLAY_SKIP_RC").is_some() {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico"); // becomes resource id 1
    res.set("ProductName", "LuxReplay");
    res.set("FileDescription", "LuxReplay - instant replay recorder");
    res.set("InternalName", "LuxReplay");
    res.set("OriginalFilename", "LuxReplay.exe");
    if let Err(e) = res.compile() {
        // Don't fail the whole build over a missing icon; just say so.
        println!("cargo:warning=could not embed the icon: {e}");
    }
}
