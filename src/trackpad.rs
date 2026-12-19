//! El táctil como el trackpad de un Mac.
//!
//! | Dedos | Gesto | Resultado |
//! |---|---|---|
//! | 1 | mover | puntero (relativo, con aceleración) |
//! | 1 | toque | clic (dos toques seguidos = doble clic) |
//! | 1 | toque y enseguida apoyar y mover | arrastrar |
//! | 2 | mover | scroll suave con fases y, al soltar, inercia |
//! | 2 | pellizcar / girar | zoom (magnify) / rotación |
//! | 2 | toque | clic derecho |
//! | 3 | deslizar | escritorios, Mission Control, App Exposé (o arrastrar) |
//! | 4 | deslizar / toque | acciones configurables |
//!
//! Cómo funciona: cada vez que llega un paquete se mira cuántos dedos hay
//! (sin contar palmas ni dedos que descansan quietos) y cuánto se ha movido su
//! centro, su separación y su ángulo. Mientras el movimiento es pequeño el
//! gesto está "sin decidir"; al pasar un umbral se fija (scroll, zoom…) y se
//! mantiene hasta levantar los dedos, igual que en el trackpad de Apple.
//!
//! Las distancias se miden en "anchos de tableta" (1.0 = todo el ancho), con
//! la Y corregida porque la superficie es 1,6 veces más ancha que alta.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::config::{PalmFilter, PalmSide, ThreeFinger, TouchConfig};
use crate::output::{Action, Momentum, MouseButton, Out, Phase};
use crate::protocol::{Contact, Contacts, TOUCH_ASPECT};

/// Un toque dura menos que esto (s).
const TAP_MAX_SECS: f64 = 0.3;
/// En un toque, cada dedo se mueve menos que esto (anchos de tableta).
const TAP_MAX_MOVE: f32 = 0.02;
/// Dos toques separados por menos de esto = doble clic; apoyar y mover
/// dentro de este tiempo tras un toque = arrastrar.
const DOUBLE_TAP_SECS: f64 = 0.35;
/// Un dedo empieza a mover el puntero tras recorrer esto (evita saltos al
/// apoyar y da tiempo a que aparezca el segundo dedo de un scroll).
const POINTER_SLOP: f32 = 0.004;
/// Umbrales para decidir el gesto de dos dedos.
const SCROLL_SLOP: f32 = 0.01;
/// |ln(separación/separación inicial)| para decidir que es pellizcar.
const PINCH_SLOP: f32 = 0.12;
/// Grados para decidir que es girar.
const ROTATE_SLOP: f32 = 15.0;
/// Recorrido para decidir el deslizar de 3 dedos.
const SWIPE3_SLOP: f32 = 0.015;
/// Recorrido para disparar un gesto de 4 dedos.
const SWIPE4_STEP: f32 = 0.08;
/// Recorrido (anchos) que equivale a un escritorio entero (progreso 1.0).
const DOCK_SPAN_X: f32 = 0.4;
const DOCK_SPAN_Y: f32 = 0.25;
/// Puntos de scroll por ancho de tableta (con `scroll_speed` = 1).
const SCROLL_GAIN: f64 = 1100.0;
/// Un dedo quieto más de esto mientras otros se mueven "descansa" y no cuenta.
const REST_SECS: f64 = 0.6;
const REST_MOVE: f32 = 0.01;
/// Si se pierde un dedo un instante (pasa con esta tableta), se espera esto
/// antes de dar por terminado el gesto.
const LOST_FINGER_SECS: f64 = 0.06;
/// Ventana para estimar la velocidad al soltar (s).
const VELOCITY_WINDOW: f64 = 0.08;
/// Velocidad mínima (puntos/s) para que haya inercia, y a la que se para.
const MOMENTUM_MIN: f64 = 120.0;
const MOMENTUM_STOP: f64 = 12.0;
/// Un contacto a menos de esto de una palma es parte de la mano.
const NEAR_PALM: f32 = 0.18;

/// Punto en anchos de tableta.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct P {
    x: f32,
    y: f32,
}

