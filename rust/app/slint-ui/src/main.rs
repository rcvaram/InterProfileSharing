use ips_crypto::KdfParams;
use ips_slint_ui::engine::{AppEngine, DesktopPlatformCallbacks};
use ips_slint_ui::ui_binding::bind_window;
use ips_slint_ui::MainWindow;
use slint::ComponentHandle;
use std::sync::Arc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let storage_dir = std::env::temp_dir().join("profilebridge-desktop-preview");
    let engine = AppEngine::new(
        storage_dir,
        Arc::new(DesktopPlatformCallbacks::default()),
        KdfParams::default(),
    )
    .map_err(std::io::Error::other)?;

    let window = MainWindow::new()?;
    bind_window(&window, engine);
    window.run()?;
    Ok(())
}
