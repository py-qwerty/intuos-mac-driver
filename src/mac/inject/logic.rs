//! Lógica pura de la inyección: decisiones y conversiones que no necesitan
//! hablar con macOS. Está separada para poder probarla con `cargo test`.

use crate::geometry::Rect;
use crate::output::{Action, Keys, Momentum, MouseButton, Phase};

// ---------- Tipos de evento (`CGEventType`) ----------
pub const LEFT_DOWN: u32 = 1;
pub const LEFT_UP: u32 = 2;
pub const RIGHT_DOWN: u32 = 3;
pub const RIGHT_UP: u32 = 4;
pub const MOUSE_MOVED: u32 = 5;
pub const LEFT_DRAGGED: u32 = 6;
pub const RIGHT_DRAGGED: u32 = 7;
pub const TABLET_PROXIMITY: u32 = 24;
pub const OTHER_DOWN: u32 = 25;
pub const OTHER_UP: u32 = 26;
pub const OTHER_DRAGGED: u32 = 27;
/// `NSEventTypeGesture` / `kCGSEventGesture` (no documentado).
pub const GESTURE: u32 = 29;
/// `kCGSEventDockControl` (no documentado): gestos que atiende el Dock.
pub const DOCK_CONTROL: u32 = 30;

// ---------- Modificadores (`CGEventFlags`) ----------
pub const FLAG_SHIFT: u64 = 0x0002_0000;
pub const FLAG_CTRL: u64 = 0x0004_0000;
pub const FLAG_ALT: u64 = 0x0008_0000;
pub const FLAG_CMD: u64 = 0x0010_0000;
/// Las flechas de un teclado real llevan además estos dos bits
/// ("teclado numérico" y "Fn"); los atajos del sistema los esperan.
pub const FLAG_NUMPAD: u64 = 0x0020_0000;
pub const FLAG_FN: u64 = 0x0080_0000;

// ---------- Teclas virtuales (`kVK_…`, posición en un teclado ANSI) ----------
pub const VK_C: u16 = 8;
pub const VK_V: u16 = 9;
pub const VK_Z: u16 = 6;
pub const VK_EQUAL: u16 = 24;
pub const VK_MINUS: u16 = 27;
pub const VK_RIGHT_BRACKET: u16 = 30;
pub const VK_LEFT_BRACKET: u16 = 33;
pub const VK_LEFT: u16 = 123;
pub const VK_RIGHT: u16 = 124;
pub const VK_DOWN: u16 = 125;
pub const VK_UP: u16 = 126;

/// Fase de un gesto tal como viaja dentro del evento. Son los bits de
/// `IOHIDEventPhaseBits`, que coinciden con `CGScrollPhase`,
/// `CGSGesturePhase` y `NSEventPhase` (salvo `MayBegin`: 128 aquí, 32 en `NSEventPhase`).
pub fn phase_bits(p: Phase) -> i64 {
    match p {
        Phase::MayBegin => 128,
        Phase::Began => 1,
        Phase::Changed => 2,
        Phase::Ended => 4,
        Phase::Cancelled => 8,
    }
}

/// Fase de la inercia (`CGMomentumScrollPhase`).
pub fn momentum_bits(m: Momentum) -> i64 {
    match m {
        Momentum::None => 0,
        Momentum::Began => 1,
        Momentum::Continue => 2,
        Momentum::Ended => 3,
    }
}

/// Los dos campos de fase de un evento de scroll: (fase con dedos, fase de inercia).
/// Nunca van los dos a la vez: durante la inercia la fase "de dedos" es 0.
pub fn scroll_phases(phase: Option<Phase>, momentum: Momentum) -> (i64, i64) {
    if momentum != Momentum::None {
        (0, momentum_bits(momentum))
    } else {
        (phase.map(phase_bits).unwrap_or(0), 0)
    }
}

/// Tipo de evento y número de botón para pulsar o soltar `button`.
pub fn button_event(button: MouseButton, down: bool) -> (u32, u32) {
    let kind = match (button, down) {
        (MouseButton::Left, true) => LEFT_DOWN,
        (MouseButton::Left, false) => LEFT_UP,
        (MouseButton::Right, true) => RIGHT_DOWN,
        (MouseButton::Right, false) => RIGHT_UP,
        (_, true) => OTHER_DOWN,
        (_, false) => OTHER_UP,
    };
    (kind, button.number())
}

