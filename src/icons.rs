//! Iconos de la barra del modo pintar en Windows: los de [Lucide]
//! (licencia ISC, en `assets/icons/lucide`), metidos en el ejecutable.
//!
//! Son SVG de 24 × 24 hechos solo de líneas (sin relleno, grosor 2, puntas
//! redondas), así que basta con leer sus `<path>` y `<circle>` y convertirlos
//! en caminos de tiny-skia: no hace falta una biblioteca de SVG entera.
//!
//! [Lucide]: https://lucide.dev

use std::sync::OnceLock;

use tiny_skia::{Path, PathBuilder};

/// Tamaño de la caja de los iconos de Lucide.
pub const BOX: f64 = 24.0;
/// Grosor de las líneas (en la caja de 24).
pub const STROKE: f64 = 2.0;

macro_rules! icons {
    ($($name:ident => $file:literal),* $(,)?) => {
        /// Los iconos que usa la barra.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($name),* }

        const SOURCES: &[(Icon, &str)] = &[
            $((Icon::$name, include_str!(concat!("../assets/icons/lucide/", $file, ".svg")))),*
        ];
    };
}

icons! {
    Pen => "pencil",
    Highlighter => "highlighter",
    Laser => "mouse-pointer-click",
    Arrow => "arrow-up-right",
    Rect => "square-dashed",
    Spotlight => "flashlight",
    Undo => "undo-2",
    Clear => "trash-2",
    Capture => "camera",
    Exit => "x",
}

/// Los caminos del icono, en coordenadas de la caja de 24 × 24 (se leen la
/// primera vez que hacen falta).
pub fn paths(icon: Icon) -> &'static [Path] {
    static PARSED: OnceLock<Vec<(Icon, Vec<Path>)>> = OnceLock::new();
    let all = PARSED.get_or_init(|| SOURCES.iter().map(|&(icon, svg)| (icon, parse_svg(svg))).collect());
    all.iter().find(|(i, _)| *i == icon).map_or(&[], |(_, p)| p.as_slice())
}

// ------------------------------------------------------------ Lectura del SVG

/// Valor del atributo `name` dentro de una etiqueta.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

fn num(tag: &str, name: &str) -> f32 {
    attr(tag, name).and_then(|v| v.trim().parse().ok()).unwrap_or(0.0)
}

/// Lee las figuras de un SVG de Lucide: `path`, `circle`, `line`, `rect`,
/// `polyline` y `polygon` (las que usan sus iconos de líneas).
pub fn parse_svg(svg: &str) -> Vec<Path> {
    let mut out = Vec::new();
    for chunk in svg.split('<').skip(1) {
        let tag = chunk.split('>').next().unwrap_or("").replace(['\n', '\t'], " ");
        let name = tag.split_whitespace().next().unwrap_or("");
        let mut pb = PathBuilder::new();
        match name {
            "path" => {
                if let Some(d) = attr(&tag, "d") {
                    path_data(d, &mut pb);
                }
            }
            "circle" => {
                if let Some(c) = PathBuilder::from_circle(num(&tag, "cx"), num(&tag, "cy"), num(&tag, "r")) {
                    out.push(c);
                }
                continue;
            }
            "line" => {
                pb.move_to(num(&tag, "x1"), num(&tag, "y1"));
                pb.line_to(num(&tag, "x2"), num(&tag, "y2"));
            }
            "rect" => {
                let (x, y, w, h) = (num(&tag, "x"), num(&tag, "y"), num(&tag, "width"), num(&tag, "height"));
                let r = attr(&tag, "rx").and_then(|v| v.parse().ok()).unwrap_or(0.0f32).min(w / 2.0).min(h / 2.0);
                let d = format!(
                    "M{} {}h{}a{r} {r} 0 0 1 {r} {r}v{}a{r} {r} 0 0 1 -{r} {r}h-{}a{r} {r} 0 0 1 -{r} -{r}v-{}a{r} {r} 0 0 1 {r} -{r}z",
                    x + r,
                    y,
                    w - 2.0 * r,
                    h - 2.0 * r,
                    w - 2.0 * r,
                    h - 2.0 * r
                );
                path_data(&d, &mut pb);
            }
            "polyline" | "polygon" => {
                let n: Vec<f32> = numbers(attr(&tag, "points").unwrap_or(""));
                for (i, p) in n.as_chunks::<2>().0.iter().enumerate() {
                    if i == 0 { pb.move_to(p[0], p[1]) } else { pb.line_to(p[0], p[1]) }
                }
                if name == "polygon" {
                    pb.close();
                }
            }
            _ => continue,
        }
        if let Some(path) = pb.finish() {
            out.push(path);
        }
    }
    out
}

