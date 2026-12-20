//! Lógica pura de la inyección en Windows: decisiones y conversiones que no
//! necesitan hablar con el sistema. No importa el crate `windows-sys` ni usa
//! `unsafe`, así que compila y se prueba con `cargo test` en cualquier
//! sistema (también en el Mac).
//!
//! Aquí viven:
//! - las teclas virtuales de Windows (`VK_…`) y la traducción desde las de
//!   macOS (`kVK_…`);
//! - los atajos de cada [`Action`] y el orden en que se pulsan las teclas;
//! - los acumuladores de rueda (scroll y zoom);
//! - la regla de "completar" un deslizamiento de tres dedos;
//! - la conversión de coordenadas para `SendInput`;
//! - la máquina de estados del lápiz ([`PenTracker`]).

use crate::output::{Action, Keys, MouseButton};

// ---------------------------------------------------------------------
// Teclas virtuales de Windows (`VK_…`, cabecera WinUser.h)
// ---------------------------------------------------------------------
pub const VK_BACK: u16 = 0x08; // retroceso (borrar hacia atrás)
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12; // Alt (se llama "menu" por razones históricas)
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21; // Re Pág
pub const VK_NEXT: u16 = 0x22; // Av Pág
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_INSERT: u16 = 0x2D;
pub const VK_DELETE: u16 = 0x2E; // suprimir (borrar hacia delante)
pub const VK_LWIN: u16 = 0x5B; // tecla Windows izquierda
pub const VK_RWIN: u16 = 0x5C;
pub const VK_F1: u16 = 0x70; // F2 = 0x71 … F12 = 0x7B
pub const VK_OEM_1: u16 = 0xBA; // ; en un teclado de EE. UU.
pub const VK_OEM_PLUS: u16 = 0xBB; // la tecla del + (en cualquier idioma)
pub const VK_OEM_COMMA: u16 = 0xBC;
pub const VK_OEM_MINUS: u16 = 0xBD; // la tecla del −
pub const VK_OEM_PERIOD: u16 = 0xBE;
pub const VK_OEM_2: u16 = 0xBF; // /
pub const VK_OEM_3: u16 = 0xC0; // `
pub const VK_OEM_4: u16 = 0xDB; // [
pub const VK_OEM_5: u16 = 0xDC; // \
pub const VK_OEM_6: u16 = 0xDD; // ]
pub const VK_OEM_7: u16 = 0xDE; // '

/// Letra o número: en Windows el código virtual de `A`–`Z` y `0`–`9` es su
/// código ASCII en mayúscula.
const fn ch(c: char) -> u16 {
    c as u16
}

// ---------------------------------------------------------------------
// Atajos
// ---------------------------------------------------------------------

/// Un atajo de Windows: modificadores + una tecla.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Chord {
    pub win: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Tecla virtual de Windows (`VK_…`).
    pub key: u16,
}

impl Chord {
    pub const fn key(key: u16) -> Self {
        Chord { win: false, ctrl: false, alt: false, shift: false, key }
    }
    pub const fn ctrl(key: u16) -> Self {
        Chord { ctrl: true, ..Chord::key(key) }
    }
    pub const fn alt(key: u16) -> Self {
        Chord { alt: true, ..Chord::key(key) }
    }
    pub const fn win(key: u16) -> Self {
        Chord { win: true, ..Chord::key(key) }
    }
    pub const fn win_ctrl(key: u16) -> Self {
        Chord { win: true, ctrl: true, ..Chord::key(key) }
    }
}

/// Una pulsación suelta: bajar o subir una tecla.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyStroke {
    pub vk: u16,
    pub down: bool,
    /// Tecla "extendida" (`KEYEVENTF_EXTENDEDKEY`), ver [`is_extended`].
    pub extended: bool,
}

impl KeyStroke {
    pub fn new(vk: u16, down: bool) -> Self {
        KeyStroke { vk, down, extended: is_extended(vk) }
    }
}

/// ¿Es una tecla "extendida"? En el teclado original de IBM las flechas,
/// Inicio, Fin… solo existían en el teclado numérico. Cuando se añadieron como
/// teclas aparte, se les puso una marca ("extendida") para distinguirlas. Si
/// no se pone, Windows puede entender "4 del teclado numérico" en vez de
/// "flecha izquierda", y atajos como Win+Ctrl+← fallan o hacen otra cosa.
pub fn is_extended(vk: u16) -> bool {
    matches!(vk, VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN | VK_PRIOR | VK_NEXT | VK_END | VK_HOME | VK_INSERT | VK_DELETE | VK_LWIN | VK_RWIN)
}

/// Secuencia de pulsaciones de un atajo: primero bajan los modificadores
/// (Win, Ctrl, Alt, Mayús), luego baja y sube la tecla, y al final suben los
/// modificadores **en orden inverso**, como haría una mano.
pub fn strokes(chord: Chord) -> Vec<KeyStroke> {
    let mods: Vec<u16> = [(chord.win, VK_LWIN), (chord.ctrl, VK_CONTROL), (chord.alt, VK_MENU), (chord.shift, VK_SHIFT)]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, vk)| vk)
        .collect();
    let mut out = Vec::with_capacity(mods.len() * 2 + 2);
    out.extend(mods.iter().map(|&vk| KeyStroke::new(vk, true)));
    out.push(KeyStroke::new(chord.key, true));
    out.push(KeyStroke::new(chord.key, false));
    out.extend(mods.iter().rev().map(|&vk| KeyStroke::new(vk, false)));
    out
}

