//! Carries out what [`Core`] decides: the clock, the worker that waits for sudo, the windows, the
//! tray and the sound.

use crate::blocker::{BlockError, Blocker};
use crate::core::{Act, Core, Fx, Need};
use crate::displays;
use crate::tray::TrayLook;
use crate::ui::Ui;
use chrono::{Local, Timelike};
use rune::{AppHandle, OverlayHandle, SecretString, Tray};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

/// How long the break takes to come, in seconds. Slow, so it doesn't startle.
pub const BREAK_ENTER: f32 = 1.8;
/// How long the break and the notice take to leave before their surfaces go.
pub const BREAK_EXIT: Duration = Duration::from_millis(250);
pub const NOTICE_EXIT: Duration = Duration::from_millis(150);

enum Job {
    Run { need: Need, password: Option<SecretString>, remember: bool },
    Block,
    OpenSites,
}

#[derive(Default)]
struct Shown {
    window: bool,
    on_break: bool,
    notice: bool,
    /// How often the break and the notice have appeared, so a late hide doesn't take a new one away.
    turns: [u64; 2],
    tray: Option<Tray>,
    look: Option<TrayLook>,
    /// Wayland's leave to take the keyboard, from the click that asks for the window.
    token: Option<String>,
}

pub struct Windows {
    pub window: AppHandle<Ui>,
    pub on_break: OverlayHandle<Ui>,
    /// Dims the other displays.
    pub veils: Vec<OverlayHandle<Ui>>,
    pub notice: OverlayHandle<Ui>,
}

pub struct Hub {
    core: Mutex<Core>,
    shown: Mutex<Shown>,
    blocker: Blocker,
    jobs: OnceLock<Sender<Job>>,
    windows: OnceLock<Windows>,
    clock: Condvar,
    speed: f64,
}

impl Hub {
    pub fn new(mut core: Core, blocker: Blocker, speed: f64) -> Arc<Self> {
        core.needs_password = blocker.needs_password();
        core.helper = blocker.helper_installed();
        core.leftover = blocker.is_blocking();
        Arc::new(Self {
            core: Mutex::new(core),
            shown: Mutex::default(),
            blocker,
            jobs: OnceLock::new(),
            windows: OnceLock::new(),
            clock: Condvar::new(),
            speed,
        })
    }

    pub fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `open` says whether the window opens by itself as the app starts.
    pub fn attach(&self, windows: Windows, open: bool) {
        let _ = self.windows.set(windows);
        self.core().open = open;
        self.shown.lock().unwrap().window = open;
    }

    pub fn attach_tray(&self, tray: Tray) {
        self.shown.lock().unwrap().tray = Some(tray);
    }

    pub fn run_threads(self: &Arc<Self>) {
        let (tx, jobs) = channel();
        let _ = self.jobs.set(tx);
        let hub = self.clone();
        std::thread::spawn(move || {
            for job in jobs {
                hub.work(job);
            }
        });
        let hub = self.clone();
        std::thread::spawn(move || hub.run_clock());
        if self.core().leftover && self.blocker.is_silent() {
            self.act(Act::ClearLeftover);
        }
    }

    pub fn act(self: &Arc<Self>, act: Act) {
        let fx = self.core().act(act);
        self.carry_out(fx);
    }

    /// The tray icon was clicked.
    pub fn toggle(self: &Arc<Self>, token: Option<String>) {
        self.shown.lock().unwrap().token = token;
        self.act(Act::Toggle);
    }

    pub fn give_password(self: &Arc<Self>, password: SecretString) {
        let (need, remember) = {
            let mut core = self.core();
            (core.password_given(), core.remember)
        };
        if let Some(need) = need {
            self.send(Job::Run { need, password: Some(password), remember });
        }
        self.refresh();
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = self.jobs.get() {
            let _ = jobs.send(job);
        }
    }

