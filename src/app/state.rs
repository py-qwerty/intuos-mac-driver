//! El "pegamento" de la aplicación: el estado que comparten los hilos y el
//! hilo del motor.
//!
//! Hay tres clases de hilos:
//! - el **principal** (interfaz): icono de la barra de menús, ventana de
//!   Ajustes y un temporizador que vigila permisos, pantallas y si Pizarra
//!   tiene el foco;
//! - los dos **lectores USB** (`mac::device`), que mandan paquetes por un canal;
//! - el **motor** (aquí): recibe los paquetes, los pasa por [`Engine`] e
//!   inyecta el resultado en macOS con [`Injector`].
//!
//! Todos se hablan a través de [`Shared`]. Se usan "atómicos" (variables que
//! se pueden leer y escribir desde varios hilos sin candado) para los datos
//! simples, y `Mutex` para los ajustes.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::annotate::{Annotator, Ink};
use crate::config::{Config, ScreenChoice};
use crate::engine::Engine;
use crate::geometry::Rect;
use crate::app::device::{Control, Packet, Status};
use crate::platform::{Injector, overlay};
use crate::output::{Action, Out};
use crate::protocol::{self, Contacts};

/// Cada cuánto se despierta el motor aunque no lleguen paquetes (inercia del
/// scroll, toques pendientes…). 8 ms ≈ 120 veces por segundo.
const TICK: Duration = Duration::from_millis(8);

/// Las pantallas conectadas, en puntos globales.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Screens {
    /// La principal (la de la barra de menús).
    pub main: Rect,
    /// Todas, en el orden que da macOS (la principal es la primera).
    pub all: Vec<Rect>,
}

impl Screens {
    /// Pantalla en la que va la barra del modo pintar: la del lápiz o, si el
    /// lápiz cubre todas, la principal.
    pub fn toolbar_screen(&self, choice: ScreenChoice) -> Rect {
        match choice {
            ScreenChoice::All => self.main,
            c => self.rect_for(c),
        }
    }

    /// Rectángulo que recibe el lápiz según lo elegido en Ajustes.
    pub fn rect_for(&self, choice: ScreenChoice) -> Rect {
        match choice {
            ScreenChoice::Main => self.main,
            ScreenChoice::All => self.all.iter().copied().reduce(Rect::union).unwrap_or(self.main),
            // Si esa pantalla ya no está (se desenchufó), se usa la principal.
            ScreenChoice::Index(i) => self.all.get(i as usize).copied().unwrap_or(self.main),
        }
    }
}

/// Lo que se ve "en vivo" en la ventana de Ajustes. Lo escribe el motor.
#[derive(Default)]
pub struct Live {
    /// ¿Está el lápiz cerca de la tableta?
    pub pen_near: AtomicBool,
    /// Dedos apoyados ahora mismo.
    pub fingers: AtomicU8,
    /// Botones de la tableta pulsados ahora (bit 0 = botón 1…).
    pub buttons: AtomicU8,
}

/// Por qué (no) está funcionando el controlador. Es lo que dice el menú.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    NoPermission,
    Paused,
    YieldedToPizarra,
    Searching,
    Busy,
    Connected,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::NoPermission => "Falta el permiso de Accesibilidad",
            State::Paused => "En pausa",
            State::YieldedToPizarra => "Cedida a Pizarra",
            State::Searching => "Buscando la tableta…",
            State::Busy => "Tableta ocupada por otra app",
            State::Connected => "Tableta conectada",
        }
    }
}

/// Estado compartido por todos los hilos.
pub struct Shared {
    /// Manda sobre los hilos lectores (coger o soltar la tableta).
    pub control: Arc<Control>,
    cfg: Mutex<Config>,
    screens: Mutex<Screens>,
    /// Sube cada vez que cambian los ajustes o las pantallas: así el motor
    /// sabe que tiene que volver a leerlos sin mirar el candado cada vez.
    version: AtomicU64,
    /// Hay ajustes sin guardar en disco.
    dirty: AtomicBool,
    /// macOS nos deja inyectar eventos (permiso de Accesibilidad).
    pub trusted: AtomicBool,
    /// La app Pizarra está en primer plano (tiene el foco).
    pub pizarra: AtomicBool,
    quit: AtomicBool,
    engine_done: AtomicBool,
    pub live: Live,
    /// Modo «pintar en pantalla»: si está activo y los trazos (los pinta
    /// `platform::overlay`).
    pub ink: Mutex<Ink>,
    /// La ventana de Ajustes está a la vista.
    pub window_visible: AtomicBool,
    /// ¿Está activado «Abrir al iniciar sesión»? (lo refresca el hilo principal)
    pub login_item: AtomicBool,
    /// Aviso para enseñar en la ventana (p. ej. un error al registrar el
    /// inicio de sesión).
    pub notice: Mutex<Option<String>>,
    /// Para pedir a egui que repinte desde otros hilos.
    pub ctx: OnceLock<eframe::egui::Context>,
    /// Modo de pruebas: no se abre la tableta ni se inyecta nada.
    pub no_tablet: bool,
    /// Modo de demostración: además, se hace como si hubiera permiso de
    /// Accesibilidad (para ver la ventana de Ajustes sin tocar el sistema).
    pub demo: bool,
}

