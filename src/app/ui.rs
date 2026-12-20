//! La ventana de Ajustes (egui).
//!
//! egui es una interfaz de "modo inmediato": no se guardan botones ni
//! casillas; en cada fotograma se vuelve a describir toda la ventana a partir
//! de los datos. Aquí: se copia la configuración, los controles modifican la
//! copia y, si al final es distinta, se entrega a [`Shared`] (que avisa al
//! motor y la guarda en disco).
//!
//! La ventana no termina la app al cerrarse: solo se oculta. Se vuelve a abrir
//! desde el icono de la barra de menús.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Layout, Pos2, Rect as ERect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::annotate::{COLOR_NAMES, COLORS, StrokeSize, ToolbarMode};
use crate::config::{Area, Config, PalmSide, ScreenChoice, ThreeFinger};
use crate::app::state::{Screens, Shared, State};
use crate::platform::{sys, tray};
use crate::output::Action;
use crate::pen::Pen;
use crate::protocol::{PEN_MAX_X, PEN_MAX_Y};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Pen,
    Touch,
    Buttons,
    Draw,
    General,
}

impl Section {
    const ALL: [Section; 5] = [Section::Pen, Section::Touch, Section::Buttons, Section::Draw, Section::General];

    fn label(self) -> &'static str {
        match self {
            Section::Pen => "Lápiz",
            Section::Touch => "Táctil",
            Section::Buttons => "Botones de la tableta",
            Section::Draw => "Pintar en pantalla",
            Section::General => "General",
        }
    }
}

/// Qué se está arrastrando en el dibujo de la zona de la tableta.
#[derive(Clone, Copy)]
enum AreaDrag {
    /// Una esquina: `right`/`bottom` dicen cuál de los dos bordes se mueve.
    Corner { right: bool, bottom: bool },
    /// El rectángulo entero; se guarda dónde se agarró (respecto a su esquina).
    Move { dx: f32, dy: f32 },
}

pub struct SettingsApp {
    shared: Arc<Shared>,
    section: Section,
    /// Se ha pulsado «Restaurar…» y falta confirmar.
    confirm_reset: bool,
    area_drag: Option<AreaDrag>,
    /// Último botón de la tableta que se pulsó (para el detector).
    last_button: Option<usize>,
    /// Arrancar con la ventana oculta (lo normal) o a la vista.
    start_hidden: bool,
    /// Fotogramas pintados hasta ahora (solo importan los dos primeros).
    frames: u32,
}

impl SettingsApp {
    pub fn new(shared: Arc<Shared>, ctx: &egui::Context, start_hidden: bool) -> Self {
        // eframe enseña la ventana en cuanto pinta el primer fotograma. Para
        // arrancar oculta sin que se vea un destello, se hace transparente
        // ahora y se oculta de verdad en el segundo fotograma (ver `ui`).
        if start_hidden {
            sys::set_settings_window_alpha(0.0);
        }
        // Un poco más de aire y letra algo mayor que la de egui por defecto
        // (se aplica tanto al tema claro como al oscuro; el tema sigue al del sistema).
        ctx.all_styles_mut(|style| {
            use egui::{FontFamily::Proportional, FontId, TextStyle};
            style.text_styles.insert(TextStyle::Body, FontId::new(14.0, Proportional));
            style.text_styles.insert(TextStyle::Button, FontId::new(14.0, Proportional));
            style.text_styles.insert(TextStyle::Small, FontId::new(12.0, Proportional));
            style.spacing.item_spacing = vec2(8.0, 7.0);
            style.spacing.button_padding = vec2(10.0, 5.0);
            style.spacing.interact_size.y = 26.0;
        });
        Self { shared, section: Section::Pen, confirm_reset: false, area_drag: None, last_button: None, start_hidden, frames: 0 }
    }
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Los dos primeros fotogramas: colocar la ventana como toca al arrancar.
        if self.frames < 2 {
            if self.frames == 0 {
                ctx.request_repaint(); // que haya un segundo fotograma enseguida
            } else if self.start_hidden {
                sys::hide_settings_window();
                sys::set_settings_window_alpha(1.0);
                self.shared.window_visible.store(false, Ordering::Relaxed);
            } else {
                tray::open_settings(&self.shared);
            }
            self.frames += 1;
        }
        // Cerrar la ventana (botón rojo o ⌘W) solo la oculta: el controlador
        // sigue trabajando desde la barra de menús.
        let close = ui.input(|i| i.viewport().close_requested() || (i.modifiers.command && i.key_pressed(egui::Key::W)));
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.shared.window_visible.store(false, Ordering::Relaxed);
            self.shared.save_if_dirty();
            self.confirm_reset = false;
        }

        let state = self.shared.state();
        let mut cfg = self.shared.config();
        let before = cfg.clone();

        egui::Panel::top("estado").show(ui, |ui| self.status_bar(ui, state, &mut cfg));
        if state == State::NoPermission {
            egui::CentralPanel::default().show(ui, |ui| self.permission_page(ui));
        } else {
            egui::Panel::left("secciones").exact_size(230.0).resizable(false).show(ui, |ui| self.sidebar(ui, &mut cfg));
            egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    self.notice(ui);
                    match self.section {
                        Section::Pen => self.pen_page(ui, &mut cfg),
                        Section::Touch => touch_page(ui, &mut cfg),
                        Section::Buttons => self.buttons_page(ui, &mut cfg),
                        Section::Draw => draw_page(ui, &mut cfg),
                        Section::General => self.general_page(ui, &mut cfg),
                    }
                    ui.add_space(12.0);
                });
            });
        }

        if cfg != before {
            self.shared.set_config(cfg);
            tray::refresh();
        }
    }
}

