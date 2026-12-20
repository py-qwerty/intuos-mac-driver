//! Modo «pintar en pantalla»: dibujar encima de todo con el lápiz para
//! enseñar cosas (en una presentación, una clase, una videollamada…).
//!
//! Se entra y se sale con [`Action::Draw`](crate::output::Action::Draw)
//! (por defecto, el botón 1 de la tableta). Mientras dura:
//! - el lápiz sigue moviendo el puntero, pero la punta **no hace clic**: lo
//!   que se dibuja se guarda en [`Ink`];
//! - hay varias herramientas ([`Tool`]): lápiz, fluorescente, puntero láser
//!   (se desvanece solo), flecha y recuadro animado; además del foco, que
//!   oscurece todo menos un círculo alrededor del lápiz;
//! - los botones cambian de función ([`DrawKey`]):
//!   - lápiz: mantener el **inferior** dibuja flechas y el **superior** borra;
//!   - tableta: el **2** pasa al recuadro (y vuelve), el **3** cambia el
//!     grosor y el **4** deshace (mantenido, borra todo); el **1** sale;
//! - una barra de herramientas en pantalla, que se pulsa con el lápiz; desde
//!   ella también se hace una **captura** (se guarda y se copia).
//!
//! Aquí solo está la lógica (sin macOS ni Windows), con tests. Quien lo pinta
//! es `platform::overlay`, una ventana transparente que no recibe clics y que
//! lee [`Ink`]. Los tiempos (`t`) son segundos del reloj del motor.

use serde::{Deserialize, Serialize};

use crate::geometry::Rect;
use crate::output::{DrawKey, MouseButton, Out};

/// Radio (puntos) alrededor de la goma dentro del cual se borra algo.
pub const ERASER_RADIUS: f64 = 14.0;
/// Halo claro u oscuro alrededor de los trazos (puntos de más, en total).
pub const HALO: f64 = 3.0;
/// Margen extra al marcar la zona que hay que repintar.
const DIRTY_MARGIN: f64 = 4.0;
/// Dos puntos más cerca que esto (puntos) no hacen falta.
const MIN_STEP: f64 = 0.5;
/// Flechas y recuadros más pequeños que esto se descartan (un toque sin querer).
const MIN_SHAPE: f64 = 6.0;

/// Mantener el botón 4 este tiempo (s) borra todo en vez de deshacer.
pub const LONG_PRESS: f64 = 0.6;
/// Cada punto del láser se ve entero este tiempo (s)…
pub const LASER_LIFE: f64 = 0.9;
/// …y luego se desvanece en este otro.
pub const LASER_FADE: f64 = 0.5;
/// El recuadro recién hecho "late" (dos ondas) durante este tiempo (s).
pub const PULSE_SECS: f64 = 1.2;
/// Cuánto crece la onda del recuadro (puntos).
pub const PULSE_GROW: f64 = 18.0;
/// Tras cambiar algo, la barra se ve entera este tiempo (s).
pub const FLASH_SECS: f64 = 1.5;
/// Con el lápiz a menos de esto (puntos) de la barra, se ve entera.
const TOOLBAR_NEAR: f64 = 70.0;
/// Duración (s) del destello blanco al hacer una captura.
pub const SHUTTER_SECS: f64 = 0.35;
/// Opacidad de la barra en reposo, si se enseña siempre.
pub const TOOLBAR_IDLE_ALPHA: f64 = 0.35;

// ------------------------------------------------------------ Opciones

/// Grosor del trazo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StrokeSize {
    Fine,
    #[default]
    Medium,
    Thick,
}

impl StrokeSize {
    pub const ALL: [StrokeSize; 3] = [StrokeSize::Fine, StrokeSize::Medium, StrokeSize::Thick];

    pub fn next(self) -> Self {
        match self {
            StrokeSize::Fine => StrokeSize::Medium,
            StrokeSize::Medium => StrokeSize::Thick,
            StrokeSize::Thick => StrokeSize::Fine,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StrokeSize::Fine => "Fino",
            StrokeSize::Medium => "Medio",
            StrokeSize::Thick => "Grueso",
        }
    }

    /// Grosor del lápiz sin presión y con presión máxima.
    fn pen_range(self) -> (f64, f64) {
        match self {
            StrokeSize::Fine => (0.8, 2.5),
            StrokeSize::Medium => (2.0, 6.0),
            StrokeSize::Thick => (4.0, 11.0),
        }
    }

    /// Grosor de las flechas y los recuadros.
    pub fn line_width(self) -> f64 {
        match self {
            StrokeSize::Fine => 2.0,
            StrokeSize::Medium => 3.5,
            StrokeSize::Thick => 6.0,
        }
    }

    fn highlighter_width(self) -> f64 {
        match self {
            StrokeSize::Fine => 12.0,
            StrokeSize::Medium => 20.0,
            StrokeSize::Thick => 30.0,
        }
    }

    fn laser_width(self) -> f64 {
        match self {
            StrokeSize::Fine => 3.0,
            StrokeSize::Medium => 5.0,
            StrokeSize::Thick => 8.0,
        }
    }

    /// Radio del círculo iluminado del foco.
    pub fn spotlight_radius(self) -> f64 {
        match self {
            StrokeSize::Fine => 90.0,
            StrokeSize::Medium => 140.0,
            StrokeSize::Thick => 210.0,
        }
    }
}

/// Los colores, en sRGB (0..1).
pub const COLORS: [(f64, f64, f64); 4] = [
    (1.0, 0.231, 0.188),   // rojo
    (0.039, 0.518, 1.0),   // azul
    (0.188, 0.820, 0.345), // verde
    (1.0, 0.839, 0.039),   // amarillo
];
pub const COLOR_NAMES: [&str; 4] = ["Rojo", "Azul", "Verde", "Amarillo"];

/// ¿Va mejor un halo oscuro que uno blanco? (para los colores claros)
pub fn dark_halo(color: usize) -> bool {
    color == 3
}

/// Cuándo se ve la barra de herramientas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ToolbarMode {
    /// Siempre (tenue, salvo con el lápiz cerca o al cambiar algo).
    #[default]
    Always,
    /// Solo un momento al cambiar algo, o con el lápiz cerca de su sitio.
    OnChange,
}

