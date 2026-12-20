//! El lápiz como ratón absoluto con presión.
//!
//! - Pasar por encima sin tocar mueve el puntero.
//! - Apoyar la punta (con algo de presión) = botón izquierdo pulsado.
//! - Los botones laterales hacen la acción configurada (clic derecho…).
//! - La goma funciona igual pero marcada como goma, para las apps de dibujo.
//!
//! La zona activa es el `area` configurado y, si se mantiene la proporción,
//! la parte de esa zona con la forma de la pantalla. Fuera de ella el lápiz
//! se trata como si estuviera lejos (y el táctil puede seguir funcionando).

use crate::config::PenConfig;
use crate::geometry::Rect;
use crate::output::{Action, DrawKey, MouseButton, Out};
use crate::protocol::{PEN_MAX_X, PEN_MAX_Y, PenSample};

pub struct Pen {
    cfg: PenConfig,
    screen: Rect,
    /// ¿Está ahora en rango y sobre la zona activa?
    near: bool,
    eraser: bool,
    /// Botones del ratón pulsados por el lápiz (máscara `MouseButton::bit`).
    mouse: u8,
    tip: bool,
    side: [bool; 2],
    last: Option<(f64, f64, f32)>,
    /// Modo «pintar en pantalla»: los botones laterales mandan [`Out::DrawKey`].
    drawing: bool,
    /// Botones laterales pulsados en el modo pintar.
    side_draw: [bool; 2],
}

/// La tecla de dibujo de cada botón lateral (0 inferior, 1 superior).
fn side_key(i: usize) -> DrawKey {
    if i == 0 { DrawKey::PenLower } else { DrawKey::PenUpper }
}

impl Pen {
    pub fn new(cfg: &PenConfig, screen: Rect) -> Self {
        Self {
            cfg: cfg.clone(),
            screen,
            near: false,
            eraser: false,
            mouse: 0,
            tip: false,
            side: [false; 2],
            last: None,
            drawing: false,
            side_draw: [false; 2],
        }
    }

    pub fn configure(&mut self, cfg: &PenConfig, screen: Rect) {
        self.cfg = cfg.clone();
        self.screen = screen;
    }

    /// Entra o sale del modo «pintar en pantalla». Un botón lateral con la
    /// acción `Draw` la sigue mandando (para poder salir).
    pub fn set_drawing(&mut self, on: bool) {
        self.drawing = on;
    }

    /// ¿Está el lápiz en rango ahora? (para mostrarlo en el menú)
    pub fn is_near(&self) -> bool {
        self.near
    }

    /// Parte usada de la tableta (normalizada 0..1), ya recortada para
    /// mantener la proporción de la pantalla.
    pub fn active_rect(&self) -> (f32, f32, f32, f32) {
        let a = self.cfg.area;
        let (mut x0, mut y0, mut x1, mut y1) = (a.x0.min(a.x1), a.y0.min(a.y1), a.x0.max(a.x1), a.y0.max(a.y1));
        if x1 - x0 < 0.01 || y1 - y0 < 0.01 {
            (x0, y0, x1, y1) = (0.0, 0.0, 1.0, 1.0);
        }
        if self.cfg.keep_aspect && self.screen.w > 0.0 && self.screen.h > 0.0 {
            // Proporción física de la zona elegida frente a la de la pantalla.
            let area_aspect = (x1 - x0) * PEN_MAX_X / ((y1 - y0) * PEN_MAX_Y);
            let screen_aspect = (self.screen.w / self.screen.h) as f32;
            if area_aspect > screen_aspect {
                // Zona más ancha que la pantalla: se usa una franja centrada.
                let w = (x1 - x0) * screen_aspect / area_aspect;
                let cx = (x0 + x1) / 2.0;
                (x0, x1) = (cx - w / 2.0, cx + w / 2.0);
            } else {
                let h = (y1 - y0) * area_aspect / screen_aspect;
                let cy = (y0 + y1) / 2.0;
                (y0, y1) = (cy - h / 2.0, cy + h / 2.0);
            }
        }
        (x0, y0, x1, y1)
    }

    pub fn in_active_area(&self, s: &PenSample) -> bool {
        let (x0, y0, x1, y1) = self.active_rect();
        s.x >= x0 && s.x <= x1 && s.y >= y0 && s.y <= y1
    }

    /// Posición en pantalla (puntos globales) de una lectura.
    pub fn map(&self, s: &PenSample) -> (f64, f64) {
        let (x0, y0, x1, y1) = self.active_rect();
        let u = ((s.x - x0) / (x1 - x0)).clamp(0.0, 1.0) as f64;
        let v = ((s.y - y0) / (y1 - y0)).clamp(0.0, 1.0) as f64;
        // Hasta el último punto dentro de la pantalla (no el borde exterior).
        let w = (self.screen.w - 1.0).max(0.0);
        let h = (self.screen.h - 1.0).max(0.0);
        (self.screen.x + u * w, self.screen.y + v * h)
    }

