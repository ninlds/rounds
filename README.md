# Rounds

Rounds is a small, native, cross-platform focus timer built in Rust with [Rune](https://github.com/anomalyco/rune), for Linux (Wayland and X11), macOS and Windows. It lives in the system tray, blocks distracting sites while you work, and dims the screen when it's time for a break.

It has been tested on Linux with Hyprland. X11, macOS and Windows builds are untested so far.

Turn the dial to how long you want to work, pick how many rounds and how long to rest, then press Start. Your sites stay blocked through every round and break, and open by themselves after the last one.

![Rounds](assets/screenshot.png)

## Install

Requires Rust `1.100.1` (pinned in `rust-toolchain.toml`). On Linux, you also need the `libxkbcommon` and `wayland` runtime libraries (for example, `pacman -S libxkbcommon wayland` on Arch). Sound uses PulseAudio or ALSA.

```sh
git clone https://github.com/ninlds/rounds.git
cd rounds
cargo install --locked --path .
```

Or run it directly without installing:

```sh
cargo run --release
```

To try it without blocking anything, let it edit a copy of your `hosts` file. This also makes each minute pass in a second:

```sh
cp /etc/hosts /tmp/hosts
ROUNDS_HOSTS_FILE=/tmp/hosts ROUNDS_SPEED=60 cargo run --release
```

Rounds opens as a small window in the center of the screen. Closing it leaves the app and your session running in the tray; to end both, use Quit in the tray menu. Running `rounds` again shows or hides the window, and `rounds --tray` starts it hidden. On Hyprland, for example:

```ini
exec-once = rounds --tray
bind = SUPER, P, exec, rounds
```

Rounds modifies your system `hosts` file, so it asks for permission when a session starts: your password on Linux and macOS, the usual administrator prompt on Windows. On Linux and macOS, you can optionally install a small helper from the app to skip the prompt; any program running as you can then block or unblock sites without a password.

To uninstall, first switch off "Block without a password" in Settings if you turned it on, which removes the helper. Then quit Rounds and run `cargo uninstall rounds`. Your settings and history stay until you delete them.

## Features

- **A dial for the time:** Drag it, scroll, use the arrow keys, or click the number and type. It moves in steps of 5 minutes, or 1 with `Shift`, from 5 to 90. While you work it empties.
- **Rounds and breaks:** Up to eight rounds, with breaks of 1 to 30 minutes. Pick a preset (Classic, Long, Gentle, Tapering) or change the numbers and save your own: a new setup is called Custom until you name it.
- **Dimmed breaks:** Every display dims but stays readable, and a small card in the center counts down the break. The keyboard stays free, so you can finish the sentence you were typing.
- **Finish, or take 5 more minutes:** Finish starts the break right away, but the round doesn't count and another is added. In the last minute of a round, or during the break, you can take 5 more minutes; the round still counts once. If the window is hidden, a small notice in the corner offers them.
- **System-level blocking:** Adds one marked block to the `hosts` file and leaves the rest of the file alone, including a block from Cage if you use it. `www.` and companion subdomains are included (`old.reddit.com`, `youtu.be`, `twitter.com`, etc.). Browsers that use their own DNS over HTTPS can bypass it.
- **Sites open again on their own:** When the session ends, or if Rounds quits or crashes. After a power cut, it opens them the next time it starts, or offers to if that needs your permission. If they ever can't be opened, say because the disk is full, it tells you and lets you try again.
- **Locked while you work:** During a session you can add sites, but not remove them or switch them off. Stop ends the session at once, or waits for the end of the round if you turn that on.
- **System tray:** The icon is a ring that starts full and empties as time runs out, with the time left and quick actions in its menu.
- **Quiet sounds:** Three short chimes for a break, the next round and the end of the session.
- **A few settings:** Whether the next round starts by itself after a break, whether Stop waits for the end of the round, sounds, and blocking without a password. They are kept in `~/.config/rounds/config.json` on Linux, and next to the history on macOS and Windows.
- **Dark and light themes,** with `Enter` to start, `E` to finish the round, `S` to stop and `Esc` to go back.

## Your history

Rounds writes down every session on your computer and sends it nowhere. The file is only readable by you:

| System | File |
|---|---|
| Linux | `~/.local/share/rounds/history.jsonl` (or under `$XDG_DATA_HOME`) |
| macOS | `~/Library/Application Support/Rounds/history.jsonl` |
| Windows | `%APPDATA%\Rounds\history.jsonl` |

It is [JSON Lines](https://jsonlines.org): one event per line, oldest first, only ever added to.

```json
{"v":1,"at":"2026-12-29T14:30:00.412-03:00","event":"round_ended","session":"20261229T170500.398Z","counted":true,"extra":false,"outcome":"full","planned_s":1500,"round":1,"worked_s":1500}
```

Every line has `v` (the format's version), `at` (local time with its UTC offset) and `event`. Lines from a session share its `session`. Lengths ending in `_s` are seconds, and in `_min` minutes.

| Event | Also has |
|---|---|
| `session_started` | `rounds_min`, `break_min`, `preset`, `sites`, `strict`, `auto_start`, `app` |
| `round_started` | `round`, `planned_s`, `extra` (it is "5 more minutes" taken during a break) |
| `round_ended` | the same, `worked_s`, `counted`, `outcome`: `full`, `finished_early`, `stopped` or `interrupted` |
| `round_extended` | `round`, `by_s`: 5 more minutes taken in the last minute. The round's `planned_s` in `round_ended` includes them |
| `break_started` | `after_round`, `planned_s` |
| `break_ended` | the same, `taken_s`, `outcome`: `full`, `skipped`, `postponed`, `stopped` or `interrupted` |
| `session_ended` | `started_at`, `rounds_planned`, `rounds_counted`, `focus_s`, `break_s`, `outcome`: `done`, `stopped` or `interrupted` |
| `site_added`, `site_removed`, `site_on`, `site_off` | `site` |
| `setting_changed` | `setting`, `value` |

`interrupted` means Rounds was closed, killed or lost power. After a crash, the session is closed the next time Rounds starts, accurate to about 15 seconds. Time asleep counts towards a round, as it does in the timer.

Minutes of focus per day, with [jq](https://jqlang.org):

```sh
jq -rs 'map(select(.event=="round_ended")) | group_by(.at[:10])[] | "\(.[0].at[:10])  \(map(.worked_s)|add/60|round) min"' ~/.local/share/rounds/history.jsonl
```

## License

[MIT](LICENSE). The [Inter](https://rsms.me/inter/) typeface in `assets/fonts` has its own license, the [SIL Open Font License](assets/fonts/Inter-LICENSE.txt).
