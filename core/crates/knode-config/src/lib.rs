//! Where Knode keeps its settings and spaces, and which space to use.
//!
//! - **Knode home** holds `config.toml` and, later, the Knode Service socket. It is the
//!   `KNODE_HOME` environment variable if set, else `~/Library/Application Support/Knode` on
//!   macOS, else `$XDG_DATA_HOME/knode` (by default `~/.local/share/knode`).
//! - **`config.toml`** names the default space: `default_space = "/path/to/Work.knode"`. It
//!   also turns capture of agent conversations off (`capture = false`) or leaves projects out
//!   of it (`capture_exclude = ["/path/to/project"]`), and lists the other spaces Knode knows
//!   (`spaces = ["/path/to/Personal.knode"]`), so Knode Service routes captured conversations
//!   by the folders of every one of them. `embeddings = "off"` turns search by meaning off
//!   (see [`Config::embeddings_enabled`]).
//! - **Spaces** are created by default in `~/Knode`, as `~/Knode/<name>.knode`; in
//!   `KNODE_SPACES_DIR` when it is set, else in `$KNODE_HOME/spaces` when `KNODE_HOME` is.
//!
//! The space a command uses is, in order: the `--space <path>` flag, the `KNODE_SPACE`
//! environment variable, then `default_space` in `config.toml`.
//!
//! ```
//! use knode_config::{Config, Paths, SpaceSource};
//!
//! # let dir = tempfile::tempdir().unwrap();
//! let paths = Paths::from_vars(|name| match name {
//!     "KNODE_HOME" => Some(dir.path().join("home").into()),
//!     "HOME" => Some(dir.path().into()),
//!     _ => None,
//! })?;
//! let mut config = Config::load(&paths)?;
//! config.default_space = Some(paths.space_path("Work"));
//! config.save(&paths)?;
//!
//! let space = knode_config::resolve_space(None, None, &Config::load(&paths)?)?;
//! assert_eq!(space.path, dir.path().join("home/spaces/Work.knode"));
//! assert_eq!(space.source, SpaceSource::Config);
//! # Ok::<(), knode_config::Error>(())
//! ```

#![warn(missing_docs)]

pub mod workflow;

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The environment variable that overrides the Knode home folder.
pub const KNODE_HOME_VAR: &str = "KNODE_HOME";
/// The environment variable that picks the space to use.
pub const KNODE_SPACE_VAR: &str = "KNODE_SPACE";
/// The environment variable that turns search by meaning on or off (`on` or `off`), over
/// `embeddings` in `config.toml`.
pub const KNODE_EMBEDDINGS_VAR: &str = "KNODE_EMBEDDINGS";
/// The settings file inside the Knode home folder.
pub const CONFIG_FILE: &str = "config.toml";
/// The Knode Service socket inside the Knode home folder.
pub const SERVICE_SOCKET: &str = "service.sock";
/// The environment variable that names the folder where new spaces are created and found.
pub const KNODE_SPACES_DIR_VAR: &str = "KNODE_SPACES_DIR";
/// The folder in the user's home where spaces are created by default.
pub const SPACES_DIR: &str = "Knode";

/// Everything that can go wrong finding or reading the settings.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Neither `HOME` nor `KNODE_HOME` is set, so there is nowhere to keep settings.
    #[error("cannot find your home folder: set HOME or KNODE_HOME")]
    NoHome,
    /// `config.toml` could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// `config.toml` is not valid TOML or has a value of the wrong type.
    #[error("{path} is not valid: {message}")]
    Invalid {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        message: String,
    },
    /// No space was given and there is no default space.
    #[error("no space to use: create one with `knode init <name>`, or pass --space <path>")]
    NoSpace,
}

/// A `Result` whose error is [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The folders Knode uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// The Knode home folder, with `config.toml`.
    pub home: PathBuf,
    /// The folder where new spaces are created by default: `KNODE_SPACES_DIR`, else
    /// `$KNODE_HOME/spaces` when `KNODE_HOME` is set, else `~/Knode`.
    pub spaces_dir: PathBuf,
}

impl Paths {
    /// The folders, from the environment of this process.
    pub fn from_env() -> Result<Paths> {
        Self::from_vars(|name| std::env::var_os(name))
    }