    pub fn carry_out(self: &Arc<Self>, fx: Vec<Fx>) {
        for f in fx {
            match f {
                Fx::Chime(c) => c.play(),
                Fx::Save => self.core().config.save(),
                Fx::Block => self.send(Job::Block),
                Fx::OpenSites => self.send(Job::OpenSites),
                Fx::Run(need) => self.send(Job::Run { need, password: None, remember: false }),
                Fx::Quit => {
                    if let Some(win) = self.windows.get() {
                        win.window.quit();
                    }
                }
            }
        }
        self.clock.notify_all();
        self.refresh();
    }

    fn work(self: &Arc<Self>, job: Job) {
        match job {
            Job::Run { need, password, remember } => {
                let hosts = self.core().hosts();
                let go = |pw: Option<&str>| match need {
                    // Asked for by a session that has ended since.
                    Need::Block if !self.core().timer.running() => Ok(()),
                    Need::Start | Need::Block => self.blocker.block(&hosts, pw),
                    Need::ClearLeftover => self.blocker.clear_leftover(pw),
                    Need::RemoveHelper => self.blocker.remove_helper(pw),
                    Need::InstallHelper => Ok(()),
                };
                let run = |pw: Option<&str>| match pw {
                    Some(secret) if remember || need == Need::InstallHelper => {
                        self.blocker.install_helper(secret)?;
                        match go(None) {
                            Err(BlockError::NeedsPassword) => go(pw),
                            result => result,
                        }
                    }
                    pw => go(pw),
                };
                let result = match &password {
                    Some(secret) => secret.expose_secret(|s| run(Some(s))),
                    None => run(None),
                };
                self.settle(need, result);
            }
            Job::Block => self.change_blocked(),
            Job::OpenSites => self.end_blocking(),
        }
        self.clock.notify_all();
        self.refresh();
    }

    fn settle(&self, need: Need, result: Result<(), BlockError>) {
        let late = {
            let mut core = self.core();
            core.finished(need, result);
            core.config.save();
            core.helper = self.blocker.helper_installed();
            core.needs_password = self.blocker.needs_password();
            need == Need::Block && !core.timer.running()
        };
        if late {
            self.end_blocking();
        }
    }

    /// A site was added or switched on during a session.
    fn change_blocked(&self) {
        let hosts = {
            let core = self.core();
            if !core.timer.running() {
                return;
            }
            core.hosts()
        };
        let result = match self.blocker.update(&hosts) {
            Ok(true) => Ok(()),
            Ok(false) => {
                let mut core = self.core();
                if !core.timer.running() {
                    return;
                }
                if core.needs_password {
                    core.need = Some(Need::Block);
                    core.remember = false;
                    core.error = None;
                    return;
                }
                drop(core);
                self.blocker.block(&hosts, None)
            }
            Err(e) => Err(e),
        };
        self.settle(Need::Block, result);
    }

    /// Opens the sites and looks whether they are: a full disk or a killed helper can prevent it.
    fn end_blocking(&self) {
        self.blocker.open_sites();
        self.core().leftover = self.blocker.is_blocking();
    }

    pub fn open_sites(&self) {
        self.blocker.open_sites();
    }

    /// Real time passed, sleep included, so a round that ended while the lid was shut has ended.
    fn run_clock(self: &Arc<Self>) {
        let mut last = SystemTime::now();
        let mut shown_second = -1;
        loop {
            {
                let core = self.core();
                let running = core.timer.running();
                if !running {
                    // The window says when a session would end, which moves on every minute.
                    let open = core.open;
                    let minute = Duration::from_secs(u64::from(60 - Local::now().second().min(59)));
                    let wait = if open { minute } else { Duration::from_secs(24 * 3600) };
                    let waiting = |c: &mut Core| !c.timer.running() && c.open == open;
                    let slept = self.clock.wait_timeout_while(core, wait, waiting).map(|w| w.1.timed_out());
                    if open && slept.unwrap_or(false) {
                        self.refresh();
                    }
                    last = SystemTime::now();
                    continue;
                }
                // A timed wait instead of a sleep: an action wakes it early, which is harmless.
                drop(self.clock.wait_timeout(core, Duration::from_millis(200)));
            }
            let now = SystemTime::now();
            let secs = now.duration_since(last).map_or(0.0, |d| d.as_secs_f64()) * self.speed;
            last = now;
            let (fx, second, phase_changed) = {
                let mut core = self.core();
                let before = (core.timer.phase, core.timer.index, core.timer.break_over());
                let fx = core.tick(secs);
                let after = (core.timer.phase, core.timer.index, core.timer.break_over());
                (fx, core.timer.left().ceil() as i64, before != after)
            };
            if phase_changed || !fx.is_empty() {
                self.carry_out(fx);
            } else if second != shown_second {
                self.refresh();
            }
            shown_second = second;
        }
    }

