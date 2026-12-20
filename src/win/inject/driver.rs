//! El "traductor": convierte cada [`Out`] del núcleo en órdenes sencillas
//! para Windows ([`Input`] de ratón/teclado y [`PenFrame`] de lápiz).
//!
//! No llama a Windows directamente: se las pasa a un [`Backend`]. En la app
//! el backend es `sys::System` (las llamadas reales); en los tests es uno de
//! mentira que solo apunta lo que recibe. Por eso este fichero no tiene
//! `unsafe` y sus tests se pueden ejecutar también en el Mac.

use std::time::{Duration, Instant};

use super::logic::{self, Carry, KeyStroke, PenFrame, PenPhase, PenStep, PenTracker, VirtualScreen};
use crate::output::{Action, Momentum, MouseButton, Out, Phase};

/// Una orden de ratón o teclado (lo que acabará siendo un `INPUT` de
/// `SendInput`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Mover el puntero a una posición absoluta, en coordenadas normalizadas
    /// 0..=65535 sobre el escritorio virtual ([`VirtualScreen::normalize`]).
    MoveAbs { nx: i32, ny: i32 },
    /// Pulsar o soltar un botón donde esté el puntero.
    Button { button: MouseButton, down: bool },
    /// Rueda vertical (positivo = el contenido baja).
    Wheel(i32),
    /// Rueda horizontal (positivo = el contenido va a la izquierda).
    HWheel(i32),
    /// Bajar o subir una tecla.
    Key(KeyStroke),
}

/// Lo que el traductor necesita del sistema.
pub trait Backend {
    /// Posición actual del puntero en píxeles, si se puede leer.
    fn cursor(&mut self) -> Option<(i32, i32)>;
    /// Rectángulo que envuelve todas las pantallas.
    fn virtual_screen(&mut self) -> VirtualScreen;
    /// Inyectar una tanda de eventos de ratón/teclado, en orden.
    fn send(&mut self, inputs: &[Input]);
    /// ¿Hay lápiz sintético disponible?
    fn has_pen(&self) -> bool;
    /// Inyectar un fotograma de lápiz. `false` si Windows lo rechaza.
    fn pen(&mut self, frame: &PenFrame) -> bool;
}

/// Ajustes de la traducción.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Unidades de rueda por punto de scroll. Un "clic" de rueda son 120
    /// unidades y suele desplazar 3 líneas; con 2,4 hacen falta 50 puntos.
    pub wheel_units_per_point: f64,
    /// Tamaño mínimo de cada envío de rueda. Con 1 el scroll es suave en las
    /// apps que entienden ruedas de alta resolución (casi todas las
    /// modernas). Con 120 solo se mandan "clics" enteros, para apps antiguas
    /// que se lían con valores pequeños.
    pub wheel_step: i32,
    /// Cambio de escala del pellizco que equivale a un "clic" de Ctrl+rueda
    /// (0,10 = cada 10 % de zoom).
    pub zoom_per_notch: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options { wheel_units_per_point: 120.0 / 50.0, wheel_step: 1, zoom_per_notch: 0.10 }
    }
}

/// Cada cuánto se repite el último fotograma del lápiz si está quieto (ver
/// [`Driver::keep_alive`]).
const PEN_REFRESH: Duration = Duration::from_millis(50);

/// Fallos seguidos de inyección de lápiz, sin ningún acierto previo, tras los
/// que se renuncia al lápiz sintético y se pasa al plan B (ratón).
const PEN_GIVE_UP_AFTER: u8 = 3;

/// Traductor de [`Out`] a órdenes de Windows. Ver [`Driver::post`].
pub struct Driver<B: Backend> {
    backend: B,
    opts: Options,
    pen: PenTracker,
    /// Cuándo se mandó el último fotograma de lápiz.
    pen_sent: Option<Instant>,
    pen_ever_worked: bool,
    pen_failures: u8,
    /// Decimales pendientes del movimiento relativo (x, y).
    move_carry: [Carry; 2],
    /// Unidades de rueda pendientes (horizontal, vertical).
    wheel: [Carry; 2],
    /// "Clics" de zoom pendientes.
    zoom: Carry,
    /// Tenemos Ctrl pulsado por un pellizco en curso.
    zoom_ctrl: bool,
    /// Último avance visto del deslizamiento de tres dedos (eje, progreso).
    swipe: Option<(bool, f64)>,
}