    /// The folders, reading environment variables through `var`. Useful for tests.
    pub fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Result<Paths> {
        let get = |name: &str| {
            var(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let user_home = get("HOME").or_else(|| get("USERPROFILE"));
        let home = match get(KNODE_HOME_VAR) {
            Some(home) => home,
            None => {
                let user_home = user_home.as_ref().ok_or(Error::NoHome)?;
                if cfg!(target_os = "macos") {
                    user_home.join("Library/Application Support/Knode")
                } else {
                    get("XDG_DATA_HOME")
                        .filter(|dir| dir.is_absolute())
                        .unwrap_or_else(|| user_home.join(".local/share"))
                        .join("knode")
                }
            }
        };
        let spaces_dir = match (get(KNODE_SPACES_DIR_VAR), get(KNODE_HOME_VAR), user_home) {
            (Some(dir), _, _) => dir,
            // Another Knode home is another installation: its spaces are apart too.
            (None, None, Some(user_home)) => user_home.join(SPACES_DIR),
            (None, _, _) => home.join("spaces"),
        };
        Ok(Paths { home, spaces_dir })
    }

    /// `config.toml` in the Knode home folder.
    pub fn config_file(&self) -> PathBuf {
        self.home.join(CONFIG_FILE)
    }

    /// The Knode Service socket in the Knode home folder.
    pub fn service_socket(&self) -> PathBuf {
        self.home.join(SERVICE_SOCKET)
    }

    /// Where a space with this name is created by default: `~/Knode/<name>.knode`.
    pub fn space_path(&self, name: &str) -> PathBuf {
        self.spaces_dir.join(package_name(name))
    }

    /// The `.knode` packages in the default spaces folder, sorted by path. A missing folder
    /// has none.
    pub fn spaces_in_dir(&self) -> Result<Vec<PathBuf>> {
        let entries = match fs::read_dir(&self.spaces_dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => {
                return Err(Error::Io {
                    path: self.spaces_dir.clone(),
                    source,
                });
            }
        };
        let mut spaces: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.is_dir() && path.extension().is_some_and(|e| e == "knode"))
            .collect();
        spaces.sort();
        Ok(spaces)
    }
}

/// The contents of `config.toml`. Keys this version does not know are kept when it is saved.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// The space commands and agents use when none is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_space: Option<PathBuf>,
    /// Whether Knode Service captures agent conversations into the default space. On when
    /// left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<bool>,
    /// Projects whose conversations are not captured. Leaving out a folder leaves out
    /// everything inside it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capture_exclude: Vec<PathBuf>,
    /// The spaces Knode knows besides the default one, such as those made with `knode init` or
    /// added in the app. Knode Service reads their folders to decide where each captured
    /// conversation goes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spaces: Vec<PathBuf>,
    /// Whether Knode Service indexes the spaces to search them by meaning: `"on"` or `"off"`.
    /// On when left out. See [`Config::embeddings_enabled`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embeddings: Option<String>,
    /// Whether Knode Service runs the connectors switched on in the spaces (WhatsApp, Mail,
    /// Telegram...). On when left out. See [`Config::sources_enabled`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<bool>,
    /// Whether connectors may keep their secrets (a session, a token, an app password) in a
    /// file only its owner can read in the Knode home, on a system with no credential store
    /// (Linux without a Secret Service). Off when left out: connectors then refuse to sign in
    /// there. See [`Config::source_secrets_in_files`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_secrets_in_files: Option<bool>,
    /// The id of the space `knode mcp --standalone` made on this machine, the only one agents
    /// join by themselves. It is the id, not the path: another space at that path is not it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standalone_space: Option<String>,
    /// Keys written by newer versions, kept as they are.
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// Where a path leads, or the path as it is when nothing is there now.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

impl Config {
    /// Whether conversations are captured: `capture` in `config.toml`, on by default.
    pub fn capture_enabled(&self) -> bool {
        self.capture.unwrap_or(true)
    }

    /// Whether connectors run: `sources` in `config.toml`, on by default, and only while
    /// `capture` is on too, so `capture = false` stops everything Knode Service brings in by
    /// itself.
    pub fn sources_enabled(&self) -> bool {
        self.sources.unwrap_or(true) && self.capture_enabled()
    }

    /// Whether connectors may keep their secrets in a file where the system has no credential
    /// store: `source_secrets_in_files = true` in `config.toml`, off by default. Secrets belong
    /// in the system keychain; this is only for a person who chose otherwise.
    pub fn source_secrets_in_files(&self) -> bool {
        self.source_secrets_in_files.unwrap_or(false)
    }

