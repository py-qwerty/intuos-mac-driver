//! Modo «pintar en pantalla»: dibujar encima de todo con el lápiz para
//! señalar cosas (en una presentación, una videollamada…).
//!
//! Se entra y se sale con [`Action::Draw`](crate::output::Action::Draw)
//! (por defecto, el botón 1 de la tableta). Mientras dura:
//! - el lápiz sigue moviendo el puntero, pero la punta **no hace clic**: lo
//!   que se dibuja se guarda como trazos en [`Ink`];
//! - con la goma se borran los trazos que toca;
//! - al salir, los trazos desaparecen.
//!
//! Aquí solo está la lógica (sin macOS ni Windows), con tests. Quien pinta los
//! trazos en pantalla es `platform::overlay`, una ventana transparente que no
//! recibe clics y que lee [`Ink`].

use crate::geometry::Rect;
use crate::output::{MouseButton, Out};

/// Grosor del trazo (puntos) sin presión y con presión máxima.
const MIN_WIDTH: f64 = 2.0;
const MAX_WIDTH: f64 = 7.0;
/// Radio (puntos) alrededor de la goma dentro del cual se borra un trazo.
pub const ERASER_RADIUS: f64 = 14.0;
/// Margen extra al marcar la zona que hay que repintar (el halo del trazo).
const DIRTY_MARGIN: f64 = 4.0;
/// Dos puntos más cerca que esto (puntos) no hacen falta.
const MIN_STEP: f64 = 0.5;

/// Un punto de un trazo, en puntos globales de pantalla.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkPoint {
    pub x: f64,
    pub y: f64,
    /// Grosor del trazo en este punto (según la presión).
    pub width: f64,
}

/// Grosor del trazo para una presión (0..1, ya con la curva aplicada).
pub fn width_for(pressure: f32) -> f64 {
    MIN_WIDTH + (MAX_WIDTH - MIN_WIDTH) * f64::from(pressure.clamp(0.0, 1.0))
}

/// Los trazos y lo que la ventana de dibujo tiene que repintar. Lo escribe
/// el motor (y el menú, al activar o desactivar) y lo lee la ventana.
#[derive(Debug, Default)]
pub struct Ink {
    /// ¿Está activo el modo pintar?
    visible: bool,
    pub strokes: Vec<Vec<InkPoint>>,
    /// Zona (puntos globales) que ha cambiado desde el último repintado.
    pub dirty: Option<Rect>,
    /// Hay que repintarlo todo (al entrar, al salir, al cambiar de pantallas).
    pub redraw_all: bool,
    /// Hay cambios que la ventana aún no ha visto.
    pub pending: bool,
}

impl Ink {
    pub fn visible(&self) -> bool {
        self.visible
    }

    /// Entra o sale del modo pintar. Al salir se borran los trazos.
    pub fn set_visible(&mut self, on: bool) {
        if on == self.visible {
            return;
        }
        self.visible = on;
        if !on {
            self.strokes.clear();
        }
        self.dirty = None;
        self.redraw_all = true;
        self.pending = true;
    }

    pub fn toggle(&mut self) {
        self.set_visible(!self.visible);
    }

    fn mark(&mut self, a: InkPoint, b: InkPoint) {
        let m = a.width.max(b.width) / 2.0 + DIRTY_MARGIN;
        let x0 = a.x.min(b.x) - m;
        let y0 = a.y.min(b.y) - m;
        let r = Rect::new(x0, y0, a.x.max(b.x) + m - x0, a.y.max(b.y) + m - y0);
        self.dirty = Some(self.dirty.map_or(r, |d| d.union(r)));
        self.pending = true;
    }

    fn begin_stroke(&mut self, p: InkPoint) {
        self.strokes.push(vec![p]);
        self.mark(p, p);
    }

    fn extend_stroke(&mut self, p: InkPoint) {
        let Some(last) = self.strokes.last().and_then(|s| s.last()).copied() else {
            return self.begin_stroke(p);
        };
        if (p.x - last.x).hypot(p.y - last.y) < MIN_STEP {
            return;
        }
        if let Some(stroke) = self.strokes.last_mut() {
            stroke.push(p);
        }
        self.mark(last, p);
    }