impl<B: Backend> Driver<B> {
    pub fn new(backend: B, opts: Options) -> Self {
        let pen = PenTracker::new(backend.has_pen());
        Driver {
            backend,
            opts,
            pen,
            pen_sent: None,
            pen_ever_worked: false,
            pen_failures: 0,
            move_carry: [Carry::default(); 2],
            wheel: [Carry::default(); 2],
            zoom: Carry::default(),
            zoom_ctrl: false,
            swipe: None,
        }
    }

    pub fn options(&self) -> Options {
        self.opts
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// ¿Se está usando el lápiz de verdad (con presión)? `false` = plan B.
    pub fn pen_is_native(&self) -> bool {
        self.pen.ink()
    }

    /// Convierte un `Out` en eventos de Windows.
    pub fn post(&mut self, out: &Out) {
        // Durante un pellizco tenemos Ctrl pulsado. Si llega cualquier otra
        // cosa (un clic, un scroll…), se suelta antes para que no se
        // convierta sin querer en Ctrl+clic o Ctrl+scroll.
        if self.zoom_ctrl && !matches!(out, Out::Magnify { .. }) {
            self.release_zoom_ctrl();
        }
        match *out {
            Out::PenProximity { entering, eraser } => {
                let steps = self.pen.proximity(entering, eraser);
                self.run_pen(steps);
            }
            Out::PenMove { x, y, pressure, tilt_x, tilt_y, eraser, buttons: _ } => {
                let tilt = (logic::tilt_degrees(tilt_x), logic::tilt_degrees(tilt_y));
                let steps = self.pen.motion(px(x), px(y), logic::pressure_units(pressure), tilt, eraser);
                self.run_pen(steps);
            }
            Out::PenButton { button, down, x, y, pressure, eraser: _, buttons: _ } => {
                let steps = self.pen.button(button, down, px(x), px(y), logic::pressure_units(pressure));
                self.run_pen(steps);
            }
            Out::MoveRel { dx, dy, buttons: _ } => self.move_rel(dx, dy),
            // `clicks` no hace falta: Windows cuenta él solo los dobles
            // clics (dos pulsaciones seguidas en el mismo sitio).
            Out::Button { button, down, clicks: _ } => self.backend.send(&[Input::Button { button, down }]),
            Out::Scroll { dx, dy, phase, momentum } => self.scroll(dx, dy, phase, momentum),
            Out::Magnify { delta, phase } => self.magnify(delta, phase),
            // Windows no tiene un gesto de giro que se pueda inyectar.
            Out::Rotate { .. } => {}
            Out::DockSwipe { horizontal, progress, velocity, phase } => self.dock_swipe(horizontal, progress, velocity, phase),
            Out::Action { action, down } => self.action(action, down),
            // Los botones del modo pintar los gestiona la app.
            Out::DrawKey { .. } => {}
        }
    }

    /// Repite el último fotograma del lápiz si lleva un rato sin moverse.
    ///
    /// El núcleo no manda nada mientras el lápiz está quieto, y Windows puede
    /// dar por perdido un puntero inyectado que deja de actualizarse (con el
    /// táctil inyectado lo hace seguro; con el lápiz está por comprobar).
    /// Llamar a esto en cada vuelta del bucle del motor no cuesta nada: solo
    /// actúa si hay un lápiz en pantalla y han pasado 50 ms.
    pub fn keep_alive(&mut self) {
        self.keep_alive_at(Instant::now());
    }

    /// Como [`Driver::keep_alive`], con la hora dada (para los tests).
    pub fn keep_alive_at(&mut self, now: Instant) {
        let Some(sent) = self.pen_sent else { return };
        if now.saturating_duration_since(sent) < PEN_REFRESH {
            return;
        }
        match self.pen.refresh() {
            Some(frame) => self.pen_frame(frame, now),
            None => self.pen_sent = None,
        }
    }

    /// Suelta todo lo que este traductor mantenga pulsado (Ctrl del zoom,
    /// lápiz, botones del lápiz). Se llama sola al destruirlo.
    pub fn release_all(&mut self) {
        self.release_zoom_ctrl();
        let steps = self.pen.release_all();
        self.run_pen(steps);
    }

    // ------------------------------------------------------------------
    // Lápiz
    // ------------------------------------------------------------------

    fn run_pen(&mut self, steps: Vec<PenStep>) {
        for step in steps {
            match step {
                PenStep::Frame(frame) => self.pen_frame(frame, Instant::now()),
                PenStep::MouseMove { x, y } => {
                    let at = self.absolute(x, y);
                    self.backend.send(&[at]);
                }
                PenStep::MouseButton { button, down, x, y } => {
                    // Primero se lleva el puntero al sitio, por si acaso.
                    let at = self.absolute(x, y);
                    self.backend.send(&[at, Input::Button { button, down }]);
                }
            }
        }
    }

    fn pen_frame(&mut self, frame: PenFrame, now: Instant) {
        if self.backend.pen(&frame) {
            self.pen_ever_worked = true;
            self.pen_failures = 0;
            self.pen_sent = if matches!(frame.phase, PenPhase::Up | PenPhase::Leave) { None } else { Some(now) };
            return;
        }
        // Windows ha rechazado el fotograma (p. ej. la ventana de delante es
        // de una app con más privilegios). Ya no sabemos en qué estado cree
        // que está el lápiz: se olvida y el siguiente evento empieza de cero.
        self.pen.forget_pointer();
        self.pen_sent = None;
        self.pen_failures = self.pen_failures.saturating_add(1);
        if !self.pen_ever_worked && self.pen_failures >= PEN_GIVE_UP_AFTER {
            // No ha funcionado ni una vez: plan B para siempre.
            self.pen.disable_ink();
        }
    }

    /// Orden de mover el puntero a un píxel de la pantalla virtual.
    fn absolute(&mut self, x: i32, y: i32) -> Input {
        let (nx, ny) = self.backend.virtual_screen().normalize(x, y);
        Input::MoveAbs { nx, ny }
    }

    // ------------------------------------------------------------------
    // Ratón (táctil)
    // ------------------------------------------------------------------

    /// Movimiento relativo. No se usa el movimiento relativo de `SendInput`
    /// porque Windows le aplicaría su propia aceleración ("Mejorar la
    /// precisión del puntero") encima de la nuestra. En su lugar: leer dónde
    /// está el puntero, sumar el desplazamiento y mandar la posición absoluta.
    fn move_rel(&mut self, dx: f64, dy: f64) {
        let (mx, my) = (self.move_carry[0].take(dx), self.move_carry[1].take(dy));
        if mx == 0 && my == 0 {
            return; // menos de un píxel: se queda acumulado
        }
        let Some((x, y)) = self.backend.cursor() else { return };
        let screen = self.backend.virtual_screen();
        let (nx, ny) = screen.normalize(x.saturating_add(mx), y.saturating_add(my));
        self.backend.send(&[Input::MoveAbs { nx, ny }]);
    }

    // ------------------------------------------------------------------
    // Scroll y zoom
    // ------------------------------------------------------------------

    fn scroll(&mut self, dx: f64, dy: f64, phase: Option<Phase>, momentum: Momentum) {
        // Windows no tiene fases de scroll: solo sirven para saber cuándo
        // empieza un gesto nuevo y tirar los restos del anterior.
        if matches!(phase, Some(Phase::MayBegin | Phase::Began)) && momentum == Momentum::None {
            self.wheel = [Carry::default(); 2];
        }
        let (ux, uy) = logic::scroll_to_wheel(dx, dy, self.opts.wheel_units_per_point);
        let step = self.opts.wheel_step;
        let (wx, wy) = (self.wheel[0].take_step(ux, step), self.wheel[1].take_step(uy, step));
        if wy != 0 {
            self.backend.send(&[Input::Wheel(wy)]);
        }
        if wx != 0 {
            self.backend.send(&[Input::HWheel(wx)]);
        }
    }

    /// Pellizco → Ctrl + rueda, que es como hacen zoom casi todas las apps de
    /// Windows. Ctrl se mantiene pulsado durante el gesto y se suelta siempre
    /// al terminar (también si se cancela).
    fn magnify(&mut self, delta: f64, phase: Phase) {
        match phase {
            Phase::MayBegin => {}
            Phase::Began | Phase::Changed => {
                if phase == Phase::Began {
                    self.zoom.reset();
                }
                let notches = self.zoom.take(delta / self.opts.zoom_per_notch.max(1e-6));
                if notches != 0 {
                    let wheel = Input::Wheel(notches.saturating_mul(logic::WHEEL_DELTA));
                    if self.zoom_ctrl {
                        self.backend.send(&[wheel]);
                    } else {
                        // Ctrl se pulsa solo cuando de verdad hay algo que
                        // mandar: un pellizco diminuto no toca el teclado.
                        self.zoom_ctrl = true;
                        self.backend.send(&[Input::Key(KeyStroke::new(logic::VK_CONTROL, true)), wheel]);
                    }
                }
            }
            Phase::Ended | Phase::Cancelled => {
                self.release_zoom_ctrl();
                self.zoom.reset();
            }
        }
    }

    fn release_zoom_ctrl(&mut self) {
        if self.zoom_ctrl {
            self.zoom_ctrl = false;
            self.backend.send(&[Input::Key(KeyStroke::new(logic::VK_CONTROL, false))]);
        }
    }

    // ------------------------------------------------------------------
    // Deslizar con tres dedos y acciones
    // ------------------------------------------------------------------

    /// En Windows no se puede hacer que la animación siga a los dedos, así
    /// que solo se actúa al levantar: si el gesto "se completa", se manda el
    /// atajo equivalente.
    fn dock_swipe(&mut self, horizontal: bool, progress: f64, velocity: f64, phase: Phase) {
        match phase {
            Phase::MayBegin => {}
            Phase::Began | Phase::Changed => self.swipe = Some((horizontal, progress)),
            Phase::Cancelled => self.swipe = None,
            Phase::Ended => {
                // Si el evento final no trae recorrido, vale el último visto.
                let seen = self.swipe.take().filter(|(h, _)| *h == horizontal).map_or(0.0, |(_, p)| p);
                let progress = if progress != 0.0 { progress } else { seen };
                if logic::swipe_completes(progress, velocity) {
                    self.action(logic::swipe_action(horizontal, progress), true);
                }
            }
        }
    }

    fn action(&mut self, action: Action, down: bool) {
        match action {
            Action::Nothing | Action::TogglePause | Action::Draw => {} // TogglePause y Draw los gestiona la app
            Action::Mouse(button) => self.backend.send(&[Input::Button { button, down }]),
            // El resto se dispara al pulsar; al soltar no se hace nada.
            _ if !down => {}
            other => {
                if let Some(chord) = logic::chord_for(other) {
                    let keys: Vec<Input> = logic::strokes(chord).into_iter().map(Input::Key).collect();
                    self.backend.send(&keys);
                }
            }
        }
    }
}

impl<B: Backend> Drop for Driver<B> {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Coordenada de `Out` → píxel entero.
fn px(v: f64) -> i32 {
    v.round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::Keys;

    /// Lo que el backend de mentira apunta.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Sent {
        In(Input),
        Pen(PenFrame),
    }

