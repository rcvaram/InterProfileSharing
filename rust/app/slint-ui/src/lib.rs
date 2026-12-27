slint::include_modules!();

pub mod engine;
pub mod ui_binding;

#[cfg(target_os = "android")]
mod android_jni;
