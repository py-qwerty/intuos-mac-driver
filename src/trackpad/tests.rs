//! Tests del trackpad con gestos sintéticos y con capturas reales.

use super::*;
use crate::config::TouchConfig;

/// Simulador: manda paquetes cada 8 ms (como la tableta) y guarda lo que sale.
struct Sim {
    tp: Trackpad,
    t: f64,
    out: Vec<Out>,
}

impl Sim {
    fn new() -> Self {
        let cfg = TouchConfig { palm: PalmFilter { side: PalmSide::Off, ..Default::default() }, ..Default::default() };
        Self::with(cfg)
    }
    fn with(cfg: TouchConfig) -> Self {
        Sim { tp: Trackpad::new(&cfg), t: 10.0, out: Vec::new() }
    }
    /// Un paquete con estos dedos (slot, x, y) en coordenadas 0..1.
    fn frame(&mut self, pts: &[(u8, f32, f32)]) {
        self.frame_ignore(pts, false);
    }
    fn frame_ignore(&mut self, pts: &[(u8, f32, f32)], ignore: bool) {
        let c: Contacts = pts.iter().map(|&(k, x, y)| (k, Contact { x, y, w: 4, h: 4 })).collect();
        self.tp.frame(&c, self.t, ignore, &mut self.out);
        self.t += 0.008;
    }
    fn wait(&mut self, secs: f64) {
        let end = self.t + secs;
        while self.t < end {
            self.tp.tick(self.t, &mut self.out);
            self.t += 0.008;
        }
    }
    fn take(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }
}

fn moves(out: &[Out]) -> (f64, f64) {
    out.iter().fold((0.0, 0.0), |(x, y), o| match o {
        Out::MoveRel { dx, dy, .. } => (x + dx, y + dy),
        _ => (x, y),
    })
}

fn buttons(out: &[Out]) -> Vec<(MouseButton, bool, u8)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Button { button, down, clicks } => Some((*button, *down, *clicks)),
            _ => None,
        })
        .collect()
}

#[test]
fn one_finger_moves_pointer_with_acceleration() {
    let mut s = Sim::new();
    for i in 0..=20 {
        s.frame(&[(0, 0.3 + i as f32 * 0.002, 0.5)]); // lento
    }
    s.frame(&[]);
    let slow = moves(&s.take()).0;
    for i in 0..=20 {
        s.frame(&[(0, 0.3 + i as f32 * 0.002 * 5.0, 0.5)]); // 5 veces más rápido
    }
    s.frame(&[]);
    let out = s.take();
    let fast = moves(&out).0;
    assert!(slow > 0.0 && fast > 5.5 * slow, "slow={slow} fast={fast}");
    assert!(buttons(&out).is_empty());
}

#[test]
fn tap_double_tap_and_tap_drag() {
    let mut s = Sim::new();
    s.frame(&[(0, 0.5, 0.5)]);
    s.frame(&[(0, 0.5, 0.5)]);
    s.frame(&[]);
    assert_eq!(buttons(&s.take()), [(MouseButton::Left, true, 1), (MouseButton::Left, false, 1)]);
    s.wait(0.1);
    s.frame(&[(1, 0.5, 0.5)]);
    s.frame(&[]);
    assert_eq!(buttons(&s.take()), [(MouseButton::Left, true, 2), (MouseButton::Left, false, 2)]);
    // Tras esperar, toque y enseguida apoyar y mover = arrastrar.
    s.wait(1.0);
    s.frame(&[(0, 0.5, 0.5)]);
    s.frame(&[]);
    s.take();
    s.wait(0.1);
    for i in 0..10 {
        s.frame(&[(0, 0.5 + i as f32 * 0.01, 0.5)]);
    }
    s.frame(&[]);
    let out = s.take();
    assert_eq!(buttons(&out), [(MouseButton::Left, true, 1), (MouseButton::Left, false, 1)]);
    assert!(out.iter().any(|o| matches!(o, Out::MoveRel { buttons: 1, .. })));
}

#[test]
fn slow_press_is_not_a_tap() {
    let mut s = Sim::new();
    for _ in 0..60 {
        s.frame(&[(0, 0.5, 0.5)]);
    }
    s.frame(&[]);
    assert!(buttons(&s.take()).is_empty());
}

#[test]
fn two_finger_tap_is_right_click() {
    let mut s = Sim::new();
    s.frame(&[(0, 0.4, 0.5)]);
    s.frame(&[(0, 0.4, 0.5), (1, 0.5, 0.5)]); // el segundo dedo llega un poco después
    s.frame(&[(0, 0.4, 0.5), (1, 0.5, 0.5)]);
    s.frame(&[(1, 0.5, 0.5)]); // y uno se levanta antes
    s.frame(&[]);
    let out = s.take();
    assert_eq!(buttons(&out), [(MouseButton::Right, true, 1), (MouseButton::Right, false, 1)]);
    assert_eq!(moves(&out), (0.0, 0.0));
}

