//! Which display to appear on. Wayland doesn't say which one is in use, so Hyprland is asked.
//! Elsewhere the notice follows the pointer and the break goes to the main display.

use rune::{Display, DisplayTarget};
use std::sync::Mutex;

/// The list from the last time a display came or went; before that, the one read at launch.
static CHANGED: Mutex<Option<Vec<Display>>> = Mutex::new(None);

pub fn changed(all: &[Display]) {
    *CHANGED.lock().unwrap() = Some(all.to_vec());
}

/// Every display, the one in use first. Only the UI thread can read the list.
pub fn focused_first() -> Vec<DisplayTarget> {
    let mut all = CHANGED.lock().unwrap().clone().unwrap_or_else(rune::displays);
    if all.len() > 1 {
        let focused = hyprland_focused();
        // false sorts before true: the focused one, then the primary, then the rest.
        all.sort_by_key(|d| (focused.is_none() || d.name != focused, !d.primary));
    }
    all.into_iter().map(|d| d.id.map_or(DisplayTarget::Primary, DisplayTarget::Id)).collect()
}

/// Where the notice appears.
pub fn for_notice() -> DisplayTarget {
    let wayland = cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some();
    if wayland { focused_first().into_iter().next().unwrap_or_default() } else { DisplayTarget::UnderPointer }
}

#[cfg(not(target_os = "linux"))]
fn hyprland_focused() -> Option<String> {
    None
}

#[cfg(target_os = "linux")]
fn hyprland_focused() -> Option<String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::Duration;

    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let socket = dir.join("hypr").join(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?).join(".socket.sock");
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(200))).ok()?;
    stream.write_all(b"j/monitors").ok()?;
    let mut json = String::new();
    stream.read_to_string(&mut json).ok()?;
    focused_name(&json)
}

#[cfg(target_os = "linux")]
fn focused_name(json: &str) -> Option<String> {
    let monitors: serde_json::Value = serde_json::from_str(json).ok()?;
    let focused = monitors.as_array()?.iter().find(|m| m["focused"] == true)?;
    Some(focused["name"].as_str()?.to_owned())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn finds_the_focused_monitor() {
        let json = r#"[{"name":"DP-1","focused":false},{"name":"HDMI-A-1","focused":true}]"#;
        assert_eq!(super::focused_name(json).as_deref(), Some("HDMI-A-1"));
        assert_eq!(super::focused_name("unknown request"), None);
    }
}
