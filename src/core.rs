//! Everything the app knows, and how each action changes it. Work that touches the outside world
//! (blocking, sound, windows, disk) comes back as [`Fx`] for the hub to carry out.

use crate::blocker::BlockError;
use crate::chime::Chime;
use crate::config::{BUILT_IN, Config};
use crate::history::{History, Kind, Part};
use crate::sites::{self, Site};
use crate::timer::{EXTRA_SECS, Event, Phase, Shape, Timer};
use chrono::{Local, Timelike};
use serde_json::json;

/// Why a password is being asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Start,
    /// A site was added to a session that wasn't blocking anything.
    Block,
    InstallHelper,
    /// Only asked if sudo won't run the helper without one.
    RemoveHelper,
    /// Sites still blocked with no session running.
    ClearLeftover,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Toggle,
    Open,
    Close,
    SetLength(u32),
    SetRounds(u32),
    SetBreak(u32),
    UsePreset(usize),
    DeletePreset(usize),
    Start,
    FinishEarly,
    More,
    NextRound,
    Stop,
    KeepGoing,
    NewSession,
    ToggleSite(usize),
    FlipAuto,
    FlipStrict,
    FlipSound,
    FlipHelper,
    FlipRemember,
    ClearLeftover,
    CancelPassword,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fx {
    Chime(Chime),
    Save,
    /// Block, or change what is blocked.
    Block,
    OpenSites,
    /// Begin the work a password may be needed for.
    Run(Need),
    Quit,
}

pub struct Core {
    pub timer: Timer,
    pub config: Config,
    pub history: History,
    /// The window is wanted on screen.
    pub open: bool,
    /// The system says the window can't be seen: it is minimised, or on another workspace.
    pub covered: bool,
    /// The window was opened during this break, which steps aside until it is closed.
    pub aside: bool,
    /// The window came back by itself, maybe under someone's typing.
    pub uninvited: bool,
    pub helper: bool,
    /// Sites are blocked though no session is running.
    pub leftover: bool,
    /// Switched on during this session, and not blocked yet.
    unblocked: Vec<String>,
    /// The password screen is up, for this reason.
    pub need: Option<Need>,
    /// Tick box on the password screen: install the helper too.
    pub remember: bool,
    /// Waiting for sudo.
    pub busy: bool,
    pub error: Option<String>,
    /// Quit was chosen during a session: quit once it is stopped.
    quit_after: bool,
    /// Whether a password is needed to block; false once the helper is installed.
    pub needs_password: bool,
}

pub fn minute_of_day() -> u32 {
    let now = Local::now();
    now.hour() * 60 + now.minute()
}

impl Core {
    pub fn new(config: Config) -> Self {
        Self {
            timer: Timer::default(),
            config,
            history: History::default(),
            open: false,
            aside: false,
            covered: false,
            uninvited: false,
            helper: false,
            leftover: false,
            unblocked: Vec::new(),
            need: None,
            remember: false,
            busy: false,
            error: None,
            quit_after: false,
            needs_password: true,
        }
    }

    pub fn sites_on(&self) -> usize {
        self.config.sites.iter().filter(|s| s.on).count()
    }

    pub fn hosts(&self) -> Vec<String> {
        sites::hosts(&self.config.sites)
    }

    /// The break is on the screen, and not put aside for the window.
    pub fn dimmed(&self) -> bool {
        self.timer.phase == Phase::Break && !self.aside
    }

    /// The round is about to end and the window isn't there to say so.
    pub fn notice(&self) -> bool {
        self.timer.last_minute() && (!self.open || self.covered)
    }

    /// Position of the preset the current values match, built-in ones first.
    pub fn matching_preset(&self) -> Option<usize> {
        self.shapes().position(|s| s == self.config.shape)
    }

