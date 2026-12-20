//! La ventana del modo «pintar en pantalla» en Windows (ver [`crate::annotate`]).
//!
//! Es una ventana "en capas" (*layered*) por pantalla: transparente, sin
//! bordes, siempre encima y que **no recibe clics** (los clics y el teclado
//! siguen yendo a las apps de debajo). Lo que se ve se pinta con
//! [`crate::paint`] en una imagen en memoria y se le pasa a Windows con
//! `UpdateLayeredWindowIndirect`, que la mezcla con lo de debajo según la
//! transparencia de cada píxel. Solo se repinta el trozo que cambia.
//!
//! Todo vive en un hilo propio ("pintar") con su bucle de mensajes: las
//! ventanas de Windows pertenecen al hilo que las crea. El motor avisa con
//! [`wake`] (un mensaje a una ventana invisible de control) y, mientras hay
//! algo animado, un temporizador de 16 ms repinta lo que se mueve.
//!
//! La captura copia la pantalla con GDI (`BitBlt` con `CAPTUREBLT`, que
//! incluye las ventanas en capas), la guarda como PNG en
//! *Imágenes\Capturas de pantalla* y la deja en el portapapeles.
//!
//! Este fichero también se compila en los tests del Mac (sin ejecutarse),
//! para comprobar que los tipos de la API de Windows cuadran: por eso solo
//! usa partes de la app que existen en los dos sistemas.

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, SYSTEMTIME, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt, CAPTUREBLT, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_DIB;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HTTRANSPARENT, HWND_MESSAGE, HWND_TOPMOST,
    KillTimer, MSG, PostMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindowIndirect,
    WM_APP, WM_NCHITTEST, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::app::state::{Screens, Shared};
use crate::geometry::Rect;
use crate::paint;

/// Mensaje "hay cambios" a la ventana de control.
const WM_SYNC: u32 = WM_APP + 1;
const TIMER_ID: usize = 1;
/// ~60 fotogramas por segundo mientras hay algo animado.
const FRAME_MS: u32 = 16;
/// Tiempo para que Windows pinte la pantalla sin la barra antes de la captura.
const CAPTURE_DELAY: Duration = Duration::from_millis(150);

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
/// La ventana de control (solo recibe mensajes), como número (0 = aún no hay).
static CONTROL: AtomicUsize = AtomicUsize::new(0);
/// Ya hay un aviso pendiente (para no mandar cientos mientras se dibuja).
static SCHEDULED: AtomicBool = AtomicBool::new(false);
/// Resultado de la última captura (lo deja el hilo que la hace).
static CAPTURE_DONE: Mutex<Option<Result<Captured, String>>> = Mutex::new(None);

/// Una captura hecha: dónde se ha guardado y sus datos para el portapapeles.
struct Captured {
    path: PathBuf,
    png: Vec<u8>,
    /// Formato DIB (cabecera + píxeles, de abajo arriba), el de toda la vida.
    dib: Vec<u8>,
}

