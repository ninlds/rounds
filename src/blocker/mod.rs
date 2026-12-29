//! Blocks sites in the system's hosts file for the length of a session.
//!
//! Changing that file needs administrator rights, so a small helper process does it. It lives as
//! long as its connection to Rounds: if the app quits, crashes or is killed, the helper notices and
//! the sites open again, so nothing stays blocked by accident.

#[cfg(unix)]
mod unix;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod windows;

#[cfg(unix)]
pub use unix::Blocker;
#[cfg(windows)]
pub use windows::{Blocker, run_helper};

const START_MARKER: &str = "# >>> ROUNDS-START >>>";
const END_MARKER: &str = "# <<< ROUNDS-END <<<";

/// Whether a helper can be installed that needs no permission each time. Windows always asks.
pub const CAN_SKIP_PROMPTS: bool = cfg!(unix);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockError {
    #[cfg_attr(windows, allow(dead_code))]
    WrongPassword,
    /// sudo doesn't let this user use the helper without one.
    #[cfg_attr(windows, allow(dead_code))]
    NeedsPassword,
    Failed(String),
}

impl std::fmt::Display for BlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPassword => f.write_str("Wrong password. Try again."),
            Self::NeedsPassword => f.write_str("A password is needed."),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

fn failed(why: impl Into<String>) -> BlockError {
    BlockError::Failed(why.into())
}
