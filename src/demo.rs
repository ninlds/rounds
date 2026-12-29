use crate::blocker::BlockError;
use crate::core::{Act, Need};
use crate::hub::Hub;
use crate::sites::Site;
use crate::ui::Screen;
use std::sync::Arc;

pub fn arrange(hub: &Arc<Hub>) {
    let scene = std::env::var("ROUNDS_SCENE").unwrap_or_default();
    let scene = scene.as_str();
    let mut screen = Screen::Main;
    {
        let mut c = hub.core();
        c.leftover = false;
        c.needs_password = true;
        let running = [
            "work", "last-minute", "last-round", "extra", "strict", "stopping", "short", "break", "over", "resting",
            "resting-over", "done", "done-blocked", "sites-locked", "sites-error", "settings-run", "notice", "notice-last",
        ];
        if running.contains(&scene) {
            c.start_timer();
        }
        let failed = || Some(BlockError::Failed("Couldn’t change /etc/hosts: read-only file system".into()).to_string());
        match scene {
            // Nothing to block, so Start needs no password.
            "free" => c.config.sites.clear(),
            "off" => c.config.sites.iter_mut().for_each(|s| s.on = false),
            "work" | "sites-locked" | "sites-error" | "settings-run" => drop(c.tick(420.0)),
            "last-minute" => drop(c.tick(1445.0)),
            "last-round" => {
                for _ in 0..3 {
                    c.tick(1500.0);
                    c.act(Act::NextRound);
                }
                c.tick(600.0);
            }
            "extra" => {
                c.tick(1500.0);
                c.act(Act::More);
                c.tick(100.0);
            }
            "strict" | "stopping" => {
                c.config.strict = true;
                c.tick(420.0);
                if scene == "stopping" {
                    c.act(Act::Stop);
                }
            }
            "short" => {
                c.tick(1500.0);
                c.act(Act::NextRound);
                c.tick(300.0);
                c.act(Act::FinishEarly);
                c.act(Act::NextRound);
                c.tick(60.0);
            }
            "break" | "over" | "resting" | "resting-over" => {
                c.config.auto_start = false;
                c.tick(1500.0);
                c.tick(if scene.ends_with("over") { 300.0 } else { 64.0 });
                if scene.starts_with("resting") {
                    c.act(Act::Open);
                }
            }
            "notice" => {
                c.tick(1458.0);
                c.open = false;
            }
            "notice-last" => {
                for _ in 0..3 {
                    c.tick(1500.0);
                    c.act(Act::NextRound);
                }
                c.tick(1458.0);
                c.open = false;
            }
            "done" | "done-blocked" => {
                for _ in 0..8 {
                    c.tick(3000.0);
                }
                c.leftover = scene == "done-blocked";
            }
            "password" => c.need = Some(Need::Start),
            "password-helper" => c.need = Some(Need::InstallHelper),
            "password-wrong" => {
                c.need = Some(Need::Start);
                c.error = Some(BlockError::WrongPassword.to_string());
            }
            "leftover" => c.leftover = true,
            "leftover-error" => {
                c.leftover = true;
                c.error = failed();
            }
            "custom" => c.config.shape = crate::timer::Shape::new(2, crate::timer::Length::Minutes(37), 12),
            "tapering" => drop(c.act(Act::UsePreset(3))),
            "presets-own" | "presets-many" => {
                let many = if scene == "presets-many" { 14 } else { 1 };
                for i in 0..many {
                    c.config.shape.set_length(30 + i);
                    c.config.add_preset(&if i == 0 { "Mornings".into() } else { format!("Setup {i}") }).unwrap();
                }
                c.config.shape.set_length(70);
            }
            _ => {}
        }
        match scene {
            "sites" | "sites-locked" | "sites-error" | "sites-many" | "sites-none" => screen = Screen::Sites,
            "presets" | "presets-own" | "presets-many" => screen = Screen::Presets,
            "settings" | "settings-run" => screen = Screen::Settings,
            _ => {}
        }
        match scene {
            "sites" => c.config.sites[2].on = false,
            "sites-error" => c.error = failed(),
            "sites-many" => c.config.sites.extend((1..=20).map(|i| Site { domain: format!("site-{i}.example.com"), on: true })),
            "sites-none" => c.config.sites.clear(),
            _ => {}
        }
    }
    hub.show_demo(screen);
}