    /// Backend de mentira: una pantalla de 1920×1080 y un puntero que se
    /// mueve cuando se lo piden, como haría Windows.
    struct Fake {
        log: Vec<Sent>,
        cursor: (i32, i32),
        screen: VirtualScreen,
        has_pen: bool,
        pen_works: bool,
    }

    impl Fake {
        fn new(has_pen: bool) -> Self {
            Fake { log: Vec::new(), cursor: (100, 100), screen: VirtualScreen { x: 0, y: 0, w: 1920, h: 1080 }, has_pen, pen_works: true }
        }
    }

    impl Backend for Fake {
        fn cursor(&mut self) -> Option<(i32, i32)> {
            Some(self.cursor)
        }
        fn virtual_screen(&mut self) -> VirtualScreen {
            self.screen
        }
        fn send(&mut self, inputs: &[Input]) {
            for i in inputs {
                if let Input::MoveAbs { nx, ny } = *i {
                    // La misma cuenta que hace Windows.
                    let s = self.screen;
                    self.cursor = (((nx as i64 * s.w as i64) >> 16) as i32 + s.x, ((ny as i64 * s.h as i64) >> 16) as i32 + s.y);
                }
                self.log.push(Sent::In(*i));
            }
        }
        fn has_pen(&self) -> bool {
            self.has_pen
        }
        fn pen(&mut self, frame: &PenFrame) -> bool {
            if self.pen_works {
                self.log.push(Sent::Pen(*frame));
            }
            self.pen_works
        }
    }

