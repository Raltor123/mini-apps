//! Glaneur pour Android : la bibliothèque native chargée par la
//! `NativeActivity` (point d'entrée `android_main`).

pub mod runtime;

#[cfg(target_os = "android")]
mod android;