/// Atajo de Windows de cada acción. `None` = no se manda ninguna tecla
/// (`Nothing`, `Mouse`, `TogglePause`, `Draw` o un `Keys` sin traducción).
pub fn chord_for(action: Action) -> Option<Chord> {
    Some(match action {
        Action::Keys(k) => return keys_to_chord(k),
        Action::Undo => Chord::ctrl(ch('Z')),
        Action::Redo => Chord::ctrl(ch('Y')),
        Action::Copy => Chord::ctrl(ch('C')),
        Action::Paste => Chord::ctrl(ch('V')),
        Action::Back => Chord::alt(VK_LEFT),
        Action::Forward => Chord::alt(VK_RIGHT),
        Action::ZoomIn => Chord::ctrl(VK_OEM_PLUS),
        Action::ZoomOut => Chord::ctrl(VK_OEM_MINUS),
        // Vista de tareas. Windows no tiene "ventanas de esta app" (App
        // Exposé), así que las dos acciones abren lo mismo.
        Action::MissionControl | Action::AppExpose => Chord::win(VK_TAB),
        Action::ShowDesktop => Chord::win(ch('D')),
        // La tecla Windows sola abre el menú Inicio.
        Action::Launchpad => Chord::key(VK_LWIN),
        Action::SpaceLeft => Chord::win_ctrl(VK_LEFT),
        Action::SpaceRight => Chord::win_ctrl(VK_RIGHT),
        Action::NotificationCenter => Chord::win(ch('N')),
        Action::Nothing | Action::Mouse(_) | Action::TogglePause | Action::Draw => return None,
    })
}

/// Traduce un atajo guardado con códigos de macOS a uno de Windows.
///
/// Convención Mac → Windows: `cmd` (⌘) pasa a ser **Ctrl**, porque los atajos
/// habituales son los mismos cambiando esa tecla (⌘C → Ctrl+C). `ctrl`
/// también es Ctrl (si están los dos, Ctrl se pulsa una sola vez), `alt` (⌥)
/// es Alt y `shift` es Mayús.
pub fn keys_to_chord(k: Keys) -> Option<Chord> {
    let key = mac_key_to_vk(k.key)?;
    Some(Chord { win: false, ctrl: k.cmd || k.ctrl, alt: k.alt, shift: k.shift, key })
}

/// Tecla virtual de macOS (`kVK_…`, cabecera `HIToolbox/Events.h`) → tecla
/// virtual de Windows. Los códigos de macOS son *posiciones* en un teclado
/// ANSI (por eso no van en orden alfabético); los de Windows para letras y
/// números son su código ASCII. `None` si no hay traducción.
pub fn mac_key_to_vk(key: u16) -> Option<u16> {
    Some(match key {
        // Letras.
        0 => ch('A'),
        1 => ch('S'),
        2 => ch('D'),
        3 => ch('F'),
        4 => ch('H'),
        5 => ch('G'),
        6 => ch('Z'),
        7 => ch('X'),
        8 => ch('C'),
        9 => ch('V'),
        11 => ch('B'),
        12 => ch('Q'),
        13 => ch('W'),
        14 => ch('E'),
        15 => ch('R'),
        16 => ch('Y'),
        17 => ch('T'),
        31 => ch('O'),
        32 => ch('U'),
        34 => ch('I'),
        35 => ch('P'),
        37 => ch('L'),
        38 => ch('J'),
        40 => ch('K'),
        45 => ch('N'),
        46 => ch('M'),
        // Números de la fila superior.
        18 => ch('1'),
        19 => ch('2'),
        20 => ch('3'),
        21 => ch('4'),
        23 => ch('5'),
        22 => ch('6'),
        26 => ch('7'),
        28 => ch('8'),
        25 => ch('9'),
        29 => ch('0'),
        // Signos (posición en un teclado de EE. UU.).
        24 => VK_OEM_PLUS,   // =
        27 => VK_OEM_MINUS,  // -
        30 => VK_OEM_6,      // ]
        33 => VK_OEM_4,      // [
        39 => VK_OEM_7,      // '
        41 => VK_OEM_1,      // ;
        42 => VK_OEM_5,      // \
        43 => VK_OEM_COMMA,  // ,
        44 => VK_OEM_2,      // /
        47 => VK_OEM_PERIOD, // .
        50 => VK_OEM_3,      // `
        // Teclas de edición.
        36 => VK_RETURN,
        48 => VK_TAB,
        49 => VK_SPACE,
        51 => VK_BACK,    // kVK_Delete: borrar hacia atrás
        53 => VK_ESCAPE,
        117 => VK_DELETE, // kVK_ForwardDelete: suprimir
        115 => VK_HOME,
        119 => VK_END,
        116 => VK_PRIOR,
        121 => VK_NEXT,
        // Flechas.
        123 => VK_LEFT,
        124 => VK_RIGHT,
        125 => VK_DOWN,
        126 => VK_UP,
        // Teclas de función (en macOS tampoco van en orden).
        122 => VK_F1,
        120 => VK_F1 + 1,
        99 => VK_F1 + 2,
        118 => VK_F1 + 3,
        96 => VK_F1 + 4,
        97 => VK_F1 + 5,
        98 => VK_F1 + 6,
        100 => VK_F1 + 7,
        101 => VK_F1 + 8,
        109 => VK_F1 + 9,
        103 => VK_F1 + 10,
        111 => VK_F1 + 11,
        _ => return None,
    })
}

// ---------------------------------------------------------------------
// Acumuladores
// ---------------------------------------------------------------------

