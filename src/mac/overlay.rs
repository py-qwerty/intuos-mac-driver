//! La ventana del modo «pintar en pantalla» (ver [`crate::annotate`]).
//!
//! Es una ventana transparente por pantalla, sin bordes, por encima de todo
//! (también de la barra de menús, del Dock y de las apps a pantalla
//! completa) y que **no recibe clics**: el ratón y el teclado siguen yendo a
//! las apps de debajo. Solo dibuja los trazos que guarda el motor en
//! [`Shared::ink`] y un marco de color para que se note que el modo está activo.
//!
//! El motor (otro hilo) avisa con [`wake`] cuando hay trazos nuevos; como
//! AppKit solo se puede usar desde el hilo principal, `wake` encarga allí el
//! trabajo con `dispatch_async_f` (la cola principal de macOS).

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSColor, NSCompositingOperation, NSLineCapStyle, NSRectFillUsingOperation,
    NSScreenSaverWindowLevel, NSView, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowStyleMask,
};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSSize};

use crate::annotate::InkPoint;
use crate::app::state::{Screens, Shared};
use crate::geometry::Rect;

/// Grosor (puntos) del halo blanco alrededor del trazo, para que se vea
/// sobre fondos oscuros y claros.
const HALO: f64 = 3.0;
/// Grosor del marco que indica que el modo está activo.
const BORDER: f64 = 4.0;

fn ink_color() -> Retained<NSColor> {
    // El rojo del sistema (systemRed), opaco: los segmentos se solapan en las
    // juntas y con transparencia se verían puntos más oscuros.
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.231, 0.188, 1.0)
}

fn halo_color() -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 1.0)
}

fn border_color() -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.231, 0.188, 0.55)
}

// ------------------------------------------------------------ La vista

struct ViewIvars {
    shared: Arc<Shared>,
    /// Esquina superior izquierda de la pantalla de esta vista, en puntos
    /// globales (para pasar los trazos a coordenadas de la vista).
    origin: Cell<(f64, f64)>,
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

impl InkView {
    fn new(mtm: MainThreadMarker, shared: Arc<Shared>, frame: NSRect, origin: (f64, f64)) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars { shared, origin: Cell::new(origin) });
        // SAFETY: `initWithFrame:` es el inicializador de NSView.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn draw(&self, dirty: NSRect) {
        // Borrar la zona: la ventana es transparente.
        NSColor::clearColor().set();
        NSRectFillUsingOperation(dirty, NSCompositingOperation::Copy);

        // Marco alrededor de la pantalla: «estás en modo pintar».
        let b = self.bounds();
        let inset = BORDER / 2.0;
        let frame = NSBezierPath::bezierPathWithRect(NSRect::new(
            NSPoint::new(b.origin.x + inset, b.origin.y + inset),
            NSSize::new(b.size.width - BORDER, b.size.height - BORDER),
        ));
        frame.setLineWidth(BORDER);
        border_color().setStroke();
        frame.stroke();

        let (ox, oy) = self.ivars().origin.get();
        let local = |p: InkPoint| NSPoint::new(p.x - ox, p.y - oy);
        let (d0x, d0y) = (dirty.origin.x, dirty.origin.y);
        let (d1x, d1y) = (d0x + dirty.size.width, d0y + dirty.size.height);
        // ¿Toca el segmento a-b (con su grosor) la zona que hay que repintar?
        let visible = |a: NSPoint, b: NSPoint, w: f64| {
            let m = w / 2.0 + HALO;
            a.x.max(b.x) + m >= d0x && a.x.min(b.x) - m <= d1x && a.y.max(b.y) + m >= d0y && a.y.min(b.y) - m <= d1y
        };

        let ink = self.ivars().shared.ink.lock().unwrap();
        let (halo, color) = (halo_color(), ink_color());
        for stroke in &ink.strokes {
            // Primero el halo de todo el trazo y luego el trazo encima.
            for (paint, extra) in [(&halo, HALO), (&color, 0.0)] {
                paint.set();
                if let [p] = stroke.as_slice() {
                    // Un toque sin mover: un punto.
                    let (c, r) = (local(*p), (p.width + extra) / 2.0);
                    if visible(c, c, p.width) {
                        NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                            NSPoint::new(c.x - r, c.y - r),
                            NSSize::new(2.0 * r, 2.0 * r),
                        ))
                        .fill();
                    }
                    continue;
                }
                // Un segmento por par de puntos, cada uno con su grosor (la
                // presión cambia a lo largo del trazo).
                for pair in stroke.windows(2) {
                    let (a, b) = (local(pair[0]), local(pair[1]));
                    let w = (pair[0].width + pair[1].width) / 2.0;
                    if !visible(a, b, w) {
                        continue;
                    }
                    let path = NSBezierPath::bezierPath();
                    path.setLineWidth(w + extra);
                    path.setLineCapStyle(NSLineCapStyle::Round);
                    path.moveToPoint(a);
                    path.lineToPoint(b);
                    path.stroke();
                }
            }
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
}

thread_local! {
    // Solo la usa el hilo principal (las ventanas no se pueden mover de hilo).
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

/// Ya hay un aviso encargado al hilo principal (para no encargar cientos
/// mientras se dibuja deprisa).
static SCHEDULED: AtomicBool = AtomicBool::new(false);

/// Prepara la ventana de dibujo (aún sin crearla). Desde el hilo principal.
pub fn install(shared: Arc<Shared>) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    OVERLAY.with_borrow_mut(|slot| *slot = Some(Overlay { shared, windows: Vec::new(), built_for: None, shown: false }));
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
    OVERLAY.with(|cell| {
        if let Ok(mut overlay) = cell.try_borrow_mut()
            && let Some(overlay) = overlay.as_mut()
        {
            overlay.sync();
        }
    });
}

impl Overlay {
    /// Pone las ventanas al día con lo que hay en `Shared::ink`.
    fn sync(&mut self) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let (visible, dirty, mut all) = {
            let mut ink = self.shared.ink.lock().unwrap();
            ink.pending = false;
            (ink.visible(), ink.dirty.take(), std::mem::take(&mut ink.redraw_all))
        };
        if !visible {
            if self.shown {
                for (window, ..) in &self.windows {
                    window.orderOut(None);
                }
                self.shown = false;
            }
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
        for (_, view, r) in &self.windows {
            if all {
                view.setNeedsDisplay(true);
            } else if let Some(d) = dirty
                && let Some(i) = intersect(d, *r)
            {
                view.setNeedsDisplayInRect(NSRect::new(NSPoint::new(i.x - r.x, i.y - r.y), NSSize::new(i.w, i.h)));
            }
        }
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
            let frame = NSRect::new(NSPoint::new(r.x, screens.main.h - (r.y + r.h)), NSSize::new(r.w, r.h));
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
            let view = InkView::new(mtm, self.shared.clone(), NSRect::new(NSPoint::new(0.0, 0.0), frame.size), (r.x, r.y));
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