impl P {
    fn of(c: &Contact) -> P {
        P { x: c.x, y: c.y / TOUCH_ASPECT }
    }
    fn len(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    fn sub(self, o: P) -> P {
        P { x: self.x - o.x, y: self.y - o.y }
    }
    fn add(self, o: P) -> P {
        P { x: self.x + o.x, y: self.y + o.y }
    }
    fn scale(self, k: f32) -> P {
        P { x: self.x * k, y: self.y * k }
    }
}

/// Historia de un dedo desde que se apoya.
#[derive(Clone, Copy, Debug)]
struct Track {
    t0: f64,
    start: P,
    /// Recorrido total.
    path: f32,
    /// Se ha alejado del punto de partida más de lo que permite un toque.
    moved: bool,
    /// Ha estado cerca de una palma: es la mano apoyada.
    near_palm: bool,
}

/// Qué está haciendo ahora el táctil.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// Aún sin decidir (movimiento pequeño).
    Undecided,
    Pointer,
    /// Arrastrar con un dedo (toque + apoyar y mover).
    TapDrag,
    Scroll,
    /// Pellizcar y/o girar.
    Zoom,
    Dock { horizontal: bool },
    ThreeDrag,
    /// Gesto de 4 dedos ya disparado.
    FourDone,
    /// No hacer nada hasta levantar todos los dedos.
    Blocked,
}

#[derive(Clone, Debug)]
struct Session {
    /// Dedos del gesto actual.
    count: usize,
    mode: Mode,
    /// Desde cuándo hay menos dedos que `count`.
    fewer_since: Option<f64>,
    /// Acumulado mientras está sin decidir.
    moved: P,
    spread0: f32,
    angle0: f32,
    /// Progreso del deslizar de 3 dedos.
    progress: f32,
    /// Movimientos recientes (t, dx, dy) en puntos de scroll o en progreso, para la velocidad final.
    history: VecDeque<(f64, f64, f64)>,
    /// Algún dedo se ha movido o algo impide que sea un toque.
    tap_broken: bool,
    /// Dedos distintos que han hecho "toque" (apoyar y levantar rápido sin mover).
    tap_slots: BTreeSet<u8>,
}

impl Session {
    fn new() -> Self {
        Session {
            count: 0,
            mode: Mode::Undecided,
            fewer_since: None,
            moved: P::default(),
            spread0: 0.0,
            angle0: 0.0,
            progress: 0.0,
            history: VecDeque::new(),
            tap_broken: false,
            tap_slots: BTreeSet::new(),
        }
    }
}

/// Inercia del scroll en curso (puntos/s).
#[derive(Clone, Copy, Debug)]
struct Inertia {
    vx: f64,
    vy: f64,
    t: f64,
    started: bool,
}

pub struct Trackpad {
    cfg: TouchConfig,
    tracks: BTreeMap<u8, Track>,
    prev: BTreeMap<u8, P>,
    palms: BTreeSet<u8>,
    big_streak: BTreeMap<u8, u8>,
    s: Session,
    inertia: Option<Inertia>,
    /// Último toque de un dedo: (instante en que se levantó, nº de clics).
    last_tap: Option<(f64, u8)>,
    /// Último instante en que el puntero se movió (para la aceleración).
    last_move_t: f64,
    /// Dedos (sin palmas ni dedos en reposo) del último paquete.
    pub fingers: usize,
    /// Palmas apoyadas ahora.
    pub palm_count: usize,
}

impl Trackpad {
    pub fn new(cfg: &TouchConfig) -> Self {
        Self {
            cfg: cfg.clone(),
            tracks: BTreeMap::new(),
            prev: BTreeMap::new(),
            palms: BTreeSet::new(),
            big_streak: BTreeMap::new(),
            s: Session::new(),
            inertia: None,
            last_tap: None,
            last_move_t: f64::NEG_INFINITY,
            fingers: 0,
            palm_count: 0,
        }
    }

    pub fn configure(&mut self, cfg: &TouchConfig) {
        self.cfg = cfg.clone();
    }

