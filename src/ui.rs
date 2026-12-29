//! The window: its state, its keys and its screens.

use crate::blocker::CAN_SKIP_PROMPTS;
use crate::config::BUILT_IN;
use crate::core::{Act, Core, Need, minute_of_day};
use crate::dial::{self, Ring, dial};
use crate::hub::{BREAK_ENTER, Hub};
use crate::icons::*;
use crate::parts::*;
use crate::sites::Site;
use crate::theme::*;
use crate::timer::{Length, MAX_BREAK, MAX_LENGTH, MIN_LENGTH, Phase as Part, RoundState, Shape};
use chrono::{Duration as Span, Local};
use rune::{
    Align, Anim, Cursor, Curve, Cx, Drag, El, Key, KeyEvent, LiveRegion, Phase, ScrollSpec, SecretInput, TextEdit,
    TextStyle, Transition, Tx, WheelEvent, col, el, icon, row, secret_input, text, text_input,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const WINDOW: (f32, f32) = (380.0, 540.0);
/// How long keys are ignored after the window comes back by itself, counted from the last one: a
/// sentence meant for another window must not finish a round or start a session.
const SETTLE: Duration = Duration::from_secs(1);
/// How far a trackpad scrolls for one step.
const WHEEL_STEP: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Main,
    Presets,
    Sites,
    Settings,
}

/// The numbers that can be typed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Number {
    Length,
    Break,
}

/// State of one window. What the app knows lives in the hub; this is only what is typed and shown.
pub struct Ui {
    pub hub: Arc<Hub>,
    /// For the break and the notice, which fade in once they are on screen.
    pub visible: bool,
    pub screen: Screen,
    site: TextEdit,
    name: TextEdit,
    password: SecretInput,
    editing: Option<Number>,
    number: TextEdit,
    /// Where a drag along the dial is.
    dragged: Option<u32>,
    scrolled: f32,
    hovering: bool,
    focused: bool,
    /// What went wrong on this screen.
    note: Option<String>,
    /// What the window last knew, to notice a change.
    asked: Option<Need>,
    phase: Part,
    ignore_keys: Option<Instant>,
}

impl Ui {
    pub fn new(hub: Arc<Hub>) -> Self {
        Self {
            hub,
            visible: false,
            screen: Screen::Main,
            site: TextEdit::new(""),
            name: TextEdit::new(""),
            password: SecretInput::empty().single_line(),
            editing: None,
            number: TextEdit::new(""),
            dragged: None,
            scrolled: 0.0,
            hovering: false,
            focused: false,
            note: None,
            asked: None,
            phase: Part::Idle,
            ignore_keys: None,
        }
    }

    /// The window has just been put on screen.
    pub fn opened(&mut self, uninvited: bool, tx: &mut Tx) {
        self.hub.read_preference();
        self.go(Screen::Main);
        // The password step is still there, with what was typed.
        if self.asked.is_some() {
            tx.focus_when_shown("password", false);
        } else {
            tx.blur();
        }
        (self.hovering, self.focused) = (false, false);
        self.ignore_keys = uninvited.then(Instant::now);
    }

    /// Follows what the core has decided since the last time.
    pub fn sync(&mut self, tx: &mut Tx) {
        let (need, phase) = {
            let c = self.hub.core();
            (c.need, c.timer.phase)
        };
        if need != self.asked {
            self.asked = need;
            self.password.clear();
            if need.is_some() {
                tx.focus_when_shown("password", false);
            }
        }
        if phase != self.phase {
            if matches!(phase, Part::Idle | Part::Done) && tx.text_focused() {
                // The field goes away under someone's typing, and Return must not start a session.
                self.ignore_keys = Some(Instant::now());
            }
            self.phase = phase;
            self.editing = None;
            if phase == Part::Break {
                tx.animated();
            }
            (self.hovering, self.focused) = (false, false);
            if matches!(phase, Part::Idle | Part::Done) {
                self.go(Screen::Main);
            }
        }
    }

    fn go(&mut self, screen: Screen) {
        self.screen = screen;
        self.editing = None;
        self.note = None;
        self.site.clear();
        self.name = TextEdit::new(self.hub.core().config.free_name());
    }

    /// A setup that isn't saved can be renamed by typing.
    fn open_presets(&mut self, tx: &mut Tx) {
        self.go(Screen::Presets);
        if self.hub.core().matching_preset().is_none() {
            self.name.set_selection(0, self.name.text.len());
            tx.focus_when_shown("name", false);
        }
    }

    pub fn act(&mut self, act: Act, tx: &mut Tx) {
        self.commit();
        self.hub.act(act);
        self.sync(tx);
    }

