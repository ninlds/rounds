//! Windows: a second copy of Rounds, started as administrator, edits the hosts file.
//!
//! The two talk over a loopback connection. Windows asks for permission once, when a session starts;
//! the copy opens the sites and ends as soon as the connection closes.

use super::{BlockError, END_MARKER, START_MARKER, failed};
use crate::sites::may_block;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const REPLY_WAIT: Duration = Duration::from_secs(20);
const MAX_HOSTS: usize = 512;

// ---- the file ----

/// The file without our block. A start marker counts only if the next marker is an end, so a
/// damaged file loses nothing. Bytes, because the file may be in any old code page.
fn without_block(text: &[u8]) -> Vec<u8> {
    let lines: Vec<&[u8]> = text.split_inclusive(|b| *b == b'\n').collect();
    let is = |i: usize, marker: &str| lines[i].trim_ascii() == marker.as_bytes();
    let mut keep: Vec<&[u8]> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if is(i, START_MARKER)
            && let Some(end) = (i + 1..lines.len()).find(|&n| is(n, START_MARKER) || is(n, END_MARKER))
            && is(end, END_MARKER)
        {
            // The blank line that was added in front of it.
            if keep.last().is_some_and(|l| l.trim_ascii().is_empty()) {
                keep.pop();
            }
            i = end + 1;
        } else {
            keep.push(lines[i]);
            i += 1;
        }
    }
    keep.concat()
}

fn with_block(text: &[u8], hosts: &[&str]) -> Vec<u8> {
    let mut out = without_block(text);
    if hosts.is_empty() {
        return out;
    }
    if !out.is_empty() {
        let blank: &[u8] = if out.ends_with(b"\n") { b"\r\n" } else { b"\r\n\r\n" };
        out.extend_from_slice(blank);
    }
    let mut line = |l: String| out.extend_from_slice(format!("{l}\r\n").as_bytes());
    line(START_MARKER.into());
    for host in hosts {
        line(format!("0.0.0.0 {host}"));
        line(format!(":: {host}"));
    }
    line(END_MARKER.into());
    out
}

fn is_blocked(text: &[u8]) -> bool {
    without_block(text).len() != text.len()
}

/// A copy of the file from before the change being written.
fn backup_path(file: &Path) -> PathBuf {
    file.with_extension("rounds-backup")
}

/// Whether the power went while the file was being written. A file changed since then is fine.
fn interrupted(file: &Path) -> bool {
    let changed = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified());
    match (changed(&backup_path(file)), changed(file)) {
        (Ok(copy), Ok(file)) => file <= copy + Duration::from_secs(10),
        (Ok(_), Err(_)) => true,
        _ => false,
    }
}

fn needs_opening(file: &Path) -> bool {
    interrupted(file) || std::fs::read(file).is_ok_and(|t| is_blocked(&t))
}

fn write_synced(path: &Path, text: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(text)?;
    file.sync_all()
}

/// Writes in place, which keeps the file's own permissions, with a copy to go back to until it is done.
fn replace(file: &Path, before: &[u8], after: &[u8]) -> io::Result<()> {
    let copy = backup_path(file);
    let half = file.with_extension("rounds-new");
    write_synced(&half, before)?;
    std::fs::rename(&half, &copy)?;
    if let Err(e) = write_synced(file, after) {
        if write_synced(file, before).is_ok() {
            let _ = std::fs::remove_file(&copy);
        }
        return Err(e);
    }
    std::fs::remove_file(copy)
}

fn apply(file: &Path, hosts: &[&str]) -> Result<(), String> {
    if hosts.len() > MAX_HOSTS {
        return Err("too many sites".into());
    }
    if hosts.iter().any(|h| !may_block(h)) {
        return Err("invalid host".into());
    }
    let restore = interrupted(file);
    let before = match std::fs::read(if restore { backup_path(file) } else { file.into() }) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    let after = with_block(&before, hosts);
    if restore || after != before {
        replace(file, &before, &after).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---- the side with administrator rights ----

/// Answers `block a.com b.com` and `unblock`, and opens the sites when the connection ends.
fn serve(stream: TcpStream, file: &Path, flush: fn()) -> io::Result<()> {
    let mut reply = stream.try_clone()?;
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let mut words = line.split_ascii_whitespace();
        let hosts: Option<Vec<&str>> = match words.next() {
            Some("block") => Some(words.collect()),
            Some("unblock") => Some(Vec::new()),
            _ => None,
        };
        let result = hosts.ok_or_else(|| "unknown command".to_owned()).and_then(|h| apply(file, &h));
        flush();
        let answer = result.map_or_else(|e| format!("error {}\n", e.replace(['\r', '\n'], " ")), |()| "ok\n".into());
        if reply.write_all(answer.as_bytes()).is_err() {
            break;
        }
    }
    if needs_opening(file) {
        let _ = apply(file, &[]);
        flush();
    }
    Ok(())
}

fn system32() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("System32")
}

