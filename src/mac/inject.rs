//! Convierte [`Out`] en eventos de macOS (`CGEvent`). Pendiente.

use crate::output::Out;

#[derive(Default)]
pub struct Injector {}

impl Injector {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn post(&mut self, out: &Out) {
        let _ = out;
    }
}