/// Tipo de evento de movimiento según los botones pulsados (máscara
/// `MouseButton::bit`): sin botones es `mouseMoved`; con alguno, el
/// "arrastre" del botón más importante. Devuelve (tipo, número de botón).
pub fn move_event(buttons: u8) -> (u32, u32) {
    if buttons & MouseButton::Left.bit() != 0 {
        (LEFT_DRAGGED, 0)
    } else if buttons & MouseButton::Right.bit() != 0 {
        (RIGHT_DRAGGED, 1)
    } else if buttons != 0 {
        (OTHER_DRAGGED, buttons.trailing_zeros())
    } else {
        (MOUSE_MOVED, 0)
    }
}

/// Botón al que pertenece un arrastre (para saber su contador de clics).
pub fn dragged_button(buttons: u8) -> Option<MouseButton> {
    [MouseButton::Left, MouseButton::Right, MouseButton::Middle, MouseButton::Back, MouseButton::Forward]
        .into_iter()
        .find(|b| buttons & b.bit() != 0)
}

/// Cuenta clics seguidos para que funcione el doble (y triple) clic.
///
/// macOS no cuenta por nosotros: cada evento de ratón lleva escrito su
/// "click state" (1 = clic, 2 = doble clic…) y las apps se fían de él. Dos
/// pulsaciones del mismo botón cuentan como seguidas si están cerca en el
/// tiempo (`max_secs`) y en el espacio (`max_dist` puntos).
#[derive(Clone, Debug)]
pub struct ClickCounter {
    pub max_secs: f64,
    pub max_dist: f64,
    last: Option<(MouseButton, f64, f64, f64)>,
    count: u8,
}

impl ClickCounter {
    pub fn new(max_secs: f64, max_dist: f64) -> Self {
        Self { max_secs, max_dist, last: None, count: 0 }
    }

    /// Se pulsa `button` en el instante `t` (segundos) en (`x`, `y`).
    /// Devuelve el contador que debe llevar el evento.
    pub fn down(&mut self, button: MouseButton, t: f64, x: f64, y: f64) -> u8 {
        let chained = matches!(self.last, Some((b, t0, x0, y0))
            if b == button && t - t0 <= self.max_secs && (x - x0).hypot(y - y0) <= self.max_dist);
        self.count = if chained { self.count.saturating_add(1) } else { 1 };
        self.last = Some((button, t, x, y));
        self.count
    }

    /// El núcleo ya ha contado (toques del táctil): se apunta tal cual.
    pub fn set(&mut self, button: MouseButton, t: f64, x: f64, y: f64, clicks: u8) -> u8 {
        self.count = clicks.max(1);
        self.last = Some((button, t, x, y));
        self.count
    }

    /// Contador para soltar o arrastrar `button` (el de su última pulsación).
    pub fn current(&self, button: MouseButton) -> u8 {
        match self.last {
            Some((b, ..)) if b == button => self.count,
            _ => 1,
        }
    }
}

/// Atajo de teclado de las acciones que son "pulsar unas teclas".
/// Las acciones de sistema (Mission Control…) no están aquí: se piden al Dock.
pub fn shortcut(action: Action) -> Option<Keys> {
    let cmd = |key| Keys { key, cmd: true, ..Default::default() };
    let ctrl = |key| Keys { key, ctrl: true, ..Default::default() };
    Some(match action {
        Action::Keys(k) => k,
        Action::Undo => cmd(VK_Z),
        Action::Redo => Keys { shift: true, ..cmd(VK_Z) },
        Action::Copy => cmd(VK_C),
        Action::Paste => cmd(VK_V),
        Action::Back => cmd(VK_LEFT_BRACKET),
        Action::Forward => cmd(VK_RIGHT_BRACKET),
        Action::ZoomIn => cmd(VK_EQUAL),
        Action::ZoomOut => cmd(VK_MINUS),
        Action::SpaceLeft => ctrl(VK_LEFT),
        Action::SpaceRight => ctrl(VK_RIGHT),
        _ => return None,
    })
}