    fn shapes(&self) -> impl Iterator<Item = Shape> + '_ {
        BUILT_IN.iter().map(|b| b.1).chain(self.config.presets.iter().map(|p| p.shape))
    }

    pub fn start_timer(&mut self) {
        self.step(0.0, |t, c| t.start(c.shape, minute_of_day()));
        self.error = None;
    }

    pub fn preset_name(&self) -> Option<&str> {
        let i = self.matching_preset()?;
        let own = || self.config.presets.get(i - BUILT_IN.len()).map(|p| p.name.as_str());
        BUILT_IN.get(i).map(|b| b.0).or_else(own)
    }

    /// Moves the timer on and writes down what that ended and began. `secs` is the time that passed.
    fn step(&mut self, secs: f64, go: impl FnOnce(&mut Timer, &Config) -> Option<Event>) -> Option<Event> {
        let was = self.timer.clone();
        let event = go(&mut self.timer, &self.config);
        let Some(happened) = event else {
            self.history.ticked(self.timer.elapsed);
            return None;
        };
        if happened == Event::Extended {
            self.history.extended(self.timer.elapsed, u64::from(EXTRA_SECS));
            return event;
        }
        let t = &self.timer;
        let by_itself = secs > 0.0;
        // The clock counts sleep as well, but no part is longer than it was meant to be.
        let elapsed = (was.elapsed + secs).min(was.total);
        if was.running() {
            let outcome = match happened {
                _ if by_itself => "full",
                Event::Stopped => "stopped",
                Event::RoundStarted if t.extra => "postponed",
                Event::RoundStarted => "skipped",
                _ => "finished_early",
            };
            self.history.part_ended(elapsed, outcome);
        }
        // The rounds behind the timer, which is one ahead during a break and extra minutes.
        let part = |kind, round| Part { kind, round, extra: t.extra, planned_s: t.total as u64, elapsed_s: 0 };
        match happened {
            Event::RoundStarted => {
                if !was.running() {
                    let data = json!({
                        "rounds_min": t.plan.iter().map(|r| r.minutes).collect::<Vec<_>>(),
                        "break_min": t.break_min,
                        "preset": self.preset_name(),
                        "sites": self.config.sites.iter().filter(|s| s.on).map(|s| &s.domain).collect::<Vec<_>>(),
                        "strict": self.config.strict,
                        "auto_start": self.config.auto_start,
                        "app": env!("CARGO_PKG_VERSION"),
                    });
                    self.history.session_started(t.plan.len(), data);
                }
                let round = if t.extra { t.index } else { t.index + 1 };
                self.history.part_started(part(Kind::Round, round));
            }
            Event::BreakStarted => self.history.part_started(part(Kind::Break, t.index)),
            Event::BreakOver | Event::Extended => {}
            Event::Done => self.history.session_ended("done"),
            Event::Stopped => self.history.session_ended("stopped"),
        }
        event
    }

    /// Rounds is closing. A session still running is cut short here.
    pub fn close(&mut self) {
        self.history.part_ended(self.timer.elapsed, "interrupted");
        self.history.session_ended("interrupted");
        self.history.flush();
    }

    fn event(&mut self, event: Option<Event>, by_itself: bool, fx: &mut Vec<Fx>) {
        let Some(event) = event else { return };
        let mut chime = |c| {
            if by_itself && self.config.sound {
                fx.push(Fx::Chime(c));
            }
        };
        match event {
            Event::RoundStarted => {
                chime(Chime::Work);
                self.aside = false;
            }
            Event::Extended => {}
            Event::BreakOver => chime(Chime::Work),
            Event::BreakStarted => {
                chime(Chime::Break);
                self.aside = false;
            }
            Event::Done | Event::Stopped => {
                if event == Event::Done {
                    chime(Chime::Done);
                }
                fx.push(Fx::OpenSites);
                self.uninvited = by_itself && !self.open;
                self.open |= !self.quit_after;
                self.aside = false;
                self.need = None;
                self.error = None;
                self.unblocked.clear();
            }
        }
        if self.quit_after && !self.timer.running() {
            fx.push(Fx::Quit);
        }
    }

    pub fn tick(&mut self, secs: f64) -> Vec<Fx> {
        let mut fx = Vec::new();
        let event = self.step(secs, |t, c| t.tick(secs, c.auto_start));
        self.event(event, true, &mut fx);
        fx
    }

    /// Goes ahead, or asks for the password first.
    fn require(&mut self, need: Need, fx: &mut Vec<Fx>) {
        self.error = None;
        if self.needs_password || need == Need::InstallHelper {
            self.need = Some(need);
            self.remember = false;
            self.show();
        } else {
            self.busy = true;
            fx.push(Fx::Run(need));
        }
    }

    /// Brings the window up, in front of the break if there is one.
    fn show(&mut self) {
        self.uninvited = false;
        self.covered = false;
        self.open = true;
        self.aside = self.timer.phase == Phase::Break;
    }

    pub fn act(&mut self, act: Act) -> Vec<Fx> {
        let mut fx = Vec::new();
        let strict = self.config.strict;
        match act {
            Act::Toggle if self.open && !self.dimmed() => return self.act(Act::Close),
            Act::Toggle | Act::Open => self.show(),
            Act::Close => {
                self.open = false;
                self.aside = false;
            }
            Act::SetLength(minutes) => self.config.shape.set_length(minutes),
            Act::SetRounds(rounds) => self.config.shape.set_rounds(rounds),
            Act::SetBreak(minutes) => self.config.shape.set_break(minutes),
            Act::UsePreset(i) => {
                let picked = self.shapes().nth(i);
                self.config.shape = picked.unwrap_or(self.config.shape);
            }
            Act::DeletePreset(i) => {
                if i < self.config.presets.len() {
                    self.config.presets.remove(i);
                }
            }
            Act::Start if self.busy || self.timer.running() => {}
            Act::Start => {
                self.timer.reset();
                if self.hosts().is_empty() {
                    self.start_timer();
                } else {
                    self.require(Need::Start, &mut fx);
                }
            }
            Act::FinishEarly => {
                let e = self.step(0.0, |t, _| t.finish_early(strict));
                self.event(e, false, &mut fx);
            }
            Act::More => {
                let e = self.step(0.0, |t, _| t.more());
                self.event(e, false, &mut fx);
            }
            Act::NextRound => {
                let e = self.step(0.0, |t, _| t.next_round());
                self.event(e, false, &mut fx);
            }
            Act::Stop => {
                let e = self.step(0.0, |t, _| t.stop(strict));
                self.event(e, false, &mut fx);
            }
            Act::KeepGoing => {
                self.timer.keep_going();
                self.quit_after = false;
            }
            Act::NewSession => self.timer.reset(),
            Act::ToggleSite(i) => {
                let running = self.timer.running();
                match self.config.sites.get_mut(i) {
                    // A blocked site stays blocked until the session ends.
                    Some(site) if !(running && site.on) => {
                        site.on = !site.on;
                        if running {
                            self.unblocked.push(site.domain.clone());
                        }
                        self.history.note(if site.on { "site_on" } else { "site_off" }, json!({ "site": site.domain }));
                    }
                    _ => return fx,
                }
                self.sites_changed(&mut fx);
            }
            Act::FlipAuto => {
                self.config.auto_start = !self.config.auto_start;
                self.setting("auto_start", self.config.auto_start);
            }
            Act::FlipStrict => {
                // Not a way out of the round it is meant to protect.
                if !self.timer.running() {
                    self.config.strict = !strict;
                    self.setting("strict", !strict);
                }
            }
            Act::FlipSound => {
                self.config.sound = !self.config.sound;
                self.setting("sound", self.config.sound);
            }
            Act::FlipHelper if self.busy || self.timer.running() => {}
            Act::FlipHelper if self.helper => {
                self.error = None;
                self.busy = true;
                fx.push(Fx::Run(Need::RemoveHelper));
            }
            Act::FlipHelper => self.require(Need::InstallHelper, &mut fx),
            Act::FlipRemember => self.remember = !self.remember,
            Act::ClearLeftover if self.busy => {}
            Act::ClearLeftover => self.require(Need::ClearLeftover, &mut fx),
            Act::CancelPassword => {
                if !self.busy {
                    if self.need == Some(Need::Block) {
                        self.give_up_blocking();
                    }
                    self.need = None;
                    self.error = None;
                }
            }
            Act::Quit if self.timer.running() => {
                self.quit_after = true;
                fx = self.act(Act::Stop);
                // Strict: the window says what it is waiting for.
                if self.timer.running() {
                    self.show();
                }
            }
            Act::Quit => fx.push(Fx::Quit),
        }
        fx.push(Fx::Save);
        fx
    }

    /// The person typed a password for `need`.
    pub fn password_given(&mut self) -> Option<Need> {
        if self.busy {
            return None;
        }
        self.error = None;
        self.busy = self.need.is_some();
        self.need
    }

    /// sudo answered.
    pub fn finished(&mut self, need: Need, result: Result<(), BlockError>) {
        self.busy = false;
        if need == Need::Block && !self.timer.running() {
            // The session ended in the meantime, and the page with it.
            return;
        }
        match result {
            Ok(()) => {
                self.need = None;
                self.error = None;
                match need {
                    Need::Start if !self.timer.running() => {
                        // What was left over is this session's now.
                        self.leftover = false;
                        self.start_timer();
                    }
                    Need::Block => self.unblocked.clear(),
                    Need::ClearLeftover => self.leftover = false,
                    _ => {}
                }
            }
            Err(BlockError::NeedsPassword) => {
                self.need = Some(need);
                self.remember = false;
                self.error = None;
                self.uninvited = !self.open;
                self.open = true;
                self.aside = self.timer.phase == Phase::Break;
            }
            Err(e) => {
                if need == Need::Block && self.need.is_none() {
                    self.give_up_blocking();
                }
                self.error = Some(e.to_string());
                self.uninvited = !self.open;
                self.open = true;
            }
        }
    }

    /// Switches off what was just switched on: a site that looks blocked has to be blocked.
    fn give_up_blocking(&mut self) {
        for domain in std::mem::take(&mut self.unblocked) {
            if let Some(site) = self.config.sites.iter_mut().find(|s| s.domain == domain) {
                site.on = false;
                self.history.note("site_off", json!({ "site": domain }));
            }
        }
    }

    fn setting(&mut self, name: &str, value: bool) {
        self.history.note("setting_changed", json!({ "setting": name, "value": value }));
    }

    fn sites_changed(&mut self, fx: &mut Vec<Fx>) {
        if self.timer.running() && !self.hosts().is_empty() {
            fx.push(Fx::Block);
        }
    }

    pub fn add_site(&mut self, typed: &str) -> Result<Vec<Fx>, String> {
        let domain = sites::normalize_domain(typed)?;
        match self.config.sites.iter_mut().find(|s| s.domain == domain) {
            Some(site) if site.on => return Err(format!("{domain} is already on the list")),
            Some(site) => {
                site.on = true;
                self.history.note("site_on", json!({ "site": domain }));
            }
            None => {
                self.history.note("site_added", json!({ "site": domain }));
                self.config.sites.insert(0, Site { domain: domain.clone(), on: true });
            }
        }
        if self.timer.running() {
            self.unblocked.push(domain);
        }
        let mut fx = vec![Fx::Save];
        self.sites_changed(&mut fx);
        Ok(fx)
    }

    /// Takes a site off the list. One that is blocked stays until the session ends.
    pub fn remove_site(&mut self, i: usize) -> bool {
        if self.config.sites.get(i).is_none_or(|s| self.timer.running() && s.on) {
            return false;
        }
        let site = self.config.sites.remove(i);
        self.history.note("site_removed", json!({ "site": site.domain }));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> Core {
        let mut c = Core::new(Config::default());
        c.needs_password = false;
        c
    }

    fn running() -> Core {
        let mut c = core();
        assert!(c.act(Act::Start).contains(&Fx::Run(Need::Start)));
        c.finished(Need::Start, Ok(()));
        assert!(c.timer.running());
        c
    }

    #[test]
    fn nothing_starts_until_the_sites_are_blocked() {
        let mut c = core();
        c.needs_password = true;
        let fx = c.act(Act::Start);
        assert!(!fx.contains(&Fx::Run(Need::Start)) && c.need == Some(Need::Start) && c.open);
        assert_eq!(c.password_given(), Some(Need::Start));
        assert_eq!(c.password_given(), None, "one attempt at a time");
        c.finished(Need::Start, Err(BlockError::WrongPassword));
        assert!(!c.timer.running() && c.need.is_some() && c.error.is_some());
        c.password_given();
        c.finished(Need::Start, Ok(()));
        assert!(c.timer.running() && c.need.is_none() && c.error.is_none());
    }

    #[test]
    fn no_sites_means_no_password() {
        let mut c = core();
        c.needs_password = true;
        c.config.sites.clear();
        c.act(Act::Start);
        assert!(c.timer.running());
    }

    #[test]
    fn a_blocked_site_cannot_be_opened_during_a_session() {
        let mut c = running();
        c.act(Act::ToggleSite(0));
        assert!(c.config.sites[0].on);
        assert!(!c.remove_site(0));
        assert!(c.add_site("lobste.rs").unwrap().contains(&Fx::Block));
        assert!(c.act(Act::Stop).contains(&Fx::OpenSites));
        assert!(c.remove_site(0));
    }

    #[test]
    fn sites_stay_blocked_on_breaks_and_open_after_the_last_round() {
        let mut c = running();
        for round in 1..=4 {
            let fx = c.tick(25.0 * 60.0);
            assert_eq!(fx.contains(&Fx::OpenSites), round == 4);
            if round < 4 {
                assert_eq!(fx, [Fx::Chime(Chime::Break)]);
                assert_eq!(c.tick(300.0), [Fx::Chime(Chime::Work)]);
            }
        }
        assert!(c.open && c.uninvited && c.timer.phase == Phase::Done);
    }

    /// Each line as `event` or `event:outcome`, without the settings and sites.
    fn story(c: &Core) -> Vec<String> {
        let word = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
        let lines = c.history.lines.iter();
        lines.map(|l| [word(&l["event"]), word(&l["outcome"])].join(":").trim_end_matches(':').to_owned()).collect()
    }

    #[test]
    fn a_whole_session_is_written_down() {
        let mut c = running();
        for _ in 0..4 {
            c.tick(1500.0);
            c.tick(300.0);
        }
        let mut told = vec!["session_started"];
        for _ in 0..3 {
            told.extend(["round_started", "round_ended:full", "break_started", "break_ended:full"]);
        }
        told.extend(["round_started", "round_ended:full", "session_ended:done"]);
        assert_eq!(story(&c), told);
        let lines = &c.history.lines;
        let (first, last) = (&lines[0], lines.last().unwrap());
        assert_eq!((&first["preset"], &first["rounds_min"]), (&json!("Classic"), &json!([25, 25, 25, 25])));
        assert_eq!(first["sites"].as_array().unwrap().len(), 4);
        assert_eq!((&last["focus_s"], &last["break_s"], &last["rounds_counted"]), (&json!(6000), &json!(900), &json!(4)));
        assert!(lines.iter().all(|l| l["session"] == first["session"] && l["at"].is_string()));
    }

    #[test]
    fn early_finishes_extra_minutes_skips_and_stops_are_written_down() {
        let mut c = running();
        c.tick(600.0);
        c.act(Act::FinishEarly);
        c.tick(60.0);
        c.act(Act::More);
        c.tick(300.0);
        c.act(Act::NextRound);
        c.tick(120.0);
        c.act(Act::Stop);
        let told = [
            "session_started", "round_started", "round_ended:finished_early", "break_started",
            "break_ended:postponed", "round_started", "round_ended:full", "break_started",
            "break_ended:skipped", "round_started", "round_ended:stopped", "session_ended:stopped",
        ];
        assert_eq!(story(&c), told);
        let l = &c.history.lines;
        assert_eq!((&l[2]["worked_s"], &l[2]["counted"]), (&json!(600), &json!(false)));
        assert_eq!((&l[5]["extra"], &l[5]["round"], &l[6]["counted"]), (&json!(true), &json!(1), &json!(false)));
        assert_eq!((&l[9]["round"], &l[11]["focus_s"], &l[11]["break_s"]), (&json!(2), &json!(1020), &json!(60)));
    }

    #[test]
    fn an_extended_round_is_one_longer_round() {
        let mut c = running();
        c.tick(1450.0);
        assert_eq!(c.act(Act::More), [Fx::Save]);
        assert_eq!(c.tick(349.0), []);
        assert_eq!(c.tick(1.0), [Fx::Chime(Chime::Break)]);
        assert_eq!(c.timer.done(), 1);
        assert_eq!(story(&c), ["session_started", "round_started", "round_extended", "round_ended:full", "break_started"]);
        let l = &c.history.lines;
        assert_eq!((&l[2]["round"], &l[2]["by_s"]), (&json!(1), &json!(300)));
        assert_eq!((&l[3]["planned_s"], &l[3]["worked_s"], &l[3]["counted"]), (&json!(1800), &json!(1800), &json!(true)));
        c.act(Act::Stop);
        let last = c.history.lines.last().unwrap();
        assert_eq!((&last["focus_s"], &last["rounds_counted"]), (&json!(1800), &json!(1)));
    }

    #[test]
    fn the_last_round_can_be_extended_too() {
        let mut c = running();
        c.config.auto_start = false;
        for _ in 0..3 {
            c.tick(1500.0);
            c.act(Act::NextRound);
        }
        c.tick(1450.0);
        c.act(Act::More);
        assert_eq!(c.timer.phase, Phase::Work);
        assert!(c.tick(350.0).contains(&Fx::OpenSites));
        assert_eq!(c.timer.focus_minutes(), 105);
        assert_eq!(c.history.lines.last().unwrap()["focus_s"], json!(6300));
    }

    #[test]
    fn strict_stops_waiting_breaks_and_closing_are_written_down() {
        let mut c = running();
        c.config.strict = true;
        c.act(Act::Stop);
        c.tick(1500.0);
        assert_eq!(story(&c)[2..], ["round_ended:full", "session_ended:stopped"]);

        let mut c = running();
        c.config.auto_start = false;
        c.tick(1500.0);
        c.tick(300.0);
        c.act(Act::NextRound);
        c.tick(30.0);
        c.close();
        assert_eq!(story(&c)[4..], ["break_ended:full", "round_started", "round_ended:interrupted", "session_ended:interrupted"]);
    }

    #[test]
    fn sleeping_through_a_round_does_not_inflate_it() {
        let mut c = running();
        c.tick(8.0 * 3600.0);
        assert_eq!(c.history.lines[2]["worked_s"], json!(1500));
    }

    #[test]
    fn site_and_setting_changes_are_written_down() {
        let mut c = core();
        c.add_site("lobste.rs").unwrap();
        c.act(Act::ToggleSite(0));
        c.remove_site(0);
        c.act(Act::FlipSound);
        assert_eq!(story(&c), ["site_added", "site_off", "site_removed", "setting_changed"]);
        assert!(c.history.lines.iter().all(|l| l.get("session").is_none()));
    }

    #[test]
    fn quitting_stops_at_once_unless_strict() {
        let mut c = running();
        let fx = c.act(Act::Quit);
        assert!(fx.contains(&Fx::OpenSites) && fx.contains(&Fx::Quit) && !c.open);
        assert_eq!(story(&c).last().unwrap(), "session_ended:stopped");

        let mut c = running();
        c.config.strict = true;
        assert!(!c.act(Act::Quit).contains(&Fx::Quit) && c.timer.ending && c.open);
        c.act(Act::KeepGoing);
        c.act(Act::Stop);
        assert!(!c.tick(1500.0).contains(&Fx::Quit), "a cancelled quit is forgotten");

        let mut c = running();
        c.config.strict = true;
        c.act(Act::Quit);
        assert!(c.tick(1500.0).contains(&Fx::Quit));
    }

    #[test]
    fn the_window_stays_put_and_can_step_in_front_of_a_break() {
        let mut c = running();
        c.act(Act::Open);
        c.tick(1500.0);
        assert!(c.open && c.dimmed(), "it waits under the break");
        c.act(Act::Toggle);
        assert!(c.open && !c.dimmed());
        c.act(Act::Toggle);
        assert!(!c.open && c.dimmed());
        c.act(Act::Open);
        c.tick(300.0);
        assert!(c.open && !c.aside && c.timer.phase == Phase::Work);
        c.tick(1500.0);
        assert!(c.dimmed(), "the next break dims again");
    }

    #[test]
    fn an_error_mid_session_is_kept_until_it_is_solved() {
        let mut c = running();
        c.add_site("lobste.rs").unwrap();
        c.finished(Need::Block, Err(BlockError::Failed("No".into())));
        assert!(c.error.is_some() && c.open);
        c.finished(Need::Block, Ok(()));
        assert_eq!(c.error, None);
    }

    #[test]
    fn hiding_the_window_keeps_the_password_step() {
        let mut c = core();
        c.needs_password = true;
        c.act(Act::Start);
        c.act(Act::Toggle);
        assert!(!c.open && c.need == Some(Need::Start));
        c.act(Act::CancelPassword);
        assert_eq!(c.need, None);
    }

    #[test]
    fn strict_cannot_be_switched_off_mid_session() {
        let mut c = core();
        c.config.strict = true;
        c.act(Act::Start);
        c.finished(Need::Start, Ok(()));
        c.act(Act::FlipStrict);
        c.act(Act::FinishEarly);
        assert!(c.config.strict && c.timer.phase == Phase::Work);
    }

    #[test]
    fn duplicates_are_refused() {
        let mut c = core();
        assert_eq!(c.add_site("https://reddit.com/").unwrap_err(), "reddit.com is already on the list");
        assert_eq!(c.config, Config::default());
    }
}
