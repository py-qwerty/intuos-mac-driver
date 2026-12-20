//! Llamadas sueltas a macOS que necesita la aplicación: pantallas, permiso de
//! Accesibilidad, abrir al iniciar sesión, saber si Pizarra tiene el foco y manejar la
//! ventana de Ajustes.
//!
//! Aquí está casi todo el `unsafe` de la app: son llamadas directas a las
//! bibliotecas del sistema (escritas en C y Objective-C), y Rust no puede
//! comprobar por nosotros que se usan bien.

use std::ffi::c_void;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSRunningApplication, NSWindow, NSWorkspace};
use objc2_core_graphics::{CGDisplayBounds, CGError, CGGetActiveDisplayList, CGMainDisplayID};
use objc2_foundation::{NSBundle, NSDictionary, NSNumber, NSString, NSURL};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::geometry::Rect;
use crate::app::state::Screens;

/// Identificador de la app Pizarra (del otro proyecto).
pub const PIZARRA_BUNDLE_ID: &str = "io.github.py-qwerty.pizarra";
/// Título de la ventana de Ajustes (también sirve para encontrarla).
pub const WINDOW_TITLE: &str = "Ajustes de Intuos Driver";
/// Dónde está el icono de la app (para los textos de la ventana).
pub const TRAY_PLACE: &str = "la barra de menús";
/// Explicación de «Abrir al iniciar sesión».
pub const LOGIN_HELP: &str = "Arranca el controlador solo al encender el Mac.";
/// macOS exige el permiso de Accesibilidad para inyectar eventos.
pub const NEEDS_PERMISSION: bool = true;

/// Se llama al principio de `main` (en macOS no hay nada que preparar).
pub fn init() {}

/// Escala de la interfaz del modo pintar: en macOS todo va en puntos, así
/// que 1 (macOS ya agranda los puntos en las pantallas Retina).
pub fn ui_scale() -> f64 {
    1.0
}

// ------------------------------------------------------------ Pantallas

/// Las pantallas conectadas ahora mismo, en puntos globales (el mismo sistema
/// de coordenadas que usan los eventos del ratón: origen arriba a la izquierda
/// de la pantalla principal).
pub fn screens() -> Screens {
    let rect = |id| {
        let b = CGDisplayBounds(id);
        Rect::new(b.origin.x, b.origin.y, b.size.width, b.size.height)
    };
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    // SAFETY: se pasa un búfer de 16 huecos y su tamaño; macOS escribe como
    // mucho esos y deja en `count` cuántos ha escrito.
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    let all = if err == CGError::Success { ids[..count as usize].iter().map(|&id| rect(id)).collect() } else { Vec::new() };
    Screens { main: rect(CGMainDisplayID()), all }
}

// ------------------------------------------------- Permiso de Accesibilidad

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
    /// Clave del diccionario de opciones: «enseña el aviso del sistema».
    static kAXTrustedCheckOptionPrompt: *const c_void;
}