/// Modificadores de un atajo como `CGEventFlags`.
pub fn key_flags(k: Keys) -> u64 {
    let mut f = 0;
    if k.cmd {
        f |= FLAG_CMD;
    }
    if k.shift {
        f |= FLAG_SHIFT;
    }
    if k.alt {
        f |= FLAG_ALT;
    }
    if k.ctrl {
        f |= FLAG_CTRL;
    }
    if (VK_LEFT..=VK_UP).contains(&k.key) {
        f |= FLAG_NUMPAD | FLAG_FN;
    }
    f
}

/// Lleva el punto al interior de la pantalla más cercana. (Recortar a la
/// "unión" de las pantallas dejaría colarse al puntero en los huecos cuando
/// las pantallas tienen tamaños distintos.)
pub fn clamp_to_displays(x: f64, y: f64, displays: &[Rect]) -> (f64, f64) {
    let mut best = (x, y);
    let mut best_d = f64::INFINITY;
    for r in displays {
        if r.w < 1.0 || r.h < 1.0 {
            continue;
        }
        // El último punto válido es el borde menos 1 (el borde ya es otra pantalla).
        let cx = x.clamp(r.x, r.x + r.w - 1.0);
        let cy = y.clamp(r.y, r.y + r.h - 1.0);
        let d = (cx - x).hypot(cy - y);
        if d < best_d {
            best_d = d;
            best = (cx, cy);
        }
    }
    best
}

/// Reparte un valor con decimales en enteros sin perder el resto: lo que no
/// cabe en un evento se guarda para el siguiente. Así un scroll muy lento
/// (0,25 px por evento) acaba moviendo 1 px cada cuatro eventos.
#[derive(Clone, Copy, Debug, Default)]
pub struct Carry(f64);

impl Carry {
    pub fn take(&mut self, v: f64) -> i64 {
        self.0 += v;
        let whole = self.0.trunc();
        self.0 -= whole;
        whole as i64
    }
    pub fn reset(&mut self) {
        self.0 = 0.0;
    }
}

/// Plan B del zoom: acumula el cambio de escala y devuelve cuántas veces hay
/// que pulsar ⌘+ (positivo) o ⌘− (negativo).
#[derive(Clone, Copy, Debug, Default)]
pub struct ZoomSteps(f64);

impl ZoomSteps {
    /// Cambio de escala acumulado que equivale a una pulsación.
    pub const STEP: f64 = 0.18;

    pub fn add(&mut self, delta: f64) -> i32 {
        self.0 += delta;
        let steps = (self.0 / Self::STEP).trunc();
        self.0 -= steps * Self::STEP;
        steps as i32
    }
    pub fn reset(&mut self) {
        self.0 = 0.0;
    }
}

/// Al levantar los dedos de un deslizamiento: ¿se completa (cambia de
/// escritorio, abre Mission Control) o vuelve atrás? Se completa si se ha
/// recorrido más de la mitad o si se soltó con un "latigazo" en ese sentido;
/// un latigazo en sentido contrario lo cancela.
pub fn swipe_completes(progress: f64, velocity: f64) -> bool {
    if progress == 0.0 {
        return false;
    }
    let along = velocity * progress.signum();
    along > 1.5 || (progress.abs() > 0.5 && along > -1.5)
}

/// Qué hace el plan B (atajos) al terminar un deslizamiento completado.
/// `progress` sigue a los dedos: positivo = derecha / abajo.
pub fn swipe_fallback(horizontal: bool, progress: f64) -> Action {
    match (horizontal, progress > 0.0) {
        // Dedos a la derecha: el contenido se va a la derecha y aparece el
        // escritorio de la izquierda (como en el trackpad).
        (true, true) => Action::SpaceLeft,
        (true, false) => Action::SpaceRight,
        (false, true) => Action::AppExpose,
        (false, false) => Action::MissionControl,
    }
}

/// "Origin offset" del Dock que equivale a un escritorio entero, según
/// cuántos escritorios hay (medido por Mac Mouse Fix: 2 con uno o dos
/// escritorios, 1,5 con tres, 1,33 con cuatro…).
pub fn offset_per_space(spaces: usize) -> f64 {
    if spaces <= 1 { 2.0 } else { 1.0 + 1.0 / (spaces as f64 - 1.0) }
}

