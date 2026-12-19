//! Las llamadas reales a Windows (lo único con `unsafe` de la inyección).
//!
//! Dos familias de funciones de `user32.dll`:
//!
//! - `SendInput`: inyecta eventos de **ratón y teclado**. Existe desde
//!   siempre.
//! - `CreateSyntheticPointerDevice` + `InjectSyntheticPointerInput`: crean un
//!   **lápiz** de mentira e inyectan sus fotogramas (posición, presión…).
//!   Existen desde Windows 10 versión 1809.
//!
//! Las del lápiz no se enlazan como las demás: se buscan por su nombre al
//! arrancar (`GetProcAddress`). Si se enlazaran de la forma normal, en un
//! Windows anterior a 1809 el programa ni siquiera arrancaría ("no se
//! encuentra el punto de entrada…"). Buscándolas a mano, si no están
//! simplemente nos quedamos sin lápiz y se usa el plan B (ratón).

use std::mem::size_of;

use windows_sys::Win32::Foundation::POINT;
use windows_sys::core::BOOL;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::Controls::{HSYNTHETICPOINTERDEVICE, POINTER_FEEDBACK_DEFAULT, POINTER_FEEDBACK_MODE, POINTER_TYPE_INFO, POINTER_TYPE_INFO_0};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, MapVirtualKeyW, SendInput,
};
use windows_sys::Win32::UI::Input::Pointer::{POINTER_INFO, POINTER_PEN_INFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, POINTER_INPUT_TYPE, PT_PEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, XBUTTON1, XBUTTON2,
};

use super::driver::{Backend, Input};
use super::logic::{self, PenFrame, VirtualScreen};
use crate::output::MouseButton;

// Las constantes que `logic.rs` copia a mano tienen que ser las oficiales.
// Si alguna no coincidiera, esto daría un error al compilar para Windows.
const _: () = {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse as km;
    use windows_sys::Win32::UI::Input::Pointer as p;
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    assert!(logic::POINTER_FLAG_INRANGE == p::POINTER_FLAG_INRANGE);
    assert!(logic::POINTER_FLAG_INCONTACT == p::POINTER_FLAG_INCONTACT);
    assert!(logic::POINTER_FLAG_DOWN == p::POINTER_FLAG_DOWN);
    assert!(logic::POINTER_FLAG_UPDATE == p::POINTER_FLAG_UPDATE);
    assert!(logic::POINTER_FLAG_UP == p::POINTER_FLAG_UP);
    assert!(logic::PEN_FLAG_BARREL == wm::PEN_FLAG_BARREL);
    assert!(logic::PEN_FLAG_INVERTED == wm::PEN_FLAG_INVERTED);
    assert!(logic::PEN_FLAG_ERASER == wm::PEN_FLAG_ERASER);
    assert!(logic::PEN_MASK_PRESSURE == wm::PEN_MASK_PRESSURE);
    assert!(logic::PEN_MASK_TILT_X == wm::PEN_MASK_TILT_X);
    assert!(logic::PEN_MASK_TILT_Y == wm::PEN_MASK_TILT_Y);
    assert!(logic::WHEEL_DELTA as u32 == wm::WHEEL_DELTA);
    assert!(logic::VK_BACK == km::VK_BACK);
    assert!(logic::VK_TAB == km::VK_TAB);
    assert!(logic::VK_RETURN == km::VK_RETURN);
    assert!(logic::VK_SHIFT == km::VK_SHIFT);
    assert!(logic::VK_CONTROL == km::VK_CONTROL);
    assert!(logic::VK_MENU == km::VK_MENU);
    assert!(logic::VK_ESCAPE == km::VK_ESCAPE);
    assert!(logic::VK_SPACE == km::VK_SPACE);
    assert!(logic::VK_PRIOR == km::VK_PRIOR);
    assert!(logic::VK_NEXT == km::VK_NEXT);
    assert!(logic::VK_END == km::VK_END);
    assert!(logic::VK_HOME == km::VK_HOME);
    assert!(logic::VK_LEFT == km::VK_LEFT);
    assert!(logic::VK_UP == km::VK_UP);
    assert!(logic::VK_RIGHT == km::VK_RIGHT);
    assert!(logic::VK_DOWN == km::VK_DOWN);
    assert!(logic::VK_INSERT == km::VK_INSERT);
    assert!(logic::VK_DELETE == km::VK_DELETE);
    assert!(logic::VK_LWIN == km::VK_LWIN);
    assert!(logic::VK_RWIN == km::VK_RWIN);
    assert!(logic::VK_F1 == km::VK_F1);
    assert!(logic::VK_F1 + 11 == km::VK_F12);
    assert!(logic::VK_OEM_1 == km::VK_OEM_1);
    assert!(logic::VK_OEM_PLUS == km::VK_OEM_PLUS);
    assert!(logic::VK_OEM_COMMA == km::VK_OEM_COMMA);
    assert!(logic::VK_OEM_MINUS == km::VK_OEM_MINUS);
    assert!(logic::VK_OEM_PERIOD == km::VK_OEM_PERIOD);
    assert!(logic::VK_OEM_2 == km::VK_OEM_2);
    assert!(logic::VK_OEM_3 == km::VK_OEM_3);
    assert!(logic::VK_OEM_4 == km::VK_OEM_4);
    assert!(logic::VK_OEM_5 == km::VK_OEM_5);
    assert!(logic::VK_OEM_6 == km::VK_OEM_6);
    assert!(logic::VK_OEM_7 == km::VK_OEM_7);
};