    /// A display came or went. The one with the break on it may be gone, and a new one isn't dimmed.
    pub fn displays_changed(self: &Arc<Self>) {
        let hub = self.clone();
        std::thread::spawn(move || {
            // Once more a little later, as the system may take away what was on the old one only then.
            for wait in [0, 700] {
                std::thread::sleep(Duration::from_millis(wait));
                let shown = hub.shown.lock().unwrap();
                if let (true, Some(win)) = (shown.on_break, hub.windows.get()) {
                    let hub = hub.clone();
                    win.on_break.update(move |_, _| hub.dim_displays());
                }
            }
        });
    }

    /// Shows the break on the display in use and a veil on the others. On the UI thread, the only
    /// one that can list displays.
    fn dim_displays(self: &Arc<Self>) {
        let win = self.windows.get().unwrap();
        let mut targets = displays::focused_first().into_iter();
        for (i, w) in std::iter::once(&win.on_break).chain(&win.veils).enumerate() {
            match targets.next() {
                Some(target) => w.set_display(target),
                None if i > 0 => {
                    w.update(|ui, _| ui.visible = false);
                    w.hide();
                    continue;
                }
                None => {}
            }
            w.show();
            // An empty first frame, so the dimming has something to fade in from.
            let hub = self.clone();
            w.after_presented(move |ui, _, tx| {
                tx.animated();
                ui.visible = hub.core().dimmed();
            });
        }
    }

    /// Fades overlays out, then hides them.
    fn lower(self: &Arc<Self>, all: Vec<OverlayHandle<Ui>>, exit: Duration, which: usize, turn: u64) {
        for w in &all {
            w.update(|ui, tx| {
                tx.animated();
                ui.visible = false;
            });
        }
        let hub = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(exit + Duration::from_millis(30));
            // Held while hiding, so nothing can appear in between.
            let shown = hub.shown.lock().unwrap();
            if shown.turns[which] == turn {
                all.iter().for_each(OverlayHandle::hide);
            }
        });
    }

    pub fn read_preference(self: &Arc<Self>) {
        let hub = self.clone();
        crate::theme::read_preference(move || hub.refresh());
    }

    /// Brings the windows and the tray in line with the core.
    pub fn refresh(self: &Arc<Self>) {
        // Held from before the core is read, so what is shown last is what was true last.
        let mut shown = self.shown.lock().unwrap();
        let (open, uninvited, on_break, notice, look) = {
            let core = self.core();
            (core.open, core.uninvited, core.dimmed(), core.notice(), TrayLook::of(&core))
        };
        if let Some(tray) = &shown.tray
            && shown.look.as_ref() != Some(&look)
        {
            look.show(tray, shown.look.as_ref());
            shown.look = Some(look);
        }
        let Some(win) = self.windows.get() else { return };
        let token = shown.token.take();

        if open && !shown.window {
            win.window.update(move |ui, tx| {
                tx.instant();
                ui.opened(uninvited, tx);
                ui.sync(tx);
            });
            match token {
                Some(token) => win.window.activate(token),
                None => win.window.open(),
            }
        } else if !open && shown.window {
            win.window.hide();
        } else if open {
            win.window.update(|ui, tx| ui.sync(tx));
        }
        shown.window = open;

        if on_break && !shown.on_break {
            shown.turns[0] += 1;
            self.read_preference();
            let hub = self.clone();
            win.on_break.update(move |_, _| hub.dim_displays());
        } else if !on_break && shown.on_break {
            let all = std::iter::once(&win.on_break).chain(&win.veils).cloned().collect();
            self.lower(all, BREAK_EXIT, 0, shown.turns[0]);
        } else if on_break {
            win.on_break.update(|_, _| {});
        }
        shown.on_break = on_break;

        if notice && !shown.notice {
            shown.turns[1] += 1;
            self.read_preference();
            let hub = self.clone();
            win.notice.update(move |_, _| {
                let notice = &hub.windows.get().unwrap().notice;
                notice.set_display(displays::for_notice());
                notice.show();
                let hub = hub.clone();
                notice.after_presented(move |ui, _, tx| {
                    tx.animated();
                    ui.visible = hub.core().notice();
                });
            });
        } else if !notice && shown.notice {
            self.lower(vec![win.notice.clone()], NOTICE_EXIT, 1, shown.turns[1]);
        } else if notice {
            win.notice.update(|_, _| {});
        }
        shown.notice = notice;
    }
}

