//! Núcleo del controlador de la Wacom Intuos PT S para macOS.
//!
//! Todo lo que hay aquí (salvo `app`, `mac`, `win` y `platform`) es lógica pura, sin macOS: recibe
//! paquetes USB y devuelve [`output::Out`], así que se prueba con tests y con
//! capturas reales.

pub mod annotate;
pub mod buttons;
pub mod config;
pub mod engine;
pub mod geometry;
pub mod output;
#[cfg(any(windows, test))]
pub mod icons;
#[cfg(any(windows, test))]
pub mod paint;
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

// La lógica del inyector de Windows no usa nada de Windows: se compila
// también aquí para que sus tests se ejecuten en el Mac.
#[cfg(all(test, not(windows)))]
#[path = "win/inject.rs"]
#[allow(dead_code, unused_imports)]
mod win_inject;

// La ventana del modo pintar de Windows tampoco se puede ejecutar aquí, pero
// se compila en los tests para comprobar que cuadra con la API de Windows
// (`windows-sys` declara las funciones en cualquier sistema; como nada las
// llama, no hace falta enlazarlas).
#[cfg(all(test, target_os = "macos"))]
#[path = "win/overlay.rs"]
#[allow(dead_code, unused_imports)]
mod win_overlay;