fn numbers(s: &str) -> Vec<f32> {
    let mut lexer = Lexer { s: s.as_bytes(), i: 0 };
    std::iter::from_fn(|| lexer.number()).collect()
}

/// Lector de los números y las letras de un `d="…"` de SVG.
struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl Lexer<'_> {
    fn skip(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b',' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    /// La siguiente letra de orden, si lo que viene es una.
    fn command(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }

    fn at_number(&mut self) -> bool {
        self.skip();
        self.s.get(self.i).is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.'))
    }

    /// Un número (".5.5" son dos números: 0.5 y 0.5).
    fn number(&mut self) -> Option<f32> {
        if !self.at_number() {
            return None;
        }
        let start = self.i;
        if matches!(self.s[self.i], b'-' | b'+') {
            self.i += 1;
        }
        let mut dot = false;
        while let Some(&c) = self.s.get(self.i) {
            match c {
                b'0'..=b'9' => {}
                b'.' if !dot => dot = true,
                b'e' | b'E' => {
                    self.i += 1;
                    if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
                        self.i += 1;
                    }
                    continue;
                }
                _ => break,
            }
            self.i += 1;
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }

    /// Un indicador de arco: un solo 0 o 1 (puede ir pegado al siguiente número).
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }
}

/// Convierte un `d="…"` de SVG en órdenes de `PathBuilder`.
fn path_data(d: &str, pb: &mut PathBuilder) {
    let mut lx = Lexer { s: d.as_bytes(), i: 0 };
    let (mut x, mut y) = (0.0f32, 0.0f32);
    let (mut sx, mut sy) = (0.0f32, 0.0f32);
    // Último punto de control (para S y T).
    let mut last_cubic: Option<(f32, f32)> = None;
    let mut last_quad: Option<(f32, f32)> = None;
    let mut cmd = b'M';
    loop {
        if let Some(c) = lx.command() {
            cmd = c;
            if c == b'z' || c == b'Z' {
                pb.close();
                (x, y) = (sx, sy);
                last_cubic = None;
                last_quad = None;
                continue;
            }
        } else if !lx.at_number() {
            break;
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        let mut n = || lx.number();
        let (mut cubic, mut quad) = (None, None);
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let (Some(a), Some(b)) = (n(), n()) else { break };
                (x, y) = (ox + a, oy + b);
                (sx, sy) = (x, y);
                pb.move_to(x, y);
                // Los pares que siguen a un M son líneas.
                cmd = if rel { b'l' } else { b'L' };
            }
            b'L' => {
                let (Some(a), Some(b)) = (n(), n()) else { break };
                (x, y) = (ox + a, oy + b);
                pb.line_to(x, y);
            }
            b'H' => {
                let Some(a) = n() else { break };
                x = ox + a;
                pb.line_to(x, y);
            }
            b'V' => {
                let Some(b) = n() else { break };
                y = oy + b;
                pb.line_to(x, y);
            }
            b'C' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(a), Some(b)) = (n(), n(), n(), n(), n(), n()) else { break };
                let c2 = (ox + x2, oy + y2);
                pb.cubic_to(ox + x1, oy + y1, c2.0, c2.1, ox + a, oy + b);
                (x, y) = (ox + a, oy + b);
                cubic = Some(c2);
            }
            b'S' => {
                let (Some(x2), Some(y2), Some(a), Some(b)) = (n(), n(), n(), n()) else { break };
                let c1 = last_cubic.map_or((x, y), |(cx, cy)| (2.0 * x - cx, 2.0 * y - cy));
                let c2 = (ox + x2, oy + y2);
                pb.cubic_to(c1.0, c1.1, c2.0, c2.1, ox + a, oy + b);
                (x, y) = (ox + a, oy + b);
                cubic = Some(c2);
            }
            b'Q' => {
                let (Some(x1), Some(y1), Some(a), Some(b)) = (n(), n(), n(), n()) else { break };
                let c = (ox + x1, oy + y1);
                pb.quad_to(c.0, c.1, ox + a, oy + b);
                (x, y) = (ox + a, oy + b);
                quad = Some(c);
            }
            b'T' => {
                let (Some(a), Some(b)) = (n(), n()) else { break };
                let c = last_quad.map_or((x, y), |(cx, cy)| (2.0 * x - cx, 2.0 * y - cy));
                pb.quad_to(c.0, c.1, ox + a, oy + b);
                (x, y) = (ox + a, oy + b);
                quad = Some(c);
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rot)) = (n(), n(), n()) else { break };
                let (Some(large), Some(sweep)) = (lx.flag(), lx.flag()) else { break };
                let (Some(a), Some(b)) = (lx.number(), lx.number()) else { break };
                let to = (ox + a, oy + b);
                arc(pb, (x, y), to, rx, ry, rot, large, sweep);
                (x, y) = to;
            }
            _ => break,
        }
        last_cubic = cubic;
        last_quad = quad;
    }
}