    /// Whether search by meaning is on: `embeddings` in `config.toml`, on unless it is `"off"`.
    /// When it is on, Knode Service downloads the search model once, in the background, and
    /// indexes the open spaces on this machine.
    pub fn embeddings_enabled(&self) -> bool {
        !is_off(self.embeddings.as_deref())
    }

    /// [`Config::embeddings_enabled`], unless the environment variable `KNODE_EMBEDDINGS` says
    /// `on` or `off`.
    pub fn embeddings_enabled_with_env(&self) -> bool {
        match std::env::var(KNODE_EMBEDDINGS_VAR)
            .ok()
            .as_deref()
            .map(str::trim)
        {
            Some("on") => true,
            Some("off") => false,
            _ => self.embeddings_enabled(),
        }
    }

    /// Turns search by meaning on or off. On is the default, so it is stored as no value.
    pub fn set_embeddings(&mut self, on: bool) {
        self.embeddings = if on { None } else { Some("off".to_string()) };
    }

    /// Every space Knode knows: the default space first, then [`Config::spaces`], each once.
    pub fn known_spaces(&self) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = Vec::new();
        // One space reached by two paths, through a linked folder, is one space.
        let mut seen: Vec<PathBuf> = Vec::new();
        for path in self.default_space.iter().chain(&self.spaces) {
            if path.as_os_str().is_empty() {
                continue;
            }
            let at = real(path);
            if !seen.contains(&at) {
                seen.push(at);
                all.push(path.clone());
            }
        }
        all
    }

    /// Adds a space to [`Config::spaces`] unless Knode already knows it. Returns whether it
    /// was added.
    pub fn remember_space(&mut self, path: &Path) -> bool {
        if self.knows(path) {
            return false;
        }
        self.spaces.push(path.to_path_buf());
        true
    }

    /// Whether Knode knows the space at `path`, by this path or another that leads to it.
    fn knows(&self, path: &Path) -> bool {
        let at = real(path);
        self.default_space
            .iter()
            .chain(&self.spaces)
            .any(|known| known == path || real(known) == at)
    }

    /// Takes a space out, by every path that leads to it. Returns whether Knode knew it.
    pub fn forget_space(&mut self, path: &Path) -> bool {
        let known = self.knows(path);
        let at = real(path);
        self.spaces.retain(|p| p != path && real(p) != at);
        if self
            .default_space
            .as_ref()
            .is_some_and(|p| p == path || real(p) == at)
        {
            self.default_space = None;
        }
        known
    }

    /// Makes a space the default one, keeping the previous default in [`Config::spaces`] so it
    /// stays known.
    pub fn set_default_space(&mut self, path: &Path) {
        if let Some(previous) = self.default_space.take() {
            if previous != path && !self.spaces.contains(&previous) {
                self.spaces.insert(0, previous);
            }
        }
        self.spaces.retain(|known| known != path);
        self.default_space = Some(path.to_path_buf());
    }

    /// Reads `config.toml`. A missing file is an empty config.
    pub fn load(paths: &Paths) -> Result<Config> {
        Self::load_from(&paths.config_file())
    }

    /// Reads a config file. A missing file is an empty config.
    pub fn load_from(path: &Path) -> Result<Config> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(source) => {
                return Err(Error::Io {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        toml::from_str(&text).map_err(|e| Error::Invalid {
            path: path.to_path_buf(),
            message: e.message().to_string(),
        })
    }

    /// Writes `config.toml`, creating the Knode home folder if needed. The file is replaced
    /// atomically, so a reader never sees half of it.
    pub fn save(&self, paths: &Paths) -> Result<()> {
        self.save_to(&paths.config_file())
    }

    /// Writes a config file atomically, creating its folder if needed.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        let io_error = |source| Error::Io {
            path: path.to_path_buf(),
            source,
        };
        let text = toml::to_string(self).map_err(|e| Error::Invalid {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text).map_err(io_error)?;
        fs::rename(&tmp, path).map_err(io_error)
    }
}

fn is_off(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("off"))
}

/// Where the space to use came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceSource {
    /// The `--space` flag.
    Flag,
    /// The `KNODE_SPACE` environment variable.
    Env,
    /// `default_space` in `config.toml`.
    Config,
}

