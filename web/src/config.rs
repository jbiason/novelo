//! Where the notes are and where to listen.
//!
//! Each setting comes from the command line, the environment, the
//! configuration file or the default, in that order.

use std::{
    error::Error,
    fs, io,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

use clap::Parser;
use etcetera::BaseStrategy;
use serde::Deserialize;

/// Personal notes, written like a microblog.
#[derive(Debug, Default, Parser)]
#[command(name = "novelo", version, about)]
pub struct Cli {
    /// Folder with the notes
    #[arg(long, env = "NOVELO_NOTES_DIR")]
    notes_dir: Option<PathBuf>,

    /// Address to listen on [default: 127.0.0.1:8085]
    #[arg(long, env = "NOVELO_LISTEN")]
    listen: Option<SocketAddr>,
}

/// The configuration file, `$XDG_CONFIG_HOME/novelo/novelo.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct File {
    notes_dir: Option<PathBuf>,
    listen: Option<SocketAddr>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Config {
    pub notes_dir: PathBuf,
    pub listen: SocketAddr,
}

impl Config {
    pub fn load(cli: Cli) -> Result<Self, Box<dyn Error>> {
        let dirs = etcetera::choose_base_strategy()?;
        let path = dirs.config_dir().join("novelo/novelo.toml");
        let file = match fs::read_to_string(&path) {
            Ok(text) => {
                toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => File::default(),
            Err(error) => return Err(format!("{}: {error}", path.display()).into()),
        };

        let default_dir = dirs.data_dir().join("novelo/notes");
        let config = Self::merge(cli, file, &default_dir);
        if !config.listen.ip().is_loopback() {
            return Err(format!(
                "can't listen on {}: anyone who can reach it could read and change every note. \
                 Novelo doesn't have a login yet, so only addresses of this machine work, such \
                 as 127.0.0.1:{}",
                config.listen,
                config.listen.port()
            )
            .into());
        }
        // Any other folder has to exist, as it may be mistyped or not mounted.
        if config.notes_dir == default_dir {
            fs::create_dir_all(&default_dir)?;
        }
        Ok(config)
    }

    fn merge(cli: Cli, file: File, default_dir: &Path) -> Self {
        let notes_dir = cli.notes_dir.or(file.notes_dir);
        let listen = cli.listen.or(file.listen);
        Self {
            notes_dir: notes_dir.unwrap_or_else(|| default_dir.to_owned()),
            listen: listen.unwrap_or(SocketAddr::from((Ipv4Addr::LOCALHOST, 8085))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_wins_over_the_file_and_the_file_over_the_defaults() {
        let merge = |cli, file| Config::merge(cli, file, Path::new("/default"));
        let file = || toml::from_str("notes_dir = \"/file\"\nlisten = \"127.0.0.1:2\"").unwrap();
        let cli = Cli::parse_from(["novelo", "--notes-dir=/cli", "--listen=127.0.0.1:1"]);
        let config = |notes_dir: &str, listen: &str| Config {
            notes_dir: notes_dir.into(),
            listen: listen.parse().unwrap(),
        };
        assert_eq!(merge(cli, file()), config("/cli", "127.0.0.1:1"));
        assert_eq!(
            merge(Cli::default(), file()),
            config("/file", "127.0.0.1:2")
        );
        let defaults = merge(Cli::default(), File::default());
        assert_eq!(defaults, config("/default", "127.0.0.1:8085"));
    }

    #[test]
    fn a_mistyped_setting_is_an_error() {
        assert!(toml::from_str::<File>("note_dir = \"/file\"").is_err());
    }

    #[test]
    fn only_listens_on_this_machine() {
        for listen in ["0.0.0.0:8085", "192.168.0.1:8085", "[::]:8085"] {
            let cli = Cli::parse_from(["novelo", "--notes-dir=/x", "--listen", listen]);
            assert!(Config::load(cli).is_err(), "{listen}");
        }
    }
}
