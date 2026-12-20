//! La ventana del modo «pintar en pantalla» (ver [`crate::annotate`]).
//!
//! Es una ventana transparente por pantalla, sin bordes, por encima de todo
//! (también de la barra de menús, del Dock y de las apps a pantalla
//! completa) y que **no recibe clics**: el ratón y el teclado siguen yendo a
//! las apps de debajo. Dibuja lo que guarda el motor en [`Shared::ink`]: los
//! trazos, las flechas, los recuadros (con el borde animado), el láser que se
//! desvanece, el foco, la barra de herramientas y un marco de color para que
//! se note que el modo está activo. También hace las capturas.
//!
//! El motor (otro hilo) avisa con [`wake`] cuando hay cambios; como AppKit
//! solo se puede usar desde el hilo principal, `wake` encarga allí el trabajo
//! con `dispatch_async_f` (la cola principal de macOS). Mientras hay algo
//! animado, un temporizador repinta a 60 Hz solo esas zonas.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSColor, NSCompositingOperation, NSImage, NSImageSymbolConfiguration,
    NSLineCapStyle, NSLineJoinStyle, NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeTIFF, NSRectFillUsingOperation,
    NSScreenSaverWindowLevel, NSView, NSWindingRule, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowStyleMask,
};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::{NSData, NSDate, NSDateFormatter, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSTimer};

use crate::annotate::{
    COLORS, HALO, Ink, InkPoint, Item, PULSE_GROW, PULSE_SECS, SHUTTER_SECS, Shape, StrokeSize, TOOLBAR_GROUP_GAP,
    Tool, ToolbarButton, arrow_head, dark_halo, laser_alpha,
};
use crate::app::state::{Screens, Shared};
use crate::geometry::Rect;
use crate::mac::sys;

/// Grosor del marco que indica que el modo está activo.
const BORDER: f64 = 4.0;
/// Oscuridad del foco fuera del círculo.
const SPOTLIGHT_DARK: f64 = 0.55;
/// Opacidad del fluorescente.
const HIGHLIGHTER_ALPHA: f64 = 0.35;
/// Tiempo (s) para que el sistema pinte la pantalla sin la barra antes de
/// hacer la captura.
const CAPTURE_DELAY: Duration = Duration::from_millis(150);

fn rgba(r: f64, g: f64, b: f64, a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, a)
}

fn ink_color(i: usize, alpha: f64) -> Retained<NSColor> {
    let (r, g, b) = COLORS[i.min(COLORS.len() - 1)];
    rgba(r, g, b, alpha)
}

/// Halo opaco (los segmentos se solapan en las juntas: con transparencia se
/// verían puntos más oscuros).
fn halo_color(i: usize) -> Retained<NSColor> {
    if dark_halo(i) { rgba(0.12, 0.12, 0.12, 1.0) } else { rgba(1.0, 1.0, 1.0, 1.0) }
}

/// Halo de un trazo a mano: proporcional al grosor, para que el trazo fino
/// siga siendo fino.
fn halo_for(width: f64) -> f64 {
    (width * 0.7).clamp(1.2, HALO)
}