impl ToolbarMode {
    pub fn label(self) -> &'static str {
        match self {
            ToolbarMode::Always => "Siempre (tenue si el lápiz está lejos)",
            ToolbarMode::OnChange => "Solo al cambiar algo o al acercar el lápiz",
        }
    }
}

/// Ajustes del modo pintar que se guardan (los valores con los que empieza).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DrawConfig {
    pub size: StrokeSize,
    pub color: usize,
    pub toolbar: ToolbarMode,
}

impl Default for DrawConfig {
    fn default() -> Self {
        Self { size: StrokeSize::Medium, color: 0, toolbar: ToolbarMode::Always }
    }
}

// ------------------------------------------------------------ Lo dibujado

/// Herramienta con la que dibuja la punta.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Pen,
    /// Rotulador fluorescente: ancho y semitransparente.
    Highlighter,
    /// Puntero láser: el trazo se desvanece solo.
    Laser,
    Arrow,
    /// Recuadro con el borde animado.
    Rect,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Pen => "Lápiz",
            Tool::Highlighter => "Fluorescente",
            Tool::Laser => "Puntero láser",
            Tool::Arrow => "Flecha",
            Tool::Rect => "Recuadro",
        }
    }
}

/// Un punto de un trazo, en puntos globales de pantalla.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkPoint {
    pub x: f64,
    pub y: f64,
    /// Grosor del trazo en este punto.
    pub width: f64,
    /// Cuándo se dibujó (para el láser).
    pub t: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Trazo a mano (lápiz, fluorescente o láser).
    Stroke(Vec<InkPoint>),
    Arrow { from: (f64, f64), to: (f64, f64) },
    Rect { a: (f64, f64), b: (f64, f64) },
}

/// Algo dibujado.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub shape: Shape,
    pub tool: Tool,
    /// Índice en [`COLORS`].
    pub color: usize,
    pub size: StrokeSize,
    /// Cuándo se terminó (`INFINITY` mientras se dibuja). El recuadro late
    /// justo después.
    pub done: f64,
    /// Escala de la pantalla (ver [`Ink::scale`]).
    pub scale: f64,
}

impl Item {
    /// Grosor de las líneas de flechas y recuadros.
    pub fn line_width(&self) -> f64 {
        self.size.line_width() * self.scale
    }

    /// Zona que ocupa en pantalla (con halo y, en el recuadro, la onda).
    pub fn bounds(&self) -> Rect {
        let (pts, extra): (Vec<(f64, f64)>, f64) = match &self.shape {
            Shape::Stroke(p) => {
                let w = p.iter().map(|p| p.width).fold(0.0, f64::max);
                // El láser tiene un resplandor de 3 veces el grosor.
                let w = if self.tool == Tool::Laser { w * 3.0 } else { w };
                (p.iter().map(|p| (p.x, p.y)).collect(), w / 2.0)
            }
            // La punta de la flecha es más ancha que la línea.
            Shape::Arrow { from, to } => (vec![*from, *to], arrow_head(self.line_width()).0),
            Shape::Rect { a, b } => (vec![*a, *b], self.line_width() / 2.0 + PULSE_GROW * self.scale),
        };
        let m = extra + (HALO + DIRTY_MARGIN) * self.scale;
        let x0 = pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min) - m;
        let y0 = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min) - m;
        let x1 = pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max) + m;
        let y1 = pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max) + m;
        if x0 > x1 { Rect::default() } else { Rect::new(x0, y0, x1 - x0, y1 - y0) }
    }

    /// ¿Lo toca la goma en (x, y)?
    fn hit(&self, x: f64, y: f64, r: f64) -> bool {
        match &self.shape {
            Shape::Stroke(p) => touches(p, x, y, r),
            Shape::Arrow { from, to } => segment_distance(*from, *to, x, y) <= r + self.line_width(),
            // Solo el borde: dentro del recuadro suele haber otras cosas.
            Shape::Rect { a, b } => {
                let (c, d) = ((a.0, b.1), (b.0, a.1));
                [(*a, c), (c, *b), (*b, d), (d, *a)]
                    .iter()
                    .any(|&(p, q)| segment_distance(p, q, x, y) <= r + self.line_width())
            }
        }
    }

    /// ¿Cambia con el tiempo? (láser que se desvanece, recuadro animado)
    pub fn animated(&self) -> bool {
        matches!(self.tool, Tool::Laser | Tool::Rect)
    }

    /// ¿Es demasiado pequeño para guardarlo? (flecha o recuadro de un toque)
    fn too_small(&self) -> bool {
        match &self.shape {
            Shape::Stroke(_) => false,
            Shape::Arrow { from, to } => (to.0 - from.0).hypot(to.1 - from.1) < MIN_SHAPE * self.scale,
            Shape::Rect { a, b } => {
                (b.0 - a.0).abs() < MIN_SHAPE * self.scale || (b.1 - a.1).abs() < MIN_SHAPE * self.scale
            }
        }
    }
}

/// Medidas de la punta de flecha para un grosor de línea: (largo, medio ancho).
pub fn arrow_head(width: f64) -> (f64, f64) {
    let len = (width * 4.5).max(14.0);
    (len, len * 0.55)
}

/// Opacidad (0..1) de un punto del láser en el instante `t`.
pub fn laser_alpha(point_t: f64, t: f64) -> f64 {
    1.0 - ((t - point_t - LASER_LIFE) / LASER_FADE).clamp(0.0, 1.0)
}

/// ¿Pasa el trazo a menos de `r` del punto? (se miran los segmentos, no solo
/// los puntos, para que un trazo rápido con puntos separados también cuente)
fn touches(stroke: &[InkPoint], x: f64, y: f64, r: f64) -> bool {
    match stroke {
        [] => false,
        [p] => (p.x - x).hypot(p.y - y) <= r + p.width / 2.0,
        _ => stroke
            .windows(2)
            .any(|w| segment_distance((w[0].x, w[0].y), (w[1].x, w[1].y), x, y) <= r + w[0].width.max(w[1].width) / 2.0),
    }
}

