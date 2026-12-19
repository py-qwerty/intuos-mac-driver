//! Puente mínimo con CoreGraphics ("Quartz Event Services"), escrito a mano.
//!
//! Un `CGEvent` es la estructura con la que macOS representa cualquier evento
//! de entrada (ratón, teclado, scroll, tableta, gestos…). Por dentro es
//! básicamente un tipo de evento más una tabla de *campos* numerados: cada
//! campo guarda un entero o un número con decimales. Las funciones públicas
//! `CGEventSetIntegerValueField` / `CGEventSetDoubleValueField` dejan escribir
//! cualquier número de campo, también los que Apple no documenta (los de los
//! gestos). Por eso aquí declaramos las funciones en C directamente
//! (`extern "C"`) en vez de usar un envoltorio con tipos cerrados: solo
//! necesitamos una docena de funciones y números de campo "libres".
//!
//! Las funciones privadas (las que no están en las cabeceras públicas) se
//! buscan en tiempo de ejecución con `dlsym`: si una versión futura de macOS
//! las quita, el programa sigue arrancando y simplemente usa el plan B.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::NonNull;

use crate::geometry::Rect;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct CGSize {
    w: f64,
    h: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

type Ref = *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: Ref) -> Ref;
    fn CGEventCreateMouseEvent(source: Ref, mouse_type: u32, pos: CGPoint, button: u32) -> Ref;
    fn CGEventCreateKeyboardEvent(source: Ref, keycode: u16, key_down: bool) -> Ref;
    fn CGEventCreateScrollWheelEvent2(source: Ref, units: u32, wheel_count: u32, wheel1: i32, wheel2: i32, wheel3: i32) -> Ref;
    fn CGEventSetType(event: Ref, event_type: u32);
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventSetLocation(event: Ref, pos: CGPoint);
    fn CGEventGetLocation(event: Ref) -> CGPoint;
    fn CGEventSetIntegerValueField(event: Ref, field: u32, value: i64);
    fn CGEventSetDoubleValueField(event: Ref, field: u32, value: f64);
    fn CGEventPost(tap: u32, event: Ref);
    fn CGEventGetIntegerValueField(event: Ref, field: u32) -> i64;
    fn CGEventGetDoubleValueField(event: Ref, field: u32) -> f64;
    fn CGEventGetFlags(event: Ref) -> u64;
    fn CGEventGetType(event: Ref) -> u32;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGPreflightPostEventAccess() -> bool;
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(obj: *const c_void);
    fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, encoding: u32) -> Ref;
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn sysctlbyname(name: *const c_char, oldp: *mut c_void, oldlenp: *mut usize, newp: *mut c_void, newlen: usize) -> i32;
}

/// `RTLD_DEFAULT` en macOS: buscar el símbolo en todas las bibliotecas cargadas.
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
const UTF8: u32 = 0x0800_0100;

/// Dónde se "inyecta" el evento.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    /// `kCGHIDEventTap`: lo más abajo posible, como si viniera de un
    /// dispositivo de verdad (mueve el cursor, lo ve todo el sistema).
    Hid = 0,
    /// `kCGSessionEventTap`: un escalón más arriba (sesión del usuario).
    Session = 1,
}

/// Un `CGEvent` con liberación automática (`CFRelease` al salir de ámbito).
pub struct Event(NonNull<c_void>);

// Un CGEvent es un objeto de CoreFoundation: se puede crear en un hilo y
// postear desde otro (aquí nunca se comparte entre dos hilos a la vez).
unsafe impl Send for Event {}

impl Event {
    fn wrap(p: Ref) -> Option<Self> {
        NonNull::new(p).map(Event)
    }

    /// Evento vacío (`CGEventCreate(NULL)`): nace con la posición actual del
    /// puntero. Sirve para leerla y como base de los eventos de gesto.
    pub fn empty() -> Option<Self> {
        Self::wrap(unsafe { CGEventCreate(std::ptr::null_mut()) })
    }

    pub fn mouse(event_type: u32, pos: CGPoint, button: u32) -> Option<Self> {
        Self::wrap(unsafe { CGEventCreateMouseEvent(std::ptr::null_mut(), event_type, pos, button) })
    }

    pub fn key(keycode: u16, down: bool) -> Option<Self> {
        Self::wrap(unsafe { CGEventCreateKeyboardEvent(std::ptr::null_mut(), keycode, down) })
    }

    /// Scroll en píxeles (`kCGScrollEventUnitPixel` = 0) con dos ejes:
    /// `wheel1` vertical y `wheel2` horizontal.
    pub fn scroll_pixels(wheel1: i32, wheel2: i32) -> Option<Self> {
        Self::wrap(unsafe { CGEventCreateScrollWheelEvent2(std::ptr::null_mut(), 0, 2, wheel1, wheel2, 0) })
    }

    pub fn set_type(&self, event_type: u32) -> &Self {
        unsafe { CGEventSetType(self.0.as_ptr(), event_type) };
        self
    }

    pub fn set_flags(&self, flags: u64) -> &Self {
        unsafe { CGEventSetFlags(self.0.as_ptr(), flags) };
        self
    }

    pub fn set_location(&self, pos: CGPoint) -> &Self {
        unsafe { CGEventSetLocation(self.0.as_ptr(), pos) };
        self
    }

    pub fn location(&self) -> CGPoint {
        unsafe { CGEventGetLocation(self.0.as_ptr()) }
    }

    pub fn int(&self, field: u32, value: i64) -> &Self {
        unsafe { CGEventSetIntegerValueField(self.0.as_ptr(), field, value) };
        self
    }