#[cfg(debug_assertions)]
impl Hub {
    pub fn show_demo(self: &Arc<Self>, screen: crate::ui::Screen) {
        self.refresh();
        if let Some(win) = self.windows.get() {
            win.window.update(move |ui, tx| {
                ui.sync(tx);
                ui.screen = screen;
            });
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn dir(name: &str) -> PathBuf {
        crate::test_dir(&format!("hub-{name}"))
    }

    fn mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn hub(name: &str, more: &str) -> (Arc<Hub>, PathBuf) {
        let file = dir(name).join("hosts");
        std::fs::write(&file, format!("127.0.0.1 localhost\n{more}")).unwrap();
        (Hub::new(Core::new(Config::default()), Blocker::new(Some(file.clone())), 1.0), file)
    }

    /// Does what `act` asks for right here, instead of on the job thread.
    fn act(hub: &Arc<Hub>, act: Act) {
        let fx = hub.core().act(act);
        for f in fx {
            match f {
                Fx::Run(need) => hub.work(Job::Run { need, password: None, remember: false }),
                Fx::Block => hub.work(Job::Block),
                Fx::OpenSites => hub.work(Job::OpenSites),
                _ => {}
            }
        }
    }

    fn password(hub: &Arc<Hub>) {
        let need = hub.core().password_given().unwrap();
        hub.work(Job::Run { need, password: Some(SecretString::new("hunter2")), remember: false });
    }

    fn blocked(file: &Path, site: &str) -> bool {
        std::fs::read_to_string(file).unwrap().contains(site)
    }

    /// Something in place of sudo that edits `hosts`; `body` runs first.
    fn sudo(dir: &Path, body: &str) -> PathBuf {
        let (sudo, hosts) = (dir.join("sudo"), dir.join("hosts"));
        std::fs::write(&hosts, "127.0.0.1 localhost\n").unwrap();
        let edit = format!("s#^HOSTS_FILE=.*#HOSTS_FILE='{0}'#;s#^LOCK_FILE=.*#LOCK_FILE='{0}.lock'#", hosts.display());
        let script = format!(
            "#!/bin/sh\n{body}\nwhile [ \"$1\" != -- ]; do shift; done; shift\n\
             exec /bin/sh -c \"$(printf '%s' \"$3\" | sed \"{edit}\")\" \"$4\" \"$5\"\n"
        );
        // Written by another process: a file this one has just had open may be too busy to run, as a
        // test starting something at the same moment passes the open file on.
        let write = ["-c", "printf '%s' \"$1\" >\"$0\" && chmod 755 \"$0\""];
        assert!(Command::new("/bin/sh").args(write).arg(&sudo).arg(script).status().unwrap().success());
        sudo
    }

    #[test]
    fn sites_that_stay_blocked_are_noticed_until_they_are_open() {
        let (h, file) = hub("stuck", "");
        act(&h, Act::Start);
        assert!(blocked(&file, "reddit.com") && !h.core().leftover);
        mode(file.parent().unwrap(), 0o555);
        act(&h, Act::Stop);
        assert!(blocked(&file, "reddit.com") && h.core().leftover);
        act(&h, Act::ClearLeftover);
        assert!(h.core().leftover && h.core().error.is_some());
        mode(file.parent().unwrap(), 0o755);
        act(&h, Act::ClearLeftover);
        assert!(!blocked(&file, "reddit.com") && !h.core().leftover && h.core().error.is_none());
    }

    #[test]
    fn a_session_takes_over_what_was_left() {
        let (h, _) = hub("taken", "\n# >>> ROUNDS-START >>>\n0.0.0.0 a.com\n# <<< ROUNDS-END <<<\n");
        assert!(h.core().leftover);
        act(&h, Act::Start);
        assert!(!h.core().leftover);
        act(&h, Act::Stop);
        assert!(!h.core().leftover && !h.blocker.is_blocking());
    }

    #[test]
    fn a_dead_helper_is_replaced() {
        let (h, file) = hub("dead", "");
        act(&h, Act::Start);
        let killed = Command::new("pkill").args(["-9", "-f", &format!("HOSTS_FILE='{}'", file.display())]).status();
        assert!(killed.unwrap().success());
        std::thread::sleep(Duration::from_millis(200));
        h.core().add_site("lobste.rs").unwrap();
        h.work(Job::Block);
        assert!(blocked(&file, "lobste.rs") && blocked(&file, "reddit.com") && h.core().error.is_none());
        act(&h, Act::Stop);
        assert!(!h.blocker.is_blocking() && !h.core().leftover);
    }

    #[test]
    fn a_site_that_was_not_blocked_does_not_look_blocked() {
        let (h, _) = hub("cancel", "");
        h.core().config.sites.clear();
        h.core().needs_password = true;
        act(&h, Act::Start);
        h.core().add_site("a.com").unwrap();
        h.work(Job::Block);
        assert_eq!(h.core().need, Some(Need::Block));
        act(&h, Act::CancelPassword);
        assert!(h.core().need.is_none() && h.core().sites_on() == 0 && h.core().remove_site(0));
    }

    #[test]
    fn nothing_is_blocked_once_the_session_is_over() {
        let (h, _) = hub("late", "");
        h.core().config.sites.clear();
        h.core().needs_password = true;
        act(&h, Act::Start);
        h.core().add_site("a.com").unwrap();
        act(&h, Act::Stop);
        h.work(Job::Block);
        assert!(h.core().need.is_none());
        h.work(Job::Run { need: Need::Block, password: None, remember: false });
        assert!(!h.blocker.is_blocking() && h.core().need.is_none());
    }

    #[test]
    fn works_when_sudo_wants_no_password() {
        let d = dir("nopasswd");
        let h = Hub::new(Core::new(Config::default()), Blocker::with_sudo(sudo(&d, ""), d.join("helper")), 1.0);
        act(&h, Act::Start);
        password(&h);
        assert!(h.core().timer.running() && blocked(&d.join("hosts"), "reddit.com"), "{:?}", h.core().error);
        h.blocker.open_sites();
        assert!(!blocked(&d.join("hosts"), "reddit.com"));
    }

    #[test]
    fn asks_when_sudo_refuses_the_helper() {
        let d = dir("refused");
        let refuses = "[ \"$1\" = -n ] && { echo 'sudo: a password is required' >&2; exit 1; }\nread -r password";
        let helper = d.join("helper");
        std::fs::write(&helper, include_str!("../assets/rounds-hosts.sh")).unwrap();
        let h = Hub::new(Core::new(Config::default()), Blocker::with_sudo(sudo(&d, refuses), helper.clone()), 1.0);
        assert!(!h.core().needs_password);
        act(&h, Act::FlipHelper);
        {
            let c = h.core();
            assert_eq!(c.need, Some(Need::RemoveHelper), "{:?}", c.error);
        }
        act(&h, Act::CancelPassword);
        act(&h, Act::Start);
        assert!(h.core().need == Some(Need::Start) && h.core().needs_password && !h.core().timer.running());
        password(&h);
        assert!(h.core().timer.running() && blocked(&d.join("hosts"), "reddit.com"), "{:?}", h.core().error);
        h.blocker.open_sites();
        // One from an older version is no use, but it can still be switched off.
        std::fs::write(&helper, "#!/bin/sh\n").unwrap();
        assert!(h.blocker.helper_installed() && h.blocker.needs_password());
    }
}
