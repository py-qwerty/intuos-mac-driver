//! El icono de la barra de menús, su menú y el "vigilante": un temporizador
//! del hilo principal que cada cuarto de segundo comprueba el permiso de
//! Accesibilidad, las pantallas, si Pizarra está abierta… y pone el menú al día.
//!
//! Todo esto vive en el hilo principal porque AppKit (la interfaz de macOS)
//! solo se puede usar desde ahí.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplicationWillTerminateNotification, NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey,
    NSWorkspaceDidLaunchApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
    NSWorkspaceWillLaunchApplicationNotification, NSWorkspaceWillPowerOffNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSTimer};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::mac::app::{Shared, State};
use crate::mac::{icon, sys};

/// Cada cuánto se ejecuta el vigilante (segundos).
const TICK_SECS: f64 = 0.25;
/// Posición en el menú del aviso «Dar permiso…» cuando hace falta.
const PERMISSION_POSITION: usize = 5;

struct Tray {
    shared: Arc<Shared>,
    icon: TrayIcon,
    menu: Menu,
    status: MenuItem,
    pause: MenuItem,
    login: CheckMenuItem,
    permission: MenuItem,
    permission_shown: bool,
    /// Lo último que se pintó, para no tocar el menú si no cambia nada.
    drawn: Option<(State, bool)>,
    ticks: u64,
}

thread_local! {
    // `thread_local` = una variable por hilo. Aquí solo la usa el principal;
    // así el menú (que no se puede mover entre hilos) es accesible tanto
    // desde el temporizador como desde el aviso de «han pulsado un elemento».
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

fn tray_image(paused: bool) -> Option<Icon> {
    let img = icon::tray(paused);
    Icon::from_rgba(img.rgba, img.size, img.size).ok()
}

/// Crea el icono, el menú, el temporizador y los avisos de apagado. Hay que
/// llamarla desde el hilo principal cuando la app ya ha arrancado.
pub fn install(shared: Arc<Shared>, mtm: MainThreadMarker) -> Result<(), String> {
    let status = MenuItem::with_id("status", State::Searching.label(), false, None);
    let pause = MenuItem::with_id("pause", "Pausar el controlador", true, None);
    let settings = MenuItem::with_id("settings", "Ajustes…", true, None);
    let login = CheckMenuItem::with_id("login", "Abrir al iniciar sesión", true, false, None);
    let permission = MenuItem::with_id("permission", "Dar permiso de Accesibilidad…", true, None);
    let quit = MenuItem::with_id("quit", "Salir", true, None);

    let menu = Menu::new();
    menu.append_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &pause,
        &settings,
        &login,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .map_err(|e| e.to_string())?;

    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu.clone()))
        .with_tooltip("Intuos Driver");
    if let Some(image) = tray_image(shared.paused()) {
        // "Plantilla": macOS lo pinta claro u oscuro según la barra de menús.
        builder = builder.with_icon_templated(image);
    }
    let icon = builder.build().map_err(|e| e.to_string())?;

    // Qué hacer cuando se elige algo del menú (macOS avisa en el hilo principal).
    let for_menu = shared.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| on_menu(&for_menu, event.id().as_ref()))));

    let mut tray = Tray { shared: shared.clone(), icon, menu, status, pause, login, permission, permission_shown: false, drawn: None, ticks: 0 };
    tray.tick(mtm);
    TRAY.with_borrow_mut(|slot| *slot = Some(tray));

    // El temporizador: lo guarda el propio bucle de eventos de la app.
    let block = RcBlock::new(move |_: NonNull<NSTimer>| {
        if let Some(mtm) = MainThreadMarker::new() {
            TRAY.with_borrow_mut(|tray| {
                if let Some(tray) = tray {
                    tray.tick(mtm);
                }
            });
        }
    });
    // SAFETY: el bloque no captura nada que no pueda vivir para siempre, y el
    // temporizador se ejecuta en este mismo hilo (el principal).
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(TICK_SECS, true, &block) };

    // Si la app termina por otra vía (⌘Q, cerrar sesión, apagar el Mac),
    // macOS avisa antes: es el momento de devolver la tableta a modo ratón.
    let for_exit = shared.clone();
    let on_exit = RcBlock::new(move |_: NonNull<NSNotification>| for_exit.shutdown());
    // SAFETY: los nombres de aviso son constantes del sistema y el bloque
    // solo usa `Shared`, que se puede usar desde cualquier hilo.
    unsafe {
        // Los centros de avisos se quedan con el bloque; no hace falta
        // guardar lo que devuelven porque nunca nos damos de baja.
        let _ = NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillTerminateNotification),
            None,
            None,
            &on_exit,
        );
        let _ = NSWorkspace::sharedWorkspace().notificationCenter().addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceWillPowerOffNotification),
            None,
            None,
            &on_exit,
        );
    }
    watch_pizarra(&shared);
    Ok(())
}

