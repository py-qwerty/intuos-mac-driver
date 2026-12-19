//! Los iconos, dibujados con código (sin ficheros de imagen).
//!
//! Cada icono se describe con una función que, para un punto (x, y) entre 0 y
//! 1, dice si está "dentro" del dibujo. Para que los bordes no salgan con
//! dientes de sierra, cada píxel se prueba en 4×4 puntos y se usa la media
//! (eso se llama *supersampling*).

/// Imagen RGBA de `size`×`size` píxeles.
pub struct Image {
    pub size: u32,
    pub rgba: Vec<u8>,
}

/// Distancia de un punto a un rectángulo de esquinas redondeadas (negativa
/// dentro). `c` es el centro, `half` la mitad del tamaño y `r` el radio.
fn round_rect(p: (f32, f32), c: (f32, f32), half: (f32, f32), r: f32) -> f32 {
    let qx = (p.0 - c.0).abs() - (half.0 - r);
    let qy = (p.1 - c.1).abs() - (half.1 - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

/// Distancia de un punto al segmento a–b.
fn segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (px, py, bx, by) = (p.0 - a.0, p.1 - a.1, b.0 - a.0, b.1 - a.1);
    let h = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, 1.0);
    ((px - bx * h).powi(2) + (py - by * h).powi(2)).sqrt()
}

/// El dibujo: una tableta (rectángulo redondeado hueco) con un lápiz en
/// diagonal. En pausa, la tableta con el símbolo de pausa dentro.
fn glyph(p: (f32, f32), paused: bool) -> bool {
    let tablet = round_rect(p, (0.5, 0.54), (0.44, 0.31), 0.11);
    let outline = tablet.abs() < 0.04;
    if paused {
        let bar = |x: f32| round_rect(p, (x, 0.54), (0.045, 0.14), 0.02) < 0.0;
        return outline || bar(0.41) || bar(0.59);
    }
    let pen = segment(p, (0.40, 0.66), (0.80, 0.14));
    // Un hueco alrededor del lápiz para que se distinga del borde de la tableta.
    pen < 0.055 || (outline && pen > 0.115)
}

fn render(size: u32, color: impl Fn((f32, f32)) -> [f32; 4]) -> Image {
    const N: u32 = 4;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            // Se acumula el color "premultiplicado" (color × opacidad) y al
            // final se divide: así los bordes no se oscurecen.
            let mut acc = [0f32; 4];
            for sy in 0..N {
                for sx in 0..N {
                    let p = (
                        (x as f32 + (sx as f32 + 0.5) / N as f32) / size as f32,
                        (y as f32 + (sy as f32 + 0.5) / N as f32) / size as f32,
                    );
                    let c = color(p);
                    for i in 0..3 {
                        acc[i] += c[i] * c[3];
                    }
                    acc[3] += c[3];
                }
            }
            let a = acc[3];
            for v in &acc[..3] {
                rgba.push(if a > 0.0 { (v / a * 255.0).round() as u8 } else { 0 });
            }
            rgba.push((a / (N * N) as f32 * 255.0).round() as u8);
        }
    }
    Image { size, rgba }
}

/// Icono de la barra de menús. Es una "plantilla": solo importa la opacidad,
/// y macOS lo pinta en blanco o negro según el fondo de la barra.
pub fn tray(paused: bool) -> Image {
    // 36 px = 18 puntos en una pantalla Retina, el alto de un icono de la barra.
    render(36, |p| [0.0, 0.0, 0.0, if glyph(p, paused) { 1.0 } else { 0.0 }])
}

/// Icono de la app (para el Finder y Ajustes del Sistema): el mismo dibujo en
/// blanco sobre un cuadrado redondeado azul.
pub fn app_icon(size: u32) -> Image {
    render(size, |p| {
        if round_rect(p, (0.5, 0.5), (0.4, 0.4), 0.18) > 0.0 {
            return [0.0; 4];
        }
        // El dibujo, un poco más pequeño y centrado dentro del cuadrado.
        let q = ((p.0 - 0.5) / 0.62 + 0.5, (p.1 - 0.5) / 0.62 + 0.46);
        if glyph(q, false) {
            [1.0, 1.0, 1.0, 1.0]
        } else {
            // Degradado de arriba abajo.
            let t = ((p.1 - 0.1) / 0.8).clamp(0.0, 1.0);
            [0.20 - 0.10 * t, 0.50 - 0.18 * t, 0.96 - 0.16 * t, 1.0]
        }
    })
}

/// Guarda una imagen como PNG (lo usa `scripts/bundle.sh` para el icono).
pub fn write_png(image: &Image, path: &std::path::Path) -> std::io::Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, image.size, image.size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
    writer.write_image_data(&image.rgba).map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_have_the_right_size_and_some_ink() {
        for paused in [false, true] {
            let img = tray(paused);
            assert_eq!(img.rgba.len(), (img.size * img.size * 4) as usize);
            let ink = img.rgba.chunks(4).filter(|px| px[3] > 128).count();
            // Ni vacío ni un cuadrado macizo.
            assert!(ink > 100 && ink < (img.size * img.size / 2) as usize, "tinta: {ink}");
        }
        // El icono normal y el de pausa no pueden ser iguales.
        assert_ne!(tray(false).rgba, tray(true).rgba);
        // Las esquinas del icono de la app son transparentes.
        assert_eq!(app_icon(64).rgba[3], 0);
    }
}