    /// Nombre del gesto en curso (para mostrarlo en los ajustes).
    pub fn mode_name(&self) -> &'static str {
        if self.tracks.is_empty() {
            return "—";
        }
        match self.s.mode {
            Mode::Undecided => "…",
            Mode::Pointer => "mover el puntero",
            Mode::TapDrag => "arrastrar",
            Mode::Scroll => "scroll",
            Mode::Zoom => "zoom / girar",
            Mode::Dock { .. } => "deslizar con 3 dedos",
            Mode::ThreeDrag => "arrastrar con 3 dedos",
            Mode::FourDone => "gesto de 4 dedos",
            Mode::Blocked => "ignorado",
        }
    }

    /// Un paquete táctil: `contacts` son todos los contactos apoyados ahora.
    /// Con `ignore` (el lápiz tiene prioridad) no se genera nada.
    pub fn frame(&mut self, contacts: &Contacts, t: f64, ignore: bool, out: &mut Vec<Out>) {
        let fingers = self.reject_palms(contacts);
        let now: BTreeMap<u8, P> = fingers.iter().map(|(k, c)| (*k, P::of(c))).collect();
        // Apoyar un dedo nuevo para la inercia, como en el trackpad.
        if now.keys().any(|k| !self.tracks.contains_key(k)) {
            self.stop_inertia(out);
        }
        self.update_tracks(&now, contacts, t);

        // Dedos que cuentan: los que no descansan quietos.
        let active: Vec<u8> = now.keys().copied().filter(|k| !self.is_resting(*k, t)).collect();
        self.fingers = active.len();

        if ignore {
            if !now.is_empty() || self.s.mode != Mode::Undecided {
                self.end_gesture(t, true, out);
                self.s.mode = Mode::Blocked;
                self.s.tap_broken = true;
                self.s.tap_slots.clear();
            }
            if now.is_empty() {
                self.s = Session::new();
            }
            self.prev = now;
            return;
        }

        if active.is_empty() {
            if self.s.count > 0 {
                self.finish(t, out);
            }
            self.prev = now;
            return;
        }

        // ¿Cambia el número de dedos?
        let n = active.len();
        if n != self.s.count {
            let fewer = n < self.s.count;
            let wait = fewer && self.s.mode != Mode::Undecided && self.s.mode != Mode::Blocked;
            let since = *self.s.fewer_since.get_or_insert(t);
            if !(wait && t - since < LOST_FINGER_SECS) {
                self.change_count(n, t, out);
            }
        } else {
            self.s.fewer_since = None;
        }

        // Movimiento de este paquete: solo dedos que estaban ya en el anterior.
        let common: Vec<u8> = active.iter().copied().filter(|k| self.prev.contains_key(k)).collect();
        if !common.is_empty() && self.s.fewer_since.is_none() {
            let m = Motion::new(&common, &self.prev, &now);
            self.step(&m, common.len(), t, out);
        }
        self.prev = now;
    }

    /// Avanza el tiempo (inercia del scroll).
    pub fn tick(&mut self, t: f64, out: &mut Vec<Out>) {
        let Some(mut i) = self.inertia else { return };
        let dt = (t - i.t).clamp(0.0, 0.1);
        if dt <= 0.0 {
            return;
        }
        let k = (self.cfg.friction.clamp(0.5, 0.995) as f64).powf(dt * 60.0);
        i.vx *= k;
        i.vy *= k;
        i.t = t;
        if i.vx.hypot(i.vy) < MOMENTUM_STOP {
            out.push(Out::Scroll { dx: 0.0, dy: 0.0, phase: None, momentum: Momentum::Ended });
            self.inertia = None;
            return;
        }
        let momentum = if i.started { Momentum::Continue } else { Momentum::Began };
        i.started = true;
        out.push(Out::Scroll { dx: i.vx * dt, dy: i.vy * dt, phase: None, momentum });
        self.inertia = Some(i);
    }

    /// Termina en seco lo que esté en curso (el lápiz toma el control).
    pub fn cancel(&mut self, t: f64, out: &mut Vec<Out>) {
        self.stop_inertia(out);
        self.end_gesture(t, true, out);
        self.s.tap_broken = true;
        self.s.tap_slots.clear();
        if !self.tracks.is_empty() {
            self.s.mode = Mode::Blocked;
        }
    }

    // ------------------------------------------------------------------

    fn stop_inertia(&mut self, out: &mut Vec<Out>) {
        if self.inertia.take().is_some_and(|i| i.started) {
            out.push(Out::Scroll { dx: 0.0, dy: 0.0, phase: None, momentum: Momentum::Ended });
        }
    }

    fn is_resting(&self, k: u8, t: f64) -> bool {
        let Some(tr) = self.tracks.get(&k) else { return false };
        let others_move = self.tracks.iter().any(|(o, tr2)| *o != k && tr2.path > REST_MOVE);
        others_move && t - tr.t0 > REST_SECS && tr.path < REST_MOVE
    }

    fn update_tracks(&mut self, now: &BTreeMap<u8, P>, all: &Contacts, t: f64) {
        let lifted: Vec<u8> = self.tracks.keys().filter(|k| !now.contains_key(k)).copied().collect();
        for k in lifted {
            let tr = self.tracks.remove(&k).unwrap();
            if self.palms.contains(&k) || tr.moved || t - tr.t0 > TAP_MAX_SECS {
                // Ha pasado a ser palma, se ha movido o ha durado mucho.
                if !tr.near_palm {
                    self.s.tap_broken = true;
                }
            } else if !tr.near_palm {
                self.s.tap_slots.insert(k);
            }
        }
        for (k, p) in now {
            match self.tracks.get_mut(k) {
                None => {
                    self.tracks.insert(*k, Track { t0: t, start: *p, path: 0.0, moved: false, near_palm: false });
                }
                Some(tr) => {
                    if let Some(q) = self.prev.get(k) {
                        tr.path += p.sub(*q).len();
                    }
                    if p.sub(tr.start).len() > TAP_MAX_MOVE {
                        tr.moved = true;
                    }
                }
            }
        }
        let palms: Vec<P> = self.palms.iter().filter_map(|k| all.get(k)).map(P::of).collect();
        for (k, p) in now {
            if palms.iter().any(|q| p.sub(*q).len() < NEAR_PALM) {
                if let Some(tr) = self.tracks.get_mut(k) {
                    tr.near_palm = true;
                }
            }
        }
    }

    /// Cambia el número de dedos del gesto.
    fn change_count(&mut self, n: usize, t: f64, out: &mut Vec<Out>) {
        let old = self.s.count;
        self.s.fewer_since = None;
        if old == 0 {
            self.s.count = n;
            return;
        }
        match self.s.mode {
            // Aún sin decidir o moviendo el puntero: se puede pasar a un gesto de más dedos.
            Mode::Undecided | Mode::Pointer if n > old => {
                self.s.mode = Mode::Undecided;
                self.s.moved = P::default();
                self.s.spread0 = 0.0;
            }
            Mode::Undecided => {}
            Mode::Blocked => {}
            _ => {
                // Se quita o se añade un dedo a un gesto en curso: termina y no
                // se hace nada más hasta levantar todos (como en el trackpad).
                self.end_gesture(t, false, out);
                self.s.mode = Mode::Blocked;
            }
        }
        self.s.count = n;
    }

    /// Mueve el gesto actual con el movimiento de este paquete.
    fn step(&mut self, m: &Motion, n: usize, t: f64, out: &mut Vec<Out>) {
        let count = self.s.count;
        if n != count {
            return; // algún dedo nuevo aún no tiene paquete anterior
        }
        match (count, self.s.mode) {
            (_, Mode::Blocked | Mode::FourDone) => {}
            (1, Mode::Undecided) => {
                self.s.moved = self.s.moved.add(m.d);
                if self.s.moved.len() > POINTER_SLOP {
                    let drag = self.cfg.tap_to_click && self.last_tap.is_some_and(|(lt, _)| t - lt < DOUBLE_TAP_SECS);
                    if drag {
                        self.last_tap = None;
                        out.push(Out::Button { button: MouseButton::Left, down: true, clicks: 1 });
                        self.s.mode = Mode::TapDrag;
                    } else {
                        self.s.mode = Mode::Pointer;
                    }
                    let moved = self.s.moved;
                    self.pointer(moved, t, out);
                }
            }
            (1, Mode::Pointer) => self.pointer(m.d, t, out),
            (1, Mode::TapDrag) => self.pointer(m.d, t, out),
            (2, Mode::Undecided) => {
                self.s.moved = self.s.moved.add(m.d);
                if self.s.spread0 <= 0.0 {
                    self.s.spread0 = m.spread0;
                    self.s.angle0 = m.angle0;
                }
                let pinch = (m.spread1.max(1e-4) / self.s.spread0.max(1e-4)).ln().abs();
                let turn = angle_diff(m.angle1, self.s.angle0).abs().to_degrees();
                let can_pinch = self.cfg.pinch_zoom && self.s.spread0 > 0.03;
                let can_turn = self.cfg.rotate && self.s.spread0 > 0.03;
                if (can_pinch && pinch > PINCH_SLOP) || (can_turn && turn > ROTATE_SLOP) {
                    self.s.mode = Mode::Zoom;
                    if self.cfg.pinch_zoom {
                        out.push(Out::Magnify { delta: 0.0, phase: Phase::Began });
                    }
                    if self.cfg.rotate {
                        out.push(Out::Rotate { degrees: 0.0, phase: Phase::Began });
                    }
                } else if self.s.moved.len() > SCROLL_SLOP {
                    self.s.mode = Mode::Scroll;
                    let moved = self.s.moved;
                    self.scroll(moved, t, Phase::Began, out);
                }
            }
            (2, Mode::Scroll) => self.scroll(m.d, t, Phase::Changed, out),
            (2, Mode::Zoom) => {
                if self.cfg.pinch_zoom && m.spread0 > 1e-3 {
                    let delta = (m.spread1 / m.spread0 - 1.0) as f64;
                    if delta.abs() > 1e-4 {
                        out.push(Out::Magnify { delta, phase: Phase::Changed });
                    }
                }
                if self.cfg.rotate {
                    // Ángulo con la Y hacia abajo: crece en sentido horario.
                    // macOS usa positivo = antihorario.
                    let deg = -(angle_diff(m.angle1, m.angle0).to_degrees()) as f64;
                    if deg.abs() > 0.05 {
                        out.push(Out::Rotate { degrees: deg, phase: Phase::Changed });
                    }
                }
            }
            (3, Mode::Undecided) => {
                self.s.moved = self.s.moved.add(m.d);
                let mv = self.s.moved;
                match self.cfg.three_finger {
                    ThreeFinger::Spaces if mv.len() > SWIPE3_SLOP => {
                        let horizontal = mv.x.abs() >= mv.y.abs();
                        self.s.mode = Mode::Dock { horizontal };
                        self.s.progress = 0.0;
                        self.dock(mv, t, Phase::Began, out);
                    }
                    ThreeFinger::Drag if mv.len() > POINTER_SLOP => {
                        out.push(Out::Button { button: MouseButton::Left, down: true, clicks: 1 });
                        self.s.mode = Mode::ThreeDrag;
                        self.pointer(mv, t, out);
                    }
                    _ => {}
                }
            }
            (3, Mode::Dock { .. }) => self.dock(m.d, t, Phase::Changed, out),
            (3, Mode::ThreeDrag) => self.pointer(m.d, t, out),
            (4, Mode::Undecided) => {
                self.s.moved = self.s.moved.add(m.d);
                let mv = self.s.moved;
                if mv.len() > SWIPE4_STEP {
                    let action = if mv.x.abs() >= mv.y.abs() {
                        if mv.x < 0.0 { self.cfg.four_left } else { self.cfg.four_right }
                    } else if mv.y < 0.0 {
                        self.cfg.four_up
                    } else {
                        self.cfg.four_down
                    };
                    fire(action, out);
                    self.s.mode = Mode::FourDone;
                }
            }
            _ => {}
        }
        if self.s.moved.len() > TAP_MAX_MOVE || !matches!(self.s.mode, Mode::Undecided) {
            self.s.tap_broken = true;
        }
    }

    /// Mover el puntero (relativo, con aceleración).
    fn pointer(&mut self, d: P, t: f64, out: &mut Vec<Out>) {
        let dt = (t - self.last_move_t).clamp(1.0 / 250.0, 0.05);
        self.last_move_t = t;
        let v = d.len() as f64 / dt; // anchos de tableta por segundo
        // Curva de aceleración: lento = preciso; rápido = cruza la pantalla.
        let gain = self.cfg.speed as f64 * (1.0 + self.cfg.acceleration.max(0.0) as f64 * (v / 0.35).min(4.0));
        let buttons = match self.s.mode {
            Mode::TapDrag | Mode::ThreeDrag => MouseButton::Left.bit(),
            _ => 0,
        };
        out.push(Out::MoveRel { dx: d.x as f64 * gain, dy: d.y as f64 * gain, buttons });
    }

    fn scroll(&mut self, d: P, t: f64, phase: Phase, out: &mut Vec<Out>) {
        let sign = if self.cfg.natural_scroll { 1.0 } else { -1.0 };
        let dt = (t - self.last_move_t).clamp(1.0 / 250.0, 0.05);
        self.last_move_t = t;
        let v = d.len() as f64 / dt;
        // Un poco de aceleración también en el scroll.
        let gain = SCROLL_GAIN * self.cfg.scroll_speed.max(0.05) as f64 * (1.0 + 0.5 * (v / 0.5).min(3.0));
        let (dx, dy) = (d.x as f64 * gain * sign, d.y as f64 * gain * sign);
        self.s.history.push_back((t, dx, dy));
        trim(&mut self.s.history, t);
        out.push(Out::Scroll { dx, dy, phase: Some(phase), momentum: Momentum::None });
    }

    fn dock(&mut self, d: P, t: f64, phase: Phase, out: &mut Vec<Out>) {
        let Mode::Dock { horizontal } = self.s.mode else { return };
        let step = if horizontal { d.x / DOCK_SPAN_X } else { d.y / DOCK_SPAN_Y };
        self.s.progress += step;
        self.s.history.push_back((t, step as f64, 0.0));
        trim(&mut self.s.history, t);
        out.push(Out::DockSwipe { horizontal, progress: self.s.progress as f64, velocity: 0.0, phase });
    }

    /// Termina el gesto continuo en curso (scroll, zoom, deslizar, arrastre).
    fn end_gesture(&mut self, t: f64, cancelled: bool, out: &mut Vec<Out>) {
        let phase = if cancelled { Phase::Cancelled } else { Phase::Ended };
        match self.s.mode {
            Mode::Scroll => {
                out.push(Out::Scroll { dx: 0.0, dy: 0.0, phase: Some(phase), momentum: Momentum::None });
                if !cancelled && self.cfg.momentum {
                    let (vx, vy) = velocity(&self.s.history, t);
                    if vx.hypot(vy) > MOMENTUM_MIN {
                        self.inertia = Some(Inertia { vx, vy, t, started: false });
                    }
                }
            }
            Mode::Zoom => {
                if self.cfg.pinch_zoom {
                    out.push(Out::Magnify { delta: 0.0, phase });
                }
                if self.cfg.rotate {
                    out.push(Out::Rotate { degrees: 0.0, phase });
                }
            }
            Mode::Dock { horizontal } => {
                let (v, _) = velocity(&self.s.history, t);
                out.push(Out::DockSwipe { horizontal, progress: self.s.progress as f64, velocity: v, phase });
            }
            Mode::TapDrag | Mode::ThreeDrag => {
                out.push(Out::Button { button: MouseButton::Left, down: false, clicks: 1 });
            }
            _ => {}
        }
        self.s.history.clear();
        if !matches!(self.s.mode, Mode::Blocked) {
            self.s.mode = Mode::Undecided;
        }
    }

    /// Se han levantado todos los dedos: terminar el gesto o reconocer un toque.
    fn finish(&mut self, t: f64, out: &mut Vec<Out>) {
        let mode = self.s.mode;
        self.end_gesture(t, false, out);
        let taps = self.s.tap_slots.len();
        if mode == Mode::Undecided && !self.s.tap_broken && taps > 0 {
            match taps {
                1 if self.cfg.tap_to_click => {
                    // Doble clic si el toque anterior fue hace poco.
                    let clicks = match self.last_tap {
                        Some((lt, c)) if t - lt < DOUBLE_TAP_SECS => c.saturating_add(1).min(3),
                        _ => 1,
                    };
                    out.push(Out::Button { button: MouseButton::Left, down: true, clicks });
                    out.push(Out::Button { button: MouseButton::Left, down: false, clicks });
                    self.last_tap = Some((t, clicks));
                }
                2 if self.cfg.two_finger_tap_right_click => {
                    out.push(Out::Button { button: MouseButton::Right, down: true, clicks: 1 });
                    out.push(Out::Button { button: MouseButton::Right, down: false, clicks: 1 });
                }
                4 => fire(self.cfg.four_tap, out),
                _ => {}
            }
        }
        self.s = Session::new();
    }

    /// Quita las palmas. Un contacto es palma si al apoyarse cae en la franja
    /// del borde donde descansa la mano, o si mide "grande" en 2 paquetes
    /// seguidos (un dedo a veces da un 6×5 suelto; la palma, 7×9 sostenido).
    /// La decisión se mantiene hasta que ese contacto se levanta.
    fn reject_palms(&mut self, all: &Contacts) -> Contacts {
        self.palms.retain(|k| all.contains_key(k));
        self.big_streak.retain(|k, _| all.contains_key(k));
        let mut fingers = Contacts::new();
        for (k, c) in all {
            let new = !self.prev.contains_key(k) && !self.tracks.contains_key(k) && !self.palms.contains(k);
            let streak = self.big_streak.entry(*k).or_insert(0);
            *streak = if is_big(&self.cfg.palm, c) { streak.saturating_add(1) } else { 0 };
            if (new && in_rest_zone(&self.cfg.palm, c)) || *streak >= 2 {
                self.palms.insert(*k);
            }
            if !self.palms.contains(k) {
                fingers.insert(*k, *c);
            }
        }
        self.palm_count = self.palms.len();
        fingers
    }
}