    fn add_site(&mut self, tx: &mut Tx) {
        if self.site.text.trim().is_empty() {
            return;
        }
        let result = self.hub.core().add_site(&self.site.text);
        match result {
            Ok(fx) => {
                self.note = None;
                self.site.clear();
                self.hub.carry_out(fx);
                self.sync(tx);
            }
            Err(e) => self.note = Some(e),
        }
        if self.asked.is_none() {
            tx.focus("site", false);
        }
    }

    fn remove_site(&mut self, i: usize) {
        self.note = None;
        let mut core = self.hub.core();
        if core.remove_site(i) {
            core.config.save();
        }
    }

    fn save_preset(&mut self) {
        let mut core = self.hub.core();
        match core.config.add_preset(&self.name.text) {
            Ok(()) => {
                core.config.save();
                self.name = TextEdit::new(core.config.free_name());
                self.note = None;
            }
            Err(e) => self.note = Some(e.into()),
        }
    }

    fn delete_preset(&mut self, i: usize, tx: &mut Tx) {
        let renamed = self.name.text != self.hub.core().config.free_name();
        self.act(Act::DeletePreset(i), tx);
        if !renamed {
            self.name = TextEdit::new(self.hub.core().config.free_name());
        }
    }

    fn give_password(&mut self) {
        if !self.password.is_empty() {
            self.hub.give_password(self.password.take_secret());
        }
    }

    // ---- the numbers ----

    fn value(&self, n: Number) -> u32 {
        let shape = self.hub.core().config.shape;
        match n {
            Number::Length => shape.first(minute_of_day()),
            Number::Break => shape.break_min,
        }
    }

    fn set(&mut self, n: Number, to: u32) {
        self.note = None;
        if to != self.value(n) {
            self.hub.act(match n {
                Number::Length => Act::SetLength(to),
                Number::Break => Act::SetBreak(to),
            });
        }
    }

    fn step(&mut self, n: Number, by: i32, fine: bool) {
        self.commit();
        let from = self.value(n);
        let to = match n {
            Number::Length => dial::stepped(from, by, fine),
            Number::Break => from.saturating_add_signed(by).max(1),
        };
        self.set(n, to);
    }

    fn edit(&mut self, n: Number, typed: Option<&str>, tx: &mut Tx) {
        self.commit();
        let words = typed.map_or_else(|| self.value(n).to_string(), str::to_owned);
        self.number = TextEdit::new(words.clone());
        self.number.set_selection(if typed.is_some() { words.len() } else { 0 }, words.len());
        self.editing = Some(n);
        tx.focus_when_shown("typing", false);
    }

    /// Takes the typed number, or puts the old one back if there isn't one.
    fn commit(&mut self) {
        let Some(n) = self.editing.take() else { return };
        let digits: String = self.number.text.chars().filter(char::is_ascii_digit).collect();
        let Ok(to) = digits.parse::<u32>() else { return };
        if to == 0 {
            return;
        }
        self.set(n, to);
        self.note = match n {
            Number::Length if to > MAX_LENGTH => Some(format!("Rounds go up to {MAX_LENGTH} minutes.")),
            Number::Length if to < MIN_LENGTH => Some(format!("Rounds are at least {MIN_LENGTH} minutes.")),
            Number::Break if to > MAX_BREAK => Some(format!("Breaks go up to {MAX_BREAK} minutes.")),
            _ => None,
        };
    }

    fn drag(&mut self, d: &Drag, tx: &mut Tx) {
        match d.phase {
            Phase::Down if !dial::on_ring(d.x, d.y) => return,
            Phase::Move | Phase::Up if self.dragged.is_none() => return,
            Phase::Up => {
                self.dragged = None;
                return;
            }
            _ => {}
        }
        self.editing = None;
        let to = dial::minutes_at(d.x, d.y, self.dragged, tx.mods().shift);
        self.dragged = Some(to);
        self.set(Number::Length, to);
    }

    fn wheel(&mut self, n: Number, w: WheelEvent) -> bool {
        // With Shift held, a vertical wheel may arrive as a horizontal one.
        let by = match w.ticks.filter(|t| *t != 0.0) {
            Some(ticks) => ticks * WHEEL_STEP,
            None => w.unrouted_dy.unwrap_or(w.dy),
        };
        if by * self.scrolled < 0.0 {
            self.scrolled = 0.0;
        }
        self.scrolled += by;
        let steps = (self.scrolled / WHEEL_STEP).trunc();
        if steps != 0.0 {
            self.scrolled -= steps * WHEEL_STEP;
            self.step(n, steps as i32, w.mods.shift);
        }
        true
    }

    /// One step back: out of the password, the number being typed, the screen. Never the window.
    fn escape(&mut self, tx: &mut Tx) {
        tx.instant();
        let need = self.hub.core().need;
        if need.is_some() {
            self.act(Act::CancelPassword, tx);
        } else if self.editing.take().is_some() {
            tx.blur();
        } else if self.screen != Screen::Main {
            self.go(Screen::Main);
        } else {
            tx.blur();
        }
    }

