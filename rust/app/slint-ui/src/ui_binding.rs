use crate::engine::{AppEngine, UiSnapshot};
use crate::MainWindow;
use slint::ComponentHandle;
use std::sync::Arc;
use zeroize::Zeroize;

/// Presentation-only severity for feedback banners.
#[derive(Clone, Copy)]
enum BannerLevel {
    Info,
    Success,
    Error,
}

impl BannerLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Error => "error",
        }
    }
}

fn set_banner(window: &MainWindow, level: BannerLevel, msg: impl Into<slint::SharedString>) {
    window.set_status_banner_level(level.as_str().into());
    window.set_status_banner(msg.into());
}

/// Classifies engine/asynchronous messages that arrive as plain strings (e.g. picker results).
fn classify_banner(msg: &str) -> BannerLevel {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("failed") || lower.contains("error") || lower.contains("permission") {
        BannerLevel::Error
    } else if lower.starts_with("active:") || lower.starts_with("sharing ") {
        BannerLevel::Success
    } else {
        BannerLevel::Info
    }
}

pub fn apply_snapshot(window: &MainWindow, snap: &UiSnapshot) {
    window.set_readiness_level(snap.readiness_level.into());
    window.set_readiness_title(snap.readiness_title.clone().into());
    window.set_readiness_detail(snap.readiness_detail.clone().into());
    window.set_adb_grant_command(snap.adb_grant_command.clone().into());
    window.set_transport_enabled(snap.transport_enabled);
    window.set_profile_info_text(snap.profile_info_text.clone().into());
    window.set_server_running(snap.server_running);
    window.set_server_summary(snap.server_summary.clone().into());
    window.set_remote_server_active(snap.remote_server_active);
    window.set_encryption_enabled(snap.encryption_enabled);
    window.set_password_configured(snap.password_configured);
    window.set_hide_clipboard(snap.hide_clipboard);
    window.set_port_input(snap.port.to_string().into());
}

