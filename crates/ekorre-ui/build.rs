//! Gives `ekorre-ui.exe` its icon and the name that Task Manager shows. Without the icon, Windows
//! draws a blank window in the taskbar, Alt+Tab and the Start menu.

fn main() -> std::io::Result<()> {
    const ICON: &str = "../../assets/icons/app/ekorre.ico";
    println!("cargo:rerun-if-changed={ICON}");
    // The target counts here, not the machine that builds.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }
    winresource::WindowsResource::new()
        // `main.rs` asks for the same number.
        .set_icon_with_id(ICON, "1")
        .set("ProductName", "Ekorre")
        .set("FileDescription", "Ekorre")
        .compile()
}