    /// Shown while the pointer or the keyboard is on the clock.
    fn seconds(&self) -> bool {
        self.hovering || self.focused
    }
}

/// Keyboard actions take effect at once, without motion.
pub fn on_key(s: &mut Ui, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.ignore_keys.is_some_and(|t| t.elapsed() < SETTLE) {
        s.ignore_keys = Some(Instant::now());
        return true;
    }
    s.ignore_keys = None;
    match &ev.key {
        Key::Escape => {
            s.escape(tx);
            return true;
        }
        Key::Command('w') => {
            s.act(Act::Close, tx);
            return true;
        }
        Key::Command('q') => {
            s.act(Act::Quit, tx);
            return true;
        }
        _ => {}
    }
    let (phase, ending, last_minute, strict, need) = {
        let c = s.hub.core();
        (c.timer.phase, c.timer.ending, c.timer.last_minute(), c.config.strict, c.need)
    };
    if s.screen != Screen::Main || need.is_some() || ev.mods.cmd || ev.mods.alt || ev.mods.logo {
        return false;
    }
    let fine = ev.mods.shift;
    match (&ev.key, phase) {
        (Key::Text(d), Part::Idle) if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
            if s.editing.is_some() {
                // Typed before the field had the keyboard.
                s.number.insert(d);
            } else {
                s.edit(Number::Length, Some(d), tx);
            }
        }
        _ if tx.text_focused() => return false,
        (Key::Enter, Part::Idle) if s.editing.is_some() => s.commit(),
        (Key::Enter, Part::Idle | Part::Done) => s.act(Act::Start, tx),
        (Key::Up | Key::Right, Part::Idle) => s.step(Number::Length, 1, fine),
        (Key::Down | Key::Left, Part::Idle) => s.step(Number::Length, -1, fine),
        (Key::Text(k), Part::Work) if k.eq_ignore_ascii_case("e") && !strict && !ending && !last_minute => {
            s.act(Act::FinishEarly, tx);
        }
        (Key::Text(k), Part::Work | Part::Break) if k.eq_ignore_ascii_case("s") && !ending => s.act(Act::Stop, tx),
        _ => return false,
    }
    tx.instant();
    true
}

// ---- the main screen ----

fn number(s: &Ui, n: Number, shown: u32, font: TextStyle, size: (f32, f32), t: &Theme) -> El {
    let (w, h) = size;
    let (key, name, max) = match n {
        Number::Length => ("length", "Round length in minutes", MAX_LENGTH),
        Number::Break => ("break", "Break in minutes", MAX_BREAK),
    };
    if s.editing == Some(n) {
        return text_input(&s.number, font)
            .key("typing")
            .label(name)
            .size(w, h)
            .radius(6.0)
            .clip_rounded(6.0)
            .fill(t.fill)
            .align(Align::Center)
            .align_y(Align::Center)
            .color(t.text)
            .caret(t.text, t.select)
            .focus_ring(0.0, 0.0, t.text)
            .single_line()
            .max_len(3)
            .on_edit(|s: &mut Ui| &mut s.number)
            .on_submit(|s: &mut Ui, tx: &mut Tx| {
                s.commit();
                tx.blur();
            })
            .on_escape(|s: &mut Ui, tx: &mut Tx| s.escape(tx))
            .on_step(move |s: &mut Ui, by, tx: &mut Tx| {
                s.step(n, by, tx.mods().shift);
                s.edit(n, None, tx);
            })
            .on_focus_change(|s: &mut Ui, on, _: &mut Tx| {
                if !on {
                    s.commit();
                }
            });
    }
    pressable(row().key(key).size(w, h).center().radius(6.0).hover_fill(t.hover), name, t)
        .role("spinbutton")
        .range_value(f64::from(shown), if n == Number::Length { f64::from(MIN_LENGTH) } else { 1.0 }, f64::from(max))
        .cursor(Cursor::ResizeNs)
        .child(text(shown.to_string()).font(font).color(t.text).nowrap())
        .on_press(move |s: &mut Ui, tx: &mut Tx| s.edit(n, None, tx))
        .on_step(move |s: &mut Ui, by, tx: &mut Tx| s.step(n, by, tx.mods().shift))
        .on_wheel(move |s: &mut Ui, w: WheelEvent, _: &mut Tx| s.wheel(n, w))
}

fn pip(fill: Option<rune::Color>, t: &Theme) -> El {
    let dot = el().size(10.0, 10.0).radius(5.0);
    match fill {
        Some(c) => dot.fill(c),
        None => dot.border(1.5, t.ahead),
    }
}

