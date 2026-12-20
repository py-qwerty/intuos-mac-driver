//! Une lápiz, táctil y botones, y decide quién manda.
//!
//! Se le pasan los paquetes USB tal cual llegan y devuelve los [`Out`] que hay
//! que mandar a macOS. `tick` se llama a menudo (cada ~8 ms) aunque no lleguen
//! paquetes: hace avanzar la inercia del scroll y los tiempos de los toques.

use crate::buttons::Buttons;
use crate::config::Config;
use crate::geometry::Rect;
use crate::output::Out;
use crate::pen::Pen;
use crate::protocol::{self, Contacts};
use crate::trackpad::Trackpad;

/// Tras levantar el lápiz, el táctil sigue ignorándose este tiempo (rechazo de palma).
pub const PEN_GRACE_SECS: f64 = 0.4;

pub struct Engine {
    pub cfg: Config,
    pub pen: Pen,
    pub trackpad: Trackpad,
    pub buttons: Buttons,
    contacts: Contacts,
    /// Último instante en que el lápiz estaba en rango sobre la zona activa.
    pen_seen: f64,
}

impl Engine {
    /// `screen`: rectángulo (puntos globales) de la pantalla elegida para el lápiz.
    pub fn new(cfg: Config, screen: Rect) -> Self {
        Self {
            pen: Pen::new(&cfg.pen, screen),
            trackpad: Trackpad::new(&cfg.touch),
            buttons: Buttons::new(cfg.buttons),
            cfg,
            contacts: Contacts::new(),
            pen_seen: f64::NEG_INFINITY,
        }
    }

    /// Cambia los ajustes (desde el menú) sin perder el estado.
    pub fn set_config(&mut self, cfg: Config, screen: Rect) {
        self.pen.configure(&cfg.pen, screen);
        self.trackpad.configure(&cfg.touch);
        self.buttons.configure(cfg.buttons);
        self.cfg = cfg;
    }

    /// Entra o sale del modo «pintar en pantalla»: los botones del lápiz y
    /// de la tableta pasan a mandar [`Out::DrawKey`](crate::output::Out::DrawKey).
    pub fn set_drawing(&mut self, on: bool) {
        self.pen.set_drawing(on);
        self.buttons.set_drawing(on);
    }

    /// ¿Tiene el lápiz prioridad ahora? (en rango sobre la zona activa, o
    /// hace muy poco).
    pub fn pen_has_priority(&self, t: f64) -> bool {
        t - self.pen_seen < PEN_GRACE_SECS
    }

    /// Procesa un paquete de la interfaz `iface` (0 lápiz, 1 táctil) llegado en `t` (s).
    pub fn packet(&mut self, iface: u8, data: &[u8], t: f64) -> Vec<Out> {
        let mut out = Vec::new();
        match iface {
            0 => {
                if let Some(s) = protocol::parse_pen(data) {
                    if !self.cfg.pen.enabled {
                        return out;
                    }
                    if s.in_range && self.pen.in_active_area(&s) {
                        self.pen_seen = t;
                        // El lápiz manda: cancelar lo que estuviera haciendo el táctil.
                        self.trackpad.cancel(t, &mut out);
                    }
                    self.pen.sample(&s, t, &mut out);
                }
            }
            1 => {
                let buttons = protocol::parse_touch(data, &mut self.contacts);
                if let Some(b) = buttons {
                    self.buttons.update(b, &mut out);
                }
                if self.cfg.touch.enabled {
                    let ignore = self.pen_has_priority(t);
                    self.trackpad.frame(&self.contacts, t, ignore, &mut out);
                }
            }
            _ => {}
        }
        out
    }

    /// Avanza el tiempo sin paquetes nuevos (inercia, toques pendientes).
    pub fn tick(&mut self, t: f64) -> Vec<Out> {
        let mut out = Vec::new();
        self.trackpad.tick(t, &mut out);
        out
    }

    /// Suelta todo lo pulsado (al pausar o al salir), para no dejar un botón
    /// del ratón "atascado".
    pub fn release_all(&mut self, t: f64) -> Vec<Out> {
        let mut out = Vec::new();
        self.pen.release(&mut out);
        self.trackpad.cancel(t, &mut out);
        self.buttons.release(&mut out);
        self.contacts.clear();
        out
    }
}
