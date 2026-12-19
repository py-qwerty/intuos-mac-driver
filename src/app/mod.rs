//! La aplicación, común a macOS y Windows.
//!
//! - `state`: el estado compartido entre hilos y el hilo del motor.
//! - `device`: lectura USB de la tableta (hidapi).
//! - `icon`: los iconos, dibujados en código.
//! - `ui`: la ventana de Ajustes (egui).
//!
//! Lo que depende del sistema (inyectar eventos, icono de la bandeja o de la
//! barra de menús, pantallas, abrir al iniciar sesión…) está en
//! [`crate::platform`], que apunta a `mac` o a `win` según dónde se compile.

pub mod device;
pub mod icon;
pub mod state;
pub mod ui;