fn pt(x: f64, y: f64) -> NSPoint {
    NSPoint::new(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

fn round_path(path: &NSBezierPath, width: f64) {
    path.setLineWidth(width);
    path.setLineCapStyle(NSLineCapStyle::Round);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
}

// ------------------------------------------------------------ Iconos

/// Iconos ya preparados. La clave es (nombre, color: 0..4 de `COLORS` o
/// [`WHITE`]); `None` si el sistema no tiene ese símbolo.
type SymbolCache = HashMap<(&'static str, usize), Option<Retained<NSImage>>>;

thread_local! {
    /// Iconos de la barra (símbolos del sistema), ya coloreados: se crean una vez.
    static SYMBOLS: RefCell<SymbolCache> = RefCell::new(HashMap::new());
}

const WHITE: usize = 99;

fn symbol(name: &'static str, tint: usize) -> Option<Retained<NSImage>> {
    SYMBOLS.with_borrow_mut(|cache| {
        cache
            .entry((name, tint))
            .or_insert_with(|| {
                let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?;
                let color = if tint == WHITE { rgba(1.0, 1.0, 1.0, 1.0) } else { ink_color(tint, 1.0) };
                // Peso 0.0 = normal (NSFontWeightRegular).
                let size = NSImageSymbolConfiguration::configurationWithPointSize_weight(16.0, 0.0);
                let config = size.configurationByApplyingConfiguration(&NSImageSymbolConfiguration::configurationWithHierarchicalColor(&color));
                image.imageWithSymbolConfiguration(&config)
            })
            .clone()
    })
}

fn symbol_name(b: ToolbarButton) -> &'static str {
    match b {
        ToolbarButton::Tool(Tool::Pen) => "pencil.tip",
        ToolbarButton::Tool(Tool::Highlighter) => "highlighter",
        ToolbarButton::Tool(Tool::Laser) => "cursorarrow.rays",
        ToolbarButton::Tool(Tool::Arrow) => "arrow.up.right",
        ToolbarButton::Tool(Tool::Rect) => "rectangle.dashed",
        ToolbarButton::Spotlight => "flashlight.on.fill",
        ToolbarButton::Undo => "arrow.uturn.backward",
        ToolbarButton::Clear => "trash",
        ToolbarButton::Capture => "camera",
        ToolbarButton::Exit => "xmark",
        ToolbarButton::Color(_) | ToolbarButton::Size => "",
    }
}

// ------------------------------------------------------------ La vista

struct ViewIvars {
    shared: Arc<Shared>,
    /// Pantalla de esta vista, en puntos globales (para pasar lo dibujado a
    /// coordenadas de la vista).
    screen: Cell<Rect>,
}

define_class!(
    // SAFETY: NSView se puede heredar sin requisitos especiales, InkView no
    // implementa `Drop` y solo se usa en el hilo principal.
    #[unsafe(super(NSView, objc2_app_kit::NSResponder, objc2::runtime::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "IntuosInkView"]
    #[ivars = ViewIvars]
    struct InkView;

    impl InkView {
        /// Origen arriba a la izquierda, como las coordenadas de los eventos.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            self.draw(dirty);
        }
    }

    unsafe impl NSObjectProtocol for InkView {}
);

/// Lo que hace falta para pintar en una vista.
struct Painter {
    /// Esquina de la pantalla de la vista (puntos globales).
    ox: f64,
    oy: f64,
    now: f64,
}

impl Painter {
    fn p(&self, x: f64, y: f64) -> NSPoint {
        pt(x - self.ox, y - self.oy)
    }

    fn r(&self, r: Rect) -> NSRect {
        rect(r.x - self.ox, r.y - self.oy, r.w, r.h)
    }

    fn item(&self, item: &Item) {
        match (&item.shape, item.tool) {
            (Shape::Stroke(p), Tool::Highlighter) => self.highlighter(p, item.color),
            (Shape::Stroke(p), Tool::Laser) => self.laser(p, item.color),
            (Shape::Stroke(p), _) => self.pen(p, item.color),
            (Shape::Arrow { from, to }, _) => self.arrow(*from, *to, item),
            (Shape::Rect { a, b }, _) => self.rectangle(*a, *b, item),
        }
    }

    fn dot(&self, p: &InkPoint, width: f64, color: &NSColor) {
        let (c, r) = (self.p(p.x, p.y), width / 2.0);
        color.setFill();
        NSBezierPath::bezierPathWithOvalInRect(rect(c.x - r, c.y - r, 2.0 * r, 2.0 * r)).fill();
    }

    /// Lápiz: un segmento por par de puntos, cada uno con su grosor (la
    /// presión cambia a lo largo del trazo); primero el halo y luego el color.
    fn pen(&self, p: &[InkPoint], color: usize) {
        for (paint, halo) in [(halo_color(color), true), (ink_color(color, 1.0), false)] {
            let with_halo = |w: f64| if halo { w + halo_for(w) } else { w };
            if let [one] = p {
                self.dot(one, with_halo(one.width), &paint);
                continue;
            }
            paint.setStroke();
            for pair in p.windows(2) {
                let path = NSBezierPath::bezierPath();
                round_path(&path, with_halo((pair[0].width + pair[1].width) / 2.0));
                path.moveToPoint(self.p(pair[0].x, pair[0].y));
                path.lineToPoint(self.p(pair[1].x, pair[1].y));
                path.stroke();
            }
        }
    }

    /// Fluorescente: un solo camino (con transparencia, si no, las juntas se
    /// verían más oscuras).
    fn highlighter(&self, p: &[InkPoint], color: usize) {
        let paint = ink_color(color, HIGHLIGHTER_ALPHA);
        let Some(first) = p.first() else { return };
        if p.len() == 1 {
            return self.dot(first, first.width, &paint);
        }
        let path = NSBezierPath::bezierPath();
        round_path(&path, first.width);
        path.moveToPoint(self.p(first.x, first.y));
        for q in &p[1..] {
            path.lineToPoint(self.p(q.x, q.y));
        }
        paint.setStroke();
        path.stroke();
    }

    /// Láser: resplandor, trazo y centro blanco; cada tramo con la opacidad
    /// de su edad (se agrupan los tramos con la misma, en décimas).
    fn laser(&self, p: &[InkPoint], color: usize) {
        let alpha = |q: &InkPoint| (laser_alpha(q.t, self.now) * 10.0).round() / 10.0;
        let paint = |path: &NSBezierPath, w: f64, a: f64| {
            for (width, c) in [
                (w * 3.0, ink_color(color, 0.22 * a)),
                (w, ink_color(color, a)),
                (w * 0.35, rgba(1.0, 1.0, 1.0, 0.9 * a)),
            ] {
                round_path(path, width);
                c.setStroke();
                path.stroke();
            }
        };
        if let [one] = p {
            let a = alpha(one);
            for (w, c) in [(one.width * 3.0, ink_color(color, 0.22 * a)), (one.width, ink_color(color, a))] {
                self.dot(one, w, &c);
            }
            return;
        }
        let mut i = 0;
        while i + 1 < p.len() {
            let a = alpha(&p[i]);
            let path = NSBezierPath::bezierPath();
            path.moveToPoint(self.p(p[i].x, p[i].y));
            let mut j = i + 1;
            path.lineToPoint(self.p(p[j].x, p[j].y));
            while j + 1 < p.len() && alpha(&p[j]) == a {
                j += 1;
                path.lineToPoint(self.p(p[j].x, p[j].y));
            }
            if a > 0.0 {
                paint(&path, p[i].width, a);
            }
            i = j;
        }
    }

    fn arrow(&self, from: (f64, f64), to: (f64, f64), item: &Item) {
        let w = item.line_width();
        let (a, b) = (self.p(from.0, from.1), self.p(to.0, to.1));
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len = dx.hypot(dy);
        if len < 1.0 {
            return;
        }
        let (ux, uy) = (dx / len, dy / len);
        // La punta no puede ser más larga que la flecha.
        let (head_len, head_w) = arrow_head(w);
        let k = (len / head_len).min(1.0);
        let (hl, hw) = (head_len * k, head_w * k);
        let base = pt(b.x - ux * hl * 0.85, b.y - uy * hl * 0.85);
        let left = pt(b.x - ux * hl - uy * hw, b.y - uy * hl + ux * hw);
        let right = pt(b.x - ux * hl + uy * hw, b.y - uy * hl - ux * hw);
        let line = NSBezierPath::bezierPath();
        line.moveToPoint(a);
        line.lineToPoint(base);
        let head = NSBezierPath::bezierPath();
        head.moveToPoint(b);
        head.lineToPoint(left);
        head.lineToPoint(right);
        head.closePath();
        let (halo, color) = (halo_color(item.color), ink_color(item.color, 1.0));
        // Halo.
        halo.setStroke();
        halo.setFill();
        round_path(&line, w + HALO);
        line.stroke();
        round_path(&head, HALO);
        head.stroke();
        head.fill();
        // Color.
        color.setStroke();
        color.setFill();
        round_path(&line, w);
        line.stroke();
        head.fill();
    }

    /// Recuadro: fondo muy suave, borde de "hormigas" (trazos de color que
    /// avanzan sobre el halo) y, recién hecho, dos ondas que salen de él.
    fn rectangle(&self, a: (f64, f64), b: (f64, f64), item: &Item) {
        let w = item.line_width();
        let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
        let r = self.r(Rect::new(x0, y0, (a.0 - b.0).abs(), (a.1 - b.1).abs()));
        let radius = 6.0;
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius);
        ink_color(item.color, 0.08).setFill();
        path.fill();
        path.setLineWidth(w);
        halo_color(item.color).setStroke();
        path.stroke();
        let ants = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius);
        ants.setLineWidth(w);
        let dash = [10.0, 7.0];
        let phase = (self.now * 28.0) % 17.0;
        // SAFETY: el patrón tiene 2 elementos y vive durante la llamada.
        unsafe { ants.setLineDash_count_phase(dash.as_ptr(), 2, -phase) };
        ink_color(item.color, 1.0).setStroke();
        ants.stroke();

        let age = self.now - item.done;
        if (0.0..PULSE_SECS).contains(&age) {
            let k = (age / PULSE_SECS * 2.0).fract();
            let g = k * PULSE_GROW;
            let outer = rect(r.origin.x - g, r.origin.y - g, r.size.width + 2.0 * g, r.size.height + 2.0 * g);
            let wave = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(outer, radius + g, radius + g);
            wave.setLineWidth(3.0);
            ink_color(item.color, 0.7 * (1.0 - k)).setStroke();
            wave.stroke();
        }
    }

    fn toolbar(&self, ink: &Ink) {
        let alpha = ink.toolbar_alpha();
        let (bar, buttons) = ink.toolbar();
        let bg = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.r(bar), 13.0, 13.0);
        rgba(0.08, 0.08, 0.09, 0.78 * alpha).setFill();
        bg.fill();
        bg.setLineWidth(1.0);
        rgba(1.0, 1.0, 1.0, 0.15 * alpha).setStroke();
        bg.stroke();

        // Rayitas entre grupos (donde el hueco es más grande).
        rgba(1.0, 1.0, 1.0, 0.2 * alpha).setStroke();
        for pair in buttons.windows(2) {
            let (a, b) = (pair[0].1, pair[1].1);
            if b.x - (a.x + a.w) > TOOLBAR_GROUP_GAP - 0.5 {
                let x = b.x - TOOLBAR_GROUP_GAP / 2.0;
                let line = NSBezierPath::bezierPath();
                line.setLineWidth(1.0);
                line.moveToPoint(self.p(x, b.y + 8.0));
                line.lineToPoint(self.p(x, b.y + b.h - 8.0));
                line.stroke();
            }
        }

        for (b, r) in buttons {
            let selected = match b {
                ToolbarButton::Tool(t) => t == ink.tool,
                ToolbarButton::Spotlight => ink.spotlight,
                ToolbarButton::Color(c) => c == ink.color,
                _ => false,
            };
            let hovered = ink.hover == Some(b);
            let nr = self.r(r);
            if selected || hovered {
                let a = if selected && hovered { 0.32 } else if selected { 0.22 } else { 0.12 };
                rgba(1.0, 1.0, 1.0, a * alpha).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(nr, 8.0, 8.0).fill();
            }
            let (cx, cy) = (nr.origin.x + nr.size.width / 2.0, nr.origin.y + nr.size.height / 2.0);
            let circle = |d: f64| NSBezierPath::bezierPathWithOvalInRect(rect(cx - d / 2.0, cy - d / 2.0, d, d));
            match b {
                ToolbarButton::Color(c) => {
                    ink_color(c, alpha).setFill();
                    circle(18.0).fill();
                    if selected {
                        let ring = circle(25.0);
                        ring.setLineWidth(2.0);
                        rgba(1.0, 1.0, 1.0, alpha).setStroke();
                        ring.stroke();
                    }
                }
                ToolbarButton::Size => {
                    let d = match ink.size {
                        StrokeSize::Fine => 5.0,
                        StrokeSize::Medium => 10.0,
                        StrokeSize::Thick => 16.0,
                    };
                    rgba(1.0, 1.0, 1.0, alpha).setFill();
                    circle(d).fill();
                }
                _ => {
                    // La herramienta elegida, del color elegido.
                    let tint = if selected && matches!(b, ToolbarButton::Tool(_)) { ink.color } else { WHITE };
                    if let Some(image) = symbol(symbol_name(b), tint) {
                        let s = image.size();
                        let to = rect(cx - s.width / 2.0, cy - s.height / 2.0, s.width, s.height);
                        // SAFETY: dibujar una imagen en la vista que se está pintando.
                        unsafe {
                            image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                                to,
                                NSRect::ZERO,
                                NSCompositingOperation::SourceOver,
                                alpha,
                                true,
                                None,
                            )
                        };
                    } else {
                        // Sin el símbolo (no debería pasar): un circulito.
                        let c = circle(12.0);
                        c.setLineWidth(1.5);
                        rgba(1.0, 1.0, 1.0, alpha).setStroke();
                        c.stroke();
                    }
                }
            }
        }
    }
}