/// Guarda los decimales que sobran al convertir a enteros, para sumarlos al
/// siguiente evento. Sin esto, un movimiento lento (0,4 px cada vez) se
/// redondearía siempre a 0 y no avanzaría nunca.
#[derive(Clone, Copy, Debug, Default)]
pub struct Carry(f64);

impl Carry {
    /// Suma `v` y devuelve la parte entera acumulada; el resto se queda.
    pub fn take(&mut self, v: f64) -> i32 {
        self.0 += v;
        let whole = self.0.trunc();
        self.0 -= whole;
        whole as i32
    }
    /// Como [`Carry::take`], pero solo entrega múltiplos de `step` (p. ej.
    /// con `step = 120` solo salen "clics" enteros de rueda).
    pub fn take_step(&mut self, v: f64, step: i32) -> i32 {
        let step = step.max(1);
        self.0 += v;
        let steps = (self.0 / step as f64).trunc();
        self.0 -= steps * step as f64;
        steps as i32 * step
    }
    pub fn reset(&mut self) {
        self.0 = 0.0;
    }
}

/// Un "clic" de rueda de ratón clásica (`WHEEL_DELTA`). Las ruedas y
/// touchpads de alta resolución mandan valores más pequeños.
pub const WHEEL_DELTA: i32 = 120;

/// Convierte un scroll de `Out` (puntos; positivo = el contenido baja / va a
/// la derecha) en unidades de rueda de Windows `(horizontal, vertical)`.
///
/// - Vertical: en Windows, rueda **positiva** = girar la rueda hacia delante =
///   la vista sube = el contenido **baja**. Es el mismo sentido que `dy`, así
///   que no se cambia el signo.
/// - Horizontal: en Windows, rueda horizontal **positiva** = la vista va a la
///   derecha = el contenido va a la **izquierda**. Es el sentido contrario a
///   `dx`, así que se cambia el signo.
pub fn scroll_to_wheel(dx: f64, dy: f64, units_per_point: f64) -> (f64, f64) {
    (-dx * units_per_point, dy * units_per_point)
}

// ---------------------------------------------------------------------
// Deslizamiento de tres dedos
// ---------------------------------------------------------------------

/// Al levantar los dedos de un deslizamiento: ¿se completa o no? Es la misma
/// regla que en macOS (`mac::inject::logic::swipe_completes`): se completa si
/// se ha recorrido más de la mitad o si se soltó con un "latigazo" en ese
/// sentido; un latigazo en sentido contrario lo cancela.
pub fn swipe_completes(progress: f64, velocity: f64) -> bool {
    if progress == 0.0 {
        return false;
    }
    let along = velocity * progress.signum();
    along > 1.5 || (progress.abs() > 0.5 && along > -1.5)
}

/// Qué hace Windows al completar un deslizamiento. `progress` sigue a los
/// dedos: positivo = derecha / abajo.
pub fn swipe_action(horizontal: bool, progress: f64) -> Action {
    match (horizontal, progress > 0.0) {
        // Dedos a la derecha: el escritorio actual "se va" a la derecha y
        // aparece el de la izquierda (como en el touchpad de Windows 11).
        (true, true) => Action::SpaceLeft,
        (true, false) => Action::SpaceRight,
        // Dedos arriba: Vista de tareas. Dedos abajo: mostrar el escritorio.
        (false, false) => Action::MissionControl,
        (false, true) => Action::ShowDesktop,
    }
}

// ---------------------------------------------------------------------
// Coordenadas
// ---------------------------------------------------------------------

/// El "escritorio virtual": el rectángulo que envuelve todas las pantallas,
/// en píxeles. El origen (0, 0) es la esquina de arriba a la izquierda de la
/// pantalla principal, así que `x`/`y` son negativos si hay una pantalla a la
/// izquierda o encima de ella.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtualScreen {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl VirtualScreen {
    /// Recorta un punto para que quede dentro del escritorio virtual.
    pub fn clamp(self, x: i32, y: i32) -> (i32, i32) {
        let max_x = self.x + self.w.max(1) - 1;
        let max_y = self.y + self.h.max(1) - 1;
        (x.clamp(self.x, max_x), y.clamp(self.y, max_y))
    }

    /// Píxel → coordenada "normalizada" de `SendInput` con
    /// `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`: 0 es el borde
    /// izquierdo/superior del escritorio virtual y 65535 el derecho/inferior.
    ///
    /// Windows deshace la cuenta con una división entera
    /// (`píxel = normalizado × ancho / 65536`), así que si mandáramos justo el
    /// borde de un píxel, un redondeo nos podría dejar en el de al lado. Por
    /// eso se apunta al **centro** del píxel (el `+ 0.5`).
    pub fn normalize(self, x: i32, y: i32) -> (i32, i32) {
        let (x, y) = self.clamp(x, y);
        let one = |v: i32, origin: i32, size: i32| -> i32 {
            let n = ((v - origin) as f64 + 0.5) * 65536.0 / size.max(1) as f64;
            (n.floor() as i32).clamp(0, 65535)
        };
        (one(x, self.x, self.w), one(y, self.y, self.h))
    }
}

// ---------------------------------------------------------------------
// Lápiz
// ---------------------------------------------------------------------