fn hosts_file() -> PathBuf {
    system32().join(r"drivers\etc\hosts")
}

/// No console window flashes up.
fn quiet(program: PathBuf) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
    }
    cmd
}

/// `rounds --hosts-helper PORT TOKEN`, as administrator.
pub fn run_helper(port: &str, token: &str) {
    let flush = || {
        let _ = quiet(system32().join("ipconfig.exe")).arg("/flushdns").output();
    };
    let Ok(port) = port.parse::<u16>() else { return };
    let Ok(mut stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) else { return };
    if stream.write_all(format!("{token}\n").as_bytes()).is_ok() {
        let _ = serve(stream, &hosts_file(), flush);
    }
}

// ---- the app's side ----

struct Session {
    stream: TcpStream,
    replies: BufReader<TcpStream>,
    /// The other side is gone, and with it everything it could still do.
    dead: bool,
}

impl Session {
    fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(REPLY_WAIT))?;
        Ok(Self { replies: BufReader::new(stream.try_clone()?), stream, dead: false })
    }

    fn line(&mut self) -> io::Result<String> {
        let mut line = String::new();
        match self.replies.read_line(&mut line)? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Ok(line.trim_end().to_owned()),
        }
    }

    fn ask(&mut self, command: &str) -> Result<(), BlockError> {
        let answer = self.stream.write_all(format!("{command}\n").as_bytes()).and_then(|()| self.line());
        self.dead = answer.is_err();
        match answer.map_err(|_| failed("The blocking helper stopped."))?.as_str() {
            "ok" => Ok(()),
            other => {
                let why = other.strip_prefix("error ").unwrap_or(other);
                Err(failed(format!("Couldn't change blocked sites: {why}")))
            }
        }
    }
}

impl Drop for Session {
    /// Closing the connection is what opens the sites; the wait makes sure it happened.
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Write);
        while self.line().is_ok() {}
    }
}

pub struct Blocker {
    /// `ROUNDS_HOSTS_FILE`: another file to edit, without asking. For tests and trying things out.
    test_file: Option<PathBuf>,
    session: Mutex<Option<Session>>,
}

impl Blocker {
    pub fn new(test_file: Option<PathBuf>) -> Self {
        Self { test_file, session: Mutex::new(None) }
    }

    /// Whether our block is in the hosts file right now.
    pub fn is_blocking(&self) -> bool {
        needs_opening(&self.test_file.clone().unwrap_or_else(hosts_file))
    }

    pub fn helper_installed(&self) -> bool {
        false
    }

    /// Windows shows its own question.
    pub fn needs_password(&self) -> bool {
        false
    }

    /// Whether blocking happens without asking for anything.
    pub fn is_silent(&self) -> bool {
        self.test_file.is_some()
    }

    fn connect(&self) -> Result<Session, BlockError> {
        let broken = |e: io::Error| failed(format!("Couldn't start the blocking helper: {e}"));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(broken)?;
        let port = listener.local_addr().map_err(broken)?.port();
        if let Some(file) = self.test_file.clone() {
            let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).map_err(broken)?;
            std::thread::spawn(move || serve(stream, &file, || {}));
            return listener.accept().and_then(|(s, _)| Session::new(s)).map_err(broken);
        }
        // Only the copy we started knows this.
        let token = format!("{:016x}{:016x}", RandomState::new().hash_one(port), RandomState::new().hash_one(port));
        start_as_administrator(port, &token)?;
        listener.set_nonblocking(true).map_err(broken)?;
        let until = Instant::now() + REPLY_WAIT;
        while Instant::now() < until {
            match listener.accept() {
                Ok((stream, _)) => {
                    let mut session = Session::new(stream).map_err(broken)?;
                    if session.line().is_ok_and(|l| l == token) {
                        return Ok(session);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(30)),
                Err(e) => return Err(broken(e)),
            }
        }
        Err(failed("The blocking helper didn't start."))
    }

    /// Blocks `hosts` until [`Self::open_sites`], or until this process ends.
    pub fn block(&self, hosts: &[String], _password: Option<&str>) -> Result<(), BlockError> {
        let mut slot = self.session.lock().unwrap();
        *slot = None;
        let mut session = self.connect()?;
        session.ask(&format!("block {}", hosts.join(" ")))?;
        *slot = Some(session);
        Ok(())
    }

    /// Changes the list while blocking. `Ok(false)`: nothing is being blocked.
    pub fn update(&self, hosts: &[String]) -> Result<bool, BlockError> {
        let mut slot = self.session.lock().unwrap();
        let Some(session) = slot.as_mut() else { return Ok(false) };
        let result = session.ask(&format!("block {}", hosts.join(" ")));
        if session.dead {
            *slot = None;
            return Ok(false);
        }
        result.map(|()| true)
    }