// ------------------------------------------------------------ Piezas comunes

const GAP: f32 = 10.0;

fn accent(ui: &Ui) -> Color32 {
    ui.visuals().selection.bg_fill
}

/// Una tarjeta con título que ocupa todo el ancho.
fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::group(ui.style()).inner_margin(14.0).corner_radius(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).strong().size(16.0));
        ui.add_space(4.0);
        add(ui);
    });
    ui.add_space(GAP);
}

/// Una fila de ajuste: a la izquierda el nombre y una explicación; a la
/// derecha el control, que ocupa el resto del ancho.
fn row(ui: &mut Ui, title: &str, help: &str, add: impl FnOnce(&mut Ui)) {
    ui.separator();
    let total = ui.available_width();
    let label_w = (total * 0.38).clamp(200.0, 460.0);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(label_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(label_w);
            ui.label(title);
            if !help.is_empty() {
                ui.label(RichText::new(help).size(12.0).weak());
            }
        });
        let rest = (total - label_w - ui.spacing().item_spacing.x).max(120.0);
        ui.allocate_ui_with_layout(vec2(rest, 0.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(rest);
            add(ui);
        });
    });
}

/// Interruptor (como los de Ajustes del Sistema).
fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let size = vec2(40.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, *on, ""));
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool(response.id, *on);
        let off = ui.visuals().widgets.inactive.bg_fill;
        let fill = off.lerp_to_gamma(accent(ui), t);
        ui.painter().rect_filled(rect, size.y / 2.0, fill);
        let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
        ui.painter().circle_filled(pos2(x, rect.center().y), 8.5, Color32::WHITE);
    }
    response
}

/// Deslizador que ocupa todo el ancho disponible. `show` escribe el valor.
fn slider(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, show: impl Fn(f32) -> String + 'static) {
    ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(80.0);
    ui.add(egui::Slider::new(value, range).custom_formatter(move |v, _| show(v as f32)));
}

/// Desplegable para elegir entre unas pocas opciones con nombre.
fn choice<T: PartialEq + Copy>(ui: &mut Ui, id: &str, value: &mut T, options: &[(T, String)]) {
    let current = options.iter().find(|(v, _)| v == value).map(|(_, name)| name.clone()).unwrap_or_default();
    let width = ui.available_width().min(520.0);
    egui::ComboBox::from_id_salt(id).selected_text(current).width(width).show_ui(ui, |ui| {
        for (option, name) in options {
            ui.selectable_value(value, *option, name.as_str());
        }
    });
}

/// Desplegable con todas las acciones posibles.
fn action_choice(ui: &mut Ui, id: &str, value: &mut Action) {
    let mut options: Vec<(Action, String)> = Action::CHOICES.iter().map(|a| (*a, a.label())).collect();
    // Una acción puesta a mano en el fichero (p. ej. un atajo) no está en la
    // lista: se añade para no perderla.
    if !options.iter().any(|(a, _)| a == value) {
        options.push((*value, value.label()));
    }
    choice(ui, id, value, &options);
}

fn percent(v: f32) -> String {
    format!("{:.0} %", v * 100.0)
}

// ---------------------------------------------------------------- La ventana

