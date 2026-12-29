//! What appears over other windows: the break, and the notice that one is near.

use crate::core::{Act, Core};
use crate::hub::{BREAK_ENTER, BREAK_EXIT, NOTICE_EXIT};
use crate::parts::*;
use crate::theme::*;
use crate::ui::{Ui, clock_at, spoken, theme};
use rune::{Curve, Cx, El, Shadow, Transition, Tx, col, el, row, text};

pub const NOTICE: (f32, f32) = (440.0, 140.0);
const CARD_W: f32 = 440.0;

fn shadow(alpha: f32) -> Shadow {
    Shadow { x: 0.0, y: 16.0, blur: 40.0, spread: 0.0, color: rune::Color::srgb_u8(0, 0, 0).alpha(alpha), inset: false }
}

fn slowly(e: El) -> El {
    e.transition(Transition::opacity()).transition_motion(Curve::tween(BREAK_ENTER, EASE), Curve::tween(BREAK_EXIT.as_secs_f32(), OUT))
}

fn veil_layer(t: &Theme) -> El {
    slowly(el().key("veil").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(t.veil))
}

/// Dims a display the break card isn't on.
pub fn veil(s: &Ui, cx: &mut Cx<Ui>) -> El {
    let t = theme(cx);
    let root = el().w_full().h_full();
    if s.visible { root.child(veil_layer(&t)) } else { root }
}

fn card_button(id: &'static str, label: &str, act: Act, t: &Theme, c: &Card) -> El {
    pressable(row().key(id).h(32.0).px(12.0).center().radius(8.0).fill(c.button).hover_fill(c.button_hi), label, t)
        .press_scale(0.97)
        .child(text(label).font(STRONG).color(c.text).nowrap())
        .on_press(move |s: &mut Ui, tx: &mut Tx| s.act(act.clone(), tx))
}

fn break_card(core: &Core, t: &Theme) -> El {
    let c = card();
    let timer = &core.timer;
    let over = timer.break_over();
    let (gone, left) = if over {
        ("Break over".into(), String::new())
    } else {
        (spoken(timer.elapsed as u64), format!("-{}", spoken(timer.left().ceil() as u64)))
    };
    let bar = row().w_full().h(4.0).radius(2.0).fill(c.track).clip_rounded(2.0);
    let bar = bar.child(el().h_full().w_frac(timer.progress() as f32).fill(c.text));
    let times = row()
        .w_full()
        .mt(8.0)
        .justify_between()
        .child(text(gone).font(STRONG).color(c.text).nowrap())
        .child(text(left).font(STRONG).color(c.text).nowrap().role("timer"));
    let actions = row().mt(14.0).mb(12.0).gap(8.0);
    let actions = if over {
        actions.child(card_button("next", &format!("Start round {}", timer.number()), Act::NextRound, t, &c))
    } else {
        actions
            .child(card_button("more", "5 more minutes", Act::More, t, &c))
            .child(card_button("next", "Skip break", Act::NextRound, t, &c))
    };
    let mut done = format!("{} of {} done", timer.done(), plural(timer.needed(), "round"));
    if !over {
        done += &format!(", back at {}", clock_at(timer.left()));
    }
    let quiet = |words: String| text(words).font(SMALL).color(c.quiet).nowrap();
    let stop = pressable(row().key("stop").h(24.0).px(4.0).ml(-4.0).items_center().radius(4.0).hover_fill(c.hover), "Stop session", t)
        .child(text("Stop session").font(SMALL_STRONG).color(c.text).nowrap())
        .on_press(|s: &mut Ui, tx: &mut Tx| s.act(Act::Stop, tx));
    col()
        .key("card")
        .label("Break")
        .w(CARD_W)
        .px(18.0)
        .pt(16.0)
        .pb(10.0)
        .items_center()
        .radius(12.0)
        .fill(c.base)
        .border(0.5, c.edge)
        .box_shadow(shadow(0.35))
        .child(bar)
        .child(times)
        .child(actions)
        .child(row().h(24.0).gap(4.0).items_center().child(quiet(done)).child(quiet("·".into()).a11y_hidden()).child(stop))
}

pub fn break_screen(s: &Ui, cx: &mut Cx<Ui>) -> El {
    let t = theme(cx);
    let root = row().w_full().h_full().center();
    if !s.visible {
        return root;
    }
    let core = s.hub.core();
    root.child(veil_layer(&t)).child(slowly(break_card(&core, &t)))
}

/// A break, or the end, is less than a minute away and the window isn't there to say so.
pub fn notice(s: &Ui, cx: &mut Cx<Ui>) -> El {
    let t = theme(cx);
    let root = el().w_full().h_full();
    if !s.visible {
        return root;
    }
    let core = s.hub.core();
    let left = core.timer.left().ceil() as u64;
    let what = if core.timer.on_last_round() { "Last round ends in" } else { "Break in" };
    let more = squared(button("more", "5 more minutes", "", Look::Plain, &t, |s, tx| s.act(Act::More, tx)));
    let words = row()
        .gap(4.0)
        .items_center()
        .child(text(what).font(BODY).color(t.text).nowrap())
        .child(text(format!("{}:{:02}", left / 60, left % 60)).font(HEADING).color(t.text).nowrap().role("timer"));
    root.child(
        row()
            .key("notice")
            .pin(None, Some(10.0), Some(10.0), None)
            .pl(16.0)
            .pr(8.0)
            .py(8.0)
            .gap(16.0)
            .items_center()
            .radius(14.0)
            .fill(t.base)
            .border(0.5, t.ring)
            .box_shadow(shadow(t.shadow))
            .hit()
            .child(words)
            .child(more)
            .transition(Transition::opacity())
            .transition_motion(Curve::tween(0.3, OUT), Curve::tween(NOTICE_EXIT.as_secs_f32(), OUT)),
    )
}