fn scrolls(out: &[Out]) -> Vec<(Option<Phase>, Momentum, f64)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Scroll { dy, phase, momentum, .. } => Some((*phase, *momentum, *dy)),
            _ => None,
        })
        .collect()
}

#[test]
fn two_finger_scroll_with_phases_and_momentum() {
    let mut s = Sim::new();
    for i in 0..25 {
        let y = 0.3 + i as f32 * 0.012; // dedos hacia abajo, rápido
        s.frame(&[(0, 0.4, y), (1, 0.5, y)]);
    }
    s.frame(&[]);
    let out = s.take();
    let sc = scrolls(&out);
    assert_eq!(sc[0].0, Some(Phase::Began));
    assert!(sc[1..sc.len() - 1].iter().all(|x| x.0 == Some(Phase::Changed) && x.2 > 0.0), "scroll natural: dedos abajo = dy > 0");
    assert_eq!(sc.last().unwrap().0, Some(Phase::Ended));
    assert_eq!(moves(&out), (0.0, 0.0));
    assert!(buttons(&out).is_empty());
    // Inercia: empieza, va frenando y termina.
    s.wait(4.0);
    let m = scrolls(&s.take());
    assert_eq!(m[0].1, Momentum::Began);
    assert_eq!(m.last().unwrap().1, Momentum::Ended);
    assert!(m[1].2 > m[m.len() - 2].2, "frena");
    assert!(m.iter().all(|x| x.0.is_none()));
}

#[test]
fn scroll_stopped_before_lifting_has_no_momentum_and_lift_does_not_move_pointer() {
    let mut s = Sim::new();
    for i in 0..20 {
        let y = 0.3 + i as f32 * 0.01;
        s.frame(&[(0, 0.4, y), (1, 0.5, y)]);
    }
    for _ in 0..20 {
        s.frame(&[(0, 0.4, 0.49), (1, 0.5, 0.49)]); // quietos
    }
    // Se levanta un dedo y el otro sigue moviéndose un poco: no debe mover el puntero.
    for i in 0..15 {
        s.frame(&[(1, 0.5 + i as f32 * 0.01, 0.49)]);
    }
    s.frame(&[]);
    s.wait(1.0);
    let out = s.take();
    assert_eq!(moves(&out), (0.0, 0.0));
    assert!(!out.iter().any(|o| matches!(o, Out::Scroll { momentum: Momentum::Began, .. })));
    assert_eq!(out.iter().filter(|o| matches!(o, Out::Scroll { phase: Some(Phase::Ended), .. })).count(), 1);
}

#[test]
fn lost_finger_for_an_instant_does_not_end_scroll() {
    let mut s = Sim::new();
    for i in 0..30 {
        let y = 0.3 + i as f32 * 0.008;
        if i == 15 || i == 16 {
            s.frame(&[(0, 0.4, y)]); // la tableta pierde un dedo 16 ms
        } else {
            s.frame(&[(0, 0.4, y), (1, 0.5, y)]);
        }
    }
    let out = s.take();
    assert!(!out.iter().any(|o| matches!(o, Out::Scroll { phase: Some(Phase::Ended), .. })));
    assert_eq!(moves(&out), (0.0, 0.0));
}

#[test]
fn pinch_and_rotate() {
    let mut s = Sim::new();
    for i in 0..20 {
        let r = 0.08 + i as f32 * 0.006; // separar
        s.frame(&[(0, 0.5 - r, 0.5), (1, 0.5 + r, 0.5)]);
    }
    s.frame(&[]);
    let out = s.take();
    let total: f64 = out
        .iter()
        .map(|o| match o {
            Out::Magnify { delta, .. } => (1.0 + delta).ln(),
            _ => 0.0,
        })
        .sum();
    assert!(total > 0.4, "zoom acumulado {total}");
    assert!(matches!(out[0], Out::Magnify { phase: Phase::Began, .. }));
    assert!(out.iter().any(|o| matches!(o, Out::Magnify { phase: Phase::Ended, .. })));
    assert!(!out.iter().any(|o| matches!(o, Out::Scroll { .. })));

    // Girar en sentido horario (en la tableta, con la Y hacia abajo) = grados negativos.
    for i in 0..20 {
        let a = i as f32 * 0.04;
        let (dx, dy) = (0.12 * a.cos(), 0.12 * a.sin() * TOUCH_ASPECT);
        s.frame(&[(0, 0.5 - dx, 0.5 - dy), (1, 0.5 + dx, 0.5 + dy)]);
    }
    s.frame(&[]);
    let deg: f64 = s
        .take()
        .iter()
        .map(|o| match o {
            Out::Rotate { degrees, .. } => *degrees,
            _ => 0.0,
        })
        .sum();
    assert!(deg < -20.0, "grados {deg}");
}

