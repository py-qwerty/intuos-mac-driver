//! El sistema operativo para el que se compila: el resto de la app usa
//! `platform::sys`, `platform::tray` y `platform::Injector` sin saber si
//! está en macOS o en Windows. Cada sistema implementa las mismas funciones
//! con los mismos nombres.

#[cfg(target_os = "macos")]
pub use crate::mac::{inject::Injector, sys, tray};
#[cfg(windows)]
pub use crate::win::{inject::Injector, sys, tray};
