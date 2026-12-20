//! Llamadas sueltas a Windows que necesita la aplicación: pantallas, abrir al
//! iniciar sesión, saber si Pizarra tiene el foco, una sola copia abierta y la ventana de
//! Ajustes. Son las mismas funciones (mismos nombres) que `mac::sys`.
//!
//! Casi todo es `unsafe`: son llamadas directas a la API de Windows (escrita
//! en C), y Rust no puede comprobar por nosotros que se usan bien.

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GWL_EXSTYLE, GetForegroundWindow, GetWindowThreadProcessId, MONITORINFOF_PRIMARY, GetWindowLongPtrW, IsWindowVisible, LWA_ALPHA, SW_HIDE, SW_SHOW, SW_SHOWNORMAL, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowLongPtrW, ShowWindow, WS_EX_LAYERED,
};
use windows_sys::core::BOOL;

use crate::app::state::Screens;
use crate::geometry::Rect;

/// Nombre del ejecutable de Pizarra en Windows (si algún día se compila allí).
pub const PIZARRA_EXE: &str = "pizarra.exe";
/// Título de la ventana de Ajustes (también sirve para encontrarla).
pub const WINDOW_TITLE: &str = "Ajustes de Intuos Driver";
/// Dónde está el icono de la app (para los textos de la ventana).
pub const TRAY_PLACE: &str = "la bandeja del sistema (junto al reloj; quizá dentro de la flecha «^»)";
/// Explicación de «Abrir al iniciar sesión».
pub const LOGIN_HELP: &str = "Arranca el controlador solo al entrar en Windows.";
/// Windows no pide ningún permiso para inyectar eventos de ratón y teclado.
pub const NEEDS_PERMISSION: bool = false;

/// Clave del registro con los programas que se abren al iniciar sesión (solo
/// para este usuario: no hace falta ser administrador).
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "IntuosDriver";

/// Texto de Rust → texto de Windows (UTF-16 terminado en 0).
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ------------------------------------------------------------ Arranque