// Firmas de las tres funciones del lápiz sintético (las mismas que declara
// `windows-sys`, pero como punteros a función para buscarlas a mano).
type CreateFn = unsafe extern "system" fn(POINTER_INPUT_TYPE, u32, POINTER_FEEDBACK_MODE) -> HSYNTHETICPOINTERDEVICE;
type InjectFn = unsafe extern "system" fn(HSYNTHETICPOINTERDEVICE, *const POINTER_TYPE_INFO, u32) -> BOOL;
type DestroyFn = unsafe extern "system" fn(HSYNTHETICPOINTERDEVICE);

/// Un lápiz sintético ya creado.
struct PenDevice {
    handle: HSYNTHETICPOINTERDEVICE,
    inject: InjectFn,
    destroy: DestroyFn,
}

impl PenDevice {
    /// Busca las funciones y crea el dispositivo. `None` si este Windows no
    /// las tiene (anterior a 1809) o si la creación falla.
    fn create() -> Option<Self> {
        // SAFETY: `GetModuleHandleW` y `GetProcAddress` reciben cadenas
        // constantes terminadas en cero. `user32.dll` ya está cargada (la usa
        // `SendInput`) y no se descarga mientras viva el proceso, así que los
        // punteros a función siguen valiendo. Los `transmute` convierten el
        // puntero genérico que devuelve `GetProcAddress` a la firma real de
        // cada función, que es la documentada por Microsoft.
        unsafe {
            let user32 = GetModuleHandleW(windows_sys::w!("user32.dll"));
            if user32.is_null() {
                return None;
            }
            let create = GetProcAddress(user32, windows_sys::s!("CreateSyntheticPointerDevice"))?;
            let inject = GetProcAddress(user32, windows_sys::s!("InjectSyntheticPointerInput"))?;
            let destroy = GetProcAddress(user32, windows_sys::s!("DestroySyntheticPointerDevice"))?;
            let create: CreateFn = std::mem::transmute(create);
            let inject: InjectFn = std::mem::transmute(inject);
            let destroy: DestroyFn = std::mem::transmute(destroy);
            // Un lápiz (PT_PEN), un solo contacto a la vez, y que Windows
            // muestre su indicador habitual de lápiz.
            let handle = create(PT_PEN, 1, POINTER_FEEDBACK_DEFAULT);
            if handle.is_null() {
                return None;
            }
            Some(PenDevice { handle, inject, destroy })
        }
    }