thread_local! {
    // Solo la usa el hilo "pintar" (las ventanas son de ese hilo).
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

/// Texto en UTF-16 terminado en cero, como lo quiere Windows.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Arranca el hilo de la ventana de dibujo (aún sin crear las ventanas).
pub fn install(shared: Arc<Shared>) {
    if SHARED.set(shared).is_err() {
        return;
    }
    if let Err(e) = std::thread::Builder::new().name("pintar".into()).spawn(run) {
        eprintln!("No se ha podido arrancar el modo pintar: {e}");
    }
}

/// Avisa de que han cambiado los trazos o el modo. Desde cualquier hilo.
pub fn wake() {
    let control = CONTROL.load(Ordering::Acquire);
    if control == 0 || SCHEDULED.swap(true, Ordering::AcqRel) {
        return;
    }
    // SAFETY: mandar un mensaje a una ventana nuestra; si ya no existe,
    // Windows devuelve error y no pasa nada.
    if unsafe { PostMessageW(control as HWND, WM_SYNC, 0, 0) } == 0 {
        SCHEDULED.store(false, Ordering::Release);
    }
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

/// El hilo "pintar": crea la ventana de control y atiende mensajes.
fn run() {
    let Some(shared) = SHARED.get().cloned() else { return };
    let control_class = wide("IntuosPintarControl");
    let layer_class = wide("IntuosPintarCapa");
    // SAFETY: llamadas normales a la API de Windows desde el hilo dueño de
    // las ventanas; los textos viven hasta el final de la función.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(null());
        let mut class = WNDCLASSW { lpfnWndProc: Some(control_proc), hInstance: instance, lpszClassName: control_class.as_ptr(), ..Default::default() };
        RegisterClassW(&class);
        class.lpfnWndProc = Some(layer_proc);
        class.lpszClassName = layer_class.as_ptr();
        RegisterClassW(&class);
        let control = CreateWindowExW(0, control_class.as_ptr(), null(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), instance, null());
        if control.is_null() {
            eprintln!("No se ha podido crear la ventana del modo pintar.");
            return;
        }
        OVERLAY.with_borrow_mut(|slot| {
            *slot = Some(Overlay {
                shared,
                control,
                instance,
                layer_class,
                layers: Vec::new(),
                built_for: None,
                shown: false,
                timer: false,
                capturing: false,
            })
        });
        CONTROL.store(control as usize, Ordering::Release);
        with_overlay(Overlay::sync);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn control_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SYNC => {
            SCHEDULED.store(false, Ordering::Release);
            with_overlay(Overlay::sync);
            0
        }
        WM_TIMER => {
            with_overlay(Overlay::animate);
            0
        }
        // SAFETY: lo demás, lo que haría Windows por defecto.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn layer_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Que el ratón la atraviese (además de WS_EX_TRANSPARENT).
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        // SAFETY: lo demás, lo que haría Windows por defecto.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ------------------------------------------------------------ Una capa

/// La ventana de una pantalla, con su imagen en memoria (BGRA premultiplicado,
/// de arriba abajo), que es lo que se le da a Windows.
struct Layer {
    hwnd: HWND,
    /// Rectángulo de la pantalla (píxeles del escritorio virtual).
    rect: Rect,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
}

impl Layer {
    /// SAFETY: desde el hilo "pintar", con la clase de ventana registrada.
    unsafe fn new(instance: HINSTANCE, class: &[u16], rect: Rect) -> Option<Layer> {
        let (x, y) = (rect.x.round() as i32, rect.y.round() as i32);
        let (w, h) = (rect.w.round() as i32, rect.h.round() as i32);
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                null(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let (dc, bitmap, bits) = dib_section(w, h)?;
            let old = SelectObject(dc, bitmap);
            Some(Layer { hwnd, rect, x, y, w, h, dc, bitmap, old, bits })
        }
    }

    /// Copia `image` (RGBA premultiplicado, de tiny-skia) en (x0, y0) de la
    /// capa, pasando a BGRA (el orden de Windows).
    fn blit(&mut self, image: &tiny_skia::Pixmap, x0: i32, y0: i32) {
        let (w, h) = (self.w as usize, self.h as usize);
        // SAFETY: `bits` es la memoria de la imagen de la capa, de w × h × 4
        // bytes, y solo la usa este hilo.
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, w * h * 4) };
        let (iw, ih) = (image.width() as usize, image.height() as usize);
        let src = image.data();
        for row in 0..ih {
            let y = y0 as usize + row;
            if y >= h {
                break;
            }
            let cols = iw.min(w.saturating_sub(x0 as usize));
            for col in 0..cols {
                let s = (row * iw + col) * 4;
                let d = (y * w + x0 as usize + col) * 4;
                dst[d] = src[s + 2];
                dst[d + 1] = src[s + 1];
                dst[d + 2] = src[s];
                dst[d + 3] = src[s + 3];
            }
        }
    }

    /// Pasa la imagen a la pantalla (solo el trozo `dirty`, en coordenadas de la capa).
    fn present(&self, dirty: Option<RECT>) {
        let dst = POINT { x: self.x, y: self.y };
        let size = SIZE { cx: self.w, cy: self.h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcDst: null_mut(),
            pptDst: &dst,
            psize: &size,
            hdcSrc: self.dc,
            pptSrc: &src,
            crKey: 0,
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: dirty.as_ref().map_or(null(), |r| r as *const RECT),
        };
        // SAFETY: todos los punteros apuntan a variables de esta función.
        unsafe { UpdateLayeredWindowIndirect(self.hwnd, &info) };
    }

    fn show(&self, on: bool) {
        // SAFETY: ventana nuestra, desde su hilo.
        unsafe {
            if on {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            } else {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        // SAFETY: se sueltan los objetos que creó `Layer::new`, una sola vez.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
            DestroyWindow(self.hwnd);
        }
    }
}

/// Una imagen en memoria de 32 bits (de arriba abajo) y un contexto de
/// dibujo para ella. Devuelve (contexto, imagen, píxeles).
///
/// SAFETY: hay que soltarlos con `DeleteObject` y `DeleteDC`.
unsafe fn dib_section(w: i32, h: i32) -> Option<(HDC, HBITMAP, *mut u8)> {
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        ReleaseDC(null_mut(), screen);
        if dc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Negativo = la primera fila es la de arriba.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        Some((dc, bitmap, bits.cast()))
    }
}

// ------------------------------------------------------------ Las ventanas

struct Overlay {
    shared: Arc<Shared>,
    control: HWND,
    instance: HINSTANCE,
    layer_class: Vec<u16>,
    layers: Vec<Layer>,
    /// Pantallas para las que se crearon las capas.
    built_for: Option<Screens>,
    shown: bool,
    timer: bool,
    capturing: bool,
}

impl Overlay {
    /// Pone las capas al día con lo que hay en `Shared::ink`.
    fn sync(&mut self) {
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
        if let Some(Ok(captured)) = &capture_done
            && !self.copy_to_clipboard(captured)
        {
            *self.shared.notice.lock().unwrap() =
                Some(format!("La captura se ha guardado en {}, pero no se ha podido copiar.", captured.path.display()));
        }
        if !visible {
            if self.shown {
                self.layers.iter().for_each(|l| l.show(false));
                self.shown = false;
            }
            self.stop_timer();
            return;
        }
        let screens = self.shared.screens();
        if self.built_for.as_ref() != Some(&screens) {
            self.build(&screens);
            all = true;
        }
        if !self.shown {
            all = true;
        }
        if all {
            self.redraw(None);
        } else if let Some(d) = dirty {
            self.redraw(Some(d));
        }
        if !self.shown {
            // Después de pasarle la imagen: si no, se vería un instante vacía.
            self.layers.iter().for_each(|l| l.show(true));
            self.shown = true;
        }
        if animating && !self.timer {
            // SAFETY: temporizador de nuestra ventana de control.
            unsafe { SetTimer(self.control, TIMER_ID, FRAME_MS, None) };
            self.timer = true;
        }
        if capture {
            self.capturing = true;
            self.start_capture();
        }
    }

    fn stop_timer(&mut self) {
        if self.timer {
            // SAFETY: el temporizador que puso `sync`.
            unsafe { KillTimer(self.control, TIMER_ID) };
            self.timer = false;
        }
    }

    /// Un fotograma de las animaciones: repintar solo lo que se mueve.
    fn animate(&mut self) {
        let now = self.shared.control.now();
        let zones = {
            let ink = self.shared.ink.lock().unwrap();
            if ink.visible() && (ink.animating(now) || now < ink.shutter_until + 0.1) { Some(ink.animated_bounds(now)) } else { None }
        };
        match zones {
            Some(zones) if self.shown => zones.into_iter().for_each(|z| self.redraw(Some(z))),
            _ => self.stop_timer(),
        }
    }

    /// Repinta `zone` (coordenadas globales; `None` = todo) en cada capa.
    fn redraw(&mut self, zone: Option<Rect>) {
        let now = self.shared.control.now();
        let ink = self.shared.ink.lock().unwrap();
        for layer in &mut self.layers {
            let r = layer.rect;
            let Some(clip) = zone.map_or(Some(r), |z| intersect(z, r)) else { continue };
            // A píxeles enteros, dentro de la capa.
            let x0 = (clip.x - r.x).floor().max(0.0) as i32;
            let y0 = (clip.y - r.y).floor().max(0.0) as i32;
            let x1 = ((clip.x + clip.w - r.x).ceil() as i32).min(layer.w);
            let y1 = ((clip.y + clip.h - r.y).ceil() as i32).min(layer.h);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let clip = Rect::new(r.x + f64::from(x0), r.y + f64::from(y0), f64::from(x1 - x0), f64::from(y1 - y0));
            if let Some(image) = paint::render(&ink, r, clip, now) {
                layer.blit(&image, x0, y0);
                let whole = zone.is_none();
                layer.present((!whole).then_some(RECT { left: x0, top: y0, right: x1, bottom: y1 }));
            }
        }
    }

    /// Crea una capa por pantalla (y tira las que hubiera).
    fn build(&mut self, screens: &Screens) {
        self.layers.clear();
        self.shown = false;
        let list = if screens.all.is_empty() { vec![screens.main] } else { screens.all.clone() };
        for r in list {
            // SAFETY: desde el hilo "pintar", con la clase registrada en `run`.
            if let Some(layer) = unsafe { Layer::new(self.instance, &self.layer_class, r) } {
                self.layers.push(layer);
            }
        }
        self.built_for = Some(screens.clone());
    }

    /// Hace la captura en otro hilo (para no parar el dibujo) y avisa al acabar.
    fn start_capture(&self) {
        let screen = self.shared.ink.lock().unwrap().toolbar_screen();
        let name = format!("Intuos {}.png", timestamp());
        let spawned = std::thread::Builder::new().name("captura".into()).spawn(move || {
            std::thread::sleep(CAPTURE_DELAY);
            let result = capture(screen, &name);
            *CAPTURE_DONE.lock().unwrap() = Some(result);
            wake();
        });
        if let Err(e) = spawned {
            *CAPTURE_DONE.lock().unwrap() = Some(Err(e.to_string()));
            wake();
        }
    }

    /// Deja la captura en el portapapeles (como imagen DIB, la que entienden
    /// todas las apps, y como PNG, que conserva mejor los colores).
    fn copy_to_clipboard(&self, captured: &Captured) -> bool {
        // SAFETY: el portapapeles se abre con nuestra ventana de control como
        // dueña y se cierra siempre; cada bloque de memoria pasa a ser del
        // sistema si `SetClipboardData` va bien (si no, se libera).
        unsafe {
            if OpenClipboard(self.control) == 0 {
                return false;
            }
            EmptyClipboard();
            let ok = set_clipboard(u32::from(CF_DIB), &captured.dib);
            let png = wide("PNG");
            let format = RegisterClipboardFormatW(png.as_ptr());
            if format != 0 {
                set_clipboard(format, &captured.png);
            }
            CloseClipboard();
            ok
        }
    }
}

/// SAFETY: con el portapapeles abierto.
unsafe fn set_clipboard(format: u32, data: &[u8]) -> bool {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, data.len());
        if memory.is_null() {
            return false;
        }
        let p = GlobalLock(memory) as *mut u8;
        if p.is_null() {
            GlobalFree(memory);
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        GlobalUnlock(memory);
        if SetClipboardData(format, memory as HANDLE).is_null() {
            GlobalFree(memory);
            return false;
        }
        true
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

/// Fecha y hora para el nombre del fichero.
fn timestamp() -> String {
    let mut t = SYSTEMTIME::default();
    // SAFETY: Windows rellena la estructura que se le pasa.
    unsafe { GetLocalTime(&mut t) };
    format!("{:04}-{:02}-{:02} a las {:02}.{:02}.{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Carpeta de las capturas: *Imágenes\Capturas de pantalla* (la misma que
/// usa Windows con Win + Impr Pant), o el Escritorio si no se puede.
fn capture_dir() -> PathBuf {
    if let Some(dir) = dirs::picture_dir().map(|p| p.join("Screenshots"))
        && std::fs::create_dir_all(&dir).is_ok()
    {
        return dir;
    }
    dirs::desktop_dir().or_else(dirs::home_dir).unwrap_or_default()
}

/// Copia la zona `r` de la pantalla, la guarda como PNG y prepara los datos
/// del portapapeles.
fn capture(r: Rect, name: &str) -> Result<Captured, String> {
    let (x, y) = (r.x.round() as i32, r.y.round() as i32);
    let (w, h) = (r.w.round() as i32, r.h.round() as i32);
    if w <= 0 || h <= 0 {
        return Err("la pantalla no tiene tamaño".into());
    }
    // 1. Copiar la pantalla (BGRA, de arriba abajo).
    let bgra = {
        // SAFETY: se crean y se sueltan aquí mismo un contexto y una imagen.
        unsafe {
            let (dc, bitmap, bits) = dib_section(w, h).ok_or("no hay memoria para la captura")?;
            let old = SelectObject(dc, bitmap);
            let screen = GetDC(null_mut());
            // CAPTUREBLT: también las ventanas en capas (lo pintado).
            let ok = BitBlt(dc, 0, 0, w, h, screen, x, y, SRCCOPY | CAPTUREBLT);
            ReleaseDC(null_mut(), screen);
            let pixels = std::slice::from_raw_parts(bits, (w * h * 4) as usize).to_vec();
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            if ok == 0 {
                return Err("Windows no ha dejado copiar la pantalla".into());
            }
            pixels
        }
    };
    // 2. PNG (RGBA, opaco).
    let mut rgba = bgra.clone();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&rgba).map_err(|e| e.to_string())?;
    }
    let path = capture_dir().join(name);
    std::fs::write(&path, &png_bytes).map_err(|e| format!("no se ha podido guardar {}: {e}", path.display()))?;
    // 3. DIB para el portapapeles: cabecera y filas de abajo arriba.
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: (w * h * 4) as u32,
        ..Default::default()
    };
    let mut dib = Vec::with_capacity(size_of::<BITMAPINFOHEADER>() + bgra.len());
    // SAFETY: la cabecera es una estructura C sin huecos de 40 bytes.
    dib.extend_from_slice(unsafe {
        std::slice::from_raw_parts((&header as *const BITMAPINFOHEADER).cast::<u8>(), size_of::<BITMAPINFOHEADER>())
    });
    let stride = (w * 4) as usize;
    for row in bgra.chunks_exact(stride).rev() {
        for px in row.as_chunks::<4>().0 {
            dib.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }
    Ok(Captured { path, png: png_bytes, dib })
}