impl fmt::Display for SpaceSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SpaceSource::Flag => "--space",
            SpaceSource::Env => KNODE_SPACE_VAR,
            SpaceSource::Config => "default_space in config.toml",
        })
    }
}

/// The space to use and where that choice came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSpace {
    /// The `.knode` package.
    pub path: PathBuf,
    /// Where the path came from.
    pub source: SpaceSource,
}

/// Picks the space to use: `flag` (from `--space`), else `env` (the value of `KNODE_SPACE`),
/// else the default space in `config`. Empty values are skipped. Fails with
/// [`Error::NoSpace`] when there is none.
pub fn resolve_space(
    flag: Option<&Path>,
    env: Option<&Path>,
    config: &Config,
) -> Result<ResolvedSpace> {
    fn non_empty(path: Option<&Path>) -> Option<&Path> {
        path.filter(|p| !p.as_os_str().is_empty())
    }
    let (path, source) = if let Some(path) = non_empty(flag) {
        (path.to_path_buf(), SpaceSource::Flag)
    } else if let Some(path) = non_empty(env) {
        (path.to_path_buf(), SpaceSource::Env)
    } else if let Some(path) = non_empty(config.default_space.as_deref()) {
        (path.to_path_buf(), SpaceSource::Config)
    } else {
        return Err(Error::NoSpace);
    };
    Ok(ResolvedSpace { path, source })
}

/// [`resolve_space`] with `KNODE_SPACE` read from the environment of this process.
pub fn resolve_space_from_env(flag: Option<&Path>, config: &Config) -> Result<ResolvedSpace> {
    let env = std::env::var_os(KNODE_SPACE_VAR).map(PathBuf::from);
    resolve_space(flag, env.as_deref(), config)
}

/// Whether `path` is a space put aside by onboarding's archive: `<name>-archive-<digits>.knode`.
/// Listings show such spaces as archived and leave them out of names and sidebars.
pub fn is_archived_space(path: &Path) -> bool {
    path.file_stem()
        .map(|s| s.to_string_lossy())
        .and_then(|stem| {
            stem.rsplit_once("-archive-")
                .map(|(_, stamp)| !stamp.is_empty() && stamp.bytes().all(|b| b.is_ascii_digit()))
        })
        .unwrap_or(false)
}

/// Whether capture routes conversations over the folders of a known space: it exists and is not
/// an archived copy.
pub fn is_routed_space(path: &Path) -> bool {
    path.exists() && !is_archived_space(path)
}