/// Dispara una acción de golpe (pulsar y soltar).
fn fire(action: Action, out: &mut Vec<Out>) {
    if action != Action::Nothing {
        out.push(Out::Action { action, down: true });
        out.push(Out::Action { action, down: false });
    }
}

fn is_big(f: &PalmFilter, c: &Contact) -> bool {
    c.w as u16 + c.h as u16 >= f.size as u16 || c.w >= 7 || c.h >= 8
}

fn in_rest_zone(f: &PalmFilter, c: &Contact) -> bool {
    let m = f.margin;
    match f.side {
        PalmSide::Off => false,
        PalmSide::Right => c.y > 1.0 - m || c.x > 1.0 - m,
        PalmSide::Left => c.y > 1.0 - m || c.x < m,
    }
}

/// Diferencia de ángulos en (-π, π].
fn angle_diff(a: f32, b: f32) -> f32 {
    let mut d = a - b;
    while d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    }
    while d <= -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    d
}

fn trim(h: &mut VecDeque<(f64, f64, f64)>, t: f64) {
    while h.front().is_some_and(|(t0, _, _)| t - t0 > VELOCITY_WINDOW * 2.0) {
        h.pop_front();
    }
}

/// Velocidad media de los últimos movimientos (unidades por segundo). Si los
/// dedos se pararon antes de levantarse, es 0 (no hay inercia).
fn velocity(h: &VecDeque<(f64, f64, f64)>, t: f64) -> (f64, f64) {
    let recent: Vec<&(f64, f64, f64)> = h.iter().filter(|(t0, _, _)| t - t0 <= VELOCITY_WINDOW).collect();
    if recent.len() < 2 {
        return (0.0, 0.0);
    }
    let span = (t - recent[0].0).max(1.0 / 60.0);
    let (sx, sy) = recent.iter().skip(1).fold((0.0, 0.0), |(a, b), (_, x, y)| (a + x, b + y));
    (sx / span, sy / span)
}

