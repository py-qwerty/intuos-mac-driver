//! Convierte [`Out`] en eventos de macOS (`CGEvent`).
//!
//! El núcleo decide *qué* debe pasar ("mueve el puntero", "scroll de 12
//! puntos", "pellizco de +2 %") y este módulo lo traduce al idioma de macOS:
//! crea un `CGEvent`, rellena sus campos y lo "postea" con `CGEventPost`. A
//! partir de ahí el sistema lo trata como si viniera de un ratón, una tableta
//! o un trackpad de verdad.
//!
//! Tres piezas:
//! - [`cg`]: las funciones de CoreGraphics declaradas a mano (FFI).
//! - [`logic`]: decisiones puras (fases, doble clic, atajos…), con tests.
//! - este fichero: qué campos lleva cada evento. Los números de campo y de
//!   dónde salen están explicados en `docs/inyeccion.md`.
//!
//! Hace falta el permiso de Accesibilidad (Ajustes del Sistema → Privacidad y
//! seguridad → Accesibilidad); sin él macOS descarta los eventos en silencio.
//! Se puede consultar con [`Injector::has_permission`].

pub mod cg;
pub mod logic;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::geometry::Rect;
use crate::output::{Action, Keys, Momentum, MouseButton, Out, Phase};
use crate::protocol::{INTUOS_PT_S_PID, PEN_MAX_X, PEN_MAX_Y, WACOM_VID};
use cg::{CGPoint, Event, Tap};
use logic::{Carry, ClickCounter, ZoomSteps};

// ---------- Campos documentados (`CGEventField`, cabecera CGEventTypes.h) ----------
const F_CLICK_STATE: u32 = 1; // kCGMouseEventClickState
const F_MOUSE_PRESSURE: u32 = 2; // kCGMouseEventPressure
const F_DELTA_X: u32 = 4; // kCGMouseEventDeltaX
const F_DELTA_Y: u32 = 5; // kCGMouseEventDeltaY
const F_SUBTYPE: u32 = 7; // kCGMouseEventSubtype
const F_SCROLL_LINES_Y: u32 = 11; // kCGScrollWheelEventDeltaAxis1
const F_SCROLL_LINES_X: u32 = 12; // kCGScrollWheelEventDeltaAxis2
const F_TABLET_X: u32 = 15; // kCGTabletEventPointX
const F_TABLET_Y: u32 = 16; // kCGTabletEventPointY
const F_TABLET_BUTTONS: u32 = 18; // kCGTabletEventPointButtons
const F_TABLET_PRESSURE: u32 = 19; // kCGTabletEventPointPressure
const F_TABLET_TILT_X: u32 = 20; // kCGTabletEventTiltX
const F_TABLET_TILT_Y: u32 = 21; // kCGTabletEventTiltY
const F_TABLET_DEVICE: u32 = 24; // kCGTabletEventDeviceID
const F_PROX_VENDOR: u32 = 28; // kCGTabletProximityEventVendorID
const F_PROX_TABLET: u32 = 29; // kCGTabletProximityEventTabletID
const F_PROX_POINTER_ID: u32 = 30; // kCGTabletProximityEventPointerID
const F_PROX_DEVICE: u32 = 31; // kCGTabletProximityEventDeviceID
const F_PROX_SYSTEM_TABLET: u32 = 32; // kCGTabletProximityEventSystemTabletID
const F_PROX_VENDOR_POINTER_TYPE: u32 = 33; // kCGTabletProximityEventVendorPointerType
const F_PROX_SERIAL: u32 = 34; // kCGTabletProximityEventVendorPointerSerialNumber
const F_PROX_UNIQUE_ID: u32 = 35; // kCGTabletProximityEventVendorUniqueID
const F_PROX_CAPABILITIES: u32 = 36; // kCGTabletProximityEventCapabilityMask
const F_PROX_POINTER_TYPE: u32 = 37; // kCGTabletProximityEventPointerType
const F_PROX_ENTER: u32 = 38; // kCGTabletProximityEventEnterProximity
const F_SCROLL_CONTINUOUS: u32 = 88; // kCGScrollWheelEventIsContinuous
const F_SCROLL_FIXED_Y: u32 = 93; // kCGScrollWheelEventFixedPtDeltaAxis1
const F_SCROLL_FIXED_X: u32 = 94; // kCGScrollWheelEventFixedPtDeltaAxis2
const F_SCROLL_POINTS_Y: u32 = 96; // kCGScrollWheelEventPointDeltaAxis1
const F_SCROLL_POINTS_X: u32 = 97; // kCGScrollWheelEventPointDeltaAxis2
const F_SCROLL_PHASE: u32 = 99; // kCGScrollWheelEventScrollPhase
const F_SCROLL_MOMENTUM: u32 = 123; // kCGScrollWheelEventMomentumPhase

// ---------- Campos NO documentados de los gestos ----------
// Nombres de WebKit (Tools/TestRunnerShared/spi/CoreGraphicsTestSPI.h) y
// valores de Mac Mouse Fix (TouchSimulator.m). Ver docs/inyeccion.md.
const F_MAGIC_41: u32 = 41; // Mac Mouse Fix escribe 33231 aquí en los dock swipes
const F_EVENT_TYPE: u32 = 55; // kCGSEventTypeField
const F_GESTURE_HID_TYPE: u32 = 110; // kCGEventGestureHIDType (un IOHIDEventType)
const F_GESTURE_ZOOM: u32 = 113; // kCGEventGestureZoomValue
const F_GESTURE_ROTATION: u32 = 114; // kCGEventGestureRotationValue
const F_GESTURE_SCROLL_X: u32 = 116; // Δx del gesto de scroll, según Mac Mouse Fix
const F_GESTURE_SCROLL_Y: u32 = 119; // kCGEventGestureScrollY
const F_SWIPE_MOTION: u32 = 123; // kCGEventGestureSwipeMotion (1 horizontal, 2 vertical)
const F_SWIPE_PROGRESS: u32 = 124; // kCGEventGestureSwipeProgress ("origin offset")
const F_SWIPE_VELOCITY_X: u32 = 129; // kCGEventGestureSwipeVelocityX
const F_SWIPE_VELOCITY_Y: u32 = 130; // kCGEventGestureSwipeVelocityY
const F_GESTURE_PHASE: u32 = 132; // kCGEventGesturePhase
const F_SWIPE_MASK: u32 = 134; // kCGEventGestureSwipeMask (Mac Mouse Fix repite aquí la fase)
const F_SCROLL_FLAG_BITS: u32 = 135; // kCGEventScrollGestureFlagBits (aquí: bits float del progreso)
const F_SWIPE_FLAG_BITS: u32 = 136; // kCGEventSwipeGestureFlagBits (1 = dirección invertida)
const F_ZOOM_DELTA_X: u32 = 139; // kCGEventGestureZoomDeltaX (aquí: tipo de swipe codificado)
const F_SWIPE_MOTION_2: u32 = 165; // segunda copia del tipo de swipe (Mac Mouse Fix)