    fn curve(&self, p: f32) -> f32 {
        let e = self.cfg.pressure_curve.clamp(0.2, 5.0);
        p.clamp(0.0, 1.0).powf(e)
    }

    pub fn sample(&mut self, s: &PenSample, _t: f64, out: &mut Vec<Out>) {
        if !s.in_range || !self.in_active_area(s) {
            if self.near {
                self.release(out);
            }
            return;
        }
        let (x, y) = self.map(s);
        let pressure = self.curve(s.pressure);
        if !self.near {
            self.near = true;
            self.eraser = s.eraser;
            out.push(Out::PenProximity { entering: true, eraser: s.eraser });
        }
        let eraser = self.eraser;

        // Punta: clic con algo de presión; se suelta con menos (histéresis)
        // para que un trazo suave no se corte.
        let th = self.cfg.click_threshold.max(0.0);
        let tip = if self.tip { s.tip && s.pressure > th * 0.5 } else { s.tip && s.pressure >= th };
        let mut changed = false;
        if tip != self.tip {
            self.tip = tip;
            self.set_mouse(MouseButton::Left, tip, x, y, pressure, out);
            changed = true;
        }
        for (i, pressed) in [s.button1, s.button2].into_iter().enumerate() {
            if pressed != self.side[i] {
                self.side[i] = pressed;
                let action = if i == 0 { self.cfg.button1 } else { self.cfg.button2 };
                if pressed && self.drawing && action != Action::Draw {
                    self.side_draw[i] = true;
                    out.push(Out::DrawKey { key: side_key(i), down: true });
                } else if !pressed && self.side_draw[i] {
                    self.side_draw[i] = false;
                    out.push(Out::DrawKey { key: side_key(i), down: false });
                } else {
                    match action {
                        Action::Mouse(b) => self.set_mouse(b, pressed, x, y, pressure, out),
                        Action::Nothing => {}
                        a => out.push(Out::Action { action: a, down: pressed }),
                    }
                }
                changed = true;
            }
        }
        let p = if self.tip { pressure } else { 0.0 };
        if !changed && self.last != Some((x, y, p)) {
            out.push(Out::PenMove { x, y, pressure: p, tilt_x: 0.0, tilt_y: 0.0, eraser, buttons: self.mouse });
        }
        self.last = Some((x, y, p));
    }

    fn set_mouse(&mut self, b: MouseButton, down: bool, x: f64, y: f64, pressure: f32, out: &mut Vec<Out>) {
        if down == (self.mouse & b.bit() != 0) {
            return;
        }
        if down {
            self.mouse |= b.bit();
        } else {
            self.mouse &= !b.bit();
        }
        let pressure = if down && b == MouseButton::Left { pressure } else { 0.0 };
        out.push(Out::PenButton { button: b, down, x, y, pressure, eraser: self.eraser, buttons: self.mouse });
    }