impl InkView {
    fn new(mtm: MainThreadMarker, shared: Arc<Shared>, frame: NSRect, screen: Rect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars { shared, screen: Cell::new(screen) });
        // SAFETY: `initWithFrame:` es el inicializador de NSView.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn draw(&self, dirty: NSRect) {
        // Borrar la zona: la ventana es transparente.
        NSColor::clearColor().set();
        NSRectFillUsingOperation(dirty, NSCompositingOperation::Copy);

        let shared = &self.ivars().shared;
        let screen = self.ivars().screen.get();
        let painter = Painter { ox: screen.x, oy: screen.y, now: shared.control.now() };
        let clip = Rect::new(dirty.origin.x + screen.x, dirty.origin.y + screen.y, dirty.size.width, dirty.size.height);
        let bounds = self.bounds();
        let ink = shared.ink.lock().unwrap();

        // 1. Foco: oscuro con un agujero alrededor del lápiz.
        if ink.spotlight {
            let path = NSBezierPath::bezierPathWithRect(bounds);
            if let Some((x, y)) = ink.cursor {
                let r = ink.spotlight_radius();
                let c = painter.p(x, y);
                path.appendBezierPathWithOvalInRect(rect(c.x - r, c.y - r, 2.0 * r, 2.0 * r));
                path.setWindingRule(NSWindingRule::EvenOdd);
            }
            rgba(0.0, 0.0, 0.0, SPOTLIGHT_DARK).setFill();
            path.fill();
        }