/// How many rounds, as dots to press.
fn choose_rounds(rounds: u32, t: &Theme) -> El {
    let dots = (1..=8).map(|n| {
        let name = plural(n as usize, "round");
        let fill = (n <= rounds).then_some(t.ahead);
        pressable(row().key(format!("rounds-{n}")).size(24.0, 24.0).center().radius(7.0).hover_group(), name.clone(), t)
            .focus_ring(2.0, -1.0, t.text)
            .role("radio")
            .checked(n == rounds)
            .help(name)
            .help_above()
            .child(pip(fill, t).group_fill(t.text).group_border(t.text))
            .on_press(move |s: &mut Ui, tx: &mut Tx| s.act(Act::SetRounds(n), tx))
    });
    row().role("radiogroup").label("Rounds").mt(6.0).mb(2.0).children(dots)
}

fn rounds_so_far(core: &Core, t: &Theme) -> El {
    let timer = &core.timer;
    let now = (timer.phase == Part::Work).then(|| timer.current());
    let w = (320.0 / timer.plan.len().max(1) as f32).min(24.0);
    let dots = timer.plan.iter().enumerate().map(|(i, r)| {
        let fill = match r.state {
            _ if now == Some(i) => Some(t.accent),
            RoundState::Full => Some(t.text),
            RoundState::Ahead => Some(t.ahead),
            RoundState::Short => None,
        };
        row().size(w, 24.0).center().child(pip(fill, t))
    });
    let label = format!("{} of {} done", timer.done(), plural(timer.needed(), "round"));
    row().role("img").label(label).mt(6.0).mb(2.0).children(dots)
}

/// What is inside the dial, with one more line below it that doesn't move the rest.
fn middle(big: El, small: &str, below: Option<El>, t: &Theme) -> El {
    let c = col()
        .absolute(70.0, 82.0)
        .size(140.0, 116.0)
        .center()
        .child(big)
        .child(text(small).font(BODY).color(t.muted).mt(4.0).nowrap());
    match below {
        Some(b) => c.child(row().absolute(0.0, 103.0).size(140.0, 24.0).center().child(b)),
        None => c,
    }
}

fn sentence(parts: impl IntoIterator<Item = El>) -> El {
    row().h(28.0).mb(12.0).gap(5.0).items_center().children(parts)
}

/// The bar at the bottom of the window. Its buttons keep their places from screen to screen.
fn foot(start: El, end: Option<El>, t: &Theme) -> El {
    row()
        .w_full()
        .h(44.0)
        .px(8.0)
        .items_center()
        .justify_between()
        .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
        .child(start)
        .children(end)
}

fn settings_button(t: &Theme) -> El {
    icon_button("settings", &SLIDERS, "Settings", true, t, |s, _| s.go(Screen::Settings))
}

/// The dial, what is under it, and the two buttons at the bottom of the window.
fn page(core: &Core, parts: Vec<El>, t: &Theme) -> El {
    let running = core.timer.running();
    let sites = match (core.sites_on(), running) {
        (0, true) => "No sites blocked".into(),
        (0, false) => "Blocks no sites".into(),
        (n, true) => format!("{} blocked", plural(n, "site")),
        (n, false) => format!("Blocks {}", plural(n, "site")),
    };
    let sites = icon_button("sites", if running { &LOCK } else { &GLOBE }, &sites, true, t, |s, _| s.go(Screen::Sites));
    let main = col().w_full().grow(1.0).min_h(0.0).px(30.0).py(8.0).items_center().justify_center().children(parts);
    col().w_full().h_full().child(main).child(foot(sites, Some(settings_button(t)), t))
}

fn still_blocked(t: &Theme) -> El {
    let open = squared(button("leftover", "Open them", "", Look::Plain, t, |s, tx| s.act(Act::ClearLeftover, tx))).h(28.0);
    row().w_full().mb(10.0).gap(8.0).items_center().child(words("Sites are still blocked", t).grow(1.0)).child(open)
}

