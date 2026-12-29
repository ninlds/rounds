//! The ring in the system tray: how far the round is, without opening anything.

use crate::core::{Act, Core};
use crate::hub::Hub;
use crate::timer::Phase;
use rune::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
use std::sync::Arc;

const SIZE: usize = 44;
const STEPS: u32 = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayLook {
    phase: Phase,
    step: u32,
    status: String,
    /// Its actions, as `(id, label)`, named as in the window.
    actions: Vec<(&'static str, String)>,
}

impl TrayLook {
    pub fn of(core: &Core) -> Self {
        let t = &core.timer;
        let left = match (t.left() / 60.0).ceil() as u32 {
            0 | 1 => "1 min left".to_owned(),
            m => format!("{m} min left"),
        };
        let status = match t.phase {
            Phase::Idle => "Ready".into(),
            Phase::Work if t.ending => format!("{left}, then the session stops"),
            Phase::Work => format!("Round {} of {}, {left}", t.number(), t.needed()),
            Phase::Break if t.break_over() => "Break over".into(),
            Phase::Break => format!("Break, {left}"),
            Phase::Done => "Session done".into(),
        };
        Self {
            phase: t.phase,
            step: (t.progress() * f64::from(STEPS)) as u32,
            status,
            actions: Self::actions(core),
        }
    }

    pub fn show(&self, tray: &Tray, before: Option<&Self>) {
        if before.is_none_or(|b| (b.phase, b.step) != (self.phase, self.step)) {
            let _ = tray.set_icon(self.icon());
        }
        if before.is_none_or(|b| b.status != self.status) {
            tray.set_tooltip(format!("Rounds\n{}", self.status));
        }
        if before.is_none_or(|b| (&b.status, &b.actions) != (&self.status, &self.actions)) {
            tray.set_menu(self.menu());
        }
    }

    fn actions(core: &Core) -> Vec<(&'static str, String)> {
        let t = &core.timer;
        let mut all = vec![("open", "Open".to_owned())];
        match t.phase {
            Phase::Idle | Phase::Done => all.push(("start", "Start".into())),
            Phase::Work if t.ending => all.push(("keep", "Keep going".into())),
            Phase::Work => {
                if t.last_minute() {
                    all.push(("more", "5 more minutes".into()));
                } else if !core.config.strict {
                    all.push(("finish", "Finish".into()));
                }
                all.push(("stop", "Stop".into()));
            }
            Phase::Break => {
                if t.break_over() {
                    all.push(("next", format!("Start round {}", t.number())));
                } else {
                    all.push(("more", "5 more minutes".into()));
                    all.push(("next", "Skip break".into()));
                }
                all.push(("stop", "Stop session".into()));
            }
        }
        all
    }

    fn menu(&self) -> Vec<TrayItem> {
        let mut menu = vec![
            TrayItem::Action { id: "status".into(), label: self.status.clone(), enabled: false },
            TrayItem::Separator,
        ];
        menu.extend(self.actions.iter().map(|(id, label)| TrayItem::action(*id, label.clone())));
        menu.push(TrayItem::Separator);
        menu.push(TrayItem::action("quit", "Quit"));
        menu
    }

    fn icon(&self) -> TrayIcon {
        TrayIcon::rgba(SIZE as u32, SIZE as u32, self.pixels())
    }

    /// An anti-aliased ring of the time left, warm for a round and grey for a break. It starts
    /// full and empties clockwise from the top.
    fn pixels(&self) -> Vec<u8> {
        const INK: [f32; 3] = [250.0, 250.0, 250.0];
        let (accent, gone) = match self.phase {
            Phase::Work => ([242.0, 161.0, 84.0], self.step as f32 / STEPS as f32),
            Phase::Break => ([214.0, 220.0, 217.0], self.step as f32 / STEPS as f32),
            _ => (INK, 0.0),
        };
        let centre = SIZE as f32 / 2.0;
        let (radius, half) = (15.5_f32, 3.2_f32);
        let start = gone * std::f32::consts::TAU;
        let cap = |angle: f32, x: f32, y: f32| {
            let (cx, cy) = (radius * angle.sin(), -radius * angle.cos());
            half - (x - cx).hypot(y - cy)
        };
        let mut px = Vec::with_capacity(SIZE * SIZE * 4);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let (dx, dy) = (x as f32 + 0.5 - centre, y as f32 + 0.5 - centre);
                let ring = half - (dx.hypot(dy) - radius).abs();
                let angle = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
                let track = (ring + 0.5).clamp(0.0, 1.0);
                let mut arc = if angle >= start && gone < 1.0 { ring } else { f32::MIN };
                if gone < 1.0 {
                    arc = arc.max(cap(0.0, dx, dy)).max(cap(start, dx, dy));
                }
                let arc = (arc + 0.5).clamp(0.0, 1.0);
                let alpha = arc + track * 0.32 * (1.0 - arc);
                for (a, ink) in accent.iter().zip(INK) {
                    px.push(((a * arc + ink * track * 0.32 * (1.0 - arc)) / alpha.max(1e-4)) as u8);
                }
                px.push((alpha * 255.0) as u8);
            }
        }
        px
    }
}

pub fn install(hub: &Arc<Hub>, id: &str) {
    let look = TrayLook::of(&hub.core());
    let spec = TraySpec::new(id, "Rounds", look.icon()).tooltip("Rounds").menu(look.menu());
    let on = hub.clone();
    let tray = Tray::new(spec, move |event| match event {
        TrayEvent::Activate { token } => on.toggle(token),
        TrayEvent::Menu(id) => on.act(match id.as_str() {
            "open" => Act::Open,
            "start" => Act::Start,
            "finish" => Act::FinishEarly,
            "keep" => Act::KeepGoing,
            "stop" => Act::Stop,
            "next" => Act::NextRound,
            "more" => Act::More,
            "quit" => Act::Quit,
            _ => return,
        }),
        _ => {}
    });
    match tray {
        Ok(tray) => hub.attach_tray(tray),
        Err(e) => eprintln!("rounds: no system tray ({e}); run `rounds` again to open the window"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_starts_full_and_empties_clockwise() {
        let coloured = |step, x: usize, y: usize| {
            let look = TrayLook { phase: Phase::Work, step, status: String::new(), actions: Vec::new() };
            look.pixels()[(y * SIZE + x) * 4 + 3] > 200
        };
        let (right, bottom, left) = ((37, 22), (22, 37), (6, 22));
        for (step, full) in [(0, [true, true, true]), (20, [false, true, true]), (40, [false, false, true]), (STEPS, [false; 3])] {
            assert_eq!([right, bottom, left].map(|(x, y)| coloured(step, x, y)), full, "step {step}");
        }
    }

    #[test]
    fn the_menu_follows_the_window() {
        let ids = |c: &Core| TrayLook::of(c).actions.iter().map(|a| a.0).collect::<Vec<_>>();
        let mut c = Core::new(crate::config::Config::default());
        assert_eq!(ids(&c), ["open", "start"]);
        c.start_timer();
        assert_eq!(ids(&c), ["open", "finish", "stop"]);
        c.tick(1450.0);
        assert_eq!(ids(&c), ["open", "more", "stop"]);
        c.tick(50.0);
        assert_eq!(ids(&c), ["open", "more", "next", "stop"]);
        c.config.auto_start = false;
        c.tick(300.0);
        assert_eq!(TrayLook::of(&c).actions[1].1, "Start round 2");
        c.act(Act::NextRound);
        c.config.strict = true;
        assert_eq!(ids(&c), ["open", "stop"]);
        c.act(Act::Stop);
        assert_eq!(ids(&c), ["open", "keep"]);
    }
}
