//! The rules of a session, with no clock, screen or network of its own.
//!
//! A session is a number of full rounds with a break between them. Finishing a round early starts
//! the break but doesn't count, so another round is added. Asking for more minutes, in the last
//! minute of a round or on the break after it, delays the break; the round still counts once.

use serde::{Deserialize, Serialize};

/// Extra time granted by [`Timer::more`].
pub const EXTRA_SECS: u32 = 300;
pub const MAX_ROUNDS: u32 = 8;
pub const MIN_LENGTH: u32 = 5;
pub const MAX_LENGTH: u32 = 90;
pub const MAX_BREAK: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Length {
    Minutes(u32),
    /// 55 minutes before 10:00, 45 before noon and 25 after, following the clock.
    Taper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shape {
    pub rounds: u32,
    pub length: Length,
    pub break_min: u32,
}

impl Shape {
    pub const fn new(rounds: u32, length: Length, break_min: u32) -> Self {
        Self { rounds, length, break_min }
    }

    /// Values a hand-edited config file could hold, brought back into range.
    pub fn sane(self) -> Self {
        Self {
            rounds: self.rounds.clamp(1, MAX_ROUNDS),
            length: match self.length {
                Length::Minutes(m) => Length::Minutes(m.clamp(MIN_LENGTH, MAX_LENGTH)),
                Length::Taper => Length::Taper,
            },
            break_min: self.break_min.clamp(1, MAX_BREAK),
        }
    }

    pub fn set_length(&mut self, minutes: u32) {
        self.length = Length::Minutes(minutes.clamp(MIN_LENGTH, MAX_LENGTH));
    }

    pub fn set_rounds(&mut self, rounds: u32) {
        self.rounds = rounds.clamp(1, MAX_ROUNDS);
    }

    pub fn set_break(&mut self, minutes: u32) {
        self.break_min = minutes.clamp(1, MAX_BREAK);
    }

    /// How long the first round is.
    pub fn first(&self, minute_of_day: u32) -> u32 {
        self.plan(minute_of_day).first().map_or(MIN_LENGTH, |r| r.minutes)
    }

    /// Every round and the breaks between them.
    pub fn whole(&self, minute_of_day: u32) -> u32 {
        self.plan(minute_of_day).iter().map(|r| r.minutes).sum::<u32>() + self.rounds.saturating_sub(1) * self.break_min
    }

    /// The rounds this shape makes when it starts `minute_of_day` minutes after midnight.
    pub fn plan(&self, minute_of_day: u32) -> Vec<Round> {
        let mut at = minute_of_day;
        (0..self.rounds)
            .map(|_| {
                let minutes = match self.length {
                    Length::Minutes(m) => m,
                    Length::Taper => match (at / 60) % 24 {
                        0..10 => 55,
                        10..12 => 45,
                        _ => 25,
                    },
                };
                at += minutes + self.break_min;
                Round { minutes, state: RoundState::Ahead }
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundState {
    Ahead,
    Full,
    /// Finished early: shown, but not counted.
    Short,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Round {
    pub minutes: u32,
    pub state: RoundState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Work,
    Break,
    Done,
}

/// What just happened, for the sound, the windows and the site blocking to follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    RoundStarted,
    BreakStarted,
    /// The round under way got [`EXTRA_SECS`] more.
    Extended,
    /// The break ran out and the next round waits to be started.
    BreakOver,
    Done,
    Stopped,
}

#[derive(Clone, Debug)]
pub struct Timer {
    pub phase: Phase,
    pub plan: Vec<Round>,
    pub index: usize,
    pub elapsed: f64,
    pub total: f64,
    pub break_min: u32,
    /// Working through "5 more minutes" after a round that already counted.
    pub extra: bool,
    /// Strict stop: the session ends when this round does.
    pub ending: bool,
    /// Seconds worked in this session.
    worked: f64,
}

impl Default for Timer {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            plan: Vec::new(),
            index: 0,
            elapsed: 0.0,
            total: 0.0,
            break_min: 5,
            extra: false,
            ending: false,
            worked: 0.0,
        }
    }
}

impl Timer {
    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Work | Phase::Break)
    }

    pub fn left(&self) -> f64 {
        (self.total - self.elapsed).max(0.0)
    }

    pub fn progress(&self) -> f64 {
        if self.total > 0.0 { (self.elapsed / self.total).clamp(0.0, 1.0) } else { 0.0 }
    }

    pub fn break_over(&self) -> bool {
        self.phase == Phase::Break && self.elapsed >= self.total
    }

    pub fn done(&self) -> usize {
        self.plan.iter().filter(|r| r.state == RoundState::Full).count()
    }

    /// Full rounds this session needs.
    pub fn needed(&self) -> usize {
        self.plan.iter().filter(|r| r.state != RoundState::Short).count()
    }

    /// Position in the plan of the round being worked on, or of the next one during a break.
    pub fn current(&self) -> usize {
        self.index - usize::from(self.extra && self.index > 0)
    }

    /// Which of the full rounds that is, counting from 1.
    pub fn number(&self) -> usize {
        let counted = self.plan.get(self.current()).is_some_and(|r| r.state == RoundState::Full);
        self.done() + usize::from(!counted)
    }

    /// The last minute of a round, when it can still be made longer.
    pub fn last_minute(&self) -> bool {
        self.phase == Phase::Work && !self.ending && self.left() <= 60.0
    }

    pub fn on_last_round(&self) -> bool {
        !self.extra && self.index + 1 == self.plan.len()
    }

    /// Minutes worked, for the closing summary.
    pub fn focus_minutes(&self) -> u32 {
        (self.worked / 60.0).round() as u32
    }

    pub fn start(&mut self, shape: Shape, minute_of_day: u32) -> Option<Event> {
        if self.running() {
            return None;
        }
        *self = Self { plan: shape.plan(minute_of_day), break_min: shape.break_min, ..Self::default() };
        self.begin_round()
    }

    fn begin_round(&mut self) -> Option<Event> {
        let round = self.plan.get(self.index)?;
        self.total = f64::from(round.minutes) * 60.0;
        self.phase = Phase::Work;
        self.elapsed = 0.0;
        (self.extra, self.ending) = (false, false);
        Some(Event::RoundStarted)
    }

    fn begin_break(&mut self) -> Option<Event> {
        self.phase = Phase::Break;
        self.elapsed = 0.0;
        self.total = f64::from(self.break_min) * 60.0;
        (self.extra, self.ending) = (false, false);
        Some(Event::BreakStarted)
    }

    /// The round's time is up.
    fn bell(&mut self) -> Option<Event> {
        if !self.extra {
            self.plan[self.index].state = RoundState::Full;
            self.index += 1;
        }
        if self.index >= self.plan.len() {
            self.phase = Phase::Done;
            (self.extra, self.ending) = (false, false);
            Some(Event::Done)
        } else if self.ending {
            self.quit()
        } else {
            self.begin_break()
        }
    }

    /// Moves time on by `secs`.
    pub fn tick(&mut self, secs: f64, auto_start: bool) -> Option<Event> {
        if !self.running() || self.break_over() || secs <= 0.0 {
            return None;
        }
        if self.phase == Phase::Work {
            self.worked += secs.min(self.left());
        }
        self.elapsed += secs;
        if self.elapsed < self.total {
            return None;
        }
        match self.phase {
            Phase::Work => self.bell(),
            _ if auto_start => self.begin_round(),
            _ => {
                self.elapsed = self.total;
                Some(Event::BreakOver)
            }
        }
    }

    pub fn finish_early(&mut self, strict: bool) -> Option<Event> {
        if self.phase != Phase::Work || strict || self.ending {
            return None;
        }
        if !self.extra {
            let round = &mut self.plan[self.index];
            let full = round.minutes;
            round.state = RoundState::Short;
            round.minutes = ((self.elapsed / 60.0).round() as u32).max(1);
            self.plan.push(Round { minutes: full, state: RoundState::Ahead });
            self.index += 1;
        }
        self.begin_break()
    }

    /// Makes a round longer in its last minute, or goes back to work from a break.
    pub fn more(&mut self) -> Option<Event> {
        if self.last_minute() {
            self.total += f64::from(EXTRA_SECS);
            if !self.extra {
                self.plan[self.index].minutes += EXTRA_SECS / 60;
            }
            return Some(Event::Extended);
        }
        if self.phase != Phase::Break {
            return None;
        }
        self.phase = Phase::Work;
        self.elapsed = 0.0;
        self.total = f64::from(EXTRA_SECS);
        self.extra = true;
        Some(Event::RoundStarted)
    }

    /// Skips the rest of the break, or starts the round once the break is over.
    pub fn next_round(&mut self) -> Option<Event> {
        if self.phase == Phase::Break { self.begin_round() } else { None }
    }

    /// Ends the session at once; in strict mode a running round is finished first.
    pub fn stop(&mut self, strict: bool) -> Option<Event> {
        match self.phase {
            Phase::Work if strict => {
                self.ending = true;
                None
            }
            Phase::Work | Phase::Break => self.quit(),
            _ => None,
        }
    }

    pub fn keep_going(&mut self) {
        self.ending = false;
    }

    fn quit(&mut self) -> Option<Event> {
        *self = Self::default();
        Some(Event::Stopped)
    }

    /// Leaves the closing summary.
    pub fn reset(&mut self) {
        if self.phase == Phase::Done {
            *self = Self::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASSIC: Shape = Shape::new(4, Length::Minutes(25), 5);

    fn started(shape: Shape) -> Timer {
        let mut t = Timer::default();
        assert_eq!(t.start(shape, 9 * 60), Some(Event::RoundStarted));
        t
    }

    #[test]
    fn a_session_is_every_round_with_a_break_between() {
        let mut t = started(CLASSIC);
        for round in 1..=4 {
            assert_eq!(t.phase, Phase::Work);
            assert_eq!(t.tick(24.0 * 60.0, true), None);
            let ev = t.tick(60.0, true);
            assert_eq!(t.done(), round);
            if round == 4 {
                assert_eq!(ev, Some(Event::Done));
            } else {
                assert_eq!(ev, Some(Event::BreakStarted));
                assert_eq!(t.tick(300.0, true), Some(Event::RoundStarted));
            }
        }
        assert_eq!((t.phase, t.focus_minutes()), (Phase::Done, 100));
    }

    #[test]
    fn finishing_early_adds_a_round_instead_of_counting() {
        let mut t = started(CLASSIC);
        t.tick(300.0, true);
        assert_eq!(t.finish_early(false), Some(Event::BreakStarted));
        assert_eq!((t.done(), t.needed(), t.plan.len()), (0, 4, 5));
        assert_eq!((t.plan[0].minutes, t.focus_minutes(), t.number()), (5, 5, 1));
    }

    #[test]
    fn more_minutes_delay_the_break_and_count_once() {
        let mut t = started(CLASSIC);
        t.tick(1500.0, true);
        assert_eq!(t.more(), Some(Event::RoundStarted));
        assert_eq!((t.left(), t.done(), t.number(), t.current()), (300.0, 1, 1, 0));
        assert_eq!(t.tick(300.0, true), Some(Event::BreakStarted));
        assert_eq!((t.done(), t.needed(), t.number(), t.focus_minutes()), (1, 4, 2, 30));
    }

    #[test]
    fn a_round_can_be_extended_only_in_its_last_minute() {
        let mut t = started(CLASSIC);
        t.tick(1439.0, true);
        assert_eq!(t.more(), None);
        t.tick(1.0, true);
        assert_eq!(t.more(), Some(Event::Extended));
        assert_eq!((t.left(), t.total, t.plan[0].minutes), (360.0, 1800.0, 30));
        assert_eq!(t.more(), None, "no longer the last minute");
        t.tick(330.0, true);
        assert_eq!(t.more(), Some(Event::Extended));
        assert_eq!(t.tick(330.0, true), Some(Event::BreakStarted));
        assert_eq!((t.done(), t.needed(), t.focus_minutes()), (1, 4, 35));
    }

    #[test]
    fn stopping_is_immediate_from_a_round_and_a_break() {
        let mut t = started(CLASSIC);
        assert_eq!(t.stop(false), Some(Event::Stopped));
        assert_eq!((t.phase, t.stop(false)), (Phase::Idle, None));
        let mut t = started(CLASSIC);
        t.tick(1500.0, true);
        assert_eq!(t.stop(true), Some(Event::Stopped), "strict only protects a round");
    }

    #[test]
    fn strict_waits_for_the_round_to_end() {
        let mut t = started(CLASSIC);
        assert_eq!(t.finish_early(true), None);
        assert_eq!(t.stop(true), None);
        t.keep_going();
        assert_eq!(t.tick(1500.0, true), Some(Event::BreakStarted));
        t.next_round();
        t.stop(true);
        assert!(t.ending);
        t.tick(1450.0, true);
        assert_eq!(t.more(), None, "it is about to stop");
        assert_eq!(t.tick(50.0, true), Some(Event::Stopped));
    }

    #[test]
    fn a_break_can_wait_for_you() {
        let mut t = started(CLASSIC);
        t.tick(1500.0, false);
        assert_eq!(t.tick(300.0, false), Some(Event::BreakOver));
        assert!(t.break_over());
        assert_eq!(t.tick(9999.0, false), None);
        assert_eq!(t.next_round(), Some(Event::RoundStarted));
    }

    #[test]
    fn waking_from_sleep_ends_one_phase_not_several() {
        let mut t = started(CLASSIC);
        assert_eq!(t.tick(8.0 * 3600.0, true), Some(Event::BreakStarted));
        assert_eq!((t.done(), t.left(), t.focus_minutes()), (1, 300.0, 25));
    }

    #[test]
    fn taper_follows_the_clock() {
        let plan = Shape::new(6, Length::Taper, 5).plan(9 * 60);
        assert_eq!(plan.iter().map(|r| r.minutes).collect::<Vec<_>>(), [55, 45, 45, 45, 25, 25]);
    }

    #[test]
    fn values_stay_in_range() {
        let mut s = CLASSIC;
        s.set_length(2);
        s.set_rounds(12);
        s.set_break(0);
        assert_eq!(s, Shape::new(8, Length::Minutes(5), 1));
        assert_eq!(Shape::new(0, Length::Minutes(9999), 0).sane(), Shape::new(1, Length::Minutes(90), 1));
        assert_eq!((CLASSIC.whole(9 * 60), CLASSIC.first(9 * 60)), (115, 25));
    }
}
