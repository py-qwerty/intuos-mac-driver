//! Formato de los paquetes USB de la Intuos PT S (CTH-480, `056A:0302`).
//! Verificado con capturas reales: ver `docs/protocolo.md`.

pub const WACOM_VID: u16 = 0x056A;
pub const INTUOS_PT_S_PID: u16 = 0x0302;
/// Interfaz USB del lápiz (modo Wacom).
pub const PEN_INTERFACE: i32 = 0;
/// Interfaz del táctil y los 4 botones.
pub const TOUCH_INTERFACE: i32 = 1;
/// Feature report que pasa la tableta a "modo Wacom" (lápiz absoluto con presión).
pub const MODE_WACOM: [u8; 2] = [0x02, 0x02];
/// Feature report del modo de fábrica (el que tiene recién enchufada; medido:
/// tras reiniciar la conexión USB el report 2 vale `02 01`; `[2, 0]` lo rechaza).
pub const MODE_MOUSE: [u8; 2] = [0x02, 0x01];

pub const PEN_MAX_X: f32 = 15200.0;
pub const PEN_MAX_Y: f32 = 9500.0;
pub const PEN_MAX_PRESSURE: f32 = 1023.0;
/// Rango de las coordenadas táctiles (12 bits en ambos ejes).
pub const TOUCH_MAX: f32 = 4096.0;
/// La superficie es 1,6 veces más ancha que alta, pero X e Y táctiles usan el
/// mismo rango: un paso en Y es físicamente más corto.
pub const TOUCH_ASPECT: f32 = PEN_MAX_X / PEN_MAX_Y;

/// Una lectura del lápiz.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct PenSample {
    /// Posición normalizada 0..1 sobre la superficie activa.
    pub x: f32,
    pub y: f32,
    /// Presión normalizada 0..1.
    pub pressure: f32,
    pub in_range: bool,
    pub tip: bool,
    pub eraser: bool,
    /// Botón lateral 1 (inferior) y 2 (superior).
    pub button1: bool,
    pub button2: bool,
}

/// Interpreta un paquete del lápiz (10 bytes):
///
/// ```text
/// byte 0   0x02
/// byte 1   0x80 en rango · 0x40 proximidad · 0x20 válido · 0x08 goma
///          0x04 botón 2 · 0x02 botón 1 · 0x01 punta
/// byte 2-3 X little endian (0..15200)
/// byte 4-5 Y little endian (0..9500)
/// byte 6-7 presión (10 bits)
/// ```
/// `None` si no es un paquete de lápiz (p. ej. los de reposo `c0 …`).
pub fn parse_pen(data: &[u8]) -> Option<PenSample> {
    if data.len() < 8 || data[0] != 0x02 {
        return None;
    }
    let s = data[1];
    let le16 = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    let valid = s & 0x20 != 0;
    let in_range = s & 0x80 != 0;
    Some(PenSample {
        x: (le16(2) as f32 / PEN_MAX_X).clamp(0.0, 1.0),
        y: (le16(4) as f32 / PEN_MAX_Y).clamp(0.0, 1.0),
        pressure: if valid { ((le16(6) & 0x03FF) as f32 / PEN_MAX_PRESSURE).clamp(0.0, 1.0) } else { 0.0 },
        in_range,
        tip: in_range && valid && s & 0x01 != 0,
        eraser: s & 0x08 != 0,
        button1: in_range && valid && s & 0x02 != 0,
        button2: in_range && valid && s & 0x04 != 0,
    })
}

/// Un dedo: posición normalizada 0..1 y tamaño del contacto.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Contact {
    pub x: f32,
    pub y: f32,
    pub w: u8,
    pub h: u8,
}

/// Contactos apoyados ahora (slot → contacto). Slot = id − 2.
pub type Contacts = std::collections::BTreeMap<u8, Contact>;

