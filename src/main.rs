#![forbid(unsafe_code)]
// No console window next to the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod blocker;
mod chime;
mod config;
mod core;
mod dial;
mod displays;
mod history;
mod hub;
mod icons;
mod overlays;
mod parts;
mod sites;
mod theme;
mod timer;
mod tray;
mod ui;

use crate::core::{Act, Core};
use blocker::Blocker;
use config::Config;
use history::History;
use hub::{Hub, Windows};
use rune::{
    Align, App, AppSpec, CloseResponse, KeyPolicy, OverlayInput, OverlayOptions, OverlayPlacement, OverlaySpec,
    QuitReason, QuitResponse, ScreenEdge, WindowOptions,
};
use std::sync::{Arc, OnceLock};
use ui::Ui;

/// An empty folder for a test, next to the test program instead of piling up in the system's.
#[cfg(test)]
fn test_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::current_exe().unwrap().with_file_name("test-files").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const APP_ID: &str = "dev.rounds.Rounds";
/// For the app hooks, which are plain functions.
static HUB: OnceLock<Arc<Hub>> = OnceLock::new();
/// Displays dimmed besides the one with the break on it.
const VEILS: [&str; 4] = ["rounds-veil-1", "rounds-veil-2", "rounds-veil-3", "rounds-veil-4"];

const HELP: &str = "\
Rounds: a round timer that blocks distracting sites while you work.

  rounds           start, or show and hide the window if it is already running
  rounds --tray    start hidden in the tray
  rounds --help    show this
  rounds --version show the version

To try it without touching the system's hosts file, set these variables:
  ROUNDS_HOSTS_FILE=/tmp/hosts  edit this file instead, without a password
  ROUNDS_SPEED=60               make a minute pass in a second
Neither is written to your history unless you also set
  ROUNDS_HISTORY_FILE=/tmp/history.jsonl
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("rounds {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    #[cfg(windows)]
    if let [flag, port, token] = &args[..]
        && flag == "--hosts-helper"
    {
        blocker::run_helper(port, token);
        return;
    }
    let headless = rune::is_headless();
    let hidden = args.iter().any(|a| a == "--tray");
    rune::set_app_id(APP_ID);
    // A second launch reaches the first one's `on_reopen` and ends here.
    if !headless && !rune::single_instance(APP_ID) {
        return;
    }

    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let speed = env("ROUNDS_SPEED").and_then(|v| v.to_str()?.parse::<f64>().ok()).filter(|s| *s > 0.0).unwrap_or(1.0);
    let config = if headless { Config::default() } else { Config::load(Config::default_path()) };
    let trying = env("ROUNDS_HOSTS_FILE").is_some() || speed != 1.0;
    let history = match env("ROUNDS_HISTORY_FILE") {
        Some(path) => Some(path.into()),
        None if trying => None,
        None => History::default_path(),
    };
    let mut core = Core::new(config);
    if let (Some(path), false) = (history, headless) {
        core.history = History::open(path);
    }
    let blocker = Blocker::new(env("ROUNDS_HOSTS_FILE").map(Into::into));
    let hub = Hub::new(core, blocker, speed);

    let _ = HUB.set(hub.clone());

    let spec = AppSpec {
        min_size: Some(ui::WINDOW),
        fonts: theme::FONTS,
        on_key: Some(ui::on_key),
        ..AppSpec::new("Rounds", ui::WINDOW, || Ui::new(HUB.get().unwrap().clone()), ui::window)
    };
    // One size for every screen. Tiling window managers float a window like that.
    let size = WindowOptions::default().resizable(false).min_size(ui::WINDOW).max_size(ui::WINDOW);
    let mut app = App::new(spec)
        .window_options(size)
        .centered()
        .float_on_open()
        .keep_running()
        .on_focus(|s: &mut Ui, focused, _| {
            if focused {
                s.hub.read_preference();
            }
        })
        .on_displays(|_, all| {
            displays::changed(all);
            if let Some(hub) = HUB.get() {
                hub.displays_changed();
            }
        })
        .on_visibility(|s: &mut Ui, seen, _| {
            s.hub.core().covered = !seen;
            s.hub.refresh();
        })
        .on_close_request(|s: &mut Ui, _| {
            // Hidden rather than closed, the same as from the tray.
            s.hub.act(Act::Close);
            CloseResponse::Defer
        })
        .on_reopen(|s: &mut Ui, _, _| {
            // On macOS this is the Dock icon, which never hides a window.
            s.hub.act(if cfg!(target_os = "macos") { Act::Open } else { Act::Toggle });
            true
        })
        .on_quit_request_with_reason(|s: &mut Ui, reason, _| {
            // Logging out always goes through; the sites open as the process ends.
            if reason == QuitReason::SessionEnd || !s.hub.core().timer.running() {
                return QuitResponse::Quit;
            }
            s.hub.act(Act::Quit);
            QuitResponse::Defer
        });
    if hidden {
        app = app.windowless();
    }

    // The keyboard stays with whatever is being typed in: a sentence isn't cut short.
    let base = OverlayOptions {
        input: OverlayInput::Regions,
        xwayland_input: true,
        keys: KeyPolicy::None,
        ..OverlayOptions::default()
    };
    let notice = app.overlay(
        OverlaySpec::new("rounds-notice", overlays::NOTICE, overlays::notice)
            .edge(ScreenEdge::Top)
            // The menu bar, which macOS counts as part of the display.
            .margin(if cfg!(target_os = "macos") { 30.0 } else { 0.0 })
            .align(Align::End)
            .options(base.clone())
            .animate_reveal(),
        Ui::new(hub.clone()),
    );
    let full = OverlayOptions { placement: Some(OverlayPlacement::FullScreen), input: OverlayInput::All, ..base };
    let on_break = app.overlay(
        OverlaySpec::new("rounds-break", (1280.0, 800.0), overlays::break_screen).options(full.clone()).animate_reveal(),
        Ui::new(hub.clone()),
    );
    let veils = VEILS
        .into_iter()
        .map(|name| {
            let spec = OverlaySpec::new(name, (1280.0, 800.0), overlays::veil);
            app.overlay(spec.options(full.clone()).animate_reveal(), Ui::new(hub.clone()))
        })
        .collect();
    hub.attach(Windows { window: app.handle(), on_break, veils, notice }, !hidden);

    if !headless {
        hub.read_preference();
        tray::install(&hub, APP_ID);
        hub.run_threads();
    }
    #[cfg(debug_assertions)]
    if headless {
        demo::arrange(&hub);
    }
    app.run();
    hub.open_sites();
    hub.core().close();
}

/// Fixed states for `--snap`, chosen with `ROUNDS_SCENE`.
#[cfg(debug_assertions)]
mod demo;