/// Pide a macOS que avise cuando se abre o se cierra una app, para ceder la
/// tableta a Pizarra cuanto antes (el vigilante lo comprueba también cada
/// segundo, por si acaso).
fn watch_pizarra(shared: &Arc<Shared>) {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // Al abrirse una app: ¿es Pizarra? El aviso «va a abrirse» llega antes de
    // que la app arranque, así nos da tiempo a soltar la tableta.
    let for_launch = shared.clone();
    let on_launch = RcBlock::new(move |notification: NonNull<NSNotification>| {
        // SAFETY: macOS entrega un aviso válido mientras dura la llamada, y
        // la clave es una cadena constante del sistema.
        let (notification, key) = unsafe { (notification.as_ref(), NSWorkspaceApplicationKey) };
        let app = notification
            .userInfo()
            .and_then(|info| info.objectForKey(key))
            .and_then(|app| app.downcast::<NSRunningApplication>().ok());
        if app.and_then(|app| app.bundleIdentifier()).is_some_and(|id| id.to_string() == sys::PIZARRA_BUNDLE_ID) {
            for_launch.pizarra.store(true, Ordering::SeqCst);
        }
    });
    // Al cerrarse una app: volver a mirar si Pizarra sigue abierta.
    let for_quit = shared.clone();
    let on_quit = RcBlock::new(move |_: NonNull<NSNotification>| {
        for_quit.pizarra.store(sys::pizarra_running(), Ordering::SeqCst);
    });
    // SAFETY: nombres de aviso constantes del sistema; los bloques solo usan
    // `Shared` (apto para cualquier hilo) y llamadas de solo lectura.
    unsafe {
        for name in [NSWorkspaceWillLaunchApplicationNotification, NSWorkspaceDidLaunchApplicationNotification] {
            let _ = center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &on_launch);
        }
        let _ = center.addObserverForName_object_queue_usingBlock(Some(NSWorkspaceDidTerminateApplicationNotification), None, None, &on_quit);
    }
}

/// Se ha elegido un elemento del menú.
fn on_menu(shared: &Arc<Shared>, id: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    match id {
        "pause" => shared.set_paused(!shared.paused()),
        "settings" => open_settings(shared, mtm),
        "login" => toggle_login_item(shared, mtm),
        "permission" => {
            sys::request_accessibility();
            open_settings(shared, mtm);
        }
        "quit" => {
            shared.shutdown();
            std::process::exit(0);
        }
        _ => {}
    }
    refresh();
}

/// Enseña la ventana de Ajustes.
pub fn open_settings(shared: &Shared, mtm: MainThreadMarker) {
    sys::show_settings_window(mtm);
    shared.window_visible.store(true, Ordering::Relaxed);
    shared.repaint();
}

/// Cambia «Abrir al iniciar sesión». Si macOS no deja, se explica en la
/// ventana de Ajustes.
pub fn toggle_login_item(shared: &Shared, mtm: MainThreadMarker) {
    let wanted = !shared.login_item.load(Ordering::Relaxed);
    if let Err(message) = sys::set_login_item(wanted) {
        *shared.notice.lock().unwrap() = Some(format!("No se ha podido cambiar «Abrir al iniciar sesión». {message}"));
        open_settings(shared, mtm);
    }
    shared.login_item.store(sys::login_item_enabled(), Ordering::Relaxed);
}

/// Pone el menú al día ahora mismo (sin esperar al temporizador).
pub fn refresh() {
    // `try_borrow_mut`: si ya se está usando (no debería), se deja para el
    // siguiente tic en vez de provocar un error.
    TRAY.with(|cell| {
        if let Ok(mut tray) = cell.try_borrow_mut()
            && let Some(tray) = tray.as_mut()
        {
            tray.redraw();
        }
    });
}

impl Tray {
    /// Un tic del vigilante.
    fn tick(&mut self, mtm: MainThreadMarker) {
        let shared = self.shared.clone();
        let first = self.ticks == 0;
        self.ticks += 1;

        // Permiso de Accesibilidad: mientras falte se mira en cada tic (para
        // arrancar en cuanto el usuario lo conceda); después, cada 2 s por si
        // lo quita. En el modo de demostración se da por concedido.
        let was = shared.trusted.load(Ordering::SeqCst);
        if first || !was || self.ticks.is_multiple_of(8) {
            let now = shared.demo || sys::accessibility_trusted();
            shared.trusted.store(now, Ordering::SeqCst);
            if was && !now {
                // Lo han quitado: enseñar la ventana que lo explica.
                open_settings(&shared, mtm);
            }
        }

        // Una vez por segundo: Pizarra, pantallas e inicio de sesión.
        if first || self.ticks.is_multiple_of(4) {
            shared.pizarra.store(sys::pizarra_running(), Ordering::SeqCst);
            shared.set_screens(sys::screens());
            shared.login_item.store(sys::login_item_enabled(), Ordering::Relaxed);
        }

        shared.save_if_dirty();
        self.redraw();

        // Mantener al día la ventana (estado, detector de botones…).
        shared.window_visible.store(sys::settings_window_visible(mtm), Ordering::Relaxed);
        shared.repaint();
    }

    fn redraw(&mut self) {
        let state = self.shared.state();
        let login = self.shared.login_item.load(Ordering::Relaxed);
        if self.drawn == Some((state, login)) {
            return;
        }
        let paused = state == State::Paused;
        if self.drawn.map(|(s, _)| s == State::Paused) != Some(paused) {
            let _ = self.icon.set_icon_templated(tray_image(paused));
        }
        self.status.set_text(state.label());
        self.pause.set_text(if paused { "Activar el controlador" } else { "Pausar el controlador" });
        let _ = self.icon.set_tooltip(Some(format!("Intuos Driver — {}", state.label())));
        self.login.set_checked(login);

        // El aviso del permiso solo aparece si falta.
        let needs_permission = state == State::NoPermission;
        if needs_permission != self.permission_shown {
            let result = if needs_permission {
                self.menu.insert(&self.permission, PERMISSION_POSITION)
            } else {
                self.menu.remove(&self.permission)
            };
            if result.is_ok() {
                self.permission_shown = needs_permission;
            }
        }
        self.drawn = Some((state, login));
    }
}