    fn inject(&self, frame: &PenFrame) -> bool {
        let pen = POINTER_PEN_INFO {
            pointerInfo: POINTER_INFO {
                pointerType: PT_PEN,
                pointerId: 0,
                pointerFlags: frame.pointer_flags(),
                // Píxeles físicos de la pantalla virtual (el proceso es
                // "DPI-aware", así que no hay que escalar nada).
                ptPixelLocation: POINT { x: frame.x, y: frame.y },
                // El resto (hora, ventana de destino…) a cero: lo rellena Windows.
                ..Default::default()
            },
            penFlags: frame.pen_flags(),
            penMask: frame.pen_mask(),
            pressure: frame.pressure.min(logic::PEN_MAX_PRESSURE),
            rotation: 0,
            tiltX: frame.tilt_x.clamp(-90, 90),
            tiltY: frame.tilt_y.clamp(-90, 90),
        };
        let info = POINTER_TYPE_INFO { r#type: PT_PEN, Anonymous: POINTER_TYPE_INFO_0 { penInfo: pen } };
        // SAFETY: `info` es una estructura válida que vive durante la
        // llamada, y `handle` lo creó `CreateSyntheticPointerDevice`.
        unsafe { (self.inject)(self.handle, &info, 1) != 0 }
    }
}

impl Drop for PenDevice {
    fn drop(&mut self) {
        // SAFETY: `handle` es válido y no se vuelve a usar.
        unsafe { (self.destroy)(self.handle) }
    }
}

/// El backend de verdad: habla con Windows.
pub struct System {
    pen: Option<PenDevice>,
    /// Para avisar una sola vez si la inyección del lápiz falla.
    warned: bool,
}

// SAFETY: el identificador del lápiz es un número opaco que Windows no ata a
// ningún hilo, y los punteros a función apuntan a código de `user32.dll`.
// Se puede crear en un hilo y usar en otro (nunca en dos a la vez: todos los
// métodos piden `&mut self`).
unsafe impl Send for System {}

impl System {
    pub fn new() -> Self {
        let pen = PenDevice::create();
        if pen.is_none() {
            eprintln!("intuos: este Windows no admite lápiz sintético; el lápiz funcionará como ratón (sin presión).");
        }
        System { pen, warned: false }
    }
}

impl Default for System {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend for System {
    fn cursor(&mut self) -> Option<(i32, i32)> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: `p` es un `POINT` válido donde Windows escribe la posición.
        let ok = unsafe { GetCursorPos(&mut p) } != 0;
        ok.then_some((p.x, p.y))
    }

    fn virtual_screen(&mut self) -> VirtualScreen {
        // SAFETY: `GetSystemMetrics` solo lee ajustes del sistema.
        unsafe {
            VirtualScreen {
                x: GetSystemMetrics(SM_XVIRTUALSCREEN),
                y: GetSystemMetrics(SM_YVIRTUALSCREEN),
                w: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
                h: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
            }
        }
    }

    fn send(&mut self, inputs: &[Input]) {
        if inputs.is_empty() {
            return;
        }
        let raw: Vec<INPUT> = inputs.iter().map(to_input).collect();
        // SAFETY: `raw` es un vector de `INPUT` válidos; se pasan su longitud
        // y el tamaño de cada elemento, como pide `SendInput`.
        unsafe {
            SendInput(raw.len() as u32, raw.as_ptr(), size_of::<INPUT>() as i32);
        }
    }

    fn has_pen(&self) -> bool {
        self.pen.is_some()
    }

    fn pen(&mut self, frame: &PenFrame) -> bool {
        let ok = self.pen.as_ref().is_some_and(|pen| pen.inject(frame));
        if !ok && !self.warned {
            self.warned = true;
            eprintln!("intuos: Windows ha rechazado un evento de lápiz (¿hay delante una app ejecutada como administrador?).");
        }
        ok
    }
}

/// Un `INPUT` de ratón.
fn mouse(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// Convierte una orden del traductor en el `INPUT` que entiende `SendInput`.
fn to_input(input: &Input) -> INPUT {
    match *input {
        Input::MoveAbs { nx, ny } => mouse(nx, ny, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
        Input::Button { button, down } => {
            // Los botones 4 y 5 comparten bandera ("X") y se distinguen por
            // `mouseData`.
            let (flags, data) = match (button, down) {
                (MouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
                (MouseButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
                (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
                (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
                (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
                (MouseButton::Back, true) => (MOUSEEVENTF_XDOWN, XBUTTON1 as u32),
                (MouseButton::Back, false) => (MOUSEEVENTF_XUP, XBUTTON1 as u32),
                (MouseButton::Forward, true) => (MOUSEEVENTF_XDOWN, XBUTTON2 as u32),
                (MouseButton::Forward, false) => (MOUSEEVENTF_XUP, XBUTTON2 as u32),
            };
            mouse(0, 0, data, flags)
        }
        // `mouseData` es un `u32`, pero para la rueda Windows lo lee como
        // número con signo: el `as u32` conserva los bits del negativo.
        Input::Wheel(units) => mouse(0, 0, units as u32, MOUSEEVENTF_WHEEL),
        Input::HWheel(units) => mouse(0, 0, units as u32, MOUSEEVENTF_HWHEEL),
        Input::Key(k) => {
            let mut flags = 0;
            if !k.down {
                flags |= KEYEVENTF_KEYUP;
            }
            if k.extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            // Además de la tecla virtual se manda su "scan code" (el número
            // de la tecla física), porque algunas apps solo miran ese.
            // SAFETY: `MapVirtualKeyW` solo consulta la tabla del teclado.
            let scan = unsafe { MapVirtualKeyW(k.vk as u32, MAPVK_VK_TO_VSC) } as u16;
            INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: k.vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
        }
    }
}
