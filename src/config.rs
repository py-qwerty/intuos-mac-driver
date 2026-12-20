//! Ajustes del controlador. Se guardan como JSON en
//! `~/Library/Application Support/IntuosMacDriver/config.json`.
//!
//! Todos los campos tienen valor por defecto (`#[serde(default)]`): si se añade
//! un ajuste nuevo, los ficheros antiguos se siguen leyendo.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::annotate::DrawConfig;
use crate::output::{Action, MouseButton};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub pen: PenConfig,
    pub touch: TouchConfig,
    /// Los 4 botones físicos de la tableta, de izquierda a derecha.
    pub buttons: [Action; 4],
    /// Modo «pintar en pantalla»: grosor, color y barra de herramientas.
    pub draw: DrawConfig,
    /// Soltar la tableta mientras la app Pizarra esté abierta (ella la usa en exclusiva).
    pub yield_to_pizarra: bool,
    /// Controlador en pausa (no inyecta nada, la tableta queda en modo ratón).
    pub paused: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pen: PenConfig::default(),
            touch: TouchConfig::default(),
            buttons: [
                Action::Draw,
                Action::Undo,
                Action::MissionControl,
                Action::ShowDesktop,
            ],
            draw: DrawConfig::default(),
            yield_to_pizarra: true,
            paused: false,
        }
    }
}

/// Qué pantalla recibe el lápiz.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScreenChoice {
    /// La pantalla principal (la de la barra de menús).
    #[default]
    Main,
    /// Todas las pantallas juntas (el rectángulo que las contiene).
    All,
    /// Una pantalla concreta, por su posición en la lista de pantallas.
    Index(u32),
}

/// Rectángulo normalizado (0..1) sobre la superficie de la tableta.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Default for Area {
    fn default() -> Self {
        Self { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PenConfig {
    pub enabled: bool,
    pub screen: ScreenChoice,
    /// Mantener la proporción: se usa la parte de la tableta con la forma de la
    /// pantalla, para que un círculo dibujado salga redondo.
    pub keep_aspect: bool,
    /// Parte de la tableta que se usa (para trabajar en una zona más pequeña).
    pub area: Area,
    /// Botón lateral inferior (el más cercano a la punta) y superior.
    pub button1: Action,
    pub button2: Action,
    /// Curva de presión: exponente (1 = lineal, <1 más blando, >1 más duro).
    pub pressure_curve: f32,
    /// Presión (0..1) a partir de la cual la punta hace clic.
    pub click_threshold: f32,
}

impl Default for PenConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            screen: ScreenChoice::Main,
            keep_aspect: true,
            area: Area::default(),
            button1: Action::Mouse(MouseButton::Right),
            button2: Action::Mouse(MouseButton::Middle),
            pressure_curve: 1.0,
            click_threshold: 0.02,
        }
    }
}

/// Qué hacen los gestos de tres dedos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThreeFinger {
    /// Como el trackpad: ← → cambia de escritorio, ↑ Mission Control, ↓ App Exposé.
    #[default]
    Spaces,
    /// Arrastrar con tres dedos (como la opción de accesibilidad del trackpad).
    Drag,
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TouchConfig {
    pub enabled: bool,
    /// Velocidad del puntero: puntos de pantalla por recorrido completo de la
    /// tableta a velocidad lenta (sin aceleración).
    pub speed: f32,
    /// Cuánto acelera el puntero al mover rápido (0 = nada).
    pub acceleration: f32,
    pub tap_to_click: bool,
    /// Toque con dos dedos = clic derecho.
    pub two_finger_tap_right_click: bool,
    /// Scroll "natural" (el contenido sigue a los dedos, como en el trackpad).
    pub natural_scroll: bool,
    /// Multiplicador del scroll.
    pub scroll_speed: f32,
    /// Inercia al soltar el scroll.
    pub momentum: bool,
    /// Inercia: fracción de la velocidad que se conserva cada 1/60 s
    /// (0,90 = frena enseguida; 0,98 = desliza mucho).
    pub friction: f32,
    pub pinch_zoom: bool,
    pub rotate: bool,
    pub three_finger: ThreeFinger,
    /// Gestos de cuatro dedos.
    pub four_up: Action,
    pub four_down: Action,
    pub four_left: Action,
    pub four_right: Action,
    pub four_tap: Action,
    /// Rechazo de palma.
    pub palm: PalmFilter,
}

impl Default for TouchConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            speed: 1400.0,
            acceleration: 1.0,
            tap_to_click: true,
            two_finger_tap_right_click: true,
            natural_scroll: true,
            scroll_speed: 1.0,
            momentum: true,
            friction: 0.95,
            pinch_zoom: true,
            rotate: true,
            three_finger: ThreeFinger::Spaces,
            four_up: Action::MissionControl,
            four_down: Action::AppExpose,
            four_left: Action::SpaceRight,
            four_right: Action::SpaceLeft,
            four_tap: Action::Launchpad,
            palm: PalmFilter::default(),
        }
    }
}

/// Lado en el que se apoya la mano al dibujar.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum PalmSide {
    #[default]
    Right,
    Left,
    Off,
}

/// Cómo distinguir la palma de un dedo (medido con capturas reales: un dedo
/// mide 4×4 o 5×5; la palma 7×9, 5×8, 9×7…; el canto de la mano y la muñeca
/// aparecen pegados al borde inferior y al del lado de la mano).
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PalmFilter {
    pub side: PalmSide,
    /// Franja del borde (fracción) donde un contacto nuevo cuenta como mano.
    pub margin: f32,
    /// ancho + alto a partir del cual el contacto es una palma.
    pub size: u8,
}

impl Default for PalmFilter {
    fn default() -> Self {
        Self { side: PalmSide::Right, margin: 0.04, size: 12 }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("IntuosMacDriver")
            .join("config.json")
    }

    /// Lee los ajustes; si no hay fichero o está roto, los de por defecto.
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, serde_json::to_string_pretty(self).map_err(std::io::Error::other)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_partial_files() {
        let c = Config::default();
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&s).unwrap(), c);
        // Un fichero con solo algunos campos se completa con los de por defecto.
        let p: Config = serde_json::from_str(r#"{"touch":{"speed":900.0}}"#).unwrap();
        assert_eq!(p.touch.speed, 900.0);
        assert_eq!(p.pen, PenConfig::default());
    }
}