// Valores de `IOHIDEventType` para el campo 110.
const HID_ROTATION: i64 = 5;
const HID_SCROLL: i64 = 6;
const HID_ZOOM: i64 = 8;
const HID_DOCK_SWIPE: i64 = 23;

// Subtipo de los eventos de ratón que vienen de una tableta.
const SUBTYPE_TABLET_POINT: i64 = 1; // kCGEventMouseSubtypeTabletPoint

/// Capacidades que anuncia el lápiz (`NX_TABLET_CAPABILITY_…` de IOLLEvent.h):
/// id de dispositivo (0x1), X/Y absolutas (0x2, 0x4), botones (0x40) y
/// presión (0x400). La Intuos PT S no mide inclinación, así que no se anuncia.
const PEN_CAPABILITIES: i64 = 0x0001 | 0x0002 | 0x0004 | 0x0040 | 0x0400;

/// Cómo se manda un gesto.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureMode {
    /// Evento de gesto de verdad (no documentado), como el trackpad.
    Native,
    /// Plan B: atajos de teclado / peticiones al Dock.
    Fallback,
}

/// Ajustes del inyector. Los valores por defecto ([`Options::for_this_mac`])
/// son los que se han comprobado; se pueden cambiar para hacer pruebas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Pellizco: gesto real o ⌘+ / ⌘−.
    pub magnify: GestureMode,
    /// Deslizar con 3/4 dedos: gesto real del Dock o atajos al terminar.
    pub dock_swipe: GestureMode,
    /// `Action::SpaceLeft/Right`: deslizamiento sintético completo o ⌃← / ⌃→.
    pub space_actions: GestureMode,
}

impl Options {
    pub fn for_this_mac() -> Self {
        // Desde macOS 27 el Dock ignora los campos del CGEvent y lee un
        // IOHIDEvent adjunto (nota de Mac Mouse Fix, TouchSimulator.m): allí
        // usamos el plan B. En macOS ≤ 26 se manda el gesto real.
        let dock = if cg::macos_major() >= 27 { GestureMode::Fallback } else { GestureMode::Native };
        // `SpaceLeft/Right` usa por defecto los atajos ⌃← / ⌃→ (lo mismo que
        // pulsarlos en el teclado); el deslizamiento sintético es opcional.
        Self { magnify: GestureMode::Native, dock_swipe: dock, space_actions: GestureMode::Fallback }
    }
}

/// Estado de un deslizamiento del Dock en curso.
#[derive(Clone, Copy, Debug)]
struct Swipe {
    horizontal: bool,
    /// "Origin offset" del Dock por unidad de `progress`.
    scale: f64,
    /// Último `progress` recibido.
    progress: f64,
}

/// Adónde van los eventos que se construyen.
enum Sink {
    /// Al sistema (`CGEventPost`): el funcionamiento normal.
    Post,
    /// A una lista, sin postear nada: para examinar los eventos en las
    /// pruebas (no necesita el permiso de Accesibilidad).
    Capture(Vec<Event>),
}

pub struct Injector {
    opts: Options,
    sink: Sink,
    start: Instant,
    clicks: ClickCounter,
    /// Última posición del lápiz (para rellenar los deltas).
    pen_last: Option<(f64, f64)>,
    /// Último `MoveRel`: (posición leída, posición pedida, cuándo).
    last_move: Option<(CGPoint, CGPoint, Instant)>,
    displays: Vec<Rect>,
    displays_read: Option<Instant>,
    scroll_px: [Carry; 2],
    scroll_lines: [Carry; 2],
    zoom: ZoomSteps,
    swipe: Option<Swipe>,
    /// Cambia con cada deslizamiento; evita que el reenvío tardío del final
    /// de uno se cuele en el siguiente.
    swipe_generation: Arc<AtomicU64>,
}

impl Default for Injector {
    fn default() -> Self {
        Self::new()
    }
}

impl Injector {
    pub fn new() -> Self {
        Self::with_options(Options::for_this_mac())
    }