        // 2. Marco del color elegido: «estás en modo pintar».
        if !ink.hide_chrome {
            let frame = NSBezierPath::bezierPathWithRect(rect(
                bounds.origin.x + BORDER / 2.0,
                bounds.origin.y + BORDER / 2.0,
                bounds.size.width - BORDER,
                bounds.size.height - BORDER,
            ));
            frame.setLineWidth(BORDER);
            ink_color(ink.color, 0.55).setStroke();
            frame.stroke();
        }

        // 3. Lo dibujado (solo lo que cae en la zona a repintar).
        for item in ink.items.iter().chain(ink.live.iter()) {
            if overlaps(item.bounds(), clip) {
                painter.item(item);
            }
        }

        // 4. La barra de herramientas.
        if !ink.hide_chrome && ink.toolbar_alpha() > 0.0 && overlaps(ink.toolbar().0, clip) {
            painter.toolbar(&ink);
        }

        // 5. Destello blanco tras una captura, en la pantalla capturada.
        let age = painter.now - (ink.shutter_until - SHUTTER_SECS);
        if (0.0..SHUTTER_SECS).contains(&age) && ink.toolbar_screen() == screen {
            rgba(1.0, 1.0, 1.0, 0.75 * (1.0 - age / SHUTTER_SECS)).setFill();
            NSRectFillUsingOperation(dirty, NSCompositingOperation::SourceOver);
        }
    }
}

