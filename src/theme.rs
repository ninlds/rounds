//! Colours, type and motion. Solid surfaces only.

use rune::tok::{Family, TextStyle};
use rune::{Color, Curve, Easing};
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "linux")]
static LIGHT: AtomicBool = AtomicBool::new(false);

/// macOS and Windows always have a preference, and Rune follows it.
#[cfg(not(target_os = "linux"))]
pub fn read_preference(_changed: impl FnOnce() + Send + 'static) {}

/// Dark unless the desktop asks for light. "No preference" is common on Hyprland and means dark
/// here, so the portal is asked directly. Read in the background each time
/// something opens or gets the keyboard; `changed` runs if the answer is a new one.
#[cfg(target_os = "linux")]
pub fn read_preference(changed: impl FnOnce() + Send + 'static) {
    std::thread::spawn(|| {
        let out = std::process::Command::new("busctl")
            .args(["--user", "--json=short", "--timeout=2", "call"])
            .args(["org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop"])
            .args(["org.freedesktop.portal.Settings", "ReadOne", "ss"])
            .args(["org.freedesktop.appearance", "color-scheme"])
            .output();
        if let Ok(out) = out {
            let light = is_light(&String::from_utf8_lossy(&out.stdout));
            if LIGHT.swap(light, Ordering::Relaxed) != light {
                changed();
            }
        }
    });
}

#[cfg(target_os = "linux")]
fn is_light(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json).is_ok_and(|v| v["data"][0]["data"] == 2)
}

#[cfg(target_os = "linux")]
pub fn dark(_system: bool) -> bool {
    !LIGHT.load(Ordering::Relaxed)
}

#[cfg(not(target_os = "linux"))]
pub fn dark(system: bool) -> bool {
    system
}

pub struct Theme {
    pub base: Color,
    /// Fills, from the quietest.
    pub fill: Color,
    pub fill_hi: Color,
    pub fill_top: Color,
    /// Time and rounds still ahead.
    pub ahead: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub line: Color,
    pub ring: Color,
    pub hover: Color,
    pub main: Color,
    pub main_hi: Color,
    pub on_main: Color,
    pub keycap: Color,
    /// Only for the time left.
    pub accent: Color,
    /// The time left of a break.
    pub rest: Color,
    pub select: Color,
    pub veil: Color,
    pub shadow: f32,
}

const fn hex(v: u32) -> [u8; 3] {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

fn c(v: u32) -> Color {
    let [r, g, b] = hex(v);
    Color::srgb_u8(r, g, b)
}

fn white(alpha: f32) -> Color {
    c(0xffffff).alpha(alpha)
}

fn black(alpha: f32) -> Color {
    c(0x000000).alpha(alpha)
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                base: c(0x161616),
                fill: c(0x242424),
                fill_hi: c(0x2e2e2e),
                fill_top: c(0x3a3a3a),
                ahead: c(0x747474),
                text: c(0xfafafa),
                muted: c(0xaeaeae),
                faint: c(0x8a8a8a),
                line: white(0.09),
                ring: white(0.16),
                hover: white(0.06),
                main: c(0x5c5c5c),
                main_hi: c(0x676767),
                on_main: c(0xffffff),
                keycap: white(0.16),
                accent: c(0xf2a154),
                rest: c(0xd6dcd9),
                select: white(0.2),
                veil: black(0.62),
                shadow: 0.4,
            }
        } else {
            Self {
                base: c(0xffffff),
                fill: c(0xf4f4f4),
                fill_hi: c(0xececec),
                fill_top: c(0xdedede),
                ahead: c(0x8c8c8c),
                text: c(0x161616),
                muted: c(0x5c5c5c),
                faint: c(0x6e6e6e),
                line: black(0.09),
                ring: black(0.14),
                hover: black(0.04),
                main: c(0x242424),
                main_hi: c(0x333333),
                on_main: c(0xffffff),
                keycap: white(0.16),
                accent: c(0xc4620c),
                rest: c(0x4c5753),
                select: black(0.14),
                veil: black(0.42),
                shadow: 0.16,
            }
        }
    }
}

/// The break card, dark in both themes.
pub struct Card {
    pub base: Color,
    pub edge: Color,
    pub track: Color,
    pub text: Color,
    pub quiet: Color,
    pub button: Color,
    pub button_hi: Color,
    pub hover: Color,
}

pub fn card() -> Card {
    Card {
        base: c(0x333333),
        edge: white(0.18),
        track: c(0x6e6e6e),
        text: c(0xfafafa),
        quiet: c(0xbdbdbd),
        button: c(0x5c5c5c),
        button_hi: c(0x6a6a6a),
        hover: white(0.12),
    }
}

/// The one font Rounds brings along: Inter, with every weight in one file.
pub static FONTS: &[&[u8]] = &[include_bytes!("../assets/fonts/InterVariable.ttf")];

/// Digits of equal width, so nothing shifts as the seconds pass.
const fn style(size: f32, weight: f32, line: f32) -> TextStyle {
    TextStyle::new(size, weight).family(Family::Named("Inter")).lh(line).tracking(-0.04).features("'tnum' 1")
}

pub const BODY: TextStyle = style(13.0, 440.0, 20.0);
/// For addresses and errors: with equal digits come wide hyphens.
pub const PROSE: TextStyle = BODY.features("");
pub const STRONG: TextStyle = style(13.0, 530.0, 20.0);
pub const HEADING: TextStyle = style(13.0, 700.0, 20.0);
pub const SMALL: TextStyle = style(12.0, 440.0, 16.0);
pub const SMALL_PROSE: TextStyle = SMALL.features("");
pub const SMALL_STRONG: TextStyle = style(12.0, 530.0, 20.0);
pub const KEYCAP: TextStyle = style(11.0, 530.0, 16.0);
pub const MARK: TextStyle = style(11.0, 440.0, 14.0);
pub const TITLE: TextStyle = style(20.0, 560.0, 26.0).tracking(-0.3);
pub const CLOCK: TextStyle = style(60.0, 460.0, 60.0).tracking(-2.6);
/// The clock with its seconds.
pub const CLOCK_LONG: TextStyle = style(42.0, 460.0, 60.0).tracking(-2.6);

pub const OUT: Easing = Easing::cubic(0.23, 1.0, 0.32, 1.0);
/// CSS `ease`, for the slow dimming.
pub const EASE: Easing = Easing::cubic(0.25, 0.1, 0.25, 1.0);
pub const PRESS: Curve = Curve::tween(0.14, OUT);

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn only_an_explicit_light_preference_is_light() {
        let reply = |n| format!(r#"{{"type":"v","data":[{{"type":"u","data":{n}}}]}}"#);
        assert!(super::is_light(&reply(2)));
        assert!(!super::is_light(&reply(0)) && !super::is_light(&reply(1)) && !super::is_light(""));
    }
}
