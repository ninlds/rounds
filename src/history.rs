//! A record of every session, in `history.jsonl` where each system keeps an app's data: one JSON
//! object per line, only ever added to. README.md describes the lines.
//!
//! A small checkpoint next to it says how far the running session is. If Rounds is killed or the
//! power goes, the next start uses it to close that session in the history.

use chrono::{DateTime, Local, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

/// Raised when a line changes in a way that would confuse something reading the old ones.
const VERSION: u32 = 1;
const CHECKPOINT_EVERY: Duration = Duration::from_secs(15);

/// Local time with its offset, so a line says both when it was and what the clock on the wall read.
fn stamp(at: DateTime<Local>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, false)
}

#[derive(Serialize)]
struct Line<'a> {
    v: u32,
    at: &'a str,
    event: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<&'a str>,
    #[serde(flatten)]
    data: Value,
}

fn line(at: &str, event: &str, session: Option<&str>, data: Value) -> String {
    let line = Line { v: VERSION, at, event, session, data };
    serde_json::to_string(&line).expect("a line is plain JSON")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Round,
    Break,
}

/// A round or a break under way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub kind: Kind,
    /// The round, or the one the break comes after, counting from 1.
    pub round: usize,
    /// "5 more minutes" of a round that already counted.
    pub extra: bool,
    pub planned_s: u64,
    pub elapsed_s: u64,
}

/// The session under way, and everything needed to close it after a crash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Live {
    session: String,
    started_at: String,
    /// When this was last known to be true.
    at: String,
    rounds_planned: usize,
    rounds_counted: usize,
    focus_s: u64,
    break_s: u64,
    part: Option<Part>,
}

impl Live {
    fn end_part(&mut self, at: &str, outcome: &str) -> Option<String> {
        let p = self.part.take()?;
        let (event, data) = match p.kind {
            Kind::Round => {
                let counted = outcome == "full" && !p.extra;
                self.focus_s += p.elapsed_s;
                self.rounds_counted += usize::from(counted);
                let data = json!({
                    "round": p.round, "extra": p.extra, "outcome": outcome, "counted": counted,
                    "planned_s": p.planned_s, "worked_s": p.elapsed_s,
                });
                ("round_ended", data)
            }
            Kind::Break => {
                self.break_s += p.elapsed_s;
                let data = json!({
                    "after_round": p.round, "outcome": outcome,
                    "planned_s": p.planned_s, "taken_s": p.elapsed_s,
                });
                ("break_ended", data)
            }
        };
        Some(line(at, event, Some(&self.session), data))
    }

    /// Counts a part whose last line was written, though the checkpoint never heard of it.
    fn ended_by(&mut self, line: &Value) {
        let Some(part) = self.part.take() else { return };
        let secs = |name: &str| line[name].as_u64().unwrap_or(0);
        match part.kind {
            Kind::Round => {
                self.focus_s += secs("worked_s");
                self.rounds_counted += usize::from(line["counted"] == true);
            }
            Kind::Break => self.break_s += secs("taken_s"),
        }
        if let Some(at) = line["at"].as_str() {
            self.at = at.to_owned();
        }
    }

    fn end(&self, at: &str, outcome: &str) -> String {
        let data = json!({
            "outcome": outcome, "started_at": self.started_at,
            "rounds_planned": self.rounds_planned, "rounds_counted": self.rounds_counted,
            "focus_s": self.focus_s, "break_s": self.break_s,
        });
        line(at, "session_ended", Some(&self.session), data)
    }
}

enum Job {
    Add(String),
    Checkpoint(Option<Live>),
    Flush(Sender<()>),
}

/// Records nothing until it is given a file.
#[derive(Default)]
pub struct History {
    live: Option<Live>,
    writer: Option<Sender<Job>>,
    checked: Option<Instant>,
    #[cfg(test)]
    pub lines: Vec<Value>,
}

