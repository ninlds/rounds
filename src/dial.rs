//! The dial: 90 ticks, one for each minute, and a knob that sets how many are used.

use crate::theme::{MARK, Theme};
use crate::timer::{MAX_LENGTH, MIN_LENGTH};
use rune::{Align, Color, Cursor, El, LineCap, Shape, el, text};

pub const SIZE: f32 = 280.0;
const MID: f32 = SIZE / 2.0;
const KNOB_AT: f32 = 122.0;
/// Presses nearer the centre than this are meant for the number, not the ring.
const HOLE: f32 = 84.0;
const RADIANS_A_MINUTE: f32 = std::f32::consts::TAU / MAX_LENGTH as f32;

/// What the ring shows, in minutes.
#[derive(Clone, Copy)]
pub struct Ring {
    pub left: f32,
    /// The whole round, of which `left` is still to come.
    pub of: f32,
    /// The last tick fades as its minute runs out.
    pub fades: bool,
}

fn at(minutes: f32, radius: f32) -> [f32; 2] {
    let a = minutes * RADIANS_A_MINUTE;
    [MID + radius * a.sin(), MID - radius * a.cos()]
}

pub fn dial(ring: Ring, ink: Color, knob: bool, t: &Theme) -> El {
    let mut ticks = Shape::with_capacity(MAX_LENGTH as usize);
    for i in 0..MAX_LENGTH {
        let n = i as f32;
        let mut color = if n < ring.of { t.ahead } else { t.fill_top };
        if n < ring.left {
            let part = if ring.fades { (ring.left - n).min(1.0) } else { 1.0 };
            color = if part < 1.0 { ink.alpha(0.35 + 0.65 * part) } else { ink };
        }
        let end = if i % 5 == 0 { 131.0 } else { 128.0 };
        ticks = ticks.line(at(n + 0.5, end), at(n + 0.5, 113.0), 2.4, LineCap::Round, color);
    }
    let marks = (0..MAX_LENGTH).step_by(15).map(|m| {
        let [x, y] = at(m as f32, 99.0);
        text(m.to_string()).key(format!("m{m}")).font(MARK).color(t.faint).align(Align::Center).w(30.0).absolute(x - 15.0, y - 7.0).a11y_hidden()
    });
    let mut dial = el().key("dial").size(SIZE, SIZE).radius(MID).child(el().key("ticks").size(SIZE, SIZE).absolute(0.0, 0.0).shape(ticks)).children(marks);
    if knob {
        let [x, y] = at(ring.left, KNOB_AT);
        let ring = el().key("knob").absolute(x - 12.0, y - 12.0).size(24.0, 24.0).radius(12.0).fill(t.base).cursor(Cursor::Grab);
        dial = dial.child(ring.child(el().absolute(4.0, 4.0).size(16.0, 16.0).radius(8.0).fill(t.text)));
    }
    dial
}

/// Whether a press here takes hold of the ring.
pub fn on_ring(x: f32, y: f32) -> bool {
    (x - MID).hypot(y - MID) >= HOLE
}

/// The minutes under the pointer. `from` is where the drag was, so it can't jump across the top
/// from one end to the other.
pub fn minutes_at(x: f32, y: f32, from: Option<u32>, fine: bool) -> u32 {
    let mut minutes = (x - MID).atan2(MID - y).rem_euclid(std::f32::consts::TAU) / RADIANS_A_MINUTE;
    match from {
        Some(65..) if minutes < 25.0 => minutes = MAX_LENGTH as f32,
        Some(..25) if minutes > 65.0 => minutes = MIN_LENGTH as f32,
        _ => {}
    }
    let step = if fine { 1.0 } else { 5.0 };
    ((minutes / step).round() * step).clamp(MIN_LENGTH as f32, MAX_LENGTH as f32) as u32
}

/// One step up or down: to the next multiple of 5, or by a minute.
pub fn stepped(from: u32, by: i32, fine: bool) -> u32 {
    let (from, by) = (from as i32, by as i64);
    let to = if fine {
        i64::from(from) + by
    } else if by > 0 {
        i64::from(from / 5 * 5) + 5 * by
    } else {
        i64::from((from + 4) / 5 * 5) + 5 * by
    };
    to.clamp(i64::from(MIN_LENGTH), i64::from(MAX_LENGTH)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_sets_the_minutes() {
        let point = |m| at(m, 120.0);
        for (m, fine, want) in [(23.4, false, 25), (23.4, true, 23), (22.4, false, 20), (45.0, false, 45), (1.0, false, 5), (89.9, false, 90)] {
            let [x, y] = point(m);
            assert_eq!(minutes_at(x, y, None, fine), want, "{m}");
        }
    }

    #[test]
    fn dragging_stops_at_both_ends() {
        let [x, y] = at(3.0, 120.0);
        assert_eq!(minutes_at(x, y, Some(90), false), 90);
        let [x, y] = at(88.0, 120.0);
        assert_eq!(minutes_at(x, y, Some(5), false), 5);
        assert!(on_ring(x, y) && !on_ring(MID, MID + 40.0));
    }

    #[test]
    fn steps_land_on_fives() {
        assert_eq!([stepped(25, 1, false), stepped(27, 1, false), stepped(27, -1, false), stepped(27, -1, true)], [30, 30, 25, 26]);
        assert_eq!([stepped(5, -1, false), stepped(90, 1, true), stepped(90, 10, false)], [5, 90, 90]);
    }
}