    pub fn with_options(opts: Options) -> Self {
        // Tiempo máximo entre los dos clics de un doble clic, el que el
        // usuario tenga puesto en Ajustes del Sistema.
        let double_click = objc2_app_kit::NSEvent::doubleClickInterval();
        let double_click = if double_click.is_finite() && double_click > 0.05 { double_click } else { 0.5 };
        Self {
            opts,
            sink: Sink::Post,
            start: Instant::now(),
            // 6 puntos de margen: la punta del lápiz nunca cae dos veces en el mismo píxel.
            clicks: ClickCounter::new(double_click, 6.0),
            pen_last: None,
            last_move: None,
            displays: Vec::new(),
            displays_read: None,
            scroll_px: [Carry::default(); 2],
            scroll_lines: [Carry::default(); 2],
            zoom: ZoomSteps::default(),
            swipe: None,
            swipe_generation: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Un inyector que NO postea: guarda los eventos que habría mandado para
    /// poder mirarlos con [`Injector::take_captured`]. Las acciones que no son
    /// eventos (pedir Mission Control al Dock, abrir una app) se omiten.
    pub fn capturing(opts: Options) -> Self {
        Self { sink: Sink::Capture(Vec::new()), ..Self::with_options(opts) }
    }

    /// Los eventos capturados hasta ahora (y vacía la lista).
    pub fn take_captured(&mut self) -> Vec<Event> {
        match &mut self.sink {
            Sink::Capture(events) => std::mem::take(events),
            Sink::Post => Vec::new(),
        }
    }

    fn is_capturing(&self) -> bool {
        matches!(self.sink, Sink::Capture(_))
    }

    /// Manda un evento ya construido: al sistema o a la lista de captura.
    fn emit(&mut self, event: Event) {
        match &mut self.sink {
            Sink::Post => event.post(Tap::Hid),
            Sink::Capture(events) => events.push(event),
        }
    }

    pub fn options(&self) -> Options {
        self.opts
    }

    /// ¿Tiene el proceso permiso para inyectar eventos? Sin él, `post` no
    /// falla pero macOS tira los eventos.
    pub fn has_permission() -> bool {
        cg::accessibility_trusted() && cg::can_post_events()
    }

    /// Manda un [`Out`] al sistema.
    pub fn post(&mut self, out: &Out) {
        match *out {
            Out::PenProximity { entering, eraser } => self.pen_proximity(entering, eraser),
            Out::PenMove { x, y, pressure, tilt_x, tilt_y, eraser, buttons } => {
                let (kind, button) = logic::move_event(buttons);
                let clicks = logic::dragged_button(buttons).map(|b| self.clicks.current(b)).unwrap_or(0);
                self.pen_event(kind, button, (x, y), pressure, (tilt_x, tilt_y), eraser, buttons, clicks);
            }
            Out::PenButton { button, down, x, y, pressure, eraser, buttons } => {
                let (kind, number) = logic::button_event(button, down);
                let clicks = if down { self.clicks.down(button, self.now(), x, y) } else { self.clicks.current(button) };
                self.pen_event(kind, number, (x, y), pressure, (0.0, 0.0), eraser, buttons, clicks);
            }
            Out::MoveRel { dx, dy, buttons } => self.move_rel(dx, dy, buttons),
            Out::Button { button, down, clicks } => {
                let p = self.pointer();
                let clicks = if down { self.clicks.set(button, self.now(), p.x, p.y, clicks) } else { self.clicks.current(button) };
                self.mouse_button(button, down, p, clicks);
            }
            Out::Scroll { dx, dy, phase, momentum } => self.scroll(dx, dy, phase, momentum),
            Out::Magnify { delta, phase } => self.magnify(delta, phase),
            Out::Rotate { degrees, phase } => self.rotate(degrees, phase),
            Out::DockSwipe { horizontal, progress, velocity, phase } => self.dock_swipe(horizontal, progress, velocity, phase),
            Out::Action { action, down } => self.action(action, down),
            // Los botones del modo pintar los gestiona la app.
            Out::DrawKey { .. } => {}
        }
    }

    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    // ------------------------------------------------------------------
    // Lápiz
    // ------------------------------------------------------------------

    /// Identificador de la "herramienta": la punta y la goma son dos
    /// dispositivos distintos para las apps de dibujo. Debe coincidir entre
    /// el evento de proximidad y los puntos que vienen después.
    fn pen_device_id(eraser: bool) -> i64 {
        if eraser { 2 } else { 1 }
    }

    /// Evento de proximidad: "ha entrado (o salido) un lápiz, y es así".
    /// Las apps de dibujo lo usan para saber si es punta o goma y qué sabe medir.
    fn pen_proximity(&mut self, entering: bool, eraser: bool) {
        let Some(e) = Event::empty() else { return };
        e.set_type(logic::TABLET_PROXIMITY);
        e.int(F_PROX_VENDOR, WACOM_VID as i64)
            .int(F_PROX_TABLET, INTUOS_PT_S_PID as i64)
            .int(F_PROX_POINTER_ID, Self::pen_device_id(eraser))
            .int(F_PROX_DEVICE, Self::pen_device_id(eraser))
            .int(F_PROX_SYSTEM_TABLET, 0)
            // Códigos de Wacom para "lápiz normal" y "goma".
            .int(F_PROX_VENDOR_POINTER_TYPE, if eraser { 0x80A } else { 0x802 })
            .int(F_PROX_SERIAL, 1)
            .int(F_PROX_UNIQUE_ID, if eraser { 2 } else { 1 })
            .int(F_PROX_CAPABILITIES, PEN_CAPABILITIES)
            // NSPointingDeviceType: 1 = lápiz, 3 = goma.
            .int(F_PROX_POINTER_TYPE, if eraser { 3 } else { 1 })
            .int(F_PROX_ENTER, entering as i64);
        self.emit(e);
        if !entering {
            self.pen_last = None;
        }
    }

    /// Evento de ratón "de tableta": un evento de ratón normal (para que
    /// funcione en todas las apps) con subtipo "punto de tableta" y la
    /// presión, inclinación, etc. en los campos de tableta.
    #[allow(clippy::too_many_arguments)]
    fn pen_event(&mut self, kind: u32, button: u32, pos: (f64, f64), pressure: f32, tilt: (f32, f32), eraser: bool, buttons: u8, clicks: u8) {
        let point = CGPoint { x: pos.0, y: pos.1 };
        let Some(e) = Event::mouse(kind, point, button) else { return };
        let pressure = pressure.clamp(0.0, 1.0) as f64;
        let (dx, dy) = self.pen_last.map(|(x, y)| (pos.0 - x, pos.1 - y)).unwrap_or((0.0, 0.0));
        self.pen_last = Some(pos);
        // Coordenadas "de tableta": la posición repartida por la superficie
        // del lápiz (0..15200 × 0..9500) sobre todas las pantallas.
        let all = self.display_union();
        let (tx, ty) = if all.w > 0.0 && all.h > 0.0 {
            (((pos.0 - all.x) / all.w).clamp(0.0, 1.0) * PEN_MAX_X as f64, ((pos.1 - all.y) / all.h).clamp(0.0, 1.0) * PEN_MAX_Y as f64)
        } else {
            (0.0, 0.0)
        };
        e.int(F_CLICK_STATE, clicks as i64)
            .int(F_DELTA_X, dx.round() as i64)
            .int(F_DELTA_Y, dy.round() as i64)
            // El subtipo va antes que los campos de tableta: al cambiarlo,
            // CoreGraphics reinterpreta esa parte del evento.
            .int(F_SUBTYPE, SUBTYPE_TABLET_POINT)
            .int(F_TABLET_X, tx.round() as i64)
            .int(F_TABLET_Y, ty.round() as i64)
            .int(F_TABLET_BUTTONS, buttons as i64)
            .float(F_TABLET_PRESSURE, pressure)
            .float(F_TABLET_TILT_X, tilt.0.clamp(-1.0, 1.0) as f64)
            .float(F_TABLET_TILT_Y, tilt.1.clamp(-1.0, 1.0) as f64)
            .int(F_TABLET_DEVICE, Self::pen_device_id(eraser))
            .float(F_MOUSE_PRESSURE, pressure);
        self.emit(e);
        self.last_move = None;
    }

    // ------------------------------------------------------------------
    // Ratón (táctil y botones)
    // ------------------------------------------------------------------

    fn refresh_displays(&mut self) {
        let stale = self.displays_read.is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        if stale || self.displays.is_empty() {
            self.displays = cg::displays();
            self.displays_read = Some(Instant::now());
        }
    }

    fn display_union(&mut self) -> Rect {
        self.refresh_displays();
        self.displays.iter().copied().reduce(Rect::union).unwrap_or_default()
    }

    /// Posición actual del puntero. `CGEventPost` no espera a que el sistema
    /// procese el evento: si acabamos de pedir un movimiento y el sistema aún
    /// no lo ha aplicado (la posición leída sigue siendo la de antes), se usa
    /// la posición pedida para no perder ese movimiento.
    fn pointer(&self) -> CGPoint {
        let read = cg::pointer_location();
        match self.last_move {
            Some((before, target, when)) if read == before && when.elapsed() < Duration::from_millis(40) => target,
            _ => read,
        }
    }

    fn move_rel(&mut self, dx: f64, dy: f64, buttons: u8) {
        let read = cg::pointer_location();
        let from = self.pointer();
        self.refresh_displays();
        let (x, y) = logic::clamp_to_displays(from.x + dx, from.y + dy, &self.displays);
        let to = CGPoint { x, y };
        let (kind, button) = logic::move_event(buttons);
        let Some(e) = Event::mouse(kind, to, button) else { return };
        // Los deltas son lo que usan los juegos y las apps que "capturan" el ratón.
        e.int(F_DELTA_X, dx.round() as i64).int(F_DELTA_Y, dy.round() as i64);
        if let Some(b) = logic::dragged_button(buttons) {
            e.int(F_CLICK_STATE, self.clicks.current(b) as i64);
        }
        self.emit(e);
        self.last_move = Some((read, to, Instant::now()));
    }

    fn mouse_button(&mut self, button: MouseButton, down: bool, at: CGPoint, clicks: u8) {
        let (kind, number) = logic::button_event(button, down);
        let Some(e) = Event::mouse(kind, at, number) else { return };
        e.int(F_CLICK_STATE, clicks as i64);
        self.emit(e);
    }

    // ------------------------------------------------------------------
    // Scroll
    // ------------------------------------------------------------------

    /// Scroll "de trackpad": en píxeles, continuo y con fases. Las fases son
    /// lo que permite a las apps hacer el rebote elástico y a macOS saber
    /// cuándo hay dedos apoyados y cuándo es inercia.
    fn scroll(&mut self, dx: f64, dy: f64, phase: Option<Phase>, momentum: Momentum) {
        let (phase_bits, momentum_bits) = logic::scroll_phases(phase, momentum);
        if matches!(phase, Some(Phase::MayBegin | Phase::Began)) && momentum == Momentum::None {
            self.scroll_px = [Carry::default(); 2];
            self.scroll_lines = [Carry::default(); 2];
        }
        // Píxeles enteros (el resto se guarda para el siguiente evento) y
        // "líneas" (1 línea = 10 píxeles), que es lo que leen las apps antiguas.
        let px = [self.scroll_px[0].take(dx), self.scroll_px[1].take(dy)];
        let lines = [self.scroll_lines[0].take(dx / 10.0), self.scroll_lines[1].take(dy / 10.0)];
        // Signo: en CGEvent, positivo = contenido hacia abajo / derecha,
        // igual que en `Out` y en `NSEvent.scrollingDeltaY`.
        let Some(e) = Event::scroll_pixels(px[1] as i32, px[0] as i32) else { return };
        e.int(F_SCROLL_CONTINUOUS, 1)
            .int(F_SCROLL_LINES_Y, lines[1])
            .int(F_SCROLL_POINTS_Y, px[1])
            .float(F_SCROLL_FIXED_Y, dy / 10.0)
            .int(F_SCROLL_LINES_X, lines[0])
            .int(F_SCROLL_POINTS_X, px[0])
            .float(F_SCROLL_FIXED_X, dx / 10.0)
            .int(F_SCROLL_PHASE, phase_bits)
            .int(F_SCROLL_MOMENTUM, momentum_bits);
        self.emit(e);

        // Evento de gesto "compañero" (tipo 29, subtipo scroll): el trackpad
        // real lo manda junto a cada scroll con dedos. Lo usa, por ejemplo,
        // el deslizar con dos dedos para ir atrás/adelante en Safari.
        if phase_bits != 0
            && let Some(g) = Event::empty()
        {
            g.int(F_EVENT_TYPE, logic::GESTURE as i64)
                .int(F_GESTURE_HID_TYPE, HID_SCROLL)
                .float(F_GESTURE_SCROLL_X, if dx == 0.0 { -0.0 } else { dx })
                .float(F_GESTURE_SCROLL_Y, if dy == 0.0 { -0.0 } else { dy })
                .int(F_GESTURE_PHASE, phase_bits);
            self.emit(g);
        }
    }

    // ------------------------------------------------------------------
    // Gestos: pellizco y giro
    // ------------------------------------------------------------------

    fn gesture(&mut self, hid_type: i64, value_field: u32, value: f64, phase: Phase) {
        let Some(e) = Event::empty() else { return };
        e.set_type(logic::GESTURE);
        e.int(F_GESTURE_HID_TYPE, hid_type).int(F_GESTURE_PHASE, logic::phase_bits(phase)).float(value_field, value);
        self.emit(e);
    }

    /// Pellizco. `delta` es incremental (0.01 = +1 %), como `NSEvent.magnification`.
    fn magnify(&mut self, delta: f64, phase: Phase) {
        if phase == Phase::MayBegin {
            return; // los gestos de zoom no tienen "puede que empiece"
        }
        match self.opts.magnify {
            GestureMode::Native => self.gesture(HID_ZOOM, F_GESTURE_ZOOM, delta, phase),
            GestureMode::Fallback => {
                if phase == Phase::Began {
                    self.zoom.reset();
                }
                let steps = self.zoom.add(delta);
                let key = if steps > 0 { Action::ZoomIn } else { Action::ZoomOut };
                for _ in 0..steps.unsigned_abs().min(4) {
                    self.action(key, true);
                }
            }
        }
    }

    /// Giro con dos dedos; grados incrementales, positivo = antihorario.
    fn rotate(&mut self, degrees: f64, phase: Phase) {
        if phase == Phase::MayBegin {
            return;
        }
        self.gesture(HID_ROTATION, F_GESTURE_ROTATION, degrees, phase);
    }

    // ------------------------------------------------------------------
    // Gestos del Dock: escritorios, Mission Control, App Exposé
    // ------------------------------------------------------------------

    /// Deslizamiento de 3/4 dedos. `progress` es acumulado y sigue a los
    /// dedos (positivo = derecha / abajo; 1.0 = un escritorio entero o Mission
    /// Control abierto del todo). Se espera `Began`, varios `Changed` y
    /// `Ended`/`Cancelled`; si llega un `Changed` sin `Began`, se manda el
    /// `Began` que falta.
    fn dock_swipe(&mut self, horizontal: bool, progress: f64, velocity: f64, phase: Phase) {
        if self.opts.dock_swipe == GestureMode::Fallback {
            // Plan B: no hay animación siguiendo a los dedos; al soltar, si el
            // gesto se completa, se lanza la acción equivalente.
            if phase == Phase::Ended && logic::swipe_completes(progress, velocity) {
                self.system_action(logic::swipe_fallback(horizontal, progress));
            }
            return;
        }
        match phase {
            Phase::MayBegin => {}
            Phase::Began | Phase::Changed => {
                let begin = phase == Phase::Began || self.swipe.is_none_or(|s| s.horizontal != horizontal);
                if begin {
                    if let Some(old) = self.swipe.take() {
                        // Quedaba otro a medias (cambio de eje): se cancela antes.
                        self.post_dock_swipe(old, Phase::Cancelled, 0.0);
                    }
                    let scale = if horizontal { logic::offset_per_space(cg::space_count().unwrap_or(1)) } else { 1.0 };
                    self.swipe_generation.fetch_add(1, Ordering::SeqCst);
                    self.swipe = Some(Swipe { horizontal, scale, progress });
                }
                if let Some(s) = self.swipe.as_mut() {
                    s.progress = progress;
                    let s = *s;
                    self.post_dock_swipe(s, if begin { Phase::Began } else { Phase::Changed }, 0.0);
                }
            }
            Phase::Ended | Phase::Cancelled => {
                let Some(mut s) = self.swipe.take() else { return };
                if progress != 0.0 {
                    s.progress = progress;
                }
                let complete = phase == Phase::Ended && logic::swipe_completes(s.progress, velocity);
                self.post_dock_swipe(s, if complete { Phase::Ended } else { Phase::Cancelled }, velocity);
            }
        }
    }

    /// Construye y manda la pareja de eventos de un paso del deslizamiento:
    /// el tipo 30 (el que lee el Dock) y un tipo 29 "compañero".
    fn post_dock_swipe(&mut self, s: Swipe, phase: Phase, velocity: f64) {
        // Signo del desplazamiento que espera el Dock (deducido de Mac Mouse
        // Fix): en horizontal, positivo = hacia el escritorio de la derecha,
        // que se hace con los dedos hacia la IZQUIERDA (al revés que
        // `progress`); en vertical, negativo = Mission Control (dedos arriba),
        // igual que `progress`.
        let sign = if s.horizontal { -1.0 } else { 1.0 };
        let offset = sign * s.progress * s.scale;
        let motion: u32 = if s.horizontal { 1 } else { 2 };
        // Mac Mouse Fix escribe el tipo también como "float con esos bits"
        // (1,4e-45 es el float cuyos bits son 0x00000001).
        let motion_as_float = f32::from_bits(motion) as f64;
        let bits = logic::phase_bits(phase);
        let (Some(dock), Some(companion)) = (Event::empty(), Event::empty()) else { return };
        dock.float(F_EVENT_TYPE, logic::DOCK_CONTROL as f64)
            .float(F_GESTURE_HID_TYPE, HID_DOCK_SWIPE as f64)
            .float(F_GESTURE_PHASE, bits as f64)
            .float(F_SWIPE_MASK, bits as f64)
            .float(F_SWIPE_PROGRESS, offset)
            .int(F_SCROLL_FLAG_BITS, logic::float_bits(offset))
            .float(F_MAGIC_41, 33231.0)
            .float(F_GESTURE_SCROLL_Y, motion_as_float)
            .float(F_ZOOM_DELTA_X, motion_as_float)
            .float(F_SWIPE_MOTION, motion as f64)
            .float(F_SWIPE_MOTION_2, motion as f64)
            // 1 = "dirección invertida respecto al dispositivo", lo que manda
            // un trackpad con el scroll natural activado (lo normal en macOS).
            .int(F_SWIPE_FLAG_BITS, 1);
        let ending = matches!(phase, Phase::Ended | Phase::Cancelled);
        if ending {
            // Velocidad de salida en las unidades del Dock (≈ desplazamiento
            // por evento × 100 en Mac Mouse Fix ≈ unidades/s × 1,6).
            let exit = sign * velocity * s.scale * 1.6;
            dock.float(F_SWIPE_VELOCITY_X, exit).float(F_SWIPE_VELOCITY_Y, exit);
        }
        companion.float(F_EVENT_TYPE, logic::GESTURE as f64).float(F_MAGIC_41, 33231.0);
        if self.is_capturing() {
            self.emit(dock);
            self.emit(companion);
            return;
        }
        dock.post(Tap::Hid);
        companion.post(Tap::Hid);

        if ending {
            // Con el sistema cargado el Dock a veces se pierde el evento final
            // y la animación se queda "atascada" a medias. Reenviarlo a los
            // 0,2 s y 0,5 s lo desatasca (truco de Mac Mouse Fix). Si mientras
            // tanto empieza otro deslizamiento, el reenvío se anula.
            let generation = self.swipe_generation.clone();
            let mine = generation.load(Ordering::SeqCst);
            std::thread::spawn(move || {
                for wait in [200, 300] {
                    std::thread::sleep(Duration::from_millis(wait));
                    if generation.load(Ordering::SeqCst) != mine {
                        return;
                    }
                    dock.post(Tap::Hid);
                    companion.post(Tap::Hid);
                }
            });
        }
    }

    /// Un deslizamiento horizontal completo de golpe (para `SpaceLeft/Right`).
    /// `fingers` = sentido de los dedos: −1 izquierda (escritorio de la derecha).
    fn synthetic_space_swipe(&mut self, fingers: f64) {
        let saved = self.opts.dock_swipe;
        self.opts.dock_swipe = GestureMode::Native;
        self.dock_swipe(true, 0.05 * fingers, 0.0, Phase::Began);
        for step in [0.2, 0.4, 0.6] {
            self.dock_swipe(true, step * fingers, 0.0, Phase::Changed);
        }
        self.dock_swipe(true, 0.6 * fingers, 3.0 * fingers, Phase::Ended);
        self.opts.dock_swipe = saved;
    }

    // ------------------------------------------------------------------
    // Acciones
    // ------------------------------------------------------------------

    fn action(&mut self, action: Action, down: bool) {
        match action {
            Action::Nothing | Action::TogglePause | Action::Draw => {} // TogglePause y Draw los gestiona la app
            Action::Mouse(button) => {
                let p = self.pointer();
                let clicks = if down { self.clicks.down(button, self.now(), p.x, p.y) } else { self.clicks.current(button) };
                self.mouse_button(button, down, p, clicks);
            }
            // El resto se dispara al pulsar; al soltar no se hace nada.
            _ if !down => {}
            Action::SpaceLeft if self.opts.space_actions == GestureMode::Native => self.synthetic_space_swipe(1.0),
            Action::SpaceRight if self.opts.space_actions == GestureMode::Native => self.synthetic_space_swipe(-1.0),
            other => match logic::shortcut(other) {
                Some(keys) => self.press_keys(keys),
                None => self.system_action(other),
            },
        }
    }

    /// Pulsa y suelta un atajo. Los modificadores no hace falta "pulsarlos"
    /// como teclas: basta con marcarlos en las flags del evento.
    fn press_keys(&mut self, keys: Keys) {
        let flags = logic::key_flags(keys);
        for down in [true, false] {
            if let Some(e) = Event::key(keys.key, down) {
                e.set_flags(flags);
                self.emit(e);
            }
        }
    }

    /// Acciones que atiende el Dock (o el sistema), sin teclas.
    fn system_action(&mut self, action: Action) {
        if self.is_capturing() && !matches!(action, Action::SpaceLeft | Action::SpaceRight | Action::NotificationCenter) {
            return;
        }
        match action {
            Action::MissionControl => {
                if !cg::dock_notification(c"com.apple.expose.awake") {
                    open_app("/System/Applications/Mission Control.app", &[]);
                }
            }
            Action::AppExpose => {
                if !cg::dock_notification(c"com.apple.expose.front.awake") {
                    open_app("/System/Applications/Mission Control.app", &["2"]);
                }
            }
            Action::ShowDesktop => {
                if !cg::dock_notification(c"com.apple.showdesktop.awake") {
                    open_app("/System/Applications/Mission Control.app", &["1"]);
                }
            }
            Action::Launchpad => launchpad(),
            Action::NotificationCenter => self.click_menu_bar_clock(),
            Action::SpaceLeft | Action::SpaceRight => {
                if let Some(keys) = logic::shortcut(action) {
                    self.press_keys(keys);
                }
            }
            _ => {}
        }
    }

    /// El Centro de notificaciones no tiene atajo de fábrica ni petición al
    /// Dock: se abre (y se cierra) haciendo clic en el reloj de la barra de
    /// menús, arriba a la derecha de la pantalla principal. Después el
    /// puntero vuelve a donde estaba.
    fn click_menu_bar_clock(&mut self) {
        self.refresh_displays();
        let Some(main) = self.displays.first().copied() else { return };
        let back = self.pointer();
        let clock = CGPoint { x: main.x + main.w - 40.0, y: main.y + 12.0 };
        if let Some(e) = Event::mouse(logic::MOUSE_MOVED, clock, 0) {
            self.emit(e);
        }
        self.mouse_button(MouseButton::Left, true, clock, 1);
        self.mouse_button(MouseButton::Left, false, clock, 1);
        if let Some(e) = Event::mouse(logic::MOUSE_MOVED, back, 0) {
            self.emit(e);
        }
        self.last_move = None;
    }
}

/// Abre una app con `/usr/bin/open` sin esperar a que termine.
fn open_app(path: &str, args: &[&str]) {
    let mut cmd = std::process::Command::new("/usr/bin/open");
    cmd.arg("-a").arg(path);
    if !args.is_empty() {
        cmd.arg("--args").args(args);
    }
    // `open` termina enseguida; se recoge en un hilo para no dejar un zombi.
    if let Ok(mut child) = cmd.spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// Launchpad: hasta macOS 15 se pide al Dock; en macOS 26 Launchpad
/// desapareció y su sustituto es la app "Apps".
fn launchpad() {
    for app in ["/System/Applications/Apps.app", "/System/Applications/Launchpad.app"] {
        if std::path::Path::new(app).exists() {
            open_app(app, &[]);
            return;
        }
    }
    cg::dock_notification(c"com.apple.launchpad.toggle");
}

#[cfg(test)]
mod tests {
    //! Pruebas con un inyector "en seco" ([`Injector::capturing`]): no se
    //! postea nada, se miran los campos de los `CGEvent` construidos.
    use super::*;

    fn native() -> Options {
        Options { magnify: GestureMode::Native, dock_swipe: GestureMode::Native, space_actions: GestureMode::Fallback }
    }

    fn fallback() -> Options {
        Options { magnify: GestureMode::Fallback, dock_swipe: GestureMode::Fallback, space_actions: GestureMode::Fallback }
    }

    fn run(opts: Options, outs: &[Out]) -> Vec<Event> {
        let mut inj = Injector::capturing(opts);
        for o in outs {
            inj.post(o);
        }
        inj.take_captured()
    }

    fn types(events: &[Event]) -> Vec<u32> {
        events.iter().map(Event::event_type).collect()
    }

    #[test]
    fn pen_events_carry_tablet_fields_and_double_click() {
        let tap = |down, buttons| Out::PenButton { button: MouseButton::Left, down, x: 300.0, y: 200.0, pressure: if down { 0.5 } else { 0.0 }, eraser: false, buttons };
        let ev = run(
            native(),
            &[
                Out::PenProximity { entering: true, eraser: false },
                Out::PenMove { x: 300.0, y: 200.0, pressure: 0.0, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 0 },
                tap(true, 1),
                tap(false, 0),
                tap(true, 1),
                Out::PenMove { x: 310.0, y: 205.0, pressure: 0.75, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 1 },
                tap(false, 0),
                Out::PenProximity { entering: false, eraser: false },
            ],
        );
        use logic::*;
        assert_eq!(types(&ev), [TABLET_PROXIMITY, MOUSE_MOVED, LEFT_DOWN, LEFT_UP, LEFT_DOWN, LEFT_DRAGGED, LEFT_UP, TABLET_PROXIMITY]);
        // Proximidad: Wacom, lápiz (no goma), entrando / saliendo.
        assert_eq!(ev[0].get_int(F_PROX_VENDOR), 0x056A);
        assert_eq!(ev[0].get_int(F_PROX_POINTER_TYPE), 1);
        assert_eq!(ev[0].get_int(F_PROX_ENTER), 1);
        assert_eq!(ev[7].get_int(F_PROX_ENTER), 0);
        assert_eq!(ev[0].get_int(F_PROX_CAPABILITIES), 0x0447);
        // Todos los eventos de ratón del lápiz son "punto de tableta" del mismo dispositivo.
        for e in &ev[1..7] {
            assert_eq!(e.get_int(F_SUBTYPE), SUBTYPE_TABLET_POINT);
            assert_eq!(e.get_int(F_TABLET_DEVICE), ev[0].get_int(F_PROX_DEVICE));
        }
        // Presión (se guarda con 16 bits de precisión) en los dos campos.
        assert!((ev[2].get_float(F_TABLET_PRESSURE) - 0.5).abs() < 0.01);
        assert!((ev[2].get_float(F_MOUSE_PRESSURE) - 0.5).abs() < 0.01);
        assert!((ev[5].get_float(F_TABLET_PRESSURE) - 0.75).abs() < 0.01);
        assert_eq!(ev[3].get_float(F_TABLET_PRESSURE), 0.0);
        // Dos toques seguidos en el mismo sitio = doble clic; el arrastre y
        // el soltar heredan la cuenta.
        let clicks: Vec<i64> = ev[2..7].iter().map(|e| e.get_int(F_CLICK_STATE)).collect();
        assert_eq!(clicks, [1, 1, 2, 2, 2]);
        assert_eq!((ev[5].get_int(F_DELTA_X), ev[5].get_int(F_DELTA_Y)), (10, 5));
    }

    #[test]
    fn eraser_is_a_different_tool() {
        let ev = run(native(), &[Out::PenProximity { entering: true, eraser: true }]);
        assert_eq!(ev[0].get_int(F_PROX_POINTER_TYPE), 3);
        assert_ne!(ev[0].get_int(F_PROX_DEVICE), Injector::pen_device_id(false));
    }

    #[test]
    fn touch_buttons_use_given_click_count() {
        let b = |down, clicks| Out::Button { button: MouseButton::Left, down, clicks };
        let ev = run(native(), &[b(true, 1), b(false, 1), b(true, 2), Out::MoveRel { dx: 4.0, dy: -2.0, buttons: 1 }, b(false, 2)]);
        use logic::*;
        assert_eq!(types(&ev), [LEFT_DOWN, LEFT_UP, LEFT_DOWN, LEFT_DRAGGED, LEFT_UP]);
        let clicks: Vec<i64> = ev.iter().map(|e| e.get_int(F_CLICK_STATE)).collect();
        assert_eq!(clicks, [1, 1, 2, 2, 2]);
        assert_eq!((ev[3].get_int(F_DELTA_X), ev[3].get_int(F_DELTA_Y)), (4, -2));
    }

    #[test]
    fn scroll_has_phases_pixels_and_companion_gesture() {
        let s = |dy, phase, momentum| Out::Scroll { dx: 0.0, dy, phase, momentum };
        let ev = run(
            native(),
            &[
                s(0.0, Some(Phase::MayBegin), Momentum::None),
                s(4.0, Some(Phase::Began), Momentum::None),
                s(12.5, Some(Phase::Changed), Momentum::None),
                s(0.0, Some(Phase::Ended), Momentum::None),
                s(8.0, None, Momentum::Began),
                s(0.0, None, Momentum::Ended),
            ],
        );
        // Con dedos: scroll (22) + gesto compañero (29). En la inercia, solo scroll.
        assert_eq!(types(&ev), [22, 29, 22, 29, 22, 29, 22, 29, 22, 22]);
        let scrolls: Vec<&Event> = ev.iter().filter(|e| e.event_type() == 22).collect();
        let phases: Vec<(i64, i64)> = scrolls.iter().map(|e| (e.get_int(F_SCROLL_PHASE), e.get_int(F_SCROLL_MOMENTUM))).collect();
        assert_eq!(phases, [(128, 0), (1, 0), (2, 0), (4, 0), (0, 1), (0, 3)]);
        assert!(scrolls.iter().all(|e| e.get_int(F_SCROLL_CONTINUOUS) == 1));
        // Positivo en `Out` = positivo en el evento (contenido hacia abajo).
        assert_eq!(scrolls[1].get_int(F_SCROLL_POINTS_Y), 4);
        assert_eq!(scrolls[2].get_int(F_SCROLL_POINTS_Y), 12);
        assert!((scrolls[2].get_float(F_SCROLL_FIXED_Y) - 1.25).abs() < 0.01);
        // El medio píxel que sobró se suma al siguiente evento.
        assert_eq!(scrolls[4].get_int(F_SCROLL_POINTS_Y), 8);
        assert_eq!(ev[3].get_int(F_GESTURE_HID_TYPE), HID_SCROLL);
        assert_eq!(ev[3].get_int(F_GESTURE_PHASE), 1);
    }

    #[test]
    fn magnify_and_rotate_are_gesture_events() {
        let ev = run(
            native(),
            &[
                Out::Magnify { delta: 0.0, phase: Phase::MayBegin }, // se ignora
                Out::Magnify { delta: 0.02, phase: Phase::Began },
                Out::Magnify { delta: -0.05, phase: Phase::Changed },
                Out::Magnify { delta: 0.0, phase: Phase::Ended },
                Out::Rotate { degrees: 2.5, phase: Phase::Changed },
            ],
        );
        assert_eq!(types(&ev), [29, 29, 29, 29]);
        assert_eq!(ev[0].get_int(F_GESTURE_HID_TYPE), HID_ZOOM);
        assert_eq!(ev[0].get_int(F_GESTURE_PHASE), 1);
        assert!((ev[0].get_float(F_GESTURE_ZOOM) - 0.02).abs() < 1e-6);
        assert!((ev[1].get_float(F_GESTURE_ZOOM) + 0.05).abs() < 1e-6);
        assert_eq!(ev[2].get_int(F_GESTURE_PHASE), 4);
        assert_eq!(ev[3].get_int(F_GESTURE_HID_TYPE), HID_ROTATION);
        assert!((ev[3].get_float(F_GESTURE_ROTATION) - 2.5).abs() < 1e-6);
    }

    /// AppKit debe leer nuestros eventos igual que los de un dispositivo real.
    #[test]
    fn appkit_reads_pressure_magnification_and_phase() {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2_app_kit::NSEvent;
        let ev = run(
            native(),
            &[
                Out::PenButton { button: MouseButton::Left, down: true, x: 10.0, y: 10.0, pressure: 0.5, eraser: false, buttons: 1 },
                Out::Magnify { delta: 0.05, phase: Phase::Changed },
                Out::Scroll { dx: 0.0, dy: 7.0, phase: Some(Phase::Began), momentum: Momentum::None },
            ],
        );
        let ns = |e: &Event| -> Option<Retained<NSEvent>> { NSEvent::eventWithCGEvent(unsafe { &*(e.as_ptr() as *const objc2_core_graphics::CGEvent) }) };
        let (Some(pen), Some(zoom), Some(scroll)) = (ns(&ev[0]), ns(&ev[1]), ns(&ev[2])) else {
            return; // sin sesión gráfica (p. ej. por SSH) AppKit no convierte eventos
        };
        let (t, subtype, pressure): (usize, i16, f32) = unsafe { (msg_send![&*pen, type], msg_send![&*pen, subtype], msg_send![&*pen, pressure]) };
        assert_eq!((t, subtype), (1, 1)); // leftMouseDown, subtipo tabletPoint
        assert!((pressure - 0.5).abs() < 0.01);
        let (t, magnification, phase): (usize, f64, usize) = unsafe { (msg_send![&*zoom, type], msg_send![&*zoom, magnification], msg_send![&*zoom, phase]) };
        assert_eq!((t, phase), (30, 4)); // NSEventTypeMagnify, NSEventPhaseChanged
        assert!((magnification - 0.05).abs() < 1e-6);
        let (t, dy, phase, precise): (usize, f64, usize, bool) =
            unsafe { (msg_send![&*scroll, type], msg_send![&*scroll, scrollingDeltaY], msg_send![&*scroll, phase], msg_send![&*scroll, hasPreciseScrollingDeltas]) };
        assert_eq!((t, phase, precise), (22, 1, true));
        assert_eq!(dy, 7.0);
    }

    #[test]
    fn magnify_fallback_presses_zoom_keys() {
        let ev = run(
            fallback(),
            &[
                Out::Magnify { delta: 0.1, phase: Phase::Began },
                Out::Magnify { delta: 0.1, phase: Phase::Changed }, // acumulado 0,2 → un ⌘=
                Out::Magnify { delta: -0.4, phase: Phase::Changed }, // → dos ⌘−
                Out::Magnify { delta: 0.0, phase: Phase::Ended },
            ],
        );
        let keys: Vec<(u32, i64)> = ev.iter().map(|e| (e.event_type(), e.get_int(9))).collect(); // 9 = kCGKeyboardEventKeycode
        let (eq, minus) = (logic::VK_EQUAL as i64, logic::VK_MINUS as i64);
        assert_eq!(keys, [(10, eq), (11, eq), (10, minus), (11, minus), (10, minus), (11, minus)]);
        assert!(ev.iter().all(|e| e.flags() & logic::FLAG_CMD != 0));
    }

    fn swipe(horizontal: bool, progress: f64, velocity: f64, phase: Phase) -> Out {
        Out::DockSwipe { horizontal, progress, velocity, phase }
    }

    /// (fase, desplazamiento) de los eventos del Dock (tipo 30) capturados.
    fn dock(events: &[Event]) -> Vec<(i64, f64)> {
        events.iter().filter(|e| e.event_type() == logic::DOCK_CONTROL).map(|e| (e.get_int(F_GESTURE_PHASE), e.get_float(F_SWIPE_PROGRESS))).collect()
    }

    #[test]
    fn dock_swipe_sequence_and_signs() {
        // Vertical, dedos arriba (negativo) hasta 0,8 y latigazo: Mission Control.
        let ev = run(
            native(),
            &[swipe(false, -0.1, 0.0, Phase::Began), swipe(false, -0.5, 0.0, Phase::Changed), swipe(false, -0.8, -2.0, Phase::Ended)],
        );
        // Cada paso es una pareja: tipo 30 (Dock) + tipo 29 (compañero).
        assert_eq!(types(&ev), [30, 29, 30, 29, 30, 29]);
        let d = dock(&ev);
        assert_eq!(d.iter().map(|x| x.0).collect::<Vec<_>>(), [1, 2, 4]);
        assert!((d[1].1 + 0.5).abs() < 1e-6 && (d[2].1 + 0.8).abs() < 1e-6);
        assert_eq!(ev[0].get_int(F_GESTURE_HID_TYPE), HID_DOCK_SWIPE);
        assert_eq!(ev[0].get_int(F_SWIPE_MOTION), 2);
        assert_eq!(ev[0].get_int(F_SCROLL_FLAG_BITS), logic::float_bits(-0.1));
        assert!(ev[4].get_float(F_SWIPE_VELOCITY_X) < 0.0);

        // Horizontal: el Dock mide al revés que los dedos (dedos a la
        // izquierda = desplazamiento positivo = escritorio de la derecha).
        let ev = run(native(), &[swipe(true, -0.2, 0.0, Phase::Began), swipe(true, -0.2, 0.0, Phase::Cancelled)]);
        let d = dock(&ev);
        assert!(d[0].1 > 0.0);
        assert_eq!(ev[0].get_int(F_SWIPE_MOTION), 1);
        assert_eq!(d[1].0, 8);
    }

    #[test]
    fn dock_swipe_short_goes_back_and_missing_began_is_added() {
        // Llega `Changed` sin `Began`: el primero se manda como Began.
        // Se suelta pronto y sin velocidad: el final es "cancelado" (vuelve atrás).
        let ev = run(native(), &[swipe(true, 0.1, 0.0, Phase::Changed), swipe(true, 0.2, 0.0, Phase::Changed), swipe(true, 0.2, 0.0, Phase::Ended)]);
        assert_eq!(dock(&ev).iter().map(|x| x.0).collect::<Vec<_>>(), [1, 2, 8]);
        // Un final sin gesto en curso no manda nada.
        assert!(run(native(), &[swipe(true, 0.9, 0.0, Phase::Ended)]).is_empty());
    }

    #[test]
    fn dock_swipe_fallback_uses_shortcut_at_the_end() {
        let ev = run(fallback(), &[swipe(true, -0.1, 0.0, Phase::Began), swipe(true, -0.7, 0.0, Phase::Changed), swipe(true, -0.7, 0.0, Phase::Ended)]);
        // Dedos a la izquierda → escritorio de la derecha → ⌃→ (pulsar y soltar).
        assert_eq!(types(&ev), [10, 11]);
        assert_eq!(ev[0].get_int(9), logic::VK_RIGHT as i64);
        assert!(ev[0].flags() & logic::FLAG_CTRL != 0);
        // Corto: nada.
        assert!(run(fallback(), &[swipe(true, -0.1, 0.0, Phase::Began), swipe(true, -0.2, 0.0, Phase::Ended)]).is_empty());
    }

    #[test]
    fn actions_fire_on_press_only() {
        let a = |action, down| Out::Action { action, down };
        let ev = run(native(), &[a(Action::Undo, true), a(Action::Undo, false), a(Action::TogglePause, true), a(Action::Nothing, true)]);
        assert_eq!(types(&ev), [10, 11]);
        assert_eq!(ev[0].get_int(9), logic::VK_Z as i64);
        let mods = logic::FLAG_CMD | logic::FLAG_SHIFT | logic::FLAG_ALT | logic::FLAG_CTRL;
        assert_eq!(ev[0].flags() & mods, logic::FLAG_CMD);
        // Un botón del ratón sí se mantiene: pulsar con down, soltar con up.
        let ev = run(native(), &[a(Action::Mouse(MouseButton::Right), true), a(Action::Mouse(MouseButton::Right), false)]);
        assert_eq!(types(&ev), [logic::RIGHT_DOWN, logic::RIGHT_UP]);
        // Espacio a la izquierda por defecto = ⌃←.
        let ev = run(native(), &[a(Action::SpaceLeft, true)]);
        assert_eq!((ev[0].event_type(), ev[0].get_int(9)), (10, logic::VK_LEFT as i64));
    }
}