// Banderas de puntero (`POINTER_FLAG_…`) y de lápiz (`PEN_FLAG_…`,
// `PEN_MASK_…`). Están copiadas aquí para poder probar la lógica sin el crate
// de Windows; `sys.rs` comprueba al compilar que coinciden con las oficiales.
pub const POINTER_FLAG_INRANGE: u32 = 0x0000_0002;
pub const POINTER_FLAG_INCONTACT: u32 = 0x0000_0004;
pub const POINTER_FLAG_DOWN: u32 = 0x0001_0000;
pub const POINTER_FLAG_UPDATE: u32 = 0x0002_0000;
pub const POINTER_FLAG_UP: u32 = 0x0004_0000;
pub const PEN_FLAG_BARREL: u32 = 0x1;
pub const PEN_FLAG_INVERTED: u32 = 0x2;
pub const PEN_FLAG_ERASER: u32 = 0x4;
pub const PEN_MASK_PRESSURE: u32 = 0x1;
pub const PEN_MASK_TILT_X: u32 = 0x4;
pub const PEN_MASK_TILT_Y: u32 = 0x8;

/// Presión máxima de un lápiz en Windows (`POINTER_PEN_INFO.pressure`).
pub const PEN_MAX_PRESSURE: u32 = 1024;

/// En qué momento de su "vida" está el lápiz en un fotograma.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PenPhase {
    /// Flotando cerca de la tableta, sin tocar.
    Hover,
    /// Acaba de tocar.
    Down,
    /// Sigue tocando (un trazo).
    Contact,
    /// Se levanta. Windows da además el lápiz por fuera de rango; el siguiente
    /// `Hover` lo vuelve a meter.
    Up,
    /// Se aleja estando flotando.
    Leave,
}

/// Un "fotograma" del lápiz: lo que se le manda a
/// `InjectSyntheticPointerInput`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PenFrame {
    pub phase: PenPhase,
    /// Píxeles de la pantalla virtual.
    pub x: i32,
    pub y: i32,
    /// 0..=1024.
    pub pressure: u32,
    /// Inclinación en grados, −90..=90.
    pub tilt_x: i32,
    pub tilt_y: i32,
    /// Se está usando la goma (el otro extremo del lápiz).
    pub eraser: bool,
    /// Botón lateral pulsado durante un trazo.
    pub barrel: bool,
}

impl PenFrame {
    /// `POINTER_INFO.pointerFlags` de este fotograma.
    pub fn pointer_flags(&self) -> u32 {
        match self.phase {
            PenPhase::Hover => POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE,
            PenPhase::Down => POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_DOWN,
            PenPhase::Contact => POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_UPDATE,
            PenPhase::Up => POINTER_FLAG_UP,
            PenPhase::Leave => POINTER_FLAG_UPDATE,
        }
    }

    /// `POINTER_PEN_INFO.penFlags`: goma y botón lateral.
    ///
    /// Con la goma, un lápiz real marca "invertido" mientras flota y añade
    /// "borrando" cuando toca; se hace igual.
    pub fn pen_flags(&self) -> u32 {
        let mut f = 0;
        if self.eraser {
            f |= PEN_FLAG_INVERTED;
            if matches!(self.phase, PenPhase::Down | PenPhase::Contact) {
                f |= PEN_FLAG_ERASER;
            }
        }
        if self.barrel {
            f |= PEN_FLAG_BARREL;
        }
        f
    }

    /// `POINTER_PEN_INFO.penMask`: qué campos opcionales llevan dato.
    pub fn pen_mask(&self) -> u32 {
        PEN_MASK_PRESSURE | PEN_MASK_TILT_X | PEN_MASK_TILT_Y
    }
}

/// Presión 0.0..=1.0 → 0..=1024.
pub fn pressure_units(p: f32) -> u32 {
    (p.clamp(0.0, 1.0) * PEN_MAX_PRESSURE as f32).round() as u32
}

/// Inclinación −1.0..=1.0 (como en `Out`) → grados −90..=90.
pub fn tilt_degrees(t: f32) -> i32 {
    (t.clamp(-1.0, 1.0) * 90.0).round() as i32
}

/// Lo que hay que hacer en el sistema por un evento del lápiz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PenStep {
    /// Mandar un fotograma de lápiz de verdad.
    Frame(PenFrame),
    /// Mover el puntero del ratón a esa posición.
    MouseMove { x: i32, y: i32 },
    /// Pulsar o soltar un botón del ratón en esa posición.
    MouseButton { button: MouseButton, down: bool, x: i32, y: i32 },
}

/// Máquina de estados del lápiz. Recibe lo que dice el núcleo (proximidad,
/// movimiento, botones) y decide qué mandar a Windows.
///
/// Tiene dos modos:
///
/// - **Tinta**: se mandan fotogramas de lápiz de verdad (con presión). Es el
///   modo normal: flotar y dibujar con la punta.
/// - **Ratón**: se mandan eventos de ratón. Se usa mientras haya pulsado un
///   botón lateral que se pulsó *flotando* (para que el clic derecho funcione
///   sin tocar la tableta, como con el controlador de Wacom), y siempre si
///   este Windows no admite lápices sintéticos (`ink == false`).
///
/// Si el botón lateral derecho se pulsa a mitad de un trazo, no se cambia de
/// modo: se marca en el propio trazo (`PEN_FLAG_BARREL`).
#[derive(Clone, Copy, Debug)]
pub struct PenTracker {
    ink: bool,
    in_range: bool,
    contact: bool,
    eraser: bool,
    barrel: bool,
    /// Botones que hemos pulsado como ratón (máscara de `MouseButton::bit`).
    mouse_held: u8,
    x: i32,
    y: i32,
    pressure: u32,
    tilt: (i32, i32),
}

impl PenTracker {
    /// `ink` = hay lápiz sintético disponible.
    pub fn new(ink: bool) -> Self {
        PenTracker { ink, in_range: false, contact: false, eraser: false, barrel: false, mouse_held: 0, x: 0, y: 0, pressure: 0, tilt: (0, 0) }
    }