    /// Borra los trazos que pasan a menos de [`ERASER_RADIUS`] de (x, y).
    fn erase_at(&mut self, x: f64, y: f64) {
        let mut removed = Vec::new();
        self.strokes.retain(|s| {
            let hit = touches(s, x, y, ERASER_RADIUS);
            if hit {
                removed.push(s.clone());
            }
            !hit
        });
        for s in removed {
            let (first, rest) = (s[0], &s[1..]);
            self.mark(first, first);
            let mut prev = first;
            for &p in rest {
                self.mark(prev, p);
                prev = p;
            }
        }
    }
}

/// ¿Pasa el trazo a menos de `r` del punto? (se miran los segmentos, no solo
/// los puntos, para que un trazo rápido con puntos separados también cuente)
fn touches(stroke: &[InkPoint], x: f64, y: f64, r: f64) -> bool {
    match stroke {
        [] => false,
        [p] => (p.x - x).hypot(p.y - y) <= r + p.width / 2.0,
        _ => stroke.windows(2).any(|w| segment_distance(w[0], w[1], x, y) <= r + w[0].width.max(w[1].width) / 2.0),
    }
}

fn segment_distance(a: InkPoint, b: InkPoint, x: f64, y: f64) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((x - a.x) * dx + (y - a.y) * dy) / len2).clamp(0.0, 1.0) };
    (a.x + t * dx - x).hypot(a.y + t * dy - y)
}

/// Filtra los eventos del lápiz según el modo pintar.
///
/// Lleva la cuenta de si el sistema cree que el botón izquierdo (la punta)
/// está pulsado, para que entrar o salir del modo a mitad de un trazo no deje
/// un clic "atascado": un clic que empezó fuera del modo se suelta con
/// normalidad, y uno que empezó dentro nunca llega al sistema.
#[derive(Debug, Default)]
pub struct Annotator {
    /// El sistema tiene el botón izquierdo pulsado (le llegó el "down").
    system_left: bool,
    /// Se está dibujando (o borrando) un trazo.
    stroke: Option<Tool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Pen,
    Eraser,
}