/// Aplica un paquete táctil (64 bytes) al estado de los dedos y devuelve la
/// máscara de botones de la tableta si el paquete la trae.
///
/// ```text
/// byte 0 = 0x02, byte 1 & 0x07 = nº de mensajes de 8 bytes; cada mensaje:
///   [id][estado][x_hi][y_hi][x_lo<<4 | y_lo][ancho][alto][0]
///   id 2..=17 → dedo (estado & 0x80 = tocando)
///   id 0x81   → máscara de dedos apoyados (bit n = slot n)
///   id 0x80   → botones de la tableta (máscara en el byte siguiente)
/// ```
pub fn parse_touch(data: &[u8], contacts: &mut Contacts) -> Option<u8> {
    if data.len() < 2 || data[0] != 0x02 {
        return None;
    }
    let mut buttons = None;
    let count = (data[1] & 0x07) as usize;
    for i in 0..count {
        let o = 2 + 8 * i;
        if o + 5 > data.len() {
            break;
        }
        let id = data[o];
        if id == 0x80 {
            buttons = Some(data[o + 1]);
            continue;
        }
        if id == 0x81 {
            // Máscara de dedos apoyados: quita los que ya no están (más fiable
            // que esperar al mensaje de "levantado").
            let mask = u32::from_le_bytes([data[o + 1], data[o + 2], data[o + 3], 0]);
            contacts.retain(|slot, _| mask & (1 << *slot) != 0);
            continue;
        }
        if !(2..=17).contains(&id) {
            continue;
        }
        let slot = id - 2;
        if data[o + 1] & 0x80 != 0 {
            let x = ((data[o + 2] as u16) << 4) | (data[o + 4] >> 4) as u16;
            let y = ((data[o + 3] as u16) << 4) | (data[o + 4] & 0x0f) as u16;
            let (w, h) = (data.get(o + 5).copied().unwrap_or(0), data.get(o + 6).copied().unwrap_or(0));
            contacts.insert(slot, Contact { x: x as f32 / TOUCH_MAX, y: y as f32 / TOUCH_MAX, w, h });
        } else {
            contacts.remove(&slot);
        }
    }
    buttons
}

/// Lee una captura (`<ms> if0|if1 <bytes hex>` por línea) como la que guarda
/// el programa del otro proyecto. Devuelve (ms, interfaz, bytes).
pub fn read_capture(text: &str) -> Vec<(u64, u8, Vec<u8>)> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let ms = f.next()?.parse().ok()?;
            let iface = match f.next()? {
                "if0" => 0,
                "if1" => 1,
                "if2" => 2,
                _ => return None,
            };
            let data = f.map(|b| u8::from_str_radix(b, 16)).collect::<Result<Vec<_>, _>>().ok()?;
            Some((ms, iface, data))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let mut v: Vec<u8> = s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        v.resize(64, 0);
        v
    }

    #[test]
    fn pen_real_packet() {
        // Paquete real: punta apoyada, x=5947, y=4928, presión=178.
        let p = parse_pen(&[0x02, 0xE1, 0x3B, 0x17, 0x40, 0x13, 0xB2, 0x00, 0x00, 0x00]).unwrap();
        assert!(p.in_range && p.tip && !p.eraser);
        assert!((p.x * PEN_MAX_X - 5947.0).abs() < 0.5);
        assert!((p.y * PEN_MAX_Y - 4928.0).abs() < 0.5);
        assert!((p.pressure * PEN_MAX_PRESSURE - 178.0).abs() < 0.5);
        assert!(parse_pen(&[0xC0, 0, 0, 0, 0, 0, 0, 0, 0x40, 0x01]).is_none());
    }

    #[test]
    fn touch_three_fingers_mask_and_buttons() {
        let mut c = Contacts::new();
        parse_touch(&hex("02 03 02 90 af 19 02 04 04 00 03 90 6b 38 ed 05 04 00 04 90 5f e9 96 04 04 00"), &mut c);
        assert_eq!(c.len(), 3);
        assert!((c[&0].x * TOUCH_MAX - 0xaf0 as f32).abs() < 0.5 && (c[&0].y * TOUCH_MAX - 0x192 as f32).abs() < 0.5);
        parse_touch(&hex("02 01 04 20 5f e9 96 04 04 00"), &mut c);
        assert_eq!(c.len(), 2);
        parse_touch(&hex("02 01 81 01 00 00 00 00 00 00"), &mut c);
        assert_eq!(c.keys().copied().collect::<Vec<_>>(), vec![0]);
        assert_eq!(parse_touch(&hex("02 01 80 04 00 00 00 00 00 00"), &mut c), Some(0x04));
        assert_eq!(parse_touch(&hex("02 01 80 00"), &mut c), Some(0));
    }

    #[test]
    fn capture_lines() {
        let v = read_capture("1797680434338 if0 c0 00 40 01\nbasura\n12 if1 02 01");
        assert_eq!(v.len(), 2);
        assert_eq!(v[1], (12, 1, vec![2, 1]));
    }
}