    pub fn ink(&self) -> bool {
        self.ink
    }

    /// Renunciar al lápiz sintético (p. ej. porque la inyección falla
    /// siempre): desde ahora todo va como ratón.
    pub fn disable_ink(&mut self) {
        self.ink = false;
        self.forget_pointer();
    }

    /// Olvidar el estado del lápiz sintético sin mandar nada (se usa cuando
    /// una inyección ha fallado y ya no sabemos qué cree Windows).
    pub fn forget_pointer(&mut self) {
        self.in_range = false;
        self.contact = false;
        self.barrel = false;
    }

    fn frame(&self, phase: PenPhase) -> PenFrame {
        let touching = matches!(phase, PenPhase::Down | PenPhase::Contact);
        PenFrame { phase, x: self.x, y: self.y, pressure: if touching { self.pressure } else { 0 }, tilt_x: self.tilt.0, tilt_y: self.tilt.1, eraser: self.eraser, barrel: self.barrel }
    }

    fn mouse_mode(&self) -> bool {
        !self.ink || self.mouse_held != 0
    }

    /// El lápiz entra o sale del alcance de la tableta.
    pub fn proximity(&mut self, entering: bool, eraser: bool) -> Vec<PenStep> {
        if entering {
            // Aún no sabemos dónde está: el primer movimiento lo mostrará.
            self.eraser = eraser;
            Vec::new()
        } else {
            self.release_all()
        }
    }