impl Shared {
    pub fn new(cfg: Config, screens: Screens, no_tablet: bool, demo: bool) -> Arc<Self> {
        let mut ink = Ink::default();
        ink.apply_config(&cfg.draw);
        ink.set_toolbar_screen(screens.toolbar_screen(cfg.pen.screen));
        ink.set_scale(crate::platform::sys::ui_scale());
        Arc::new(Self {
            // Empieza sin querer la tableta: el motor la pide cuando toca.
            control: Control::new(false),
            cfg: Mutex::new(cfg),
            screens: Mutex::new(screens),
            version: AtomicU64::new(0),
            dirty: AtomicBool::new(false),
            trusted: AtomicBool::new(false),
            pizarra: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            engine_done: AtomicBool::new(false),
            live: Live::default(),
            ink: Mutex::new(ink),
            window_visible: AtomicBool::new(false),
            login_item: AtomicBool::new(false),
            notice: Mutex::new(None),
            ctx: OnceLock::new(),
            no_tablet: no_tablet || demo,
            demo,
        })
    }

    /// Copia de los ajustes actuales.
    pub fn config(&self) -> Config {
        self.cfg.lock().unwrap().clone()
    }

    /// Cambia los ajustes: el motor los aplica enseguida y se guardan en
    /// disco un momento después (ver [`Shared::save_if_dirty`]).
    pub fn set_config(&self, cfg: Config) {
        let mut cur = self.cfg.lock().unwrap();
        if *cur != cfg {
            *cur = cfg;
            self.dirty.store(true, Ordering::SeqCst);
            self.version.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Cambia un solo ajuste sin pisar el resto.
    pub fn update_config(&self, change: impl FnOnce(&mut Config)) {
        let mut cfg = self.config();
        change(&mut cfg);
        self.set_config(cfg);
    }

    pub fn paused(&self) -> bool {
        self.cfg.lock().unwrap().paused
    }

    pub fn set_paused(&self, paused: bool) {
        self.update_config(|c| c.paused = paused);
    }

    /// ¿Está activo el modo «pintar en pantalla»?
    pub fn drawing(&self) -> bool {
        self.ink.lock().unwrap().visible()
    }

    /// Entra o sale del modo «pintar en pantalla» (solo si el controlador
    /// está funcionando: sin él no llegarían los trazos). Se puede llamar
    /// desde cualquier hilo.
    pub fn toggle_drawing(&self) {
        {
            let mut ink = self.ink.lock().unwrap();
            if ink.visible() || self.should_run() {
                ink.toggle();
            }
        }
        overlay::wake();
    }

    /// Guarda los ajustes si han cambiado. Se llama cada poco desde el hilo
    /// principal (no en cada cambio, para no escribir el fichero 60 veces por
    /// segundo mientras se arrastra un deslizador).
    pub fn save_if_dirty(&self) {
        if self.dirty.swap(false, Ordering::SeqCst)
            && let Err(e) = self.config().save()
        {
            eprintln!("No se han podido guardar los ajustes: {e}");
        }
    }

    pub fn screens(&self) -> Screens {
        self.screens.lock().unwrap().clone()
    }

    pub fn set_screens(&self, screens: Screens) {
        let mut cur = self.screens.lock().unwrap();
        if *cur != screens {
            *cur = screens;
            self.version.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// ¿Se está cediendo la tableta a Pizarra ahora mismo?
    pub fn yielding(&self) -> bool {
        self.pizarra.load(Ordering::SeqCst) && self.cfg.lock().unwrap().yield_to_pizarra
    }

    /// ¿Debe el controlador tener la tableta y mandar eventos?
    pub fn should_run(&self) -> bool {
        !self.no_tablet
            && !self.quit.load(Ordering::SeqCst)
            && self.trusted.load(Ordering::SeqCst)
            && !self.paused()
            && !self.yielding()
    }

    /// Estado para enseñar en el menú y en la ventana.
    pub fn state(&self) -> State {
        if !self.trusted.load(Ordering::SeqCst) {
            State::NoPermission
        } else if self.paused() {
            State::Paused
        } else if self.yielding() {
            State::YieldedToPizarra
        } else {
            match self.control.status() {
                Status::Active => State::Connected,
                Status::Busy => State::Busy,
                Status::Searching | Status::Released => State::Searching,
            }
        }
    }

    /// Pide a la ventana de Ajustes que se repinte (si está a la vista).
    pub fn repaint(&self) {
        if self.window_visible.load(Ordering::Relaxed)
            && let Some(ctx) = self.ctx.get()
        {
            ctx.request_repaint();
        }
    }

    /// Apagado ordenado: soltar botones, guardar ajustes y devolver la tableta
    /// a **modo ratón** (si no, se queda "muda" hasta desenchufarla).
    ///
    /// Se puede llamar desde cualquier hilo y varias veces: solo la primera
    /// hace el trabajo, y las demás esperan a que termine.
    pub fn shutdown(&self) {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            // ¿Tiene Pizarra la tableta? Hay que mirarlo antes de marcar `quit`.
            let pizarra_has_it = self.yielding() && self.control.status() == Status::Released;
            self.quit.store(true, Ordering::SeqCst);
            // El motor ve `quit`, suelta todo lo pulsado y avisa.
            let t0 = Instant::now();
            while !self.engine_done.load(Ordering::SeqCst) && t0.elapsed() < Duration::from_millis(500) {
                thread::sleep(Duration::from_millis(5));
            }
            self.save_if_dirty();
            // Si la tableta la tiene Pizarra, no es nuestra: no se toca.
            if !self.no_tablet && !pizarra_has_it {
                self.control.shutdown(Duration::from_millis(1500));
            }
        });
    }
}

/// Arranca el hilo del motor. `rx` es el canal por el que llegan los paquetes
/// de los lectores USB.
pub fn start_engine(shared: Arc<Shared>, rx: Receiver<Packet>) {
    thread::Builder::new()
        .name("motor".into())
        .spawn(move || engine_loop(&shared, rx))
        .expect("hilo del motor");
}

fn engine_loop(shared: &Shared, rx: Receiver<Packet>) {
    let mut cfg = shared.config();
    let mut version = shared.version.load(Ordering::SeqCst);
    let mut engine = Engine::new(cfg.clone(), shared.screens().rect_for(cfg.pen.screen));
    let mut injector = Injector::new();
    let mut annotator = Annotator::new();
    // Copia propia de los contactos, solo para contar dedos en la ventana.
    let mut contacts = Contacts::new();
    // ¿Tenemos la tableta ahora?
    let mut active = false;
    let mut was_connected = false;

    loop {
        // Esperar un paquete, pero no más de 8 ms.
        let packet = match rx.recv_timeout(TICK) {
            Ok(p) => Some(p),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                thread::sleep(TICK);
                None
            }
        };
        let now = shared.control.now();
        let mut outs: Vec<Out> = Vec::new();

        // 1. ¿Han cambiado los ajustes o las pantallas?
        let v = shared.version.load(Ordering::SeqCst);
        if v != version {
            version = v;
            let new = shared.config();
            // Si se apaga el lápiz o el táctil a mitad de un gesto, soltar.
            if (cfg.pen.enabled && !new.pen.enabled) || (cfg.touch.enabled && !new.touch.enabled) {
                outs.extend(engine.release_all(now));
            }
            let screens = shared.screens();
            engine.set_config(new.clone(), screens.rect_for(new.pen.screen));
            {
                let mut ink = shared.ink.lock().unwrap();
                if new.draw != cfg.draw {
                    ink.apply_config(&new.draw);
                }
                ink.set_toolbar_screen(screens.toolbar_screen(new.pen.screen));
                ink.set_scale(crate::platform::sys::ui_scale());
            }
            cfg = new;
        }

        // 2. ¿Toca coger o soltar la tableta? (pausa, Pizarra, permiso, salir)
        let want = shared.should_run();
        if want != active {
            active = want;
            if !want {
                outs.extend(engine.release_all(now));
                contacts.clear();
                // Sin tableta no se puede salir del modo pintar con el botón:
                // se sale ya (los trazos desaparecen).
                shared.ink.lock().unwrap().set_visible(false);
            }
            shared.control.set_reset_on_release(!shared.yielding());
            shared.control.set_wanted(want);
        }

        // 3. Si la tableta se desenchufa con algo pulsado, soltarlo.
        let connected = shared.control.status() == Status::Active;
        if was_connected && !connected && active {
            outs.extend(engine.release_all(now));
            contacts.clear();
        }
        was_connected = connected;

        // 4. El paquete (si lo hay) y el paso del tiempo. En el modo pintar
        //    los botones cambian de función.
        engine.set_drawing(shared.drawing());
        if active {
            if let Some(p) = &packet {
                outs.extend(engine.packet(p.iface, &p.data, p.t));
                if i32::from(p.iface) == protocol::TOUCH_INTERFACE {
                    protocol::parse_touch(&p.data, &mut contacts);
                }
            }
            outs.extend(engine.tick(now));
        }

        // 5. Mandar el resultado al sistema. La pausa y el modo pintar los
        //    gestiona la app; los eventos del lápiz pasan antes por el modo
        //    pintar, que se queda con los trazos.
        for out in &outs {
            match out {
                Out::Action { action: Action::TogglePause, down } => {
                    if *down {
                        shared.set_paused(!shared.paused());
                    }
                }
                Out::Action { action: Action::Draw, down } => {
                    if *down {
                        shared.ink.lock().unwrap().toggle();
                    }
                }
                other => {
                    let filtered = annotator.filter(other, &mut shared.ink.lock().unwrap(), now);
                    if let Some(o) = filtered {
                        injector.post(&o);
                    }
                }
            }
        }
        annotator.tick(&mut shared.ink.lock().unwrap(), now);
        // ¿Hay algo nuevo que pintar? Se avisa a la ventana de dibujo.
        if shared.ink.lock().unwrap().pending {
            overlay::wake();
        }
        // En Windows, un lápiz inyectado que deja de actualizarse se da por
        // perdido: el inyector reenvía su último estado de vez en cuando.
        #[cfg(windows)]
        injector.keep_alive();

        // 6. Datos en vivo para la ventana de Ajustes.
        let live = (
            active && engine.pen.is_near(),
            if active { contacts.len().min(255) as u8 } else { 0 },
            if active { engine.buttons.last_mask } else { 0 },
        );
        let changed = (shared.live.pen_near.swap(live.0, Ordering::Relaxed) != live.0)
            | (shared.live.fingers.swap(live.1, Ordering::Relaxed) != live.1)
            | (shared.live.buttons.swap(live.2, Ordering::Relaxed) != live.2);
        if changed {
            shared.repaint();
        }

        if shared.quit.load(Ordering::SeqCst) {
            // En el paso 2 ya se ha soltado todo (should_run es falso al salir).
            shared.engine_done.store(true, Ordering::SeqCst);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_choice() {
        let s = Screens {
            main: Rect::new(0.0, 0.0, 1440.0, 900.0),
            all: vec![Rect::new(0.0, 0.0, 1440.0, 900.0), Rect::new(1440.0, -180.0, 1920.0, 1080.0)],
        };
        assert_eq!(s.rect_for(ScreenChoice::Main), s.main);
        assert_eq!(s.rect_for(ScreenChoice::Index(1)), s.all[1]);
        // Una pantalla que ya no existe: se usa la principal.
        assert_eq!(s.rect_for(ScreenChoice::Index(7)), s.main);
        assert_eq!(s.rect_for(ScreenChoice::All), Rect::new(0.0, -180.0, 3360.0, 1080.0));
        // Sin lista de pantallas no hay que romperse.
        let empty = Screens { main: s.main, all: vec![] };
        assert_eq!(empty.rect_for(ScreenChoice::All), s.main);
    }

    #[test]
    fn state_follows_flags() {
        let shared = Shared::new(Config::default(), Screens::default(), true, false);
        assert_eq!(shared.state(), State::NoPermission);
        shared.trusted.store(true, Ordering::SeqCst);
        assert_eq!(shared.state(), State::Searching);
        shared.pizarra.store(true, Ordering::SeqCst);
        assert_eq!(shared.state(), State::YieldedToPizarra);
        // Si el usuario no quiere ceder la tableta, Pizarra no cuenta.
        shared.update_config(|c| c.yield_to_pizarra = false);
        assert_eq!(shared.state(), State::Searching);
        shared.set_paused(true);
        assert_eq!(shared.state(), State::Paused);
        // En modo de pruebas nunca se coge la tableta.
        shared.set_paused(false);
        assert!(!shared.should_run());
    }
}
