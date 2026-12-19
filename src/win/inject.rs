//! Convierte [`Out`](crate::output::Out) en eventos de Windows.
//!
//! El núcleo decide *qué* debe pasar ("mueve el puntero", "scroll de 12
//! puntos", "pellizco de +2 %") y este módulo lo traduce al idioma de
//! Windows. Es el equivalente de `mac::inject`, con la misma API:
//! [`Injector::new`] e [`Injector::post`].
//!
//! Tres piezas (todo explicado en `docs/inyeccion-windows.md`):
//! - [`logic`]: decisiones puras (atajos, acumuladores, estados del lápiz…),
//!   con tests. No sabe nada de Windows.
//! - [`driver`]: el traductor `Out` → órdenes sencillas. Tampoco llama a
//!   Windows: habla con un "backend", que en los tests es de mentira.
//! - `sys`: el backend de verdad (`SendInput`, lápiz sintético). Es lo único
//!   con `unsafe` y lo único que solo compila en Windows.
//!
//! En Windows no hace falta ningún permiso para inyectar eventos (no hay nada
//! parecido a "Accesibilidad" de macOS). La única barrera es UIPI: Windows no
//! deja inyectar en ventanas de apps ejecutadas como administrador si
//! nosotros no lo somos.
//!
//! Los `#[path]` de abajo dicen explícitamente dónde está cada fichero. Así
//! este módulo funciona igual se declare donde se declare (por ejemplo, desde
//! `lib.rs` con otro `#[path]` para ejecutar los tests en el Mac).

#[path = "inject/logic.rs"]
pub mod logic;

#[path = "inject/driver.rs"]
pub mod driver;

#[cfg(windows)]
#[path = "inject/sys.rs"]
pub mod sys;

pub use driver::Options;

/// ¿Tenemos permiso para inyectar eventos? En Windows, siempre. Existe por
/// simetría con macOS, donde hay que pedir el permiso de Accesibilidad.
pub fn has_permission() -> bool {
    true
}

/// Inyector de eventos. Se crea y se usa desde el hilo del motor.
#[cfg(windows)]
pub struct Injector {
    driver: driver::Driver<sys::System>,
}

#[cfg(windows)]
impl Default for Injector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
impl Injector {
    /// Crea el inyector (y, si este Windows lo admite, el lápiz sintético).
    pub fn new() -> Self {
        Self::with_options(Options::default())
    }

    /// Como [`Injector::new`], eligiendo la escala del scroll y del zoom.
    pub fn with_options(opts: Options) -> Self {
        Injector { driver: driver::Driver::new(sys::System::new(), opts) }
    }

    pub fn options(&self) -> Options {
        self.driver.options()
    }

    /// Igual que la función suelta [`has_permission`]; así se puede escribir
    /// `Injector::has_permission()` como en macOS.
    pub fn has_permission() -> bool {
        has_permission()
    }

    /// `true` si el lápiz se inyecta como lápiz de verdad (con presión);
    /// `false` si se está usando el plan B (ratón, sin presión).
    pub fn pen_is_native(&self) -> bool {
        self.driver.pen_is_native()
    }

    /// Convierte un `Out` en eventos de Windows.
    pub fn post(&mut self, out: &crate::output::Out) {
        self.driver.post(out);
    }

    /// Mantiene "vivo" el lápiz cuando está quieto. Conviene llamarlo en cada
    /// vuelta del bucle del motor; ver [`driver::Driver::keep_alive`].
    pub fn keep_alive(&mut self) {
        self.driver.keep_alive();
    }

    /// Suelta todo lo que el inyector mantenga pulsado. También se hace solo
    /// al destruirlo.
    pub fn release_all(&mut self) {
        self.driver.release_all();
    }
}