    fn driver(has_pen: bool) -> Driver<Fake> {
        Driver::new(Fake::new(has_pen), Options::default())
    }

    fn take(d: &mut Driver<Fake>) -> Vec<Sent> {
        std::mem::take(&mut d.backend_mut().log)
    }

    fn inputs(d: &mut Driver<Fake>) -> Vec<Input> {
        take(d).into_iter().filter_map(|s| if let Sent::In(i) = s { Some(i) } else { None }).collect()
    }

    fn key(vk: u16, down: bool) -> Input {
        Input::Key(KeyStroke::new(vk, down))
    }

    #[test]
    fn pen_stroke_uses_real_pen_with_pressure() {
        let mut d = driver(true);
        assert!(d.pen_is_native());
        let tap = |down, pressure| Out::PenButton { button: MouseButton::Left, down, x: 300.4, y: 200.6, pressure, eraser: false, buttons: down as u8 };
        for o in [
            Out::PenProximity { entering: true, eraser: false },
            Out::PenMove { x: 300.4, y: 200.6, pressure: 0.0, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 0 },
            tap(true, 0.5),
            Out::PenMove { x: 310.0, y: 205.0, pressure: 0.75, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 1 },
            tap(false, 0.0),
            Out::PenProximity { entering: false, eraser: false },
        ] {
            d.post(&o);
        }
        let log = take(&mut d);
        let frames: Vec<PenFrame> = log.iter().map(|s| if let Sent::Pen(f) = s { *f } else { panic!("no debe haber ratón: {s:?}") }).collect();
        use PenPhase::*;
        assert_eq!(frames.iter().map(|f| f.phase).collect::<Vec<_>>(), [Hover, Down, Contact, Up]);
        assert_eq!((frames[0].x, frames[0].y), (300, 201));
        assert_eq!(frames.iter().map(|f| f.pressure).collect::<Vec<_>>(), [0, 512, 768, 0]);
    }