/// ¿Tiene la app permiso de Accesibilidad? Sin él, macOS ignora los eventos
/// de ratón y teclado que intentemos mandar.
pub fn accessibility_trusted() -> bool {
    // SAFETY: función de C sin argumentos; se puede llamar desde cualquier hilo.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Pide el permiso: macOS enseña su aviso (la primera vez) y añade la app a
/// la lista de Accesibilidad, y además se abre ese panel de Ajustes del Sistema.
pub fn request_accessibility() {
    // SAFETY: la clave es una cadena constante del sistema (un `CFString`, que
    // es intercambiable con `NSString`), y el diccionario vive hasta el final
    // de la llamada.
    unsafe {
        let key: &NSString = &*(kAXTrustedCheckOptionPrompt as *const NSString);
        let options = NSDictionary::<NSString, NSNumber>::from_slices(&[key], &[&*NSNumber::new_bool(true)]);
        AXIsProcessTrustedWithOptions(&*options as *const NSDictionary<NSString, NSNumber> as *const c_void);
    }
    open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility");
}

/// Abre una dirección con la app que le corresponda (aquí, Ajustes del Sistema).
pub fn open_url(url: &str) {
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

// ------------------------------------------------- Abrir al iniciar sesión

/// ¿Se está ejecutando desde un `.app`? (y no con `cargo run`). Abrir al
/// iniciar sesión solo funciona con el `.app`.
pub fn is_bundled() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

/// ¿Está la app registrada para abrirse al iniciar sesión?
pub fn login_item_enabled() -> bool {
    if !is_bundled() {
        return false;
    }
    // SAFETY: llamadas normales de Objective-C a un objeto del sistema.
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

/// Activa o desactiva «Abrir al iniciar sesión». Devuelve un mensaje (en
/// español) si no se ha podido.
pub fn set_login_item(enabled: bool) -> Result<(), String> {
    if !is_bundled() {
        return Err("Solo funciona con la app empaquetada (Intuos Driver.app), no con «cargo run».".into());
    }
    // SAFETY: como en `login_item_enabled`.
    let result = unsafe {
        let service = SMAppService::mainAppService();
        if enabled { service.registerAndReturnError() } else { service.unregisterAndReturnError() }
    };
    result.map_err(|e| format!("macOS no lo ha permitido: {}", e.localizedDescription()))
}

// ------------------------------------------------------------ Otras apps

/// ¿Es esta app Pizarra? Se mira su identificador y, por si se ha lanzado
/// sin empaquetar (`cargo run`), también el nombre del ejecutable.
pub fn is_pizarra(app: &NSRunningApplication) -> bool {
    match app.bundleIdentifier() {
        Some(id) => id.to_string() == PIZARRA_BUNDLE_ID,
        None => app.executableURL().and_then(|u| u.lastPathComponent()).is_some_and(|name| name.to_string() == "pizarra"),
    }
}

/// ¿Está Pizarra en primer plano (es la app que tiene el foco)? Solo entonces
/// se le cede la tableta; con el foco en otra app, la tableta sigue
/// funcionando como siempre.
pub fn pizarra_frontmost() -> bool {
    NSWorkspace::sharedWorkspace().frontmostApplication().is_some_and(|app| is_pizarra(&app))
}

/// ¿Hay ya otra copia de esta app en marcha? (dos se pelearían por la tableta)
pub fn already_running() -> bool {
    let Some(id) = NSBundle::mainBundle().bundleIdentifier() else {
        return false;
    };
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&id).count() > 1
}

// ------------------------------------------------------------ USB

unsafe extern "C" {
    /// En `usb_reset.c` (se compila con `build.rs`).
    fn intuos_usb_reenumerate(vid: i32, pid: i32) -> i32;
}

/// Reinicia la conexión USB del dispositivo (como desenchufarlo y volver a
/// enchufarlo). Devuelve si ha ido bien.
pub fn reset_usb(vid: u16, pid: u16) -> bool {
    // SAFETY: función C sin estado compartido; solo usa IOKit.
    unsafe { intuos_usb_reenumerate(vid as i32, pid as i32) == 0 }
}

// ------------------------------------------------------ Ventana de Ajustes
//
// Estas funciones solo hacen algo desde el hilo principal (AppKit lo exige);
// desde otro hilo no hacen nada.

fn settings_window() -> Option<Retained<NSWindow>> {
    let mtm = MainThreadMarker::new()?;
    NSApplication::sharedApplication(mtm).windows().iter().find(|w| w.title().to_string() == WINDOW_TITLE)
}

/// Trae la ventana de Ajustes al frente. Se hace con AppKit directamente
/// porque, mientras la ventana está oculta, egui no dibuja.
pub fn show_settings_window() {
    if let Some(window) = settings_window()
        && let Some(mtm) = MainThreadMarker::new()
    {
        // La app no tiene icono en el Dock: hay que activarla a mano para
        // que la ventana no salga detrás de las demás.
        NSApplication::sharedApplication(mtm).activate();
        window.makeKeyAndOrderFront(None);
    }
}

/// Oculta la ventana de Ajustes (la app sigue en la barra de menús).
pub fn hide_settings_window() {
    if let Some(window) = settings_window() {
        window.orderOut(None);
    }
}

/// Opacidad de la ventana (0 = invisible, 1 = normal). Sirve para que no se
/// vea un destello al arrancar con la ventana oculta: eframe siempre enseña
/// la ventana tras pintar el primer fotograma, así que se arranca
/// transparente y se oculta justo después.
pub fn set_settings_window_alpha(alpha: f64) {
    if let Some(window) = settings_window() {
        window.setAlphaValue(alpha);
    }
}

/// ¿Está la ventana de Ajustes a la vista?
pub fn settings_window_visible() -> bool {
    settings_window().is_some_and(|w| w.isVisible())
}