// ------------------------------------------------------------ Las ventanas

struct Overlay {
    shared: Arc<Shared>,
    /// Una ventana por pantalla, con su vista y su rectángulo (puntos globales).
    windows: Vec<(Retained<NSWindow>, Retained<InkView>, Rect)>,
    /// Pantallas para las que se crearon las ventanas.
    built_for: Option<Screens>,
    shown: bool,
    /// Temporizador de las animaciones (solo mientras hay algo animado).
    timer: Option<Retained<NSTimer>>,
    /// Hay una captura en marcha.
    capturing: bool,
}

thread_local! {
    // Solo la usa el hilo principal (las ventanas no se pueden mover de hilo).
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

/// Ya hay un aviso encargado al hilo principal (para no encargar cientos
/// mientras se dibuja deprisa).
static SCHEDULED: AtomicBool = AtomicBool::new(false);

/// Resultado de la última captura (lo deja el hilo que la hace).
static CAPTURE_DONE: Mutex<Option<Result<PathBuf, String>>> = Mutex::new(None);

/// Prepara la ventana de dibujo (aún sin crearla). Desde el hilo principal.
pub fn install(shared: Arc<Shared>) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    OVERLAY.with_borrow_mut(|slot| {
        *slot = Some(Overlay { shared, windows: Vec::new(), built_for: None, shown: false, timer: None, capturing: false })
    });
}