#[test]
fn three_finger_swipe_left_goes_to_right_space() {
    let mut s = Sim::new();
    for i in 0..25 {
        let x = 0.6 - i as f32 * 0.015;
        s.frame(&[(0, x, 0.4), (1, x + 0.08, 0.45), (2, x + 0.16, 0.4)]);
    }
    s.frame(&[]);
    let d: Vec<(f64, Phase)> = s
        .take()
        .iter()
        .filter_map(|o| match o {
            Out::DockSwipe { horizontal: true, progress, phase, .. } => Some((*progress, *phase)),
            _ => None,
        })
        .collect();
    assert_eq!(d[0].1, Phase::Began);
    let last = d.last().unwrap();
    assert_eq!(last.1, Phase::Ended);
    assert!(last.0 < -0.7, "progreso {}", last.0);
}

#[test]
fn four_finger_swipe_up_fires_once() {
    let mut s = Sim::new();
    for i in 0..30 {
        let y = 0.7 - i as f32 * 0.012;
        s.frame(&[(0, 0.3, y), (1, 0.4, y - 0.05), (2, 0.5, y - 0.05), (3, 0.6, y)]);
    }
    s.frame(&[]);
    let out = s.take();
    assert_eq!(out, [Out::Action { action: Action::MissionControl, down: true }, Out::Action { action: Action::MissionControl, down: false }]);
}

#[test]
fn pen_priority_ignores_touch_until_lift() {
    let mut s = Sim::new();
    for i in 0..10 {
        s.frame_ignore(&[(0, 0.3 + i as f32 * 0.01, 0.5)], true);
    }
    // El lápiz se va, pero el dedo sigue apoyado: sigue ignorado hasta levantarlo.
    for i in 10..20 {
        s.frame(&[(0, 0.3 + i as f32 * 0.01, 0.5)]);
    }
    s.frame(&[]);
    assert!(s.take().is_empty());
    for i in 0..10 {
        s.frame(&[(0, 0.3 + i as f32 * 0.01, 0.5)]);
    }
    assert!(moves(&s.take()).0 > 0.0);
}

#[test]
fn resting_thumb_does_not_turn_scroll_into_three_fingers() {
    let mut s = Sim::new();
    for _ in 0..100 {
        s.frame(&[(5, 0.8, 0.9)]); // pulgar quieto casi 1 s
    }
    s.take();
    for i in 0..20 {
        let y = 0.3 + i as f32 * 0.01;
        s.frame(&[(5, 0.8, 0.9), (0, 0.4, y), (1, 0.5, y)]);
    }
    let out = s.take();
    assert!(out.iter().any(|o| matches!(o, Out::Scroll { phase: Some(Phase::Changed), .. })), "{out:?}");
    assert!(!out.iter().any(|o| matches!(o, Out::DockSwipe { .. })));
}

/// Reproduce las capturas reales: no debe romperse y el resumen tiene que ser
/// coherente (son capturas con zooms de dos dedos y la mano apoyada).
#[test]
fn real_captures_replay() {
    use crate::protocol::{parse_touch, read_capture};
    for name in ["1797680476.log", "1797686529.log", "1797688002.log"] {
        let path = format!("{}/captures/{name}", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(&path).unwrap();
        let mut tp = Trackpad::new(&TouchConfig::default());
        let mut contacts = Contacts::new();
        let mut out = Vec::new();
        let mut t0 = None;
        for (ms, iface, data) in read_capture(&text) {
            let t = (ms - *t0.get_or_insert(ms)) as f64 / 1000.0;
            if iface == 1 {
                parse_touch(&data, &mut contacts);
                tp.frame(&contacts, t, false, &mut out);
            }
            tp.tick(t, &mut out);
        }
        let count = |f: fn(&Out) -> bool| out.iter().filter(|o| f(o)).count();
        let zoom: f64 = out.iter().map(|o| if let Out::Magnify { delta, .. } = o { (1.0 + delta).ln().abs() } else { 0.0 }).sum();
        println!(
            "{name}: magnify={} (|ln| total {zoom:.2}) scroll={} move={} botones={} dock={} acciones={}",
            count(|o| matches!(o, Out::Magnify { .. })),
            count(|o| matches!(o, Out::Scroll { .. })),
            count(|o| matches!(o, Out::MoveRel { .. })),
            count(|o| matches!(o, Out::Button { .. })),
            count(|o| matches!(o, Out::DockSwipe { .. })),
            count(|o| matches!(o, Out::Action { .. })),
        );
        // Cada pulsación tiene su liberación.
        let downs = count(|o| matches!(o, Out::Button { down: true, .. }));
        let ups = count(|o| matches!(o, Out::Button { down: false, .. }));
        assert_eq!(downs, ups, "{name}");
        // Cada gesto que empieza termina.
        let began = count(|o| matches!(o, Out::Magnify { phase: Phase::Began, .. } | Out::Scroll { phase: Some(Phase::Began), .. }));
        let ended = count(|o| matches!(o, Out::Magnify { phase: Phase::Ended | Phase::Cancelled, .. } | Out::Scroll { phase: Some(Phase::Ended | Phase::Cancelled), .. }));
        assert_eq!(began, ended, "{name}");
    }
}
