//! Lo que el controlador quiere que ocurra en macOS.
//!
//! El núcleo (lápiz, táctil, botones) no sabe nada de macOS: solo produce una
//! lista de [`Out`]. La capa `mac::inject` convierte cada `Out` en eventos
//! reales (`CGEvent`). Así la lógica se puede probar con tests sin tocar el
//! sistema, y la parte de macOS queda pequeña y separada.

use serde::{Deserialize, Serialize};

/// Botón del ratón.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    /// Botón 4 (atrás en los navegadores).
    Back,
    /// Botón 5 (adelante).
    Forward,
}

impl MouseButton {
    /// Número de botón de macOS (0 izquierdo, 1 derecho, 2 central…).
    pub fn number(self) -> u32 {
        match self {
            MouseButton::Left => 0,
            MouseButton::Right => 1,
            MouseButton::Middle => 2,
            MouseButton::Back => 3,
            MouseButton::Forward => 4,
        }
    }
    /// Bit en la máscara de botones pulsados.
    pub fn bit(self) -> u8 {
        1 << self.number()
    }
}

/// Fase de un gesto continuo (como `NSEvent.phase`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Se acaban de apoyar los dedos (`mayBegin` en scroll).
    MayBegin,
    Began,
    Changed,
    Ended,
    Cancelled,
}

/// Fase de la inercia ("momentum") del scroll, como la del trackpad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Momentum {
    /// Scroll con los dedos apoyados.
    None,
    Began,
    Continue,
    Ended,
}

/// Una orden de alto nivel (configurable en botones y gestos).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Action {
    #[default]
    Nothing,
    /// Mantener pulsado un botón del ratón mientras el botón físico esté pulsado.
    Mouse(MouseButton),
    /// Atajo de teclado: código de tecla virtual de macOS (`kVK_…`) y modificadores.
    Keys(Keys),
    MissionControl,
    AppExpose,
    ShowDesktop,
    Launchpad,
    /// Escritorio (Space) de la izquierda / derecha.
    SpaceLeft,
    SpaceRight,
    NotificationCenter,
    Undo,
    Redo,
    Copy,
    Paste,
    /// Atrás / adelante (navegador, Finder): ⌘[ y ⌘].
    Back,
    Forward,
    /// Acercar / alejar con ⌘+ y ⌘−.
    ZoomIn,
    ZoomOut,
    /// Pausar o reanudar el controlador.
    TogglePause,
    /// Entrar o salir del modo «pintar en pantalla» (ver `annotate`).
    Draw,
}

/// Un botón que, en el modo «pintar en pantalla», cambia de función (ver
/// `annotate`): se manda tal cual y allí se decide qué hace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawKey {
    /// Botón de la tableta (0 = botón 1…).
    Tablet(u8),
    /// Botón lateral inferior del lápiz (el más cercano a la punta).
    PenLower,
    /// Botón lateral superior del lápiz.
    PenUpper,
}

/// Atajo de teclado.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Keys {
    /// Código de tecla virtual de macOS (p. ej. 6 = Z, 49 = espacio).
    pub key: u16,
    pub cmd: bool,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Action {
    /// Todas las acciones que se pueden elegir en los menús (sin `Keys`, que se
    /// edita aparte en el JSON de ajustes).
    pub const CHOICES: [Action; 21] = [
        Action::Nothing,
        Action::Draw,
        Action::Mouse(MouseButton::Left),
        Action::Mouse(MouseButton::Right),
        Action::Mouse(MouseButton::Middle),
        Action::Mouse(MouseButton::Back),
        Action::Mouse(MouseButton::Forward),
        Action::MissionControl,
        Action::AppExpose,
        Action::ShowDesktop,
        Action::Launchpad,
        Action::SpaceLeft,
        Action::SpaceRight,
        Action::NotificationCenter,
        Action::Undo,
        Action::Redo,
        Action::Copy,
        Action::Paste,
        Action::Back,
        Action::Forward,
        Action::TogglePause,
    ];

    pub fn label(self) -> String {
        match self {
            Action::Nothing => "Nada".into(),
            Action::Mouse(MouseButton::Left) => "Clic".into(),
            Action::Mouse(MouseButton::Right) => "Clic derecho".into(),
            Action::Mouse(MouseButton::Middle) => "Clic central".into(),
            Action::Mouse(MouseButton::Back) => "Botón 4 (atrás)".into(),
            Action::Mouse(MouseButton::Forward) => "Botón 5 (adelante)".into(),
            Action::Keys(k) => format!("Atajo (tecla {})", k.key),
            Action::MissionControl => os("Mission Control", "Vista de tareas (Win+Tab)"),
            Action::AppExpose => os("Ventanas de la app (App Exposé)", "Vista de tareas (Win+Tab)"),
            Action::ShowDesktop => os("Mostrar escritorio", "Mostrar escritorio (Win+D)"),
            Action::Launchpad => os("Launchpad / Apps", "Menú Inicio"),
            Action::SpaceLeft => "Escritorio de la izquierda".into(),
            Action::SpaceRight => "Escritorio de la derecha".into(),
            Action::NotificationCenter => os("Centro de notificaciones", "Notificaciones (Win+N)"),
            Action::Undo => os("Deshacer (⌘Z)", "Deshacer (Ctrl+Z)"),
            Action::Redo => os("Rehacer (⇧⌘Z)", "Rehacer (Ctrl+Y)"),
            Action::Copy => os("Copiar (⌘C)", "Copiar (Ctrl+C)"),
            Action::Paste => os("Pegar (⌘V)", "Pegar (Ctrl+V)"),
            Action::Back => os("Atrás (⌘[)", "Atrás (Alt+←)"),
            Action::Forward => os("Adelante (⌘])", "Adelante (Alt+→)"),
            Action::ZoomIn => os("Acercar (⌘+)", "Acercar (Ctrl++)"),
            Action::ZoomOut => os("Alejar (⌘−)", "Alejar (Ctrl+−)"),
            Action::TogglePause => "Pausar / reanudar el controlador".into(),
            Action::Draw => "Pintar en pantalla (entrar / salir)".into(),
        }
    }
}

