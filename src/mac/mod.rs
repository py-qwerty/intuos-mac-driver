//! Todo lo específico de macOS.
//!
//! - `device`: lectura USB de la tableta.
//! - `inject`: convertir [`crate::output::Out`] en eventos del sistema.
//! - `app`: el estado compartido entre hilos y el hilo del motor.
//! - `sys`: llamadas sueltas a macOS (pantallas, permisos, Pizarra…).
//! - `icon`: los iconos, dibujados en código.
//! - `tray`: el icono de la barra de menús y su menú.
//! - `ui`: la ventana de Ajustes (egui).

pub mod app;
pub mod device;
pub mod icon;
pub mod inject;
pub mod sys;
pub mod tray;
pub mod ui;