/// The name of the package of a space with this name, such as `Work.knode`. The space keeps its
/// name; this is always one plain, visible file name, because the name of a space that syncs is
/// written by other people.
pub fn package_name(name: &str) -> String {
    // A file name has at most 255 bytes, and some programs add to it.
    const LONGEST: usize = 200;
    // They show text in another order, or show nothing.
    let hidden = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{feff}'
            )
            || ('\u{2028}'..='\u{202e}').contains(&c)
            || ('\u{2060}'..='\u{206f}').contains(&c)
    };
    let mut plain = String::new();
    for c in name.chars().filter(|c| !hidden(*c)) {
        let c = match c {
            '/' | '\\' | ':' => '-',
            c => c,
        };
        if plain.len() + c.len_utf8() > LONGEST {
            break;
        }
        plain.push(c);
    }
    let ends = |c: char| c == '.' || c.is_whitespace();
    let plain = match plain.trim_start_matches(ends).trim_end() {
        "" => "Space",
        plain => plain,
    };
    format!("{plain}.knode")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_a_space_stays_in_its_folder() {
        for (name, package) in [
            ("Work", "Work.knode"),
            ("Año 2026 (v1.2)", "Año 2026 (v1.2).knode"),
            ("../../Library/x", "-..-Library-x.knode"),
            ("/etc/passwd", "-etc-passwd.knode"),
            ("..", "Space.knode"),
            (".hidden", "hidden.knode"),
            ("", "Space.knode"),
            ("a\\b:c", "a-b-c.knode"),
            ("plan\u{202e}fdp\n\u{1b}[2J ", "planfdp[2J.knode"),
        ] {
            assert_eq!(package_name(name), package, "{name:?}");
        }
        let long = package_name(&"é".repeat(400));
        assert_eq!(long.len(), 206);
        let paths = Paths::from_vars(vars(&[("KNODE_HOME", "/k"), ("HOME", "/u")])).unwrap();
        let path = paths.space_path("../../x/../y");
        assert_eq!(path.parent(), Some(paths.spaces_dir.as_path()));
    }

    fn vars<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn knode_home_wins() {
        let paths = Paths::from_vars(vars(&[("KNODE_HOME", "/k"), ("HOME", "/u")])).unwrap();
        assert_eq!(paths.home, PathBuf::from("/k"));
        assert_eq!(paths.config_file(), PathBuf::from("/k/config.toml"));
        assert_eq!(paths.service_socket(), PathBuf::from("/k/service.sock"));
        assert_eq!(paths.spaces_dir, PathBuf::from("/k/spaces"));
        assert_eq!(
            paths.space_path("Work"),
            PathBuf::from("/k/spaces/Work.knode")
        );
    }

    #[test]
    fn the_spaces_folder_can_be_chosen() {
        let dir = |list: &[(&'static str, &'static str)]| {
            Paths::from_vars(vars(list)).unwrap().spaces_dir
        };
        assert_eq!(dir(&[("HOME", "/u")]), PathBuf::from("/u/Knode"));
        assert_eq!(
            dir(&[("HOME", "/u"), ("KNODE_SPACES_DIR", "/s")]),
            PathBuf::from("/s")
        );
        assert_eq!(
            dir(&[
                ("HOME", "/u"),
                ("KNODE_HOME", "/k"),
                ("KNODE_SPACES_DIR", "/s")
            ]),
            PathBuf::from("/s")
        );
    }

    #[test]
    fn default_home_depends_on_the_system() {
        let paths = Paths::from_vars(vars(&[("HOME", "/u"), ("XDG_DATA_HOME", "/x")])).unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(
                paths.home,
                PathBuf::from("/u/Library/Application Support/Knode")
            );
        } else {
            assert_eq!(paths.home, PathBuf::from("/x/knode"));
            let paths = Paths::from_vars(vars(&[("HOME", "/u")])).unwrap();
            assert_eq!(paths.home, PathBuf::from("/u/.local/share/knode"));
        }
    }

    #[test]
    fn embeddings_are_on_unless_off() {
        let mut config = Config::default();
        assert!(config.embeddings_enabled());
        config.set_embeddings(false);
        assert!(!config.embeddings_enabled());
        let text = toml::to_string(&config).unwrap();
        assert_eq!(text.trim(), r#"embeddings = "off""#);
        config.set_embeddings(true);
        assert!(config.embeddings_enabled());
        assert!(toml::to_string(&config).unwrap().trim().is_empty());
        let config: Config = toml::from_str("embeddings = \"on\"").unwrap();
        assert!(config.embeddings_enabled());
        let config: Config = toml::from_str("embeddings = \" Off \"").unwrap();
        assert!(!config.embeddings_enabled());
    }

    #[test]
    fn no_home_is_an_error() {
        assert!(matches!(Paths::from_vars(vars(&[])), Err(Error::NoHome)));
        let paths = Paths::from_vars(vars(&[("KNODE_HOME", "/k")])).unwrap();
        assert_eq!(paths.spaces_dir, PathBuf::from("/k/spaces"));
    }

    #[test]
    fn space_resolution_order() {
        let config = Config {
            default_space: Some("/c.knode".into()),
            ..Default::default()
        };
        let flag = Path::new("/f.knode");
        let env = Path::new("/e.knode");
        let got = resolve_space(Some(flag), Some(env), &config).unwrap();
        assert_eq!((got.path.as_path(), got.source), (flag, SpaceSource::Flag));
        let got = resolve_space(None, Some(env), &config).unwrap();
        assert_eq!((got.path.as_path(), got.source), (env, SpaceSource::Env));
        let got = resolve_space(Some(Path::new("")), None, &config).unwrap();
        assert_eq!(got.source, SpaceSource::Config);
        assert!(matches!(
            resolve_space(None, None, &Config::default()),
            Err(Error::NoSpace)
        ));
    }

    #[test]
    fn config_round_trips_and_keeps_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("home/config.toml");
        assert_eq!(Config::load_from(&file).unwrap(), Config::default());

        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            &file,
            "default_space = \"/a.knode\"\nfuture = 1\n[later]\nx = \"y\"\n",
        )
        .unwrap();
        let mut config = Config::load_from(&file).unwrap();
        assert_eq!(config.default_space, Some(PathBuf::from("/a.knode")));
        config.default_space = Some("/b.knode".into());
        config.save_to(&file).unwrap();

        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("default_space = \"/b.knode\""), "{text}");
        assert!(text.contains("future = 1"), "{text}");
        assert!(text.contains("[later]"), "{text}");
    }

    #[test]
    fn source_secrets_stay_out_of_files_unless_asked() {
        assert!(!Config::default().source_secrets_in_files());
        let config: Config = toml::from_str("source_secrets_in_files = true\n").unwrap();
        assert!(config.source_secrets_in_files());
    }

    #[test]
    fn capture_settings() {
        assert!(Config::default().capture_enabled());
        let config: Config =
            toml::from_str("capture = false\ncapture_exclude = [\"/p/secret\"]\n").unwrap();
        assert!(!config.capture_enabled());
        assert_eq!(config.capture_exclude, vec![PathBuf::from("/p/secret")]);
        let text = toml::to_string(&Config::default()).unwrap();
        assert!(!text.contains("capture"), "{text}");
    }

    #[test]
    fn known_spaces() {
        let mut config: Config =
            toml::from_str("default_space = \"/a.knode\"\nspaces = [\"/b.knode\", \"/a.knode\"]\n")
                .unwrap();
        assert_eq!(
            config.known_spaces(),
            vec![PathBuf::from("/a.knode"), PathBuf::from("/b.knode")]
        );
        assert!(!config.remember_space(Path::new("/b.knode")));
        assert!(config.remember_space(Path::new("/c.knode")));
        config.set_default_space(Path::new("/c.knode"));
        assert_eq!(config.default_space, Some(PathBuf::from("/c.knode")));
        assert_eq!(
            config.known_spaces(),
            vec![
                PathBuf::from("/c.knode"),
                PathBuf::from("/b.knode"),
                PathBuf::from("/a.knode")
            ]
        );
        let text = toml::to_string(&Config::default()).unwrap();
        assert!(!text.contains("spaces"), "{text}");
    }

    #[test]
    #[cfg(unix)]
    fn a_space_reached_by_two_paths_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let space = dir.path().join("A.knode");
        fs::create_dir(&space).unwrap();
        let link = dir.path().join("Link.knode");
        std::os::unix::fs::symlink(&space, &link).unwrap();
        let mut config = Config::default();
        assert!(config.remember_space(&space));
        assert!(!config.remember_space(&link));
        assert_eq!(config.spaces.len(), 1);
        config.spaces.push(link.clone());
        assert_eq!(config.known_spaces(), [space]);
        assert!(config.forget_space(&link));
        assert!(config.known_spaces().is_empty());
        assert!(!config.forget_space(&link));
    }

    #[test]
    fn invalid_config_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        fs::write(&file, "default_space = 3\n").unwrap();
        let error = Config::load_from(&file).unwrap_err();
        assert!(matches!(error, Error::Invalid { .. }), "{error}");
    }

    #[test]
    fn lists_spaces_in_the_spaces_folder() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            home: dir.path().join("home"),
            spaces_dir: dir.path().join("Knode"),
        };
        assert!(paths.spaces_in_dir().unwrap().is_empty());
        fs::create_dir_all(paths.space_path("B")).unwrap();
        fs::create_dir_all(paths.space_path("A")).unwrap();
        fs::write(paths.spaces_dir.join("notes.md"), "").unwrap();
        assert_eq!(
            paths.spaces_in_dir().unwrap(),
            vec![paths.space_path("A"), paths.space_path("B")]
        );
    }

    #[test]
    fn archived_spaces_are_recognised_by_name() {
        use std::path::Path;
        assert!(super::is_archived_space(Path::new(
            "/k/Work-archive-1794871951073089000.knode"
        )));
        assert!(!super::is_archived_space(Path::new("/k/Work.knode")));
        assert!(!super::is_archived_space(Path::new(
            "/k/Work-archive-notes.knode"
        )));
        assert!(!super::is_archived_space(Path::new(
            "/k/Work-archive-.knode"
        )));
    }

    #[test]
    fn capture_routes_over_existing_spaces_that_are_not_archived() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("Work.knode");
        let archived = dir.path().join("Work-archive-1794871951073089000.knode");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&archived).unwrap();
        assert!(super::is_routed_space(&work));
        assert!(!super::is_routed_space(&archived));
        assert!(!super::is_routed_space(&dir.path().join("Gone.knode")));
    }
}