fn setup(s: &Ui, core: &Core, t: &Theme) -> Vec<El> {
    let shape = core.config.shape;
    let now = minute_of_day();
    let length = shape.first(now);
    let preset = core.preset_name().map_or_else(|| core.config.free_name(), str::to_owned);
    let presets = pressable(row().key("presets").h(22.0).px(6.0).gap(2.0).center().radius(6.0).hover_group().hover_fill(t.hover), "Presets", t)
        .a11y_value(preset.clone())
        .child(text(preset).font(SMALL).color(t.muted).group_color(t.text).max_w(100.0).truncate())
        .child(icon(&DOWN, 12.0).color(t.faint).group_color(t.text))
        .on_press(|s: &mut Ui, tx: &mut Tx| s.open_presets(tx));
    let big = number(s, Number::Length, length, CLOCK, (104.0, 62.0), t);
    let ring = Ring { left: length as f32, of: length as f32, fades: false };
    let dial = dial(ring, t.accent, true, t)
        .role("slider")
        .label("Round length")
        .a11y_value(plural(length as usize, "minute"))
        .range_value(f64::from(length), f64::from(MIN_LENGTH), f64::from(MAX_LENGTH))
        .focusable(true)
        .focus_ring(2.0, -2.0, t.text)
        .on_step(|s: &mut Ui, by, tx: &mut Tx| s.step(Number::Length, by, tx.mods().shift))
        .on_wheel(|s: &mut Ui, w: WheelEvent, _: &mut Tx| s.wheel(Number::Length, w))
        .on_drag(|s: &mut Ui, d: &mut Drag, tx: &mut Tx| s.drag(d, tx))
        .child(middle(big, &format!("min × {}", shape.rounds), Some(presets), t));
    let ends = Local::now() + Span::minutes(i64::from(shape.whole(now)));
    let rest = number(s, Number::Break, shape.break_min, STRONG, (26.0, 22.0), t);
    let rest = el().size(26.0, 22.0).child(rest).child(el().absolute(0.0, 21.0).size(26.0, 1.0).fill(t.ahead));
    let breaks = if shape.rounds > 2 { "min breaks" } else { "min break" };
    let mut parts = vec![
        dial,
        choose_rounds(shape.rounds, t),
        sentence([rest, words(breaks, t), dot(t), words(format!("ends {}", ends.format("%H:%M")), t)]),
    ];
    if let Some(e) = s.note.as_ref().or(core.error.as_ref()) {
        parts.push(problem(e, t).align(Align::Center).max_w_full().mb(10.0));
    }
    if core.leftover {
        parts.push(still_blocked(t));
    }
    let label = if core.busy { "Starting" } else { "Start" };
    parts.push(buttons([button("start", label, "↵", Look::Main, t, |s, tx| s.act(Act::Start, tx))]));
    parts
}

fn clock(s: &Ui, core: &Core, t: &Theme) -> El {
    let left = core.timer.left().ceil() as u64;
    let long = s.seconds() || left <= 60;
    let (shown, font) = if long {
        (format!("{}:{:02}", left / 60, left % 60), CLOCK_LONG)
    } else {
        (left.div_ceil(60).to_string(), CLOCK)
    };
    row()
        .key("clock")
        .role("timer")
        .label("Time left")
        .a11y_value(spoken(left))
        .h(62.0)
        .px(4.0)
        .center()
        .radius(6.0)
        .focusable(true)
        .focus_ring(2.0, 0.0, t.text)
        .on_hover_change(|s: &mut Ui, on, _: &mut Tx| s.hovering = on)
        .on_focus_change(|s: &mut Ui, on, _: &mut Tx| s.focused = on)
        .child(text(shown).font(font).color(t.text).nowrap())
}

/// `4 minutes 58 seconds`.
pub fn spoken(secs: u64) -> String {
    let (m, s) = (secs / 60, secs % 60);
    match (m, s) {
        (0, s) => plural(s as usize, "second"),
        (m, 0) => plural(m as usize, "minute"),
        (m, s) => format!("{} {}", plural(m as usize, "minute"), plural(s as usize, "second")),
    }
}

pub fn clock_at(secs: f64) -> String {
    (Local::now() + Span::seconds(secs as i64)).format("%H:%M").to_string()
}

fn unit(core: &Core) -> &'static str {
    if core.timer.left() <= 60.0 { "left" } else { "min left" }
}

fn working(s: &Ui, core: &Core, t: &Theme) -> Vec<El> {
    let timer = &core.timer;
    let ring = Ring { left: (timer.left() / 60.0) as f32, of: (timer.total / 60.0) as f32, fades: true };
    let next = if timer.ending {
        "stops when this round ends".into()
    } else {
        format!("{} at {}", if timer.on_last_round() { "done" } else { "break" }, clock_at(timer.left()))
    };
    let mut parts = vec![
        dial(ring, t.accent, false, t).child(middle(clock(s, core, t), unit(core), None, t)),
        rounds_so_far(core, t),
        sentence([words(format!("Round {} of {}", timer.number(), timer.needed()), t), dot(t), words(next, t)]),
    ];
    if let Some(e) = &core.error {
        parts.push(problem(e, t).align(Align::Center).max_w_full().mb(10.0));
    }
    let first = if timer.last_minute() {
        button("more", "5 more minutes", "", Look::Plain, t, |s, tx| s.act(Act::More, tx))
    } else {
        let look = if core.config.strict || timer.ending { Look::Off } else { Look::Plain };
        button("finish", "Finish", "E", look, t, |s, tx| s.act(Act::FinishEarly, tx))
    };
    let stop = if timer.ending {
        button("keep", "Keep going", "", Look::Plain, t, |s, tx| s.act(Act::KeepGoing, tx))
    } else {
        button("stop", "Stop", "S", Look::Plain, t, |s, tx| s.act(Act::Stop, tx))
    };
    parts.push(buttons([first, stop]));
    parts
}