    #[test]
    fn pen_without_synthetic_device_is_an_absolute_mouse() {
        let mut d = driver(false);
        assert!(!d.pen_is_native());
        d.post(&Out::PenMove { x: 960.0, y: 540.0, pressure: 0.0, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 0 });
        d.post(&Out::PenButton { button: MouseButton::Left, down: true, x: 960.0, y: 540.0, pressure: 0.5, eraser: false, buttons: 1 });
        let log = inputs(&mut d);
        assert!(matches!(log[0], Input::MoveAbs { .. }));
        assert!(matches!(log[1], Input::MoveAbs { .. }));
        assert_eq!(log[2], Input::Button { button: MouseButton::Left, down: true });
        // El puntero ha acabado justo donde decía el lápiz.
        assert_eq!(d.backend_mut().cursor, (960, 540));
    }

    #[test]
    fn pen_gives_up_if_injection_never_works() {
        let mut d = driver(true);
        d.backend_mut().pen_works = false;
        let mv = Out::PenMove { x: 5.0, y: 5.0, pressure: 0.0, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 0 };
        for _ in 0..3 {
            d.post(&mv);
        }
        assert!(!d.pen_is_native());
        d.post(&mv);
        assert!(matches!(inputs(&mut d)[..], [Input::MoveAbs { .. }]));

        // Si ha funcionado alguna vez, un fallo suelto no cambia de plan.
        let mut d = driver(true);
        d.post(&mv);
        d.backend_mut().pen_works = false;
        for _ in 0..10 {
            d.post(&mv);
        }
        assert!(d.pen_is_native());
    }