// La cola principal de libdispatch (`dispatch_get_main_queue()` es una macro
// que devuelve la dirección de este símbolo).
unsafe extern "C" {
    static _dispatch_main_q: u8;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

/// Avisa de que han cambiado los trazos o el modo. Desde cualquier hilo.
pub fn wake() {
    if SCHEDULED.swap(true, Ordering::AcqRel) {
        return;
    }
    // SAFETY: la cola principal existe siempre; la función no usa el contexto.
    unsafe { dispatch_async_f((&raw const _dispatch_main_q).cast(), std::ptr::null_mut(), on_main) };
}

extern "C" fn on_main(_: *mut c_void) {
    SCHEDULED.store(false, Ordering::Release);
    with_overlay(Overlay::sync);
}

fn with_overlay(f: impl FnOnce(&mut Overlay)) {
    OVERLAY.with(|cell| {
        if let Ok(mut overlay) = cell.try_borrow_mut()
            && let Some(overlay) = overlay.as_mut()
        {
            f(overlay);
        }
    });
}

impl Overlay {
    /// Pone las ventanas al día con lo que hay en `Shared::ink`.
    fn sync(&mut self) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let now = self.shared.control.now();
        let capture_done = CAPTURE_DONE.lock().unwrap().take();
        let (visible, dirty, mut all, capture, animating) = {
            let mut ink = self.shared.ink.lock().unwrap();
            ink.pending = false;
            if let Some(result) = &capture_done {
                self.capturing = false;
                ink.captured(now);
                if let Err(message) = result {
                    *self.shared.notice.lock().unwrap() = Some(format!("No se ha podido hacer la captura: {message}"));
                }
            }
            let capture = std::mem::take(&mut ink.capture_requested) && !self.capturing && ink.visible();
            if capture {
                ink.hide_chrome = true;
            }
            let animating = ink.animating(now);
            (ink.visible(), ink.dirty.take(), std::mem::take(&mut ink.redraw_all) || capture, capture, animating)
        };
        if let Some(Ok(path)) = &capture_done
            && !copy_image(path)
        {
            *self.shared.notice.lock().unwrap() = Some("La captura se ha guardado, pero no se ha podido copiar.".into());
        }
        if !visible {
            if self.shown {
                for (window, ..) in &self.windows {
                    window.orderOut(None);
                }
                self.shown = false;
            }
            self.stop_timer();
            return;
        }
        let screens = self.shared.screens();
        if self.built_for.as_ref() != Some(&screens) {
            self.build(mtm, &screens);
            all = true;
        }
        if !self.shown {
            for (window, ..) in &self.windows {
                // Sin activar la app: el foco se queda donde estaba.
                window.orderFrontRegardless();
            }
            self.shown = true;
            all = true;
        }
        if all {
            for (_, view, _) in &self.windows {
                view.setNeedsDisplay(true);
            }
        } else if let Some(d) = dirty {
            self.invalidate(d);
        }
        if animating && self.timer.is_none() {
            self.start_timer();
        }
        if capture {
            // Pintar ya sin la barra ni el marco, y hacer la foto un poco después.
            for (_, view, _) in &self.windows {
                view.displayIfNeeded();
            }
            self.capturing = true;
            self.start_capture();
        }
    }

    /// Marca para repintar la zona `d` (puntos globales) en cada pantalla.
    fn invalidate(&self, d: Rect) {
        for (_, view, r) in &self.windows {
            if let Some(i) = intersect(d, *r) {
                view.setNeedsDisplayInRect(rect(i.x - r.x, i.y - r.y, i.w, i.h));
            }
        }
    }

    fn start_timer(&mut self) {
        let block = RcBlock::new(|_: NonNull<NSTimer>| with_overlay(Overlay::animate));
        // SAFETY: el bloque solo usa el hilo principal, que es donde se ejecuta.
        self.timer = Some(unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(1.0 / 60.0, true, &block) });
    }

    fn stop_timer(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
    }

    /// Un fotograma de las animaciones: repintar solo lo que se mueve.
    fn animate(&mut self) {
        let now = self.shared.control.now();
        let zones = {
            let ink = self.shared.ink.lock().unwrap();
            if ink.animating(now) || now < ink.shutter_until + 0.1 { Some(ink.animated_bounds(now)) } else { None }
        };
        match zones {
            Some(zones) if self.shown => zones.into_iter().for_each(|z| self.invalidate(z)),
            _ => self.stop_timer(),
        }
    }

    /// Hace la captura en otro hilo (`screencapture` tarda un poco) y avisa al acabar.
    fn start_capture(&self) {
        let screen = self.shared.ink.lock().unwrap().toolbar_screen();
        if !CGPreflightScreenCaptureAccess() {
            // macOS pide el permiso (la primera vez enseña su aviso).
            CGRequestScreenCaptureAccess();
            sys::open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture");
            *CAPTURE_DONE.lock().unwrap() = Some(Err(
                "falta el permiso de Grabación de pantalla. Actívalo para Intuos Driver en Ajustes del Sistema ▸ \
                 Privacidad y seguridad ▸ Grabación de pantalla, y vuelve a intentarlo."
                    .into(),
            ));
            wake();
            return;
        }
        let name = format!("Intuos {}.png", timestamp());
        std::thread::Builder::new()
            .name("captura".into())
            .spawn(move || {
                std::thread::sleep(CAPTURE_DELAY);
                let path = capture_dir().join(name);
                let region = format!("-R{},{},{},{}", screen.x, screen.y, screen.w, screen.h);
                let result = match Command::new("/usr/sbin/screencapture").args(["-x", "-t", "png", &region]).arg(&path).status() {
                    Ok(s) if s.success() && path.exists() => Ok(path),
                    Ok(s) => Err(format!("screencapture ha fallado ({s})")),
                    Err(e) => Err(e.to_string()),
                };
                *CAPTURE_DONE.lock().unwrap() = Some(result);
                wake();
            })
            .expect("hilo de captura");
    }

    /// Crea una ventana por pantalla (y tira las que hubiera).
    fn build(&mut self, mtm: MainThreadMarker, screens: &Screens) {
        for (window, ..) in self.windows.drain(..) {
            window.orderOut(None);
        }
        self.shown = false;
        let list = if screens.all.is_empty() { vec![screens.main] } else { screens.all.clone() };
        for r in list {
            // AppKit cuenta desde abajo a la izquierda de la pantalla principal.
            let frame = rect(r.x, screens.main.h - (r.y + r.h), r.w, r.h);
            // SAFETY: inicializador normal de NSWindow, en el hilo principal.
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    mtm.alloc(),
                    frame,
                    NSWindowStyleMask::Borderless,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            // SAFETY: la guardamos nosotros (`Retained`): que cerrarla no la libere.
            unsafe { window.setReleasedWhenClosed(false) };
            window.setOpaque(false);
            window.setBackgroundColor(Some(&NSColor::clearColor()));
            window.setHasShadow(false);
            // Los clics atraviesan la ventana y van a la app de debajo.
            window.setIgnoresMouseEvents(true);
            window.setLevel(NSScreenSaverWindowLevel);
            window.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::Stationary
                    | NSWindowCollectionBehavior::FullScreenAuxiliary
                    | NSWindowCollectionBehavior::IgnoresCycle,
            );
            window.setAnimationBehavior(NSWindowAnimationBehavior::None);
            let view = InkView::new(mtm, self.shared.clone(), rect(0.0, 0.0, r.w, r.h), r);
            window.setContentView(Some(&view));
            // Por si AppKit la ha recolocado al crearla.
            window.setFrame_display(frame, false);
            self.windows.push((window, view, r));
        }
        self.built_for = Some(screens.clone());
    }
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.w).min(b.x + b.w);
    let y1 = (a.y + a.h).min(b.y + b.h);
    (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
}

