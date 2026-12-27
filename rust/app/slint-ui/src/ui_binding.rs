use crate::engine::{AppEngine, UiSnapshot};
use crate::MainWindow;
use slint::ComponentHandle;
use std::sync::Arc;
use zeroize::Zeroize;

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
                    win.set_status_banner(msg.into());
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
                    Ok(msg) => win.set_status_banner(msg.into()),
                    Err(err) => win.set_status_banner(format!("File picker failed: {err}").into()),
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
                                win.set_status_banner(format!("Active: {summary}").into());
                            }
                            Err(err) => {
                                win.set_status_banner(
                                    format!("Clipboard share failed: {err}").into(),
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
                        Ok(()) => {
                            win.set_status_banner("ADB grant command copied to clipboard.".into())
                        }
                        Err(err) => {
                            win.set_status_banner(format!("Clipboard copy failed: {err}").into())
                        }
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
                                win.set_status_banner(format!("Active: {summary}").into());
                            }
                            Err(err) => {
                                win.set_status_banner(format!("Share failed: {err}").into());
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
                        win.set_status_banner("Stopped local sharing.".into());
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
                win.set_status_banner("Checking other profiles…".into());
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
                            Ok(msg) => win.set_status_banner(msg.into()),
                            Err(err) => win.set_status_banner(err.into()),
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
                let _ =
                    slint::invoke_from_event_loop(move || {
                        if let Some(win) = w.upgrade() {
                            win.set_busy(false);
                            apply_snapshot(&win, &snap);
                            match res {
                                Ok(()) => win
                                    .set_status_banner("Stopped sharing in remote profile.".into()),
                                Err(err) => win
                                    .set_status_banner(format!("Remote stop failed: {err}").into()),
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
                win.set_status_banner("Deriving Argon2id key…".into());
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
                            Ok(()) => win.set_status_banner(
                                "Sharing Password configured & encryption enabled.".into(),
                            ),
                            Err(err) => {
                                win.set_status_banner(format!("Password error: {err}").into())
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
        window.on_toggle_encryption(move |enabled| {
            let res = eng.set_encryption_enabled(enabled);
            if let Some(win) = weak.upgrade() {
                apply_snapshot(&win, &eng.snapshot());
                if let Err(err) = res {
                    win.set_status_banner(err.into());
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
                    Ok(p) => win.set_status_banner(format!("Loopback port set to {p}.").into()),
                    Err(err) => win.set_status_banner(err.into()),
                }
            }
        });
    }
}