/// Arco de elipse de SVG (de `from` a `to`), aproximado con curvas de Bézier
/// de como mucho 90° cada una (la conversión que describe la norma de SVG).
#[allow(clippy::too_many_arguments)]
fn arc(pb: &mut PathBuilder, from: (f32, f32), to: (f32, f32), rx: f32, ry: f32, rot: f32, large: bool, sweep: bool) {
    let (x1, y1) = (f64::from(from.0), f64::from(from.1));
    let (x2, y2) = (f64::from(to.0), f64::from(to.1));
    let (mut rx, mut ry) = (f64::from(rx).abs(), f64::from(ry).abs());
    if rx < 1e-9 || ry < 1e-9 || (x1 - x2).hypot(y1 - y2) < 1e-9 {
        pb.line_to(to.0, to.1);
        return;
    }
    let phi = f64::from(rot).to_radians();
    let (sin, cos) = phi.sin_cos();
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let x1p = cos * dx + sin * dy;
    let y1p = -sin * dx + cos * dy;
    // Si el radio no llega, se agranda lo justo.
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut k = (num / den).max(0.0).sqrt();
    if large == sweep {
        k = -k;
    }
    let cxp = k * rx * y1p / ry;
    let cyp = -k * ry * x1p / rx;
    let cx = cos * cxp - sin * cyp + (x1 + x2) / 2.0;
    let cy = sin * cxp + cos * cyp + (y1 + y2) / 2.0;
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| {
        let a = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        if a.is_nan() { 0.0 } else { a }
    };
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let theta1 = angle(1.0, 0.0, ux, uy);
    let mut delta = angle(ux, uy, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
    if !sweep && delta > 0.0 {
        delta -= std::f64::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f64::consts::TAU;
    }
    let segments = (delta.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = delta / segments as f64;
    let t = 4.0 / 3.0 * (step / 4.0).tan();
    // Punto de la elipse y su derivada en el ángulo `a`.
    let point = |a: f64| {
        let (s, c) = a.sin_cos();
        (cx + rx * c * cos - ry * s * sin, cy + rx * c * sin + ry * s * cos)
    };
    let deriv = |a: f64| {
        let (s, c) = a.sin_cos();
        (-rx * s * cos - ry * c * sin, -rx * s * sin + ry * c * cos)
    };
    let mut a = theta1;
    for i in 0..segments {
        let b = a + step;
        let (p0, d0) = (point(a), deriv(a));
        let (p1, d1) = (if i + 1 == segments { (x2, y2) } else { point(b) }, deriv(b));
        pb.cubic_to(
            (p0.0 + t * d0.0) as f32,
            (p0.1 + t * d0.1) as f32,
            (p1.0 - t * d1.0) as f32,
            (p1.1 - t * d1.1) as f32,
            p1.0 as f32,
            p1.1 as f32,
        );
        a = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_read() {
        for &(icon, _) in SOURCES {
            let paths = paths(icon);
            assert!(!paths.is_empty(), "{icon:?}");
            for p in paths {
                let b = p.bounds();
                // Dentro de la caja de 24 (con un poco de margen).
                assert!(b.left() >= -0.5 && b.top() >= -0.5 && b.right() <= 24.5 && b.bottom() <= 24.5, "{icon:?}: {b:?}");
            }
        }
        // La cámara: el cuerpo (con arcos) y el objetivo.
        assert_eq!(paths(Icon::Capture).len(), 2);
        assert_eq!(paths(Icon::Clear).len(), 5);
    }

    #[test]
    fn numbers_and_arcs() {
        assert_eq!(numbers(".498.498-1.5e1,2"), vec![0.498, 0.498, -15.0, 2.0]);
        // Media circunferencia de radio 2 de (0,0) a (4,0) por arriba (sweep 1
        // con y hacia abajo = sentido horario, o sea, por arriba).
        let mut pb = PathBuilder::new();
        path_data("M0 0a2 2 0 0 1 4 0", &mut pb);
        let b = pb.finish().unwrap().bounds();
        assert!((b.top() + 2.0).abs() < 0.05 && b.bottom().abs() < 0.05, "{b:?}");
        assert!((b.right() - 4.0).abs() < 0.05);
    }
}
