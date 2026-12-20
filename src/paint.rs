//! Pinta el modo «pintar en pantalla» en una imagen, sin depender del
//! sistema (con tiny-skia, una biblioteca de dibujo 2D escrita en Rust).
//!
//! La usa la ventana de dibujo de Windows (`win::overlay`), que solo tiene que
//! copiar la imagen a la pantalla. En macOS se pinta con AppKit
//! (`mac::overlay`), pero esto se compila también en los tests del Mac para
//! comprobarlo (y para verlo: se puede guardar como PNG).
//!
//! Se pinta solo un trozo de la pantalla (`clip`), el que ha cambiado: así un
//! trazo nuevo o el borde animado de un recuadro no obligan a repintarlo todo.

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect as SkRect, Stroke, StrokeDash,
    Transform,
};

use crate::annotate::{
    COLORS, HALO, Ink, InkPoint, Item, PULSE_GROW, PULSE_SECS, SHUTTER_SECS, Shape, StrokeSize, TOOLBAR_GROUP_GAP,
    Tool, ToolbarButton, arrow_head, dark_halo, laser_alpha,
};
use crate::geometry::Rect;

/// Grosor del marco que indica que el modo está activo.
const BORDER: f64 = 4.0;

type Point = (f64, f64);
const SPOTLIGHT_DARK: f32 = 0.55;
const HIGHLIGHTER_ALPHA: f32 = 0.35;

fn rgba(r: f64, g: f64, b: f64, a: f64) -> Color {
    Color::from_rgba(r as f32, g as f32, b as f32, a.clamp(0.0, 1.0) as f32).unwrap_or(Color::TRANSPARENT)
}

fn ink_color(i: usize, alpha: f64) -> Color {
    let (r, g, b) = COLORS[i.min(COLORS.len() - 1)];
    rgba(r, g, b, alpha)
}

fn halo_color(i: usize) -> Color {
    if dark_halo(i) { rgba(0.12, 0.12, 0.12, 1.0) } else { rgba(1.0, 1.0, 1.0, 1.0) }
}

fn white(a: f64) -> Color {
    rgba(1.0, 1.0, 1.0, a)
}

fn paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color);
    p.anti_alias = true;
    p
}

fn round(width: f64) -> Stroke {
    Stroke { width: width as f32, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }
}

/// Halo de un trazo a mano: proporcional al grosor, para que el fino siga fino.
fn halo_for(width: f64, scale: f64) -> f64 {
    (width * 0.7).clamp(1.2 * scale, HALO * scale)
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// Rectángulo con las esquinas redondeadas.
fn rounded(x: f64, y: f64, w: f64, h: f64, r: f64) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let k = 0.5523 * r;
    let f = |v: f64| v as f32;
    let mut pb = PathBuilder::new();
    pb.move_to(f(x + r), f(y));
    pb.line_to(f(x + w - r), f(y));
    pb.cubic_to(f(x + w - r + k), f(y), f(x + w), f(y + r - k), f(x + w), f(y + r));
    pb.line_to(f(x + w), f(y + h - r));
    pb.cubic_to(f(x + w), f(y + h - r + k), f(x + w - r + k), f(y + h), f(x + w - r), f(y + h));
    pb.line_to(f(x + r), f(y + h));
    pb.cubic_to(f(x + r - k), f(y + h), f(x), f(y + h - r + k), f(x), f(y + h - r));
    pb.line_to(f(x), f(y + r));
    pb.cubic_to(f(x), f(y + r - k), f(x + r - k), f(y), f(x + r), f(y));
    pb.close();
    pb.finish()
}

fn circle(x: f64, y: f64, r: f64) -> Option<Path> {
    PathBuilder::from_circle(x as f32, y as f32, r.max(0.1) as f32)
}

/// Un camino hecho de puntos (abierto o cerrado).
fn polyline(points: &[(f64, f64)], close: bool) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let (first, rest) = points.split_first()?;
    pb.move_to(first.0 as f32, first.1 as f32);
    for p in rest {
        pb.line_to(p.0 as f32, p.1 as f32);
    }
    if close {
        pb.close();
    }
    pb.finish()
}