/// A break the window was opened in front of.
fn resting(s: &Ui, core: &Core, t: &Theme) -> Vec<El> {
    let timer = &core.timer;
    let over = timer.break_over();
    let whole = (timer.total / 60.0) as f32;
    let ring = Ring { left: (timer.left() / 60.0) as f32, of: whole, fades: true };
    let inside = if over {
        text("Break over").font(TITLE).color(t.text).absolute(70.0, 82.0).size(140.0, 116.0).align(Align::Center).align_y(Align::Center)
    } else {
        middle(clock(s, core, t), unit(core), None, t)
    };
    let done = format!("{} of {} done", timer.done(), plural(timer.needed(), "round"));
    let mut line = vec![words(done, t)];
    if !over {
        line.extend([dot(t), words(format!("back at {}", clock_at(timer.left())), t)]);
    }
    let mut parts = vec![dial(ring, t.rest, false, t).child(inside), rounds_so_far(core, t), sentence(line)];
    if let Some(e) = &core.error {
        parts.push(problem(e, t).align(Align::Center).max_w_full().mb(10.0));
    }
    parts.push(if over {
        let next = format!("Start round {}", timer.number());
        buttons([
            button("next", &next, "", Look::Main, t, |s, tx| s.act(Act::NextRound, tx)),
            button("stop", "Stop", "S", Look::Plain, t, |s, tx| s.act(Act::Stop, tx)),
        ])
    } else {
        let more = button("more", "5 more minutes", "", Look::Plain, t, |s, tx| s.act(Act::More, tx));
        let next = button("next", "Skip break", "", Look::Plain, t, |s, tx| s.act(Act::NextRound, tx));
        let stop = button("stop", "Stop", "S", Look::Plain, t, |s, tx| s.act(Act::Stop, tx));
        row().key("buttons").w_full().gap(8.0).child(more.grow(1.3)).child(next.grow(1.0)).child(stop.grow(0.9))
    });
    parts
}

fn finished(core: &Core, t: &Theme) -> El {
    let mut what = format!(
        "{} of focus in {}.",
        plural(core.timer.focus_minutes() as usize, "minute"),
        plural(core.timer.done(), "round")
    );
    if core.sites_on() > 0 && !core.leftover {
        what += " Your sites are open again.";
    }
    let mut c = col()
        .w_full()
        .h_full()
        .px(30.0)
        .items_center()
        .justify_center()
        .child(text("Session finished").font(TITLE).color(t.text).live_region(LiveRegion::Polite))
        .child(text(what).font(BODY).color(t.muted).wrap().align(Align::Center).w_full().mt(4.0).mb(16.0));
    if let Some(e) = &core.error {
        c = c.child(problem(e, t).align(Align::Center).max_w_full().mb(10.0));
    }
    if core.leftover {
        c = c.child(still_blocked(t));
    }
    c.child(buttons([
        squared(button("change", "Change setup", "", Look::Plain, t, |s, tx| s.act(Act::NewSession, tx))),
        squared(button("start", "Go again", "↵", Look::Main, t, |s, tx| s.act(Act::Start, tx))),
    ]))
}

// ---- the other screens ----

fn screen(title: &str, end: Option<El>, fixed: Vec<El>, list: Vec<El>, t: &Theme) -> El {
    let head = row().w_full().h(44.0).px(20.0).items_center().child(text(title).font(HEADING).color(t.text).role("heading"));
    let back = icon_button("back", &BACK, "Back", true, t, |s, tx| s.escape(tx));
    let list = col().key("list").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(col().w_full().shrink_by(0.0).px(12.0).pb(12.0).children(list));
    col().w_full().h_full().child(head).child(col().w_full().px(12.0).children(fixed)).child(list).child(foot(back, end, t))
}

/// A field with a button that does the same as Return.
fn entry(input: El, id: &'static str, label: &str, t: &Theme, go: fn(&mut Ui, &mut Tx)) -> El {
    let input = input
        .single_line()
        .on_submit(move |s: &mut Ui, tx: &mut Tx| go(s, tx))
        .on_escape(|s: &mut Ui, tx: &mut Tx| s.escape(tx));
    row().w_full().gap(8.0).mb(8.0).child(field(input, t)).child(squared(button(id, label, "", Look::Plain, t, go)))
}