pub fn bind_window(window: &MainWindow, engine: Arc<AppEngine>) {
    apply_snapshot(window, &engine.snapshot());

    // Register live refresh and banner hooks so background picker / intent completions update Slint UI immediately.
    {
        let weak = window.as_weak();
        let eng = engine.clone();
        engine.set_ui_refresh_hook(Arc::new(move || {
            let snap = eng.snapshot();
            let w = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(win) = w.upgrade() {
                    apply_snapshot(&win, &snap);
                }
            });
        }));
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        engine.set_ui_banner_hook(Arc::new(move |msg: String| {
            let snap = eng.snapshot();
            let w = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(win) = w.upgrade() {
                    win.set_busy(false);
                    apply_snapshot(&win, &snap);
                    let level = classify_banner(&msg);
                    set_banner(&win, level, msg);
                }
            });
        }));
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_refresh_status_clicked(move || {
            if let Some(win) = weak.upgrade() {
                apply_snapshot(&win, &eng.snapshot());
            }
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_share_files_clicked(move || {
            let res = eng.callbacks().request_pick_files();
            if let Some(win) = weak.upgrade() {
                match res {
                    Ok(msg) => set_banner(&win, BannerLevel::Info, msg),
                    Err(err) => set_banner(
                        &win,
                        BannerLevel::Error,
                        format!("File picker failed: {err}"),
                    ),
                }
            }
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_share_clipboard_clicked(move || {
            if let Some(win) = weak.upgrade() {
                win.set_busy(true);
            }
            let w = weak.clone();
            let e = eng.clone();
            std::thread::spawn(move || {
                let res = e.callbacks().request_share_clipboard();
                let snap = e.snapshot();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w.upgrade() {
                        win.set_busy(false);
                        apply_snapshot(&win, &snap);
                        match res {
                            Ok(summary) => {
                                set_banner(
                                    &win,
                                    BannerLevel::Success,
                                    format!("Active: {summary}"),
                                );
                            }
                            Err(err) => {
                                set_banner(
                                    &win,
                                    BannerLevel::Error,
                                    format!("Clipboard share failed: {err}"),
                                );
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_copy_adb_command_clicked(move || {
            let snap = eng.snapshot();
            if !snap.adb_grant_command.is_empty() {
                let res = eng
                    .callbacks()
                    .copy_text_to_clipboard("ProfileBridge ADB Command", &snap.adb_grant_command);
                if let Some(win) = weak.upgrade() {
                    match res {
                        Ok(()) => set_banner(
                            &win,
                            BannerLevel::Success,
                            "ADB grant command copied to clipboard.",
                        ),
                        Err(err) => set_banner(
                            &win,
                            BannerLevel::Error,
                            format!("Clipboard copy failed: {err}"),
                        ),
                    }
                }
            }
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_share_text_submitted(move |shared_str| {
            let text = shared_str.to_string();
            if text.trim().is_empty() {
                return;
            }
            if let Some(win) = weak.upgrade() {
                win.set_busy(true);
            }
            let w = weak.clone();
            let e = eng.clone();
            std::thread::spawn(move || {
                let res = e.share_text(text);
                let snap = e.snapshot();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w.upgrade() {
                        win.set_busy(false);
                        apply_snapshot(&win, &snap);
                        match res {
                            Ok(summary) => {
                                win.set_draft_text("".into());
                                set_banner(
                                    &win,
                                    BannerLevel::Success,
                                    format!("Active: {summary}"),
                                );
                            }
                            Err(err) => {
                                set_banner(
                                    &win,
                                    BannerLevel::Error,
                                    format!("Share failed: {err}"),
                                );
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_stop_local_server_clicked(move || {
            let w = weak.clone();
            let e = eng.clone();
            std::thread::spawn(move || {
                e.stop_local_server();
                let snap = e.snapshot();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w.upgrade() {
                        apply_snapshot(&win, &snap);
                        set_banner(&win, BannerLevel::Success, "Stopped local sharing.");
                    }
                });
            });
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_check_remote_clicked(move || {
            if let Some(win) = weak.upgrade() {
                win.set_busy(true);
                set_banner(&win, BannerLevel::Info, "Checking other profiles…");
            }
            let w = weak.clone();
            let e = eng.clone();
            std::thread::spawn(move || {
                let res = e.poll_remote_shares(true);
                let snap = e.snapshot();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w.upgrade() {
                        win.set_busy(false);
                        apply_snapshot(&win, &snap);
                        match res {
                            Ok(msg) => set_banner(&win, BannerLevel::Info, msg),
                            Err(err) => set_banner(&win, BannerLevel::Error, err),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_stop_remote_server_clicked(move || {
            if let Some(win) = weak.upgrade() {
                win.set_busy(true);
            }
            let w = weak.clone();
            let e = eng.clone();
            std::thread::spawn(move || {
                let res = e.stop_remote_server();
                let snap = e.snapshot();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w.upgrade() {
                        win.set_busy(false);
                        apply_snapshot(&win, &snap);
                        match res {
                            Ok(()) => set_banner(
                                &win,
                                BannerLevel::Success,
                                "Stopped sharing in remote profile.",
                            ),
                            Err(err) => set_banner(
                                &win,
                                BannerLevel::Error,
                                format!("Remote stop failed: {err}"),
                            ),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_save_password_clicked(move |pw_slint| {
            let mut pw = pw_slint.to_string();
            if let Some(win) = weak.upgrade() {
                win.set_busy(true);
                win.set_password_input("".into());
                set_banner(&win, BannerLevel::Info, "Deriving Argon2id key…");
            }
            let w = weak.clone();
            let e = eng.clone();
            std::thread::spawn(move || {
                let res = e.set_sharing_password(&pw);
                pw.zeroize();
                let snap = e.snapshot();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w.upgrade() {
                        win.set_busy(false);
                        apply_snapshot(&win, &snap);
                        match res {
                            Ok(()) => set_banner(
                                &win,
                                BannerLevel::Success,
                                "Sharing password saved and authenticated encryption enabled.",
                            ),
                            Err(err) => set_banner(
                                &win,
                                BannerLevel::Error,
                                format!("Password error: {err}"),
                            ),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_toggle_encryption(move |enabled| {
            let res = eng.set_encryption_enabled(enabled);
            if let Some(win) = weak.upgrade() {
                apply_snapshot(&win, &eng.snapshot());
                if let Err(err) = res {
                    set_banner(&win, BannerLevel::Error, err);
                }
            }
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_toggle_hide_clipboard(move |hide| {
            eng.set_hide_clipboard(hide);
            if let Some(win) = weak.upgrade() {
                apply_snapshot(&win, &eng.snapshot());
            }
        });
    }

    {
        let weak = window.as_weak();
        let eng = engine.clone();
        window.on_save_port_clicked(move |port_str| {
            let res = eng.update_port(port_str.as_str());
            if let Some(win) = weak.upgrade() {
                apply_snapshot(&win, &eng.snapshot());
                match res {
                    Ok(p) => set_banner(
                        &win,
                        BannerLevel::Success,
                        format!("Loopback port set to {p}."),
                    ),
                    Err(err) => set_banner(&win, BannerLevel::Error, err),
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_classification_matches_message_semantics() {
        assert!(matches!(
            classify_banner("File picker failed: boom"),
            BannerLevel::Error
        ));
        assert!(matches!(
            classify_banner("Cross-profile permission required"),
            BannerLevel::Error
        ));
        assert!(matches!(
            classify_banner("Active: 2 files"),
            BannerLevel::Success
        ));
        assert!(matches!(
            classify_banner("File selection cancelled."),
            BannerLevel::Info
        ));
    }

    #[test]
    fn headless_slint_ui_renders_share_and_settings_in_portrait_and_landscape() {
        use crate::engine::DesktopPlatformCallbacks;
        use ips_crypto::KdfParams;
        use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
        use slint::platform::{Platform, WindowAdapter, WindowEvent};
        use slint::Rgb8Pixel;
        use std::cell::RefCell;
        use std::rc::Rc;

        thread_local! {
            static LAST_WIN: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
        }

        struct HeadlessPlatform;
        impl Platform for HeadlessPlatform {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
                LAST_WIN.with(|slot| *slot.borrow_mut() = Some(win.clone()));
                Ok(win)
            }
        }

        let _ = slint::platform::set_platform(Box::new(HeadlessPlatform));

        let tmp = tempfile::tempdir().unwrap();
        let fast_kdf = KdfParams {
            m_cost_kib: 8_192,
            t_cost: 1,
            p_cost: 1,
        };
        let engine = AppEngine::new(
            tmp.path().to_path_buf(),
            Arc::new(DesktopPlatformCallbacks::default()),
            fast_kdf,
        )
        .unwrap();

        let main_win = MainWindow::new().unwrap();
        assert_eq!(main_win.get_active_tab(), 0);
        bind_window(&main_win, engine.clone());
        main_win.show().unwrap();

        let sw_win = LAST_WIN
            .with(|slot| slot.borrow().clone())
            .expect("MinimalSoftwareWindow created");

        let dump_dir = std::env::var("PROFILEBRIDGE_DUMP_RAW_SCREENSHOTS").ok();

        let render_frame = |w: u32, h: u32, sf: f32, tag: &str| {
            sw_win.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: sf });
            sw_win.set_size(slint::PhysicalSize::new(w, h));
            slint::platform::update_timers_and_animations();
            let mut pixels = vec![Rgb8Pixel::new(0, 0, 0); (w * h) as usize];
            sw_win.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, w as usize);
            });
            // Verify actual UI glyphs & surfaces were rasterized (not a blank buffer).
            let distinct = pixels
                .iter()
                .step_by(97)
                .filter(|p| p.r != pixels[0].r || p.g != pixels[0].g || p.b != pixels[0].b)
                .count();
            assert!(distinct > 50, "frame {tag} appeared blank");

            if let Some(dir) = &dump_dir {
                let mut raw = Vec::with_capacity(pixels.len() * 3);
                for p in &pixels {
                    raw.push(p.r);
                    raw.push(p.g);
                    raw.push(p.b);
                }
                let path = std::path::Path::new(dir).join(format!("{tag}_{w}x{h}.rgb"));
                std::fs::write(path, raw).unwrap();
            }
        };

        // 1. Default Share screen (portrait 1080x2400 @ 2.62x = Pixel 10 Pro)
        engine
            .set_sharing_password("profilebridge-demo-key")
            .unwrap();
        apply_snapshot(&main_win, &engine.snapshot());
        render_frame(1080, 2400, 2.62, "01-share-ready");

        // 2. Active outgoing share + success banner
        main_win.set_server_running(true);
        main_win.set_server_summary("Sharing 2 files (report.pdf, diagram.png) • 4.2 MiB".into());
        set_banner(
            &main_win,
            BannerLevel::Success,
            "Active: Sharing 2 files on 127.0.0.1:2411",
        );
        render_frame(1080, 2400, 2.62, "02-share-active");

        // 3. Settings screen (Security, Privacy, Transport)
        main_win.set_status_banner("".into());
        main_win.set_active_tab(1);
        render_frame(1080, 2400, 2.62, "03-settings");

        // 4. Landscape responsive two-column Share screen (2400x1080 @ 2.62x)
        main_win.set_active_tab(0);
        main_win.set_server_running(false);
        render_frame(2400, 1080, 2.62, "04-share-landscape");
    }
}