fn segment_distance(a: (f64, f64), b: (f64, f64), x: f64, y: f64) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((x - a.0) * dx + (y - a.1) * dy) / len2).clamp(0.0, 1.0) };
    (a.0 + t * dx - x).hypot(a.1 + t * dy - y)
}

// ------------------------------------------------------------ La barra

/// Un botón de la barra de herramientas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarButton {
    Tool(Tool),
    Spotlight,
    Color(usize),
    Size,
    Undo,
    Clear,
    /// Captura de pantalla (con lo pintado): se guarda y se copia.
    Capture,
    Exit,
}

impl ToolbarButton {
    pub const ALL: [ToolbarButton; 15] = [
        ToolbarButton::Tool(Tool::Pen),
        ToolbarButton::Tool(Tool::Highlighter),
        ToolbarButton::Tool(Tool::Laser),
        ToolbarButton::Tool(Tool::Arrow),
        ToolbarButton::Tool(Tool::Rect),
        ToolbarButton::Spotlight,
        ToolbarButton::Color(0),
        ToolbarButton::Color(1),
        ToolbarButton::Color(2),
        ToolbarButton::Color(3),
        ToolbarButton::Size,
        ToolbarButton::Undo,
        ToolbarButton::Clear,
        ToolbarButton::Capture,
        ToolbarButton::Exit,
    ];
}

/// Medidas de la barra (puntos).
pub const TOOLBAR_BUTTON: f64 = 34.0;
const TOOLBAR_GAP: f64 = 4.0;
/// Hueco entre grupos (con una rayita en medio).
pub const TOOLBAR_GROUP_GAP: f64 = 14.0;
const TOOLBAR_PAD: f64 = 7.0;
/// Distancia desde arriba de la pantalla (debajo de la barra de menús).
const TOOLBAR_TOP: f64 = 46.0;
/// Dónde empieza cada grupo (índices en `ToolbarButton::ALL`).
const GROUP_STARTS: [usize; 6] = [5, 6, 10, 11, 13, 14];

/// La barra entera y cada botón, en coordenadas globales, centrada arriba de
/// `screen`. `scale` agranda las medidas (ver [`Ink::scale`]).
pub fn toolbar_layout(screen: Rect, scale: f64) -> (Rect, Vec<(ToolbarButton, Rect)>) {
    let n = ToolbarButton::ALL.len();
    let groups = GROUP_STARTS.len() as f64;
    let (button, gap, group_gap, pad) =
        (TOOLBAR_BUTTON * scale, TOOLBAR_GAP * scale, TOOLBAR_GROUP_GAP * scale, TOOLBAR_PAD * scale);
    let width = 2.0 * pad + n as f64 * button + (n as f64 - 1.0 - groups) * gap + groups * group_gap;
    let height = button + 2.0 * pad;
    let bar = Rect::new(screen.x + (screen.w - width) / 2.0, screen.y + TOOLBAR_TOP * scale, width, height);
    let mut x = bar.x + pad;
    let mut buttons = Vec::with_capacity(n);
    for (i, b) in ToolbarButton::ALL.into_iter().enumerate() {
        if i > 0 {
            x += if GROUP_STARTS.contains(&i) { group_gap } else { gap };
        }
        buttons.push((b, Rect::new(x, bar.y + pad, button, button)));
        x += button;
    }
    (bar, buttons)
}

/// Escala de la interfaz: 1 en macOS (todo va en puntos); en Windows, los
/// píxeles por punto de la pantalla (1,5 con el zoom al 150 %…).
#[derive(Clone, Copy, Debug, PartialEq)]
struct UiScale(f64);

impl Default for UiScale {
    fn default() -> Self {
        UiScale(1.0)
    }
}

fn contains(r: Rect, x: f64, y: f64) -> bool {
    x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h
}

fn grow(r: Rect, m: f64) -> Rect {
    Rect::new(r.x - m, r.y - m, r.w + 2.0 * m, r.h + 2.0 * m)
}

// ------------------------------------------------------------ El estado

/// Todo lo del modo pintar: lo que hay dibujado, la herramienta elegida y lo
/// que la ventana tiene que repintar. Lo escribe el motor (y el menú, al
/// entrar o salir) y lo lee la ventana.
#[derive(Debug, Default)]
pub struct Ink {
    /// ¿Está activo el modo pintar?
    visible: bool,
    pub items: Vec<Item>,
    /// Lo que se está dibujando ahora (aún con la punta apoyada).
    pub live: Option<Item>,
    pub tool: Tool,
    /// Herramienta a la que vuelve el botón 2 al salir del recuadro.
    tool_before_rect: Tool,
    pub color: usize,
    pub size: StrokeSize,
    /// Foco: oscurecer todo menos un círculo alrededor del lápiz.
    pub spotlight: bool,
    pub toolbar_mode: ToolbarMode,
    /// Pantalla en la que va la barra (puntos globales).
    toolbar_screen: Rect,
    scale: UiScale,
    /// Última posición del lápiz.
    pub cursor: Option<(f64, f64)>,
    /// Botón de la barra bajo el lápiz.
    pub hover: Option<ToolbarButton>,
    /// Hasta cuándo se enseña la barra entera tras un cambio.
    flash_until: f64,
    /// ¿Se ve la barra entera ahora? (lápiz cerca o tras un cambio)
    pub toolbar_awake: bool,
    /// Zona (puntos globales) que ha cambiado desde el último repintado.
    pub dirty: Option<Rect>,
    /// Hay que repintarlo todo (al entrar, al salir, al cambiar de pantallas).
    pub redraw_all: bool,
    /// Hay cambios que la ventana aún no ha visto.
    pub pending: bool,
    /// Se ha pedido una captura (la hace la ventana).
    pub capture_requested: bool,
    /// Ocultar la barra y el marco (mientras se hace la captura).
    pub hide_chrome: bool,
    /// Hasta cuándo dura el destello de la captura.
    pub shutter_until: f64,
}

impl Ink {
    pub fn visible(&self) -> bool {
        self.visible
    }