// ------------------------------------------------------------ Capturas

/// Fecha y hora para el nombre del fichero, como las capturas de macOS.
fn timestamp() -> String {
    let formatter = NSDateFormatter::new();
    formatter.setDateFormat(Some(&NSString::from_str("yyyy-MM-dd 'a las' HH.mm.ss")));
    formatter.stringFromDate(&NSDate::now()).to_string()
}

/// Carpeta de las capturas: la que use macOS (`com.apple.screencapture
/// location`) o, si no hay, el Escritorio.
fn capture_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    let chosen = Command::new("/usr/bin/defaults")
        .args(["read", "com.apple.screencapture", "location"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(|s| match s.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(s),
        });
    chosen.filter(|p| p.is_dir()).unwrap_or_else(|| dirs::desktop_dir().unwrap_or(home))
}

/// Copia la imagen al portapapeles (PNG y TIFF, para que la acepten todas las apps).
fn copy_image(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else { return false };
    let data = NSData::with_bytes(&bytes);
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: tipos de portapapeles constantes del sistema.
    let (png, tiff) = unsafe { (NSPasteboardTypePNG, NSPasteboardTypeTIFF) };
    let ok = pasteboard.setData_forType(Some(&data), png);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data)
        && let Some(t) = image.TIFFRepresentation()
    {
        pasteboard.setData_forType(Some(&t), tiff);
    }
    ok
}