/// Pinta el trozo `clip` (coordenadas globales) de la pantalla `screen` y lo
/// devuelve como imagen del tamaño de `clip` (RGBA premultiplicado). `None`
/// si el trozo está vacío.
pub fn render(ink: &Ink, screen: Rect, clip: Rect, now: f64) -> Option<Pixmap> {
    let w = clip.w.ceil().max(0.0) as u32;
    let h = clip.h.ceil().max(0.0) as u32;
    let mut pixmap = Pixmap::new(w, h)?;
    let mut c = Canvas { pm: &mut pixmap, t: Transform::from_translate(-clip.x as f32, -clip.y as f32), s: ink.scale(), now };

    // 1. Foco: oscuro con un agujero alrededor del lápiz.
    if ink.spotlight {
        let mut pb = PathBuilder::new();
        if let Some(r) = SkRect::from_xywh(screen.x as f32, screen.y as f32, screen.w as f32, screen.h as f32) {
            pb.push_rect(r);
        }
        if let Some((x, y)) = ink.cursor {
            let r = ink.spotlight_radius() as f32;
            pb.push_circle(x as f32, y as f32, r);
        }
        if let Some(path) = pb.finish() {
            c.fill_rule(&path, rgba(0.0, 0.0, 0.0, f64::from(SPOTLIGHT_DARK)), FillRule::EvenOdd);
        }
    }

    // 2. Marco del color elegido: «estás en modo pintar».
    if !ink.hide_chrome {
        let b = BORDER * c.s;
        if let Some(path) = polyline(
            &[
                (screen.x + b / 2.0, screen.y + b / 2.0),
                (screen.x + screen.w - b / 2.0, screen.y + b / 2.0),
                (screen.x + screen.w - b / 2.0, screen.y + screen.h - b / 2.0),
                (screen.x + b / 2.0, screen.y + screen.h - b / 2.0),
            ],
            true,
        ) {
            c.stroke(&path, ink_color(ink.color, 0.55), &Stroke { width: b as f32, ..Stroke::default() });
        }
    }

    // 3. Lo dibujado.
    for item in ink.items.iter().chain(ink.live.iter()) {
        if overlaps(item.bounds(), clip) {
            c.item(item);
        }
    }

    // 4. La barra de herramientas.
    if !ink.hide_chrome && ink.toolbar_alpha() > 0.0 && overlaps(ink.toolbar().0, clip) {
        c.toolbar(ink);
    }

    // 5. Destello blanco tras una captura, en la pantalla capturada.
    let age = now - (ink.shutter_until - SHUTTER_SECS);
    if (0.0..SHUTTER_SECS).contains(&age) && ink.toolbar_screen() == screen {
        c.pm.fill(white(0.75 * (1.0 - age / SHUTTER_SECS)));
    }
    Some(pixmap)
}

struct Canvas<'a> {
    pm: &'a mut Pixmap,
    /// De coordenadas globales a la imagen.
    t: Transform,
    /// Escala de la interfaz.
    s: f64,
    now: f64,
}