    /// Entra o sale del modo pintar. Al salir se borra todo lo dibujado y se
    /// apaga el foco; la herramienta, el color y el grosor se conservan.
    pub fn set_visible(&mut self, on: bool) {
        if on == self.visible {
            return;
        }
        self.visible = on;
        if !on {
            self.items.clear();
            self.live = None;
            self.spotlight = false;
        }
        self.redraw();
    }

    pub fn toggle(&mut self) {
        self.set_visible(!self.visible);
    }

    /// Los valores de Ajustes (color, grosor, barra).
    pub fn apply_config(&mut self, cfg: &DrawConfig) {
        self.size = cfg.size;
        self.color = cfg.color.min(COLORS.len() - 1);
        self.toolbar_mode = cfg.toolbar;
        self.redraw();
    }

    /// Pantalla en la que se pone la barra (la del lápiz).
    pub fn set_toolbar_screen(&mut self, screen: Rect) {
        if screen != self.toolbar_screen {
            self.toolbar_screen = screen;
            self.redraw();
        }
    }

    pub fn toolbar(&self) -> (Rect, Vec<(ToolbarButton, Rect)>) {
        toolbar_layout(self.toolbar_screen, self.scale())
    }

    /// Escala de la interfaz (1 en macOS; en Windows, según el zoom de la pantalla).
    pub fn scale(&self) -> f64 {
        self.scale.0
    }

    pub fn set_scale(&mut self, scale: f64) {
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        if scale != self.scale.0 {
            self.scale = UiScale(scale);
            self.redraw();
        }
    }

    /// Radio del círculo iluminado del foco.
    pub fn spotlight_radius(&self) -> f64 {
        self.size.spotlight_radius() * self.scale()
    }

    /// Opacidad de la barra (0 = no se ve).
    pub fn toolbar_alpha(&self) -> f64 {
        if self.toolbar_awake {
            1.0
        } else if self.toolbar_mode == ToolbarMode::Always {
            TOOLBAR_IDLE_ALPHA
        } else {
            0.0
        }
    }

    /// Pantalla en la que va la barra (y la que se captura).
    pub fn toolbar_screen(&self) -> Rect {
        self.toolbar_screen
    }

    /// ¿Cambia algo con el tiempo? (la ventana repinta entonces a 60 Hz)
    pub fn animating(&self, t: f64) -> bool {
        self.visible && (t < self.shutter_until || self.items.iter().chain(self.live.iter()).any(Item::animated))
    }

    /// Zonas que cambian con el tiempo.
    pub fn animated_bounds(&self, t: f64) -> Vec<Rect> {
        let mut v: Vec<Rect> = self.items.iter().chain(self.live.iter()).filter(|i| i.animated()).map(Item::bounds).collect();
        // Un fotograma más tras el destello, para borrarlo del todo.
        if t < self.shutter_until + 0.1 {
            v.push(self.toolbar_screen);
        }
        v
    }

    /// La ventana ha hecho la captura: destello y barra de vuelta.
    pub fn captured(&mut self, t: f64) {
        self.hide_chrome = false;
        self.shutter_until = t + SHUTTER_SECS;
        self.redraw();
    }

    fn redraw(&mut self) {
        self.dirty = None;
        self.redraw_all = true;
        self.pending = true;
    }

    fn mark(&mut self, r: Rect) {
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        self.dirty = Some(self.dirty.map_or(r, |d| d.union(r)));
        self.pending = true;
    }

    fn mark_toolbar(&mut self) {
        let bar = grow(self.toolbar().0, 2.0);
        self.mark(bar);
    }

    /// Enseña la barra entera un momento (tras cambiar algo).
    fn flash(&mut self, t: f64) {
        self.flash_until = t + FLASH_SECS;
        self.update_toolbar(t);
        self.mark_toolbar();
    }

    /// Recalcula si la barra está "despierta" y qué botón tiene debajo el lápiz.
    fn update_toolbar(&mut self, t: f64) {
        let (bar, buttons) = self.toolbar();
        let near = self.cursor.is_some_and(|(x, y)| contains(grow(bar, TOOLBAR_NEAR * self.scale()), x, y));
        let awake = near || t < self.flash_until;
        // Solo se puede pulsar la barra si se ve.
        let hover = if awake || self.toolbar_mode == ToolbarMode::Always {
            self.cursor.and_then(|(x, y)| buttons.iter().find(|(_, r)| contains(*r, x, y)).map(|(b, _)| *b))
        } else {
            None
        };
        if awake != self.toolbar_awake || hover != self.hover {
            self.toolbar_awake = awake;
            self.hover = hover;
            self.mark_toolbar();
        }
    }

    /// Botón de la barra en (x, y), si la barra se puede pulsar ahí.
    fn toolbar_hit(&self, x: f64, y: f64) -> Option<Option<ToolbarButton>> {
        if self.toolbar_alpha() == 0.0 {
            return None;
        }
        let (bar, buttons) = self.toolbar();
        contains(bar, x, y).then(|| buttons.iter().find(|(_, r)| contains(*r, x, y)).map(|(b, _)| *b))
    }

    fn spotlight_bounds(&self, (x, y): (f64, f64)) -> Rect {
        let r = self.spotlight_radius() + 4.0 * self.scale();
        Rect::new(x - r, y - r, 2.0 * r, 2.0 * r)
    }

    fn set_cursor(&mut self, x: f64, y: f64, t: f64) {
        if self.spotlight {
            if let Some(old) = self.cursor {
                let r = self.spotlight_bounds(old);
                self.mark(r);
            }
            let r = self.spotlight_bounds((x, y));
            self.mark(r);
        }
        self.cursor = Some((x, y));
        self.update_toolbar(t);
    }

    /// Se ha pulsado un botón de la barra.
    pub fn press(&mut self, button: ToolbarButton, t: f64) {
        match button {
            ToolbarButton::Tool(tool) => self.tool = tool,
            ToolbarButton::Spotlight => {
                self.spotlight = !self.spotlight;
                self.redraw();
            }
            ToolbarButton::Color(c) => self.color = c.min(COLORS.len() - 1),
            ToolbarButton::Size => self.cycle_size(),
            ToolbarButton::Undo => self.undo(),
            ToolbarButton::Clear => self.clear(),
            ToolbarButton::Capture => {
                // Sin enseñar la barra: se oculta para la foto.
                self.capture_requested = true;
                self.pending = true;
                return;
            }
            ToolbarButton::Exit => return self.set_visible(false),
        }
        // El marco de la pantalla lleva el color elegido.
        if matches!(button, ToolbarButton::Color(_)) {
            self.redraw();
        }
        self.flash(t);
    }