    #[test]
    fn keep_alive_repeats_a_still_pen() {
        let mut d = driver(true);
        d.keep_alive(); // sin lápiz no hace nada
        assert!(take(&mut d).is_empty());
        d.post(&Out::PenMove { x: 5.0, y: 6.0, pressure: 0.0, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 0 });
        d.post(&Out::PenButton { button: MouseButton::Left, down: true, x: 5.0, y: 6.0, pressure: 0.25, eraser: false, buttons: 1 });
        take(&mut d);
        let now = Instant::now();
        d.keep_alive_at(now); // demasiado pronto
        assert!(take(&mut d).is_empty());
        d.keep_alive_at(now + Duration::from_millis(80));
        let log = take(&mut d);
        let [Sent::Pen(f)] = log[..] else { panic!("{log:?}") };
        assert_eq!((f.phase, f.x, f.y, f.pressure), (PenPhase::Contact, 5, 6, 256));
        // Al salir de rango ya no se repite nada.
        d.post(&Out::PenProximity { entering: false, eraser: false });
        take(&mut d);
        d.keep_alive_at(now + Duration::from_secs(5));
        assert!(take(&mut d).is_empty());
    }

    #[test]
    fn relative_move_accumulates_fractions_and_uses_absolute_position() {
        let mut d = driver(true);
        d.post(&Out::MoveRel { dx: 0.4, dy: 0.0, buttons: 0 });
        d.post(&Out::MoveRel { dx: 0.4, dy: 0.0, buttons: 0 });
        assert!(take(&mut d).is_empty(), "menos de un píxel no mueve nada");
        d.post(&Out::MoveRel { dx: 0.4, dy: -2.0, buttons: 0 });
        assert_eq!(d.backend_mut().cursor, (101, 98));
        assert!(matches!(inputs(&mut d)[..], [Input::MoveAbs { .. }]));
        // Muchos pasos pequeños suman exactamente lo esperado (sin deriva).
        for _ in 0..100 {
            d.post(&Out::MoveRel { dx: 2.5, dy: 1.25, buttons: 1 });
        }
        assert_eq!(d.backend_mut().cursor, (351, 223));
        // No se sale de la pantalla.
        d.post(&Out::MoveRel { dx: -9999.0, dy: 9999.0, buttons: 0 });
        assert_eq!(d.backend_mut().cursor, (0, 1079));
    }

    #[test]
    fn buttons_and_mouse_actions() {
        let mut d = driver(true);
        d.post(&Out::Button { button: MouseButton::Left, down: true, clicks: 2 });
        d.post(&Out::Button { button: MouseButton::Left, down: false, clicks: 2 });
        d.post(&Out::Action { action: Action::Mouse(MouseButton::Back), down: true });
        d.post(&Out::Action { action: Action::Mouse(MouseButton::Back), down: false });
        assert_eq!(
            inputs(&mut d),
            [
                Input::Button { button: MouseButton::Left, down: true },
                Input::Button { button: MouseButton::Left, down: false },
                Input::Button { button: MouseButton::Back, down: true },
                Input::Button { button: MouseButton::Back, down: false },
            ]
        );
    }

