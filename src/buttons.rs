//! Los 4 botones físicos de la tableta.
//!
//! Llegan como un mensaje con id `0x80` en la interfaz táctil; el byte
//! siguiente es la máscara. Según el driver de Linux: `0x01` derecha,
//! `0x02` izquierda, `0x04` adelante, `0x08` atrás. Aquí se numeran por bit
//! (botón 0 = bit 0x01…) y en el menú se dice cuál es cuál físicamente.

use crate::output::{Action, DrawKey, Out};

pub struct Buttons {
    actions: [Action; 4],
    state: u8,
    /// Último cambio visto (para el detector del menú).
    pub last_mask: u8,
    /// Modo «pintar en pantalla»: los botones mandan [`Out::DrawKey`].
    drawing: bool,
    /// Botones que se pulsaron en el modo pintar (su "soltar" también es un
    /// `DrawKey`, aunque entretanto se haya salido del modo).
    as_draw: u8,
}

impl Buttons {
    pub fn new(actions: [Action; 4]) -> Self {
        Self { actions, state: 0, last_mask: 0, drawing: false, as_draw: 0 }
    }

    pub fn configure(&mut self, actions: [Action; 4]) {
        self.actions = actions;
    }

    /// Entra o sale del modo «pintar en pantalla». El botón que tenga la
    /// acción `Draw` la sigue mandando (para poder salir).
    pub fn set_drawing(&mut self, on: bool) {
        self.drawing = on;
    }

    pub fn update(&mut self, mask: u8, out: &mut Vec<Out>) {
        self.last_mask = mask;
        let changed = mask ^ self.state;
        for (i, action) in self.actions.iter().enumerate() {
            let bit = 1u8 << i;
            if changed & bit == 0 {
                continue;
            }
            let down = mask & bit != 0;
            let key = DrawKey::Tablet(i as u8);
            if down && self.drawing && *action != Action::Draw {
                self.as_draw |= bit;
                out.push(Out::DrawKey { key, down });
            } else if !down && self.as_draw & bit != 0 {
                self.as_draw &= !bit;
                out.push(Out::DrawKey { key, down });
            } else if *action != Action::Nothing {
                out.push(Out::Action { action: *action, down });
            }
        }
        self.state = mask;
    }

    pub fn release(&mut self, out: &mut Vec<Out>) {
        self.update(0, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::MouseButton;

    #[test]
    fn press_and_release() {
        let mut b = Buttons::new([Action::Mouse(MouseButton::Right), Action::Undo, Action::Nothing, Action::MissionControl]);
        let mut out = Vec::new();
        b.update(0x01, &mut out);
        b.update(0x01, &mut out); // repetido: nada nuevo
        b.update(0x00, &mut out);
        b.update(0x0C, &mut out); // botón 2 (Nada) y 3
        assert_eq!(
            out,
            vec![
                Out::Action { action: Action::Mouse(MouseButton::Right), down: true },
                Out::Action { action: Action::Mouse(MouseButton::Right), down: false },
                Out::Action { action: Action::MissionControl, down: true },
            ]
        );
    }

    #[test]
    fn drawing_mode_sends_draw_keys() {
        let mut b = Buttons::new([Action::Draw, Action::Undo, Action::Nothing, Action::MissionControl]);
        let mut out = Vec::new();
        b.update(0x01, &mut out); // entrar
        b.set_drawing(true);
        b.update(0x00, &mut out); // se suelta el botón 1 ya dentro: sigue siendo Draw
        b.update(0x04, &mut out); // botón 3 (Nada fuera del modo)
        b.update(0x06, &mut out); // + botón 2
        b.set_drawing(false);
        b.update(0x00, &mut out); // se sueltan ya fuera: siguen siendo DrawKey
        assert_eq!(
            out,
            vec![
                Out::Action { action: Action::Draw, down: true },
                Out::Action { action: Action::Draw, down: false },
                Out::DrawKey { key: DrawKey::Tablet(2), down: true },
                Out::DrawKey { key: DrawKey::Tablet(1), down: true },
                Out::DrawKey { key: DrawKey::Tablet(1), down: false },
                Out::DrawKey { key: DrawKey::Tablet(2), down: false },
            ]
        );
    }
}
