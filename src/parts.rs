//! The small pieces every screen is made of.

use crate::theme::*;
use crate::ui::Ui;
use rune::{Color, El, Icon, LiveRegion, Spring, Tx, col, el, icon, row, text};

pub fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("{n} {word}") } else { format!("{n} {word}s") }
}

pub fn pressable(e: El, name: impl Into<String>, t: &Theme) -> El {
    e.role("button").label(name).focusable(true).focus_ring(2.0, 2.0, t.text).press_motion(PRESS, PRESS)
}

fn keycap(key: &str, fill: Color, ink: Color) -> El {
    row().min_w(18.0).h(16.0).px(5.0).center().radius(4.0).fill(fill).child(text(key).font(KEYCAP).color(ink)).a11y_hidden()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Main,
    Plain,
    /// Plain, and does nothing for now.
    Off,
}

/// `key` is the keyboard shortcut to show, if it has one.
pub fn button(id: &'static str, label: &str, key: &str, look: Look, t: &Theme, press: impl Fn(&mut Ui, &mut Tx) + 'static) -> El {
    let (fill, hover, ink) = if look == Look::Main { (t.main, t.main_hi, t.on_main) } else { (t.fill, t.fill_hi, t.text) };
    let mut b = pressable(row().key(id).h(36.0).px(10.0).gap(8.0).center().radius(18.0).fill(fill), label, t)
        .child(text(label).font(STRONG).color(ink).nowrap());
    if !key.is_empty() {
        let (cap, on_cap) = if look == Look::Main { (t.keycap, t.on_main) } else { (t.hover, t.muted) };
        b = b.child(keycap(key, cap, on_cap));
    }
    if look == Look::Off { b.disabled(true).opacity(0.45) } else { b.hover_fill(hover).press_scale(0.97).on_press(press) }
}

/// The same button with square corners, next to a field or under a sentence.
pub fn squared(b: El) -> El {
    b.radius(8.0).px(12.0)
}

pub fn buttons(items: impl IntoIterator<Item = El>) -> El {
    row().key("buttons").w_full().gap(8.0).children(items.into_iter().map(|b| b.grow(1.0)))
}

/// A 28-point icon button. `filled` ones are visible at rest.
pub fn icon_button(id: &'static str, glyph: &'static Icon, name: &str, filled: bool, t: &Theme, press: impl Fn(&mut Ui, &mut Tx) + 'static) -> El {
    let b = row().key(id).size(28.0, 28.0).center().radius(7.0).hover_group();
    let b = if filled { b.fill(t.fill).hover_fill(t.fill_top) } else { b.hover_fill(t.hover) };
    pressable(b, name, t)
        .help(name)
        .press_scale(0.92)
        .child(icon(glyph, 16.0).color(t.muted).group_color(t.text))
        .on_press(press)
}

pub fn switch(on: bool, t: &Theme) -> El {
    let quick = Spring::new(0.15, 0.0);
    el().size(30.0, 18.0).radius(6.0).fill(if on { t.text } else { t.ahead }).motion(quick).child(
        el().key("knob").absolute(if on { 14.0 } else { 2.0 }, 2.0).size(14.0, 14.0).radius(4.0).fill(t.base).motion(quick),
    )
}

/// A row of a list or of the settings.
pub fn line() -> El {
    row().w_full().min_h(36.0).pl(8.0).pr(4.0).gap(10.0).items_center().radius(8.0)
}

/// A line that is one switch. `note` explains what it does.
pub fn setting(id: &'static str, label: &str, note: &str, on: bool, off: bool, t: &Theme, press: impl Fn(&mut Ui, &mut Tx) + 'static) -> El {
    let mut words = col().grow(1.0).shrink().min_w(0.0).child(text(label).font(BODY).color(t.text));
    if !note.is_empty() {
        words = words.child(text(note).font(SMALL).color(t.muted).wrap().mt(2.0));
    }
    let r = pressable(line().key(id).py(8.0), label, t).focus_ring(2.0, -2.0, t.text).role("switch").checked(on).disabled(off);
    let r = r.child(words).child(switch(on, t).opacity(if off { 0.45 } else { 1.0 }));
    if off { r } else { r.on_press(press) }
}

/// The box around a text field.
pub fn field(input: El, t: &Theme) -> El {
    row().grow(1.0).shrink().min_w(0.0).h(36.0).px(12.0).items_center().radius(8.0).fill(t.fill).focus_within_ring(2.0, -2.0, t.ahead).child(
        input.grow(1.0).shrink().min_w(0.0).color(t.text).caret(t.text, t.select).focus_ring(0.0, 0.0, t.text),
    )
}

pub fn problem(words: &str, t: &Theme) -> El {
    text(words).key("problem").font(SMALL_PROSE).color(t.text).wrap().live_region(LiveRegion::Assertive)
}

pub fn dot(t: &Theme) -> El {
    text("·").font(BODY).color(t.muted).a11y_hidden()
}

pub fn words(label: impl Into<String>, t: &Theme) -> El {
    text(label.into()).font(BODY).color(t.muted).nowrap()
}