impl SettingsApp {
    /// Barra de arriba: estado del controlador y datos en vivo.
    fn status_bar(&mut self, ui: &mut Ui, state: State, cfg: &mut Config) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            let color = match state {
                State::Connected => Color32::from_rgb(52, 199, 89),
                State::Paused => Color32::GRAY,
                State::YieldedToPizarra => Color32::from_rgb(10, 132, 255),
                _ => Color32::from_rgb(255, 159, 10),
            };
            let (dot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 5.5, color);
            ui.label(RichText::new(state.label()).strong().size(15.0));
            if self.shared.demo {
                ui.label(RichText::new("(modo demostración: no se usa la tableta)").weak());
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.0);
                if state != State::NoPermission {
                    let text = if cfg.paused { "Activar" } else { "Pausar" };
                    if ui.button(text).clicked() {
                        cfg.paused = !cfg.paused;
                    }
                }
                if state == State::Connected {
                    let live = &self.shared.live;
                    let fingers = live.fingers.load(Ordering::Relaxed);
                    let touch = match fingers {
                        0 => "Sin dedos".to_owned(),
                        1 => "1 dedo".to_owned(),
                        n => format!("{n} dedos"),
                    };
                    ui.label(RichText::new(touch).weak());
                    ui.label(RichText::new("·").weak());
                    let pen = if live.pen_near.load(Ordering::Relaxed) { "Lápiz cerca" } else { "Lápiz lejos" };
                    ui.label(RichText::new(pen).weak());
                }
            });
        });
        ui.add_space(8.0);
    }

    /// Columna izquierda: secciones y «Restaurar valores por defecto».
    fn sidebar(&mut self, ui: &mut Ui, cfg: &mut Config) {
        ui.add_space(10.0);
        for section in Section::ALL {
            let selected = self.section == section;
            let text = RichText::new(section.label()).size(15.0);
            if ui.add_sized([ui.available_width(), 34.0], egui::Button::selectable(selected, text)).clicked() {
                self.section = section;
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(10.0);
            if self.confirm_reset {
                ui.horizontal(|ui| {
                    if ui.button("Sí, restaurar").clicked() {
                        // Se conserva la pausa: restaurar no debe encender ni
                        // apagar el controlador por sorpresa.
                        *cfg = Config { paused: cfg.paused, ..Config::default() };
                        self.confirm_reset = false;
                    }
                    if ui.button("No").clicked() {
                        self.confirm_reset = false;
                    }
                });
                ui.label("¿Volver a los ajustes de fábrica?");
            } else if ui.add_sized([ui.available_width(), 30.0], egui::Button::new("Restaurar valores por defecto")).clicked() {
                self.confirm_reset = true;
            }
        });
    }

    /// Aviso (p. ej. un error) que se puede cerrar.
    fn notice(&mut self, ui: &mut Ui) {
        let mut notice = self.shared.notice.lock().unwrap();
        if let Some(text) = notice.clone() {
            let mut dismiss = false;
            egui::Frame::group(ui.style()).inner_margin(12.0).corner_radius(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(text).color(ui.visuals().warn_fg_color));
                    dismiss = ui.button("Entendido").clicked();
                });
            });
            ui.add_space(GAP);
            if dismiss {
                *notice = None;
            }
        }
    }

    /// Lo que se ve mientras falta el permiso de Accesibilidad.
    fn permission_page(&mut self, ui: &mut Ui) {
        ui.add_space(14.0);
        card(ui, "Hace falta el permiso de Accesibilidad", |ui| {
            ui.label(
                "Este controlador convierte lo que haces en la tableta en movimientos del puntero, clics, \
                 desplazamiento y gestos que funcionan en todas las apps. macOS solo deja hacer eso a las apps \
                 que tú autorizas en «Accesibilidad», para que ningún programa pueda manejar tu Mac sin permiso.",
            );
            ui.add_space(8.0);
            ui.label("Cómo darlo:");
            ui.label("  1.  Pulsa el botón de abajo. Se abrirá Ajustes del Sistema ▸ Privacidad y seguridad ▸ Accesibilidad.");
            ui.label("  2.  Activa el interruptor de «Intuos Driver» en la lista (te pedirá tu contraseña o Touch ID).");
            ui.label("  3.  Vuelve aquí: el controlador se pone en marcha solo en cuanto detecta el permiso.");
            ui.add_space(12.0);
            let button = egui::Button::new(RichText::new("Abrir Ajustes del Sistema y dar el permiso").size(16.0).color(Color32::WHITE)).fill(accent(ui));
            if ui.add_sized([ui.available_width(), 42.0], button).clicked() {
                sys::request_accessibility();
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Esperando el permiso… (se comprueba varias veces por segundo)").weak());
            });
        });
        card(ui, "Si ya lo habías dado y sigue saliendo esto", |ui| {
            ui.label(
                "macOS asocia el permiso a la versión exacta de la app. Si la has vuelto a compilar, quita \
                 «Intuos Driver» de la lista de Accesibilidad con el botón «−», y vuelve a añadirla o pulsa otra \
                 vez el botón de arriba.",
            );
        });
    }

    fn pen_page(&mut self, ui: &mut Ui, cfg: &mut Config) {
        let screens = self.shared.screens();
        card(ui, "Lápiz", |ui| {
            ui.label(RichText::new("El lápiz mueve el puntero en modo absoluto: cada punto de la tableta es un punto de la pantalla.").weak());
            row(ui, "Usar el lápiz", "", |ui| {
                toggle(ui, &mut cfg.pen.enabled);
            });
            row(ui, "Pantalla", "A qué pantalla corresponde la tableta.", |ui| {
                let mut options = vec![(ScreenChoice::Main, "Pantalla principal".to_owned()), (ScreenChoice::All, "Todas las pantallas juntas".to_owned())];
                for (i, s) in screens.all.iter().enumerate() {
                    options.push((ScreenChoice::Index(i as u32), format!("Pantalla {} ({:.0} × {:.0})", i + 1, s.w, s.h)));
                }
                if let ScreenChoice::Index(i) = cfg.pen.screen
                    && i as usize >= screens.all.len()
                {
                    options.push((cfg.pen.screen, format!("Pantalla {} (desconectada: se usa la principal)", i + 1)));
                }
                choice(ui, "pantalla", &mut cfg.pen.screen, &options);
            });
            row(ui, "Mantener la proporción", "Usa solo la parte de la tableta con la forma de la pantalla, para que un círculo salga redondo.", |ui| {
                toggle(ui, &mut cfg.pen.keep_aspect);
            });
        });

        card(ui, "Zona de la tableta", |ui| {
            ui.label(
                RichText::new("Arrastra el rectángulo para moverlo o sus esquinas para cambiar el tamaño. Una zona pequeña mueve el puntero más rápido con menos recorrido de la mano.")
                    .weak(),
            );
            ui.add_space(6.0);
            self.area_editor(ui, cfg, &screens);
        });

        card(ui, "Botones y presión", |ui| {
            row(ui, "Botón lateral inferior", "El más cercano a la punta.", |ui| action_choice(ui, "lateral1", &mut cfg.pen.button1));
            row(ui, "Botón lateral superior", "", |ui| action_choice(ui, "lateral2", &mut cfg.pen.button2));
            row(ui, "Curva de presión", "1 = lineal. Menos de 1: más blando (llegas antes al máximo). Más de 1: más duro.", |ui| {
                let exponent = cfg.pen.pressure_curve;
                pressure_plot(ui, exponent);
                slider(ui, &mut cfg.pen.pressure_curve, 0.3..=3.0, |v| format!("{v:.2}"));
            });
            row(ui, "Umbral de clic", "Presión mínima para que la punta haga clic. Súbelo si hace clic sin querer al rozar.", |ui| {
                slider(ui, &mut cfg.pen.click_threshold, 0.0..=0.3, percent);
            });
        });
    }

    /// Dibujo de la tableta con la zona activa, que se puede arrastrar.
    fn area_editor(&mut self, ui: &mut Ui, cfg: &mut Config, screens: &Screens) {
        let aspect = PEN_MAX_X / PEN_MAX_Y;
        let total = ui.available_width();
        // El dibujo a la izquierda y los datos a la derecha, repartiéndose
        // todo el ancho de la ventana.
        let draw_w = (total * 0.62).clamp(260.0, 680.0);
        let mut reset = false;
        let mut info = (0.0, 0.0);
        ui.horizontal_top(|ui| {
            let (response, painter) = ui.allocate_painter(vec2(draw_w, draw_w / aspect), Sense::click_and_drag());
            info = self.area_canvas(&response, &painter, ui, cfg, screens);
            ui.vertical(|ui| {
                let a = cfg.pen.area;
                ui.label(format!("Zona elegida: {:.0} % × {:.0} % de la tableta", (a.x1 - a.x0).abs() * 100.0, (a.y1 - a.y0).abs() * 100.0));
                ui.label(format!("En uso: {:.0} × {:.0} mm (la tableta mide 152 × 95 mm)", info.0, info.1));
                ui.add_space(6.0);
                ui.label(RichText::new("El borde marca la zona que has elegido.").size(12.0).weak());
                ui.label(RichText::new("El relleno es la parte que corresponde a la pantalla: es más pequeña si se mantiene la proporción.").size(12.0).weak());
                ui.label(RichText::new("Arrastrar fuera del rectángulo dibuja una zona nueva.").size(12.0).weak());
                ui.add_space(6.0);
                reset = ui.button("Usar toda la tableta").clicked();
            });
        });
        if reset {
            cfg.pen.area = Area::default();
        }
    }

    /// El lienzo del editor: atiende al ratón y dibuja. Devuelve el tamaño en
    /// milímetros de la zona que se usa de verdad.
    fn area_canvas(&mut self, response: &egui::Response, painter: &egui::Painter, ui: &Ui, cfg: &mut Config, screens: &Screens) -> (f32, f32) {
        // Un margen para que los tiradores de las esquinas no se corten.
        let tablet = response.rect.shrink(8.0);
        let to_px = |x: f32, y: f32| pos2(tablet.left() + x * tablet.width(), tablet.top() + y * tablet.height());
        let to_norm = |p: Pos2| (((p.x - tablet.left()) / tablet.width()).clamp(0.0, 1.0), ((p.y - tablet.top()) / tablet.height()).clamp(0.0, 1.0));

        let a = &mut cfg.pen.area;
        let corners = |a: &Area| [(a.x0, a.y0), (a.x1, a.y0), (a.x0, a.y1), (a.x1, a.y1)];
        let near_corner = |a: &Area, p: Pos2| {
            corners(a).iter().position(|&(x, y)| to_px(x, y).distance(p) < 14.0).map(|i| AreaDrag::Corner { right: i % 2 == 1, bottom: i >= 2 })
        };
        let inside = |a: &Area, p: Pos2| ERect::from_two_pos(to_px(a.x0, a.y0), to_px(a.x1, a.y1)).contains(p);

        if response.drag_started()
            && let Some(p) = response.interact_pointer_pos()
        {
            let (nx, ny) = to_norm(p);
            self.area_drag = Some(if let Some(corner) = near_corner(a, p) {
                corner
            } else if inside(a, p) {
                AreaDrag::Move { dx: nx - a.x0, dy: ny - a.y0 }
            } else {
                // Fuera del rectángulo: se empieza uno nuevo desde ahí.
                *a = Area { x0: nx, y0: ny, x1: nx, y1: ny };
                AreaDrag::Corner { right: true, bottom: true }
            });
        }
        if let (Some(drag), Some(p)) = (self.area_drag, response.interact_pointer_pos()) {
            let (nx, ny) = to_norm(p);
            match drag {
                AreaDrag::Corner { right, bottom } => {
                    *(if right { &mut a.x1 } else { &mut a.x0 }) = nx;
                    *(if bottom { &mut a.y1 } else { &mut a.y0 }) = ny;
                }
                AreaDrag::Move { dx, dy } => {
                    let (w, h) = (a.x1 - a.x0, a.y1 - a.y0);
                    a.x0 = (nx - dx).clamp(0.0, 1.0 - w);
                    a.y0 = (ny - dy).clamp(0.0, 1.0 - h);
                    (a.x1, a.y1) = (a.x0 + w, a.y0 + h);
                }
            }
        }
        if response.drag_stopped() {
            self.area_drag = None;
            // Dejarla ordenada (x0 < x1, y0 < y1) y con un tamaño mínimo.
            let (x0, x1, y0, y1) = (a.x0.min(a.x1), a.x0.max(a.x1), a.y0.min(a.y1), a.y0.max(a.y1));
            *a = if x1 - x0 < 0.08 || y1 - y0 < 0.08 { Area::default() } else { Area { x0, y0, x1, y1 } };
        }
        if let Some(p) = response.hover_pos() {
            let icon = if self.area_drag.is_some() || near_corner(a, p).is_some() {
                CursorIcon::Crosshair
            } else if inside(a, p) {
                CursorIcon::Grab
            } else {
                CursorIcon::Default
            };
            ui.ctx().set_cursor_icon(icon);
        }

        // --- Dibujo ---
        let visuals = ui.visuals();
        let accent = visuals.selection.bg_fill;
        painter.rect_filled(tablet, 12.0, visuals.extreme_bg_color);
        painter.rect_stroke(tablet, 12.0, Stroke::new(1.0, visuals.weak_text_color()), StrokeKind::Inside);
        // La parte que de verdad se usa (recortada si se mantiene la proporción).
        let screen = screens.rect_for(cfg.pen.screen);
        let (ex0, ey0, ex1, ey1) = Pen::new(&cfg.pen, screen).active_rect();
        let effective = ERect::from_two_pos(to_px(ex0, ey0), to_px(ex1, ey1));
        painter.rect_filled(effective, 4.0, accent.gamma_multiply(0.35));
        painter.text(effective.center(), egui::Align2::CENTER_CENTER, "Pantalla", egui::FontId::proportional(14.0), visuals.text_color());
        // La zona elegida y sus esquinas.
        let a = cfg.pen.area;
        let chosen = ERect::from_two_pos(to_px(a.x0, a.y0), to_px(a.x1, a.y1));
        painter.rect_stroke(chosen, 4.0, Stroke::new(2.0, accent), StrokeKind::Middle);
        for (x, y) in corners(&a) {
            painter.circle_filled(to_px(x, y), 6.0, accent);
            painter.circle_stroke(to_px(x, y), 6.0, Stroke::new(1.5, Color32::WHITE));
        }

        ((ex1 - ex0) * 152.0, (ey1 - ey0) * 95.0)
    }

    fn buttons_page(&mut self, ui: &mut Ui, cfg: &mut Config) {
        let mask = self.shared.live.buttons.load(Ordering::Relaxed);
        if mask != 0 {
            self.last_button = Some(mask.trailing_zeros() as usize);
        }
        let connected = self.shared.state() == State::Connected;

        card(ui, "Detector de botones", |ui| {
            ui.label(RichText::new("Pulsa un botón de la tableta para ver qué número tiene. (Ojo: mientras lo pruebas también hace su acción.)").weak());
            ui.add_space(6.0);
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
            let gap = 10.0;
            let w = (width - gap * 3.0) / 4.0;
            for i in 0..4 {
                let r = ERect::from_min_size(pos2(rect.left() + i as f32 * (w + gap), rect.top()), vec2(w, 64.0));
                let pressed = mask & (1 << i) != 0;
                let fill = if pressed { accent(ui) } else { ui.visuals().extreme_bg_color };
                ui.painter().rect_filled(r, CornerRadius::same(10), fill);
                if self.last_button == Some(i) && !pressed {
                    ui.painter().rect_stroke(r, CornerRadius::same(10), Stroke::new(2.0, accent(ui)), StrokeKind::Inside);
                }
                let color = if pressed { Color32::WHITE } else { ui.visuals().text_color() };
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, format!("Botón {}", i + 1), egui::FontId::proportional(16.0), color);
            }
            ui.add_space(6.0);
            let text = if !connected {
                "El detector solo funciona con la tableta conectada y el controlador activo.".to_owned()
            } else if mask != 0 {
                format!("Pulsado ahora: botón {}", mask.trailing_zeros() + 1)
            } else if let Some(i) = self.last_button {
                format!("Último pulsado: botón {}", i + 1)
            } else {
                "Esperando a que pulses un botón…".to_owned()
            };
            ui.label(text);
        });

        card(ui, "Qué hace cada botón", |ui| {
            for (i, action) in cfg.buttons.iter_mut().enumerate() {
                let pressed = mask & (1 << i) != 0;
                let title = if pressed { format!("Botón {}  ●", i + 1) } else { format!("Botón {}", i + 1) };
                row(ui, &title, "", |ui| action_choice(ui, &format!("boton{i}"), action));
            }
            ui.separator();
            ui.label(
                RichText::new(
                    "Nota: «Pausar / reanudar el controlador» pausa desde la tableta, pero en pausa la tableta vuelve a modo ratón \
                     y sus botones ya no llegan: para reanudar usa el icono de ".to_owned() + sys::TRAY_PLACE + ".",
                )
                .small()
                .weak(),
            );
        });
    }

    fn general_page(&mut self, ui: &mut Ui, cfg: &mut Config) {
        card(ui, "General", |ui| {
            row(
                ui,
                "Ceder la tableta a Pizarra",
                "Mientras la app Pizarra tenga el foco, el controlador suelta la tableta para que la use ella. Al pasar a otra app (o cerrarla), la recupera.",
                |ui| {
                    toggle(ui, &mut cfg.yield_to_pizarra);
                },
            );
            row(ui, "Abrir al iniciar sesión", sys::LOGIN_HELP, |ui| {
                let mut on = self.shared.login_item.load(Ordering::Relaxed);
                if toggle(ui, &mut on).changed() {
                    tray::toggle_login_item(&self.shared);
                }
                if !sys::is_bundled() {
                    ui.label(RichText::new("Solo disponible en la app empaquetada.").weak());
                }
            });
            row(ui, "Controlador en pausa", "En pausa no se inyecta nada y la tableta funciona como un ratón normal.", |ui| {
                toggle(ui, &mut cfg.paused);
            });
        });

        card(ui, "Información", |ui| {
            if sys::NEEDS_PERMISSION {
                row(ui, "Permiso de Accesibilidad", "", |ui| {
                    ui.label(if self.shared.demo { "Modo demostración (no se comprueba)" } else { "Concedido" });
                });
            }
            row(ui, "Fichero de ajustes", "Se guarda solo al cambiar algo. Los atajos de teclado a medida se editan ahí.", |ui| {
                ui.add(egui::Label::new(RichText::new(Config::path().display().to_string()).monospace()).wrap());
            });
            row(ui, "Versión", "", |ui| {
                ui.label(env!("CARGO_PKG_VERSION"));
            });
        });
    }
}

