//! Lectura USB de la tableta (hidapi).
//!
//! Hay un hilo por interfaz (lápiz = 0, táctil y botones = 1), porque cada
//! lectura bloquea. Los dos mandan los paquetes por un mismo canal.
//!
//! [`Control`] decide si el controlador debe tener la tableta "cogida":
//! - si sí: abre las interfaces, pasa la tableta a modo Wacom y lee;
//! - si no (pausa, Pizarra con el foco o salir): la vuelve a dejar en **modo
//!   ratón** y cierra las interfaces, para que macOS (o Pizarra) la use.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::protocol::{INTUOS_PT_S_PID, MODE_MOUSE, MODE_WACOM, PEN_INTERFACE, TOUCH_INTERFACE, WACOM_VID};

/// Un paquete USB recibido.
#[derive(Clone, Debug)]
pub struct Packet {
    /// 0 = lápiz, 1 = táctil/botones.
    pub iface: u8,
    pub data: Vec<u8>,
    /// Segundos desde que arrancó el programa.
    pub t: f64,
}

/// Estado de la conexión, para mostrarlo en el menú.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// No se encuentra la tableta.
    Searching = 0,
    /// Conectada y leyendo.
    Active = 1,
    /// Suelta a propósito (pausa o Pizarra).
    Released = 2,
    /// Está conectada pero no se ha podido abrir (otra app la tiene).
    Busy = 3,
}

/// Lo que comparten los hilos lectores y el resto del programa.
pub struct Control {
    /// ¿Debe el controlador tener la tableta?
    want: AtomicBool,
    /// Salir: soltar la tableta y terminar los hilos.
    quit: AtomicBool,
    /// Al soltarla, dejarla como recién enchufada (no si se cede a Pizarra:
    /// ella la pone en su modo y reiniciar el USB solo le estorbaría).
    reset_on_release: AtomicBool,
    status: AtomicU8,
    /// Hilos que tienen ahora mismo una interfaz abierta.
    open: Mutex<u8>,
    epoch: Instant,
}

impl Control {
    pub fn new(want: bool) -> Arc<Self> {
        Arc::new(Self {
            want: AtomicBool::new(want),
            quit: AtomicBool::new(false),
            reset_on_release: AtomicBool::new(true),
            status: AtomicU8::new(Status::Searching as u8),
            open: Mutex::new(0),
            epoch: Instant::now(),
        })
    }
    pub fn set_wanted(&self, want: bool) {
        self.want.store(want, Ordering::SeqCst);
    }
    /// ¿Reiniciar la conexión USB al soltar la tableta? (sí salvo al cederla a Pizarra)
    pub fn set_reset_on_release(&self, reset: bool) {
        self.reset_on_release.store(reset, Ordering::SeqCst);
    }
    pub fn wanted(&self) -> bool {
        self.want.load(Ordering::SeqCst) && !self.quit.load(Ordering::SeqCst)
    }
    pub fn status(&self) -> Status {
        match self.status.load(Ordering::Relaxed) {
            1 => Status::Active,
            2 => Status::Released,
            3 => Status::Busy,
            _ => Status::Searching,
        }
    }
    fn set_status(&self, s: Status) {
        self.status.store(s as u8, Ordering::Relaxed);
    }
    /// Segundos desde que arrancó el programa (misma base que `Packet::t`).
    pub fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    /// Suelta la tableta (modo ratón) y espera a que los hilos la cierren
    /// (como mucho `timeout`). Se llama al salir del programa.
    pub fn shutdown(&self, timeout: Duration) {
        self.quit.store(true, Ordering::SeqCst);
        let t0 = Instant::now();
        while *self.open.lock().unwrap() > 0 && t0.elapsed() < timeout {
            thread::sleep(Duration::from_millis(20));
        }
        // Los hilos la reinician al cerrar; si no llegaron a abrirla, nada que hacer.
    }
}

/// Arranca los dos hilos lectores.
pub fn start(control: Arc<Control>, tx: Sender<Packet>) {
    for iface in [PEN_INTERFACE, TOUCH_INTERFACE] {
        let (c, tx) = (control.clone(), tx.clone());
        thread::Builder::new()
            .name(format!("hid-if{iface}"))
            .spawn(move || reader(iface, c, tx))
            .expect("hilo lector");
    }
}

fn open(iface: i32) -> Result<hidapi::HidDevice, bool> {
    let api = hidapi::HidApi::new().map_err(|_| false)?;
    // En Windows una interfaz puede aparecer varias veces (una por
    // "colección" HID); la de los datos de Wacom es la de página de uso
    // propia del fabricante (0xFFxx), así que se prefiere esa.
    let Some(info) = api
        .device_list()
        .filter(|d| d.vendor_id() == WACOM_VID && d.product_id() == INTUOS_PT_S_PID && d.interface_number() == iface)
        .max_by_key(|d| d.usage_page() >= 0xFF00)
        .cloned()
    else {
        return Err(false); // no está conectada
    };
    info.open_device(&api).map_err(|_| true) // conectada pero ocupada
}

/// Deja la tableta como recién enchufada: le manda el modo de fábrica y
/// reinicia su conexión USB (como desenchufarla y enchufarla, pero por
/// software). Solo se debe llamar cuando nadie la tiene abierta.
pub fn restore_mouse_mode() -> bool {
    if let Ok(dev) = open(PEN_INTERFACE) {
        let _ = dev.send_feature_report(&MODE_MOUSE);
    }
    crate::platform::sys::reset_usb(WACOM_VID, INTUOS_PT_S_PID)
}

fn reader(iface: i32, c: Arc<Control>, tx: Sender<Packet>) {
    let pen = iface == PEN_INTERFACE;
    loop {
        if c.quit.load(Ordering::SeqCst) {
            return;
        }
        if !c.wanted() {
            if pen {
                c.set_status(Status::Released);
            }
            thread::sleep(Duration::from_millis(200));
            continue;
        }
        let dev = match open(iface) {
            Ok(d) => d,
            Err(busy) => {
                if pen {
                    c.set_status(if busy { Status::Busy } else { Status::Searching });
                }
                thread::sleep(Duration::from_secs(1));
                continue;
            }
        };
        *c.open.lock().unwrap() += 1;
        if pen {
            // Modo Wacom: coordenadas absolutas y presión por esta interfaz.
            let _ = dev.send_feature_report(&MODE_WACOM);
            c.set_status(Status::Active);
        }
        let mut buf = [0u8; 64];
        loop {
            if !c.wanted() {
                break;
            }
            match dev.read_timeout(&mut buf, 100) {
                Ok(0) => {}
                Ok(n) => {
                    if tx.send(Packet { iface: iface as u8, data: buf[..n].to_vec(), t: c.now() }).is_err() {
                        break;
                    }
                }
                Err(_) => break, // desconectada
            }
        }
        drop(dev);
        let left = {
            let mut open = c.open.lock().unwrap();
            *open -= 1;
            *open
        };
        if pen {
            c.set_status(if c.wanted() { Status::Searching } else { Status::Released });
        }
        // Al soltarla a propósito (pausa, Pizarra, salir), el último hilo en
        // cerrar la deja como recién enchufada para que macOS la use.
        let reset = c.reset_on_release.load(Ordering::SeqCst) || c.quit.load(Ordering::SeqCst);
        if left == 0 && !c.wanted() && reset {
            restore_mouse_mode();
        }
        thread::sleep(Duration::from_millis(300));
    }
}