impl History {
    pub fn default_path() -> Option<PathBuf> {
        let dir = |var: &str| std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute());
        let base = if cfg!(windows) {
            dir("APPDATA")?.join("Rounds")
        } else if cfg!(target_os = "macos") {
            dir("HOME")?.join("Library/Application Support/Rounds")
        } else {
            dir("XDG_DATA_HOME").or_else(|| Some(dir("HOME")?.join(".local/share")))?.join("rounds")
        };
        Some(base.join("history.jsonl"))
    }

    /// Closes a session that was cut short last time, then writes on a thread of its own, so a slow
    /// disk never holds up the clock or the windows.
    pub fn open(path: PathBuf) -> Self {
        if let Err(e) = recover(&path) {
            eprintln!("rounds: couldn't recover the last session in {}: {e}", path.display());
        }
        let (tx, jobs) = channel();
        std::thread::spawn(move || {
            for job in jobs {
                let done = match job {
                    Job::Add(line) => add(&path, &line),
                    Job::Checkpoint(live) => checkpoint(&path, live.as_ref()),
                    Job::Flush(done) => {
                        let _ = done.send(());
                        Ok(())
                    }
                };
                if let Err(e) = done {
                    eprintln!("rounds: couldn't write {}: {e}", path.display());
                }
            }
        });
        Self { writer: Some(tx), ..Self::default() }
    }

    fn send(&self, job: Job) {
        if let Some(writer) = &self.writer {
            let _ = writer.send(job);
        }
    }

    fn push(&mut self, line: String) {
        #[cfg(test)]
        self.lines.push(serde_json::from_str(&line).unwrap());
        self.send(Job::Add(line));
    }

    fn save_checkpoint(&mut self) {
        self.checked = Some(Instant::now());
        self.send(Job::Checkpoint(self.live.clone()));
    }

    /// Something that happened, in the session under way if there is one.
    pub fn note(&mut self, event: &str, data: Value) {
        let line = line(&stamp(Local::now()), event, self.live.as_ref().map(|l| l.session.as_str()), data);
        self.push(line);
    }

    pub fn session_started(&mut self, rounds: usize, data: Value) {
        let now = Local::now();
        self.live = Some(Live {
            session: now.with_timezone(&Utc).format("%Y%m%dT%H%M%S%.3fZ").to_string(),
            started_at: stamp(now),
            at: stamp(now),
            rounds_planned: rounds,
            rounds_counted: 0,
            focus_s: 0,
            break_s: 0,
            part: None,
        });
        self.note("session_started", data);
    }

    pub fn part_started(&mut self, part: Part) {
        let Some(live) = &mut self.live else { return };
        live.at = stamp(Local::now());
        live.part = Some(part.clone());
        match part.kind {
            Kind::Round => self.note(
                "round_started",
                json!({ "round": part.round, "extra": part.extra, "planned_s": part.planned_s }),
            ),
            Kind::Break => {
                self.note("break_started", json!({ "after_round": part.round, "planned_s": part.planned_s }));
            }
        }
        self.save_checkpoint();
    }

    /// The round under way was given `secs` more.
    pub fn extended(&mut self, elapsed: f64, secs: u64) {
        self.progress(elapsed);
        let Some(part) = self.live.as_mut().and_then(|l| l.part.as_mut()) else { return };
        part.planned_s += secs;
        let round = part.round;
        self.note("round_extended", json!({ "round": round, "by_s": secs }));
        self.save_checkpoint();
    }

    /// Does nothing if the part has already ended, as a break has while the next round waits.
    pub fn part_ended(&mut self, elapsed: f64, outcome: &str) {
        self.progress(elapsed);
        let at = stamp(Local::now());
        if let Some(line) = self.live.as_mut().and_then(|l| l.end_part(&at, outcome)) {
            self.push(line);
            self.save_checkpoint();
        }
    }

    pub fn session_ended(&mut self, outcome: &str) {
        if let Some(live) = self.live.take() {
            self.push(live.end(&stamp(Local::now()), outcome));
            self.save_checkpoint();
        }
    }

    fn progress(&mut self, elapsed: f64) {
        if let Some(live) = &mut self.live {
            live.at = stamp(Local::now());
            if let Some(part) = &mut live.part {
                part.elapsed_s = elapsed.round() as u64;
            }
        }
    }

    /// Called on every tick; writes the checkpoint now and then.
    pub fn ticked(&mut self, elapsed: f64) {
        if self.live.is_some() && self.checked.is_none_or(|t| t.elapsed() >= CHECKPOINT_EVERY) {
            self.progress(elapsed);
            self.save_checkpoint();
        }
    }

    /// Waits until everything so far is on disk.
    pub fn flush(&self) {
        let (tx, done) = channel();
        self.send(Job::Flush(tx));
        let _ = done.recv_timeout(Duration::from_secs(3));
    }
}

fn checkpoint_path(history: &Path) -> PathBuf {
    history.with_file_name("running.json")
}

/// Which sites someone blocks and when they work is nobody else's business.
pub fn private() -> OpenOptions {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

fn make_dir(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), std::fs::create_dir_all)
}

fn add(path: &Path, line: &str) -> io::Result<()> {
    make_dir(path)?;
    let mut file: File = private().create(true).read(true).append(true).open(path)?;
    // A power cut can leave half a line. Keep it from spoiling this one.
    let mut last = *b"\n";
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
    }
    let start = if last == *b"\n" { "" } else { "\n" };
    file.write_all(format!("{start}{line}\n").as_bytes())?;
    file.sync_data()
}

fn checkpoint(history: &Path, live: Option<&Live>) -> io::Result<()> {
    let path = checkpoint_path(history);
    let Some(live) = live else {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    };
    make_dir(&path)?;
    let tmp = path.with_extension("json.new");
    let mut file = private().create(true).write(true).truncate(true).open(&tmp)?;
    file.write_all(&serde_json::to_vec(live)?)?;
    file.sync_data()?;
    std::fs::rename(tmp, path)
}

