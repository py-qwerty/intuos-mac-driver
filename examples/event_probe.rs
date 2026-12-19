//! Sonda de eventos: una ventana que imprime por consola los `NSEvent` que
//! recibe. Sirve para comprobar *de verdad* qué llega a las apps cuando el
//! `Injector` postea algo.
//!
//! Uso:
//!
//! ```text
//! cargo run --example event_probe                 # solo mirar (cierra con Ctrl-C)
//! cargo run --example event_probe -- --auto       # inyecta la batería básica y sale
//! cargo run --example event_probe -- --auto pen,scroll,magnify
//! ```
//!
//! Pruebas de `--auto`: `pen`, `mouse`, `scroll`, `magnify`, `rotate`, `keys`
//! (las básicas, todas dentro de la ventana) y, solo si se piden por nombre
//! porque se ven en toda la pantalla: `swipe-h` (va al escritorio vecino y
//! vuelve), `swipe-v` (abre y cierra Mission Control), `mission`, `expose`,
//! `desktop`, `spaces` (acciones de sistema; se deshacen solas).
//!
//! Con `--fallback` los gestos usan el plan B (atajos) en vez del gesto real.
//! Con `--native-spaces`, `SpaceLeft/Right` usan un deslizamiento sintético.
//!
//! Con `--dry` no se postea nada (no hace falta ningún permiso): se construyen
//! los eventos, se convierten con `+[NSEvent eventWithCGEvent:]` y se imprime
//! cómo los lee AppKit. Ejemplo: `cargo run --example event_probe -- --dry`.
//!
//! El proceso que lo ejecuta necesita permiso de Accesibilidad.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    probe::run();
}

