//! El modo «pintar en pantalla» aún no existe en Windows: la acción no se
//! ofrece en Ajustes y estas funciones no hacen nada.

use std::sync::Arc;

use crate::app::state::Shared;

/// Prepara la ventana de dibujo (en Windows, nada).
pub fn install(_shared: Arc<Shared>) {}

/// Avisa de que hay trazos nuevos (en Windows, nada).
pub fn wake() {}