fn draw_page(ui: &mut Ui, cfg: &mut Config) {
    card(ui, "Pintar en pantalla", |ui| {
        ui.label(
            RichText::new(
                "Dibuja encima de todo para enseñar cosas. Se entra y se sale con el botón que tenga la acción \
                 «Pintar en pantalla» (por defecto el botón 1) o desde el menú.",
            )
            .weak(),
        );
        let sizes: Vec<(StrokeSize, String)> = StrokeSize::ALL.iter().map(|s| (*s, s.label().to_owned())).collect();
        row(ui, "Grosor al empezar", "Con el botón 3 se cambia mientras pintas.", |ui| choice(ui, "grosor", &mut cfg.draw.size, &sizes));
        let colors: Vec<(usize, String)> = COLOR_NAMES.iter().enumerate().map(|(i, n)| (i, (*n).to_owned())).collect();
        row(ui, "Color al empezar", "Se cambia en la barra de herramientas.", |ui| {
            let (r, g, b) = COLORS[cfg.draw.color.min(COLORS.len() - 1)];
            let swatch = Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8);
            let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 8.0, swatch);
            choice(ui, "color", &mut cfg.draw.color, &colors);
        });
        let modes: Vec<(ToolbarMode, String)> =
            [ToolbarMode::Always, ToolbarMode::OnChange].iter().map(|m| (*m, m.label().to_owned())).collect();
        row(ui, "Barra de herramientas", "Arriba de la pantalla del lápiz; se pulsa con el lápiz.", |ui| {
            choice(ui, "barra", &mut cfg.draw.toolbar, &modes)
        });
    });

    card(ui, "Controles mientras pintas", |ui| {
        let line = |ui: &mut Ui, what: &str, does: &str| {
            row(ui, what, "", |ui| {
                ui.label(does);
            });
        };
        line(ui, "Botón lateral inferior (mantener)", "Dibujar flechas");
        line(ui, "Botón lateral superior (mantener)", "Goma: borra lo que toques");
        line(ui, "Botón 2 de la tableta", "Recuadro animado (otra vez: vuelve a la herramienta de antes)");
        line(ui, "Botón 3 de la tableta", "Grosor: fino → medio → grueso");
        line(ui, "Botón 4 de la tableta", "Deshacer; mantenido, borrar todo");
        line(ui, "Botón 1 de la tableta", "Salir (y se borra lo dibujado)");
        line(
            ui,
            "Barra de herramientas",
            "Lápiz, fluorescente, puntero láser, flecha, recuadro, foco, colores, grosor, deshacer, borrar todo, captura y salir",
        );
        ui.separator();
        ui.label(
            RichText::new(
                if cfg!(windows) {
                    "La captura guarda un PNG de la pantalla con lo pintado en Imágenes ▸ Capturas de pantalla y lo copia \
                     al portapapeles."
                } else {
                    "La captura guarda un PNG de la pantalla con lo pintado donde macOS guarda las capturas (normalmente \
                     el Escritorio) y lo copia al portapapeles. La primera vez macOS pide el permiso de Grabación de pantalla."
                },
            )
            .small()
            .weak(),
        );
    });
}