    pub fn float(&self, field: u32, value: f64) -> &Self {
        unsafe { CGEventSetDoubleValueField(self.0.as_ptr(), field, value) };
        self
    }

    /// Lee un campo entero (para comprobar en las pruebas lo que se escribió).
    pub fn get_int(&self, field: u32) -> i64 {
        unsafe { CGEventGetIntegerValueField(self.0.as_ptr(), field) }
    }

    pub fn get_float(&self, field: u32) -> f64 {
        unsafe { CGEventGetDoubleValueField(self.0.as_ptr(), field) }
    }

    pub fn flags(&self) -> u64 {
        unsafe { CGEventGetFlags(self.0.as_ptr()) }
    }

    /// Tipo de evento (`CGEventType`, incluidos los no documentados).
    pub fn event_type(&self) -> u32 {
        unsafe { CGEventGetType(self.0.as_ptr()) }
    }

    /// El puntero `CGEventRef`, para pasárselo a otras API (p. ej.
    /// `+[NSEvent eventWithCGEvent:]`). Sigue siendo propiedad de `Event`.
    pub fn as_ptr(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    pub fn post(&self, tap: Tap) {
        unsafe { CGEventPost(tap as u32, self.0.as_ptr()) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0.as_ptr()) };
    }
}

/// Posición actual del puntero (puntos globales, origen arriba a la izquierda).
pub fn pointer_location() -> CGPoint {
    Event::empty().map(|e| e.location()).unwrap_or_default()
}

/// Rectángulos de todas las pantallas activas; la primera es la principal.
pub fn displays() -> Vec<Rect> {
    let mut ids = [0u32; 16];
    let mut n = 0u32;
    if unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) } != 0 {
        return Vec::new();
    }
    ids[..(n as usize).min(ids.len())]
        .iter()
        .map(|&id| {
            let r = unsafe { CGDisplayBounds(id) };
            Rect::new(r.origin.x, r.origin.y, r.size.w, r.size.h)
        })
        .collect()
}

/// ¿Puede este proceso postear eventos? (permiso de Accesibilidad /
/// "PostEvent" en Privacidad y seguridad). No muestra ningún diálogo.
pub fn can_post_events() -> bool {
    unsafe { CGPreflightPostEventAccess() }
}

/// ¿Tiene este proceso el permiso de Accesibilidad? No muestra ningún diálogo.
pub fn accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Versión mayor de macOS (15, 26, 27…), o 0 si no se puede leer.
pub fn macos_major() -> u32 {
    let mut buf = [0u8; 32];
    let mut len = buf.len();
    let ok = unsafe { sysctlbyname(c"kern.osproductversion".as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if ok != 0 {
        return 0;
    }
    let text = String::from_utf8_lossy(&buf[..len.min(buf.len())]);
    text.trim_end_matches('\0').split('.').next().and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn symbol(name: &CStr) -> Option<NonNull<c_void>> {
    NonNull::new(unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) })
}

/// Pide algo al Dock con la función privada `CoreDockSendNotification`
/// (p. ej. `"com.apple.expose.awake"` abre Mission Control). Devuelve `false`
/// si la función no existe en esta versión de macOS.
pub fn dock_notification(name: &CStr) -> bool {
    let Some(f) = symbol(c"CoreDockSendNotification") else {
        return false;
    };
    // Firma (no documentada): void CoreDockSendNotification(CFStringRef, int).
    let f: unsafe extern "C" fn(*const c_void, i32) = unsafe { std::mem::transmute(f.as_ptr()) };
    let s = unsafe { CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), UTF8) };
    if s.is_null() {
        return false;
    }
    unsafe {
        f(s, 0);
        CFRelease(s);
    }
    true
}

/// Identificador del escritorio (Space) activo, con la función privada
/// `CGSGetActiveSpace`. Solo se usa para comprobar las pruebas.
pub fn active_space() -> Option<u64> {
    let conn: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(symbol(c"CGSMainConnectionID")?.as_ptr()) };
    let get: unsafe extern "C" fn(i32) -> u64 = unsafe { std::mem::transmute(symbol(c"CGSGetActiveSpace")?.as_ptr()) };
    Some(unsafe { get(conn()) })
}

/// Número de escritorios de la primera pantalla (función privada
/// `CGSCopyManagedDisplaySpaces`). Hace falta para que el deslizamiento entre
/// escritorios siga a los dedos con la escala correcta.
pub fn space_count() -> Option<usize> {
    let conn: unsafe extern "C" fn() -> i32 = unsafe { std::mem::transmute(symbol(c"CGSMainConnectionID")?.as_ptr()) };
    let copy: unsafe extern "C" fn(i32) -> *const c_void =
        unsafe { std::mem::transmute(symbol(c"CGSCopyManagedDisplaySpaces")?.as_ptr()) };
    unsafe {
        let displays = copy(conn());
        if displays.is_null() {
            return None;
        }
        let mut count = None;
        if CFArrayGetCount(displays) > 0 {
            let display = CFArrayGetValueAtIndex(displays, 0);
            let key = CFStringCreateWithCString(std::ptr::null(), c"Spaces".as_ptr(), UTF8);
            if !display.is_null() && !key.is_null() {
                let spaces = CFDictionaryGetValue(display, key);
                if !spaces.is_null() {
                    count = Some(CFArrayGetCount(spaces) as usize);
                }
            }
            if !key.is_null() {
                CFRelease(key);
            }
        }
        CFRelease(displays);
        count
    }
}
