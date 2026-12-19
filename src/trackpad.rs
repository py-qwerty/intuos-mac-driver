//! El táctil como trackpad de Apple (pendiente de implementar).

use crate::config::TouchConfig;
use crate::output::Out;
use crate::protocol::Contacts;

pub struct Trackpad {
    cfg: TouchConfig,
}

impl Trackpad {
    pub fn new(cfg: &TouchConfig) -> Self {
        Self { cfg: cfg.clone() }
    }
    pub fn configure(&mut self, cfg: &TouchConfig) {
        self.cfg = cfg.clone();
    }
    /// Un paquete táctil: `contacts` son todos los contactos apoyados ahora.
    /// Con `ignore` (lápiz con prioridad) no se genera movimiento.
    pub fn frame(&mut self, contacts: &Contacts, t: f64, ignore: bool, out: &mut Vec<Out>) {
        let _ = (contacts, t, ignore, out, &self.cfg);
    }
    /// Avanza el tiempo (inercia del scroll, toques pendientes).
    pub fn tick(&mut self, t: f64, out: &mut Vec<Out>) {
        let _ = (t, out);
    }
    /// Termina en seco lo que esté en curso (gesto, arrastre, inercia).
    pub fn cancel(&mut self, t: f64, out: &mut Vec<Out>) {
        let _ = (t, out);
    }
}