/// El campo 135 del evento del Dock lleva el mismo desplazamiento que el 124
/// pero como los 32 bits de un `float` metidos en un entero.
pub fn float_bits(v: f64) -> i64 {
    (v as f32).to_bits() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_match_coregraphics() {
        assert_eq!(phase_bits(Phase::MayBegin), 128);
        assert_eq!(phase_bits(Phase::Began), 1);
        assert_eq!(phase_bits(Phase::Changed), 2);
        assert_eq!(phase_bits(Phase::Ended), 4);
        assert_eq!(phase_bits(Phase::Cancelled), 8);
        assert_eq!(momentum_bits(Momentum::Began), 1);
        assert_eq!(momentum_bits(Momentum::Continue), 2);
        assert_eq!(momentum_bits(Momentum::Ended), 3);
    }

    #[test]
    fn scroll_never_mixes_touch_and_momentum_phase() {
        assert_eq!(scroll_phases(Some(Phase::Began), Momentum::None), (1, 0));
        assert_eq!(scroll_phases(Some(Phase::MayBegin), Momentum::None), (128, 0));
        assert_eq!(scroll_phases(None, Momentum::Continue), (0, 2));
        assert_eq!(scroll_phases(Some(Phase::Changed), Momentum::Ended), (0, 3));
        assert_eq!(scroll_phases(None, Momentum::None), (0, 0));
    }

    #[test]
    fn button_and_move_event_types() {
        assert_eq!(button_event(MouseButton::Left, true), (LEFT_DOWN, 0));
        assert_eq!(button_event(MouseButton::Right, false), (RIGHT_UP, 1));
        assert_eq!(button_event(MouseButton::Middle, true), (OTHER_DOWN, 2));
        assert_eq!(button_event(MouseButton::Forward, false), (OTHER_UP, 4));
        assert_eq!(move_event(0), (MOUSE_MOVED, 0));
        assert_eq!(move_event(MouseButton::Left.bit() | MouseButton::Right.bit()), (LEFT_DRAGGED, 0));
        assert_eq!(move_event(MouseButton::Right.bit()), (RIGHT_DRAGGED, 1));
        assert_eq!(move_event(MouseButton::Back.bit()), (OTHER_DRAGGED, 3));
        assert_eq!(dragged_button(MouseButton::Middle.bit()), Some(MouseButton::Middle));
        assert_eq!(dragged_button(0), None);
    }

    #[test]
    fn double_click_needs_same_button_time_and_place() {
        let mut c = ClickCounter::new(0.5, 5.0);
        assert_eq!(c.down(MouseButton::Left, 0.0, 100.0, 100.0), 1);
        assert_eq!(c.current(MouseButton::Left), 1);
        assert_eq!(c.down(MouseButton::Left, 0.3, 102.0, 101.0), 2);
        assert_eq!(c.current(MouseButton::Left), 2);
        assert_eq!(c.down(MouseButton::Left, 0.6, 102.0, 101.0), 3);
        // Demasiado tarde: vuelve a 1.
        assert_eq!(c.down(MouseButton::Left, 2.0, 102.0, 101.0), 1);
        // Demasiado lejos.
        assert_eq!(c.down(MouseButton::Left, 2.1, 150.0, 101.0), 1);
        // Otro botón.
        assert_eq!(c.down(MouseButton::Right, 2.2, 150.0, 101.0), 1);
        assert_eq!(c.current(MouseButton::Left), 1);
        // El táctil ya trae la cuenta hecha.
        assert_eq!(c.set(MouseButton::Left, 3.0, 0.0, 0.0, 2), 2);
        assert_eq!(c.current(MouseButton::Left), 2);
        assert_eq!(c.set(MouseButton::Left, 3.0, 0.0, 0.0, 0), 1);
    }

    #[test]
    fn actions_to_keys() {
        assert_eq!(shortcut(Action::Undo), Some(Keys { key: 6, cmd: true, ..Default::default() }));
        assert_eq!(shortcut(Action::Redo), Some(Keys { key: 6, cmd: true, shift: true, ..Default::default() }));
        assert_eq!(shortcut(Action::Copy).unwrap().key, 8);
        assert_eq!(shortcut(Action::Paste).unwrap().key, 9);
        assert_eq!(shortcut(Action::Back).unwrap().key, 33);
        assert_eq!(shortcut(Action::Forward).unwrap().key, 30);
        assert_eq!(shortcut(Action::ZoomIn).unwrap().key, 24);
        assert_eq!(shortcut(Action::ZoomOut).unwrap().key, 27);
        let custom = Keys { key: 49, alt: true, ..Default::default() };
        assert_eq!(shortcut(Action::Keys(custom)), Some(custom));
        for a in [Action::Nothing, Action::MissionControl, Action::TogglePause, Action::Mouse(MouseButton::Left)] {
            assert_eq!(shortcut(a), None);
        }
        assert_eq!(key_flags(shortcut(Action::Redo).unwrap()), FLAG_CMD | FLAG_SHIFT);
        assert_eq!(key_flags(custom), FLAG_ALT);
        // Las flechas llevan además los bits de teclado numérico y Fn.
        assert_eq!(key_flags(shortcut(Action::SpaceLeft).unwrap()), FLAG_CTRL | FLAG_NUMPAD | FLAG_FN);
    }

    #[test]
    fn clamps_to_nearest_display() {
        let d = [Rect::new(0.0, 0.0, 1000.0, 800.0), Rect::new(1000.0, 200.0, 500.0, 400.0)];
        assert_eq!(clamp_to_displays(500.0, 400.0, &d), (500.0, 400.0));
        assert_eq!(clamp_to_displays(-20.0, 900.0, &d), (0.0, 799.0));
        // Dentro de la segunda pantalla.
        assert_eq!(clamp_to_displays(1200.0, 300.0, &d), (1200.0, 300.0));
        // En el hueco encima de la segunda (dentro de la unión): va a la más cercana.
        assert_eq!(clamp_to_displays(1200.0, 150.0, &d), (1200.0, 200.0));
        assert_eq!(clamp_to_displays(2000.0, 300.0, &d), (1499.0, 300.0));
        // Sin pantallas conocidas no se toca.
        assert_eq!(clamp_to_displays(5.0, 6.0, &[]), (5.0, 6.0));
    }

    #[test]
    fn carry_keeps_fractions() {
        let mut c = Carry::default();
        let total: i64 = (0..12).map(|_| c.take(0.25)).sum();
        assert_eq!(total, 3);
        let mut c = Carry::default();
        assert_eq!(c.take(-2.6), -2);
        assert_eq!(c.take(-0.5), -1);
        c.reset();
        assert_eq!(c.take(0.9), 0);
    }

    #[test]
    fn zoom_steps_accumulate() {
        let mut z = ZoomSteps::default();
        assert_eq!(z.add(0.1), 0);
        assert_eq!(z.add(0.1), 1);
        assert_eq!(z.add(-0.4), -2);
        z.reset();
        assert_eq!(z.add(0.17), 0);
    }

    #[test]
    fn swipe_decision() {
        assert!(swipe_completes(0.6, 0.0));
        assert!(swipe_completes(-0.6, 0.0));
        assert!(!swipe_completes(0.3, 0.0));
        // Latigazo corto en el sentido del gesto: completa.
        assert!(swipe_completes(0.1, 2.0));
        assert!(swipe_completes(-0.1, -2.0));
        // Latigazo de vuelta: cancela aunque se haya pasado de la mitad.
        assert!(!swipe_completes(0.8, -2.0));
        assert!(!swipe_completes(0.0, 5.0));
        assert_eq!(swipe_fallback(true, -0.7), Action::SpaceRight);
        assert_eq!(swipe_fallback(true, 0.7), Action::SpaceLeft);
        assert_eq!(swipe_fallback(false, -0.7), Action::MissionControl);
        assert_eq!(swipe_fallback(false, 0.7), Action::AppExpose);
    }

    #[test]
    fn dock_swipe_encoding() {
        assert_eq!(offset_per_space(1), 2.0);
        assert_eq!(offset_per_space(2), 2.0);
        assert_eq!(offset_per_space(3), 1.5);
        assert_eq!(float_bits(1.0), 0x3F80_0000);
        assert_eq!(float_bits(-1.0), 0xBF80_0000);
        assert_eq!(float_bits(0.0), 0);
    }
}