/// El nombre que corresponde al sistema para el que se compila.
fn os(mac: &str, windows: &str) -> String {
    if cfg!(windows) { windows.into() } else { mac.into() }
}

/// Un evento para el sistema (macOS o Windows). En Windows las coordenadas
/// son píxeles del escritorio virtual (la app es "DPI-aware"). Las coordenadas absolutas están en puntos globales de
/// pantalla (origen arriba a la izquierda de la pantalla principal, como
/// `CGEvent`); las relativas, en puntos.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Out {
    // ---------- Lápiz ----------
    /// El lápiz entra en rango (`entering`) o sale. Se manda como evento de
    /// proximidad de tableta para que las apps de dibujo sepan qué punta es.
    PenProximity { entering: bool, eraser: bool },
    /// Posición del lápiz. `buttons` = máscara de botones del ratón pulsados
    /// (`MouseButton::bit`): con alguno pulsado es un arrastre.
    PenMove { x: f64, y: f64, pressure: f32, tilt_x: f32, tilt_y: f32, eraser: bool, buttons: u8 },
    /// Un botón del ratón cambia de estado por el lápiz (punta o botón lateral).
    PenButton { button: MouseButton, down: bool, x: f64, y: f64, pressure: f32, eraser: bool, buttons: u8 },

    // ---------- Táctil ----------
    /// Mover el puntero (relativo, ya con aceleración). `buttons` como en `PenMove`.
    MoveRel { dx: f64, dy: f64, buttons: u8 },
    /// Pulsar o soltar un botón donde esté el puntero. `clicks` = 1, 2 (doble clic)…
    Button { button: MouseButton, down: bool, clicks: u8 },
    /// Desplazamiento suave en puntos (positivo = contenido hacia abajo/derecha,
    /// como `scrollingDeltaY`). Con dedos apoyados `phase` es `Some` y
    /// `momentum` es `None`; en la inercia, `phase` es `None`.
    Scroll { dx: f64, dy: f64, phase: Option<Phase>, momentum: Momentum },
    /// Pellizcar: `delta` es el cambio relativo de escala (0.01 = +1 %).
    Magnify { delta: f64, phase: Phase },
    /// Girar con dos dedos: grados (positivo = antihorario, como `NSEvent.rotation`).
    Rotate { degrees: f64, phase: Phase },
    /// Deslizar con 3/4 dedos como el trackpad (escritorios y Mission Control).
    /// `progress` es el recorrido acumulado (1.0 ≈ un escritorio entero en
    /// horizontal); `velocity` en unidades de progreso por segundo al terminar.
    DockSwipe { horizontal: bool, progress: f64, velocity: f64, phase: Phase },
    /// Acción con nombre (atajos, Mission Control…). `down` sirve para las que
    /// se mantienen (`Action::Mouse`); las demás se disparan al pulsar.
    Action { action: Action, down: bool },
    /// Un botón en el modo pintar (no llega al sistema).
    DrawKey { key: DrawKey, down: bool },
}