fn sites_screen(s: &Ui, core: &Core, t: &Theme) -> El {
    let input = text_input(&s.site, PROSE).key("site").label("Add a site").placeholder("Add a site", t.faint).on_edit(|s: &mut Ui| {
        s.note = None;
        &mut s.site
    });
    let mut fixed = vec![entry(input, "add", "Add", t, Ui::add_site)];
    if let Some(e) = s.note.as_ref().or(core.error.as_ref()) {
        fixed.push(problem(e, t).px(8.0).mb(8.0));
    }
    let running = core.timer.running();
    let list = if core.config.sites.is_empty() {
        let none = "No sites yet. Rounds works as a plain timer until you add one.";
        vec![text(none).font(SMALL).color(t.muted).wrap().px(8.0)]
    } else {
        core.config.sites.iter().enumerate().map(|(i, site)| site_line(i, site, running, t)).collect()
    };
    screen("Blocked sites", Some(settings_button(t)), fixed, list, t)
}

fn site_line(i: usize, site: &Site, running: bool, t: &Theme) -> El {
    let domain = &site.domain;
    let name = text(domain).font(PROSE).color(if site.on { t.text } else { t.faint }).truncate().grow(1.0).min_w(0.0);
    let mut r = line().key(domain.clone()).child(name);
    if !running {
        r = r.child(icon_button("remove", &CROSS, &format!("Remove {domain}"), false, t, move |s, _| s.remove_site(i)));
    }
    let toggle = pressable(el().key("toggle").radius(6.0), format!("Block {domain}"), t).role("switch").checked(site.on).child(switch(site.on, t));
    r.child(if running && site.on {
        toggle.disabled(true).help("Locked until the session ends")
    } else {
        toggle.on_press(move |s: &mut Ui, tx: &mut Tx| {
            s.note = None;
            s.act(Act::ToggleSite(i), tx);
        })
    })
}

fn describe(shape: Shape) -> String {
    let length = match shape.length {
        Length::Minutes(m) => m.to_string(),
        Length::Taper => "55 to 25".into(),
    };
    format!("{} × {length} min, {} min breaks", shape.rounds, shape.break_min)
}

fn presets_screen(s: &Ui, core: &Core, t: &Theme) -> El {
    let picked = core.matching_preset();
    let mut fixed = Vec::new();
    if picked.is_none() {
        // The current setup, as a row whose name can be typed over.
        let input = text_input(&s.name, STRONG)
            .key("name")
            .label("Name for this setup")
            .placeholder(core.config.free_name(), t.faint)
            .max_len(24)
            .single_line()
            .on_edit(|s: &mut Ui| {
                s.note = None;
                &mut s.name
            })
            .on_submit(|s: &mut Ui, _: &mut Tx| s.save_preset())
            .on_escape(|s: &mut Ui, tx: &mut Tx| s.escape(tx));
        let shape = text(describe(core.config.shape)).font(SMALL).color(t.muted).nowrap();
        let named = !s.name.text.trim().is_empty();
        let save = squared(button("save", "Save", "", if named { Look::Plain } else { Look::Off }, t, |s, _| s.save_preset()));
        fixed.push(row().w_full().gap(8.0).mb(8.0).child(field(input, t).fill(t.fill_hi).px(8.0).gap(10.0).child(shape)).child(save));
        if let Some(e) = &s.note {
            fixed.push(problem(e, t).px(8.0).mb(8.0));
        }
    }
    let any_own = !core.config.presets.is_empty();
    let own = core.config.presets.iter().map(|p| (p.name.as_str(), p.shape));
    let list = BUILT_IN.iter().copied().chain(own).enumerate().map(|(i, (name, shape))| {
        let on = picked == Some(i);
        let mut main = pressable(row().key("use").grow(1.0).shrink().min_w(0.0).h(36.0).gap(10.0).items_center(), name, t)
            .focus_ring(2.0, 0.0, t.text)
            .role("radio")
            .checked(on)
            .description(describe(shape))
            .child(text(name).font(if on { STRONG } else { BODY }).color(t.text).truncate())
            .child(text(describe(shape)).font(SMALL).color(t.muted).grow(1.0).align(Align::End).nowrap());
        main = main.on_press(move |s: &mut Ui, tx: &mut Tx| {
            s.act(Act::UsePreset(i), tx);
            s.go(Screen::Main);
        });
        let line = line().key(format!("preset-{i}")).pr(if any_own { 4.0 } else { 8.0 }).gap(4.0);
        let line = if on { line.fill(t.fill_hi) } else { line.hover_fill(t.hover) }.child(main);
        match i.checked_sub(BUILT_IN.len()) {
            Some(n) => {
                let name = format!("Delete {name}");
                line.child(icon_button("delete", &CROSS, &name, false, t, move |s, tx| s.delete_preset(n, tx)))
            }
            // Keeps the columns straight.
            None if any_own => line.child(el().w(28.0)),
            None => line,
        }
    });
    screen("Presets", None, fixed, list.collect(), t)
}

