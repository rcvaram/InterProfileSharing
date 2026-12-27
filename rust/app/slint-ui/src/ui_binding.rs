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
                    .copy_text_to_clipboard("IPS ADB Command", &snap.adb_grant_command);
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
}