/// Se llama al principio de `main`. Hace la app "DPI-aware por monitor": así
/// Windows nos habla en píxeles reales de cada pantalla (si no, con el zoom
/// de pantalla al 150 % el lápiz no llegaría a las esquinas).
pub fn init() {
    // SAFETY: llamada sin punteros; si ya estaba puesto (p. ej. por winit),
    // falla sin más.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

// ------------------------------------------------------------ Pantallas

/// Escala de la interfaz del modo pintar: píxeles por punto de la pantalla
/// principal (1,5 con el zoom de Windows al 150 %…), porque aquí todo va en
/// píxeles reales.
pub fn ui_scale() -> f64 {
    // SAFETY: función sin argumentos.
    f64::from(unsafe { GetDpiForSystem() }) / 96.0
}

/// Las pantallas conectadas, en píxeles del escritorio virtual (origen arriba
/// a la izquierda de la pantalla principal). La app es "DPI-aware" (winit lo
/// activa al arrancar), así que son píxeles reales, los mismos que usan los
/// eventos que inyectamos.
pub fn screens() -> Screens {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` es el puntero a la lista que pasamos abajo, viva
        // mientras dura `EnumDisplayMonitors`.
        let list = unsafe { &mut *(data as *mut Vec<(Rect, bool)>) };
        // SAFETY: estructura de C sin punteros: todo ceros es válido.
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = size_of::<MONITORINFO>() as u32;
        // SAFETY: `info` tiene el tamaño indicado en `cbSize`.
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            let r = info.rcMonitor;
            let rect = Rect::new(r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64);
            list.push((rect, info.dwFlags & MONITORINFOF_PRIMARY != 0));
        }
        1 // seguir con la siguiente
    }
    let mut list: Vec<(Rect, bool)> = Vec::new();
    // SAFETY: la función de arriba solo usa `list` mientras dura la llamada.
    unsafe {
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut list as *mut _ as LPARAM);
    }
    // La principal, la primera (como en macOS).
    list.sort_by_key(|(_, primary)| !primary);
    let main = list.first().map(|(r, _)| *r).unwrap_or(Rect::new(0.0, 0.0, 1920.0, 1080.0));
    Screens { main, all: list.into_iter().map(|(r, _)| r).collect() }
}

// ------------------------------------------------------------ Permiso

/// En Windows no hay permiso de Accesibilidad: siempre se puede.
pub fn accessibility_trusted() -> bool {
    true
}

/// No hace nada en Windows (no hay permiso que pedir).
pub fn request_accessibility() {}

/// Abre una dirección o un fichero con el programa que le corresponda.
pub fn open_url(url: &str) {
    let (op, file) = (wide("open"), wide(url));
    // SAFETY: las cadenas viven hasta el final de la llamada.
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

// ------------------------------------------------- Abrir al iniciar sesión

/// En Windows el `.exe` es la app: siempre está "empaquetada".
pub fn is_bundled() -> bool {
    true
}

/// Ruta completa de este `.exe`, entre comillas (por si tiene espacios).
fn exe_command() -> Option<String> {
    let mut buf = vec![0u16; 1024];
    // SAFETY: Windows escribe como mucho `buf.len()` caracteres.
    let n = unsafe { GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| format!("\"{}\"", String::from_utf16_lossy(&buf[..n])))
}

/// ¿Está la app en la lista de «abrir al iniciar sesión»?
pub fn login_item_enabled() -> bool {
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    // SAFETY: sin búfer de salida: solo se pregunta si el valor existe.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ) == ERROR_SUCCESS
    }
}

/// Activa o desactiva «Abrir al iniciar sesión» (valor en
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).
pub fn set_login_item(enabled: bool) -> Result<(), String> {
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    let result = if enabled {
        let command = exe_command().ok_or("no se encuentra la ruta del programa")?;
        let data = wide(&command);
        // SAFETY: `data` vive hasta el final de la llamada y su tamaño va en bytes.
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
        }
    } else {
        // SAFETY: cadenas válidas hasta el final de la llamada.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) }
    };
    if result == ERROR_SUCCESS { Ok(()) } else { Err(format!("Windows ha devuelto el error {result}.")) }
}

// ------------------------------------------------------------ Otras apps

/// ¿Es Pizarra la app de la ventana que tiene el foco? Solo entonces se le
/// cede la tableta; con el foco en otra app, la tableta sigue funcionando
/// como siempre.
pub fn pizarra_frontmost() -> bool {
    // SAFETY: el búfer y su tamaño van juntos, y el proceso abierto se
    // cierra antes de salir.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        ok && exe_name(&String::from_utf16_lossy(&path[..len as usize])).eq_ignore_ascii_case(PIZARRA_EXE)
    }
}

/// El nombre del ejecutable en una ruta completa (`C:\…\pizarra.exe` → `pizarra.exe`).
fn exe_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// ¿Hay ya otra copia de esta app en marcha? Se usa un "mutex con nombre":
/// la primera copia lo crea y las demás ven que ya existe.
pub fn already_running() -> bool {
    let name = wide("Local\\IntuosDriver-una-sola-copia");
    // SAFETY: el nombre vive hasta el final de la llamada. El mutex no se
    // cierra nunca a propósito: tiene que durar lo que dure la app.
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        !handle.is_null() && GetLastError() == ERROR_ALREADY_EXISTS
    }
}

// ------------------------------------------------------------ USB

/// En Windows no se reinicia la conexión USB (haría falta ser administrador):
/// basta con devolverle el modo de fábrica, que ya hace `app::device`.
pub fn reset_usb(_vid: u16, _pid: u16) -> bool {
    false
}

// ------------------------------------------------------ Ventana de Ajustes

fn settings_window() -> Option<HWND> {
    let title = wide(WINDOW_TITLE);
    // SAFETY: la cadena vive hasta el final de la llamada.
    let hwnd: HWND = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    (!hwnd.is_null()).then_some(hwnd)
}

/// Trae la ventana de Ajustes al frente.
pub fn show_settings_window() {
    if let Some(hwnd) = settings_window() {
        // SAFETY: `hwnd` es una ventana de esta app.
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }
    }
}

/// Oculta la ventana de Ajustes (la app sigue en la bandeja).
pub fn hide_settings_window() {
    if let Some(hwnd) = settings_window() {
        // SAFETY: `hwnd` es una ventana de esta app.
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Opacidad de la ventana (0 = invisible, 1 = normal), para arrancar oculta
/// sin destello (ver `app::ui`).
pub fn set_settings_window_alpha(alpha: f64) {
    if let Some(hwnd) = settings_window() {
        // SAFETY: `hwnd` es una ventana de esta app. Para poder cambiar la
        // opacidad, la ventana tiene que tener el estilo "layered".
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            if style & WS_EX_LAYERED as isize == 0 {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
            }
            SetLayeredWindowAttributes(hwnd, 0, (alpha.clamp(0.0, 1.0) * 255.0) as u8, LWA_ALPHA);
        }
    }
}

/// ¿Está la ventana de Ajustes a la vista?
pub fn settings_window_visible() -> bool {
    // SAFETY: `hwnd` es una ventana de esta app.
    settings_window().is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd) } != 0)
}