impl Annotator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Recibe un evento del núcleo y devuelve el que hay que mandar al sistema
    /// (o `None` si se lo queda el modo pintar).
    pub fn filter(&mut self, out: &Out, ink: &mut Ink) -> Option<Out> {
        let left = MouseButton::Left.bit();
        match *out {
            Out::PenButton { button: MouseButton::Left, down: true, x, y, pressure, eraser, .. } => {
                if ink.visible() {
                    if eraser {
                        self.stroke = Some(Tool::Eraser);
                        ink.erase_at(x, y);
                    } else {
                        self.stroke = Some(Tool::Pen);
                        ink.begin_stroke(InkPoint { x, y, width: width_for(pressure) });
                    }
                    None
                } else {
                    self.system_left = true;
                    Some(*out)
                }
            }
            Out::PenButton { button: MouseButton::Left, down: false, .. } => {
                self.stroke = None;
                if self.system_left {
                    self.system_left = false;
                    Some(*out)
                } else {
                    None
                }
            }
            Out::PenMove { x, y, pressure, tilt_x, tilt_y, eraser, buttons } => {
                if !ink.visible() {
                    self.stroke = None;
                }
                match self.stroke {
                    Some(Tool::Pen) => ink.extend_stroke(InkPoint { x, y, width: width_for(pressure) }),
                    Some(Tool::Eraser) => ink.erase_at(x, y),
                    None => {}
                }
                let buttons = self.fix(buttons, left);
                // Al sistema le llega un movimiento normal (sin arrastre) si
                // la punta no está "pulsada" para él.
                let pressure = if self.system_left { pressure } else { 0.0 };
                Some(Out::PenMove { x, y, pressure, tilt_x, tilt_y, eraser, buttons })
            }
            Out::PenButton { button, down, x, y, pressure, eraser, buttons } => {
                Some(Out::PenButton { button, down, x, y, pressure, eraser, buttons: self.fix(buttons, left) })
            }
            other => Some(other),
        }
    }

    /// La máscara de botones con el izquierdo tal y como lo ve el sistema.
    fn fix(&self, buttons: u8, left: u8) -> u8 {
        if self.system_left { buttons | left } else { buttons & !left }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(x: f64, y: f64, eraser: bool) -> Out {
        Out::PenButton { button: MouseButton::Left, down: true, x, y, pressure: 0.5, eraser, buttons: 1 }
    }
    fn up(x: f64, y: f64) -> Out {
        Out::PenButton { button: MouseButton::Left, down: false, x, y, pressure: 0.0, eraser: false, buttons: 0 }
    }
    fn mv(x: f64, y: f64, buttons: u8) -> Out {
        Out::PenMove { x, y, pressure: 0.5, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons }
    }

    #[test]
    fn outside_the_mode_everything_passes() {
        let (mut a, mut ink) = (Annotator::new(), Ink::default());
        for o in [down(1.0, 1.0, false), mv(5.0, 5.0, 1), up(5.0, 5.0)] {
            assert_eq!(a.filter(&o, &mut ink), Some(o));
        }
        assert!(ink.strokes.is_empty());
        assert!(!ink.pending);
    }

    #[test]
    fn drawing_makes_strokes_and_no_clicks() {
        let (mut a, mut ink) = (Annotator::new(), Ink::default());
        ink.set_visible(true);
        ink.pending = false;
        assert_eq!(a.filter(&down(10.0, 10.0, false), &mut ink), None);
        // El movimiento llega al sistema, pero sin el botón pulsado ni presión.
        assert_eq!(
            a.filter(&mv(20.0, 10.0, 1), &mut ink),
            Some(Out::PenMove { x: 20.0, y: 10.0, pressure: 0.0, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 0 })
        );
        a.filter(&mv(20.2, 10.0, 1), &mut ink); // demasiado cerca: no añade punto
        assert_eq!(a.filter(&up(20.0, 10.0), &mut ink), None);
        a.filter(&mv(40.0, 40.0, 0), &mut ink); // flotando: no pinta
        assert_eq!(ink.strokes.len(), 1);
        assert_eq!(ink.strokes[0].len(), 2);
        assert!(ink.pending);
        let d = ink.dirty.unwrap();
        assert!(d.x < 10.0 && d.x + d.w > 20.0);
    }

    #[test]
    fn eraser_removes_touched_strokes() {
        let (mut a, mut ink) = (Annotator::new(), Ink::default());
        ink.set_visible(true);
        for o in [down(0.0, 0.0, false), mv(100.0, 0.0, 1), up(100.0, 0.0), down(0.0, 200.0, false), up(0.0, 200.0)] {
            a.filter(&o, &mut ink);
        }
        assert_eq!(ink.strokes.len(), 2);
        // La goma toca la mitad del primer trazo (entre dos puntos).
        a.filter(&down(50.0, 8.0, true), &mut ink);
        a.filter(&up(50.0, 8.0), &mut ink);
        assert_eq!(ink.strokes.len(), 1);
        assert_eq!(ink.strokes[0][0].y, 200.0);
    }

    #[test]
    fn leaving_clears_and_toggling_mid_stroke_does_not_stick() {
        let (mut a, mut ink) = (Annotator::new(), Ink::default());
        // Clic empezado fuera del modo: al entrar se sigue soltando bien.
        a.filter(&down(0.0, 0.0, false), &mut ink);
        ink.set_visible(true);
        assert!(matches!(a.filter(&mv(5.0, 5.0, 1), &mut ink), Some(Out::PenMove { buttons: 1, .. })));
        assert_eq!(a.filter(&up(5.0, 5.0), &mut ink), Some(up(5.0, 5.0)));
        assert!(ink.strokes.is_empty());
        // Trazo empezado dentro: al salir, el sistema nunca ve el clic.
        a.filter(&down(0.0, 0.0, false), &mut ink);
        ink.set_visible(false);
        assert!(ink.strokes.is_empty() && ink.redraw_all);
        assert!(matches!(a.filter(&mv(5.0, 5.0, 1), &mut ink), Some(Out::PenMove { buttons: 0, .. })));
        assert_eq!(a.filter(&up(5.0, 5.0), &mut ink), None);
        // Los botones laterales pasan siempre.
        let side = Out::PenButton { button: MouseButton::Right, down: true, x: 0.0, y: 0.0, pressure: 0.0, eraser: false, buttons: 2 };
        ink.set_visible(true);
        assert_eq!(a.filter(&side, &mut ink), Some(side));
    }

    #[test]
    fn width_follows_pressure() {
        assert_eq!(width_for(0.0), MIN_WIDTH);
        assert_eq!(width_for(1.0), MAX_WIDTH);
        assert_eq!(width_for(7.0), MAX_WIDTH);
    }
}