    fn cycle_size(&mut self) {
        self.size = self.size.next();
        if self.spotlight {
            self.redraw();
        }
    }

    /// Botón 2: al recuadro, o de vuelta a lo que hubiera.
    fn toggle_rect(&mut self) {
        if self.tool == Tool::Rect {
            self.tool = self.tool_before_rect;
        } else {
            self.tool_before_rect = self.tool;
            self.tool = Tool::Rect;
        }
    }

    /// Quita lo último dibujado.
    pub fn undo(&mut self) {
        if let Some(item) = self.items.pop() {
            let r = item.bounds();
            self.mark(r);
        }
    }

    /// Lo borra todo.
    pub fn clear(&mut self) {
        self.items.clear();
        self.live = None;
        self.redraw();
    }

    fn start(&mut self, tool: Tool, x: f64, y: f64, pressure: f32, t: f64) {
        let shape = match tool {
            Tool::Arrow => Shape::Arrow { from: (x, y), to: (x, y) },
            Tool::Rect => Shape::Rect { a: (x, y), b: (x, y) },
            _ => Shape::Stroke(vec![self.point(tool, x, y, pressure, t)]),
        };
        let item = Item { shape, tool, color: self.color, size: self.size, done: f64::INFINITY, scale: self.scale() };
        let r = item.bounds();
        self.live = Some(item);
        self.mark(r);
    }

    fn point(&self, tool: Tool, x: f64, y: f64, pressure: f32, t: f64) -> InkPoint {
        let width = match tool {
            Tool::Highlighter => self.size.highlighter_width(),
            Tool::Laser => self.size.laser_width(),
            _ => {
                let (lo, hi) = self.size.pen_range();
                lo + (hi - lo) * f64::from(pressure.clamp(0.0, 1.0))
            }
        };
        InkPoint { x, y, width: width * self.scale(), t }
    }

    fn extend(&mut self, x: f64, y: f64, pressure: f32, t: f64) {
        let Some(mut item) = self.live.take() else { return };
        let before = item.bounds();
        let (tool, color, size, scale) = (item.tool, item.color, item.size, item.scale);
        let mut changed = true;
        match &mut item.shape {
            Shape::Stroke(points) => {
                let p = self.point(tool, x, y, pressure, t);
                match points.last() {
                    Some(last) if (p.x - last.x).hypot(p.y - last.y) < MIN_STEP * scale => changed = false,
                    Some(last) => {
                        // Solo hace falta repintar el tramo nuevo.
                        let seg = Item { shape: Shape::Stroke(vec![*last, p]), tool, color, size, done: 0.0, scale }.bounds();
                        self.mark(seg);
                        points.push(p);
                    }
                    None => points.push(p),
                }
            }
            Shape::Arrow { to, .. } => *to = (x, y),
            Shape::Rect { b, .. } => *b = (x, y),
        }
        if changed && !matches!(item.shape, Shape::Stroke(_)) {
            self.mark(before);
            let after = item.bounds();
            self.mark(after);
        }
        self.live = Some(item);
    }

    fn finish(&mut self, t: f64) {
        let Some(mut item) = self.live.take() else { return };
        let r = item.bounds();
        self.mark(r);
        if item.too_small() {
            return;
        }
        item.done = t;
        self.items.push(item);
    }

    /// Borra lo que toque la goma en (x, y).
    fn erase_at(&mut self, x: f64, y: f64) {
        let mut removed = Vec::new();
        let radius = ERASER_RADIUS * self.scale();
        self.items.retain(|item| {
            let hit = item.hit(x, y, radius);
            if hit {
                removed.push(item.bounds());
            }
            !hit
        });
        for r in removed {
            self.mark(r);
        }
    }

    /// El paso del tiempo: el láser se desvanece y la barra se vuelve a atenuar.
    pub fn tick(&mut self, t: f64) {
        if !self.visible {
            return;
        }
        let gone = |p: &InkPoint| t - p.t > LASER_LIFE + LASER_FADE;
        let mut dirty = Vec::new();
        for item in self.items.iter_mut().chain(self.live.iter_mut()) {
            if item.tool != Tool::Laser {
                continue;
            }
            let bounds = item.bounds();
            if let Shape::Stroke(points) = &mut item.shape {
                let n = points.iter().take_while(|p| gone(p)).count();
                // Se deja siempre el último punto de lo que se está dibujando.
                let n = if item.done.is_infinite() { n.min(points.len().saturating_sub(1)) } else { n };
                if n > 0 {
                    dirty.push(bounds);
                    points.drain(..n);
                }
            }
        }
        let before = self.items.len();
        self.items.retain(|i| !matches!(&i.shape, Shape::Stroke(p) if p.is_empty()));
        if self.items.len() != before || !dirty.is_empty() {
            for r in dirty {
                self.mark(r);
            }
        }
        if self.toolbar_awake && t >= self.flash_until {
            self.update_toolbar(t);
        }
    }
}

// ------------------------------------------------------------ El filtro

