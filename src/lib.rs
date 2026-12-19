//! Núcleo del controlador de la Wacom Intuos PT S para macOS.
//!
//! Todo lo que hay aquí (salvo `app`, `mac`, `win` y `platform`) es lógica pura, sin macOS: recibe
//! paquetes USB y devuelve [`output::Out`], así que se prueba con tests y con
//! capturas reales.

pub mod buttons;
pub mod config;
pub mod engine;
pub mod geometry;
pub mod output;
pub mod pen;
pub mod protocol;
pub mod trackpad;

#[cfg(any(target_os = "macos", windows))]
pub mod app;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(any(target_os = "macos", windows))]
pub mod platform;
#[cfg(windows)]
pub mod win;