impl Canvas<'_> {
    fn fill(&mut self, path: &Path, color: Color) {
        self.fill_rule(path, color, FillRule::Winding);
    }

    fn fill_rule(&mut self, path: &Path, color: Color, rule: FillRule) {
        self.pm.fill_path(path, &paint(color), rule, self.t, None);
    }

    fn stroke(&mut self, path: &Path, color: Color, stroke: &Stroke) {
        self.pm.stroke_path(path, &paint(color), stroke, self.t, None);
    }

    fn dot(&mut self, p: &InkPoint, width: f64, color: Color) {
        if let Some(path) = circle(p.x, p.y, width / 2.0) {
            self.fill(&path, color);
        }
    }

    fn item(&mut self, item: &Item) {
        match (&item.shape, item.tool) {
            (Shape::Stroke(p), Tool::Highlighter) => self.highlighter(p, item.color),
            (Shape::Stroke(p), Tool::Laser) => self.laser(p, item.color),
            (Shape::Stroke(p), _) => self.pen(p, item.color),
            (Shape::Arrow { from, to }, _) => self.arrow(*from, *to, item),
            (Shape::Rect { a, b }, _) => self.rectangle(*a, *b, item),
        }
    }

    /// Lápiz: un segmento por par de puntos, cada uno con su grosor; primero
    /// el halo y luego el color.
    fn pen(&mut self, p: &[InkPoint], color: usize) {
        let s = self.s;
        for (c, halo) in [(halo_color(color), true), (ink_color(color, 1.0), false)] {
            let with_halo = |w: f64| if halo { w + halo_for(w, s) } else { w };
            if let [one] = p {
                self.dot(one, with_halo(one.width), c);
                continue;
            }
            for pair in p.windows(2) {
                if let Some(path) = polyline(&[(pair[0].x, pair[0].y), (pair[1].x, pair[1].y)], false) {
                    self.stroke(&path, c, &round(with_halo((pair[0].width + pair[1].width) / 2.0)));
                }
            }
        }
    }

    /// Fluorescente: un solo camino (con transparencia, si no, las juntas se
    /// verían más oscuras).
    fn highlighter(&mut self, p: &[InkPoint], color: usize) {
        let c = ink_color(color, f64::from(HIGHLIGHTER_ALPHA));
        let Some(first) = p.first() else { return };
        if p.len() == 1 {
            return self.dot(first, first.width, c);
        }
        let points: Vec<(f64, f64)> = p.iter().map(|q| (q.x, q.y)).collect();
        if let Some(path) = polyline(&points, false) {
            self.stroke(&path, c, &round(first.width));
        }
    }

    /// Láser: resplandor, trazo y centro blanco; cada tramo con la opacidad
    /// de su edad (se agrupan los tramos con la misma, en décimas).
    fn laser(&mut self, p: &[InkPoint], color: usize) {
        let now = self.now;
        let alpha = |q: &InkPoint| (laser_alpha(q.t, now) * 10.0).round() / 10.0;
        if let [one] = p {
            let a = alpha(one);
            self.dot(one, one.width * 3.0, ink_color(color, 0.22 * a));
            self.dot(one, one.width, ink_color(color, a));
            return;
        }
        let mut i = 0;
        while i + 1 < p.len() {
            let a = alpha(&p[i]);
            let mut j = i + 1;
            while j + 1 < p.len() && alpha(&p[j]) == a {
                j += 1;
            }
            let points: Vec<(f64, f64)> = p[i..=j].iter().map(|q| (q.x, q.y)).collect();
            if a > 0.0
                && let Some(path) = polyline(&points, false)
            {
                let w = p[i].width;
                self.stroke(&path, ink_color(color, 0.22 * a), &round(w * 3.0));
                self.stroke(&path, ink_color(color, a), &round(w));
                self.stroke(&path, white(0.9 * a), &round(w * 0.35));
            }
            i = j;
        }
    }

    fn arrow(&mut self, from: (f64, f64), to: (f64, f64), item: &Item) {
        let w = item.line_width();
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let len = dx.hypot(dy);
        if len < 1.0 {
            return;
        }
        let (ux, uy) = (dx / len, dy / len);
        let (head_len, head_w) = arrow_head(w);
        let k = (len / head_len).min(1.0);
        let (hl, hw) = (head_len * k, head_w * k);
        let base = (to.0 - ux * hl * 0.85, to.1 - uy * hl * 0.85);
        let left = (to.0 - ux * hl - uy * hw, to.1 - uy * hl + ux * hw);
        let right = (to.0 - ux * hl + uy * hw, to.1 - uy * hl - ux * hw);
        let (Some(line), Some(head)) = (polyline(&[from, base], false), polyline(&[to, left, right], true)) else {
            return;
        };
        let (halo, color) = (halo_color(item.color), ink_color(item.color, 1.0));
        let h = HALO * self.s;
        self.stroke(&line, halo, &round(w + h));
        self.stroke(&head, halo, &round(h));
        self.fill(&head, halo);
        self.stroke(&line, color, &round(w));
        self.fill(&head, color);
    }

    /// Recuadro: fondo muy suave, borde de "hormigas" y, recién hecho, dos
    /// ondas que salen de él.
    fn rectangle(&mut self, a: (f64, f64), b: (f64, f64), item: &Item) {
        let w = item.line_width();
        let (x, y) = (a.0.min(b.0), a.1.min(b.1));
        let (rw, rh) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
        let radius = 6.0 * self.s;
        let Some(path) = rounded(x, y, rw, rh, radius) else { return };
        self.fill(&path, ink_color(item.color, 0.08));
        self.stroke(&path, halo_color(item.color), &Stroke { width: w as f32, ..Stroke::default() });
        let (dash, gap) = (10.0 * self.s, 7.0 * self.s);
        let phase = (self.now * 28.0 * self.s) % (dash + gap);
        let ants = Stroke {
            width: w as f32,
            dash: StrokeDash::new(vec![dash as f32, gap as f32], (dash + gap - phase) as f32),
            ..Stroke::default()
        };
        self.stroke(&path, ink_color(item.color, 1.0), &ants);

        let age = self.now - item.done;
        if (0.0..PULSE_SECS).contains(&age) {
            let k = (age / PULSE_SECS * 2.0).fract();
            let g = k * PULSE_GROW * self.s;
            if let Some(wave) = rounded(x - g, y - g, rw + 2.0 * g, rh + 2.0 * g, radius + g) {
                self.stroke(&wave, ink_color(item.color, 0.7 * (1.0 - k)), &Stroke { width: (3.0 * self.s) as f32, ..Stroke::default() });
            }
        }
    }

    fn toolbar(&mut self, ink: &Ink) {
        let s = self.s;
        let alpha = ink.toolbar_alpha();
        let (bar, buttons) = ink.toolbar();
        if let Some(bg) = rounded(bar.x, bar.y, bar.w, bar.h, 13.0 * s) {
            self.fill(&bg, rgba(0.08, 0.08, 0.09, 0.78 * alpha));
            self.stroke(&bg, white(0.15 * alpha), &Stroke { width: s as f32, ..Stroke::default() });
        }
        // Rayitas entre grupos (donde el hueco es más grande).
        for pair in buttons.windows(2) {
            let (a, b) = (pair[0].1, pair[1].1);
            if b.x - (a.x + a.w) > TOOLBAR_GROUP_GAP * s - 0.5 {
                let x = b.x - TOOLBAR_GROUP_GAP * s / 2.0;
                if let Some(line) = polyline(&[(x, b.y + 8.0 * s), (x, b.y + b.h - 8.0 * s)], false) {
                    self.stroke(&line, white(0.2 * alpha), &Stroke { width: s as f32, ..Stroke::default() });
                }
            }
        }
        for (b, r) in buttons {
            let selected = match b {
                ToolbarButton::Tool(t) => t == ink.tool,
                ToolbarButton::Spotlight => ink.spotlight,
                ToolbarButton::Color(c) => c == ink.color,
                _ => false,
            };
            let hovered = ink.hover == Some(b);
            if (selected || hovered)
                && let Some(bg) = rounded(r.x, r.y, r.w, r.h, 8.0 * s)
            {
                let a = if selected && hovered { 0.32 } else if selected { 0.22 } else { 0.12 };
                self.fill(&bg, white(a * alpha));
            }
            let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            // La herramienta elegida, del color elegido.
            let color = if selected && matches!(b, ToolbarButton::Tool(_)) { ink_color(ink.color, alpha) } else { white(alpha) };
            match b {
                ToolbarButton::Color(c) => {
                    if let Some(dot) = circle(cx, cy, 9.0 * s) {
                        self.fill(&dot, ink_color(c, alpha));
                    }
                    if selected && let Some(ring) = circle(cx, cy, 12.5 * s) {
                        self.stroke(&ring, white(alpha), &Stroke { width: (2.0 * s) as f32, ..Stroke::default() });
                    }
                }
                ToolbarButton::Size => {
                    let d = match ink.size {
                        StrokeSize::Fine => 5.0,
                        StrokeSize::Medium => 10.0,
                        StrokeSize::Thick => 16.0,
                    };
                    if let Some(dot) = circle(cx, cy, d * s / 2.0) {
                        self.fill(&dot, white(alpha));
                    }
                }
                _ => self.icon(b, cx, cy, color),
            }
        }
    }

    /// Iconos de la barra, dibujados en una caja de 20 × 20 centrada en (cx, cy).
    fn icon(&mut self, b: ToolbarButton, cx: f64, cy: f64, color: Color) {
        let s = self.s;
        let p = |u: f64, v: f64| (cx + u * s, cy + v * s);
        let line = |w: f64| round(w * s);
        let mut strokes: Vec<(Vec<Point>, bool, Stroke)> = Vec::new();
        let mut fills: Vec<Path> = Vec::new();
        match b {
            ToolbarButton::Tool(Tool::Pen) => {
                strokes.push((vec![p(-4.0, 4.0), p(6.0, -6.0)], false, Stroke { width: (3.6 * s) as f32, ..Stroke::default() }));
                fills.extend(polyline(&[p(-8.0, 8.0), p(-6.3, 3.0), p(-3.0, 6.3)], true));
            }
            ToolbarButton::Tool(Tool::Highlighter) => {
                strokes.push((vec![p(-2.0, 3.0), p(6.0, -5.0)], false, Stroke { width: (6.0 * s) as f32, ..Stroke::default() }));
                strokes.push((vec![p(-6.0, 6.5), p(-3.0, 3.5)], false, line(2.5)));
                strokes.push((vec![p(-8.0, 9.0), p(8.0, 9.0)], false, line(1.6)));
            }
            ToolbarButton::Tool(Tool::Laser) => {
                fills.extend(circle(cx, cy, 2.8 * s));
                for k in 0..8 {
                    let a = f64::from(k) * std::f64::consts::FRAC_PI_4;
                    strokes.push((vec![p(5.0 * a.cos(), 5.0 * a.sin()), p(8.5 * a.cos(), 8.5 * a.sin())], false, line(1.6)));
                }
            }
            ToolbarButton::Tool(Tool::Arrow) => {
                strokes.push((vec![p(-7.0, 7.0), p(4.0, -4.0)], false, line(2.0)));
                fills.extend(polyline(&[p(8.0, -8.0), p(0.5, -6.0), p(6.0, -0.5)], true));
            }
            ToolbarButton::Tool(Tool::Rect) => {
                if let Some(r) = rounded(cx - 8.0 * s, cy - 6.0 * s, 16.0 * s, 12.0 * s, 2.0 * s) {
                    let dash = Stroke { width: (1.6 * s) as f32, dash: StrokeDash::new(vec![(3.0 * s) as f32, (2.2 * s) as f32], 0.0), ..Stroke::default() };
                    self.stroke(&r, color, &dash);
                }
            }
            ToolbarButton::Spotlight => {
                fills.extend(circle(cx, cy, 3.5 * s));
                if let Some(ring) = circle(cx, cy, 7.5 * s) {
                    self.stroke(&ring, color, &line(1.4));
                }
            }
            ToolbarButton::Undo => {
                let mut pb = PathBuilder::new();
                let (a, b2, c2, d) = (p(7.0, 7.0), p(7.0, -1.0), p(4.0, -3.0), p(-1.0, -3.0));
                pb.move_to(a.0 as f32, a.1 as f32);
                pb.cubic_to(b2.0 as f32, b2.1 as f32, c2.0 as f32, c2.1 as f32, d.0 as f32, d.1 as f32);
                let e = p(-6.5, -3.0);
                pb.line_to(e.0 as f32, e.1 as f32);
                if let Some(path) = pb.finish() {
                    self.stroke(&path, color, &line(1.8));
                }
                strokes.push((vec![p(-2.5, -7.0), p(-6.5, -3.0), p(-2.5, 1.0)], false, line(1.8)));
            }
            ToolbarButton::Clear => {
                strokes.push((vec![p(-7.5, -5.0), p(7.5, -5.0)], false, line(1.6)));
                strokes.push((vec![p(-2.5, -5.0), p(-2.5, -7.5), p(2.5, -7.5), p(2.5, -5.0)], false, line(1.6)));
                strokes.push((vec![p(-5.5, -5.0), p(-4.5, 8.0), p(4.5, 8.0), p(5.5, -5.0)], false, line(1.6)));
                strokes.push((vec![p(-1.5, -1.5), p(-1.2, 5.0)], false, line(1.3)));
                strokes.push((vec![p(1.5, -1.5), p(1.2, 5.0)], false, line(1.3)));
            }
            ToolbarButton::Capture => {
                if let Some(body) = rounded(cx - 8.5 * s, cy - 4.5 * s, 17.0 * s, 12.0 * s, 2.5 * s) {
                    self.stroke(&body, color, &line(1.6));
                }
                strokes.push((vec![p(-3.5, -4.5), p(-2.0, -7.5), p(2.0, -7.5), p(3.5, -4.5)], false, line(1.6)));
                if let Some(lens) = circle(cx, cy + 1.5 * s, 3.2 * s) {
                    self.stroke(&lens, color, &line(1.6));
                }
            }
            ToolbarButton::Exit => {
                strokes.push((vec![p(-6.0, -6.0), p(6.0, 6.0)], false, line(2.0)));
                strokes.push((vec![p(6.0, -6.0), p(-6.0, 6.0)], false, line(2.0)));
            }
            ToolbarButton::Color(_) | ToolbarButton::Size => {}
        }
        for (points, close, stroke) in strokes {
            if let Some(path) = polyline(&points, close) {
                self.stroke(&path, color, &stroke);
            }
        }
        for path in fills {
            self.fill(&path, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotate::{Annotator, ToolbarButton};
    use crate::output::{DrawKey, MouseButton, Out};

    const SCREEN: Rect = Rect { x: 0.0, y: 0.0, w: 1200.0, h: 700.0 };

    /// Una escena con todas las herramientas, dibujada como lo haría el lápiz.
    fn scene(scale: f64) -> Ink {
        let s = scale;
        let mut ink = Ink::default();
        ink.set_toolbar_screen(Rect::new(0.0, 0.0, SCREEN.w * s, SCREEN.h * s));
        ink.set_scale(s);
        ink.set_visible(true);
        let mut a = Annotator::new();
        let mut t = 0.0;
        let mut send = |a: &mut Annotator, ink: &mut Ink, o: Out| {
            t += 0.004;
            a.filter(&o, ink, t);
        };
        let drag = |pts: &[(f64, f64)], a: &mut Annotator, ink: &mut Ink, send: &mut dyn FnMut(&mut Annotator, &mut Ink, Out)| {
            let p0 = pts[0];
            send(a, ink, Out::PenButton { button: MouseButton::Left, down: true, x: p0.0 * s, y: p0.1 * s, pressure: 0.5, eraser: false, buttons: 1 });
            for (i, &(x, y)) in pts.iter().enumerate() {
                let pressure = (0.5 + 0.5 * (i as f32 * 0.1).sin()).clamp(0.0, 1.0);
                send(a, ink, Out::PenMove { x: x * s, y: y * s, pressure, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 1 });
            }
            send(a, ink, Out::PenButton { button: MouseButton::Left, down: false, x: 0.0, y: 0.0, pressure: 0.0, eraser: false, buttons: 0 });
        };
        let line = |from: (f64, f64), to: (f64, f64)| -> Vec<(f64, f64)> {
            (0..=40).map(|i| { let k = f64::from(i) / 40.0; (from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k) }).collect()
        };
        let wave: Vec<_> = (0..160).map(|i| (80.0 + f64::from(i) * 2.5, 200.0 + 35.0 * (f64::from(i) * 0.07).sin())).collect();
        drag(&wave, &mut a, &mut ink, &mut send);
        ink.size = StrokeSize::Fine;
        let wave2: Vec<_> = wave.iter().map(|&(x, y)| (x, y + 60.0)).collect();
        drag(&wave2, &mut a, &mut ink, &mut send);
        ink.size = StrokeSize::Medium;
        ink.press(ToolbarButton::Tool(Tool::Highlighter), 0.0);
        ink.press(ToolbarButton::Color(3), 0.0);
        drag(&line((80.0, 360.0), (500.0, 360.0)), &mut a, &mut ink, &mut send);
        ink.press(ToolbarButton::Color(1), 0.0);
        send(&mut a, &mut ink, Out::DrawKey { key: DrawKey::PenLower, down: true });
        drag(&line((560.0, 520.0), (780.0, 380.0)), &mut a, &mut ink, &mut send);
        send(&mut a, &mut ink, Out::DrawKey { key: DrawKey::PenLower, down: false });
        ink.press(ToolbarButton::Color(2), 0.0);
        ink.press(ToolbarButton::Tool(Tool::Rect), 0.0);
        drag(&line((820.0, 250.0), (1120.0, 450.0)), &mut a, &mut ink, &mut send);
        ink.press(ToolbarButton::Color(0), 0.0);
        ink.press(ToolbarButton::Tool(Tool::Laser), 0.0);
        let spiral: Vec<_> = (0..200).map(|i| { let k = f64::from(i) * 0.06; (300.0 + (15.0 + k * 10.0) * k.cos(), 560.0 + (15.0 + k * 7.0) * k.sin()) }).collect();
        drag(&spiral, &mut a, &mut ink, &mut send);
        // El lápiz encima del botón del láser: la barra se ve entera.
        let (_, buttons) = ink.toolbar();
        let r = buttons[2].1;
        send(&mut a, &mut ink, Out::PenMove { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0, pressure: 0.0, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 0 });
        ink
    }

    #[test]
    fn renders_every_tool() {
        let ink = scene(1.0);
        let screen = SCREEN;
        let pm = render(&ink, screen, screen, 0.5).unwrap();
        // Se ha pintado algo (opaco) en el trazo, la flecha y el recuadro…
        let at = |x: u32, y: u32| pm.pixel(x, y).unwrap();
        assert!(at(80, 200).alpha() > 200, "trazo del lápiz");
        assert!(at(670, 451).alpha() > 200, "flecha");
        assert!(at(820, 350).alpha() > 200, "borde del recuadro");
        // …el fluorescente es semitransparente, y el fondo, transparente.
        let hl = at(300, 360).alpha();
        assert!(hl > 40 && hl < 140, "fluorescente: {hl}");
        assert_eq!(at(600, 150).alpha(), 0);
        // Pintar un trozo da lo mismo que ese trozo de la pantalla entera.
        let part = render(&ink, screen, Rect::new(780.0, 230.0, 100.0, 80.0), 0.5).unwrap();
        assert_eq!(part.pixel(40, 20), pm.pixel(820, 250));
        // Si se quiere ver: INTUOS_PAINT_PNG=/ruta.png cargo test renders_every_tool
        if let Ok(path) = std::env::var("INTUOS_PAINT_PNG") {
            let mut bg = Pixmap::new(pm.width(), pm.height()).unwrap();
            bg.fill(Color::from_rgba8(40, 42, 48, 255));
            bg.draw_pixmap(0, 0, pm.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
            // Con el fondo opaco, premultiplicado = normal: se guarda tal cual.
            let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
            let mut enc = png::Encoder::new(file, bg.width(), bg.height());
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(bg.data()).unwrap();
        }
    }

    #[test]
    fn scaled_scene_is_bigger() {
        // Con zoom al 150 % (Windows), lo mismo se pinta 1,5 veces más grande.
        let ink = scene(1.5);
        let screen = Rect::new(0.0, 0.0, SCREEN.w * 1.5, SCREEN.h * 1.5);
        let pm = render(&ink, screen, screen, 0.5).unwrap();
        assert!(pm.pixel(1230, 525).unwrap().alpha() > 200, "borde del recuadro, escalado");
        let (bar, _) = ink.toolbar();
        assert!((bar.y - 46.0 * 1.5).abs() < 1e-9);
    }
}