    /// El lápiz se aleja: soltar todo y avisar de la salida de proximidad.
    pub fn release(&mut self, out: &mut Vec<Out>) {
        if !self.near {
            return;
        }
        let (x, y, _) = self.last.unwrap_or((self.screen.x, self.screen.y, 0.0));
        for b in [MouseButton::Left, MouseButton::Right, MouseButton::Middle, MouseButton::Back, MouseButton::Forward] {
            self.set_mouse(b, false, x, y, 0.0, out);
        }
        for i in 0..2 {
            if self.side_draw[i] {
                out.push(Out::DrawKey { key: side_key(i), down: false });
            } else if self.side[i] {
                let action = if i == 0 { self.cfg.button1 } else { self.cfg.button2 };
                if !matches!(action, Action::Mouse(_) | Action::Nothing) {
                    out.push(Out::Action { action, down: false });
                }
            }
        }
        self.tip = false;
        self.side = [false; 2];
        self.side_draw = [false; 2];
        self.near = false;
        self.last = None;
        out.push(Out::PenProximity { entering: false, eraser: self.eraser });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Area;

    fn s(x: f32, y: f32, pressure: f32, tip: bool) -> PenSample {
        PenSample { x, y, pressure, in_range: true, tip, ..Default::default() }
    }

    fn pen(keep_aspect: bool, screen: Rect) -> Pen {
        Pen::new(&PenConfig { keep_aspect, ..Default::default() }, screen)
    }

    #[test]
    fn maps_corners_and_center() {
        let p = pen(false, Rect::new(100.0, 50.0, 1001.0, 501.0));
        assert_eq!(p.map(&s(0.0, 0.0, 0.0, false)), (100.0, 50.0));
        assert_eq!(p.map(&s(1.0, 1.0, 0.0, false)), (1100.0, 550.0));
        assert_eq!(p.map(&s(0.5, 0.5, 0.0, false)), (600.0, 300.0));
    }

    #[test]
    fn keep_aspect_crops_the_tablet() {
        // Pantalla 16:9 (1,78) y tableta 1,6: se usa una franja horizontal.
        let p = pen(true, Rect::new(0.0, 0.0, 1921.0, 1081.0));
        let (x0, y0, x1, y1) = p.active_rect();
        assert_eq!((x0, x1), (0.0, 1.0));
        assert!(y0 > 0.04 && (1.0 - y1 - y0).abs() < 1e-5);
        // Un círculo físico sale redondo: 1 cm en X y en Y = mismos puntos.
        let cm_x = 1.0 / 15.2; // la superficie activa mide ~15,2 × 9,5 cm
        let cm_y = 1.0 / 9.5;
        let a = p.map(&s(0.5, 0.5, 0.0, false));
        let b = p.map(&s(0.5 + cm_x, 0.5 + cm_y, 0.0, false));
        assert!(((b.0 - a.0) - (b.1 - a.1)).abs() < 1.0, "{a:?} {b:?}");
        // Fuera de la franja no es zona activa.
        assert!(!p.in_active_area(&s(0.5, 0.01, 0.0, false)));
        // Pantalla 16:10 = tableta: sin recorte.
        assert_eq!(pen(true, Rect::new(0.0, 0.0, 1600.0, 1000.0)).active_rect(), (0.0, 0.0, 1.0, 1.0));
    }

    #[test]
    fn custom_area() {
        let cfg = PenConfig { keep_aspect: false, area: Area { x0: 0.5, y0: 0.5, x1: 1.0, y1: 1.0 }, ..Default::default() };
        let p = Pen::new(&cfg, Rect::new(0.0, 0.0, 101.0, 101.0));
        assert_eq!(p.map(&s(0.75, 0.75, 0.0, false)), (50.0, 50.0));
        assert!(!p.in_active_area(&s(0.2, 0.7, 0.0, false)));
    }

    #[test]
    fn hover_click_drag_and_leave() {
        let mut p = pen(false, Rect::new(0.0, 0.0, 1001.0, 1001.0));
        let mut out = Vec::new();
        p.sample(&s(0.1, 0.1, 0.0, false), 0.0, &mut out);
        p.sample(&s(0.2, 0.1, 0.0, false), 0.0, &mut out);
        p.sample(&s(0.2, 0.1, 0.5, true), 0.0, &mut out);
        p.sample(&s(0.3, 0.1, 0.6, true), 0.0, &mut out);
        p.sample(&s(0.3, 0.1, 0.0, false), 0.0, &mut out);
        p.sample(&PenSample::default(), 0.0, &mut out);
        let kinds: Vec<String> = out
            .iter()
            .map(|o| match o {
                Out::PenProximity { entering, .. } => format!("prox {entering}"),
                Out::PenMove { buttons, .. } => format!("move {buttons}"),
                Out::PenButton { button, down, .. } => format!("{button:?} {down}"),
                o => format!("{o:?}"),
            })
            .collect();
        assert_eq!(kinds, ["prox true", "move 0", "move 0", "Left true", "move 1", "Left false", "prox false"]);
        if let Out::PenMove { pressure, .. } = out[4] {
            assert!((pressure - 0.6).abs() < 1e-6);
        }
    }

    #[test]
    fn light_touch_hysteresis() {
        let mut p = pen(false, Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut out = Vec::new();
        p.sample(&s(0.5, 0.5, 0.01, true), 0.0, &mut out); // por debajo del umbral 0,02
        assert!(!out.iter().any(|o| matches!(o, Out::PenButton { .. })));
        p.sample(&s(0.5, 0.5, 0.05, true), 0.0, &mut out);
        p.sample(&s(0.5, 0.5, 0.015, true), 0.0, &mut out); // aún pulsado (> 0,01)
        assert_eq!(out.iter().filter(|o| matches!(o, Out::PenButton { .. })).count(), 1);
    }

    #[test]
    fn side_button_right_click_and_shortcut() {
        let cfg = PenConfig { keep_aspect: false, button2: Action::Undo, ..Default::default() };
        let mut p = Pen::new(&cfg, Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut out = Vec::new();
        p.sample(&PenSample { button1: true, ..s(0.5, 0.5, 0.0, false) }, 0.0, &mut out);
        p.sample(&PenSample { button2: true, ..s(0.5, 0.5, 0.0, false) }, 0.0, &mut out);
        p.sample(&PenSample::default(), 0.0, &mut out); // se aleja con todo pulsado
        assert!(out.iter().any(|o| matches!(o, Out::PenButton { button: MouseButton::Right, down: true, buttons: 2, .. })));
        assert!(out.contains(&Out::Action { action: Action::Undo, down: true }));
        assert!(out.iter().any(|o| matches!(o, Out::PenButton { button: MouseButton::Right, down: false, .. })));
        assert_eq!(out.last(), Some(&Out::PenProximity { entering: false, eraser: false }));
    }
}
