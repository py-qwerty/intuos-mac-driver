//! Intuos Driver: la aplicación de la barra de menús (macOS) o de la bandeja
//! del sistema (Windows).
//!
//! Aquí solo se arranca todo; el trabajo está en la biblioteca (`intuos`):
//! - `intuos::app::state`: estado compartido e hilo del motor;
//! - `intuos::app::ui`: ventana de Ajustes;
//! - `intuos::platform::tray`: icono y menú (barra de menús o bandeja).

// En Windows, que no se abra una ventana negra de consola junto a la app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(any(target_os = "macos", windows)))]
fn main() {
    eprintln!("Este controlador solo funciona en macOS y Windows.");
}

#[cfg(any(target_os = "macos", windows))]
fn main() -> eframe::Result {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;

    use eframe::egui;
    use intuos::config::Config;
    use intuos::app::state::{self, Shared};
    use intuos::app::{device, icon, ui};
    use intuos::platform::{overlay, sys, tray};

    const HELP: &str = "\
Intuos Driver: controlador de la Wacom Intuos PT S para macOS y Windows.

Uso: intuos-mac-driver [opciones]

  --ajustes        Abre la ventana de Ajustes al arrancar.
  --sin-tableta    Modo de pruebas: no abre la tableta ni manda eventos.
  --demo           Como --sin-tableta y, además, no exige el permiso de
                   Accesibilidad (para ver la ventana de Ajustes).
  --icono RUTA     Escribe el icono de la app (PNG de 1024 px) y termina.
  --help           Esta ayuda.";

    sys::init();

    // --- Opciones de la línea de órdenes ---
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has("--help") || has("-h") {
        println!("{HELP}");
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--icono") {
        let Some(path) = args.get(i + 1) else {
            eprintln!("Falta la ruta: --icono RUTA");
            std::process::exit(2);
        };
        if let Err(e) = icon::write_png(&icon::app_icon(1024), std::path::Path::new(path)) {
            eprintln!("No se ha podido escribir {path}: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let demo = has("--demo");
    let no_tablet = demo || has("--sin-tableta");

    // Dos copias a la vez se pelearían por la tableta.
    if sys::already_running() {
        eprintln!("Intuos Driver ya está abierto (mira en {}).", sys::TRAY_PLACE);
        return Ok(());
    }

    // --- Estado compartido e hilos ---
    let shared = Shared::new(Config::load(), sys::screens(), no_tablet, demo);
    let trusted = demo || sys::accessibility_trusted();
    shared.trusted.store(trusted, Ordering::SeqCst);
    // Hay que saber si Pizarra tiene el foco antes de arrancar el motor: si
    // no, en el primer instante le quitaríamos la tableta.
    shared.pizarra.store(sys::pizarra_frontmost(), Ordering::SeqCst);

    // Canal por el que los lectores USB mandan los paquetes al motor.
    let (tx, rx) = mpsc::channel();
    state::start_engine(shared.clone(), rx);
    if !no_tablet {
        device::start(shared.control.clone(), tx.clone());
    }

    // Ctrl+C o `kill`: apagado ordenado (devolver la tableta a modo ratón).
    #[cfg(unix)]
    {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        let shared = shared.clone();
        let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP]).expect("señales");
        std::thread::Builder::new()
            .name("señales".into())
            .spawn(move || {
                if signals.forever().next().is_some() {
                    shared.shutdown();
                    std::process::exit(0);
                }
            })
            .expect("hilo de señales");
    }
    // Si algo falla de forma inesperada (un "panic"), también se suelta la
    // tableta antes de terminar.
    {
        let shared = shared.clone();
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            default_hook(info);
            shared.shutdown();
            std::process::exit(1);
        }));
    }

    // --- Interfaz: ventana de Ajustes (oculta) + icono de la barra de menús ---
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(sys::WINDOW_TITLE)
            .with_inner_size([1040.0, 760.0])
            .with_min_inner_size([780.0, 520.0]),
        // App "accesoria": sin icono en el Dock (también lo dice el
        // Info.plist del .app con LSUIElement; esto vale para `cargo run`).
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder.with_activation_policy(ActivationPolicy::Accessory);
            // No quitarle el foco a la app que se esté usando al arrancar
            // (p. ej. al iniciar sesión).
            builder.with_activate_ignoring_other_apps(false);
        })),
        ..Default::default()
    };
    // La ventana empieza oculta, salvo que falte el permiso (hay que explicarlo).
    let start_hidden = trusted && !has("--ajustes");
    let for_ui = shared.clone();
    let result = eframe::run_native(
        "Intuos Driver",
        options,
        Box::new(move |cc| {
            // Guardar el contexto de egui para poder pedir repintados desde
            // otros hilos (p. ej. el motor, cuando se pulsa un botón).
            let _ = for_ui.ctx.set(cc.egui_ctx.clone());
            tray::install(for_ui.clone())?;
            // La ventana del modo «pintar en pantalla» (se crea al usarla).
            overlay::install(for_ui.clone());
            Ok(Box::new(ui::SettingsApp::new(for_ui, &cc.egui_ctx, start_hidden)))
        }),
    );
    // Normalmente no se llega aquí (se sale por el menú), pero por si acaso.
    drop(tx);
    shared.shutdown();
    result
}