const HELPER: &str = "Installs a small helper. Any program running as you could then block or unblock sites without a password.";

fn settings_screen(core: &Core, t: &Theme) -> El {
    let c = &core.config;
    let running = core.timer.running();
    let mut list = vec![
        setting("auto", "Start the next round after a break", "", c.auto_start, false, t, |s, tx| s.act(Act::FlipAuto, tx)),
        setting("strict", "Finish the round before stopping", "", c.strict, running, t, |s, tx| s.act(Act::FlipStrict, tx)),
        setting("sound", "Play sounds", "", c.sound, false, t, |s, tx| s.act(Act::FlipSound, tx)),
    ];
    if CAN_SKIP_PROMPTS {
        let off = running || core.busy;
        list.push(setting("helper", "Block without a password", HELPER, core.helper, off, t, |s, tx| s.act(Act::FlipHelper, tx)));
    }
    if let Some(e) = &core.error {
        list.push(problem(e, t).px(8.0).mt(8.0));
    }
    screen("Settings", None, Vec::new(), list, t)
}

fn password_screen(s: &Ui, core: &Core, need: Need, t: &Theme) -> El {
    let sites = plural(core.sites_on(), "site");
    let why = match need {
        Need::Start | Need::Block => format!("To block {sites} until the session ends."),
        Need::InstallHelper => format!("To install the helper. {}", &HELPER["Installs a small helper. ".len()..]),
        Need::RemoveHelper => "To remove the helper.".into(),
        Need::ClearLeftover => "To open the sites that are still blocked.".into(),
    };
    let input = secret_input(&s.password, BODY)
        .key("password")
        .label("Password")
        .on_secret_edit(|s: &mut Ui| &mut s.password)
        .on_submit(|s: &mut Ui, _: &mut Tx| s.give_password())
        .on_escape(|s: &mut Ui, tx: &mut Tx| s.escape(tx));
    let mut parts = vec![text(why).font(BODY).color(t.muted).wrap().px(8.0).mb(12.0), row().w_full().mb(8.0).child(field(input, t))];
    if let Some(e) = &core.error {
        parts.push(problem(e, t).px(8.0).mb(8.0));
    }
    if !matches!(need, Need::InstallHelper | Need::RemoveHelper) {
        parts.push(setting("remember", "Don’t ask again", HELPER, core.remember, core.busy, t, |s, tx| s.act(Act::FlipRemember, tx)).mb(8.0));
    }
    let go = if core.busy { "Checking" } else { "Continue" };
    parts.push(
        buttons([
            squared(button("cancel", "Cancel", "", Look::Plain, t, |s, tx| s.act(Act::CancelPassword, tx))),
            squared(button("continue", go, "↵", Look::Main, t, |s, _| s.give_password())),
        ])
        .mt(8.0),
    );
    screen("Enter your password", None, Vec::new(), parts, t)
}

// ---- the window ----

pub fn theme(cx: &mut Cx<Ui>) -> Theme {
    let t = Theme::new(dark(cx.system_dark()) && !(cfg!(debug_assertions) && std::env::var_os("ROUNDS_LIGHT").is_some()));
    cx.press_cursor(Cursor::Pointer);
    cx.keyboard_focus_only();
    cx.press_on_return();
    cx.no_focus_rescue();
    cx.foreground(t.text);
    t
}

pub fn window(s: &Ui, cx: &mut Cx<Ui>) -> El {
    let t = theme(cx);
    let root = el().w_full().h_full().fill(t.base);
    let core = s.hub.core();
    if core.dimmed() {
        // Under the break, so it leaves the middle of the screen to it.
        return root;
    }
    let (key, content) = match (core.need, s.screen, core.timer.phase) {
        (Some(need), ..) => ("password-screen", password_screen(s, &core, need, &t)),
        (_, Screen::Sites, _) => ("sites-screen", sites_screen(s, &core, &t)),
        (_, Screen::Settings, _) => ("settings-screen", settings_screen(&core, &t)),
        // Presets can't change a session that is running.
        (_, Screen::Presets, Part::Idle) => ("presets-screen", presets_screen(s, &core, &t)),
        (_, _, Part::Idle) => ("setup", page(&core, setup(s, &core, &t), &t)),
        (_, _, Part::Work) => ("working", page(&core, working(s, &core, &t), &t)),
        (_, _, Part::Break) => ("resting", page(&core, resting(s, &core, &t), &t)),
        (_, _, Part::Done) => ("finished", finished(&core, &t)),
    };
    // Screens change at once. Only a break makes the page fade, together with everything else.
    let page = col()
        .key(key)
        .w_full()
        .h_full()
        .child(content.animated_changes())
        .transition(Transition::opacity())
        .transition_motion(Anim::INSTANT, Curve::tween(BREAK_ENTER, EASE));
    root.instant_changes().child(page)
}