fn touch_page(ui: &mut Ui, cfg: &mut Config) {
    let t = &mut cfg.touch;
    card(ui, "Táctil", |ui| {
        ui.label(RichText::new("La superficie táctil funciona como un trackpad: un dedo mueve el puntero y varios dedos hacen gestos.").weak());
        row(ui, "Usar el táctil", "", |ui| {
            toggle(ui, &mut t.enabled);
        });
        row(ui, "Velocidad del puntero", "Puntos de pantalla que recorre el puntero al cruzar la tableta despacio.", |ui| {
            slider(ui, &mut t.speed, 300.0..=4000.0, |v| format!("{v:.0}"));
        });
        row(ui, "Aceleración", "Cuánto más corre el puntero al mover el dedo rápido (0 = nada).", |ui| {
            slider(ui, &mut t.acceleration, 0.0..=3.0, |v| format!("{v:.2}"));
        });
        row(ui, "Tocar para hacer clic", "Un toque corto con un dedo = clic.", |ui| {
            toggle(ui, &mut t.tap_to_click);
        });
        row(ui, "Toque con dos dedos = clic derecho", "", |ui| {
            toggle(ui, &mut t.two_finger_tap_right_click);
        });
    });

    card(ui, "Desplazamiento (dos dedos)", |ui| {
        row(ui, "Desplazamiento natural", "El contenido sigue a los dedos, como en el trackpad.", |ui| {
            toggle(ui, &mut t.natural_scroll);
        });
        row(ui, "Velocidad de desplazamiento", "", |ui| {
            slider(ui, &mut t.scroll_speed, 0.2..=4.0, |v| format!("× {v:.2}"));
        });
        row(ui, "Inercia", "Al soltar, el contenido sigue moviéndose un poco y se va frenando.", |ui| {
            toggle(ui, &mut t.momentum);
        });
        row(ui, "Duración de la inercia", "Parte de la velocidad que se conserva cada 1/60 s. Más alto = desliza más lejos.", |ui| {
            ui.add_enabled_ui(t.momentum, |ui| slider(ui, &mut t.friction, 0.85..=0.99, percent));
        });
    });

    card(ui, "Gestos", |ui| {
        row(ui, "Pellizcar para ampliar", "Dos dedos que se separan o se juntan.", |ui| {
            toggle(ui, &mut t.pinch_zoom);
        });
        row(ui, "Girar con dos dedos", "", |ui| {
            toggle(ui, &mut t.rotate);
        });
        row(ui, "Tres dedos", "", |ui| {
            let options = [
                (ThreeFinger::Spaces, "Como el trackpad: ← → escritorios, ↑ Mission Control, ↓ App Exposé".to_owned()),
                (ThreeFinger::Drag, "Arrastrar con tres dedos".to_owned()),
                (ThreeFinger::Off, "Nada".to_owned()),
            ];
            choice(ui, "tres", &mut t.three_finger, &options);
        });
        row(ui, "Cuatro dedos hacia arriba ↑", "", |ui| action_choice(ui, "cuatro_arriba", &mut t.four_up));
        row(ui, "Cuatro dedos hacia abajo ↓", "", |ui| action_choice(ui, "cuatro_abajo", &mut t.four_down));
        row(ui, "Cuatro dedos hacia la izquierda ←", "", |ui| action_choice(ui, "cuatro_izquierda", &mut t.four_left));
        row(ui, "Cuatro dedos hacia la derecha →", "", |ui| action_choice(ui, "cuatro_derecha", &mut t.four_right));
        row(ui, "Toque con cuatro dedos", "", |ui| action_choice(ui, "cuatro_toque", &mut t.four_tap));
    });

    card(ui, "Rechazo de palma", |ui| {
        ui.label(RichText::new("Para que la mano apoyada al dibujar no mueva el puntero. (Con el lápiz cerca, el táctil se ignora siempre.)").weak());
        row(ui, "Mano con la que dibujas", "El canto de la mano se apoya en ese lado y abajo.", |ui| {
            let options = [(PalmSide::Right, "Derecha".to_owned()), (PalmSide::Left, "Izquierda".to_owned()), (PalmSide::Off, "No filtrar por el borde".to_owned())];
            choice(ui, "palma", &mut t.palm.side, &options);
        });
        row(ui, "Margen del borde", "Franja junto al borde donde un contacto nuevo se toma por la mano.", |ui| {
            slider(ui, &mut t.palm.margin, 0.0..=0.25, percent);
        });
        row(ui, "Tamaño de palma", "Un contacto así de grande (ancho + alto) es una palma. Un dedo mide 8–10; súbelo si ignora tus dedos.", |ui| {
            let mut size = f32::from(t.palm.size);
            slider(ui, &mut size, 8.0..=30.0, |v| format!("{v:.0}"));
            t.palm.size = size.round() as u8;
        });
    });
}

/// Gráfica pequeña de la curva de presión (entrada → salida).
fn pressure_plot(ui: &mut Ui, exponent: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(72.0, 48.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, ui.visuals().extreme_bg_color);
    let inner = rect.shrink(5.0);
    let points: Vec<Pos2> = (0..=24)
        .map(|i| {
            let x = i as f32 / 24.0;
            pos2(inner.left() + x * inner.width(), inner.bottom() - x.powf(exponent.clamp(0.2, 5.0)) * inner.height())
        })
        .collect();
    painter.line_segment([inner.left_bottom(), inner.right_top()], Stroke::new(1.0, ui.visuals().weak_text_color().gamma_multiply(0.5)));
    painter.add(egui::Shape::line(points, Stroke::new(2.0, accent(ui))));
}