#[cfg(target_os = "macos")]
mod probe {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use intuos::mac::inject::{GestureMode, Injector, Options, cg};
    use intuos::output::{Action, Keys, Momentum, MouseButton, Out, Phase};
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventMask, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};

    /// Lo pone a `true` el hilo que inyecta cuando ha terminado.
    static DONE: AtomicBool = AtomicBool::new(false);
    /// ¿Es nuestra app la que está en primer plano? (lo actualiza el hilo principal)
    static ACTIVE: AtomicBool = AtomicBool::new(false);

    const W: f64 = 520.0;
    const H: f64 = 360.0;

    pub fn run() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let auto = args.iter().any(|a| a == "--auto");
        let fallback = args.iter().any(|a| a == "--fallback");
        let dry = args.iter().any(|a| a == "--dry");
        let tests: Vec<String> = args.iter().filter(|a| !a.starts_with("--")).flat_map(|a| a.split(',').map(str::to_owned)).collect();

        println!("permisos: AXIsProcessTrusted={} CGPreflightPostEventAccess={}", cg::accessibility_trusted(), cg::can_post_events());
        println!("macOS {} · pantallas {:?}", cg::macos_major(), cg::displays());
        println!("escritorios: {:?} · activo: {:?}", cg::space_count(), cg::active_space());

        if dry {
            // Sin ventana y sin postear: construir los eventos y preguntarle a
            // AppKit cómo los lee.
            let main = cg::displays().first().copied().unwrap_or_default();
            inject((main.x + main.w / 2.0, main.y + main.h / 2.0), &tests, fallback, true);
            return;
        }

        let mtm = MainThreadMarker::new().expect("hay que arrancar en el hilo principal");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);

        // Ventana centrada en la pantalla principal. AppKit mide desde abajo a
        // la izquierda; CoreGraphics (y `Out`) desde arriba a la izquierda.
        let main = cg::displays().first().copied().unwrap_or_default();
        let origin = NSPoint::new((main.w - W) / 2.0, (main.h - H) / 2.0);
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
        let window: Retained<NSWindow> = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(mtm.alloc(), NSRect::new(origin, NSSize::new(W, H)), style, NSBackingStoreType::Buffered, false)
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str("Sonda de eventos (intuos-mac-driver)"));
        window.setAcceptsMouseMovedEvents(true);
        window.setLevel(3); // flotante: siempre encima, para que los clics de prueba caigan aquí
        window.makeKeyAndOrderFront(None);
        app.finishLaunching();
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);

        // Centro de la ventana en coordenadas globales de CoreGraphics.
        let center = (main.x + main.w / 2.0, main.y + main.h / 2.0);

        if auto {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(900));
                inject(center, &tests, fallback, false);
                std::thread::sleep(Duration::from_millis(500));
                DONE.store(true, Ordering::SeqCst);
            });
        }

        // Bucle de eventos a mano: sacar cada evento, imprimirlo y dejar que
        // AppKit lo procese como siempre.
        let start = Instant::now();
        while !DONE.load(Ordering::SeqCst) && window.isVisible() {
            ACTIVE.store(app.isActive(), Ordering::SeqCst);
            let until = NSDate::dateWithTimeIntervalSinceNow(0.05);
            let event = unsafe { app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), NSDefaultRunLoopMode, true) };
            if let Some(event) = event {
                if let Some(line) = describe(&event) {
                    println!("[{:7.3}] {line}", start.elapsed().as_secs_f64());
                }
                app.sendEvent(&event);
            }
        }
    }

    fn type_name(t: usize) -> &'static str {
        match t {
            1 => "leftMouseDown",
            2 => "leftMouseUp",
            3 => "rightMouseDown",
            4 => "rightMouseUp",
            5 => "mouseMoved",
            6 => "leftMouseDragged",
            7 => "rightMouseDragged",
            8 => "mouseEntered",
            9 => "mouseExited",
            10 => "keyDown",
            11 => "keyUp",
            12 => "flagsChanged",
            13 => "appKitDefined",
            14 => "systemDefined",
            15 => "applicationDefined",
            16 => "periodic",
            17 => "cursorUpdate",
            18 => "rotate",
            19 => "beginGesture",
            20 => "endGesture",
            22 => "scrollWheel",
            23 => "tabletPoint",
            24 => "tabletProximity",
            25 => "otherMouseDown",
            26 => "otherMouseUp",
            27 => "otherMouseDragged",
            29 => "gesture",
            30 => "magnify",
            31 => "swipe",
            32 => "smartMagnify",
            34 => "pressure",
            37 => "directTouch",
            _ => "?",
        }
    }

    /// Una línea con lo interesante del evento. Cada propiedad de `NSEvent`
    /// solo es válida para ciertos tipos (pedir `magnification` a un evento de
    /// ratón lanza una excepción), por eso se mira el tipo antes.
    fn describe(e: &NSEvent) -> Option<String> {
        let t: usize = unsafe { msg_send![e, type] };
        let name = type_name(t);
        let mut s = format!("{name}({t})");
        match t {
            1..=7 | 25..=27 => {
                let subtype: i16 = unsafe { msg_send![e, subtype] };
                let pressure: f32 = unsafe { msg_send![e, pressure] };
                let clicks: isize = if t == 5 { 0 } else { unsafe { msg_send![e, clickCount] } };
                let button: isize = unsafe { msg_send![e, buttonNumber] };
                let loc: NSPoint = unsafe { msg_send![e, locationInWindow] };
                let dx: f64 = unsafe { msg_send![e, deltaX] };
                let dy: f64 = unsafe { msg_send![e, deltaY] };
                s += &format!(" subtype={subtype} pressure={pressure:.3} clickCount={clicks} button={button} loc=({:.1},{:.1}) delta=({dx:.1},{dy:.1})", loc.x, loc.y);
                if subtype == 1 {
                    s += &tablet_point(e);
                }
                if subtype == 2 {
                    s += &tablet_proximity(e);
                }
            }
            23 => {
                let pressure: f32 = unsafe { msg_send![e, pressure] };
                s += &format!(" pressure={pressure:.3}{}", tablet_point(e));
            }
            24 => s += &tablet_proximity(e),
            22 => {
                let phase: usize = unsafe { msg_send![e, phase] };
                let momentum: usize = unsafe { msg_send![e, momentumPhase] };
                let dx: f64 = unsafe { msg_send![e, scrollingDeltaX] };
                let dy: f64 = unsafe { msg_send![e, scrollingDeltaY] };
                let lx: f64 = unsafe { msg_send![e, deltaX] };
                let ly: f64 = unsafe { msg_send![e, deltaY] };
                let precise: bool = unsafe { msg_send![e, hasPreciseScrollingDeltas] };
                s += &format!(" phase={phase} momentumPhase={momentum} scrollingDelta=({dx:.2},{dy:.2}) delta=({lx:.2},{ly:.2}) precise={precise}");
            }
            30 => {
                let phase: usize = unsafe { msg_send![e, phase] };
                let m: f64 = unsafe { msg_send![e, magnification] };
                s += &format!(" phase={phase} magnification={m:.4}");
            }
            18 => {
                let phase: usize = unsafe { msg_send![e, phase] };
                let r: f32 = unsafe { msg_send![e, rotation] };
                s += &format!(" phase={phase} rotation={r:.3}");
            }
            19 | 20 | 29 | 31 | 32 => {
                let phase: usize = unsafe { msg_send![e, phase] };
                let subtype: i16 = unsafe { msg_send![e, subtype] };
                s += &format!(" subtype={subtype} phase={phase}");
            }
            10 | 11 => {
                let code: u16 = unsafe { msg_send![e, keyCode] };
                let flags: usize = unsafe { msg_send![e, modifierFlags] };
                s += &format!(" keyCode={code} modifierFlags={:#x}", flags & 0xFFFF_0000);
            }
            // Ruido interno de AppKit que no aporta nada a la prueba.
            8 | 9 | 12..=17 => return None,
            _ => {}
        }
        Some(s)
    }

    /// Describe un `CGEvent` capturado: lo convierte a `NSEvent` (lo mismo
    /// que hace AppKit al recibirlo) y lo imprime. Los eventos del Dock (tipo
    /// 30) no son para las apps: de esos se imprimen los campos en crudo.
    fn describe_cg(event: &cg::Event) -> String {
        let t = event.event_type();
        if t == 30 {
            return format!(
                "CG dockControl(30) hidType(110)={} fase(132)={} progreso(124)={:.3} bits(135)={:#x} tipo(123)={} velocidad(129)={:.2}",
                event.get_int(110),
                event.get_int(132),
                event.get_float(124),
                event.get_int(135),
                event.get_int(123),
                event.get_float(129)
            );
        }
        // El mismo puntero, visto con el tipo `CGEvent` de objc2.
        let cg_event = unsafe { &*(event.as_ptr() as *const objc2_core_graphics::CGEvent) };
        let ns: Option<Retained<NSEvent>> = NSEvent::eventWithCGEvent(cg_event);
        match ns.as_deref().and_then(describe) {
            Some(line) => format!("CG {t} -> NS {line}"),
            None => format!("CG {t} -> (AppKit no lo convierte) hidType(110)={} fase(132)={}", event.get_int(110), event.get_int(132)),
        }
    }

    fn tablet_point(e: &NSEvent) -> String {
        let device: usize = unsafe { msg_send![e, deviceID] };
        let x: isize = unsafe { msg_send![e, absoluteX] };
        let y: isize = unsafe { msg_send![e, absoluteY] };
        let tilt: NSPoint = unsafe { msg_send![e, tilt] };
        let mask: usize = unsafe { msg_send![e, buttonMask] };
        format!(" [tableta deviceID={device} abs=({x},{y}) tilt=({:.2},{:.2}) buttonMask={mask}]", tilt.x, tilt.y)
    }

    fn tablet_proximity(e: &NSEvent) -> String {
        let entering: bool = unsafe { msg_send![e, isEnteringProximity] };
        let kind: usize = unsafe { msg_send![e, pointingDeviceType] };
        let vendor: usize = unsafe { msg_send![e, vendorID] };
        let tablet: usize = unsafe { msg_send![e, tabletID] };
        let device: usize = unsafe { msg_send![e, deviceID] };
        let caps: usize = unsafe { msg_send![e, capabilityMask] };
        let vendor_type: usize = unsafe { msg_send![e, vendorPointingDeviceType] };
        format!(
            " entering={entering} pointingDeviceType={kind} vendorID={vendor:#06x} tabletID={tablet:#06x} deviceID={device} capabilityMask={caps:#06x} vendorPointingDeviceType={vendor_type:#x}"
        )
    }

    /// `--native-spaces`: `SpaceLeft/Right` con deslizamiento sintético en vez de ⌃← / ⌃→.
    fn args_native_spaces() -> bool {
        std::env::args().any(|a| a == "--native-spaces")
    }

    fn pause(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// Batería de pruebas: postea con el `Injector` real sobre la ventana.
    ///
    /// Con `dry` no se postea nada: cada evento construido se convierte con
    /// `+[NSEvent eventWithCGEvent:]` y se imprime lo que AppKit entiende.
    fn inject(center: (f64, f64), tests: &[String], fallback: bool, dry: bool) {
        let basic = ["pen", "mouse", "scroll", "magnify", "rotate", "keys"];
        let wants = |name: &str| if tests.is_empty() { basic.contains(&name) } else { tests.iter().any(|t| t == name) };
        let mut opts = Options::for_this_mac();
        if fallback {
            opts = Options { magnify: GestureMode::Fallback, dock_swipe: GestureMode::Fallback, space_actions: GestureMode::Fallback };
        }
        if args_native_spaces() {
            opts.space_actions = GestureMode::Native;
        }
        println!("--- inyección: opciones {opts:?}");
        let mut inj = if dry { Injector::capturing(opts) } else { Injector::with_options(opts) };
        // En seco: imprimir lo capturado al final de cada bloque.
        let flush = |inj: &mut Injector| {
            for event in inj.take_captured() {
                println!("    {}", describe_cg(&event));
            }
        };
        let front = || dry || ACTIVE.load(Ordering::SeqCst);
        let before = cg::pointer_location();
        let (cx, cy) = center;

        // Llevar el puntero al centro de la ventana con un movimiento relativo
        // (de paso prueba `MoveRel`).
        inj.post(&Out::MoveRel { dx: cx - before.x, dy: cy - before.y, buttons: 0 });
        pause(150);
        let at = cg::pointer_location();
        println!("--- puntero: antes ({:.0},{:.0}), ahora ({:.0},{:.0}), objetivo ({cx:.0},{cy:.0})", before.x, before.y, at.x, at.y);

        flush(&mut inj);
        if wants("pen") {
            println!("--- lápiz: proximidad, flotar, dos toques seguidos (doble clic), trazo con presión, botón lateral, goma");
            let pen = |x: f64, y: f64, pressure: f32, buttons: u8| Out::PenMove { x, y, pressure, tilt_x: 0.0, tilt_y: 0.0, eraser: false, buttons };
            inj.post(&Out::PenProximity { entering: true, eraser: false });
            inj.post(&pen(cx + 5.0, cy, 0.0, 0));
            pause(40);
            for _ in 0..2 {
                inj.post(&Out::PenButton { button: MouseButton::Left, down: true, x: cx + 5.0, y: cy, pressure: 0.25, eraser: false, buttons: 1 });
                pause(40);
                inj.post(&Out::PenButton { button: MouseButton::Left, down: false, x: cx + 5.0, y: cy, pressure: 0.0, eraser: false, buttons: 0 });
                pause(80);
            }
            pause(700); // que no encadene un triple clic con el trazo
            inj.post(&Out::PenButton { button: MouseButton::Left, down: true, x: cx + 40.0, y: cy, pressure: 0.3, eraser: false, buttons: 1 });
            for (i, p) in [0.45f32, 0.6, 0.85, 1.0].into_iter().enumerate() {
                pause(20);
                inj.post(&pen(cx + 50.0 + 10.0 * i as f64, cy + 5.0 * i as f64, p, 1));
            }
            inj.post(&Out::PenButton { button: MouseButton::Left, down: false, x: cx + 80.0, y: cy + 15.0, pressure: 0.0, eraser: false, buttons: 0 });
            pause(40);
            inj.post(&Out::PenButton { button: MouseButton::Right, down: true, x: cx + 80.0, y: cy + 15.0, pressure: 0.0, eraser: false, buttons: 2 });
            pause(40);
            inj.post(&Out::PenButton { button: MouseButton::Right, down: false, x: cx + 80.0, y: cy + 15.0, pressure: 0.0, eraser: false, buttons: 0 });
            inj.post(&Out::PenProximity { entering: false, eraser: false });
            pause(60);
            inj.post(&Out::PenProximity { entering: true, eraser: true });
            inj.post(&Out::PenButton { button: MouseButton::Left, down: true, x: cx, y: cy + 40.0, pressure: 0.5, eraser: true, buttons: 1 });
            pause(30);
            inj.post(&Out::PenButton { button: MouseButton::Left, down: false, x: cx, y: cy + 40.0, pressure: 0.0, eraser: true, buttons: 0 });
            inj.post(&Out::PenProximity { entering: false, eraser: true });
            pause(300);
        }

        flush(&mut inj);
        if wants("mouse") {
            println!("--- ratón: MoveRel, doble clic (Button clicks=1,2), arrastre, botón central por Action::Mouse");
            inj.post(&Out::MoveRel { dx: 12.0, dy: -8.0, buttons: 0 });
            // Dos movimientos pegados: el segundo no debe perder el primero.
            inj.post(&Out::MoveRel { dx: 3.0, dy: 3.0, buttons: 0 });
            pause(60);
            for clicks in [1, 2] {
                inj.post(&Out::Button { button: MouseButton::Left, down: true, clicks });
                pause(30);
                inj.post(&Out::Button { button: MouseButton::Left, down: false, clicks });
                pause(60);
            }
            pause(700);
            inj.post(&Out::Button { button: MouseButton::Left, down: true, clicks: 1 });
            pause(30);
            inj.post(&Out::MoveRel { dx: 10.0, dy: 4.0, buttons: 1 });
            pause(30);
            inj.post(&Out::Button { button: MouseButton::Left, down: false, clicks: 1 });
            pause(60);
            inj.post(&Out::Action { action: Action::Mouse(MouseButton::Middle), down: true });
            pause(30);
            inj.post(&Out::Action { action: Action::Mouse(MouseButton::Middle), down: false });
            pause(300);
        }

        flush(&mut inj);
        if wants("scroll") {
            println!("--- scroll: mayBegin, began, changed ×3 (uno de 0,4 px), ended, inercia began/continue ×2/ended");
            let scroll = |dx: f64, dy: f64, phase: Option<Phase>, momentum: Momentum| Out::Scroll { dx, dy, phase, momentum };
            let steps = [
                scroll(0.0, 0.0, Some(Phase::MayBegin), Momentum::None),
                scroll(0.0, 4.0, Some(Phase::Began), Momentum::None),
                scroll(0.0, 12.5, Some(Phase::Changed), Momentum::None),
                scroll(-6.0, 0.4, Some(Phase::Changed), Momentum::None),
                scroll(0.0, -9.0, Some(Phase::Changed), Momentum::None),
                scroll(0.0, 0.0, Some(Phase::Ended), Momentum::None),
                scroll(0.0, 8.0, None, Momentum::Began),
                scroll(0.0, 5.0, None, Momentum::Continue),
                scroll(0.0, 2.0, None, Momentum::Continue),
                scroll(0.0, 0.0, None, Momentum::Ended),
            ];
            for s in steps {
                inj.post(&s);
                pause(16);
            }
            pause(300);
        }

        flush(&mut inj);
        if wants("magnify") {
            println!("--- pellizco: began +0.02, changed +0.05, changed -0.03, ended 0 (con --fallback: +0.2 ×2 → ⌘= no se manda fuera de la sonda)");
            if fallback && !front() {
                println!("    (omitido: la sonda no está en primer plano y el plan B pulsa teclas)");
            } else {
                for (delta, phase) in [(0.02, Phase::Began), (0.05, Phase::Changed), (-0.03, Phase::Changed), (0.0, Phase::Ended)] {
                    inj.post(&Out::Magnify { delta: if fallback { delta * 10.0 } else { delta }, phase });
                    pause(16);
                }
            }
            pause(300);
        }

        flush(&mut inj);
        if wants("rotate") {
            println!("--- giro: began +1°, changed +2.5°, changed -1°, ended 0");
            for (degrees, phase) in [(1.0, Phase::Began), (2.5, Phase::Changed), (-1.0, Phase::Changed), (0.0, Phase::Ended)] {
                inj.post(&Out::Rotate { degrees, phase });
                pause(16);
            }
            pause(300);
        }

        flush(&mut inj);
        if wants("keys") {
            // Una tecla inofensiva (F13 con los cuatro modificadores) para ver
            // que llegan el código y las flags. Solo si la sonda está delante.
            println!("--- teclas: F13 con ⌃⌥⇧⌘ (Action::Keys), down=true y luego down=false (no debe repetir)");
            if front() {
                let keys = Action::Keys(Keys { key: 105, cmd: true, shift: true, alt: true, ctrl: true });
                inj.post(&Out::Action { action: keys, down: true });
                inj.post(&Out::Action { action: keys, down: false });
            } else {
                println!("    (omitido: la sonda no está en primer plano)");
            }
            pause(300);
        }

        flush(&mut inj);
        if wants("swipe-h") {
            // Dedos a la izquierda = escritorio de la derecha; luego se vuelve.
            for (label, dir) in [("dedos a la izquierda", -1.0), ("dedos a la derecha (vuelta)", 1.0)] {
                let from = cg::active_space();
                swipe(&mut inj, true, dir, 0.8, 2.0);
                pause(1500);
                println!("--- dock swipe horizontal, {label}: escritorio {from:?} -> {:?}", cg::active_space());
            }
        }

        flush(&mut inj);
        if wants("swipe-h-cancel") {
            let from = cg::active_space();
            swipe(&mut inj, true, -1.0, 0.25, 0.0);
            pause(1500);
            println!("--- dock swipe horizontal corto (debe volver atrás): escritorio {from:?} -> {:?}", cg::active_space());
        }

        flush(&mut inj);
        if wants("swipe-v") {
            println!("--- dock swipe vertical: dedos arriba (Mission Control), pausa, dedos abajo (cerrar)");
            swipe(&mut inj, false, -1.0, 0.8, 2.0);
            pause(2500);
            swipe(&mut inj, false, 1.0, 0.8, 2.0);
            pause(1500);
        }

        flush(&mut inj);
        if wants("swipe-v-down") {
            println!("--- dock swipe vertical: dedos abajo (App Exposé), pausa, dedos arriba (cerrar)");
            swipe(&mut inj, false, 1.0, 0.8, 2.0);
            pause(2500);
            swipe(&mut inj, false, -1.0, 0.8, 2.0);
            pause(1500);
        }

        flush(&mut inj);
        for (name, action) in [("mission", Action::MissionControl), ("expose", Action::AppExpose), ("desktop", Action::ShowDesktop)] {
            if wants(name) {
                println!("--- acción {action:?}: abrir, pausa, repetir para cerrar");
                inj.post(&Out::Action { action, down: true });
                pause(2500);
                inj.post(&Out::Action { action, down: true });
                pause(1500);
            }
        }

        flush(&mut inj);
        if wants("spaces") {
            for action in [Action::SpaceRight, Action::SpaceLeft] {
                let from = cg::active_space();
                inj.post(&Out::Action { action, down: true });
                pause(1500);
                println!("--- acción {action:?}: escritorio {from:?} -> {:?}", cg::active_space());
            }
        }

        flush(&mut inj);
        // Dejar el puntero donde estaba.
        let now = cg::pointer_location();
        inj.post(&Out::MoveRel { dx: before.x - now.x, dy: before.y - now.y, buttons: 0 });
        pause(100);
        flush(&mut inj);
        let end = cg::pointer_location();
        println!("--- puntero devuelto a ({:.0},{:.0})", end.x, end.y);
    }

    /// Un deslizamiento como lo mandará el núcleo: `Began`, varios `Changed`
    /// con el progreso acumulado y `Ended` con la velocidad final.
    fn swipe(inj: &mut Injector, horizontal: bool, dir: f64, reach: f64, speed: f64) {
        let steps = 12;
        for i in 1..=steps {
            let progress = dir * reach * i as f64 / steps as f64;
            let phase = if i == 1 { Phase::Began } else { Phase::Changed };
            inj.post(&Out::DockSwipe { horizontal, progress, velocity: 0.0, phase });
            pause(16);
        }
        inj.post(&Out::DockSwipe { horizontal, progress: dir * reach, velocity: dir * speed, phase: Phase::Ended });
    }
}