    pub fn open_sites(&self) {
        *self.session.lock().unwrap() = None;
    }

    /// Clears a block left behind by a power cut.
    pub fn clear_leftover(&self, _password: Option<&str>) -> Result<(), BlockError> {
        self.connect()?.ask("unblock")
    }

    pub fn install_helper(&self, _password: &str) -> Result<(), BlockError> {
        Err(failed("Windows always asks."))
    }

    pub fn remove_helper(&self, _password: Option<&str>) -> Result<(), BlockError> {
        Ok(())
    }
}

/// Returns once the person has answered Windows' question.
fn start_as_administrator(port: u16, token: &str) -> Result<(), BlockError> {
    // The path goes through the environment, so nothing in it can be taken for a command.
    const RUN: &str = "$ErrorActionPreference = 'Stop'; try { Start-Process -FilePath $env:ROUNDS_EXE -Verb RunAs \
        -WindowStyle Hidden -ArgumentList '--hosts-helper', $env:ROUNDS_PORT, $env:ROUNDS_TOKEN } catch { exit 1 }";
    let exe = std::env::current_exe().map_err(|e| failed(e.to_string()))?;
    let done = quiet(system32().join(r"WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", RUN])
        .env("ROUNDS_EXE", exe)
        .env("ROUNDS_PORT", port.to_string())
        .env("ROUNDS_TOKEN", token)
        .status();
    match done {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err(failed("Rounds needs permission to block sites.")),
        Err(e) => Err(failed(format!("Couldn't run PowerShell: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINAL: &[u8] = b"# caf\xe9\r\n127.0.0.1 localhost\r\n\r\n# >>> CAGE-START >>>\r\n127.0.0.1 x.com\r\n# <<< CAGE-END <<<\r\n";

    fn blocker(name: &str) -> (Blocker, PathBuf) {
        let file = crate::test_dir(&format!("win-{name}")).join("hosts");
        std::fs::write(&file, ORIGINAL).unwrap();
        (Blocker::new(Some(file.clone())), file)
    }

    fn text(p: &Path) -> String {
        String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned()
    }

    #[test]
    fn blocks_updates_and_restores_the_file_exactly() {
        let (b, file) = blocker("restore");
        b.block(&["reddit.com".into(), "www.reddit.com".into()], None).unwrap();
        assert!(b.is_blocking() && text(&file).contains("0.0.0.0 reddit.com\r\n:: reddit.com\r\n"));
        assert_eq!(b.update(&["lobste.rs".into()]), Ok(true));
        assert!(text(&file).contains("lobste.rs") && !text(&file).contains("reddit"));
        assert_eq!(text(&file).matches(START_MARKER).count(), 1);
        assert!(text(&file).contains("127.0.0.1 x.com"), "Cage's own block stays");
        b.open_sites();
        assert_eq!(std::fs::read(&file).unwrap(), ORIGINAL);
        assert_eq!(b.update(&["a.com".into()]), Ok(false));
    }

    #[test]
    fn sites_open_when_the_app_goes_away() {
        let (b, file) = blocker("drop");
        b.block(&["reddit.com".into()], None).unwrap();
        drop(b);
        assert_eq!(std::fs::read(&file).unwrap(), ORIGINAL);
    }

    #[test]
    fn the_administrator_side_checks_every_name() {
        let (b, file) = blocker("names");
        for bad in ["localhost", "a.com&calc", "A.com", "..\\etc", "127.0.0.1", "a..com", "*.com", "nodots"] {
            assert!(b.block(&[bad.into()], None).is_err(), "{bad}");
            assert_eq!(std::fs::read(&file).unwrap(), ORIGINAL, "{bad}");
        }
    }

    #[test]
    fn a_leftover_is_cleared_and_an_unclosed_block_is_left_alone() {
        let (b, file) = blocker("leftover");
        std::fs::write(&file, with_block(ORIGINAL, &["a.com"])).unwrap();
        assert!(b.is_blocking());
        b.clear_leftover(None).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), ORIGINAL);
        let damaged = [ORIGINAL, START_MARKER.as_bytes(), b"\r\n10.0.0.1 keep.me\r\n"].concat();
        std::fs::write(&file, &damaged).unwrap();
        b.clear_leftover(None).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), damaged);
        b.block(&["reddit.com".into()], None).unwrap();
        b.open_sites();
        assert_eq!(std::fs::read(&file).unwrap(), damaged, "nor by the session after it");
    }

    #[test]
    fn a_write_cut_short_is_put_right() {
        let (b, file) = blocker("cut");
        std::fs::write(backup_path(&file), with_block(ORIGINAL, &["a.com"])).unwrap();
        std::fs::write(&file, b"# ca").unwrap();
        assert!(b.is_blocking());
        b.clear_leftover(None).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), ORIGINAL);
        assert!(!b.is_blocking() && !backup_path(&file).exists());
    }
}
