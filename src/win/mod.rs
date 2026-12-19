//! Lo específico de Windows.
//!
//! - `inject`: convertir [`crate::output::Out`] en eventos del sistema
//!   (SendInput y lápiz sintético).
//! - `sys`: llamadas sueltas a Windows (pantallas, inicio de sesión, Pizarra…).
//! - `tray`: el icono de la bandeja del sistema y su menú.

pub mod inject;
pub mod sys;
pub mod tray;