    #[test]
    fn scroll_becomes_fine_wheel_units() {
        let mut d = driver(true);
        let s = |dx, dy, phase, momentum| Out::Scroll { dx, dy, phase, momentum };
        d.post(&s(0.0, 0.0, Some(Phase::MayBegin), Momentum::None));
        d.post(&s(0.0, 0.2, Some(Phase::Began), Momentum::None)); // 0,48 unidades: aún nada
        assert!(take(&mut d).is_empty());
        d.post(&s(0.0, 0.3, Some(Phase::Changed), Momentum::None)); // 1,2 acumuladas
        assert_eq!(inputs(&mut d), [Input::Wheel(1)]);
        // 50 puntos hacia abajo ≈ un clic de rueda positivo (120 + 0,2 de resto).
        d.post(&s(0.0, 50.0, Some(Phase::Changed), Momentum::None));
        assert_eq!(inputs(&mut d), [Input::Wheel(120)]);
        d.post(&s(0.0, 0.0, Some(Phase::Ended), Momentum::None));
        // La inercia llega sin fase y sigue igual; hacia arriba es negativo.
        d.post(&s(0.0, -10.0, None, Momentum::Began));
        assert_eq!(inputs(&mut d), [Input::Wheel(-23)]);
        // Horizontal: contenido a la derecha = HWHEEL negativo.
        d.post(&s(25.0, 0.0, Some(Phase::Began), Momentum::None));
        assert_eq!(inputs(&mut d), [Input::HWheel(-60)]);
        d.post(&s(-25.0, 0.0, Some(Phase::Changed), Momentum::None));
        assert_eq!(inputs(&mut d), [Input::HWheel(60)]);
    }

    #[test]
    fn scroll_in_whole_notches_for_old_apps() {
        let mut d = Driver::new(Fake::new(true), Options { wheel_step: 120, ..Options::default() });
        let s = |dy| Out::Scroll { dx: 0.0, dy, phase: Some(Phase::Changed), momentum: Momentum::None };
        d.post(&s(30.0));
        assert!(take(&mut d).is_empty());
        d.post(&s(30.0));
        assert_eq!(inputs(&mut d), [Input::Wheel(120)]);
        d.post(&s(100.0));
        assert_eq!(inputs(&mut d), [Input::Wheel(240)]);
    }

    #[test]
    fn pinch_is_ctrl_wheel_and_ctrl_is_always_released() {
        let mut d = driver(true);
        let m = |delta, phase| Out::Magnify { delta, phase };
        d.post(&m(0.0, Phase::MayBegin));
        d.post(&m(0.04, Phase::Began));
        assert!(take(&mut d).is_empty(), "sin llegar al 10 % no se toca el teclado");
        d.post(&m(0.07, Phase::Changed));
        assert_eq!(inputs(&mut d), [key(logic::VK_CONTROL, true), Input::Wheel(120)]);
        d.post(&m(0.25, Phase::Changed)); // 0,01 + 0,25 = 2 clics y sobra
        assert_eq!(inputs(&mut d), [Input::Wheel(240)]);
        d.post(&m(-0.2, Phase::Changed)); // alejar
        assert_eq!(inputs(&mut d), [Input::Wheel(-120)]);
        d.post(&m(0.0, Phase::Ended));
        assert_eq!(inputs(&mut d), [key(logic::VK_CONTROL, false)]);

        // Cancelado: también se suelta.
        d.post(&m(0.35, Phase::Began));
        d.post(&m(0.0, Phase::Cancelled));
        assert_eq!(inputs(&mut d), [key(logic::VK_CONTROL, true), Input::Wheel(360), key(logic::VK_CONTROL, false)]);

        // Si llega otra cosa a mitad del pellizco, Ctrl se suelta antes.
        d.post(&m(0.1, Phase::Began));
        d.post(&Out::Button { button: MouseButton::Left, down: true, clicks: 1 });
        assert_eq!(inputs(&mut d), [key(logic::VK_CONTROL, true), Input::Wheel(120), key(logic::VK_CONTROL, false), Input::Button { button: MouseButton::Left, down: true }]);
        d.post(&m(0.0, Phase::Ended));
        assert!(take(&mut d).is_empty());

        // Y si se destruye el traductor con Ctrl pulsado, se suelta.
        d.post(&m(0.1, Phase::Began));
        take(&mut d);
        d.release_all();
        assert_eq!(inputs(&mut d), [key(logic::VK_CONTROL, false)]);
    }

    #[test]
    fn rotate_is_ignored() {
        let mut d = driver(true);
        d.post(&Out::Rotate { degrees: 12.0, phase: Phase::Changed });
        assert!(take(&mut d).is_empty());
    }

