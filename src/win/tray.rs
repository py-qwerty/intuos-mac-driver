//! El icono de la bandeja del sistema (junto al reloj), su menú y el
//! "vigilante": un temporizador del hilo principal que cada cuarto de segundo
//! comprueba las pantallas, si Pizarra tiene el foco… y pone el menú al día.
//!
//! Es la versión de Windows de `mac::tray`, con las mismas funciones públicas.
//! El icono y el menú solo se pueden usar desde el hilo de la interfaz (el que
//! tiene el bucle de mensajes de Windows), por eso viven en un `thread_local`.

use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::SetTimer;

use crate::app::icon;
use crate::app::state::{Shared, State};
use crate::win::sys;

/// Cada cuánto se ejecuta el vigilante (milisegundos).
const TICK_MS: u32 = 250;

struct Tray {
    shared: Arc<Shared>,
    icon: TrayIcon,
    status: MenuItem,
    pause: MenuItem,
    draw: CheckMenuItem,
    login: CheckMenuItem,
    /// Lo último que se pintó, para no tocar el menú si no cambia nada.
    drawn: Option<(State, bool, bool)>,
    ticks: u64,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// El icono de la app a 32 px; en pausa, medio transparente. (En Windows no
/// hay iconos "plantilla" como en macOS: uno de color se ve igual de bien con
/// la barra de tareas clara u oscura.)
fn tray_image(paused: bool) -> Option<Icon> {
    let mut img = icon::app_icon(32);
    if paused {
        for px in img.rgba.as_chunks_mut::<4>().0 {
            px[3] /= 3;
        }
    }
    Icon::from_rgba(img.rgba, img.size, img.size).ok()
}

/// Crea el icono, el menú y el temporizador. Hay que llamarla desde el hilo
/// de la interfaz cuando la app ya ha arrancado.
pub fn install(shared: Arc<Shared>) -> Result<(), String> {
    let status = MenuItem::with_id("status", State::Searching.label(), false, None);
    let draw = CheckMenuItem::with_id("draw", "Pintar en pantalla", false, false, None);
    let pause = MenuItem::with_id("pause", "Pausar el controlador", true, None);
    let settings = MenuItem::with_id("settings", "Ajustes…", true, None);
    let login = CheckMenuItem::with_id("login", "Abrir al iniciar sesión", true, false, None);
    let quit = MenuItem::with_id("quit", "Salir", true, None);

    let menu = Menu::new();
    menu.append_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &draw,
        &pause,
        &settings,
        &login,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .map_err(|e| e.to_string())?;

    let mut builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Intuos Driver");
    if let Some(image) = tray_image(shared.paused()) {
        builder = builder.with_icon(image);
    }
    let icon = builder.build().map_err(|e| e.to_string())?;

    let for_menu = shared.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| on_menu(&for_menu, event.id().as_ref()))));

    let mut tray = Tray { shared, icon, status, pause, draw, login, drawn: None, ticks: 0 };
    tray.tick();
    TRAY.with_borrow_mut(|slot| *slot = Some(tray));

    // Temporizador del hilo: Windows llama a `on_timer` desde el bucle de
    // mensajes de este mismo hilo (el de la interfaz).
    unsafe extern "system" fn on_timer(_: HWND, _: u32, _: usize, _: u32) {
        TRAY.with(|cell| {
            if let Ok(mut tray) = cell.try_borrow_mut()
                && let Some(tray) = tray.as_mut()
            {
                tray.tick();
            }
        });
    }
    // SAFETY: temporizador sin ventana; `on_timer` no usa datos prestados.
    if unsafe { SetTimer(std::ptr::null_mut(), 0, TICK_MS, Some(on_timer)) } == 0 {
        return Err("no se ha podido crear el temporizador".into());
    }
    Ok(())
}

/// Se ha elegido un elemento del menú (Windows avisa en el hilo de la interfaz).
fn on_menu(shared: &Arc<Shared>, id: &str) {
    match id {
        "pause" => shared.set_paused(!shared.paused()),
        "draw" => shared.toggle_drawing(),
        "settings" => open_settings(shared),
        "login" => toggle_login_item(shared),
        "quit" => {
            shared.shutdown();
            std::process::exit(0);
        }
        _ => {}
    }
    refresh();
}

/// Enseña la ventana de Ajustes.
pub fn open_settings(shared: &Shared) {
    sys::show_settings_window();
    shared.window_visible.store(true, Ordering::Relaxed);
    shared.repaint();
}

/// Cambia «Abrir al iniciar sesión». Si falla, se explica en la ventana.
pub fn toggle_login_item(shared: &Shared) {
    let wanted = !shared.login_item.load(Ordering::Relaxed);
    if let Err(message) = sys::set_login_item(wanted) {
        *shared.notice.lock().unwrap() = Some(format!("No se ha podido cambiar «Abrir al iniciar sesión». {message}"));
        open_settings(shared);
    }
    shared.login_item.store(sys::login_item_enabled(), Ordering::Relaxed);
}

/// Pone el menú al día ahora mismo (sin esperar al temporizador).
pub fn refresh() {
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
    fn tick(&mut self) {
        let shared = self.shared.clone();
        let first = self.ticks == 0;
        self.ticks += 1;
        if first {
            shared.trusted.store(true, Ordering::SeqCst); // en Windows no hay permiso que pedir
        }
        // ¿Tiene Pizarra el foco? Se mira en cada tic para cederle la tableta
        // (o recuperarla) enseguida.
        shared.pizarra.store(sys::pizarra_frontmost(), Ordering::SeqCst);

        // Una vez por segundo: pantallas e inicio de sesión.
        if first || self.ticks.is_multiple_of(4) {
            shared.set_screens(sys::screens());
            shared.login_item.store(sys::login_item_enabled(), Ordering::Relaxed);
        }
        shared.save_if_dirty();
        self.redraw();
        shared.window_visible.store(sys::settings_window_visible(), Ordering::Relaxed);
        shared.repaint();
    }

    fn redraw(&mut self) {
        let state = self.shared.state();
        let login = self.shared.login_item.load(Ordering::Relaxed);
        let drawing = self.shared.drawing();
        if self.drawn == Some((state, login, drawing)) {
            return;
        }
        let paused = state == State::Paused;
        if self.drawn.map(|(s, ..)| s == State::Paused) != Some(paused) {
            let _ = self.icon.set_icon(tray_image(paused));
        }
        self.status.set_text(state.label());
        self.pause.set_text(if paused { "Activar el controlador" } else { "Pausar el controlador" });
        let _ = self.icon.set_tooltip(Some(format!("Intuos Driver — {}", state.label())));
        self.login.set_checked(login);
        // Pintar solo tiene sentido con la tableta funcionando (o para salir).
        self.draw.set_checked(drawing);
        self.draw.set_enabled(drawing || state == State::Connected);
        self.drawn = Some((state, login, drawing));
    }
}