    /// Soltar todo lo que esté pulsado y sacar el lápiz de rango.
    pub fn release_all(&mut self) -> Vec<PenStep> {
        let mut steps = Vec::new();
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle, MouseButton::Back, MouseButton::Forward] {
            if self.mouse_held & button.bit() != 0 {
                steps.push(PenStep::MouseButton { button, down: false, x: self.x, y: self.y });
            }
        }
        self.mouse_held = 0;
        if self.contact {
            steps.push(PenStep::Frame(self.frame(PenPhase::Up)));
        } else if self.in_range {
            steps.push(PenStep::Frame(self.frame(PenPhase::Leave)));
        }
        self.forget_pointer();
        steps
    }

    /// El lápiz se mueve (o cambia la presión).
    pub fn motion(&mut self, x: i32, y: i32, pressure: u32, tilt: (i32, i32), eraser: bool) -> Vec<PenStep> {
        (self.x, self.y, self.pressure, self.tilt) = (x, y, pressure, tilt);
        if !self.contact {
            self.eraser = eraser;
        }
        if self.mouse_mode() {
            vec![PenStep::MouseMove { x, y }]
        } else if self.contact {
            vec![PenStep::Frame(self.frame(PenPhase::Contact))]
        } else {
            self.in_range = true;
            vec![PenStep::Frame(self.frame(PenPhase::Hover))]
        }
    }

    /// Cambia un botón: `Left` es la punta; los demás, los botones laterales.
    pub fn button(&mut self, button: MouseButton, down: bool, x: i32, y: i32, pressure: u32) -> Vec<PenStep> {
        (self.x, self.y) = (x, y);
        let bit = button.bit();
        let mut steps = Vec::new();
        match (button, down) {
            // ----- La punta toca -----
            (MouseButton::Left, true) => {
                if self.mouse_mode() {
                    self.mouse_held |= bit;
                    steps.push(PenStep::MouseButton { button, down, x, y });
                } else if !self.contact {
                    self.pressure = pressure;
                    if !self.in_range {
                        // Que Windows vea llegar el lápiz antes de tocar.
                        steps.push(PenStep::Frame(self.frame(PenPhase::Hover)));
                    }
                    self.in_range = true;
                    self.contact = true;
                    steps.push(PenStep::Frame(self.frame(PenPhase::Down)));
                }
            }
            // ----- La punta se levanta -----
            (MouseButton::Left, false) => {
                if self.mouse_held & bit != 0 {
                    self.mouse_held &= !bit;
                    steps.push(PenStep::MouseButton { button, down, x, y });
                } else if self.contact {
                    self.pressure = 0;
                    steps.push(PenStep::Frame(self.frame(PenPhase::Up)));
                    // `POINTER_FLAG_UP` sin `INRANGE` saca el lápiz de rango.
                    self.contact = false;
                    self.in_range = false;
                }
            }
            // ----- Se pulsa un botón lateral -----
            (_, true) => {
                if self.ink && self.contact {
                    // A mitad de un trazo: solo el derecho, como "barrel".
                    if button == MouseButton::Right && !self.barrel {
                        self.barrel = true;
                        steps.push(PenStep::Frame(self.frame(PenPhase::Contact)));
                    }
                } else if self.mouse_held & bit == 0 {
                    // Flotando: pasar a modo ratón. Antes se retira el lápiz
                    // sintético para que no haya dos punteros a la vez.
                    if self.in_range {
                        steps.push(PenStep::Frame(self.frame(PenPhase::Leave)));
                        self.in_range = false;
                    }
                    self.mouse_held |= bit;
                    steps.push(PenStep::MouseButton { button, down, x, y });
                }
            }
            // ----- Se suelta un botón lateral -----
            (_, false) => {
                if self.mouse_held & bit != 0 {
                    self.mouse_held &= !bit;
                    steps.push(PenStep::MouseButton { button, down, x, y });
                } else if button == MouseButton::Right && self.barrel {
                    self.barrel = false;
                    if self.contact {
                        steps.push(PenStep::Frame(self.frame(PenPhase::Contact)));
                    }
                }
            }
        }
        steps
    }

    /// Fotograma para "refrescar" el lápiz cuando lleva un rato quieto, o
    /// `None` si ahora mismo no hay lápiz sintético en pantalla.
    pub fn refresh(&self) -> Option<PenFrame> {
        if self.contact {
            Some(self.frame(PenPhase::Contact))
        } else if self.in_range {
            Some(self.frame(PenPhase::Hover))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_shortcuts() {
        assert_eq!(chord_for(Action::Undo), Some(Chord::ctrl(0x5A)));
        assert_eq!(chord_for(Action::Redo), Some(Chord::ctrl(0x59)));
        assert_eq!(chord_for(Action::Copy), Some(Chord::ctrl(0x43)));
        assert_eq!(chord_for(Action::Paste), Some(Chord::ctrl(0x56)));
        assert_eq!(chord_for(Action::Back), Some(Chord::alt(VK_LEFT)));
        assert_eq!(chord_for(Action::Forward), Some(Chord::alt(VK_RIGHT)));
        assert_eq!(chord_for(Action::ZoomIn), Some(Chord::ctrl(0xBB)));
        assert_eq!(chord_for(Action::ZoomOut), Some(Chord::ctrl(0xBD)));
        assert_eq!(chord_for(Action::MissionControl), Some(Chord::win(VK_TAB)));
        assert_eq!(chord_for(Action::AppExpose), Some(Chord::win(VK_TAB)));
        assert_eq!(chord_for(Action::ShowDesktop), Some(Chord::win(0x44)));
        assert_eq!(chord_for(Action::Launchpad), Some(Chord::key(VK_LWIN)));
        assert_eq!(chord_for(Action::SpaceLeft), Some(Chord::win_ctrl(VK_LEFT)));
        assert_eq!(chord_for(Action::SpaceRight), Some(Chord::win_ctrl(VK_RIGHT)));
        assert_eq!(chord_for(Action::NotificationCenter), Some(Chord::win(0x4E)));
        assert_eq!(chord_for(Action::Nothing), None);
        assert_eq!(chord_for(Action::TogglePause), None);
        assert_eq!(chord_for(Action::Mouse(MouseButton::Left)), None);
    }

    #[test]
    fn modifiers_go_down_in_order_and_up_reversed() {
        let s = strokes(Chord::win_ctrl(VK_RIGHT));
        let seq: Vec<(u16, bool)> = s.iter().map(|k| (k.vk, k.down)).collect();
        assert_eq!(seq, [(VK_LWIN, true), (VK_CONTROL, true), (VK_RIGHT, true), (VK_RIGHT, false), (VK_CONTROL, false), (VK_LWIN, false)]);
        // La flecha y la tecla Windows son extendidas; Ctrl no.
        let ext: Vec<bool> = s.iter().map(|k| k.extended).collect();
        assert_eq!(ext, [true, false, true, true, false, true]);
        // La tecla Windows sola: bajar y subir.
        assert_eq!(strokes(Chord::key(VK_LWIN)).len(), 2);
        // Los cuatro modificadores a la vez.
        let all = strokes(Chord { win: true, ctrl: true, alt: true, shift: true, key: 0x41 });
        let vks: Vec<u16> = all.iter().map(|k| k.vk).collect();
        assert_eq!(vks, [VK_LWIN, VK_CONTROL, VK_MENU, VK_SHIFT, 0x41, 0x41, VK_SHIFT, VK_MENU, VK_CONTROL, VK_LWIN]);
    }

    #[test]
    fn mac_keys_translate() {
        assert_eq!(mac_key_to_vk(6), Some(0x5A)); // Z
        assert_eq!(mac_key_to_vk(0), Some(0x41)); // A
        assert_eq!(mac_key_to_vk(29), Some(0x30)); // 0
        assert_eq!(mac_key_to_vk(23), Some(0x35)); // 5
        assert_eq!(mac_key_to_vk(22), Some(0x36)); // 6
        assert_eq!(mac_key_to_vk(49), Some(VK_SPACE));
        assert_eq!(mac_key_to_vk(36), Some(VK_RETURN));
        assert_eq!(mac_key_to_vk(48), Some(VK_TAB));
        assert_eq!(mac_key_to_vk(53), Some(VK_ESCAPE));
        assert_eq!(mac_key_to_vk(51), Some(VK_BACK));
        assert_eq!(mac_key_to_vk(123), Some(VK_LEFT));
        assert_eq!(mac_key_to_vk(126), Some(VK_UP));
        assert_eq!(mac_key_to_vk(122), Some(0x70)); // F1
        assert_eq!(mac_key_to_vk(111), Some(0x7B)); // F12
        assert_eq!(mac_key_to_vk(10), None); // tecla ISO sin equivalente
        assert_eq!(mac_key_to_vk(999), None);
        // Las 26 letras y los 10 números están todos y no se repiten.
        let mut seen: Vec<u16> = (0..=50).filter_map(mac_key_to_vk).filter(|vk| vk.is_ascii_alphanumeric_vk()).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 36);

        // ⌘⇧Z → Ctrl+Mayús+Z; ⌘ y ⌃ juntos son un solo Ctrl.
        let k = Keys { key: 6, cmd: true, shift: true, alt: false, ctrl: true };
        assert_eq!(keys_to_chord(k), Some(Chord { win: false, ctrl: true, alt: false, shift: true, key: 0x5A }));
        assert_eq!(chord_for(Action::Keys(Keys { key: 999, cmd: true, ..Default::default() })), None);
    }

    trait IsAlnumVk {
        fn is_ascii_alphanumeric_vk(&self) -> bool;
    }
    impl IsAlnumVk for u16 {
        fn is_ascii_alphanumeric_vk(&self) -> bool {
            (0x30..=0x39).contains(self) || (0x41..=0x5A).contains(self)
        }
    }

    #[test]
    fn carry_keeps_fractions() {
        let mut c = Carry::default();
        assert_eq!([c.take(0.4), c.take(0.4), c.take(0.4)], [0, 0, 1]);
        let mut c = Carry::default();
        assert_eq!([c.take(-0.6), c.take(-0.6)], [0, -1]);
        // Solo múltiplos de 120.
        let mut c = Carry::default();
        assert_eq!([c.take_step(100.0, 120), c.take_step(100.0, 120), c.take_step(-300.0, 120)], [0, 120, -120]);
        c.reset();
        assert_eq!(c.take(0.9), 0);
    }

    #[test]
    fn scroll_signs() {
        // 50 puntos hacia abajo (contenido baja) = un clic de rueda hacia
        // delante (positivo).
        assert_eq!(scroll_to_wheel(0.0, 50.0, 2.4), (-0.0, 120.0));
        // Contenido a la derecha = rueda horizontal negativa.
        assert_eq!(scroll_to_wheel(50.0, 0.0, 2.4).0, -120.0);
    }

    #[test]
    fn swipe_rules() {
        assert!(swipe_completes(0.6, 0.0));
        assert!(swipe_completes(-0.6, 0.0));
        assert!(!swipe_completes(0.3, 0.0));
        assert!(swipe_completes(0.1, 2.0));
        assert!(swipe_completes(-0.1, -2.0));
        assert!(!swipe_completes(0.8, -2.0));
        assert!(!swipe_completes(0.0, 5.0));
        assert_eq!(swipe_action(true, -0.7), Action::SpaceRight);
        assert_eq!(swipe_action(true, 0.7), Action::SpaceLeft);
        assert_eq!(swipe_action(false, -0.7), Action::MissionControl);
        assert_eq!(swipe_action(false, 0.7), Action::ShowDesktop);
    }

    #[test]
    fn normalized_coordinates_round_trip() {
        // Lo que hace Windows al recibir la coordenada normalizada.
        let back = |n: i32, origin: i32, size: i32| ((n as i64 * size as i64) >> 16) as i32 + origin;
        for vs in [
            VirtualScreen { x: 0, y: 0, w: 1920, h: 1080 },
            VirtualScreen { x: -2560, y: -300, w: 2560 + 3840, h: 2160 },
            VirtualScreen { x: 0, y: 0, w: 1366, h: 768 },
            VirtualScreen { x: -1280, y: 0, w: 1280 + 1920 + 1024, h: 1200 },
        ] {
            for x in (vs.x..vs.x + vs.w).step_by(7).chain([vs.x, vs.x + vs.w - 1]) {
                let (nx, _) = vs.normalize(x, vs.y);
                assert!((0..=65535).contains(&nx));
                assert_eq!(back(nx, vs.x, vs.w), x, "x={x} en {vs:?}");
            }
            for y in (vs.y..vs.y + vs.h).step_by(5).chain([vs.y, vs.y + vs.h - 1]) {
                let (_, ny) = vs.normalize(vs.x, y);
                assert_eq!(back(ny, vs.y, vs.h), y, "y={y} en {vs:?}");
            }
        }
        // Fuera del escritorio: se recorta al borde.
        let vs = VirtualScreen { x: -100, y: 0, w: 300, h: 100 };
        assert_eq!(vs.clamp(-500, 500), (-100, 99));
        assert_eq!(vs.clamp(900, -5), (199, 0));
        assert_eq!(vs.normalize(-500, 0).0, vs.normalize(-100, 0).0);
    }

    #[test]
    fn pen_units() {
        assert_eq!(pressure_units(0.0), 0);
        assert_eq!(pressure_units(0.5), 512);
        assert_eq!(pressure_units(1.0), 1024);
        assert_eq!(pressure_units(7.0), 1024);
        assert_eq!(tilt_degrees(-1.0), -90);
        assert_eq!(tilt_degrees(0.5), 45);
    }

    fn phases(steps: &[PenStep]) -> Vec<PenPhase> {
        steps.iter().filter_map(|s| if let PenStep::Frame(f) = s { Some(f.phase) } else { None }).collect()
    }

    #[test]
    fn pen_stroke_in_ink_mode() {
        let mut p = PenTracker::new(true);
        let mut all = Vec::new();
        all.extend(p.proximity(true, false));
        all.extend(p.motion(10, 20, 0, (0, 0), false));
        all.extend(p.button(MouseButton::Left, true, 10, 20, 300));
        all.extend(p.motion(15, 25, 600, (0, 0), false));
        all.extend(p.button(MouseButton::Left, false, 15, 25, 0));
        all.extend(p.motion(16, 26, 0, (0, 0), false));
        all.extend(p.proximity(false, false));
        use PenPhase::*;
        assert_eq!(phases(&all), [Hover, Down, Contact, Up, Hover, Leave]);
        assert_eq!(all.len(), 6, "en modo tinta no hay eventos de ratón");
        let frames: Vec<PenFrame> = all.iter().filter_map(|s| if let PenStep::Frame(f) = s { Some(*f) } else { None }).collect();
        assert_eq!(frames[0].pointer_flags(), POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE);
        assert_eq!(frames[1].pointer_flags(), POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_DOWN);
        assert_eq!(frames[2].pointer_flags(), POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_UPDATE);
        assert_eq!(frames[3].pointer_flags(), POINTER_FLAG_UP);
        assert_eq!(frames[5].pointer_flags(), POINTER_FLAG_UPDATE);
        assert_eq!([frames[0].pressure, frames[1].pressure, frames[2].pressure, frames[3].pressure], [0, 300, 600, 0]);
        assert_eq!((frames[2].x, frames[2].y), (15, 25));
        assert!(frames.iter().all(|f| f.pen_flags() == 0));
        assert_eq!(p.refresh(), None);
    }

    #[test]
    fn pen_leaves_while_touching() {
        let mut p = PenTracker::new(true);
        p.motion(1, 1, 0, (0, 0), false);
        p.button(MouseButton::Left, true, 1, 1, 100);
        assert_eq!(p.refresh().map(|f| f.phase), Some(PenPhase::Contact));
        // Se aleja sin soltar: hay que levantar.
        assert_eq!(phases(&p.proximity(false, false)), [PenPhase::Up]);
        // Tocar sin haber flotado antes: primero aparece, luego toca.
        assert_eq!(phases(&p.button(MouseButton::Left, true, 2, 2, 100)), [PenPhase::Hover, PenPhase::Down]);
    }

    #[test]
    fn eraser_flags() {
        let mut p = PenTracker::new(true);
        p.proximity(true, true);
        let hover = p.motion(5, 5, 0, (0, 0), true);
        let down = p.button(MouseButton::Left, true, 5, 5, 200);
        let (PenStep::Frame(h), PenStep::Frame(d)) = (hover[0], down[0]) else { panic!() };
        assert_eq!(h.pen_flags(), PEN_FLAG_INVERTED);
        assert_eq!(d.pen_flags(), PEN_FLAG_INVERTED | PEN_FLAG_ERASER);
    }

    #[test]
    fn side_button_while_hovering_is_a_mouse_click() {
        let mut p = PenTracker::new(true);
        p.motion(10, 10, 0, (0, 0), false);
        let down = p.button(MouseButton::Right, true, 10, 10, 0);
        assert_eq!(phases(&down), [PenPhase::Leave]);
        assert_eq!(down[1], PenStep::MouseButton { button: MouseButton::Right, down: true, x: 10, y: 10 });
        // Mientras siga pulsado, moverse es arrastrar con el ratón…
        assert_eq!(p.motion(30, 40, 0, (0, 0), false), [PenStep::MouseMove { x: 30, y: 40 }]);
        // …y la punta es el botón izquierdo del ratón.
        assert_eq!(p.button(MouseButton::Left, true, 30, 40, 500), [PenStep::MouseButton { button: MouseButton::Left, down: true, x: 30, y: 40 }]);
        assert_eq!(p.button(MouseButton::Left, false, 30, 40, 0), [PenStep::MouseButton { button: MouseButton::Left, down: false, x: 30, y: 40 }]);
        assert_eq!(p.button(MouseButton::Right, false, 30, 40, 0), [PenStep::MouseButton { button: MouseButton::Right, down: false, x: 30, y: 40 }]);
        // Al soltarlo todo, vuelve a ser un lápiz.
        assert_eq!(phases(&p.motion(31, 41, 0, (0, 0), false)), [PenPhase::Hover]);
    }

    #[test]
    fn side_button_during_stroke_is_barrel() {
        let mut p = PenTracker::new(true);
        p.motion(1, 1, 0, (0, 0), false);
        p.button(MouseButton::Left, true, 1, 1, 400);
        let on = p.button(MouseButton::Right, true, 1, 1, 0);
        let PenStep::Frame(f) = on[0] else { panic!() };
        assert_eq!((f.phase, f.pen_flags(), f.pressure), (PenPhase::Contact, PEN_FLAG_BARREL, 400));
        let off = p.button(MouseButton::Right, false, 1, 1, 0);
        let PenStep::Frame(f) = off[0] else { panic!() };
        assert_eq!(f.pen_flags(), 0);
        // El botón central a mitad de trazo se ignora.
        assert!(p.button(MouseButton::Middle, true, 1, 1, 0).is_empty());
        assert!(p.button(MouseButton::Middle, false, 1, 1, 0).is_empty());
    }

    #[test]
    fn releasing_everything_when_pen_leaves() {
        let mut p = PenTracker::new(true);
        p.motion(3, 3, 0, (0, 0), false);
        p.button(MouseButton::Right, true, 3, 3, 0);
        p.button(MouseButton::Left, true, 3, 3, 100);
        let steps = p.proximity(false, false);
        assert_eq!(
            steps,
            [PenStep::MouseButton { button: MouseButton::Left, down: false, x: 3, y: 3 }, PenStep::MouseButton { button: MouseButton::Right, down: false, x: 3, y: 3 }]
        );
        assert!(p.proximity(false, false).is_empty());
    }

    #[test]
    fn without_ink_everything_is_mouse() {
        let mut p = PenTracker::new(false);
        let mut all = Vec::new();
        all.extend(p.proximity(true, false));
        all.extend(p.motion(10, 20, 0, (0, 0), false));
        all.extend(p.button(MouseButton::Left, true, 10, 20, 300));
        all.extend(p.motion(15, 25, 600, (0, 0), false));
        all.extend(p.button(MouseButton::Left, false, 15, 25, 0));
        all.extend(p.proximity(false, false));
        assert_eq!(
            all,
            [
                PenStep::MouseMove { x: 10, y: 20 },
                PenStep::MouseButton { button: MouseButton::Left, down: true, x: 10, y: 20 },
                PenStep::MouseMove { x: 15, y: 25 },
                PenStep::MouseButton { button: MouseButton::Left, down: false, x: 15, y: 25 },
            ]
        );
    }
}