    #[test]
    fn three_finger_swipes() {
        use logic::{VK_CONTROL, VK_LEFT, VK_LWIN, VK_RIGHT, VK_TAB};
        let swipe = |d: &mut Driver<Fake>, horizontal, progress: f64, velocity, last| {
            d.post(&Out::DockSwipe { horizontal, progress: progress * 0.1, velocity: 0.0, phase: Phase::Began });
            d.post(&Out::DockSwipe { horizontal, progress, velocity: 0.0, phase: Phase::Changed });
            d.post(&Out::DockSwipe { horizontal, progress, velocity, phase: last });
            inputs(d)
        };
        let mut d = driver(true);
        // Dedos a la izquierda: escritorio de la derecha (Win+Ctrl+→).
        assert_eq!(
            swipe(&mut d, true, -0.7, 0.0, Phase::Ended),
            [key(VK_LWIN, true), key(VK_CONTROL, true), key(VK_RIGHT, true), key(VK_RIGHT, false), key(VK_CONTROL, false), key(VK_LWIN, false)]
        );
        // Dedos a la derecha: escritorio de la izquierda.
        assert_eq!(swipe(&mut d, true, 0.7, 0.0, Phase::Ended)[2], key(VK_LEFT, true));
        // Arriba: Vista de tareas (Win+Tab). Abajo: escritorio (Win+D).
        assert_eq!(swipe(&mut d, false, -0.7, 0.0, Phase::Ended), [key(VK_LWIN, true), key(VK_TAB, true), key(VK_TAB, false), key(VK_LWIN, false)]);
        assert_eq!(swipe(&mut d, false, 0.7, 0.0, Phase::Ended)[1], key(0x44, true));
        // Corto y lento: nada. Corto con latigazo: sí. Cancelado: nada.
        assert!(swipe(&mut d, true, -0.2, 0.0, Phase::Ended).is_empty());
        assert_eq!(swipe(&mut d, true, -0.2, -2.0, Phase::Ended).len(), 6);
        assert!(swipe(&mut d, true, -0.9, -3.0, Phase::Cancelled).is_empty());
        // Si el final llega con progreso 0, vale el último visto.
        d.post(&Out::DockSwipe { horizontal: true, progress: -0.8, velocity: 0.0, phase: Phase::Changed });
        d.post(&Out::DockSwipe { horizontal: true, progress: 0.0, velocity: 0.0, phase: Phase::Ended });
        assert_eq!(inputs(&mut d).len(), 6);
        // Un final suelto, sin gesto antes, no hace nada.
        d.post(&Out::DockSwipe { horizontal: true, progress: 0.0, velocity: -5.0, phase: Phase::Ended });
        assert!(take(&mut d).is_empty());
    }

    #[test]
    fn named_actions_fire_on_press_only() {
        let mut d = driver(true);
        d.post(&Out::Action { action: Action::Undo, down: true });
        assert_eq!(inputs(&mut d), [key(logic::VK_CONTROL, true), key(0x5A, true), key(0x5A, false), key(logic::VK_CONTROL, false)]);
        d.post(&Out::Action { action: Action::Undo, down: false });
        d.post(&Out::Action { action: Action::TogglePause, down: true });
        d.post(&Out::Action { action: Action::Nothing, down: true });
        assert!(take(&mut d).is_empty());
        // Atajo guardado con códigos de Mac: ⌘⇧Z → Ctrl+Mayús+Z.
        let keys = Keys { key: 6, cmd: true, shift: true, alt: false, ctrl: false };
        d.post(&Out::Action { action: Action::Keys(keys), down: true });
        let vks: Vec<u16> = inputs(&mut d).iter().map(|i| if let Input::Key(k) = i { k.vk } else { 0 }).collect();
        assert_eq!(vks, [logic::VK_CONTROL, logic::VK_SHIFT, 0x5A, 0x5A, logic::VK_SHIFT, logic::VK_CONTROL]);
        // Tecla sin traducción: nada.
        d.post(&Out::Action { action: Action::Keys(Keys { key: 999, ..Default::default() }), down: true });
        assert!(take(&mut d).is_empty());
        // Launchpad = tecla Windows sola.
        d.post(&Out::Action { action: Action::Launchpad, down: true });
        assert_eq!(inputs(&mut d), [key(logic::VK_LWIN, true), key(logic::VK_LWIN, false)]);
    }
}