/// Movimiento de un grupo de dedos entre dos paquetes.
struct Motion {
    /// Desplazamiento del centro.
    d: P,
    /// Separación media al centro antes y después.
    spread0: f32,
    spread1: f32,
    /// Ángulo de la recta entre los dos primeros dedos.
    angle0: f32,
    angle1: f32,
}

impl Motion {
    fn new(keys: &[u8], prev: &BTreeMap<u8, P>, now: &BTreeMap<u8, P>) -> Self {
        let n = keys.len() as f32;
        let c0 = keys.iter().fold(P::default(), |a, k| a.add(prev[k])).scale(1.0 / n);
        let c1 = keys.iter().fold(P::default(), |a, k| a.add(now[k])).scale(1.0 / n);
        let spread = |m: &BTreeMap<u8, P>, c: P| keys.iter().map(|k| m[k].sub(c).len()).sum::<f32>() / n;
        let angle = |m: &BTreeMap<u8, P>| {
            if keys.len() < 2 {
                return 0.0;
            }
            let v = m[&keys[1]].sub(m[&keys[0]]);
            v.y.atan2(v.x)
        };
        Motion { d: c1.sub(c0), spread0: spread(prev, c0), spread1: spread(now, c1), angle0: angle(prev), angle1: angle(now) }
    }
}

#[cfg(test)]
mod tests;
