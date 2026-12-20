//! Lo específico de macOS.
//!
//! - `inject`: convertir [`crate::output::Out`] en eventos del sistema (CGEvent).
//! - `sys`: llamadas sueltas a macOS (pantallas, permisos, Pizarra…).
//! - `overlay`: la ventana transparente del modo «pintar en pantalla».
//! - `tray`: el icono de la barra de menús y su menú.

pub mod inject;
pub mod overlay;
pub mod sys;
pub mod tray;
