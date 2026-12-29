//! What is remembered between runs, in `config.json` where each system keeps settings.

use crate::history::private;
use crate::sites::Site;
use crate::timer::{Length, Shape};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(flatten)]
    pub shape: Shape,
}

pub const BUILT_IN: [(&str, Shape); 4] = [
    ("Classic", Shape::new(4, Length::Minutes(25), 5)),
    ("Long", Shape::new(3, Length::Minutes(50), 10)),
    ("Gentle", Shape::new(4, Length::Minutes(15), 3)),
    ("Tapering", Shape::new(6, Length::Taper, 5)),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub shape: Shape,
    pub presets: Vec<Preset>,
    pub sites: Vec<Site>,
    pub auto_start: bool,
    pub strict: bool,
    pub sound: bool,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        let site = |d: &str| Site { domain: d.into(), on: true };
        Self {
            shape: BUILT_IN[0].1,
            presets: Vec::new(),
            sites: ["reddit.com", "youtube.com", "news.ycombinator.com", "x.com"].map(site).into(),
            auto_start: true,
            strict: false,
            sound: true,
            path: None,
        }
    }
}

impl Config {
    pub fn default_path() -> Option<PathBuf> {
        let dir = |var: &str| std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from);
        let base = if cfg!(windows) {
            dir("APPDATA")?.join("Rounds")
        } else if cfg!(target_os = "macos") {
            dir("HOME")?.join("Library/Application Support/Rounds")
        } else {
            dir("XDG_CONFIG_HOME").or_else(|| Some(dir("HOME")?.join(".config")))?.join("rounds")
        };
        Some(base.join("config.json"))
    }

    /// A missing file gives the defaults; an unreadable one is set aside, not overwritten.
    pub fn load(path: Option<PathBuf>) -> Self {
        let read = path.as_deref().map_or_else(|| Some(Self::default()), Self::read);
        // Still in the way: leave it alone and save nothing.
        let path = path.filter(|_| read.is_some());
        let mut config = read.unwrap_or_default();
        config.shape = config.shape.sane();
        for p in &mut config.presets {
            p.shape = p.shape.sane();
        }
        config.path = path;
        config
    }

    /// `None` if there is a file that can't be read or moved.
    fn read(path: &Path) -> Option<Self> {
        let why = match std::fs::read(path) {
            Ok(text) => match serde_json::from_slice(&text) {
                Ok(config) => return Some(config),
                Err(e) => e.to_string(),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Self::default()),
            Err(e) => e.to_string(),
        };
        let aside = path.with_extension("json.bad");
        match std::fs::rename(path, &aside) {
            Ok(()) => {
                eprintln!("rounds: couldn't read {} ({why}); kept as {}", path.display(), aside.display());
                Some(Self::default())
            }
            Err(e) => {
                eprintln!("rounds: couldn't read {} ({why}) or move it ({e}); changes won't be saved", path.display());
                None
            }
        }
    }

    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // The file itself, if this is a link to where someone keeps their settings.
            let path = path.canonicalize().unwrap_or_else(|_| path.clone());
            let tmp = path.with_extension("json.new");
            let _ = std::fs::remove_file(&tmp);
            private().create_new(true).write(true).open(&tmp)?.write_all(&serde_json::to_vec_pretty(self)?)?;
            std::fs::rename(tmp, path)
        };
        if let Err(e) = write() {
            eprintln!("rounds: couldn't save {}: {e}", path.display());
        }
    }

    /// Saves the current shape under `name`.
    pub fn add_preset(&mut self, name: &str) -> Result<(), &'static str> {
        let name: String = name.trim().chars().take(24).collect();
        if name.is_empty() {
            return Err("Give it a name");
        }
        if self.taken(&name) {
            return Err("That name is taken");
        }
        self.presets.push(Preset { name, shape: self.shape });
        Ok(())
    }

    fn taken(&self, name: &str) -> bool {
        let mut names = BUILT_IN.iter().map(|b| b.0).chain(self.presets.iter().map(|p| p.name.as_str()));
        names.any(|n| n.to_lowercase() == name.to_lowercase())
    }

    /// What a setup that isn't saved is called: Custom, or Custom2 and so on once that is taken.
    pub fn free_name(&self) -> String {
        let names = std::iter::once("Custom".to_owned()).chain((2..).map(|n| format!("Custom{n}")));
        names.into_iter().find(|n| !self.taken(n)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip_missing_fields_and_damage() {
        let dir = crate::test_dir("config");
        let path = dir.join("config.json");
        let mut c = Config::load(Some(path.clone()));
        c.shape.set_rounds(5);
        c.add_preset("Mine").unwrap();
        assert!(c.add_preset("mine").is_err() && c.add_preset("CLASSIC").is_err());
        assert!(c.add_preset(" ").is_err());
        for name in ["Custom", "Custom2", "Custom3"] {
            assert_eq!(c.free_name(), name);
            c.add_preset(name).unwrap();
        }
        c.presets.retain(|p| p.name != "Custom2");
        assert_eq!(c.free_name(), "Custom2");
        c.save();
        assert_eq!(Config::load(Some(path.clone())), c);
        std::fs::write(&path, r#"{"strict":true}"#).unwrap();
        let partial = Config::load(Some(path.clone()));
        assert!(partial.strict && partial.sites.len() == 4);
        std::fs::write(&path, "{oops").unwrap();
        assert_eq!(Config::load(Some(path.clone())).presets.len(), 0);
        assert!(path.with_extension("json.bad").exists());
    }

    #[test]
    fn an_unreadable_file_is_never_overwritten() {
        let dir = crate::test_dir("config-bad");
        let path = dir.join("config.json");
        let bytes = b"{\"strict\":true,\"sites\":[{\"domain\":\"\xff.com\",\"on\":true}]}";
        std::fs::write(&path, bytes).unwrap();
        Config::load(Some(path.clone())).save();
        assert_eq!(std::fs::read(path.with_extension("json.bad")).unwrap(), bytes);
        // Something that can't be moved out of the way either.
        std::fs::write(&path, bytes).unwrap();
        std::fs::remove_file(path.with_extension("json.bad")).unwrap();
        std::fs::create_dir_all(path.with_extension("json.bad").join("full")).unwrap();
        Config::load(Some(path.clone())).save();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_a_link_and_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_dir("config-link");
        std::fs::create_dir_all(dir.join("dotfiles")).unwrap();
        let (path, real) = (dir.join("config.json"), dir.join("dotfiles/rounds.json"));
        std::fs::write(&real, "{}").unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        let c = Config { strict: true, ..Config::load(Some(path.clone())) };
        c.save();
        assert!(path.is_symlink() && Config::load(Some(real.clone())).strict);
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