/// Ends the session a checkpoint was left for, at the last moment it was known to be running.
fn recover(history: &Path) -> io::Result<()> {
    let text = match std::fs::read_to_string(checkpoint_path(history)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        text => text?,
    };
    if let Ok(mut live) = serde_json::from_str::<Live>(&text) {
        // The last line may have been written just before the checkpoint could follow.
        let written = std::fs::read(history).unwrap_or_default();
        let last = written.rsplit(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Value>(l).ok()).find(|l| {
            let event = l["event"].as_str().unwrap_or_default();
            l["session"] == live.session.as_str() && (event.ends_with("_started") || event.ends_with("_ended"))
        });
        let event = last.as_ref().and_then(|l| l["event"].as_str()).unwrap_or_default();
        if event != "session_ended" {
            if let ("round_ended" | "break_ended", Some(line)) = (event, &last) {
                live.ended_by(line);
            }
            let at = live.at.clone();
            if let Some(line) = live.end_part(&at, "interrupted") {
                add(history, &line)?;
            }
            add(history, &live.end(&at, "interrupted"))?;
        }
    }
    checkpoint(history, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        crate::test_dir(&format!("history-{name}")).join("history.jsonl")
    }

    fn read(path: &Path) -> Vec<Value> {
        let text = std::fs::read_to_string(path).unwrap();
        text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    fn round(n: usize) -> Part {
        Part { kind: Kind::Round, round: n, extra: false, planned_s: 1500, elapsed_s: 0 }
    }

    #[test]
    fn a_killed_session_is_closed_on_the_next_start() {
        let path = temp("killed");
        let mut h = History::open(path.clone());
        h.session_started(4, json!({}));
        h.part_started(round(1));
        h.checked = None;
        h.ticked(840.4);
        h.flush();
        let running = checkpoint_path(&path);
        let known: Live = serde_json::from_str(&std::fs::read_to_string(&running).unwrap()).unwrap();
        drop(h);

        History::open(path.clone()).flush();
        let lines = read(&path);
        let events: Vec<_> = lines.iter().map(|l| l["event"].as_str().unwrap()).collect();
        assert_eq!(events, ["session_started", "round_started", "round_ended", "session_ended"]);
        assert_eq!((&lines[2]["worked_s"], &lines[2]["outcome"]), (&json!(840), &json!("interrupted")));
        assert_eq!((&lines[3]["focus_s"], &lines[3]["at"]), (&json!(840), &json!(known.at)));
        assert!(!running.exists());

        History::open(path.clone()).flush();
        assert_eq!(read(&path).len(), 4, "closed once");
    }

    #[test]
    fn a_round_that_was_already_written_is_not_written_twice() {
        let path = temp("twice");
        let mut h = History::open(path.clone());
        h.session_started(4, json!({}));
        h.part_started(round(1));
        h.flush();
        let before = std::fs::read(checkpoint_path(&path)).unwrap();
        h.part_ended(1500.0, "full");
        h.note("site_added", json!({ "site": "a.com" }));
        h.flush();
        drop(h);
        std::fs::write(checkpoint_path(&path), before).unwrap();
        History::open(path.clone()).flush();
        let lines = read(&path);
        let events: Vec<_> = lines.iter().map(|l| l["event"].as_str().unwrap()).collect();
        assert_eq!(events, ["session_started", "round_started", "round_ended", "site_added", "session_ended"]);
        assert_eq!((&lines[4]["focus_s"], &lines[4]["rounds_counted"]), (&json!(1500), &json!(1)));
        assert_eq!(lines[4]["at"], lines[2]["at"]);
    }

    #[test]
    fn an_extension_survives_a_crash() {
        let path = temp("extended");
        let mut h = History::open(path.clone());
        h.session_started(4, json!({}));
        h.part_started(round(1));
        h.extended(1450.0, 300);
        h.flush();
        drop(h);
        History::open(path.clone()).flush();
        let lines = read(&path);
        assert_eq!((&lines[2]["event"], &lines[2]["round"], &lines[2]["by_s"]), (&json!("round_extended"), &json!(1), &json!(300)));
        assert_eq!((&lines[3]["planned_s"], &lines[3]["worked_s"]), (&json!(1800), &json!(1450)));
    }

    #[test]
    fn half_a_line_does_not_spoil_the_next() {
        let path = temp("half");
        add(&path, r#"{"event":"a"}"#).unwrap();
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"{\"eve").unwrap();
        add(&path, r#"{"event":"b"}"#).unwrap();
        assert_eq!(read(&path), [json!({"event": "a"}), json!({"event": "b"})]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn times_carry_their_offset() {
        let mut h = History::default();
        h.note("x", json!({}));
        let at = h.lines[0]["at"].as_str().unwrap();
        let parsed = DateTime::parse_from_rfc3339(at).unwrap();
        assert_eq!(parsed.offset().local_minus_utc(), Local::now().offset().local_minus_utc());
        assert!((Local::now() - parsed.with_timezone(&Local)).num_seconds() < 5);
    }
}
