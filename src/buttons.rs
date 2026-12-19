//! Los 4 botones físicos de la tableta.
//!
//! Llegan como un mensaje con id `0x80` en la interfaz táctil; el byte
//! siguiente es la máscara. Según el driver de Linux: `0x01` derecha,
//! `0x02` izquierda, `0x04` adelante, `0x08` atrás. Aquí se numeran por bit
//! (botón 0 = bit 0x01…) y en el menú se dice cuál es cuál físicamente.

use crate::output::{Action, Out};

pub struct Buttons {
    actions: [Action; 4],
    state: u8,
    /// Último cambio visto (para el detector del menú).
    pub last_mask: u8,
}

impl Buttons {
    pub fn new(actions: [Action; 4]) -> Self {
        Self { actions, state: 0, last_mask: 0 }
    }

    pub fn configure(&mut self, actions: [Action; 4]) {
        self.actions = actions;
    }

    pub fn update(&mut self, mask: u8, out: &mut Vec<Out>) {
        self.last_mask = mask;
        let changed = mask ^ self.state;
        for (i, action) in self.actions.iter().enumerate() {
            let bit = 1u8 << i;
            if changed & bit != 0 && *action != Action::Nothing {
                out.push(Out::Action { action: *action, down: mask & bit != 0 });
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
}
