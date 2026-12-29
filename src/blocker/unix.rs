//! Linux and macOS: `assets/rounds-hosts.sh`, run through sudo for one session at a time.

use super::{BlockError, END_MARKER, START_MARKER, failed};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

const SCRIPT: &str = include_str!("../../assets/rounds-hosts.sh");
/// In a folder only root can write to. On a Mac, Homebrew may own `/usr/local`.
#[cfg(not(target_os = "macos"))]
const HELPER: &str = "/usr/local/libexec/rounds-hosts";
#[cfg(target_os = "macos")]
const HELPER: &str = "/Library/PrivilegedHelperTools/dev.rounds.hosts";
const REPLY_WAIT: Duration = Duration::from_secs(30);

/// Installs the helper and a sudo rule for exactly its three commands. `$1` is the helper, `$2` the user,
/// `$3` where it goes. The rule trusts a path, so every folder on the way there has to be root's.
const INSTALL: &str = r#"set -eu
PATH=/usr/sbin:/usr/bin:/sbin:/bin; export PATH; umask 077
script=$1; user=$2; helper=$3; rule=/etc/sudoers.d/rounds
check() {
    dir=$1
    while :; do
        set -- $(ls -ldn "$dir/.")
        case "$1" in ?????w* | ????????w*) set -- - - open ;; esac
        [ "$3" = 0 ] || { echo "Not installed: $dir can be changed without root." >&2; exit 1; }
        [ "$dir" != / ] || break
        dir=${dir%/*}; dir=${dir:-/}
    done
}
mkdir -p -m 755 "${helper%/*}"
check "${helper%/*}"
check "$(cd "${helper%/*}" && pwd -P)"
h=$(mktemp "$helper.XXXXXX"); r=$(mktemp /etc/sudoers.d/.rounds.XXXXXX)
trap 'rm -f "$h" "$r"' EXIT
printf '%s' "$script" >"$h"; chown 0:0 "$h"; chmod 755 "$h"
printf '%s ALL=(root) NOPASSWD: %s session, %s unblock, %s uninstall\n' "$user" "$helper" "$helper" "$helper" >"$r"
chmod 440 "$r"; visudo -cqf "$r"
mv -f "$h" "$helper"; mv -f "$r" "$rule"
"#;

enum Line {
    Out(String),
    Err(String),
    End,
}

struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Line>,
    /// The helper is gone, and with it everything it could still do.
    dead: bool,
}

impl Session {
    fn spawn(mut cmd: Command, password: Option<&str>) -> Result<Self, BlockError> {
        let mut child = cmd
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| failed(format!("Couldn't run sudo: {e}")))?;
        let (tx, lines) = channel();
        let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let tx_err = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = tx_err.send(Line::Err(line));
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(Line::Out(line));
            }
            let _ = tx.send(Line::End);
        });
        let mut session = Self { stdin: child.stdin.take(), child, lines, dead: false };
        if let Some(pw) = password {
            // Without a reader, sudo had no use for it. Its answer says how that went.
            let _ = session.write(pw);
        }
        Ok(session)
    }

    fn write(&mut self, line: &str) -> Result<(), BlockError> {
        // In two writes, so a password is never copied into another string.
        let sent = |pipe: &mut ChildStdin| pipe.write_all(line.as_bytes()).and_then(|()| pipe.write_all(b"\n")).is_ok();
        self.dead = !self.stdin.as_mut().is_some_and(sent);
        if self.dead { Err(failed("The blocking helper stopped.")) } else { Ok(()) }
    }

    /// Waits for one answer. sudo's own complaints arrive on stderr.
    fn answer(&mut self) -> Result<(), BlockError> {
        let mut last_error = String::new();
        loop {
            match self.lines.recv_timeout(REPLY_WAIT) {
                Ok(Line::Out(l)) if l == "ok" || l == "ready" => return Ok(()),
                Ok(Line::Out(l)) => {
                    let why = l.strip_prefix("error ").unwrap_or(&l);
                    return Err(failed(format!("Couldn't change blocked sites: {why}")));
                }
                Ok(Line::Err(l)) => {
                    if l.contains("try again") || l.contains("incorrect password") {
                        return Err(BlockError::WrongPassword);
                    }
                    if !l.trim().is_empty() {
                        last_error = l;
                    }
                }
                Ok(Line::End) | Err(RecvTimeoutError::Disconnected) => {
                    self.dead = true;
                    // stderr may still be on its way.
                    while let Ok(Line::Err(l)) = self.lines.recv_timeout(Duration::from_millis(150)) {
                        if l.contains("try again") || l.contains("incorrect password") {
                            return Err(BlockError::WrongPassword);
                        }
                        last_error = l;
                    }
                    let why = if last_error.is_empty() { "sudo refused.".into() } else { last_error };
                    return Err(failed(why));
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.dead = true;
                    return Err(failed("The blocking helper didn't answer."));
                }
            }
        }
    }

    fn block(&mut self, hosts: &[String]) -> Result<(), BlockError> {
        self.write(&format!("block {}", hosts.join(" ")))?;
        self.answer()
    }
}

impl Drop for Session {
    /// Closing the pipe is what opens the sites; the wait makes sure it happened.
    fn drop(&mut self) {
        drop(self.stdin.take());
        // A little longer than the helper waits for the file.
        for _ in 0..240 {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Blocker {
    /// `ROUNDS_HOSTS_FILE`: another file to edit, without sudo. For tests and trying things out.
    test_file: Option<PathBuf>,
    session: Mutex<Option<Session>>,
    sudo: PathBuf,
    helper: PathBuf,
    /// The helper is there, but sudo has refused to run it without a password.
    refused: AtomicBool,
}

impl Blocker {
    pub fn new(test_file: Option<PathBuf>) -> Self {
        Self {
            test_file,
            session: Mutex::new(None),
            sudo: "/usr/bin/sudo".into(),
            helper: HELPER.into(),
            refused: AtomicBool::new(false),
        }
    }

    /// The real way of working, with something else in place of sudo and the helper.
    #[cfg(test)]
    pub fn with_sudo(sudo: PathBuf, helper: PathBuf) -> Self {
        Self { sudo, helper, ..Self::new(None) }
    }

    fn hosts_file(&self) -> &Path {
        self.test_file.as_deref().unwrap_or(Path::new("/etc/hosts"))
    }

    /// Whether our block is in the hosts file right now.
    pub fn is_blocking(&self) -> bool {
        let mut open = false;
        std::fs::read(self.hosts_file()).is_ok_and(|text| {
            text.split(|b| *b == b'\n').any(|line| {
                let closes = open && line == END_MARKER.as_bytes();
                open = line == START_MARKER.as_bytes() || (open && !closes);
                closes
            })
        })
    }

    /// Whether there is a helper to remove, which may be one from an older version.
    pub fn helper_installed(&self) -> bool {
        self.helper.exists()
    }

    /// An outdated helper isn't trusted, only replaced or removed.
    pub fn needs_password(&self) -> bool {
        let usable = || std::fs::read_to_string(&self.helper).is_ok_and(|t| t == SCRIPT);
        self.test_file.is_none() && (self.refused.load(Ordering::Relaxed) || !usable())
    }

    /// Whether blocking happens without asking for anything.
    pub fn is_silent(&self) -> bool {
        !self.needs_password()
    }

    fn command(&self, action: &str, password: bool) -> Command {
        if let Some(file) = &self.test_file {
            let file = file.display();
            let script = SCRIPT
                .replace("HOSTS_FILE=\"/etc/hosts\"", &format!("HOSTS_FILE='{file}'"))
                .replace("LOCK_FILE=\"/run/rounds-hosts.lock\"", &format!("LOCK_FILE='{file}.lock'"));
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", &script, "rounds-hosts", action]);
            return cmd;
        }
        let mut cmd = Command::new(&self.sudo);
        if password {
            // -k: a password from earlier doesn't count, so the one we send is checked.
            cmd.args(["-k", "-S", "-p", "", "--", "/bin/sh", "-c", SCRIPT, "rounds-hosts", action]);
        } else {
            cmd.args(["-n", "--"]).arg(&self.helper).arg(action);
        }
        cmd
    }

    /// Notices when sudo wants a password for the helper after all: the rule is another user's, or a
    /// later one overrides it.
    fn judged(&self, result: Result<(), BlockError>, password: bool) -> Result<(), BlockError> {
        match result {
            Err(BlockError::Failed(why)) if !password && self.test_file.is_none() && why.starts_with("sudo") => {
                self.refused.store(true, Ordering::Relaxed);
                Err(BlockError::NeedsPassword)
            }
            other => other,
        }
    }

    /// Blocks `hosts` until [`Self::open_sites`], or until this process ends.
    pub fn block(&self, hosts: &[String], password: Option<&str>) -> Result<(), BlockError> {
        let mut slot = self.session.lock().unwrap();
        *slot = None;
        let mut session = Session::spawn(self.command("session", password.is_some()), password)?;
        self.judged(session.answer(), password.is_some())?;
        session.write("begin")?;
        session.block(hosts)?;
        *slot = Some(session);
        Ok(())
    }

    /// Changes the list while blocking. `Ok(false)`: nothing is being blocked.
    pub fn update(&self, hosts: &[String]) -> Result<bool, BlockError> {
        let mut slot = self.session.lock().unwrap();
        let Some(session) = slot.as_mut() else { return Ok(false) };
        let result = session.block(hosts);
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
    pub fn clear_leftover(&self, password: Option<&str>) -> Result<(), BlockError> {
        self.judged(run_once(self.command("unblock", password.is_some()), password), password.is_some())
    }

    pub fn install_helper(&self, password: &str) -> Result<(), BlockError> {
        let mut cmd = Command::new(&self.sudo);
        cmd.args(["-k", "-S", "-p", "", "--", "/bin/sh", "-c", INSTALL, "rounds-install", SCRIPT]);
        cmd.arg(user_name()?).arg(&self.helper);
        run_once(cmd, Some(password))?;
        self.refused.store(false, Ordering::Relaxed);
        Ok(())
    }

    pub fn remove_helper(&self, password: Option<&str>) -> Result<(), BlockError> {
        self.judged(run_once(self.command("uninstall", password.is_some()), password), password.is_some())
    }
}

/// Runs a command that answers with its exit status.
fn run_once(cmd: Command, password: Option<&str>) -> Result<(), BlockError> {
    let mut session = Session::spawn(cmd, password)?;
    drop(session.stdin.take());
    let said = session.answer();
    if said == Err(BlockError::WrongPassword) {
        return said;
    }
    match session.child.wait() {
        Ok(status) if status.success() => Ok(()),
        _ => said.and(Err(failed("sudo refused."))),
    }
}

/// The real user, not `$USER`, and only names that are safe inside a sudo rule.
fn user_name() -> Result<String, BlockError> {
    let out = Command::new("/usr/bin/id").arg("-un").output().map_err(|e| failed(e.to_string()))?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let safe = name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_');
    if safe { Ok(name) } else { Err(failed("This user name can't be used in a sudo rule.")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINAL: &str = "# mine\n127.0.0.1 localhost\n\n# >>> CAGE-START >>>\n127.0.0.1 x.com\n# <<< CAGE-END <<<\n";

    fn blocker(name: &str) -> (Blocker, PathBuf) {
        let file = crate::test_dir(&format!("unix-{name}")).join("hosts");
        std::fs::write(&file, ORIGINAL).unwrap();
        (Blocker::new(Some(file.clone())), file)
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn blocks_updates_and_restores_the_file_exactly() {
        let (b, file) = blocker("restore");
        b.block(&["reddit.com".into(), "www.reddit.com".into()], None).unwrap();
        assert!(b.is_blocking() && read(&file).contains("0.0.0.0 reddit.com\n:: reddit.com\n"));
        assert_eq!(b.update(&["lobste.rs".into()]), Ok(true));
        let text = read(&file);
        assert!(text.contains("lobste.rs") && !text.contains("reddit"));
        assert_eq!(text.matches(START_MARKER).count(), 1);
        assert!(text.contains("127.0.0.1 x.com"), "Cage's own block stays");
        b.open_sites();
        assert_eq!(read(&file), ORIGINAL);
        assert_eq!(b.update(&["a.com".into()]), Ok(false));
    }

    #[test]
    fn sites_open_when_the_app_goes_away() {
        let (b, file) = blocker("drop");
        b.block(&["reddit.com".into()], None).unwrap();
        drop(b);
        assert_eq!(read(&file), ORIGINAL);
    }

    #[test]
    fn the_root_side_checks_every_name() {
        let (b, file) = blocker("names");
        for bad in ["localhost", "a.com$(id)", "A.com", "../etc", "127.0.0.1", "a..com", "*.com", "nodots"] {
            assert!(b.block(&[bad.into()], None).is_err(), "{bad}");
            assert_eq!(read(&file), ORIGINAL, "{bad}");
        }
    }

    #[test]
    fn a_leftover_is_cleared_and_an_unclosed_block_is_left_alone() {
        let (b, file) = blocker("leftover");
        std::fs::write(&file, format!("{ORIGINAL}\n{START_MARKER}\n0.0.0.0 a.com\n# <<< ROUNDS-END <<<\n")).unwrap();
        assert!(b.is_blocking());
        b.clear_leftover(None).unwrap();
        assert_eq!(read(&file), ORIGINAL);
        let damaged = format!("{ORIGINAL}{START_MARKER}\n10.0.0.1 keep.me\n");
        std::fs::write(&file, &damaged).unwrap();
        b.clear_leftover(None).unwrap();
        assert_eq!(read(&file), damaged);
        assert!(!b.is_blocking(), "nothing here can be cleared");
        b.block(&["reddit.com".into()], None).unwrap();
        assert!(b.is_blocking());
        b.open_sites();
        assert_eq!(read(&file), damaged, "nor by the session after it");
    }

    /// The app is gone before the answer to `block` can be read.
    #[test]
    fn sites_open_when_the_app_goes_away_while_blocking() {
        let (b, file) = blocker("pipe");
        let mut child = b.command("session", false).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        // Read "ready", then close the pipe the answer would come through.
        let mut out = BufReader::new(child.stdout.take().unwrap());
        out.read_line(&mut String::new()).unwrap();
        drop(out);
        child.stdin.take().unwrap().write_all(b"begin\nblock reddit.com\n").unwrap();
        child.wait().unwrap();
        assert_eq!(read(&file), ORIGINAL);
    }

    #[test]
    fn only_root_can_open_the_lock() {
        use std::os::unix::fs::PermissionsExt;
        let (b, file) = blocker("lock");
        let lock = PathBuf::from(format!("{}.lock", file.display()));
        std::fs::write(&lock, "").unwrap();
        std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o644)).unwrap();
        let before = std::fs::metadata(&file).unwrap().permissions();
        b.block(&["reddit.com".into()], None).unwrap();
        if cfg!(target_os = "linux") {
            assert_eq!(std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(std::fs::metadata(&file).unwrap().permissions(), before);
    }

    #[test]
    fn the_helper_is_not_installed_where_others_can_replace_it() {
        let (_, file) = blocker("install");
        let helper = file.with_file_name("libexec").join("rounds-hosts");
        let out = Command::new("/bin/sh").args(["-c", INSTALL, "x", SCRIPT, "someone"]).arg(&helper).output().unwrap();
        assert!(!out.status.success() && !helper.exists());
        assert!(String::from_utf8_lossy(&out.stderr).contains("can be changed without root"));
    }
}
