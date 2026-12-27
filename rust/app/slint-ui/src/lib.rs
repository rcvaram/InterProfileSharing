slint::include_modules!();

pub mod android_dex_picker;
pub mod engine;
pub mod ui_binding;

#[cfg(target_os = "android")]
mod android_content;
#[cfg(target_os = "android")]
mod android_jni;
#[cfg(target_os = "android")]
mod android_keystore;
#[cfg(target_os = "android")]
mod android_notifications;
