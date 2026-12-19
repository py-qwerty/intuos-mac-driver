//! Prueba: ¿se puede abrir la tableta sin exclusiva mientras otra app la tiene?
//! `cargo run --example probe_open` (solo lee, no cambia nada).
fn main() {
    let api = hidapi::HidApi::new().unwrap();
    for excl in [false, true] {
        // Solo macOS abre en exclusiva; en Windows se comparte siempre.
        #[cfg(target_os = "macos")]
        api.set_open_exclusive(excl);
        for iface in [0, 1] {
            let info = api.device_list().find(|d| d.vendor_id() == 0x056A && d.product_id() == 0x0302 && d.interface_number() == iface).cloned();
            let Some(info) = info else { println!("if{iface}: no conectada"); continue };
            match info.open_device(&api) {
                Ok(dev) => {
                    let mut buf = [0u8; 64];
                    let mut n = 0;
                    let t = std::time::Instant::now();
                    while t.elapsed().as_secs_f32() < 1.5 {
                        if dev.read_timeout(&mut buf, 100).is_ok_and(|k| k > 0) { n += 1; }
                    }
                    println!("exclusiva={excl} if{iface}: abierta, {n} paquetes en 1,5 s");
                }
                Err(e) => println!("exclusiva={excl} if{iface}: error {e}"),
            }
        }
    }
}