/// Filtra los eventos del lápiz y los botones según el modo pintar.
///
/// Lleva la cuenta de si el sistema cree que el botón izquierdo (la punta)
/// está pulsado, para que entrar o salir del modo a mitad de un trazo no deje
/// un clic "atascado": un clic que empezó fuera del modo se suelta con
/// normalidad, y uno que empezó dentro nunca llega al sistema.
#[derive(Debug, Default)]
pub struct Annotator {
    /// El sistema tiene el botón izquierdo pulsado (le llegó el "down").
    system_left: bool,
    /// Qué está haciendo la punta apoyada.
    doing: Option<Doing>,
    /// Botones laterales del lápiz mantenidos (inferior = flecha, superior = goma).
    lower: bool,
    upper: bool,
    /// Botón 4 de la tableta: cuándo se pulsó y si ya ha borrado todo.
    hold: Option<(f64, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doing {
    Drawing,
    Erasing,
    /// Se ha pulsado la barra: no se dibuja hasta levantar la punta.
    Toolbar,
}

impl Annotator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Recibe un evento del núcleo en el instante `t` y devuelve el que hay
    /// que mandar al sistema (o `None` si se lo queda el modo pintar).
    pub fn filter(&mut self, out: &Out, ink: &mut Ink, t: f64) -> Option<Out> {
        let left = MouseButton::Left.bit();
        match *out {
            Out::PenButton { button: MouseButton::Left, down: true, x, y, pressure, eraser, .. } => {
                if !ink.visible() {
                    self.system_left = true;
                    return Some(*out);
                }
                ink.set_cursor(x, y, t);
                if let Some(button) = ink.toolbar_hit(x, y) {
                    self.doing = Some(Doing::Toolbar);
                    if let Some(b) = button {
                        ink.press(b, t);
                    }
                } else if eraser || self.upper {
                    self.doing = Some(Doing::Erasing);
                    ink.erase_at(x, y);
                } else {
                    self.doing = Some(Doing::Drawing);
                    let tool = if self.lower { Tool::Arrow } else { ink.tool };
                    ink.start(tool, x, y, pressure, t);
                }
                None
            }
            Out::PenButton { button: MouseButton::Left, down: false, .. } => {
                if self.doing.take() == Some(Doing::Drawing) {
                    ink.finish(t);
                }
                if self.system_left {
                    self.system_left = false;
                    Some(*out)
                } else {
                    None
                }
            }
            Out::PenMove { x, y, pressure, tilt_x, tilt_y, eraser, buttons } => {
                if ink.visible() {
                    ink.set_cursor(x, y, t);
                    match self.doing {
                        Some(Doing::Drawing) => ink.extend(x, y, pressure, t),
                        Some(Doing::Erasing) => ink.erase_at(x, y),
                        _ => {}
                    }
                } else {
                    self.doing = None;
                }
                // Al sistema le llega un movimiento normal (sin arrastre) si
                // la punta no está "pulsada" para él.
                let pressure = if self.system_left { pressure } else { 0.0 };
                Some(Out::PenMove { x, y, pressure, tilt_x, tilt_y, eraser, buttons: self.fix(buttons, left) })
            }
            Out::PenButton { button, down, x, y, pressure, eraser, buttons } => {
                Some(Out::PenButton { button, down, x, y, pressure, eraser, buttons: self.fix(buttons, left) })
            }
            Out::DrawKey { key, down } => {
                self.key(key, down, ink, t);
                None
            }
            other => Some(other),
        }
    }

    fn key(&mut self, key: DrawKey, down: bool, ink: &mut Ink, t: f64) {
        match key {
            DrawKey::PenLower => self.lower = down,
            DrawKey::PenUpper => self.upper = down,
            // Botón 4: corto = deshacer; mantenido = borrar todo (en `tick`).
            DrawKey::Tablet(3) => {
                if down {
                    self.hold = Some((t, false));
                } else if let Some((_, fired)) = self.hold.take()
                    && !fired
                    && ink.visible()
                {
                    ink.undo();
                    ink.flash(t);
                }
            }
            _ if !down || !ink.visible() => {}
            DrawKey::Tablet(0) => ink.set_visible(false),
            DrawKey::Tablet(1) => {
                ink.toggle_rect();
                ink.flash(t);
            }
            DrawKey::Tablet(2) => {
                ink.cycle_size();
                ink.flash(t);
            }
            DrawKey::Tablet(_) => {}
        }
    }

    /// El paso del tiempo (se llama a menudo aunque no lleguen eventos).
    pub fn tick(&mut self, ink: &mut Ink, t: f64) {
        if let Some((t0, false)) = self.hold
            && t - t0 >= LONG_PRESS
        {
            self.hold = Some((t0, true));
            if ink.visible() {
                ink.clear();
                ink.flash(t);
            }
        }
        ink.tick(t);
    }

    /// La máscara de botones con el izquierdo tal y como lo ve el sistema.
    fn fix(&self, buttons: u8, left: u8) -> u8 {
        if self.system_left { buttons | left } else { buttons & !left }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect { x: 0.0, y: 0.0, w: 1600.0, h: 1000.0 };

    fn down(x: f64, y: f64, eraser: bool) -> Out {
        Out::PenButton { button: MouseButton::Left, down: true, x, y, pressure: 0.5, eraser, buttons: 1 }
    }
    fn up(x: f64, y: f64) -> Out {
        Out::PenButton { button: MouseButton::Left, down: false, x, y, pressure: 0.0, eraser: false, buttons: 0 }
    }
    fn mv(x: f64, y: f64, buttons: u8) -> Out {
        Out::PenMove { x, y, pressure: 0.5, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons }
    }
    fn key(key: DrawKey, down: bool) -> Out {
        Out::DrawKey { key, down }
    }
    fn on() -> (Annotator, Ink) {
        let mut ink = Ink::default();
        ink.set_toolbar_screen(SCREEN);
        ink.set_visible(true);
        (Annotator::new(), ink)
    }
    /// Un trazo de `a` a `b` (pasando por el medio).
    fn drag(a: &mut Annotator, ink: &mut Ink, from: (f64, f64), to: (f64, f64), t: f64) {
        a.filter(&down(from.0, from.1, false), ink, t);
        a.filter(&mv((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0, 1), ink, t);
        a.filter(&mv(to.0, to.1, 1), ink, t);
        a.filter(&up(to.0, to.1), ink, t);
    }

    #[test]
    fn outside_the_mode_everything_passes() {
        let (mut a, mut ink) = (Annotator::new(), Ink::default());
        for o in [down(1.0, 1.0, false), mv(5.0, 5.0, 1), up(5.0, 5.0)] {
            assert_eq!(a.filter(&o, &mut ink, 0.0), Some(o));
        }
        assert!(ink.items.is_empty());
        assert!(!ink.pending);
        // Un botón que se suelta ya fuera del modo no llega al sistema.
        assert_eq!(a.filter(&key(DrawKey::Tablet(1), false), &mut ink, 0.0), None);
    }

    #[test]
    fn drawing_makes_strokes_and_no_clicks() {
        let (mut a, mut ink) = on();
        ink.pending = false;
        assert_eq!(a.filter(&down(10.0, 300.0, false), &mut ink, 0.0), None);
        // El movimiento llega al sistema, pero sin el botón pulsado ni presión.
        assert_eq!(
            a.filter(&mv(20.0, 300.0, 1), &mut ink, 0.0),
            Some(Out::PenMove { x: 20.0, y: 300.0, pressure: 0.0, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons: 0 })
        );
        a.filter(&mv(20.2, 300.0, 1), &mut ink, 0.0); // demasiado cerca: no añade punto
        assert_eq!(a.filter(&up(20.0, 300.0), &mut ink, 0.0), None);
        a.filter(&mv(40.0, 340.0, 0), &mut ink, 0.0); // flotando: no pinta
        assert_eq!(ink.items.len(), 1);
        assert!(matches!(&ink.items[0].shape, Shape::Stroke(p) if p.len() == 2));
        assert!(ink.pending);
        let d = ink.dirty.unwrap();
        assert!(d.x < 10.0 && d.x + d.w > 20.0);
    }

    #[test]
    fn pen_buttons_make_arrows_and_erase() {
        let (mut a, mut ink) = on();
        // Botón inferior mantenido: flecha.
        a.filter(&key(DrawKey::PenLower, true), &mut ink, 0.0);
        drag(&mut a, &mut ink, (100.0, 300.0), (300.0, 300.0), 0.0);
        a.filter(&key(DrawKey::PenLower, false), &mut ink, 0.0);
        assert_eq!(ink.items[0].shape, Shape::Arrow { from: (100.0, 300.0), to: (300.0, 300.0) });
        // Al soltarlo se vuelve a la herramienta de antes.
        drag(&mut a, &mut ink, (100.0, 600.0), (300.0, 600.0), 0.0);
        assert_eq!(ink.items[1].tool, Tool::Pen);
        // Un toque con la flecha no deja nada.
        a.filter(&key(DrawKey::PenLower, true), &mut ink, 0.0);
        drag(&mut a, &mut ink, (500.0, 500.0), (501.0, 500.0), 0.0);
        a.filter(&key(DrawKey::PenLower, false), &mut ink, 0.0);
        assert_eq!(ink.items.len(), 2);
        // Botón superior mantenido: goma (toca la flecha por el medio).
        a.filter(&key(DrawKey::PenUpper, true), &mut ink, 0.0);
        a.filter(&down(200.0, 310.0, false), &mut ink, 0.0);
        a.filter(&up(200.0, 310.0), &mut ink, 0.0);
        assert_eq!(ink.items.len(), 1);
        assert_eq!(ink.items[0].tool, Tool::Pen);
        // La goma del lápiz (si la tiene) también borra.
        a.filter(&key(DrawKey::PenUpper, false), &mut ink, 0.0);
        a.filter(&down(200.0, 604.0, true), &mut ink, 0.0);
        assert!(ink.items.is_empty());
    }

    #[test]
    fn tablet_buttons_rect_size_undo_clear() {
        let (mut a, mut ink) = on();
        ink.tool = Tool::Highlighter;
        // Botón 2: recuadro, y otra vez de vuelta.
        a.filter(&key(DrawKey::Tablet(1), true), &mut ink, 0.0);
        a.filter(&key(DrawKey::Tablet(1), false), &mut ink, 0.0);
        assert_eq!(ink.tool, Tool::Rect);
        assert!(ink.toolbar_awake); // la barra se enseña al cambiar algo
        drag(&mut a, &mut ink, (100.0, 300.0), (400.0, 500.0), 1.0);
        assert_eq!(ink.items[0].shape, Shape::Rect { a: (100.0, 300.0), b: (400.0, 500.0) });
        assert_eq!(ink.items[0].done, 1.0);
        assert!(ink.animating(1.0));
        a.filter(&key(DrawKey::Tablet(1), true), &mut ink, 1.0);
        assert_eq!(ink.tool, Tool::Highlighter);
        // Botón 3: grosor.
        a.filter(&key(DrawKey::Tablet(2), true), &mut ink, 1.0);
        assert_eq!(ink.size, StrokeSize::Thick);
        a.filter(&key(DrawKey::Tablet(2), true), &mut ink, 1.0);
        assert_eq!(ink.size, StrokeSize::Fine);
        // Botón 4 corto: deshacer.
        drag(&mut a, &mut ink, (100.0, 700.0), (300.0, 700.0), 2.0);
        assert_eq!(ink.items.len(), 2);
        a.filter(&key(DrawKey::Tablet(3), true), &mut ink, 3.0);
        a.tick(&mut ink, 3.2);
        a.filter(&key(DrawKey::Tablet(3), false), &mut ink, 3.3);
        assert_eq!(ink.items.len(), 1);
        // Botón 4 mantenido: borra todo sin esperar a soltarlo.
        drag(&mut a, &mut ink, (100.0, 700.0), (300.0, 700.0), 4.0);
        a.filter(&key(DrawKey::Tablet(3), true), &mut ink, 5.0);
        a.tick(&mut ink, 5.0 + LONG_PRESS + 0.01);
        assert!(ink.items.is_empty());
        a.filter(&key(DrawKey::Tablet(3), false), &mut ink, 6.0);
        assert!(ink.items.is_empty());
        // Botón 1 (si no es el de entrar): salir.
        a.filter(&key(DrawKey::Tablet(0), true), &mut ink, 7.0);
        assert!(!ink.visible());
    }

    #[test]
    fn toolbar_buttons_are_pressed_with_the_pen() {
        let (mut a, mut ink) = on();
        let (_, buttons) = ink.toolbar();
        let center = |b: ToolbarButton| {
            let r = buttons.iter().find(|(x, _)| *x == b).unwrap().1;
            (r.x + r.w / 2.0, r.y + r.h / 2.0)
        };
        let tap = |a: &mut Annotator, ink: &mut Ink, b: ToolbarButton| {
            let (x, y) = center(b);
            a.filter(&mv(x, y, 0), ink, 0.0);
            assert_eq!(ink.hover, Some(b));
            assert_eq!(a.filter(&down(x, y, false), ink, 0.0), None);
            a.filter(&mv(x + 30.0, y + 80.0, 1), ink, 0.0); // arrastrar desde la barra no pinta
            a.filter(&up(x, y), ink, 0.0);
        };
        tap(&mut a, &mut ink, ToolbarButton::Tool(Tool::Laser));
        assert_eq!(ink.tool, Tool::Laser);
        tap(&mut a, &mut ink, ToolbarButton::Color(2));
        assert_eq!(ink.color, 2);
        tap(&mut a, &mut ink, ToolbarButton::Spotlight);
        assert!(ink.spotlight);
        tap(&mut a, &mut ink, ToolbarButton::Size);
        assert_eq!(ink.size, StrokeSize::Thick);
        tap(&mut a, &mut ink, ToolbarButton::Capture);
        assert!(ink.capture_requested);
        assert!(ink.items.is_empty() && ink.live.is_none());
        tap(&mut a, &mut ink, ToolbarButton::Exit);
        assert!(!ink.visible() && !ink.spotlight);
    }

    #[test]
    fn hidden_toolbar_does_not_catch_taps() {
        let (mut a, mut ink) = on();
        ink.apply_config(&DrawConfig { toolbar: ToolbarMode::OnChange, ..DrawConfig::default() });
        let (bar, _) = ink.toolbar();
        // Lejos del todo, la barra no se ve; pero al acercar el lápiz aparece.
        a.filter(&mv(800.0, 800.0, 0), &mut ink, 0.0);
        assert_eq!(ink.toolbar_alpha(), 0.0);
        a.filter(&mv(bar.x + 10.0, bar.y + 20.0, 0), &mut ink, 0.0);
        assert_eq!(ink.toolbar_alpha(), 1.0);
        // Tras un cambio con los botones se ve un momento y luego se apaga.
        a.filter(&mv(800.0, 800.0, 0), &mut ink, 0.0);
        a.filter(&key(DrawKey::Tablet(2), true), &mut ink, 1.0);
        assert_eq!(ink.toolbar_alpha(), 1.0);
        a.tick(&mut ink, 1.0 + FLASH_SECS);
        assert_eq!(ink.toolbar_alpha(), 0.0);
    }

    #[test]
    fn laser_fades_away() {
        let (mut a, mut ink) = on();
        ink.tool = Tool::Laser;
        drag(&mut a, &mut ink, (100.0, 300.0), (300.0, 300.0), 10.0);
        assert!(ink.animating(10.0));
        a.tick(&mut ink, 10.0 + LASER_LIFE);
        assert_eq!(ink.items.len(), 1);
        assert!((laser_alpha(10.0, 10.0 + LASER_LIFE + LASER_FADE / 2.0) - 0.5).abs() < 1e-9);
        a.tick(&mut ink, 10.0 + LASER_LIFE + LASER_FADE + 0.01);
        assert!(ink.items.is_empty());
        assert!(!ink.animating(12.0));
        // El destello de la captura también se anima.
        ink.captured(12.0);
        assert!(ink.animating(12.0) && !ink.animating(12.0 + SHUTTER_SECS));
    }

    #[test]
    fn leaving_clears_and_toggling_mid_stroke_does_not_stick() {
        let (mut a, mut ink) = (Annotator::new(), Ink::default());
        ink.set_toolbar_screen(SCREEN);
        // Clic empezado fuera del modo: al entrar se sigue soltando bien.
        a.filter(&down(0.0, 500.0, false), &mut ink, 0.0);
        ink.set_visible(true);
        assert!(matches!(a.filter(&mv(5.0, 505.0, 1), &mut ink, 0.0), Some(Out::PenMove { buttons: 1, .. })));
        assert_eq!(a.filter(&up(5.0, 505.0), &mut ink, 0.0), Some(up(5.0, 505.0)));
        assert!(ink.items.is_empty());
        // Trazo empezado dentro: al salir, el sistema nunca ve el clic.
        a.filter(&down(0.0, 500.0, false), &mut ink, 0.0);
        ink.set_visible(false);
        assert!(ink.items.is_empty() && ink.live.is_none() && ink.redraw_all);
        assert!(matches!(a.filter(&mv(5.0, 505.0, 1), &mut ink, 0.0), Some(Out::PenMove { buttons: 0, .. })));
        assert_eq!(a.filter(&up(5.0, 505.0), &mut ink, 0.0), None);
        // Los botones laterales con su acción normal pasan siempre.
        let side = Out::PenButton { button: MouseButton::Right, down: true, x: 0.0, y: 0.0, pressure: 0.0, eraser: false, buttons: 2 };
        ink.set_visible(true);
        assert_eq!(a.filter(&side, &mut ink, 0.0), Some(side));
    }

    #[test]
    fn widths_follow_size_and_pressure() {
        let ink = Ink { size: StrokeSize::Fine, ..Ink::default() };
        assert_eq!(ink.point(Tool::Pen, 0.0, 0.0, 0.0, 0.0).width, 0.8);
        assert_eq!(ink.point(Tool::Pen, 0.0, 0.0, 7.0, 0.0).width, 2.5);
        assert_eq!(ink.point(Tool::Highlighter, 0.0, 0.0, 0.0, 0.0).width, 12.0);
        // La barra cabe en la pantalla y sus botones no se pisan.
        let (bar, buttons) = toolbar_layout(SCREEN, 1.0);
        // Con más zoom, la barra crece.
        let (big, _) = toolbar_layout(SCREEN, 1.5);
        assert!((big.w - bar.w * 1.5).abs() < 1e-9);
        let mut scaled = Ink::default();
        scaled.set_scale(2.0);
        assert_eq!(scaled.point(Tool::Highlighter, 0.0, 0.0, 0.0, 0.0).width, 40.0);
        assert!(bar.x > 0.0 && bar.x + bar.w < SCREEN.w);
        assert!(buttons.windows(2).all(|w| w[0].1.x + w[0].1.w < w[1].1.x));
    }
}
